//! Prometheus text exposition for the control plane.
//!
//! Only fixed, server-owned label values (task state names and the crate
//! version) are emitted. Workspace names, task titles, notification titles and
//! tokens never reach a metric label.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use sbot_domain::{ApprovalState, TaskState};

use crate::server::ServerState;

/// Prometheus text format 0.0.4, as required by the scrape contract.
pub(crate) const CONTENT_TYPE: &str = "text/plain; version=0.0.4; charset=utf-8";

/// Bounded task scan so a scrape cannot walk an unbounded workspace.
const TASK_SCAN_LIMIT: usize = 10_000;
/// Cost is summed over at most this many receipts per scrape.
const COST_TASK_LIMIT: usize = 500;

const ALL_TASK_STATES: [TaskState; 10] = [
    TaskState::Proposed,
    TaskState::Running,
    TaskState::Paused,
    TaskState::WaitingApproval,
    TaskState::WaitingInput,
    TaskState::Blocked,
    TaskState::Done,
    TaskState::Failed,
    TaskState::Cancelled,
    TaskState::Rejected,
];

/// Render all M1 metrics from the store and engine snapshot.
pub(crate) async fn render(state: &ServerState) -> Result<String, sbot_store::StoreError> {
    let workspaces = state.store.list_workspaces().await?;

    let mut events_total = 0u64;
    let mut approvals_pending = 0u64;
    let mut notifications_pending = 0u64;
    let mut tasks_by_state: BTreeMap<&'static str, u64> = ALL_TASK_STATES
        .iter()
        .map(|state| (state_label(*state), 0u64))
        .collect();
    let mut cost_tasks = Vec::new();

    for workspace in &workspaces {
        let stats = state.store.stats(workspace.id).await?;
        events_total += stats.events;
        notifications_pending += stats.pending_notifications;

        approvals_pending += state
            .store
            .list_approvals(workspace.id, Some(ApprovalState::Pending))
            .await?
            .len() as u64;

        let tasks = state
            .store
            .list_tasks(workspace.id, None, TASK_SCAN_LIMIT)
            .await?;
        for task in tasks {
            *tasks_by_state.entry(state_label(task.state)).or_insert(0) += 1;
            if cost_tasks.len() < COST_TASK_LIMIT {
                cost_tasks.push(task);
            }
        }
    }

    // Receipt cost is bounded to at most 500 tasks across workspaces. Task
    // state counts use the same bounded per-workspace scan above.
    let mut cost_micros = 0u64;
    for task in &cost_tasks {
        if let Some(receipt) = state.store.get_receipt(task.id).await? {
            cost_micros += receipt
                .actions
                .iter()
                .map(|action| action.cost_micros)
                .sum::<u64>();
        }
    }

    let (active_runs, watchdog_alerts) = match state.engine.watchdog_status().await {
        Ok(snapshot) => (snapshot.active_runs as u64, snapshot.alerts.len() as u64),
        Err(error) => {
            tracing::warn!(error = %error, "watchdog status unavailable for metrics");
            (0, 0)
        }
    };

    let version = sanitize_label(env!("CARGO_PKG_VERSION"));
    let mut out = String::new();
    let _ = writeln!(out, "# HELP sbot_build_info Build information.");
    let _ = writeln!(out, "# TYPE sbot_build_info gauge");
    let _ = writeln!(out, "sbot_build_info{{version=\"{version}\"}} 1");
    let _ = writeln!(
        out,
        "# HELP sbot_uptime_seconds Seconds since the control plane started."
    );
    let _ = writeln!(out, "# TYPE sbot_uptime_seconds gauge");
    let _ = writeln!(
        out,
        "sbot_uptime_seconds {}",
        state.started_at.elapsed().as_secs()
    );
    let _ = writeln!(out, "# HELP sbot_workspaces_total Workspaces.");
    let _ = writeln!(out, "# TYPE sbot_workspaces_total gauge");
    let _ = writeln!(out, "sbot_workspaces_total {}", workspaces.len());
    let _ = writeln!(out, "# HELP sbot_tasks_total Tasks by state.");
    let _ = writeln!(out, "# TYPE sbot_tasks_total gauge");
    for (state, count) in &tasks_by_state {
        let _ = writeln!(out, "sbot_tasks_total{{state=\"{state}\"}} {count}");
    }
    let _ = writeln!(out, "# HELP sbot_events_total Persisted events.");
    let _ = writeln!(out, "# TYPE sbot_events_total counter");
    let _ = writeln!(out, "sbot_events_total {events_total}");
    let _ = writeln!(out, "# HELP sbot_approvals_pending Pending approvals.");
    let _ = writeln!(out, "# TYPE sbot_approvals_pending gauge");
    let _ = writeln!(out, "sbot_approvals_pending {approvals_pending}");
    let _ = writeln!(
        out,
        "# HELP sbot_notifications_pending Queued notifications."
    );
    let _ = writeln!(out, "# TYPE sbot_notifications_pending gauge");
    let _ = writeln!(out, "sbot_notifications_pending {notifications_pending}");
    let _ = writeln!(
        out,
        "# HELP sbot_workspace_runs_active Active workspace runs."
    );
    let _ = writeln!(out, "# TYPE sbot_workspace_runs_active gauge");
    let _ = writeln!(out, "sbot_workspace_runs_active {active_runs}");
    let _ = writeln!(
        out,
        "# HELP sbot_watchdog_alerts_total Watchdog alerts observed in the current snapshot."
    );
    let _ = writeln!(out, "# TYPE sbot_watchdog_alerts_total gauge");
    let _ = writeln!(out, "sbot_watchdog_alerts_total {watchdog_alerts}");
    let _ = writeln!(
        out,
        "# HELP sbot_cost_micros_total Receipt cost in micros for up to 500 recent tasks."
    );
    let _ = writeln!(out, "# TYPE sbot_cost_micros_total counter");
    let _ = writeln!(out, "sbot_cost_micros_total {cost_micros}");

    let metrics = state.engine.metrics_snapshot().await;
    let _ = writeln!(
        out,
        "# HELP sbot_engine_runs_total Worker runs started and finished."
    );
    let _ = writeln!(out, "# TYPE sbot_engine_runs_total counter");
    let _ = writeln!(
        out,
        "sbot_engine_runs_total{{state=\"started\"}} {}",
        metrics.runs_started
    );
    let _ = writeln!(
        out,
        "sbot_engine_runs_total{{state=\"completed\"}} {}",
        metrics.runs_completed
    );
    let _ = writeln!(
        out,
        "sbot_engine_runs_total{{state=\"failed\"}} {}",
        metrics.runs_failed
    );
    let _ = writeln!(
        out,
        "sbot_engine_runs_total{{state=\"cancelled\"}} {}",
        metrics.runs_cancelled
    );
    let _ = writeln!(
        out,
        "# HELP sbot_engine_tool_calls_total Executed tool calls."
    );
    let _ = writeln!(out, "# TYPE sbot_engine_tool_calls_total counter");
    let _ = writeln!(out, "sbot_engine_tool_calls_total {}", metrics.tool_calls);
    let _ = writeln!(
        out,
        "# HELP sbot_engine_model_errors_total Model stream errors."
    );
    let _ = writeln!(out, "# TYPE sbot_engine_model_errors_total counter");
    let _ = writeln!(
        out,
        "sbot_engine_model_errors_total {}",
        metrics.model_errors
    );
    let _ = writeln!(
        out,
        "# HELP sbot_engine_approvals_requested_total Approvals requested."
    );
    let _ = writeln!(out, "# TYPE sbot_engine_approvals_requested_total counter");
    let _ = writeln!(
        out,
        "sbot_engine_approvals_requested_total {}",
        metrics.approvals_requested
    );
    let _ = writeln!(
        out,
        "# HELP sbot_engine_approvals_decided_total Approvals decided by outcome."
    );
    let _ = writeln!(out, "# TYPE sbot_engine_approvals_decided_total counter");
    let _ = writeln!(
        out,
        "sbot_engine_approvals_decided_total{{decision=\"approved\"}} {}",
        metrics.approvals_approved
    );
    let _ = writeln!(
        out,
        "sbot_engine_approvals_decided_total{{decision=\"rejected\"}} {}",
        metrics.approvals_rejected
    );
    let _ = writeln!(
        out,
        "# HELP sbot_engine_tokens_total Model tokens by direction."
    );
    let _ = writeln!(out, "# TYPE sbot_engine_tokens_total counter");
    let _ = writeln!(
        out,
        "sbot_engine_tokens_total{{direction=\"input\"}} {}",
        metrics.tokens_input
    );
    let _ = writeln!(
        out,
        "sbot_engine_tokens_total{{direction=\"output\"}} {}",
        metrics.tokens_output
    );
    let _ = writeln!(
        out,
        "# HELP sbot_engine_cost_micros_total Model and tool cost in micro-USD."
    );
    let _ = writeln!(out, "# TYPE sbot_engine_cost_micros_total counter");
    let _ = writeln!(out, "sbot_engine_cost_micros_total {}", metrics.cost_micros);
    let _ = writeln!(
        out,
        "# HELP sbot_engine_queue_depth Tasks waiting for a worker permit."
    );
    let _ = writeln!(out, "# TYPE sbot_engine_queue_depth gauge");
    let _ = writeln!(out, "sbot_engine_queue_depth {}", metrics.queue_depth);
    let finished = metrics.runs_completed.saturating_add(metrics.runs_failed);
    let success_ratio = if finished == 0 {
        0.0
    } else {
        metrics.runs_completed as f64 / finished as f64
    };
    let _ = writeln!(
        out,
        "# HELP sbot_engine_task_success_ratio Completed over completed+failed runs."
    );
    let _ = writeln!(out, "# TYPE sbot_engine_task_success_ratio gauge");
    let _ = writeln!(out, "sbot_engine_task_success_ratio {success_ratio:.4}");

    Ok(out)
}

pub(crate) fn state_label(state: TaskState) -> &'static str {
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
    }
}

/// Keep label values on one line and free of Prometheus escaping surprises.
fn sanitize_label(value: &str) -> String {
    value
        .chars()
        .map(|character| match character {
            '"' | '\\' | '\n' | '\r' => '_',
            character if character.is_control() => '_',
            character => character,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_sanitized_and_stable() {
        assert_eq!(sanitize_label("0.1.0"), "0.1.0");
        assert_eq!(sanitize_label("a\"b\\c\nd"), "a_b_c_d");
        assert_eq!(state_label(TaskState::WaitingApproval), "waiting_approval");
    }
}
