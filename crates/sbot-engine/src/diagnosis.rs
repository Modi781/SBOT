//! "Why is this task stuck?" diagnosis for the watchdog.
//!
//! The deterministic rule engine runs first and always produces a usable
//! answer from the redacted trace, approvals, device state and watchdog
//! alerts. An optional model may rewrite the rule summary in plain language
//! from those same redacted facts; it never sees task input, prompts, tool
//! arguments or secrets, and any model failure or timeout falls back to the
//! rule text.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use sbot_domain::{
    Approval, ApprovalState, Device, DeviceStatus, EventEnvelope, Run, Task, TaskId, TaskState,
};
use sbot_model::{ChatMessage, CompletionRequest, Gateway};
use sbot_store::{Store, StoreError};

use crate::api::EngineError;
use crate::trace::{TaskTrace, TraceStep, build_task_trace};

/// Hard ceiling for the optional model summary. A diagnosis must never make
/// the operator wait longer than this.
pub const DIAGNOSIS_TIMEOUT: Duration = Duration::from_secs(10);

/// Maximum number of suggested actions returned to an operator.
pub const MAX_SUGGESTED_ACTIONS: usize = 5;

/// Maximum characters kept from a model-written summary.
const MAX_MODEL_SUMMARY_CHARS: usize = 2_000;

/// Tools repeated at least this many times are reported as a possible loop.
const LOOP_HINT_THRESHOLD: usize = 3;

/// Most recent trace steps included as facts.
const RECENT_STEP_FACTS: usize = 3;

const MODEL_SYSTEM_PROMPT: &str = "You explain an agent task failure to a non-technical operator in 2-4 sentences. Use only the supplied facts. Do not invent actions. Write in the language of the task. Return plain text.";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Diagnosis {
    pub task_id: TaskId,
    pub state: TaskState,
    /// `rules` when the deterministic summary was used, `model` when a model
    /// successfully rewrote the summary.
    pub generated_by: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub summary: String,
    pub facts: Vec<String>,
    pub suggested_actions: Vec<String>,
}

/// Diagnose one task from durable, already-redacted data.
///
/// `alerts` is the recent watchdog alert ring buffer (JSON values). The
/// optional model is used only for the summary text; facts and suggested
/// actions always come from the deterministic rules.
pub async fn diagnose_task(
    store: Arc<Store>,
    task_id: TaskId,
    alerts: &[Value],
    model: Option<(&Gateway, String)>,
) -> Result<Diagnosis, EngineError> {
    let task = store
        .get_task(task_id)
        .await
        .map_err(map_store_error)?
        .ok_or_else(|| EngineError::NotFound(format!("task {task_id}")))?;
    let runs = store.list_runs(task_id).await.map_err(map_store_error)?;
    let approvals: Vec<Approval> = store
        .list_approvals(task.workspace_id, None)
        .await
        .map_err(map_store_error)?
        .into_iter()
        .filter(|approval| approval.task_id == task_id)
        .collect();
    let device = match task.device_id {
        Some(device_id) => store.get_device(device_id).await.map_err(map_store_error)?,
        None => None,
    };
    let events = task_events(&store, &task, &runs, &approvals).await?;
    // A receipt is optional: when present it makes trace cost totals accurate
    // for completed tasks. Artifacts are never needed for a diagnosis.
    let receipt = store.get_receipt(task_id).await.map_err(map_store_error)?;
    let trace = build_task_trace(&task, &runs, &events, &approvals, receipt.as_ref());

    let (summary, mut actions) =
        apply_rules(&task, &runs, &trace, &approvals, device.as_ref(), alerts);
    let mut facts = rule_facts(&task, &trace, device.as_ref(), alerts);
    facts.extend(rule_specific_facts(&task, &approvals));

    let mut diagnosis = Diagnosis {
        task_id,
        state: task.state,
        generated_by: "rules".to_owned(),
        model: None,
        summary,
        facts,
        suggested_actions: dedup_actions(std::mem::take(&mut actions)),
    };

    if let Some((gateway, model_name)) = model
        && let Some(text) = model_summary(gateway, &model_name, &task.title, &diagnosis).await
    {
        diagnosis.summary = text;
        diagnosis.generated_by = "model".to_owned();
        diagnosis.model = Some(model_name);
    }

    Ok(diagnosis)
}

async fn task_events(
    store: &Store,
    task: &Task,
    runs: &[Run],
    approvals: &[Approval],
) -> Result<Vec<EventEnvelope>, EngineError> {
    let task_key = task.id.to_string();
    let run_keys: Vec<String> = runs.iter().map(|run| run.id.to_string()).collect();
    let approval_keys: Vec<String> = approvals
        .iter()
        .map(|approval| approval.id.to_string())
        .collect();
    let mut events = store
        .events_since(task.workspace_id, 0, 10_000)
        .await
        .map_err(map_store_error)?
        .into_iter()
        .filter(|event| {
            event.aggregate_id == task_key
                || run_keys.contains(&event.aggregate_id)
                || approval_keys.contains(&event.aggregate_id)
                || event.payload.get("task_id").and_then(Value::as_str) == Some(task_key.as_str())
                || event
                    .payload
                    .get("run_id")
                    .and_then(Value::as_str)
                    .is_some_and(|run| run_keys.iter().any(|key| key == run))
        })
        .collect::<Vec<_>>();
    if events.len() > 1_000 {
        events.drain(..events.len() - 1_000);
    }
    Ok(events)
}

/// Deterministic state-specific summary plus suggested actions.
fn apply_rules(
    task: &Task,
    runs: &[Run],
    trace: &TaskTrace,
    approvals: &[Approval],
    device: Option<&Device>,
    alerts: &[Value],
) -> (String, Vec<String>) {
    let title = task.title.trim();
    let pending: Vec<&Approval> = approvals
        .iter()
        .filter(|approval| approval.state == ApprovalState::Pending)
        .collect();
    let mut actions: Vec<String> = Vec::new();

    let summary = match task.state {
        TaskState::WaitingApproval => {
            actions.push("Approve or reject it in the inbox.".to_owned());
            actions.push("R3 approvals need the one-time second code.".to_owned());
            match pending.first() {
                Some(approval) => format!(
                    "Task \"{title}\" is waiting for approval of {} ({}) since {}.",
                    approval.action.tool,
                    approval.risk,
                    format_time(approval.requested_at)
                ),
                None => format!("Task \"{title}\" is waiting for approval."),
            }
        }
        TaskState::WaitingInput => {
            actions.push("Reply to continue with a fresh run.".to_owned());
            actions.push("Retry the task if the previous attempt failed.".to_owned());
            match waiting_input_reason(trace) {
                Some(reason) => {
                    format!("Task \"{title}\" is waiting for input: {reason}.")
                }
                None => format!("Task \"{title}\" is waiting for input to continue."),
            }
        }
        TaskState::Blocked => {
            let mut summary = format!("Task \"{title}\" is blocked.");
            if let Some(device) = device {
                summary = format!(
                    "Task \"{title}\" is blocked because device \"{}\" is {}.",
                    device.name,
                    device_status_label(device.status)
                );
            }
            if device.is_some_and(|device| device.status == DeviceStatus::Offline) {
                actions.push("Reconnect the device and send a heartbeat.".to_owned());
            } else {
                actions.push("Resume after the blocking condition clears.".to_owned());
            }
            summary
        }
        TaskState::Failed => {
            actions.push("Retry the task.".to_owned());
            actions.push("Open the trace/receipt to inspect the failing step.".to_owned());
            let reason = runs
                .last()
                .and_then(|run| run.report.as_ref())
                .map(|report| report.summary.trim())
                .filter(|summary| !summary.is_empty())
                .map(str::to_owned)
                .or_else(|| last_failure_step(trace).map(|step| step.summary.clone()))
                .unwrap_or_else(|| "no failure reason was recorded".to_owned());
            format!("Task \"{title}\" failed: {reason}.")
        }
        TaskState::Running => {
            actions.push("Wait if the current tool is declared long-running.".to_owned());
            actions.push("Stop and retry if nothing changes.".to_owned());
            let mut summary = match last_step(trace) {
                Some(step) => format!(
                    "Task \"{title}\" is running; last activity {} ago.",
                    format_age(Utc::now() - step.at)
                ),
                None => format!("Task \"{title}\" is running; no trace step was recorded yet."),
            };
            if let Some(alert) = matching_alerts(alerts, task.id).last() {
                summary.push_str(&format!(" Watchdog {}: {}.", alert.action, alert.reason));
            }
            summary
        }
        TaskState::Done => {
            actions.push("Open the receipt to undo reversible actions.".to_owned());
            format!(
                "Task \"{title}\" completed after {} run(s) with {} tool calls and cost {}.",
                trace.runs.len(),
                trace.totals.tool_calls,
                format_cost(trace.totals.cost_micros)
            )
        }
        TaskState::Cancelled => {
            actions.push("Retry the task if the work is still needed.".to_owned());
            format!("Task \"{title}\" was cancelled.")
        }
        TaskState::Discarded => {
            actions.push("This was a speculative candidate; no action is required.".to_owned());
            format!("Task \"{title}\" was discarded as a low-value speculative candidate.")
        }
        TaskState::Rejected => {
            actions.push("Create a new task or adjust the request.".to_owned());
            format!("Task \"{title}\" was rejected.")
        }
        TaskState::Proposed => {
            actions.push("Start or cancel the task.".to_owned());
            format!("Task \"{title}\" is proposed and has not started.")
        }
        TaskState::Paused => {
            actions.push("Resume the task when ready.".to_owned());
            format!("Task \"{title}\" is paused.")
        }
    };

    (summary, actions)
}

/// Facts shared by every state: trace totals, matching watchdog alerts,
/// repeated tools, device state, budget hints and the last few trace steps.
fn rule_facts(
    task: &Task,
    trace: &TaskTrace,
    device: Option<&Device>,
    alerts: &[Value],
) -> Vec<String> {
    let mut facts = vec![format!("trace: {}", trace.why)];

    for alert in matching_alerts(alerts, task.id) {
        facts.push(match alert.at {
            Some(at) => format!("{}: {} at {}", alert.action, alert.reason, format_time(at)),
            None => format!("{}: {}", alert.action, alert.reason),
        });
    }

    if let Some((tool, count)) = repeated_tool(trace) {
        facts.push(format!(
            "tool {tool} was called {count} times; possible loop"
        ));
    }

    if let Some(device) = device {
        facts.push(format!(
            "device {} is {}",
            device.name,
            device_status_label(device.status)
        ));
    }

    if trace_hit_budget(trace) {
        facts.push("a budget limit was hit".to_owned());
    }

    let mut steps: Vec<&TraceStep> = trace.runs.iter().flat_map(|run| run.steps.iter()).collect();
    steps.sort_by_key(|step| step.at);
    for step in steps.iter().rev().take(RECENT_STEP_FACTS).rev() {
        facts.push(format!(
            "{} at {}: {}",
            step.kind,
            format_time(step.at),
            step.summary
        ));
    }

    facts
}

/// Waiting-approval details are state-specific; keep them with the rule
/// result rather than in the generic fact set.
fn rule_specific_facts(task: &Task, approvals: &[Approval]) -> Vec<String> {
    if task.state != TaskState::WaitingApproval {
        return Vec::new();
    }
    approvals
        .iter()
        .filter(|approval| approval.state == ApprovalState::Pending)
        .map(|approval| {
            format!(
                "approval {} (rule {})",
                approval.id,
                approval.policy_rule_id.as_deref().unwrap_or("unknown")
            )
        })
        .collect()
}

fn waiting_input_reason(trace: &TaskTrace) -> Option<String> {
    trace
        .runs
        .iter()
        .rev()
        .flat_map(|run| run.steps.iter().rev())
        .find(|step| {
            let text = format!(
                "{} {}",
                step.status.as_deref().unwrap_or_default(),
                step.summary
            )
            .to_ascii_lowercase();
            text.contains("budget")
                || text.contains("reject")
                || text.contains("needs input")
                || text.contains("needs_input")
                || step.kind == "error"
        })
        .map(|step| step.summary.clone())
}

fn last_failure_step(trace: &TaskTrace) -> Option<&TraceStep> {
    trace
        .runs
        .iter()
        .rev()
        .flat_map(|run| run.steps.iter().rev())
        .find(|step| {
            step.kind == "error"
                || (step.kind == "tool" && step.status.as_deref() == Some("failed"))
        })
}

fn last_step(trace: &TaskTrace) -> Option<&TraceStep> {
    trace
        .runs
        .iter()
        .flat_map(|run| run.steps.iter())
        .max_by_key(|step| step.at)
}

fn repeated_tool(trace: &TaskTrace) -> Option<(String, usize)> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for step in trace.runs.iter().flat_map(|run| run.steps.iter()) {
        if let Some(tool) = &step.tool {
            *counts.entry(tool.clone()).or_default() += 1;
        }
    }
    counts
        .into_iter()
        .filter(|(_, count)| *count >= LOOP_HINT_THRESHOLD)
        .max_by_key(|(_, count)| *count)
}

fn trace_hit_budget(trace: &TaskTrace) -> bool {
    trace
        .runs
        .iter()
        .flat_map(|run| run.steps.iter())
        .any(|step| {
            step.status
                .as_deref()
                .is_some_and(|status| status.to_ascii_lowercase().contains("budget"))
                || step.summary.to_ascii_lowercase().contains("budget")
        })
}

#[derive(Debug)]
struct AlertView {
    action: String,
    reason: String,
    at: Option<DateTime<Utc>>,
}

/// Parse the JSON alert ring buffer leniently; unrelated or malformed entries
/// are skipped instead of failing the diagnosis.
fn matching_alerts(alerts: &[Value], task_id: TaskId) -> Vec<AlertView> {
    alerts
        .iter()
        .filter_map(|alert| {
            let alert_task = alert.get("task_id")?.as_str()?.parse::<TaskId>().ok()?;
            if alert_task != task_id {
                return None;
            }
            Some(AlertView {
                action: alert
                    .get("action")
                    .and_then(Value::as_str)
                    .unwrap_or("notify")
                    .to_owned(),
                reason: alert
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .trim()
                    .to_owned(),
                at: alert
                    .get("at")
                    .and_then(Value::as_str)
                    .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
                    .map(|at| at.with_timezone(&Utc)),
            })
        })
        .collect()
}

async fn model_summary(
    gateway: &Gateway,
    model_name: &str,
    task_title: &str,
    diagnosis: &Diagnosis,
) -> Option<String> {
    let facts = diagnosis
        .facts
        .iter()
        .map(|fact| format!("- {fact}"))
        .collect::<Vec<_>>()
        .join("\n");
    // Only redacted facts are sent: no task input, prompt, tool arguments or
    // secrets.
    let user = format!(
        "Task: {}\nState: {}\nRule summary: {}\nFacts:\n{}",
        task_title.trim(),
        wire_label(&diagnosis.state),
        diagnosis.summary,
        facts
    );
    let request = CompletionRequest::new(vec![
        ChatMessage::system(MODEL_SYSTEM_PROMPT),
        ChatMessage::user(user),
    ])
    .with_session_id(format!("task-{}", diagnosis.task_id));
    match tokio::time::timeout(DIAGNOSIS_TIMEOUT, gateway.complete(model_name, request)).await {
        Ok(Ok(completion)) => {
            let text = completion.text.trim();
            if text.is_empty() {
                return None;
            }
            Some(clip_chars(text, MAX_MODEL_SUMMARY_CHARS))
        }
        Ok(Err(error)) => {
            tracing::debug!(error = %error, "diagnosis model call failed");
            None
        }
        Err(_) => {
            tracing::debug!("diagnosis model call timed out");
            None
        }
    }
}

fn dedup_actions(actions: Vec<String>) -> Vec<String> {
    let mut deduped: Vec<String> = Vec::new();
    for action in actions {
        let action = action.trim();
        if action.is_empty() || deduped.iter().any(|existing| existing == action) {
            continue;
        }
        deduped.push(action.to_owned());
        if deduped.len() == MAX_SUGGESTED_ACTIONS {
            break;
        }
    }
    deduped
}

fn device_status_label(status: DeviceStatus) -> &'static str {
    match status {
        DeviceStatus::Online => "online",
        DeviceStatus::Offline => "offline",
        DeviceStatus::Revoked => "revoked",
    }
}

fn wire_label<T: Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_else(|| "unknown".to_owned())
}

fn format_time(at: DateTime<Utc>) -> String {
    at.format("%Y-%m-%d %H:%M:%SZ").to_string()
}

fn format_age(delta: chrono::Duration) -> String {
    let seconds = delta.num_seconds().max(0);
    if seconds < 60 {
        format!("{seconds}s")
    } else if seconds < 3_600 {
        format!("{}m {}s", seconds / 60, seconds % 60)
    } else {
        format!("{}h {}m", seconds / 3_600, (seconds % 3_600) / 60)
    }
}

fn format_cost(micros: u64) -> String {
    format!("${:.4}", micros as f64 / 1_000_000.0)
}

fn clip_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut clipped: String = text.chars().take(max.saturating_sub(1)).collect();
    clipped.push('…');
    clipped
}

fn map_store_error(err: StoreError) -> EngineError {
    match err {
        StoreError::NotFound { kind, id } => EngineError::NotFound(format!("{kind} {id}")),
        StoreError::InvalidTransition { from, to } => {
            EngineError::InvalidState(format!("invalid transition {from} -> {to}"))
        }
        StoreError::Validation(message) => EngineError::Validation(message),
        StoreError::Conflict(message) => EngineError::InvalidState(message),
        other => EngineError::Store(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration as ChronoDuration;
    use sbot_domain::{
        ActionRequest, EventKind, Mandate, RiskLevel, RunState, TaskReport, WorkspaceId,
    };
    use serde_json::json;

    fn base() -> DateTime<Utc> {
        sbot_domain::from_epoch_millis(1_700_000_000_000)
    }

    fn task(workspace: WorkspaceId, state: TaskState) -> Task {
        Task {
            id: TaskId::new(),
            workspace_id: workspace,
            thread_id: None,
            title: "Deploy the report".to_owned(),
            state,
            mandate: Mandate::for_task("diagnosis", "tester"),
            policy_version: 1,
            device_id: None,
            project_id: None,
            skill_id: None,
            bot_id: None,
            memory_mode: Default::default(),
            created_at: base(),
            ended_at: state
                .is_terminal()
                .then(|| base() + ChronoDuration::seconds(30)),
        }
    }

    fn run(task: &Task, state: RunState, report: Option<&str>) -> Run {
        Run {
            id: sbot_domain::RunId::new(),
            task_id: task.id,
            state,
            model: Some("mock/test".to_owned()),
            started_at: base(),
            ended_at: state
                .is_terminal()
                .then(|| base() + ChronoDuration::seconds(20)),
            report: report.map(|summary| TaskReport {
                summary: summary.to_owned(),
                ..TaskReport::default()
            }),
        }
    }

    fn approval(task: &Task, run: &Run, state: ApprovalState) -> Approval {
        Approval {
            id: sbot_domain::ApprovalId::new(),
            workspace_id: task.workspace_id,
            task_id: task.id,
            run_id: run.id,
            action: ActionRequest {
                tool: "fs.write".to_owned(),
                arguments: json!({"path": "secret.txt"}),
                summary: "write a file".to_owned(),
                impact: "write".to_owned(),
                preview: None,
                reversible: true,
                compensator: None,
                idempotency_key: "idem".to_owned(),
            },
            risk: RiskLevel::R3,
            policy_rule_id: Some("R3".to_owned()),
            state,
            requested_at: base() + ChronoDuration::seconds(5),
            expires_at: base() + ChronoDuration::minutes(10),
            decided_at: None,
            decided_by: None,
            delegation_id: None,
            decision: None,
            second_confirmed: false,
        }
    }

    #[tokio::test]
    async fn waiting_approval_mentions_pending_approval() {
        let store = Store::open_in_memory().expect("store");
        let workspace = store
            .get_or_create_default_workspace()
            .await
            .expect("workspace")
            .id;
        let task = task(workspace, TaskState::WaitingApproval);
        let run = run(&task, RunState::WaitingApproval, None);
        let approval = approval(&task, &run, ApprovalState::Pending);
        store
            .create_task_with_run(task.clone(), run.clone())
            .await
            .expect("task");
        store
            .create_approval(approval.clone())
            .await
            .expect("approval");

        let diagnosis = diagnose_task(Arc::new(store), task.id, &[], None)
            .await
            .expect("diagnosis");
        assert!(
            diagnosis
                .summary
                .contains("waiting for approval of fs.write"),
            "{}",
            diagnosis.summary
        );
        assert!(diagnosis.summary.contains("R3"));
        assert!(
            diagnosis
                .facts
                .iter()
                .any(|fact| fact.contains(&approval.id.to_string()) && fact.contains("R3")),
            "{:?}",
            diagnosis.facts
        );
        assert!(
            diagnosis
                .suggested_actions
                .iter()
                .any(|action| action.contains("inbox"))
        );
        assert!(
            diagnosis
                .suggested_actions
                .iter()
                .any(|action| action.contains("second code"))
        );
        assert_eq!(diagnosis.generated_by, "rules");
        assert!(diagnosis.model.is_none());
    }

    #[tokio::test]
    async fn failed_task_uses_the_run_report_summary() {
        let store = Store::open_in_memory().expect("store");
        let workspace = store
            .get_or_create_default_workspace()
            .await
            .expect("workspace")
            .id;
        let task = task(workspace, TaskState::Failed);
        let run = run(&task, RunState::Failed, Some("provider exploded"));
        store
            .create_task_with_run(task.clone(), run)
            .await
            .expect("task");

        let diagnosis = diagnose_task(Arc::new(store), task.id, &[], None)
            .await
            .expect("diagnosis");
        assert!(
            diagnosis.summary.contains("failed: provider exploded"),
            "{}",
            diagnosis.summary
        );
        assert!(
            diagnosis
                .suggested_actions
                .iter()
                .any(|action| action == "Retry the task.")
        );
    }

    #[tokio::test]
    async fn done_task_reports_run_and_tool_totals() {
        let store = Store::open_in_memory().expect("store");
        let workspace = store
            .get_or_create_default_workspace()
            .await
            .expect("workspace")
            .id;
        let task = task(workspace, TaskState::Done);
        let run = run(&task, RunState::Completed, Some("all done"));
        store
            .create_task_with_run(task.clone(), run)
            .await
            .expect("task");

        let diagnosis = diagnose_task(Arc::new(store), task.id, &[], None)
            .await
            .expect("diagnosis");
        assert!(diagnosis.summary.contains("completed after 1 run(s)"));
        assert!(
            diagnosis
                .suggested_actions
                .iter()
                .any(|action| action.contains("receipt"))
        );
    }

    #[tokio::test]
    async fn repeated_tool_adds_a_loop_fact() {
        let store = Store::open_in_memory().expect("store");
        let workspace = store
            .get_or_create_default_workspace()
            .await
            .expect("workspace")
            .id;
        let task = task(workspace, TaskState::Running);
        let run = run(&task, RunState::Running, None);
        store
            .create_task_with_run(task.clone(), run.clone())
            .await
            .expect("task");
        for index in 0..3 {
            store
                .append_event(
                    workspace,
                    EventKind::ToolCallStarted,
                    format!("call-{index}"),
                    json!({
                        "task_id": task.id,
                        "run_id": run.id,
                        "call_id": format!("call-{index}"),
                        "tool": "fs.list",
                    }),
                )
                .await
                .expect("event");
        }

        let diagnosis = diagnose_task(Arc::new(store), task.id, &[], None)
            .await
            .expect("diagnosis");
        assert!(
            diagnosis
                .facts
                .iter()
                .any(|fact| fact == "tool fs.list was called 3 times; possible loop"),
            "{:?}",
            diagnosis.facts
        );
    }

    #[tokio::test]
    async fn matching_watchdog_alert_becomes_a_fact() {
        let store = Store::open_in_memory().expect("store");
        let workspace = store
            .get_or_create_default_workspace()
            .await
            .expect("workspace")
            .id;
        let task = task(workspace, TaskState::Running);
        let run = run(&task, RunState::Running, None);
        store
            .create_task_with_run(task.clone(), run)
            .await
            .expect("task");
        let alerts = vec![
            json!({
                "task_id": task.id.to_string(),
                "action": "prompt_run",
                "reason": "no progress for 300s",
                "at": base().to_rfc3339(),
            }),
            json!({
                "task_id": TaskId::new().to_string(),
                "action": "notify",
                "reason": "unrelated alert",
                "at": base().to_rfc3339(),
            }),
        ];

        let diagnosis = diagnose_task(Arc::new(store), task.id, &alerts, None)
            .await
            .expect("diagnosis");
        assert!(
            diagnosis
                .facts
                .iter()
                .any(|fact| fact.contains("prompt_run") && fact.contains("no progress for 300s")),
            "{:?}",
            diagnosis.facts
        );
        assert!(
            diagnosis
                .facts
                .iter()
                .all(|fact| !fact.contains("unrelated alert")),
            "{:?}",
            diagnosis.facts
        );
    }

    #[tokio::test]
    async fn model_failure_keeps_the_deterministic_summary() {
        let store = Store::open_in_memory().expect("store");
        let workspace = store
            .get_or_create_default_workspace()
            .await
            .expect("workspace")
            .id;
        let task = task(workspace, TaskState::Failed);
        let run = run(&task, RunState::Failed, Some("provider exploded"));
        store
            .create_task_with_run(task.clone(), run)
            .await
            .expect("task");

        let gateway = Gateway::empty();
        let diagnosis = diagnose_task(
            Arc::new(store),
            task.id,
            &[],
            Some((&gateway, "mock/test".to_owned())),
        )
        .await
        .expect("diagnosis");
        assert_eq!(diagnosis.generated_by, "rules");
        assert!(diagnosis.model.is_none());
        assert!(diagnosis.summary.contains("provider exploded"));
    }
}
