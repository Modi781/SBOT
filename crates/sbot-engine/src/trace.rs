//! "Why did this happen?" task trace assembled from durable events.
//!
//! The trace is a redacted, read-only projection: it names tools, risks,
//! policy rules and approval actors, but never reads tool arguments, tool
//! output, credentials or other secret-bearing event fields.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use sbot_domain::{
    Approval, ApprovalId, EventEnvelope, EventKind, Receipt, RiskLevel, Run, RunId, RunState, Task,
    TaskId, TaskState,
};

/// Maximum number of steps rendered for one run. Totals still count every
/// event; only the rendered step list is capped.
pub const MAX_TRACE_STEPS_PER_RUN: usize = 200;

/// Maximum summary length in characters.
pub const MAX_TRACE_SUMMARY_CHARS: usize = 240;

/// Estimated characters per model token used when only delta text is known.
const CHARS_PER_TOKEN: u64 = 4;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TaskTrace {
    pub task_id: TaskId,
    pub state: TaskState,
    /// Human summary: "N tools, M approvals, K ms wait, cost X".
    pub why: String,
    pub runs: Vec<TraceRun>,
    pub totals: TraceTotals,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TraceRun {
    pub run_id: RunId,
    pub state: RunState,
    pub model: Option<String>,
    pub started_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
    pub steps: Vec<TraceStep>,
    pub totals: TraceTotals,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TraceStep {
    pub at: DateTime<Utc>,
    /// `state`, `model`, `tool`, `approval`, `report` or `error`.
    pub kind: String,
    /// Redacted human text, at most [`MAX_TRACE_SUMMARY_CHARS`] characters.
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub risk: Option<RiskLevel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy_rule_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_id: Option<ApprovalId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_micros: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<u64>,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct TraceTotals {
    pub cost_micros: u64,
    pub tokens: u64,
    pub tool_calls: u64,
    pub approvals: u64,
    pub approval_wait_ms: u64,
}

#[derive(Default)]
struct RunMeta {
    cost_micros: u64,
    tokens: u64,
    tool_calls: u64,
    approvals: u64,
    approval_wait_ms: u64,
}

#[derive(Clone)]
struct StepSlot {
    order: u64,
    step: TraceStep,
}

struct ToolStepRef {
    run_index: usize,
    slot_index: usize,
    tool: String,
}

/// Build a task trace from already-loaded durable records.
///
/// Events may be missing or out of order; they are sorted by `seq` and
/// de-duplicated by event id. The function never reads secret-bearing fields
/// (`arguments`, tool output, previews, credentials).
pub fn build_task_trace(
    task: &Task,
    runs: &[Run],
    events: &[EventEnvelope],
    approvals: &[Approval],
    receipt: Option<&Receipt>,
) -> TaskTrace {
    let mut sorted: Vec<&EventEnvelope> = events.iter().collect();
    sorted.sort_by_key(|event| event.seq);
    let mut seen_events = HashSet::new();
    sorted.retain(|event| seen_events.insert(event.id));

    let run_index: HashMap<String, usize> = runs
        .iter()
        .enumerate()
        .map(|(index, run)| (run.id.to_string(), index))
        .collect();

    let mut slots: Vec<Vec<StepSlot>> = vec![Vec::new(); runs.len()];
    let mut meta: Vec<RunMeta> = (0..runs.len()).map(|_| RunMeta::default()).collect();
    let mut tool_refs: Vec<ToolStepRef> = Vec::new();
    let mut seen_calls: HashSet<String> = HashSet::new();
    let mut finished_calls: HashMap<String, &EventEnvelope> = HashMap::new();
    for event in &sorted {
        if event.kind == EventKind::ToolCallFinished
            && let Some(call_id) = payload_str(event, "call_id")
        {
            finished_calls.entry(call_id).or_insert(event);
        }
    }

    // Tool risk is not part of tool-call events; join it from approvals for
    // the same run and tool so the trace can show "R3 required approval".
    let mut approval_risk: HashMap<(String, String), RiskLevel> = HashMap::new();
    for approval in approvals
        .iter()
        .filter(|approval| approval.task_id == task.id)
    {
        approval_risk
            .entry((approval.run_id.to_string(), approval.action.tool.clone()))
            .or_insert(approval.risk);
    }

    for event in &sorted {
        let owner = event_owner(event, runs, &run_index);
        let Some(run_index) = owner else {
            continue;
        };
        let order = event.seq;
        match event.kind {
            EventKind::RunStateChanged => {
                let from = payload_str(event, "from").unwrap_or_else(|| "?".to_owned());
                let to = payload_str(event, "to").unwrap_or_else(|| "?".to_owned());
                let reason = payload_str(event, "reason");
                let failed = to == "failed";
                let mut summary = format!("run {from} -> {to}");
                append_reason(&mut summary, reason.as_deref());
                let step = TraceStep {
                    at: event.ts,
                    kind: if failed { "error" } else { "state" }.to_owned(),
                    summary: clip(&summary),
                    tool: None,
                    risk: None,
                    policy_rule_id: None,
                    approval_id: None,
                    decided_by: None,
                    status: Some(to),
                    duration_ms: None,
                    cost_micros: None,
                    tokens: None,
                };
                slots[run_index].push(StepSlot { order, step });
            }
            EventKind::TaskStateChanged => {
                let from = payload_str(event, "from").unwrap_or_else(|| "?".to_owned());
                let to = payload_str(event, "to").unwrap_or_else(|| "?".to_owned());
                let reason = payload_str(event, "reason");
                let failed = to == "failed";
                let mut summary = format!("task {from} -> {to}");
                append_reason(&mut summary, reason.as_deref());
                let step = TraceStep {
                    at: event.ts,
                    kind: if failed { "error" } else { "state" }.to_owned(),
                    summary: clip(&summary),
                    tool: None,
                    risk: None,
                    policy_rule_id: None,
                    approval_id: None,
                    decided_by: None,
                    status: Some(to),
                    duration_ms: None,
                    cost_micros: None,
                    tokens: None,
                };
                slots[run_index].push(StepSlot { order, step });
            }
            EventKind::RunDelta => {
                let Some(kind) = payload_str(event, "kind") else {
                    continue;
                };
                let text = payload_str(event, "text").unwrap_or_default();
                match kind.as_str() {
                    // Text bodies are deliberately not copied into the trace.
                    "text" | "reasoning" => {
                        let tokens = estimated_tokens(&text);
                        meta[run_index].tokens = meta[run_index].tokens.saturating_add(tokens);
                        let step = TraceStep {
                            at: event.ts,
                            kind: "model".to_owned(),
                            summary: if kind == "text" {
                                "model output".to_owned()
                            } else {
                                "reasoning".to_owned()
                            },
                            tool: None,
                            risk: None,
                            policy_rule_id: None,
                            approval_id: None,
                            decided_by: None,
                            status: Some(kind),
                            duration_ms: None,
                            cost_micros: None,
                            tokens: (tokens > 0).then_some(tokens),
                        };
                        slots[run_index].push(StepSlot { order, step });
                    }
                    "budget" | "budget_exhausted" => {
                        let step = TraceStep {
                            at: event.ts,
                            kind: "model".to_owned(),
                            summary: clip(&format!("budget limit: {text}")),
                            tool: None,
                            risk: None,
                            policy_rule_id: None,
                            approval_id: None,
                            decided_by: None,
                            status: Some("budget".to_owned()),
                            duration_ms: None,
                            cost_micros: None,
                            tokens: None,
                        };
                        slots[run_index].push(StepSlot { order, step });
                    }
                    // User follow-ups are not model budget consumption.
                    _ => {}
                }
            }
            EventKind::ToolCallStarted | EventKind::ToolCallFinished => {
                let Some(call_id) = payload_str(event, "call_id") else {
                    continue;
                };
                if !seen_calls.insert(call_id.clone()) {
                    continue;
                }
                let tool = payload_str(event, "tool").unwrap_or_else(|| "tool".to_owned());
                let started = (event.kind == EventKind::ToolCallStarted).then_some(event);
                let finished = finished_calls
                    .get(&call_id)
                    .copied()
                    .or((event.kind == EventKind::ToolCallFinished).then_some(event));
                let at = finished.map(|event| event.ts).unwrap_or(event.ts);
                let (status, duration_ms) = match finished {
                    Some(finished) => {
                        let ok = finished
                            .payload
                            .get("ok")
                            .and_then(Value::as_bool)
                            .unwrap_or(true);
                        (
                            if ok { "ok" } else { "failed" }.to_owned(),
                            payload_u64(&finished.payload, "duration_ms"),
                        )
                    }
                    None => ("started".to_owned(), None),
                };
                let risk = approval_risk
                    .get(&(runs[run_index].id.to_string(), tool.clone()))
                    .copied();
                let summary = if status == "failed" {
                    format!("model requested {tool}; failed")
                } else {
                    format!("model requested {tool}")
                };
                let slot_index = slots[run_index].len();
                slots[run_index].push(StepSlot {
                    order: started.map(|event| event.seq).unwrap_or(order),
                    step: TraceStep {
                        at,
                        kind: "tool".to_owned(),
                        summary: clip(&summary),
                        tool: Some(tool.clone()),
                        risk,
                        policy_rule_id: None,
                        approval_id: None,
                        decided_by: None,
                        status: Some(status),
                        duration_ms,
                        cost_micros: None,
                        tokens: None,
                    },
                });
                meta[run_index].tool_calls = meta[run_index].tool_calls.saturating_add(1);
                tool_refs.push(ToolStepRef {
                    run_index,
                    slot_index,
                    tool,
                });
            }
            EventKind::TaskReported => {
                // Failed runs render an error step instead of duplicating the
                // failure report.
                if runs[run_index].state == RunState::Failed {
                    continue;
                }
                let Some(report) = event.payload.get("report") else {
                    continue;
                };
                let summary = report
                    .get("summary")
                    .and_then(Value::as_str)
                    .unwrap_or("report recorded");
                let step = TraceStep {
                    at: event.ts,
                    kind: "report".to_owned(),
                    summary: clip(&format!("report: {summary}")),
                    tool: None,
                    risk: None,
                    policy_rule_id: None,
                    approval_id: None,
                    decided_by: None,
                    status: Some("reported".to_owned()),
                    duration_ms: payload_u64(report, "duration_ms"),
                    cost_micros: payload_u64(report, "cost_micros"),
                    tokens: None,
                };
                slots[run_index].push(StepSlot { order, step });
            }
            _ => {}
        }
    }

    // Approvals are loaded as projections, so one approval produces one step
    // combining its request and (optional) decision.
    for approval in approvals
        .iter()
        .filter(|approval| approval.task_id == task.id)
    {
        let Some(&run_index) = run_index.get(&approval.run_id.to_string()) else {
            continue;
        };
        let wait_ms = approval
            .decided_at
            .map(|decided_at| {
                (decided_at - approval.requested_at)
                    .num_milliseconds()
                    .max(0) as u64
            })
            .unwrap_or(0);
        meta[run_index].approvals = meta[run_index].approvals.saturating_add(1);
        meta[run_index].approval_wait_ms = meta[run_index].approval_wait_ms.saturating_add(wait_ms);
        let state = wire_label(&approval.state);
        let base = approval
            .policy_rule_id
            .as_deref()
            .map(|rule| format!("policy {rule} required approval"))
            .unwrap_or_else(|| "approval requested".to_owned());
        let summary = match approval.decided_by.as_deref() {
            Some(decided_by) => format!("{base}; {state} by {decided_by}"),
            None => format!("{base}; {state}"),
        };
        let order = approval_event_seq(&sorted, &approval.id).unwrap_or(u64::MAX);
        slots[run_index].push(StepSlot {
            order,
            step: TraceStep {
                at: approval.decided_at.unwrap_or(approval.requested_at),
                kind: "approval".to_owned(),
                summary: clip(&summary),
                tool: Some(approval.action.tool.clone()),
                risk: Some(approval.risk),
                policy_rule_id: approval.policy_rule_id.clone(),
                approval_id: Some(approval.id),
                decided_by: approval.decided_by.clone(),
                status: Some(state),
                duration_ms: (wait_ms > 0).then_some(wait_ms),
                cost_micros: None,
                tokens: None,
            },
        });
    }

    // Attribute receipt actions to tool steps in execution order. Actions are
    // appended in the same order that tools finish.
    let mut attributed = vec![false; receipt.map(|receipt| receipt.actions.len()).unwrap_or(0)];
    if let Some(receipt) = receipt {
        let mut cursor = 0usize;
        for tool in &tool_refs {
            if cursor >= receipt.actions.len() {
                break;
            }
            if let Some(offset) = receipt.actions[cursor..]
                .iter()
                .position(|action| action.tool == tool.tool)
            {
                let index = cursor + offset;
                let action = &receipt.actions[index];
                let step = &mut slots[tool.run_index][tool.slot_index].step;
                step.cost_micros = Some(action.cost_micros);
                if step.duration_ms.is_none() {
                    step.duration_ms = Some(action.duration_ms);
                }
                meta[tool.run_index].cost_micros = meta[tool.run_index]
                    .cost_micros
                    .saturating_add(action.cost_micros);
                attributed[index] = true;
                cursor = index + 1;
            }
        }
        let remainder: u64 = receipt
            .actions
            .iter()
            .enumerate()
            .filter(|(index, _)| !attributed[*index])
            .map(|(_, action)| action.cost_micros)
            .fold(0u64, u64::saturating_add);
        if let Some(last) = meta.last_mut() {
            // Unattributable actions (for example, events pruned before the
            // trace) belong to the most recent run.
            last.cost_micros = last.cost_micros.saturating_add(remainder);
        }
    }

    let runs_out: Vec<TraceRun> = runs
        .iter()
        .enumerate()
        .map(|(index, run)| {
            let mut steps: Vec<StepSlot> = std::mem::take(&mut slots[index]);
            steps.sort_by_key(|slot| slot.order);
            steps.truncate(MAX_TRACE_STEPS_PER_RUN);
            let meta = &meta[index];
            TraceRun {
                run_id: run.id,
                state: run.state,
                model: run.model.clone(),
                started_at: run.started_at,
                ended_at: run.ended_at,
                steps: steps.into_iter().map(|slot| slot.step).collect(),
                totals: TraceTotals {
                    cost_micros: meta.cost_micros,
                    tokens: meta.tokens,
                    tool_calls: meta.tool_calls,
                    approvals: meta.approvals,
                    approval_wait_ms: meta.approval_wait_ms,
                },
            }
        })
        .collect();

    let mut totals = TraceTotals::default();
    for run in &runs_out {
        totals.cost_micros = totals.cost_micros.saturating_add(run.totals.cost_micros);
        totals.tokens = totals.tokens.saturating_add(run.totals.tokens);
        totals.tool_calls = totals.tool_calls.saturating_add(run.totals.tool_calls);
        totals.approvals = totals.approvals.saturating_add(run.totals.approvals);
        totals.approval_wait_ms = totals
            .approval_wait_ms
            .saturating_add(run.totals.approval_wait_ms);
    }
    if runs.is_empty() {
        // No run exists to carry the cost, but the task still has a receipt.
        totals.cost_micros = receipt.map(receipt_cost).unwrap_or(0);
    }

    TaskTrace {
        task_id: task.id,
        state: task.state,
        why: format!(
            "{} tools, {} approvals, {} ms wait, cost {} micros",
            totals.tool_calls, totals.approvals, totals.approval_wait_ms, totals.cost_micros
        ),
        runs: runs_out,
        totals,
    }
}

fn event_owner(
    event: &EventEnvelope,
    runs: &[Run],
    run_index: &HashMap<String, usize>,
) -> Option<usize> {
    if let Some(run_id) = payload_str(event, "run_id")
        && let Some(index) = run_index.get(&run_id)
    {
        return Some(*index);
    }
    if let Some(index) = run_index.get(&event.aggregate_id) {
        return Some(*index);
    }
    // Task-level state changes have no run id; attach them to the run that was
    // active when the event happened.
    if event.kind == EventKind::TaskStateChanged {
        return runs
            .iter()
            .rposition(|run| run.started_at <= event.ts)
            .or_else(|| (!runs.is_empty()).then_some(0));
    }
    None
}

fn approval_event_seq(events: &[&EventEnvelope], approval_id: &ApprovalId) -> Option<u64> {
    let approval_key = approval_id.to_string();
    events
        .iter()
        .find(|event| {
            matches!(
                event.kind,
                EventKind::ApprovalRequested | EventKind::ApprovalDecided
            ) && (event.aggregate_id == approval_key
                || event
                    .payload
                    .get("id")
                    .and_then(Value::as_str)
                    .is_some_and(|value| value == approval_key))
        })
        .map(|event| event.seq)
}

fn payload_str(event: &EventEnvelope, key: &str) -> Option<String> {
    event
        .payload
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn payload_u64(value: &Value, key: &str) -> Option<u64> {
    value.get(key).and_then(Value::as_u64)
}

fn receipt_cost(receipt: &Receipt) -> u64 {
    receipt
        .actions
        .iter()
        .map(|action| action.cost_micros)
        .fold(0u64, u64::saturating_add)
}

fn estimated_tokens(text: &str) -> u64 {
    (text.chars().count() as u64).div_ceil(CHARS_PER_TOKEN)
}

fn append_reason(summary: &mut String, reason: Option<&str>) {
    if let Some(reason) = reason.map(str::trim).filter(|reason| !reason.is_empty()) {
        summary.push_str(" (");
        summary.push_str(reason);
        summary.push(')');
    }
}

fn clip(text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= MAX_TRACE_SUMMARY_CHARS {
        return trimmed.to_owned();
    }
    let mut clipped: String = trimmed.chars().take(MAX_TRACE_SUMMARY_CHARS - 1).collect();
    clipped.push('…');
    clipped
}

fn wire_label<T: Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_else(|| "unknown".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;
    use sbot_domain::{
        ActionRequest, ApprovalState, Mandate, ReceiptAction, ReceiptId, UndoState, WorkspaceId,
    };
    use serde_json::json;

    fn base() -> DateTime<Utc> {
        sbot_domain::from_epoch_millis(1_700_000_000_000)
    }

    fn task() -> Task {
        Task {
            id: TaskId::new(),
            workspace_id: WorkspaceId::new(),
            thread_id: None,
            title: "Trace me".to_owned(),
            state: TaskState::Done,
            mandate: Mandate::for_task("trace", "user"),
            policy_version: 1,
            device_id: None,
            project_id: None,
            skill_id: None,
            bot_id: None,
            memory_mode: Default::default(),
            created_at: base(),
            ended_at: Some(base() + Duration::seconds(10)),
        }
    }

    fn run(task: &Task, state: RunState, offset_s: i64) -> Run {
        Run {
            id: RunId::new(),
            task_id: task.id,
            state,
            model: Some("mock/test".to_owned()),
            started_at: base() + Duration::seconds(offset_s),
            ended_at: (state.is_terminal()).then(|| base() + Duration::seconds(offset_s + 5)),
            report: None,
        }
    }

    fn event(
        seq: u64,
        kind: EventKind,
        aggregate: impl Into<String>,
        offset_ms: i64,
        payload: Value,
    ) -> EventEnvelope {
        let mut event = EventEnvelope::new(WorkspaceId::new(), seq, kind, aggregate, payload);
        event.ts = base() + Duration::milliseconds(offset_ms);
        event
    }

    fn approval(
        task: &Task,
        run: &Run,
        state: ApprovalState,
        decided_by: Option<&str>,
    ) -> Approval {
        Approval {
            id: ApprovalId::new(),
            workspace_id: task.workspace_id,
            task_id: task.id,
            run_id: run.id,
            action: ActionRequest {
                tool: "fs.write".to_owned(),
                arguments: json!({}),
                summary: "write a file".to_owned(),
                impact: "write".to_owned(),
                preview: None,
                reversible: true,
                compensator: Some("fs.restore".to_owned()),
                idempotency_key: "idem".to_owned(),
            },
            risk: RiskLevel::R3,
            policy_rule_id: Some("R3".to_owned()),
            state,
            requested_at: base() + Duration::seconds(1),
            expires_at: base() + Duration::minutes(5),
            decided_at: decided_by.map(|_| base() + Duration::milliseconds(2_500)),
            decided_by: decided_by.map(str::to_owned),
            delegation_id: None,
            decision: None,
            second_confirmed: false,
        }
    }

    fn receipt(task: &Task, actions: Vec<ReceiptAction>) -> Receipt {
        Receipt {
            id: ReceiptId::new(),
            workspace_id: task.workspace_id,
            task_id: task.id,
            actions,
            state: UndoState::Available,
            undo_expires_at: None,
            undone_at: None,
            created_at: base(),
        }
    }

    fn action(tool: &str, cost_micros: u64) -> ReceiptAction {
        ReceiptAction {
            tool: tool.to_owned(),
            summary: tool.to_owned(),
            arguments_digest: "digest".to_owned(),
            affected: None,
            preview: None,
            result: None,
            cost_micros,
            duration_ms: 7,
            reversible: true,
            compensated: false,
            at: base(),
        }
    }

    #[test]
    fn tool_duration_cost_approval_and_totals() {
        let task = task();
        let run = run(&task, RunState::Completed, 0);
        let approval = approval(&task, &run, ApprovalState::Approved, Some("alice"));
        let events = vec![
            event(
                1,
                EventKind::ToolCallStarted,
                "call-1",
                100,
                json!({
                    "task_id": task.id,
                    "run_id": run.id,
                    "call_id": "call-1",
                    "tool": "fs.write",
                    "arguments": {"path": "secret.txt"},
                }),
            ),
            event(
                2,
                EventKind::ApprovalRequested,
                approval.id.to_string(),
                1_000,
                serde_json::to_value(&approval).unwrap(),
            ),
            event(
                3,
                EventKind::ApprovalDecided,
                approval.id.to_string(),
                2_500,
                serde_json::to_value(&approval).unwrap(),
            ),
            event(
                4,
                EventKind::ToolCallFinished,
                "call-1",
                3_000,
                json!({
                    "task_id": task.id,
                    "run_id": run.id,
                    "call_id": "call-1",
                    "tool": "fs.write",
                    "ok": true,
                    "duration_ms": 2900,
                    "summary": "wrote a file",
                }),
            ),
            event(
                5,
                EventKind::RunDelta,
                run.id.to_string(),
                3_100,
                json!({"kind": "text", "text": "hello world"}),
            ),
            event(
                6,
                EventKind::RunDelta,
                run.id.to_string(),
                3_200,
                json!({"kind": "reasoning", "text": "think"}),
            ),
            event(
                7,
                EventKind::RunDelta,
                run.id.to_string(),
                3_300,
                json!({"kind": "budget_exhausted", "text": "token budget exhausted (10/5)"}),
            ),
            event(
                8,
                EventKind::TaskReported,
                run.id.to_string(),
                3_400,
                json!({"task_id": task.id, "run_id": run.id, "report": {"summary": "all done", "cost_micros": 42}}),
            ),
        ];
        let receipt = receipt(&task, vec![action("fs.write", 42)]);

        let trace = build_task_trace(&task, &[run], &events, &[approval], Some(&receipt));
        assert_eq!(trace.runs.len(), 1);
        let run_trace = &trace.runs[0];
        assert_eq!(run_trace.totals.tool_calls, 1);
        assert_eq!(run_trace.totals.approvals, 1);
        assert_eq!(run_trace.totals.approval_wait_ms, 1_500);
        assert_eq!(run_trace.totals.cost_micros, 42);
        // 11 text chars => 3 tokens, 5 reasoning chars => 2 tokens.
        assert_eq!(run_trace.totals.tokens, 5);

        let tool = run_trace
            .steps
            .iter()
            .find(|step| step.kind == "tool")
            .expect("tool step");
        assert_eq!(tool.tool.as_deref(), Some("fs.write"));
        assert_eq!(tool.risk, Some(RiskLevel::R3));
        assert_eq!(tool.status.as_deref(), Some("ok"));
        assert_eq!(tool.duration_ms, Some(2_900));
        assert_eq!(tool.cost_micros, Some(42));
        assert_eq!(tool.summary, "model requested fs.write");
        assert!(
            !tool.summary.contains("secret.txt"),
            "tool arguments must not leak into the trace"
        );

        let approval_step = run_trace
            .steps
            .iter()
            .find(|step| step.kind == "approval")
            .expect("approval step");
        assert_eq!(approval_step.risk, Some(RiskLevel::R3));
        assert_eq!(approval_step.policy_rule_id.as_deref(), Some("R3"));
        assert_eq!(approval_step.decided_by.as_deref(), Some("alice"));
        assert_eq!(approval_step.status.as_deref(), Some("approved"));
        assert_eq!(approval_step.duration_ms, Some(1_500));
        assert_eq!(
            approval_step.summary,
            "policy R3 required approval; approved by alice"
        );

        let report = run_trace
            .steps
            .iter()
            .find(|step| step.kind == "report")
            .expect("report step");
        assert!(report.summary.contains("all done"));
        assert!(run_trace.steps.iter().any(|step| step.kind == "model"));

        assert_eq!(trace.totals.cost_micros, 42);
        assert_eq!(trace.totals.tool_calls, 1);
        assert_eq!(
            trace.why,
            "1 tools, 1 approvals, 1500 ms wait, cost 42 micros"
        );
    }

    #[test]
    fn failed_run_renders_an_error_step_without_duplicating_the_report() {
        let task = task();
        let run = run(&task, RunState::Failed, 0);
        let reason = "provider exploded";
        let events = vec![
            event(
                1,
                EventKind::TaskReported,
                run.id.to_string(),
                1_000,
                json!({"task_id": task.id, "run_id": run.id, "report": {"summary": reason}}),
            ),
            event(
                2,
                EventKind::RunStateChanged,
                run.id.to_string(),
                1_100,
                json!({"task_id": task.id, "run_id": run.id, "from": "running", "to": "failed", "reason": reason}),
            ),
        ];
        let trace = build_task_trace(&task, &[run], &events, &[], None);
        let steps = &trace.runs[0].steps;
        assert_eq!(steps.iter().filter(|step| step.kind == "error").count(), 1);
        assert!(!steps.iter().any(|step| step.kind == "report"));
        let error = steps.iter().find(|step| step.kind == "error").unwrap();
        assert!(error.summary.contains(reason));
        assert_eq!(error.status.as_deref(), Some("failed"));
    }

    #[test]
    fn empty_inputs_produce_an_empty_trace() {
        let task = task();
        let trace = build_task_trace(&task, &[], &[], &[], None);
        assert!(trace.runs.is_empty());
        assert_eq!(trace.why, "0 tools, 0 approvals, 0 ms wait, cost 0 micros");
        assert_eq!(trace.totals, TraceTotals::default());
    }

    #[test]
    fn steps_are_capped_while_totals_count_every_delta() {
        let task = task();
        let run = run(&task, RunState::Completed, 0);
        let events: Vec<EventEnvelope> = (1..=250)
            .map(|seq| {
                event(
                    seq,
                    EventKind::RunDelta,
                    run.id.to_string(),
                    seq as i64,
                    json!({"kind": "text", "text": "abcd"}),
                )
            })
            .collect();
        let trace = build_task_trace(&task, &[run], &events, &[], None);
        assert_eq!(trace.runs[0].steps.len(), MAX_TRACE_STEPS_PER_RUN);
        assert_eq!(trace.runs[0].totals.tokens, 250);
        assert_eq!(trace.totals.tokens, 250);
    }

    #[test]
    fn reordered_events_are_sorted_by_seq() {
        let task = task();
        let run = run(&task, RunState::Running, 0);
        let events = vec![
            event(
                3,
                EventKind::RunDelta,
                run.id.to_string(),
                300,
                json!({"kind": "text", "text": "late"}),
            ),
            event(
                1,
                EventKind::RunStateChanged,
                run.id.to_string(),
                100,
                json!({"task_id": task.id, "run_id": run.id, "from": "starting", "to": "running"}),
            ),
            event(
                2,
                EventKind::TaskStateChanged,
                task.id.to_string(),
                200,
                json!({"task_id": task.id, "from": "proposed", "to": "running"}),
            ),
        ];
        let trace = build_task_trace(&task, &[run], &events, &[], None);
        let steps = &trace.runs[0].steps;
        assert_eq!(steps.len(), 3);
        assert!(steps[0].summary.starts_with("run starting"));
        assert!(steps[1].summary.starts_with("task proposed"));
        assert_eq!(steps[2].kind, "model");
        assert!(steps.windows(2).all(|pair| pair[0].at <= pair[1].at));
    }

    #[test]
    fn unattributed_receipt_cost_falls_back_to_the_last_run() {
        let task = task();
        let first = run(&task, RunState::Completed, 0);
        let last = run(&task, RunState::Completed, 5);
        let receipt = receipt(&task, vec![action("fs.list", 10), action("fs.list", 5)]);
        let trace = build_task_trace(&task, &[first, last], &[], &[], Some(&receipt));
        assert_eq!(trace.runs[0].totals.cost_micros, 0);
        assert_eq!(trace.runs[1].totals.cost_micros, 15);
        assert_eq!(trace.totals.cost_micros, 15);
    }

    #[test]
    fn summaries_are_clipped_to_the_limit() {
        let task = task();
        let run = run(&task, RunState::Completed, 0);
        let long = "x".repeat(MAX_TRACE_SUMMARY_CHARS * 2);
        let events = vec![event(
            1,
            EventKind::TaskReported,
            run.id.to_string(),
            100,
            json!({"task_id": task.id, "run_id": run.id, "report": {"summary": long}}),
        )];
        let trace = build_task_trace(&task, &[run], &events, &[], None);
        let report = trace.runs[0]
            .steps
            .iter()
            .find(|step| step.kind == "report")
            .expect("report step");
        assert_eq!(report.summary.chars().count(), MAX_TRACE_SUMMARY_CHARS);
    }

    #[test]
    fn deduplicates_repeated_events_and_tool_calls() {
        let task = task();
        let run = run(&task, RunState::Completed, 0);
        let started = event(
            1,
            EventKind::ToolCallStarted,
            "call-1",
            100,
            json!({"task_id": task.id, "run_id": run.id, "call_id": "call-1", "tool": "fs.list"}),
        );
        let finished = event(
            2,
            EventKind::ToolCallFinished,
            "call-1",
            200,
            json!({"task_id": task.id, "run_id": run.id, "call_id": "call-1", "tool": "fs.list", "ok": true, "duration_ms": 3}),
        );
        let mut duplicate = finished.clone();
        duplicate.id = sbot_domain::EventId::new();
        let trace = build_task_trace(
            &task,
            &[run],
            &[started, finished.clone(), duplicate, finished],
            &[],
            None,
        );
        assert_eq!(trace.runs[0].steps.len(), 1);
        assert_eq!(trace.runs[0].totals.tool_calls, 1);
    }
}
