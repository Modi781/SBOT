//! Hard deletion of a terminal task's owned data and of a whole workspace.
//!
//! `task.purge` is the data-subject deletion path for one task. It removes the
//! task projection, its runs, approvals, artifacts and receipt (all through
//! foreign-key cascades), plus task-scoped notifications and events. Audit rows
//! are deliberately retained: the audit chain is the accountability record and
//! must not be rewritten by a business-data deletion.
//!
//! `workspace.purge` is the stronger workspace-level deletion path. It refuses
//! workspaces with non-terminal tasks, removes every workspace-owned row and,
//! unlike `task.purge`, also deletes the workspace's audit rows and retention
//! anchor so no business metadata survives. When the purged workspace was the
//! last one, a fresh empty default workspace is created in the same
//! transaction so the daemon always has a workspace to operate on.
//!
//! Events are append-only at the schema level, enforced by the
//! `events_immutable_delete` trigger. Both purges therefore drop that trigger
//! inside their single write transaction, delete the owned events and recreate
//! the trigger before commit. SQLite DDL is transactional, so a failed purge
//! rolls the trigger back as well; no other writer can observe the gap.

use rusqlite::{Connection, params};
use sbot_domain::{EventKind, TaskId, TaskState, Workspace, WorkspaceId};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::codec;
use crate::rows;
use crate::tasks::fetch_task;
use crate::{Store, StoreError, append_event_tx};

/// Counts of rows and events removed by [`Store::purge_task`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskPurgeReport {
    pub task_id: TaskId,
    pub runs: u64,
    pub approvals: u64,
    pub artifacts: u64,
    pub receipts: u64,
    pub events: u64,
    pub notifications: u64,
}

/// Counts of rows removed by [`Store::purge_workspace`].
///
/// `new_default_workspace` is set when the purged workspace was the last one
/// and a fresh empty workspace was created to replace it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspacePurgeReport {
    pub workspace_id: WorkspaceId,
    pub name: String,
    pub tasks: u64,
    pub runs: u64,
    pub approvals: u64,
    pub artifacts: u64,
    pub receipts: u64,
    pub memories: u64,
    pub context_packs: u64,
    pub channels: u64,
    pub devices: u64,
    pub events: u64,
    pub audit_entries: u64,
    pub new_default_workspace: Option<WorkspaceId>,
}

/// Exact trigger definition from `migrations/sqlite/0001_init.sql`.
const EVENTS_IMMUTABLE_DELETE: &str = "CREATE TRIGGER IF NOT EXISTS events_immutable_delete
     BEFORE DELETE ON events BEGIN
         SELECT RAISE (ABORT, 'events are immutable');
     END;";

impl Store {
    /// Permanently delete a terminal task and the data owned by it.
    ///
    /// A missing task returns [`StoreError::NotFound`]; a task in a
    /// non-terminal state returns [`StoreError::Conflict`] so callers must stop
    /// it first. Audit entries (and their `audit_recorded` events) are never
    /// removed. Context packs are workspace-level records even when attached to
    /// a task and therefore survive; only the task row disappears.
    pub async fn purge_task(&self, task_id: TaskId) -> Result<TaskPurgeReport, StoreError> {
        self.with_write(move |conn| purge_task_tx(conn, task_id))
            .await
    }

    /// Permanently delete a workspace and every row owned by it.
    ///
    /// A missing workspace returns [`StoreError::NotFound`]. A workspace with
    /// any non-terminal task returns [`StoreError::Conflict`] so callers must
    /// stop those tasks first.
    ///
    /// Foreign-key cascades remove tasks, runs, approvals, artifacts, receipts,
    /// notifications, memories, channels, threads, triggers, devices, members,
    /// delegations, outbox rows, subscriptions, watches and watch hits.
    /// `context_packs`,
    /// `audit_log` and `audit_anchors` have no workspace foreign key and are
    /// deleted explicitly, together with the append-only event log. When the
    /// workspace was the last one, a new empty default workspace is inserted
    /// and a `workspace_created` event is appended in the same transaction.
    pub async fn purge_workspace(
        &self,
        workspace_id: WorkspaceId,
    ) -> Result<WorkspacePurgeReport, StoreError> {
        self.with_write(move |conn| purge_workspace_tx(conn, workspace_id))
            .await
    }
}

fn purge_task_tx(conn: &Connection, task_id: TaskId) -> Result<TaskPurgeReport, StoreError> {
    let task = fetch_task(conn, task_id)?;
    if !task.state.is_terminal() {
        return Err(StoreError::Conflict(
            "cannot purge a non-terminal task".to_owned(),
        ));
    }
    let workspace_id = task.workspace_id;

    let run_ids = id_column(
        conn,
        "SELECT id FROM runs WHERE task_id = ?1 ORDER BY id",
        params![task_id.as_str()],
    )?;
    let approval_ids = id_column(
        conn,
        "SELECT id FROM approvals WHERE task_id = ?1 ORDER BY id",
        params![task_id.as_str()],
    )?;
    let artifact_ids = id_column(
        conn,
        "SELECT id FROM artifacts WHERE task_id = ?1 ORDER BY id",
        params![task_id.as_str()],
    )?;
    let notification_ids = id_column(
        conn,
        "SELECT id FROM notifications
         WHERE workspace_id = ?2 AND json_extract(payload_json, '$.task_id') = ?1
         ORDER BY id",
        params![task_id.as_str(), workspace_id.as_str()],
    )?;
    // Skills reference their source task without a foreign key; purge them
    // explicitly so derived arguments do not outlive the task they came from.
    let skill_ids = id_column(
        conn,
        "SELECT id FROM skills WHERE workspace_id = ?2 AND source_task_id = ?1 ORDER BY id",
        params![task_id.as_str(), workspace_id.as_str()],
    )?;
    let artifacts = count(
        conn,
        "SELECT COUNT(*) FROM artifacts WHERE task_id = ?1",
        task_id,
    )?;
    let receipts = count(
        conn,
        "SELECT COUNT(*) FROM receipts WHERE task_id = ?1",
        task_id,
    )?;

    let run_ids_json = serde_json::to_string(&run_ids)?;
    let approval_ids_json = serde_json::to_string(&approval_ids)?;
    let artifact_ids_json = serde_json::to_string(&artifact_ids)?;
    // Notification events are removed too: their payload embeds the
    // notification title/body, which must not outlive the task data.
    let notification_ids_json = serde_json::to_string(&notification_ids)?;
    let skill_ids_json = serde_json::to_string(&skill_ids)?;
    // Project-item events for the task, its artifacts and its decisions carry
    // only the attributed item id, so they are removed through one combined
    // list.
    let mut attributed_item_ids = vec![task_id.to_string()];
    attributed_item_ids.extend(artifact_ids.iter().cloned());
    attributed_item_ids.extend(approval_ids.iter().cloned());
    let attributed_item_ids_json = serde_json::to_string(&attributed_item_ids)?;

    conn.execute_batch("DROP TRIGGER IF EXISTS events_immutable_delete")?;
    let events = conn.execute(
        "DELETE FROM events
         WHERE workspace_id = ?1
           AND (
               aggregate_id = ?2
               OR aggregate_id IN (SELECT value FROM json_each(?3))
               OR aggregate_id IN (SELECT value FROM json_each(?4))
               OR aggregate_id IN (SELECT value FROM json_each(?5))
               OR aggregate_id IN (SELECT value FROM json_each(?7))
               OR json_extract(payload_json, '$.task_id') = ?2
               OR (kind = 'project_item_added'
                   AND json_extract(payload_json, '$.item_id')
                       IN (SELECT value FROM json_each(?6)))
           )",
        params![
            workspace_id.as_str(),
            task_id.as_str(),
            run_ids_json,
            approval_ids_json,
            notification_ids_json,
            attributed_item_ids_json,
            skill_ids_json,
        ],
    )?;
    conn.execute_batch(EVENTS_IMMUTABLE_DELETE)?;

    conn.execute(
        "DELETE FROM skills WHERE workspace_id = ?2 AND source_task_id = ?1",
        params![task_id.as_str(), workspace_id.as_str()],
    )?;

    conn.execute(
        "DELETE FROM notifications
         WHERE workspace_id = ?2 AND json_extract(payload_json, '$.task_id') = ?1",
        params![task_id.as_str(), workspace_id.as_str()],
    )?;

    // Attribution rows for the purged task and its deleted executions
    // (artifacts, decisions) must not outlive it; thread and context-pack rows
    // are project metadata and stay.
    conn.execute(
        "DELETE FROM project_items
         WHERE workspace_id = ?4
           AND (
               (kind = 'task' AND item_id = ?1)
               OR (kind = 'artifact'
                   AND item_id IN (SELECT value FROM json_each(?2)))
               OR (kind = 'decision'
                   AND item_id IN (SELECT value FROM json_each(?3)))
           )",
        params![
            task_id.as_str(),
            artifact_ids_json,
            approval_ids_json,
            workspace_id.as_str(),
        ],
    )?;

    let deleted = conn.execute("DELETE FROM tasks WHERE id = ?1", params![task_id.as_str()])?;
    if deleted == 0 {
        return Err(StoreError::NotFound {
            kind: "task",
            id: task_id.to_string(),
        });
    }

    Ok(TaskPurgeReport {
        task_id,
        runs: len_u64(run_ids.len())?,
        approvals: len_u64(approval_ids.len())?,
        artifacts,
        receipts,
        events: len_u64(events)?,
        notifications: len_u64(notification_ids.len())?,
    })
}

fn purge_workspace_tx(
    conn: &Connection,
    workspace_id: WorkspaceId,
) -> Result<WorkspacePurgeReport, StoreError> {
    let workspace = codec::query_opt(
        conn,
        "SELECT id, name, settings_json, created_at FROM workspaces WHERE id = ?1",
        params![workspace_id.as_str()],
        rows::workspace,
    )?
    .ok_or_else(|| StoreError::NotFound {
        kind: "workspace",
        id: workspace_id.to_string(),
    })?;

    // Decode every state so corrupt rows surface as Corrupt instead of being
    // treated as terminal. The caller must stop tasks before purging.
    let states = codec::query_vec(
        conn,
        "SELECT state FROM tasks WHERE workspace_id = ?1",
        params![workspace_id.as_str()],
        |row| Ok(row.get::<_, String>(0)?),
    )?;
    for state in states {
        if !codec::decode_wire::<TaskState>(&state, "task.state")?.is_terminal() {
            return Err(StoreError::Conflict(
                "workspace has non-terminal tasks".to_owned(),
            ));
        }
    }

    let tasks = count_workspace(
        conn,
        "SELECT COUNT(*) FROM tasks WHERE workspace_id = ?1",
        workspace_id,
    )?;
    let runs = count_workspace(
        conn,
        "SELECT COUNT(*) FROM runs
         JOIN tasks ON tasks.id = runs.task_id
         WHERE tasks.workspace_id = ?1",
        workspace_id,
    )?;
    let approvals = count_workspace(
        conn,
        "SELECT COUNT(*) FROM approvals WHERE workspace_id = ?1",
        workspace_id,
    )?;
    let artifacts = count_workspace(
        conn,
        "SELECT COUNT(*) FROM artifacts
         JOIN tasks ON tasks.id = artifacts.task_id
         WHERE tasks.workspace_id = ?1",
        workspace_id,
    )?;
    let receipts = count_workspace(
        conn,
        "SELECT COUNT(*) FROM receipts WHERE workspace_id = ?1",
        workspace_id,
    )?;
    let memories = count_workspace(
        conn,
        "SELECT COUNT(*) FROM memories WHERE workspace_id = ?1",
        workspace_id,
    )?;
    let context_packs = count_workspace(
        conn,
        "SELECT COUNT(*) FROM context_packs WHERE workspace_id = ?1",
        workspace_id,
    )?;
    let channels = count_workspace(
        conn,
        "SELECT COUNT(*) FROM channels WHERE workspace_id = ?1",
        workspace_id,
    )?;
    let devices = count_workspace(
        conn,
        "SELECT COUNT(*) FROM devices WHERE workspace_id = ?1",
        workspace_id,
    )?;
    let events = count_workspace(
        conn,
        "SELECT COUNT(*) FROM events WHERE workspace_id = ?1",
        workspace_id,
    )?;
    let audit_entries = count_workspace(
        conn,
        "SELECT COUNT(*) FROM audit_log WHERE workspace_id = ?1",
        workspace_id,
    )?;

    // The trigger drop and recreate run in this transaction. If any later
    // statement fails, SQLite rolls the DDL back with the deletes.
    conn.execute_batch("DROP TRIGGER IF EXISTS events_immutable_delete")?;
    conn.execute(
        "DELETE FROM events WHERE workspace_id = ?1",
        params![workspace_id.as_str()],
    )?;
    conn.execute_batch(EVENTS_IMMUTABLE_DELETE)?;

    // These tables have no foreign key to workspaces.
    conn.execute(
        "DELETE FROM context_packs WHERE workspace_id = ?1",
        params![workspace_id.as_str()],
    )?;
    conn.execute(
        "DELETE FROM audit_log WHERE workspace_id = ?1",
        params![workspace_id.as_str()],
    )?;
    conn.execute(
        "DELETE FROM audit_anchors WHERE workspace_id = ?1",
        params![workspace_id.as_str()],
    )?;

    let deleted = conn.execute(
        "DELETE FROM workspaces WHERE id = ?1",
        params![workspace_id.as_str()],
    )?;
    if deleted == 0 {
        return Err(StoreError::NotFound {
            kind: "workspace",
            id: workspace_id.to_string(),
        });
    }

    let remaining: i64 = conn.query_row("SELECT COUNT(*) FROM workspaces", [], |row| row.get(0))?;
    let remaining = codec::to_u64(remaining, "workspace count")?;
    let new_default_workspace = if remaining == 0 {
        let fresh = Workspace {
            id: WorkspaceId::new(),
            name: "Default".to_owned(),
            settings: json!({}),
            created_at: codec::now_millis(),
        };
        let settings_json = codec::to_json(&fresh.settings, "workspace.settings")?;
        conn.execute(
            "INSERT INTO workspaces (id, name, settings_json, created_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![
                fresh.id.as_str(),
                &fresh.name,
                settings_json,
                codec::millis(fresh.created_at),
            ],
        )?;
        append_event_tx(
            conn,
            fresh.id,
            EventKind::WorkspaceCreated,
            fresh.id.as_str(),
            codec::to_value(&fresh, "workspace")?,
        )?;
        Some(fresh.id)
    } else {
        None
    };

    Ok(WorkspacePurgeReport {
        workspace_id,
        name: workspace.name,
        tasks,
        runs,
        approvals,
        artifacts,
        receipts,
        memories,
        context_packs,
        channels,
        devices,
        events,
        audit_entries,
        new_default_workspace,
    })
}

fn count_workspace(
    conn: &Connection,
    sql: &str,
    workspace_id: WorkspaceId,
) -> Result<u64, StoreError> {
    let value: i64 = conn.query_row(sql, params![workspace_id.as_str()], |row| row.get(0))?;
    codec::to_u64(value, "workspace purge row count")
}

fn id_column<P: rusqlite::Params>(
    conn: &Connection,
    sql: &str,
    params: P,
) -> Result<Vec<String>, StoreError> {
    codec::query_vec(conn, sql, params, |row| Ok(row.get(0)?))
}

fn count(conn: &Connection, sql: &str, task_id: TaskId) -> Result<u64, StoreError> {
    let value: i64 = conn.query_row(sql, params![task_id.as_str()], |row| row.get(0))?;
    codec::to_u64(value, "purge row count")
}

fn len_u64(len: usize) -> Result<u64, StoreError> {
    u64::try_from(len).map_err(|_| StoreError::Corrupt("purge count overflow".to_owned()))
}
