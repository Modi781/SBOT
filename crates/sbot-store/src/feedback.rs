//! Feedback capture: ratings, corrections and remember/forget signals.
//!
//! This module records user intent and the review outcome. Processing feedback
//! never changes policy, rules or long-term memory; it only transitions the
//! record and stores provenance for a candidate memory reviewed separately.

use chrono::{DateTime, Utc};
use rusqlite::params;
use sbot_domain::{EventKind, Feedback, FeedbackId, FeedbackState, TaskId, WorkspaceId};
use serde_json::{Map, Value};

use crate::codec;
use crate::tasks::{fetch_run, fetch_task};
use crate::{Store, StoreError, append_event_tx};

const COLUMNS: &str = "id, workspace_id, task_id, run_id, kind, comment, created_by, \
                       created_at, state, processed_at, metadata_json";

/// Maximum rows returned by `feedback.list`, regardless of the requested limit.
pub const FEEDBACK_LIST_MAX: usize = 500;

fn row(row: &rusqlite::Row<'_>) -> Result<Feedback, StoreError> {
    let id: String = row.get("id")?;
    let workspace_id: String = row.get("workspace_id")?;
    let task_id: Option<String> = row.get("task_id")?;
    let run_id: Option<String> = row.get("run_id")?;
    let kind: String = row.get("kind")?;
    let state: String = row.get("state")?;
    let metadata_json: String = row.get("metadata_json")?;
    Ok(Feedback {
        id: codec::parse_id(&id, "feedback")?,
        workspace_id: codec::parse_id(&workspace_id, "workspace")?,
        task_id: codec::parse_opt_id(task_id, "task")?,
        run_id: codec::parse_opt_id(run_id, "run")?,
        kind: codec::decode_wire(&kind, "feedback.kind")?,
        comment: row.get("comment")?,
        created_by: row.get("created_by")?,
        created_at: codec::time(row.get("created_at")?),
        state: codec::decode_wire(&state, "feedback.state")?,
        processed_at: codec::opt_time(row.get("processed_at")?),
        metadata: codec::from_json(&metadata_json, "feedback.metadata")?,
    })
}

fn fetch(conn: &rusqlite::Connection, id: FeedbackId) -> Result<Feedback, StoreError> {
    codec::query_opt(
        conn,
        &format!("SELECT {COLUMNS} FROM feedback WHERE id = ?1"),
        params![id.as_str()],
        row,
    )?
    .ok_or_else(|| StoreError::NotFound {
        kind: "feedback",
        id: id.to_string(),
    })
}

impl Store {
    /// Insert a feedback record and emit `feedback_recorded`.
    ///
    /// The workspace must exist and an optional task/run must belong to it.
    /// `task_id` and `run_id` are validated independently so feedback cannot
    /// cross workspace boundaries through either reference.
    pub async fn create_feedback(&self, feedback: Feedback) -> Result<Feedback, StoreError> {
        if feedback.created_by.trim().is_empty() {
            return Err(StoreError::Validation(
                "feedback.created_by must not be empty".to_owned(),
            ));
        }
        let feedback = Feedback {
            created_at: codec::truncate(feedback.created_at),
            processed_at: codec::opt_truncate(feedback.processed_at),
            ..feedback
        };
        self.with_write(move |conn| {
            let workspace_exists: i64 = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM workspaces WHERE id = ?1)",
                params![feedback.workspace_id.as_str()],
                |row| row.get(0),
            )?;
            if workspace_exists == 0 {
                return Err(StoreError::NotFound {
                    kind: "workspace",
                    id: feedback.workspace_id.to_string(),
                });
            }
            if let Some(task_id) = feedback.task_id {
                ensure_task_in_workspace(conn, task_id, feedback.workspace_id)?;
            }
            if let Some(run_id) = feedback.run_id {
                let run = fetch_run(conn, run_id)?;
                if let Some(task_id) = feedback.task_id
                    && task_id != run.task_id
                {
                    return Err(StoreError::Conflict(format!(
                        "run {run_id} belongs to task {}, not {task_id}",
                        run.task_id
                    )));
                }
                ensure_task_in_workspace(conn, run.task_id, feedback.workspace_id)?;
            }

            let metadata_json = codec::to_json(&feedback.metadata, "feedback.metadata")?;
            conn.execute(
                "INSERT INTO feedback
                     (id, workspace_id, task_id, run_id, kind, comment, created_by,
                      created_at, state, processed_at, metadata_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    feedback.id.as_str(),
                    feedback.workspace_id.as_str(),
                    feedback.task_id.map(|id| id.as_str()),
                    feedback.run_id.map(|id| id.as_str()),
                    codec::wire(&feedback.kind)?,
                    feedback.comment.as_deref(),
                    &feedback.created_by,
                    codec::millis(feedback.created_at),
                    codec::wire(&feedback.state)?,
                    codec::opt_millis(feedback.processed_at),
                    metadata_json,
                ],
            )
            .map_err(|error| {
                codec::conflict(error, format!("feedback already exists: {}", feedback.id))
            })?;
            append_event_tx(
                conn,
                feedback.workspace_id,
                EventKind::FeedbackRecorded,
                feedback.id.as_str(),
                codec::to_value(&feedback, "feedback")?,
            )?;
            Ok(feedback)
        })
        .await
    }

    /// List feedback in a workspace, newest first.
    ///
    /// Filtering by task is optional; the result is capped at
    /// [`FEEDBACK_LIST_MAX`] rows.
    pub async fn list_feedback(
        &self,
        workspace_id: WorkspaceId,
        task_id: Option<TaskId>,
        limit: usize,
    ) -> Result<Vec<Feedback>, StoreError> {
        let limit = codec::sql_limit(limit.min(FEEDBACK_LIST_MAX));
        self.with_read(|conn| match task_id {
            Some(task_id) => codec::query_vec(
                conn,
                &format!(
                    "SELECT {COLUMNS} FROM feedback
                     WHERE workspace_id = ?1 AND task_id = ?2
                     ORDER BY created_at DESC, id DESC LIMIT ?3"
                ),
                params![workspace_id.as_str(), task_id.as_str(), limit],
                row,
            ),
            None => codec::query_vec(
                conn,
                &format!(
                    "SELECT {COLUMNS} FROM feedback
                     WHERE workspace_id = ?1
                     ORDER BY created_at DESC, id DESC LIMIT ?2"
                ),
                params![workspace_id.as_str(), limit],
                row,
            ),
        })
        .await
    }

    /// Update the processing state and emit `feedback_updated`.
    ///
    /// `processed_at` is supplied by the caller so the protocol layer controls
    /// whether a state change counts as review completion.
    pub async fn update_feedback_state(
        &self,
        id: FeedbackId,
        state: FeedbackState,
        processed_at: Option<DateTime<Utc>>,
    ) -> Result<Feedback, StoreError> {
        let processed_at = codec::opt_truncate(processed_at);
        self.with_write(move |conn| {
            let feedback = fetch(conn, id)?;
            conn.execute(
                "UPDATE feedback SET state = ?2, processed_at = ?3 WHERE id = ?1",
                params![
                    id.as_str(),
                    codec::wire(&state)?,
                    codec::opt_millis(processed_at),
                ],
            )?;
            let updated = Feedback {
                state,
                processed_at,
                ..feedback
            };
            append_event_tx(
                conn,
                updated.workspace_id,
                EventKind::FeedbackUpdated,
                updated.id.as_str(),
                codec::to_value(&updated, "feedback")?,
            )?;
            Ok(updated)
        })
        .await
    }

    /// Mark feedback processed and merge review metadata.
    ///
    /// Existing metadata keys are preserved and keys in `metadata` win on a
    /// collision. `processed_at` is set to now so the transition and its
    /// provenance are recorded in one write. A `feedback_updated` event carries
    /// the full updated record.
    pub async fn mark_feedback_processed(
        &self,
        id: FeedbackId,
        metadata: Value,
    ) -> Result<Feedback, StoreError> {
        let patch = match metadata {
            Value::Object(map) => map,
            _ => {
                return Err(StoreError::Validation(
                    "feedback metadata must be an object".to_owned(),
                ));
            }
        };
        let processed_at = codec::truncate(Utc::now());
        self.with_write(move |conn| {
            let feedback = fetch(conn, id)?;
            let merged = merge_metadata(feedback.metadata, patch);
            let metadata_json = codec::to_json(&merged, "feedback.metadata")?;
            conn.execute(
                "UPDATE feedback
                 SET state = ?2, processed_at = ?3, metadata_json = ?4
                 WHERE id = ?1",
                params![
                    id.as_str(),
                    codec::wire(&FeedbackState::Processed)?,
                    codec::millis(processed_at),
                    metadata_json,
                ],
            )?;
            let updated = Feedback {
                state: FeedbackState::Processed,
                processed_at: Some(processed_at),
                metadata: merged,
                ..feedback
            };
            append_event_tx(
                conn,
                updated.workspace_id,
                EventKind::FeedbackUpdated,
                updated.id.as_str(),
                codec::to_value(&updated, "feedback")?,
            )?;
            Ok(updated)
        })
        .await
    }

    /// Fetch one feedback record.
    pub async fn get_feedback(&self, id: FeedbackId) -> Result<Option<Feedback>, StoreError> {
        self.with_read(|conn| {
            codec::query_opt(
                conn,
                &format!("SELECT {COLUMNS} FROM feedback WHERE id = ?1"),
                params![id.as_str()],
                row,
            )
        })
        .await
    }
}

/// Merge review metadata into an existing record without dropping earlier keys.
fn merge_metadata(existing: Value, patch: Map<String, Value>) -> Value {
    let mut merged = match existing {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    merged.extend(patch);
    Value::Object(merged)
}

fn ensure_task_in_workspace(
    conn: &rusqlite::Connection,
    task_id: TaskId,
    workspace_id: WorkspaceId,
) -> Result<(), StoreError> {
    let task = fetch_task(conn, task_id)?;
    if task.workspace_id != workspace_id {
        return Err(StoreError::Conflict(format!(
            "task {task_id} does not belong to workspace {workspace_id}"
        )));
    }
    Ok(())
}
