//! M2-K1 skill extraction from successful task trajectories.
//!
//! Extraction is a read-only projection over durable events plus one new draft
//! row. It never executes or replays anything. Only a `Done` task qualifies:
//! failed or cancelled trajectories must not become reusable skills.
//!
//! Privacy: arguments are copied from `tool_call_started` events, recursively
//! scrubbed with [`redact_value`] and the token-pattern [`redact_secrets`]
//! filter (no credential handles are resolved), then clipped to
//! [`MAX_ARGUMENT_CHARS`]. Unknown or oversized documents are stored as a
//! clipped string rather than invalid JSON.

use sbot_domain::{
    Approval, ApprovalState, EventEnvelope, EventKind, RiskLevel, Run, Skill, SkillId,
    SkillPermissions, SkillState, SkillStep, TaskId, TaskState,
};
use sbot_store::{Store, StoreError};
use sbot_tools::ToolRegistry;
use serde_json::{Value, json};

use crate::api::EngineError;
use crate::credentials::{collect_handles, redact_secrets, redact_value};

/// Maximum durable events scanned for one extraction.
pub const MAX_SCAN_EVENTS: usize = 10_000;
/// Maximum characters persisted per step's serialized arguments.
pub const MAX_ARGUMENT_CHARS: usize = 2_000;
/// Maximum characters persisted for the report-derived description.
pub const MAX_DESCRIPTION_CHARS: usize = 500;
/// Actor recorded on engine-created drafts. The RPC audit carries the caller.
pub const EXTRACTOR_ACTOR: &str = "extractor";
/// Maximum characters of one step summary rendered into a reuse goal.
pub const REUSE_STEP_SUMMARY_MAX: usize = 200;
/// Maximum number of steps rendered into one reuse goal.
///
/// Skills may store up to 1000 steps. The goal only needs enough guidance to
/// steer the model; rendering a thousand steps would exceed the ordinary task
/// text ceiling and crowd out the input.
pub const REUSE_MAX_STEPS: usize = 200;

/// Render a reviewed skill as prompt guidance for a new task.
///
/// Only tool names and clipped summaries enter the goal. Redacted step
/// arguments are deliberately excluded so credential-shaped or bulk content
/// that survived extraction does not flow back into a model prompt. This is
/// guidance, not a replay script: the task remains ordinary work subject to
/// policy and approvals.
pub fn reuse_goal(skill: &Skill, input: &str) -> String {
    let mut goal = format!(
        "Use the reviewed skill \"{}\" (v{}) as a guide.\n",
        skill.name, skill.version
    );
    if !skill.steps.is_empty() {
        goal.push_str("Reviewed steps:\n");
        for (index, step) in skill.steps.iter().take(REUSE_MAX_STEPS).enumerate() {
            let summary = step.summary.trim();
            let summary = if summary.is_empty() {
                format!("tool {}", step.tool)
            } else {
                summary.to_owned()
            };
            goal.push_str(&format!(
                "{}. {} — {}\n",
                index + 1,
                step.tool,
                clip_chars(&summary, REUSE_STEP_SUMMARY_MAX)
            ));
        }
        if skill.steps.len() > REUSE_MAX_STEPS {
            goal.push_str(&format!(
                "({} more steps omitted)\n",
                skill.steps.len() - REUSE_MAX_STEPS
            ));
        }
    }
    goal.push_str(&format!("Task: {}\n", input.trim()));
    goal.push_str(
        "Follow policy and approvals; if a step is unavailable or fails, adapt or report \
         the failure so the task can be retried.",
    );
    goal
}

/// Build and persist a draft skill from the task's successful trajectory.
///
/// The operation is idempotent: if a draft with the same `source_task_id`
/// already exists it is returned unchanged.
pub async fn extract_skill(
    store: &Store,
    tools: &ToolRegistry,
    task_id: TaskId,
) -> Result<Skill, EngineError> {
    let task = store
        .get_task(task_id)
        .await
        .map_err(map_store_error)?
        .ok_or_else(|| EngineError::NotFound(format!("task {task_id}")))?;
    if task.state != TaskState::Done {
        return Err(EngineError::InvalidState(format!(
            "task {task_id} is {:?} and has no successful trajectory",
            task.state
        )));
    }
    if let Some(existing) = store
        .draft_skill_for_task(task.id)
        .await
        .map_err(map_store_error)?
    {
        return Ok(existing);
    }

    let events = store
        .events_since(task.workspace_id, 0, MAX_SCAN_EVENTS)
        .await
        .map_err(map_store_error)?;
    let approvals = store
        .list_approvals(task.workspace_id, None)
        .await
        .map_err(map_store_error)?;
    let runs = store.list_runs(task.id).await.map_err(map_store_error)?;

    let task_id_text = task.id.as_str();
    let mut calls: Vec<&EventEnvelope> = events
        .iter()
        .filter(|event| {
            event.kind == EventKind::ToolCallStarted
                && event.payload.get("task_id").and_then(Value::as_str)
                    == Some(task_id_text.as_str())
        })
        .collect();
    // Event seq is already ascending; sorting by timestamp/seq makes the
    // projection stable even when imported events arrive out of order.
    calls.sort_by_key(|event| (event.ts, event.seq));
    if calls.is_empty() {
        return Err(EngineError::Validation(format!(
            "task {task_id} has no tool trajectory"
        )));
    }

    let mut approvals: Vec<Approval> = approvals
        .into_iter()
        .filter(|approval| approval.task_id == task.id)
        .collect();
    approvals.sort_by(|left, right| {
        left.requested_at
            .cmp(&right.requested_at)
            .then_with(|| left.id.cmp(&right.id))
    });
    let mut consumed = vec![false; approvals.len()];

    let mut steps = Vec::with_capacity(calls.len());
    let mut tool_names: Vec<String> = Vec::new();
    let mut max_risk: Option<RiskLevel> = None;
    for event in calls {
        let Some(tool) = event.payload.get("tool").and_then(Value::as_str) else {
            continue;
        };
        let tool = tool.to_owned();
        let raw_arguments = event
            .payload
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let mut risk = tools.risk(&tool, &raw_arguments);
        // Mirror the execution-time escalation rules so the draft declares the
        // same risk the run actually faced.
        if risk == RiskLevel::R1
            && tools.requires_compensation(&tool)
            && tools.compensator(&tool).is_none()
        {
            risk = RiskLevel::R2;
        }
        if !collect_handles(&raw_arguments).is_empty() {
            risk = risk.max(RiskLevel::R3);
        }

        let matched = approvals.iter().enumerate().position(|(index, approval)| {
            !consumed[index] && approval.action.tool == tool && approval.requested_at <= event.ts
        });
        let approved = matched.map(|index| {
            consumed[index] = true;
            risk = risk.max(approvals[index].risk);
            approvals[index].state == ApprovalState::Approved
        });

        if !tool_names.contains(&tool) {
            tool_names.push(tool.clone());
        }
        max_risk = Some(max_risk.map_or(risk, |current| current.max(risk)));
        steps.push(SkillStep {
            tool: tool.clone(),
            risk: Some(risk),
            approved,
            arguments: redact_arguments(&raw_arguments),
            summary: format!("tool {tool}"),
        });
    }

    if steps.is_empty() {
        return Err(EngineError::Validation(format!(
            "task {task_id} has no tool trajectory"
        )));
    }

    let description = latest_report_summary(&runs);
    let skill_key = SkillId::new().as_str();
    let version = store
        .next_skill_version(task.workspace_id, &skill_key)
        .await
        .map_err(map_store_error)?;
    let now = sbot_domain::now();
    let skill = Skill {
        id: SkillId::new(),
        skill_key,
        workspace_id: task.workspace_id,
        project_id: task.project_id,
        name: task.title,
        description,
        version,
        state: SkillState::Draft,
        permissions: SkillPermissions {
            tools: tool_names,
            max_risk,
            requires_approval: steps.iter().any(|step| {
                step.approved.is_some()
                    || step
                        .risk
                        .is_some_and(|risk| risk.requires_approval_by_default())
            }),
        },
        steps,
        source_task_id: Some(task.id),
        created_by: EXTRACTOR_ACTOR.to_owned(),
        created_at: now,
        updated_at: now,
    };
    store.create_skill(skill).await.map_err(map_store_error)
}

/// Redact, serialize and clip one argument document.
fn redact_arguments(value: &Value) -> Value {
    let mut redacted = value.clone();
    redact_value(&mut redacted, &[]);
    let text = serde_json::to_string(&redacted).unwrap_or_else(|_| "{}".to_owned());
    let text = redact_secrets(&text, &[]);
    let clipped = clip_chars(&text, MAX_ARGUMENT_CHARS);
    serde_json::from_str(&clipped).unwrap_or(Value::String(clipped))
}

/// Newest non-empty report summary, clipped for a skill description.
fn latest_report_summary(runs: &[Run]) -> Option<String> {
    runs.iter().rev().find_map(|run| {
        run.report
            .as_ref()
            .map(|report| report.summary.trim())
            .filter(|summary| !summary.is_empty())
            .map(|summary| clip_chars(summary, MAX_DESCRIPTION_CHARS))
    })
}

fn clip_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut clipped: String = text.chars().take(max.saturating_sub(3)).collect();
    clipped.push_str("...");
    clipped
}

fn map_store_error(error: StoreError) -> EngineError {
    match error {
        StoreError::NotFound { kind, id } => EngineError::NotFound(format!("{kind} {id}")),
        StoreError::InvalidTransition { from, to } => {
            EngineError::InvalidState(format!("invalid transition {from} -> {to}"))
        }
        StoreError::Validation(message) => EngineError::Validation(message),
        StoreError::Conflict(message) => EngineError::InvalidState(message),
        other => EngineError::Store(other.to_string()),
    }
}
