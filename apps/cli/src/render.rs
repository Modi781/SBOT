//! Human-readable rendering helpers for the `sbot` CLI.
//!
//! Everything in this module is pure so the output format can be unit tested
//! without a running daemon. ANSI colors are deliberately not used.

use chrono::{DateTime, SecondsFormat, Utc};
use sbot_domain::{
    Approval, ApprovalState, Artifact, EventEnvelope, EventKind, Notification,
    NotificationCategory, Priority, Receipt, RiskLevel, Run, RunState, Task, TaskReport, TaskState,
    UndoState,
};
use serde_json::Value;

/// Text badge for a task state.
pub fn state_badge(state: TaskState) -> &'static str {
    match state {
        TaskState::Proposed => "proposed",
        TaskState::Running => "running",
        TaskState::Paused => "paused",
        TaskState::WaitingApproval => "waiting_approval",
        TaskState::WaitingInput => "waiting_input",
        TaskState::Blocked => "blocked",
        TaskState::Done => "done",
        TaskState::Failed => "failed",
        TaskState::Cancelled => "cancelled",
        TaskState::Rejected => "rejected",
        TaskState::Discarded => "discarded",
    }
}

/// Text badge for a risk level.
pub fn risk_badge(risk: RiskLevel) -> &'static str {
    risk.as_str()
}

/// Text badge for an approval state.
pub fn approval_state_label(state: ApprovalState) -> &'static str {
    match state {
        ApprovalState::Pending => "pending",
        ApprovalState::Approved => "approved",
        ApprovalState::Rejected => "rejected",
        ApprovalState::Expired => "expired",
        ApprovalState::Revoked => "revoked",
    }
}

/// Text badge for a run state.
pub fn run_state_label(state: RunState) -> &'static str {
    match state {
        RunState::Starting => "starting",
        RunState::Running => "running",
        RunState::WaitingApproval => "waiting_approval",
        RunState::WaitingInput => "waiting_input",
        RunState::Paused => "paused",
        RunState::CoDrive => "co_drive",
        RunState::Completed => "completed",
        RunState::Failed => "failed",
        RunState::Cancelled => "cancelled",
    }
}

/// Text badge for a receipt undo state.
pub fn undo_state_label(state: UndoState) -> &'static str {
    match state {
        UndoState::NotReversible => "not_reversible",
        UndoState::Available => "available",
        UndoState::Undone => "undone",
        UndoState::Expired => "expired",
        UndoState::Failed => "failed",
    }
}

/// Text badge for notification priority.
pub fn priority_label(priority: Priority) -> &'static str {
    match priority {
        Priority::Low => "low",
        Priority::Normal => "normal",
        Priority::High => "high",
        Priority::Urgent => "urgent",
    }
}

/// Human label for an inbox category.
pub fn category_label(category: NotificationCategory) -> &'static str {
    category.label()
}

/// Render a timestamp as RFC 3339 in UTC.
pub fn format_timestamp(ts: DateTime<Utc>) -> String {
    ts.to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// Compact duration, e.g. `0ms`, `1.5s`, `2m 5s`, `1h 3m`, `2d 4h`.
pub fn format_duration(ms: u64) -> String {
    if ms < 1_000 {
        format!("{ms}ms")
    } else if ms < 60_000 {
        format!("{:.1}s", ms as f64 / 1_000.0)
    } else if ms < 3_600_000 {
        format!("{}m {}s", ms / 60_000, (ms % 60_000) / 1_000)
    } else if ms < 86_400_000 {
        format!("{}h {}m", ms / 3_600_000, (ms % 3_600_000) / 60_000)
    } else {
        format!("{}d {}h", ms / 86_400_000, (ms % 86_400_000) / 3_600_000)
    }
}

/// Cost in micro-USD formatted as dollars with at least two decimals.
pub fn format_cost(micros: u64) -> String {
    let usd = micros as f64 / 1_000_000.0;
    let mut decimals = if usd >= 1.0 {
        2
    } else if usd >= 0.01 {
        4
    } else {
        6
    };
    let mut text = format!("{usd:.decimals$}");
    while decimals > 2 && text.ends_with('0') {
        text.pop();
        decimals -= 1;
    }
    format!("${text}")
}

/// `just now`, `3m ago`, `in 2h`, ...
pub fn format_relative(ts: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let seconds = ts.signed_duration_since(now).num_seconds();
    if seconds.abs() < 5 {
        return "just now".to_owned();
    }
    if seconds > 0 {
        format!("in {}", humanize_seconds(seconds))
    } else {
        format!("{} ago", humanize_seconds(-seconds))
    }
}

/// Remaining undo/approval window, e.g. `4m 12s left` or `expired`.
pub fn format_remaining(until: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let seconds = until.signed_duration_since(now).num_seconds();
    if seconds <= 0 {
        return "expired".to_owned();
    }
    if seconds < 60 {
        format!("{seconds}s left")
    } else if seconds < 3_600 {
        format!("{}m {}s left", seconds / 60, seconds % 60)
    } else if seconds < 86_400 {
        format!("{}h {}m left", seconds / 3_600, (seconds % 3_600) / 60)
    } else {
        format!("{}d {}h left", seconds / 86_400, (seconds % 86_400) / 3_600)
    }
}

fn humanize_seconds(seconds: i64) -> String {
    if seconds < 60 {
        format!("{seconds}s")
    } else if seconds < 3_600 {
        format!("{}m", seconds / 60)
    } else if seconds < 86_400 {
        format!("{}h", seconds / 3_600)
    } else {
        format!("{}d", seconds / 86_400)
    }
}

/// Truncate to at most `max` characters, appending `...` when shortened.
pub fn truncate(text: &str, max: usize) -> String {
    let chars = text.chars().count();
    if chars <= max {
        return text.to_owned();
    }
    if max <= 3 {
        return text.chars().take(max).collect();
    }
    let mut out: String = text.chars().take(max - 3).collect();
    out.push_str("...");
    out
}

/// Task title derived from the first line of a prompt, capped at 80 characters.
pub fn default_title(prompt: &str) -> String {
    let first = prompt.lines().next().unwrap_or("").trim();
    if first.is_empty() {
        "(untitled)".to_owned()
    } else {
        truncate(first, 80)
    }
}

/// `yes` / `no` helper.
pub fn yes_no(value: bool) -> &'static str {
    if value { "yes" } else { "no" }
}

/// Rendered form of one event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenderedEvent {
    /// A streamed text fragment that should be concatenated with its neighbours.
    Delta(String),
    /// Complete lines to print.
    Lines(Vec<String>),
    /// Nothing worth showing to a human.
    Ignored,
}

/// Render one task event for a human.
pub fn render_event(event: &EventEnvelope) -> RenderedEvent {
    match event.kind {
        EventKind::RunDelta => match delta_text(&event.payload) {
            Some(text) => RenderedEvent::Delta(text),
            None => RenderedEvent::Ignored,
        },
        EventKind::TaskCreated => match parse_payload::<Task>(&event.payload) {
            Some(task) => RenderedEvent::Lines(vec![format!(
                "[{}] task created: [{}] {}",
                event.seq,
                state_badge(task.state),
                truncate(&task.title, 80)
            )]),
            None => generic_event(event),
        },
        EventKind::TaskStateChanged => {
            let from = string_field(&event.payload, &["from"]).unwrap_or("?");
            let to = string_field(&event.payload, &["to"]).unwrap_or("?");
            let mut line = format!("[{}] task state: {from} -> {to}", event.seq);
            if let Some(reason) = string_field(&event.payload, &["reason"]) {
                line.push_str(&format!(" ({reason})"));
            }
            RenderedEvent::Lines(vec![line])
        }
        EventKind::TaskReported => {
            let report = event
                .payload
                .get("report")
                .and_then(parse_payload::<TaskReport>);
            match report {
                Some(report) => {
                    let summary = if report.summary.trim().is_empty() {
                        "(no summary)"
                    } else {
                        report.summary.trim()
                    };
                    RenderedEvent::Lines(vec![
                        format!("[{}] final report: {summary}", event.seq),
                        format!(
                            "     cost {}  duration {}  artifacts {}",
                            format_cost(report.cost_micros),
                            format_duration(report.duration_ms),
                            report.artifacts.len()
                        ),
                    ])
                }
                None => generic_event(event),
            }
        }
        EventKind::RunStarted => match parse_payload::<Run>(&event.payload) {
            Some(run) => {
                let mut line = format!("[{}] run started: {}", event.seq, run.id);
                if let Some(model) = run.model.as_deref() {
                    line.push_str(&format!(" ({model})"));
                }
                RenderedEvent::Lines(vec![line])
            }
            None => generic_event(event),
        },
        EventKind::RunStateChanged => {
            let run = string_field(&event.payload, &["run_id"]).unwrap_or("run");
            let from = string_field(&event.payload, &["from"]).unwrap_or("?");
            let to = string_field(&event.payload, &["to"]).unwrap_or("?");
            RenderedEvent::Lines(vec![format!(
                "[{}] run {run} state: {from} -> {to}",
                event.seq
            )])
        }
        EventKind::ToolCallStarted => RenderedEvent::Lines(tool_call_lines(event, true)),
        EventKind::ToolCallFinished => RenderedEvent::Lines(tool_call_lines(event, false)),
        EventKind::ApprovalRequested => match parse_payload::<Approval>(&event.payload) {
            Some(approval) => RenderedEvent::Lines(approval_request_lines(event, &approval)),
            None => generic_event(event),
        },
        EventKind::ApprovalDecided => match parse_payload::<Approval>(&event.payload) {
            Some(approval) => {
                let by = approval.decided_by.as_deref().unwrap_or("unknown");
                RenderedEvent::Lines(vec![format!(
                    "[{}] approval {} {} by {by}",
                    event.seq,
                    approval.id,
                    approval_state_label(approval.state)
                )])
            }
            None => generic_event(event),
        },
        EventKind::ArtifactCreated => match parse_payload::<Artifact>(&event.payload) {
            Some(artifact) => RenderedEvent::Lines(vec![format!(
                "[{}] artifact: {} {}",
                event.seq, artifact.kind, artifact.uri
            )]),
            None => generic_event(event),
        },
        EventKind::ReceiptCreated | EventKind::ReceiptUpdated => {
            match parse_payload::<Receipt>(&event.payload) {
                Some(receipt) => RenderedEvent::Lines(vec![format!(
                    "[{}] receipt {}: {} ({} actions)",
                    event.seq,
                    receipt.id,
                    undo_state_label(receipt.state),
                    receipt.actions.len()
                )]),
                None => generic_event(event),
            }
        }
        EventKind::NotificationCreated | EventKind::NotificationUpdated => {
            match parse_payload::<Notification>(&event.payload) {
                Some(notification) => RenderedEvent::Lines(vec![format!(
                    "[{}] notification [{}] {}",
                    event.seq,
                    category_label(notification.category),
                    notification.title
                )]),
                None => generic_event(event),
            }
        }
        _ => generic_event(event),
    }
}

fn generic_event(event: &EventEnvelope) -> RenderedEvent {
    RenderedEvent::Lines(vec![format!("[{}] {}", event.seq, event.kind.as_str())])
}

fn approval_request_lines(event: &EventEnvelope, approval: &Approval) -> Vec<String> {
    let mut lines = vec![
        format!(
            "[{}] approval requested: {} {} — {}",
            event.seq,
            risk_badge(approval.risk),
            approval.action.tool,
            approval.action.summary
        ),
        format!(
            "     id {}  task {}  expires {}",
            approval.id,
            approval.task_id,
            format_timestamp(approval.expires_at)
        ),
    ];
    if !approval.action.impact.trim().is_empty() {
        lines.push(format!(
            "     impact: {}",
            truncate(approval.action.impact.trim(), 200)
        ));
    }
    let mut hint = format!("     run: sbot approve {} --approve", approval.id);
    if approval.risk == RiskLevel::R3 {
        hint.push_str(" --second-code <code>");
    }
    lines.push(hint);
    lines
}

fn tool_call_lines(event: &EventEnvelope, started: bool) -> Vec<String> {
    let payload = &event.payload;
    let call = payload.get("call").unwrap_or(payload);
    let tool = string_field(call, &["tool", "name"]).unwrap_or("tool");
    let mut first = format!(
        "[{}] {}: {tool}",
        event.seq,
        if started { "tool call" } else { "tool done" }
    );
    if let Some(summary) = string_field(call, &["summary", "description"]) {
        first.push_str(" — ");
        first.push_str(summary);
    }
    let mut lines = vec![first];

    if !started {
        let status = string_field(call, &["status", "state"]).or_else(|| {
            call.get("ok")
                .and_then(Value::as_bool)
                .map(|ok| if ok { "ok" } else { "failed" })
        });
        let duration = call
            .get("duration_ms")
            .and_then(Value::as_u64)
            .map(format_duration);
        let mut details = Vec::new();
        if let Some(status) = status {
            details.push(status.to_owned());
        }
        if let Some(duration) = duration {
            details.push(duration);
        }
        if !details.is_empty() {
            lines.push(format!("     {}", details.join("  ")));
        }
        if let Some(error) = string_field(call, &["error"]) {
            lines.push(format!("     error: {}", truncate(error, 200)));
        } else if let Some(result) = string_field(call, &["result", "output"]) {
            lines.push(format!("     result: {}", truncate(result, 200)));
        }
    }

    lines
}

fn delta_text(payload: &Value) -> Option<String> {
    for key in ["delta", "text", "content", "chunk"] {
        match payload.get(key) {
            Some(Value::String(text)) if !text.is_empty() => return Some(text.clone()),
            Some(Value::Object(object)) => {
                for key in ["text", "content", "delta"] {
                    if let Some(text) = object
                        .get(key)
                        .and_then(Value::as_str)
                        .filter(|text| !text.is_empty())
                    {
                        return Some(text.to_owned());
                    }
                }
            }
            _ => {}
        }
    }
    None
}

fn parse_payload<T: serde::de::DeserializeOwned>(payload: &Value) -> Option<T> {
    serde_json::from_value(payload.clone()).ok()
}

fn string_field<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|key| {
        value
            .get(*key)
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use sbot_domain::{ActionRequest, ApprovalId, EventKind, RunId, TaskId, WorkspaceId};
    use serde_json::json;

    fn event(kind: EventKind, payload: Value) -> EventEnvelope {
        EventEnvelope::new(WorkspaceId::new(), 7, kind, "aggregate", payload)
    }

    fn fixed_now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 3, 12, 0, 0).unwrap()
    }

    #[test]
    fn state_and_risk_badges_are_stable() {
        assert_eq!(state_badge(TaskState::WaitingApproval), "waiting_approval");
        assert_eq!(state_badge(TaskState::Done), "done");
        assert_eq!(risk_badge(RiskLevel::R3), "R3");
        assert_eq!(undo_state_label(UndoState::NotReversible), "not_reversible");
        assert_eq!(priority_label(Priority::Urgent), "urgent");
        assert_eq!(
            category_label(NotificationCategory::NeedsDecision),
            "Needs your decision"
        );
    }

    #[test]
    fn formats_durations() {
        assert_eq!(format_duration(0), "0ms");
        assert_eq!(format_duration(999), "999ms");
        assert_eq!(format_duration(1_500), "1.5s");
        assert_eq!(format_duration(90_000), "1m 30s");
        assert_eq!(format_duration(3_600_000), "1h 0m");
        assert_eq!(format_duration(90_000_000), "1d 1h");
    }

    #[test]
    fn formats_costs() {
        assert_eq!(format_cost(0), "$0.00");
        assert_eq!(format_cost(1_500_000), "$1.50");
        assert_eq!(format_cost(1200), "$0.0012");
        assert_eq!(format_cost(100_000), "$0.10");
    }

    #[test]
    fn formats_relative_and_remaining_time() {
        let now = fixed_now();
        assert_eq!(
            format_relative(now - chrono::TimeDelta::seconds(2), now),
            "just now"
        );
        assert_eq!(
            format_relative(now - chrono::TimeDelta::minutes(2), now),
            "2m ago"
        );
        assert_eq!(
            format_relative(now + chrono::TimeDelta::hours(3), now),
            "in 3h"
        );
        assert_eq!(
            format_remaining(now + chrono::TimeDelta::seconds(252), now),
            "4m 12s left"
        );
        assert_eq!(
            format_remaining(now - chrono::TimeDelta::seconds(1), now),
            "expired"
        );
    }

    #[test]
    fn truncates_by_characters() {
        assert_eq!(truncate("hello", 10), "hello");
        assert_eq!(truncate("hello world", 8), "hello...");
        assert_eq!(truncate("héllo wörld", 5), "hé...");
        assert_eq!(truncate("hello", 3), "hel");
    }

    #[test]
    fn default_title_uses_first_line_and_caps_at_80() {
        assert_eq!(default_title("First line\nSecond line"), "First line");
        assert_eq!(default_title("  padded  \nmore"), "padded");
        assert_eq!(default_title("\nsecond"), "(untitled)");

        let long = "x".repeat(100);
        let title = default_title(&long);
        assert_eq!(title.chars().count(), 80);
        assert!(title.ends_with("..."));
    }

    #[test]
    fn renders_state_change_and_deltas() {
        let change = event(
            EventKind::TaskStateChanged,
            json!({"from": "running", "to": "waiting_approval", "reason": "policy"}),
        );
        assert_eq!(
            render_event(&change),
            RenderedEvent::Lines(vec![
                "[7] task state: running -> waiting_approval (policy)".to_owned()
            ])
        );

        let delta = event(EventKind::RunDelta, json!({"delta": "Hello"}));
        assert_eq!(
            render_event(&delta),
            RenderedEvent::Delta("Hello".to_owned())
        );

        let nested = event(EventKind::RunDelta, json!({"delta": {"text": "Hi"}}));
        assert_eq!(render_event(&nested), RenderedEvent::Delta("Hi".to_owned()));
    }

    #[test]
    fn renders_tool_call_events() {
        let started = event(
            EventKind::ToolCallStarted,
            json!({"tool": "shell.exec", "summary": "run tests"}),
        );
        assert_eq!(
            render_event(&started),
            RenderedEvent::Lines(vec!["[7] tool call: shell.exec — run tests".to_owned()])
        );

        let finished = event(
            EventKind::ToolCallFinished,
            json!({"tool": "shell.exec", "ok": true, "duration_ms": 1500, "result": "ok"}),
        );
        match render_event(&finished) {
            RenderedEvent::Lines(lines) => {
                assert!(lines[0].contains("tool done: shell.exec"));
                assert!(lines[1].contains("ok"));
                assert!(lines[1].contains("1.5s"));
                assert!(lines[2].contains("result: ok"));
            }
            other => panic!("unexpected render: {other:?}"),
        }
    }

    #[test]
    fn renders_approval_request_with_response_hint() {
        let now = fixed_now();
        let approval = Approval {
            id: ApprovalId::new(),
            workspace_id: WorkspaceId::new(),
            task_id: TaskId::new(),
            run_id: RunId::new(),
            action: ActionRequest {
                tool: "email.send".to_owned(),
                arguments: json!({}),
                summary: "Send email".to_owned(),
                impact: "External email".to_owned(),
                preview: None,
                reversible: true,
                compensator: None,
                idempotency_key: "key".to_owned(),
            },
            risk: RiskLevel::R3,
            policy_rule_id: None,
            state: ApprovalState::Pending,
            requested_at: now,
            expires_at: now + chrono::TimeDelta::minutes(5),
            decided_at: None,
            decided_by: None,
            delegation_id: None,
            decision: None,
            second_confirmed: false,
        };
        let rendered = render_event(&event(
            EventKind::ApprovalRequested,
            serde_json::to_value(&approval).unwrap(),
        ));
        match rendered {
            RenderedEvent::Lines(lines) => {
                assert!(lines[0].contains("R3 email.send"));
                assert!(lines[1].contains(&approval.id.to_string()));
                assert!(lines.iter().any(|line| line.contains("sbot approve")));
                assert!(lines.iter().any(|line| line.contains("--second-code")));
            }
            other => panic!("unexpected render: {other:?}"),
        }
    }

    #[test]
    fn renders_report_and_artifact_events() {
        let report = event(
            EventKind::TaskReported,
            json!({"report": {"summary": "Finished", "artifacts": [], "cost_micros": 1200, "duration_ms": 1500}}),
        );
        match render_event(&report) {
            RenderedEvent::Lines(lines) => {
                assert!(lines[0].contains("Finished"));
                assert!(lines[1].contains("$0.0012"));
                assert!(lines[1].contains("1.5s"));
            }
            other => panic!("unexpected render: {other:?}"),
        }

        let artifact = event(
            EventKind::ArtifactCreated,
            json!({
                "id": sbot_domain::ArtifactId::new(),
                "task_id": TaskId::new(),
                "kind": "file",
                "uri": "file:///tmp/report.md",
                "metadata": {},
                "created_at": fixed_now(),
            }),
        );
        match render_event(&artifact) {
            RenderedEvent::Lines(lines) => {
                assert!(lines[0].contains("artifact: file file:///tmp/report.md"));
            }
            other => panic!("unexpected render: {other:?}"),
        }
    }
}
