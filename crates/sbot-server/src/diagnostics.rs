//! Redacted diagnostics bundle export.
//!
//! The bundle is built from allowlisted aggregates only. It must never contain
//! the local token, pairing tokens, provider keys, task titles/inputs,
//! notification titles/bodies, memory content, headers or environment values.
//! After serialization the whole document is scanned for the local token and
//! the export fails closed when a match is found.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use chrono::Utc;
use serde_json::{Map, Value, json};

use sbot_domain::{ApprovalState, NotificationState, TaskState, WorkspaceId};
use sbot_protocol::RpcError;
use sbot_protocol::app_codes;
use sbot_protocol::params::DiagnosticsExportResult;
use sbot_store::StoreError;

use crate::metrics::state_label;
use crate::server::ServerState;

/// Bound on events inspected for the kind histogram.
const EVENT_SCAN_LIMIT: usize = 10_000;
/// Bound on tasks inspected for the per-state histogram.
const TASK_SCAN_LIMIT: usize = 10_000;

/// Build and atomically write a redacted diagnostics bundle.
pub(crate) async fn export(
    state: &ServerState,
    workspace_id: WorkspaceId,
    raw_path: &str,
) -> Result<DiagnosticsExportResult, RpcError> {
    let path = validate_destination(raw_path)?;

    let generated_at = Utc::now();
    let workspaces = state.store.list_workspaces().await.map_err(store_failure)?;

    let mut tasks_total = 0u64;
    let mut events_total = 0u64;
    let mut approvals_total = 0u64;
    let mut notifications_pending = 0u64;
    let mut latest_seq = 0u64;
    let mut latest_seq_by_workspace = Vec::new();
    let mut task_counts: BTreeMap<&'static str, u64> = all_task_states()
        .into_iter()
        .map(|state| (state_label(state), 0u64))
        .collect();
    let mut notifications_total = 0u64;
    let mut notification_counts: BTreeMap<&'static str, u64> = all_notification_states()
        .into_iter()
        .map(|state| (notification_state_label(state), 0u64))
        .collect();
    let mut pending_approvals = 0u64;
    let mut audit_entries = 0u64;
    let mut event_kinds: BTreeMap<String, u64> = BTreeMap::new();

    for workspace in &workspaces {
        let stats = state
            .store
            .stats(workspace.id)
            .await
            .map_err(store_failure)?;
        tasks_total += stats.tasks;
        events_total += stats.events;
        approvals_total += stats.approvals;
        notifications_pending += stats.pending_notifications;

        let workspace_seq = state
            .store
            .latest_seq(workspace.id)
            .await
            .map_err(store_failure)?;
        latest_seq = latest_seq.max(workspace_seq);
        latest_seq_by_workspace.push(json!({
            "workspace_id": workspace.id,
            "latest_seq": workspace_seq,
        }));

        pending_approvals += state
            .store
            .list_approvals(workspace.id, Some(ApprovalState::Pending))
            .await
            .map_err(store_failure)?
            .len() as u64;

        for task in state
            .store
            .list_tasks(workspace.id, None, TASK_SCAN_LIMIT)
            .await
            .map_err(store_failure)?
        {
            *task_counts.entry(state_label(task.state)).or_insert(0) += 1;
        }

        for notification in state
            .store
            .list_notifications(workspace.id, true)
            .await
            .map_err(store_failure)?
        {
            notifications_total += 1;
            *notification_counts
                .entry(notification_state_label(notification.state))
                .or_insert(0) += 1;
        }

        audit_entries += state
            .store
            .list_audit(workspace.id, usize::MAX)
            .await
            .map_err(store_failure)?
            .len() as u64;

        for event in state
            .store
            .events_since(workspace.id, 0, EVENT_SCAN_LIMIT)
            .await
            .map_err(store_failure)?
        {
            *event_kinds
                .entry(event.kind.as_str().to_owned())
                .or_insert(0) += 1;
        }
    }

    let workspace_list = workspaces
        .iter()
        .map(|workspace| json!({"id": workspace.id, "name": workspace.name}))
        .collect::<Vec<_>>();

    let engine = match state.engine.watchdog_status().await {
        Ok(snapshot) => json!({
            "available": true,
            "running": snapshot.running,
            "last_tick_at": snapshot.last_tick_at,
            "active_runs": snapshot.active_runs,
            "alerts": snapshot.alerts.len(),
        }),
        Err(error) => {
            tracing::warn!(error = %error, "watchdog status unavailable for diagnostics");
            json!({
                "available": false,
                "running": false,
                "last_tick_at": null,
                "active_runs": 0,
                "alerts": 0,
            })
        }
    };

    // Policy version only: the policy body may contain user configuration.
    let policy = match state.store.get_settings(workspace_id).await {
        Ok(settings) => {
            let version = settings
                .get("policy")
                .and_then(|policy| policy.get("version"))
                .and_then(Value::as_u64)
                .unwrap_or_else(|| sbot_policy::PolicyConfig::default().version);
            Some(json!({ "version": version }))
        }
        Err(error) => {
            tracing::warn!(error = %error, "policy settings unavailable for diagnostics");
            None
        }
    };

    let mut bundle = Map::new();
    let mut sections = vec!["build", "store", "engine"];
    bundle.insert("generated_at".to_owned(), json!(generated_at));
    bundle.insert(
        "build".to_owned(),
        json!({
            "version": env!("CARGO_PKG_VERSION"),
            "protocol_version": sbot_protocol::PROTOCOL_VERSION,
            "uptime_secs": state.started_at.elapsed().as_secs(),
            "bind": state.bind.to_string(),
            "tls": state.tls,
            "model_name": state.model_name,
            "public_endpoint": state.public_endpoint,
        }),
    );
    bundle.insert(
        "store".to_owned(),
        json!({
            "stats": {
                "tasks": tasks_total,
                "events": events_total,
                "approvals": approvals_total,
                "pending_notifications": notifications_pending,
            },
            "latest_seq": latest_seq,
            "latest_seq_by_workspace": latest_seq_by_workspace,
            "workspaces": workspace_list,
            "tasks_by_state": task_counts,
            "pending_approvals": pending_approvals,
            "notifications": {
                "total": notifications_total,
                "by_state": notification_counts,
            },
            "audit_entries": audit_entries,
        }),
    );
    bundle.insert("engine".to_owned(), engine);
    if let Some(policy) = policy {
        bundle.insert("policy".to_owned(), policy);
        sections.push("policy");
    }
    sections.push("events");
    bundle.insert(
        "events".to_owned(),
        json!({
            "total": events_total,
            "latest_seq": latest_seq,
            "kinds": event_kinds,
        }),
    );

    let document = Value::Object(bundle);
    let local_token = state.authorizer.local_token();
    if !local_token.is_empty() && value_contains(&document, local_token) {
        tracing::error!("diagnostics bundle contained the local token; refusing to write");
        return Err(redaction_failure());
    }
    let bytes = serde_json::to_vec_pretty(&document)
        .map_err(|_| RpcError::new(app_codes::INTERNAL, "internal_error"))?;
    if !local_token.is_empty() && String::from_utf8_lossy(&bytes).contains(local_token) {
        tracing::error!(
            "serialized diagnostics bundle contained the local token; refusing to write"
        );
        return Err(redaction_failure());
    }

    let written_path = path.to_string_lossy().into_owned();
    let byte_count = bytes.len() as u64;
    let write_path = path.clone();
    match tokio::task::spawn_blocking(move || write_atomic(&write_path, &bytes)).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => {
            tracing::warn!(kind = ?error.kind(), "diagnostics bundle write failed");
            return Err(RpcError::new(
                app_codes::INTERNAL,
                "diagnostics_write_failed",
            ));
        }
        Err(_) => return Err(RpcError::new(app_codes::INTERNAL, "internal_error")),
    }

    Ok(DiagnosticsExportResult {
        path: written_path,
        bytes: byte_count,
        generated_at,
        sections: sections.into_iter().map(str::to_owned).collect(),
    })
}

fn validate_destination(raw: &str) -> Result<PathBuf, RpcError> {
    if raw.trim().is_empty() {
        return Err(invalid_path());
    }
    let path = PathBuf::from(raw);
    if path.file_name().is_none() || path.is_dir() {
        return Err(invalid_path());
    }
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    match std::fs::metadata(parent) {
        Ok(metadata) if metadata.is_dir() => Ok(path),
        _ => Err(invalid_path()),
    }
}

/// Write through a sibling temporary file and rename, so readers never see a
/// partial bundle. The temporary file is created with mode 0600 on Unix.
fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let temporary = parent.join(format!(".sbot-diagnostics-{}.tmp", ulid::Ulid::new()));

    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }

    let result = (|| {
        let mut file = options.open(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temporary, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

fn value_contains(value: &Value, needle: &str) -> bool {
    match value {
        Value::String(text) => text.contains(needle),
        Value::Array(items) => items.iter().any(|item| value_contains(item, needle)),
        Value::Object(entries) => entries
            .iter()
            .any(|(key, value)| key.contains(needle) || value_contains(value, needle)),
        _ => false,
    }
}

fn all_task_states() -> [TaskState; 10] {
    [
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
    ]
}

fn notification_state_label(state: NotificationState) -> &'static str {
    match state {
        NotificationState::Queued => "queued",
        NotificationState::Delivered => "delivered",
        NotificationState::Read => "read",
        NotificationState::Snoozed => "snoozed",
        NotificationState::Dismissed => "dismissed",
    }
}

fn all_notification_states() -> [NotificationState; 5] {
    [
        NotificationState::Queued,
        NotificationState::Delivered,
        NotificationState::Read,
        NotificationState::Snoozed,
        NotificationState::Dismissed,
    ]
}

fn invalid_path() -> RpcError {
    RpcError::new(app_codes::BAD_PARAMS, "invalid_path")
}

fn redaction_failure() -> RpcError {
    RpcError::new(app_codes::INTERNAL, "diagnostics_redaction_failed")
}

/// Store failures are logged locally and never echoed to the caller.
fn store_failure(error: StoreError) -> RpcError {
    tracing::warn!(error = %error, "diagnostics store query failed");
    RpcError::new(app_codes::INTERNAL, "internal_error")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redaction_scan_walks_objects_and_arrays() {
        let value = json!({
            "ok": ["fine"],
            "nested": {"text": "super-secret-token"},
        });
        assert!(value_contains(&value, "super-secret-token"));
        assert!(!value_contains(&value, "missing-token"));
    }

    #[test]
    fn destination_validation_rejects_missing_parents_and_directories() {
        assert!(validate_destination("").is_err());
        assert!(validate_destination("/").is_err());
        assert!(validate_destination("/definitely/not/a/real/parent/bundle.json").is_err());
        assert!(validate_destination(".").is_err());
    }
}
