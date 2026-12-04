//! Integrity checks, online backups and projection rebuilds.
//!
//! The event log is the source of truth for task/run lifecycle state. The
//! `tasks` and `runs` tables are projections written in the same transaction
//! as each event. [`Store::rebuild_task_projections`] replays the log for one
//! workspace and repairs projection rows that no longer match.
//!
//! M1 does not apply time-based event pruning, so a workspace's log normally
//! contains the `task_created` / `run_started` events that a full rebuild
//! needs. The explicit `task.purge` deletion path is the only operation that
//! removes events, and it removes a whole task's event set; a rebuild never
//! mutates or deletes rows in `events`, and the append-only triggers guard
//! that invariant independently.

use std::path::Path;

use chrono::{DateTime, Utc};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use sbot_domain::{
    EventEnvelope, EventKind, Run, RunId, RunState, Task, TaskId, TaskReport, TaskState,
    WorkspaceId,
};
use serde::{Deserialize, Serialize};

use crate::codec;
use crate::rows;
use crate::{Store, StoreError};

/// Result of `PRAGMA quick_check` plus foreign key validation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntegrityReport {
    /// Joined `PRAGMA quick_check` rows; `"ok"` when the database is intact.
    pub quick_check: String,
    /// Number of rows returned by `PRAGMA foreign_key_check`.
    pub foreign_key_violations: usize,
    /// Highest applied migration version (`schema_migrations`).
    pub schema_version: i64,
    /// True when `quick_check` reports `ok` and no foreign key violations exist.
    pub ok: bool,
}

/// Counters produced by [`Store::rebuild_task_projections`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectionRebuildReport {
    /// Events read from the workspace log (all kinds, in `seq` order).
    pub scanned_events: u64,
    /// Task rows inserted or updated to match the log.
    pub repaired_tasks: u64,
    /// Run rows inserted or updated to match the log.
    pub repaired_runs: u64,
}

const TASK_COLUMNS: &str = "id, workspace_id, thread_id, title, state, mandate_json, \
                            policy_version, device_id, project_id, skill_id, bot_id, \
                            memory_mode, created_at, ended_at";
const RUN_COLUMNS: &str = "id, task_id, state, model, started_at, ended_at, report_json";

#[derive(Debug, Deserialize)]
struct TaskStatePayload {
    to: TaskState,
}

#[derive(Debug, Deserialize)]
struct RunStatePayload {
    run_id: RunId,
    to: RunState,
}

#[derive(Debug, Deserialize)]
struct TaskReportedPayload {
    run_id: RunId,
    report: TaskReport,
}

struct ProjectedTask {
    task: Task,
    state_changed_at: DateTime<Utc>,
}

struct ProjectedRun {
    run: Run,
    state_changed_at: DateTime<Utc>,
}

impl Store {
    /// Check the open database with `PRAGMA quick_check` and
    /// `PRAGMA foreign_key_check`.
    pub async fn integrity_check(&self) -> Result<IntegrityReport, StoreError> {
        self.with_read(integrity_check_conn).await
    }

    /// Open a database file read-only and run [`IntegrityReport`] checks.
    ///
    /// Used to validate backup files without creating or migrating them.
    pub fn check_database(path: impl AsRef<Path>) -> Result<IntegrityReport, StoreError> {
        let path = path.as_ref();
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        integrity_check_conn(&conn)
    }

    /// Write an online backup using `VACUUM INTO`, returning the byte size.
    ///
    /// Parent directories are created. An existing destination is rejected
    /// unless `allow_overwrite` is true. The resulting file is opened and
    /// checked with [`IntegrityReport`] before this method returns; a failed
    /// check removes the partial file and returns an error.
    pub async fn backup_to(
        &self,
        path: impl AsRef<Path>,
        allow_overwrite: bool,
    ) -> Result<u64, StoreError> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            std::fs::create_dir_all(parent)?;
        }
        if path.exists() {
            if !allow_overwrite {
                return Err(StoreError::Conflict(format!(
                    "backup destination already exists: {}",
                    path.display()
                )));
            }
            std::fs::remove_file(&path)?;
        }
        let target = path.to_string_lossy().into_owned();
        self.with_read(|conn| {
            // `VACUUM INTO` takes an expression; binding keeps the path safe
            // regardless of quotes or separators in it.
            conn.execute("VACUUM INTO ?1", params![target])?;
            Ok(())
        })
        .await?;

        let report = Self::check_database(&path)?;
        if !report.ok {
            let _ = std::fs::remove_file(&path);
            return Err(StoreError::Corrupt(format!(
                "backup {} failed integrity check: {} (foreign key violations: {})",
                path.display(),
                report.quick_check,
                report.foreign_key_violations
            )));
        }
        Ok(std::fs::metadata(&path)?.len())
    }

    /// List tasks in non-terminal states, in creation order.
    ///
    /// `workspace_id = None` returns unfinished tasks across all workspaces.
    pub async fn list_unfinished_tasks(
        &self,
        workspace_id: Option<WorkspaceId>,
    ) -> Result<Vec<Task>, StoreError> {
        self.with_read(|conn| match workspace_id {
            Some(workspace_id) => codec::query_vec(
                conn,
                &format!(
                    "SELECT {TASK_COLUMNS} FROM tasks
                     WHERE workspace_id = ?1
                       AND state NOT IN ('done', 'failed', 'cancelled', 'rejected')
                     ORDER BY created_at ASC, id ASC"
                ),
                params![workspace_id.as_str()],
                rows::task,
            ),
            None => codec::query_vec(
                conn,
                &format!(
                    "SELECT {TASK_COLUMNS} FROM tasks
                     WHERE state NOT IN ('done', 'failed', 'cancelled', 'rejected')
                     ORDER BY created_at ASC, id ASC"
                ),
                [],
                rows::task,
            ),
        })
        .await
    }

    /// List runs in non-terminal states, in start order.
    ///
    /// Runs have no workspace column; the optional filter joins `tasks`.
    pub async fn list_unfinished_runs(
        &self,
        workspace_id: Option<WorkspaceId>,
    ) -> Result<Vec<Run>, StoreError> {
        self.with_read(|conn| match workspace_id {
            Some(workspace_id) => codec::query_vec(
                conn,
                "SELECT runs.id, runs.task_id, runs.state, runs.model,
                        runs.started_at, runs.ended_at, runs.report_json
                 FROM runs
                 JOIN tasks ON tasks.id = runs.task_id
                 WHERE tasks.workspace_id = ?1
                   AND runs.state NOT IN ('completed', 'failed', 'cancelled')
                 ORDER BY runs.started_at ASC, runs.id ASC",
                params![workspace_id.as_str()],
                rows::run,
            ),
            None => codec::query_vec(
                conn,
                &format!(
                    "SELECT {RUN_COLUMNS} FROM runs
                     WHERE state NOT IN ('completed', 'failed', 'cancelled')
                     ORDER BY started_at ASC, id ASC"
                ),
                [],
                rows::run,
            ),
        })
        .await
    }

    /// Replay every event of a workspace in ascending `seq` order.
    ///
    /// Convenience wrapper around [`Store::replay_workspace_batched`] using a
    /// 1,000-event batch. Returns the number of events visited.
    pub async fn replay_workspace<F>(
        &self,
        workspace_id: WorkspaceId,
        visit: F,
    ) -> Result<u64, StoreError>
    where
        F: FnMut(&EventEnvelope) -> Result<(), StoreError>,
    {
        self.replay_workspace_batched(workspace_id, 1_000, visit)
            .await
    }

    /// Replay every event of a workspace in ascending `seq` order.
    ///
    /// Events are fetched in batches of `batch_size` (clamped to at least one)
    /// and handed to `visit`; the callback runs without holding the connection
    /// lock. Returns the number of events visited.
    pub async fn replay_workspace_batched<F>(
        &self,
        workspace_id: WorkspaceId,
        batch_size: usize,
        mut visit: F,
    ) -> Result<u64, StoreError>
    where
        F: FnMut(&EventEnvelope) -> Result<(), StoreError>,
    {
        let batch_size = batch_size.max(1);
        let mut after_seq = 0_u64;
        let mut visited = 0_u64;
        loop {
            let events = self
                .events_since(workspace_id, after_seq, batch_size)
                .await?;
            if events.is_empty() {
                return Ok(visited);
            }
            for event in &events {
                visit(event)?;
                visited += 1;
                after_seq = event.seq;
            }
            if events.len() < batch_size {
                return Ok(visited);
            }
        }
    }

    /// Rebuild the task/run projection of one workspace from its event log.
    ///
    /// `task_created`, `run_started`, `task_state_changed`, `run_state_changed`
    /// and `task_reported` events are folded into expected rows. Missing rows
    /// are inserted and mismatched rows updated inside one write transaction.
    /// Rows without corresponding events are left untouched; events are never
    /// modified or deleted.
    pub async fn rebuild_task_projections(
        &self,
        workspace_id: WorkspaceId,
    ) -> Result<ProjectionRebuildReport, StoreError> {
        self.with_write(|conn| rebuild_task_projections_tx(conn, workspace_id))
            .await
    }
}

fn integrity_check_conn(conn: &Connection) -> Result<IntegrityReport, StoreError> {
    let quick_check = {
        let mut stmt = conn.prepare("PRAGMA quick_check")?;
        let mut rows = stmt.query([])?;
        let mut messages = Vec::new();
        while let Some(row) = rows.next()? {
            messages.push(row.get::<_, String>(0)?);
        }
        if messages.is_empty() {
            "unknown".to_owned()
        } else {
            messages.join("; ")
        }
    };

    let foreign_key_violations = {
        let mut stmt = conn.prepare("PRAGMA foreign_key_check")?;
        let mut rows = stmt.query([])?;
        let mut count = 0_usize;
        while rows.next()?.is_some() {
            count += 1;
        }
        count
    };

    let schema_version: i64 = conn
        .query_row(
            "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
            [],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or(0);

    Ok(IntegrityReport {
        ok: quick_check == "ok" && foreign_key_violations == 0,
        quick_check,
        foreign_key_violations,
        schema_version,
    })
}

fn rebuild_task_projections_tx(
    conn: &Connection,
    workspace_id: WorkspaceId,
) -> Result<ProjectionRebuildReport, StoreError> {
    let events = codec::query_vec(
        conn,
        "SELECT id, v, workspace_id, seq, kind, aggregate_id, causation_id,
                correlation_id, payload_json, created_at
         FROM events
         WHERE workspace_id = ?1
         ORDER BY seq ASC",
        params![workspace_id.as_str()],
        rows::event,
    )?;

    let mut tasks: std::collections::BTreeMap<TaskId, ProjectedTask> =
        std::collections::BTreeMap::new();
    let mut runs: std::collections::BTreeMap<RunId, ProjectedRun> =
        std::collections::BTreeMap::new();

    for event in &events {
        match event.kind {
            EventKind::TaskCreated => {
                let task: Task = decode_payload(event, "task")?;
                tasks.insert(
                    task.id,
                    ProjectedTask {
                        task,
                        state_changed_at: event.ts,
                    },
                );
            }
            EventKind::RunStarted => {
                let run: Run = decode_payload(event, "run")?;
                runs.insert(
                    run.id,
                    ProjectedRun {
                        run,
                        state_changed_at: event.ts,
                    },
                );
            }
            EventKind::TaskStateChanged => {
                let payload: TaskStatePayload = decode_payload(event, "task_state_changed")?;
                let task_id = parse_aggregate_id::<TaskId>(event, "task")?;
                let projected = tasks.get_mut(&task_id).ok_or_else(|| {
                    StoreError::Corrupt(format!(
                        "task_state_changed for unknown task {task_id} at seq {}",
                        event.seq
                    ))
                })?;
                projected.task.state = payload.to;
                projected.task.ended_at = payload.to.is_terminal().then_some(event.ts);
                projected.state_changed_at = event.ts;
            }
            EventKind::RunStateChanged => {
                let payload: RunStatePayload = decode_payload(event, "run_state_changed")?;
                let projected = runs.get_mut(&payload.run_id).ok_or_else(|| {
                    StoreError::Corrupt(format!(
                        "run_state_changed for unknown run {} at seq {}",
                        payload.run_id, event.seq
                    ))
                })?;
                projected.run.state = payload.to;
                projected.run.ended_at = payload.to.is_terminal().then_some(event.ts);
                projected.state_changed_at = event.ts;
            }
            EventKind::TaskReported => {
                let payload: TaskReportedPayload = decode_payload(event, "task_reported")?;
                let projected = runs.get_mut(&payload.run_id).ok_or_else(|| {
                    StoreError::Corrupt(format!(
                        "task_reported for unknown run {} at seq {}",
                        payload.run_id, event.seq
                    ))
                })?;
                projected.run.report = Some(payload.report);
            }
            _ => {}
        }
    }

    let mut report = ProjectionRebuildReport {
        scanned_events: events.len() as u64,
        ..ProjectionRebuildReport::default()
    };
    for projected in tasks.values() {
        if repair_task(conn, projected)? {
            report.repaired_tasks += 1;
        }
    }
    for projected in runs.values() {
        if repair_run(conn, projected)? {
            report.repaired_runs += 1;
        }
    }
    Ok(report)
}

fn decode_payload<T: serde::de::DeserializeOwned>(
    event: &EventEnvelope,
    field: &'static str,
) -> Result<T, StoreError> {
    serde_json::from_value(event.payload.clone()).map_err(|err| {
        StoreError::Corrupt(format!(
            "invalid {field} payload at seq {}: {err}",
            event.seq
        ))
    })
}

fn parse_aggregate_id<T>(event: &EventEnvelope, kind: &'static str) -> Result<T, StoreError>
where
    T: std::str::FromStr<Err = sbot_domain::DomainError>,
{
    event.aggregate_id.parse().map_err(|err| {
        StoreError::Corrupt(format!(
            "invalid {kind} aggregate id `{}` at seq {}: {err}",
            event.aggregate_id, event.seq
        ))
    })
}

fn repair_task(conn: &Connection, projected: &ProjectedTask) -> Result<bool, StoreError> {
    let expected = &projected.task;
    // A project may have been deleted after the task_created event. The
    // foreign key nulls `tasks.project_id`; a rebuild must not resurrect a
    // dangling reference and fail the whole projection repair.
    let project_id = match expected.project_id {
        Some(id) => {
            let exists: i64 = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM projects WHERE id = ?1)",
                params![id.as_str()],
                |row| row.get(0),
            )?;
            (exists != 0).then_some(id)
        }
        None => None,
    };
    // A skill may have been purged with its source task after the
    // `task_created` event. The foreign key nulls `tasks.skill_id`; a rebuild
    // must follow the same rule instead of resurrecting a dangling reference.
    let skill_id = match expected.skill_id {
        Some(id) => {
            let exists: i64 = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM skills WHERE id = ?1)",
                params![id.as_str()],
                |row| row.get(0),
            )?;
            (exists != 0).then_some(id)
        }
        None => None,
    };
    let current = codec::query_opt(
        conn,
        &format!("SELECT {TASK_COLUMNS} FROM tasks WHERE id = ?1"),
        params![expected.id.as_str()],
        rows::task,
    )?;

    match current {
        None => {
            let mandate_json = codec::to_json(&expected.mandate, "task.mandate")?;
            let ended_at = terminal_ended_at(
                expected.state.is_terminal(),
                None,
                projected.state_changed_at,
            );
            conn.execute(
                "INSERT INTO tasks
                     (id, workspace_id, thread_id, title, state, mandate_json,
                      policy_version, device_id, project_id, skill_id, bot_id, memory_mode,
                      created_at, ended_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                params![
                    expected.id.as_str(),
                    expected.workspace_id.as_str(),
                    expected.thread_id.map(|id| id.as_str()),
                    &expected.title,
                    codec::wire(&expected.state)?,
                    mandate_json,
                    codec::to_i64(expected.policy_version, "task.policy_version")?,
                    expected.device_id.map(|id| id.as_str()),
                    project_id.map(|id| id.as_str()),
                    skill_id.map(|id| id.as_str()),
                    expected.bot_id.map(|id| id.as_str()),
                    codec::wire(&expected.memory_mode)?,
                    codec::millis(expected.created_at),
                    codec::opt_millis(ended_at),
                ],
            )?;
            Ok(true)
        }
        Some(current) => {
            let ended_consistent = if expected.state.is_terminal() {
                current.ended_at.is_some()
            } else {
                current.ended_at.is_none()
            };
            let matches = current.state == expected.state
                && current.thread_id == expected.thread_id
                && current.title == expected.title
                && current.mandate == expected.mandate
                && current.policy_version == expected.policy_version
                && current.device_id == expected.device_id
                && current.project_id == project_id
                && current.skill_id == skill_id
                && current.memory_mode == expected.memory_mode
                && current.created_at == expected.created_at
                && current.workspace_id == expected.workspace_id
                && ended_consistent;
            if matches {
                return Ok(false);
            }
            let ended_at = terminal_ended_at(
                expected.state.is_terminal(),
                current.ended_at,
                projected.state_changed_at,
            );
            let mandate_json = codec::to_json(&expected.mandate, "task.mandate")?;
            conn.execute(
                "UPDATE tasks
                 SET workspace_id = ?2, thread_id = ?3, title = ?4, state = ?5,
                     mandate_json = ?6, policy_version = ?7, device_id = ?8,
                     project_id = ?9, skill_id = ?10, memory_mode = ?11,
                     created_at = ?12, ended_at = ?13
                 WHERE id = ?1",
                params![
                    expected.id.as_str(),
                    expected.workspace_id.as_str(),
                    expected.thread_id.map(|id| id.as_str()),
                    &expected.title,
                    codec::wire(&expected.state)?,
                    mandate_json,
                    codec::to_i64(expected.policy_version, "task.policy_version")?,
                    expected.device_id.map(|id| id.as_str()),
                    project_id.map(|id| id.as_str()),
                    skill_id.map(|id| id.as_str()),
                    codec::wire(&expected.memory_mode)?,
                    codec::millis(expected.created_at),
                    codec::opt_millis(ended_at),
                ],
            )?;
            Ok(true)
        }
    }
}

fn repair_run(conn: &Connection, projected: &ProjectedRun) -> Result<bool, StoreError> {
    let expected = &projected.run;
    let current = codec::query_opt(
        conn,
        &format!("SELECT {RUN_COLUMNS} FROM runs WHERE id = ?1"),
        params![expected.id.as_str()],
        rows::run,
    )?;

    match current {
        None => {
            let report_json = match &expected.report {
                Some(report) => Some(codec::to_json(report, "run.report")?),
                None => None,
            };
            let ended_at = terminal_ended_at(
                expected.state.is_terminal(),
                None,
                projected.state_changed_at,
            );
            conn.execute(
                "INSERT INTO runs
                     (id, task_id, state, model, started_at, ended_at, report_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    expected.id.as_str(),
                    expected.task_id.as_str(),
                    codec::wire(&expected.state)?,
                    &expected.model,
                    codec::millis(expected.started_at),
                    codec::opt_millis(ended_at),
                    report_json,
                ],
            )?;
            Ok(true)
        }
        Some(current) => {
            let ended_consistent = if expected.state.is_terminal() {
                current.ended_at.is_some()
            } else {
                current.ended_at.is_none()
            };
            let matches = current.task_id == expected.task_id
                && current.state == expected.state
                && current.model == expected.model
                && current.started_at == expected.started_at
                && current.report == expected.report
                && ended_consistent;
            if matches {
                return Ok(false);
            }
            let ended_at = terminal_ended_at(
                expected.state.is_terminal(),
                current.ended_at,
                projected.state_changed_at,
            );
            let report_json = match &expected.report {
                Some(report) => Some(codec::to_json(report, "run.report")?),
                None => None,
            };
            conn.execute(
                "UPDATE runs
                 SET task_id = ?2, state = ?3, model = ?4, started_at = ?5,
                     ended_at = ?6, report_json = ?7
                 WHERE id = ?1",
                params![
                    expected.id.as_str(),
                    expected.task_id.as_str(),
                    codec::wire(&expected.state)?,
                    &expected.model,
                    codec::millis(expected.started_at),
                    codec::opt_millis(ended_at),
                    report_json,
                ],
            )?;
            Ok(true)
        }
    }
}

/// Preserve an existing terminal `ended_at`; otherwise use the timestamp of
/// the event that produced the terminal state.
fn terminal_ended_at(
    terminal: bool,
    current: Option<DateTime<Utc>>,
    state_changed_at: DateTime<Utc>,
) -> Option<DateTime<Utc>> {
    if terminal {
        current.or(Some(state_changed_at))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integrity_report_flags_foreign_key_violations() {
        let conn = Connection::open_in_memory().expect("connection");
        conn.execute_batch(
            "PRAGMA foreign_keys = OFF;
             CREATE TABLE parent (id TEXT PRIMARY KEY);
             CREATE TABLE child (id TEXT PRIMARY KEY,
                                 parent_id TEXT NOT NULL REFERENCES parent (id));
             CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY,
                                             applied_at INTEGER NOT NULL);
             INSERT INTO schema_migrations VALUES (4, 0);
             INSERT INTO child VALUES ('c1', 'missing');",
        )
        .expect("schema");
        let report = integrity_check_conn(&conn).expect("check");
        assert_eq!(report.quick_check, "ok");
        assert_eq!(report.foreign_key_violations, 1);
        assert!(!report.ok);
        assert_eq!(report.schema_version, 4);
    }
}
