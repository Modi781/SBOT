//! Hard deletion of a terminal task's owned data.
//!
//! `task.purge` is the data-subject deletion path for one task. It removes the
//! task projection, its runs, approvals, artifacts and receipt (all through
//! foreign-key cascades), plus task-scoped notifications and events. Audit rows
//! are deliberately retained: the audit chain is the accountability record and
//! must not be rewritten by a business-data deletion.
//!
//! Events are append-only at the schema level, enforced by the
//! `events_immutable_delete` trigger. The purge therefore drops that trigger
//! inside its single write transaction, deletes the task's events and recreates
//! the trigger before commit. SQLite DDL is transactional, so a failed purge
//! rolls the trigger back as well; no other writer can observe the gap.

use rusqlite::{Connection, params};
use sbot_domain::TaskId;
use serde::{Deserialize, Serialize};

use crate::codec;
use crate::tasks::fetch_task;
use crate::{Store, StoreError};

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
    let notification_ids = id_column(
        conn,
        "SELECT id FROM notifications
         WHERE workspace_id = ?2 AND json_extract(payload_json, '$.task_id') = ?1
         ORDER BY id",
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
    // Notification events are removed too: their payload embeds the
    // notification title/body, which must not outlive the task data.
    let notification_ids_json = serde_json::to_string(&notification_ids)?;

    conn.execute_batch("DROP TRIGGER IF EXISTS events_immutable_delete")?;
    let events = conn.execute(
        "DELETE FROM events
         WHERE workspace_id = ?1
           AND (
               aggregate_id = ?2
               OR aggregate_id IN (SELECT value FROM json_each(?3))
               OR aggregate_id IN (SELECT value FROM json_each(?4))
               OR aggregate_id IN (SELECT value FROM json_each(?5))
               OR json_extract(payload_json, '$.task_id') = ?2
           )",
        params![
            workspace_id.as_str(),
            task_id.as_str(),
            run_ids_json,
            approval_ids_json,
            notification_ids_json,
        ],
    )?;
    conn.execute_batch(EVENTS_IMMUTABLE_DELETE)?;

    conn.execute(
        "DELETE FROM notifications
         WHERE workspace_id = ?2 AND json_extract(payload_json, '$.task_id') = ?1",
        params![task_id.as_str(), workspace_id.as_str()],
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
