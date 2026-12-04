//! Watch rules and their append-only evaluation log.
//!
//! Rules are deterministic matchers over triggers. The engine owns side
//! effects; this module only persists rules and records one `watch_hits` row
//! per matched trigger, including suppressions, so decisions are replayable.

use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, params};
use sbot_domain::{EventKind, Watch, WatchFeedback, WatchHit, WatchHitId, WatchId, WorkspaceId};

use crate::codec;
use crate::tasks::fetch_task;
use crate::{Store, StoreError, append_event_tx};

const COLUMNS: &str = "id, workspace_id, name, enabled, condition_json, action, cooldown_secs, \
                       max_hits_per_hour, created_by, created_at, updated_at";
const HIT_COLUMNS: &str = "id, watch_id, workspace_id, trigger_id, matched_at, action, outcome, \
                           task_id, feedback, payload_json";

/// Maximum rows returned by `watches.list`.
pub const WATCH_LIST_MAX: usize = 500;
/// Maximum rows returned by `watches.hits`.
pub const WATCH_HIT_LIST_MAX: usize = 1_000;

fn row(row: &rusqlite::Row<'_>) -> Result<Watch, StoreError> {
    let id: String = row.get("id")?;
    let workspace_id: String = row.get("workspace_id")?;
    let condition_json: String = row.get("condition_json")?;
    let action: String = row.get("action")?;
    let enabled: i64 = row.get("enabled")?;
    Ok(Watch {
        id: codec::parse_id(&id, "watch")?,
        workspace_id: codec::parse_id(&workspace_id, "workspace")?,
        name: row.get("name")?,
        enabled: enabled != 0,
        condition: codec::from_json(&condition_json, "watch.condition")?,
        action: codec::decode_wire(&action, "watch.action")?,
        cooldown_secs: codec::to_u64(row.get("cooldown_secs")?, "watch.cooldown_secs")?,
        max_hits_per_hour: codec::to_u32(row.get("max_hits_per_hour")?, "watch.max_hits_per_hour")?,
        created_by: row.get("created_by")?,
        created_at: codec::time(row.get("created_at")?),
        updated_at: codec::time(row.get("updated_at")?),
    })
}

fn hit_row(row: &rusqlite::Row<'_>) -> Result<WatchHit, StoreError> {
    let id: String = row.get("id")?;
    let watch_id: String = row.get("watch_id")?;
    let workspace_id: String = row.get("workspace_id")?;
    let trigger_id: String = row.get("trigger_id")?;
    let action: String = row.get("action")?;
    let outcome: String = row.get("outcome")?;
    let task_id: Option<String> = row.get("task_id")?;
    let feedback: Option<String> = row.get("feedback")?;
    let payload_json: String = row.get("payload_json")?;
    Ok(WatchHit {
        id: codec::parse_id(&id, "watch hit")?,
        watch_id: codec::parse_id(&watch_id, "watch")?,
        workspace_id: codec::parse_id(&workspace_id, "workspace")?,
        trigger_id: codec::parse_id(&trigger_id, "trigger")?,
        matched_at: codec::time(row.get("matched_at")?),
        action: codec::decode_wire(&action, "watch_hit.action")?,
        outcome: codec::decode_wire(&outcome, "watch_hit.outcome")?,
        task_id: codec::parse_opt_id(task_id, "task")?,
        feedback: feedback
            .map(|raw| codec::decode_wire(&raw, "watch_hit.feedback"))
            .transpose()?,
        payload: codec::from_json(&payload_json, "watch_hit.payload")?,
    })
}

fn fetch(conn: &rusqlite::Connection, id: WatchId) -> Result<Watch, StoreError> {
    codec::query_opt(
        conn,
        &format!("SELECT {COLUMNS} FROM watches WHERE id = ?1"),
        params![id.as_str()],
        row,
    )?
    .ok_or_else(|| StoreError::NotFound {
        kind: "watch",
        id: id.to_string(),
    })
}

fn fetch_hit(conn: &rusqlite::Connection, id: WatchHitId) -> Result<WatchHit, StoreError> {
    codec::query_opt(
        conn,
        &format!("SELECT {HIT_COLUMNS} FROM watch_hits WHERE id = ?1"),
        params![id.as_str()],
        hit_row,
    )?
    .ok_or_else(|| StoreError::NotFound {
        kind: "watch hit",
        id: id.to_string(),
    })
}

fn validate(watch: Watch) -> Result<Watch, StoreError> {
    watch
        .normalized()
        .map_err(|error| StoreError::Validation(error.to_string()))
}

impl Store {
    /// Insert a watch rule and emit `watch_created`.
    ///
    /// The condition and mutable text fields are trimmed and validated before
    /// insert. The workspace must already exist.
    pub async fn create_watch(&self, watch: Watch) -> Result<Watch, StoreError> {
        let watch = validate(watch)?;
        let watch = Watch {
            created_at: codec::truncate(watch.created_at),
            updated_at: codec::truncate(watch.updated_at),
            ..watch
        };
        self.with_write(move |conn| {
            let workspace_exists: i64 = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM workspaces WHERE id = ?1)",
                params![watch.workspace_id.as_str()],
                |row| row.get(0),
            )?;
            if workspace_exists == 0 {
                return Err(StoreError::NotFound {
                    kind: "workspace",
                    id: watch.workspace_id.to_string(),
                });
            }
            conn.execute(
                "INSERT INTO watches
                     (id, workspace_id, name, enabled, condition_json, action, cooldown_secs,
                      max_hits_per_hour, created_by, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    watch.id.as_str(),
                    watch.workspace_id.as_str(),
                    &watch.name,
                    i64::from(watch.enabled),
                    codec::to_json(&watch.condition, "watch.condition")?,
                    codec::wire(&watch.action)?,
                    codec::to_i64(watch.cooldown_secs, "watch.cooldown_secs")?,
                    i64::from(watch.max_hits_per_hour),
                    &watch.created_by,
                    codec::millis(watch.created_at),
                    codec::millis(watch.updated_at),
                ],
            )
            .map_err(|error| {
                codec::conflict(error, format!("watch already exists: {}", watch.id))
            })?;
            append_event_tx(
                conn,
                watch.workspace_id,
                EventKind::WatchCreated,
                watch.id.as_str(),
                codec::to_value(&watch, "watch")?,
            )?;
            Ok(watch)
        })
        .await
    }

    /// List watches in a workspace, oldest first (the evaluation order).
    ///
    /// `enabled_only` restricts the result to rows the engine will evaluate.
    /// The result is capped at [`WATCH_LIST_MAX`].
    pub async fn list_watches(
        &self,
        workspace_id: WorkspaceId,
        enabled_only: bool,
        limit: usize,
    ) -> Result<Vec<Watch>, StoreError> {
        let limit = codec::sql_limit(limit.min(WATCH_LIST_MAX));
        self.with_read(|conn| {
            let filter = if enabled_only { " AND enabled = 1" } else { "" };
            codec::query_vec(
                conn,
                &format!(
                    "SELECT {COLUMNS} FROM watches
                     WHERE workspace_id = ?1{filter}
                     ORDER BY created_at ASC, id ASC LIMIT ?2"
                ),
                params![workspace_id.as_str(), limit],
                row,
            )
        })
        .await
    }

    /// Fetch one watch regardless of enabled state.
    pub async fn get_watch(&self, id: WatchId) -> Result<Option<Watch>, StoreError> {
        self.with_read(|conn| {
            codec::query_opt(
                conn,
                &format!("SELECT {COLUMNS} FROM watches WHERE id = ?1"),
                params![id.as_str()],
                row,
            )
        })
        .await
    }

    /// Replace a watch's name, condition, action, cooldown and enabled flag and
    /// emit `watch_updated`.
    ///
    /// Workspace, creator and creation timestamp are immutable. Changes that
    /// would cross a workspace boundary are rejected.
    pub async fn update_watch(&self, watch: Watch) -> Result<Watch, StoreError> {
        let watch = validate(watch)?;
        self.with_write(move |conn| {
            let existing = fetch(conn, watch.id)?;
            if existing.workspace_id != watch.workspace_id {
                return Err(StoreError::Conflict(format!(
                    "watch {} does not belong to workspace {}",
                    watch.id, watch.workspace_id
                )));
            }
            let updated = Watch {
                id: watch.id,
                workspace_id: existing.workspace_id,
                name: watch.name,
                enabled: watch.enabled,
                condition: watch.condition,
                action: watch.action,
                cooldown_secs: watch.cooldown_secs,
                max_hits_per_hour: watch.max_hits_per_hour,
                created_by: existing.created_by,
                created_at: existing.created_at,
                updated_at: codec::truncate(watch.updated_at),
            };
            conn.execute(
                "UPDATE watches
                 SET name = ?2, enabled = ?3, condition_json = ?4, action = ?5,
                     cooldown_secs = ?6, max_hits_per_hour = ?7, updated_at = ?8
                 WHERE id = ?1",
                params![
                    updated.id.as_str(),
                    &updated.name,
                    i64::from(updated.enabled),
                    codec::to_json(&updated.condition, "watch.condition")?,
                    codec::wire(&updated.action)?,
                    codec::to_i64(updated.cooldown_secs, "watch.cooldown_secs")?,
                    i64::from(updated.max_hits_per_hour),
                    codec::millis(updated.updated_at),
                ],
            )?;
            append_event_tx(
                conn,
                updated.workspace_id,
                EventKind::WatchUpdated,
                updated.id.as_str(),
                codec::to_value(&updated, "watch")?,
            )?;
            Ok(updated)
        })
        .await
    }

    /// Delete a watch and emit `watch_deleted`. Its hits cascade away.
    pub async fn delete_watch(&self, id: WatchId) -> Result<Watch, StoreError> {
        self.with_write(move |conn| {
            let watch = fetch(conn, id)?;
            conn.execute("DELETE FROM watches WHERE id = ?1", params![id.as_str()])?;
            append_event_tx(
                conn,
                watch.workspace_id,
                EventKind::WatchDeleted,
                watch.id.as_str(),
                codec::to_value(&watch, "watch")?,
            )?;
            Ok(watch)
        })
        .await
    }

    /// Most recent evaluation timestamp for a watch, including suppressed
    /// hits. This is the cooldown clock: sustained activity keeps a watch
    /// quiet until a full cooldown window passes without a matched trigger.
    pub async fn last_watch_hit_at(
        &self,
        watch_id: WatchId,
    ) -> Result<Option<DateTime<Utc>>, StoreError> {
        self.with_read(|conn| {
            let millis: Option<i64> = conn.query_row(
                "SELECT MAX(matched_at) FROM watch_hits WHERE watch_id = ?1",
                params![watch_id.as_str()],
                |row| row.get(0),
            )?;
            Ok(codec::opt_time(millis))
        })
        .await
    }

    /// Count actionable hits for a watch at or after `since`.
    ///
    /// Suppressed rows never count: they are decisions not to act, so a
    /// cooldown or priority suppression cannot consume the hourly cap and
    /// extend its own window. `notified`, `task_created` and `ignored` all
    /// count because each one let the watch decide the trigger's fate.
    pub async fn count_actionable_watch_hits_since(
        &self,
        watch_id: WatchId,
        since: DateTime<Utc>,
    ) -> Result<u64, StoreError> {
        let since = codec::millis(since);
        self.with_read(move |conn| {
            let count: i64 = conn.query_row(
                "SELECT COUNT(*) FROM watch_hits
                 WHERE watch_id = ?1 AND matched_at >= ?2 AND outcome != 'suppressed'",
                params![watch_id.as_str(), since],
                |row| row.get(0),
            )?;
            codec::to_u64(count, "watch hit count")
        })
        .await
    }

    /// Fetch one recorded hit regardless of its watch or workspace.
    pub async fn get_watch_hit(&self, id: WatchHitId) -> Result<Option<WatchHit>, StoreError> {
        self.with_read(move |conn| {
            codec::query_opt(
                conn,
                &format!("SELECT {HIT_COLUMNS} FROM watch_hits WHERE id = ?1"),
                params![id.as_str()],
                hit_row,
            )
        })
        .await
    }

    /// Attach an operator verdict to one hit and emit `watch_hit`.
    ///
    /// The feedback column is the canonical value; the emitted event carries
    /// the updated hit plus `"transition": "feedback_set"` so the audit trail
    /// explains why an existing hit changed. Feedback never mutates the watch
    /// rule, and re-setting the same verdict is a no-op (no duplicate event).
    pub async fn set_watch_hit_feedback(
        &self,
        hit_id: WatchHitId,
        feedback: WatchFeedback,
    ) -> Result<WatchHit, StoreError> {
        self.with_write(move |conn| {
            let mut hit = fetch_hit(conn, hit_id)?;
            if hit.feedback == Some(feedback) {
                return Ok(hit);
            }
            conn.execute(
                "UPDATE watch_hits SET feedback = ?2 WHERE id = ?1",
                params![hit.id.as_str(), codec::wire(&feedback)?],
            )?;
            hit.feedback = Some(feedback);
            let mut payload = codec::to_value(&hit, "watch_hit")?;
            if let serde_json::Value::Object(map) = &mut payload {
                map.insert(
                    "transition".to_owned(),
                    serde_json::Value::String("feedback_set".to_owned()),
                );
            }
            append_event_tx(
                conn,
                hit.workspace_id,
                EventKind::WatchHit,
                hit.id.as_str(),
                payload,
            )?;
            Ok(hit)
        })
        .await
    }

    /// Append one evaluation and emit `watch_hit`.
    ///
    /// The watch, trigger and optional task must all belong to the hit's
    /// workspace, so the log can never bridge two workspaces.
    pub async fn record_watch_hit(&self, hit: WatchHit) -> Result<WatchHit, StoreError> {
        let hit = WatchHit {
            matched_at: codec::truncate(hit.matched_at),
            ..hit
        };
        self.with_write(move |conn| {
            let watch = fetch(conn, hit.watch_id)?;
            if watch.workspace_id != hit.workspace_id {
                return Err(StoreError::Conflict(format!(
                    "watch {} does not belong to workspace {}",
                    hit.watch_id, hit.workspace_id
                )));
            }
            let trigger_workspace: Option<String> = conn
                .query_row(
                    "SELECT workspace_id FROM triggers WHERE id = ?1",
                    params![hit.trigger_id.as_str()],
                    |row| row.get(0),
                )
                .optional()?;
            match trigger_workspace {
                None => {
                    return Err(StoreError::NotFound {
                        kind: "trigger",
                        id: hit.trigger_id.to_string(),
                    });
                }
                Some(found) if found != hit.workspace_id.as_str() => {
                    return Err(StoreError::Conflict(format!(
                        "trigger {} does not belong to workspace {}",
                        hit.trigger_id, hit.workspace_id
                    )));
                }
                Some(_) => {}
            }
            if let Some(task_id) = hit.task_id {
                let task = fetch_task(conn, task_id)?;
                if task.workspace_id != hit.workspace_id {
                    return Err(StoreError::Conflict(format!(
                        "task {task_id} does not belong to workspace {}",
                        hit.workspace_id
                    )));
                }
            }

            conn.execute(
                "INSERT INTO watch_hits
                     (id, watch_id, workspace_id, trigger_id, matched_at, action, outcome,
                      task_id, feedback, payload_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    hit.id.as_str(),
                    hit.watch_id.as_str(),
                    hit.workspace_id.as_str(),
                    hit.trigger_id.as_str(),
                    codec::millis(hit.matched_at),
                    codec::wire(&hit.action)?,
                    codec::wire(&hit.outcome)?,
                    hit.task_id.map(|id| id.as_str()),
                    hit.feedback
                        .map(|feedback| codec::wire(&feedback))
                        .transpose()?,
                    codec::to_json(&hit.payload, "watch_hit.payload")?,
                ],
            )
            .map_err(|error| {
                codec::conflict(error, format!("watch hit already exists: {}", hit.id))
            })?;
            append_event_tx(
                conn,
                hit.workspace_id,
                EventKind::WatchHit,
                hit.id.as_str(),
                codec::to_value(&hit, "watch_hit")?,
            )?;
            Ok(hit)
        })
        .await
    }

    /// List evaluations newest first, optionally for one watch.
    ///
    /// The result is capped at [`WATCH_HIT_LIST_MAX`].
    pub async fn list_watch_hits(
        &self,
        workspace_id: WorkspaceId,
        watch_id: Option<WatchId>,
        limit: usize,
    ) -> Result<Vec<WatchHit>, StoreError> {
        let limit = codec::sql_limit(limit.min(WATCH_HIT_LIST_MAX));
        self.with_read(|conn| match watch_id {
            Some(watch_id) => codec::query_vec(
                conn,
                &format!(
                    "SELECT {HIT_COLUMNS} FROM watch_hits
                     WHERE workspace_id = ?1 AND watch_id = ?2
                     ORDER BY matched_at DESC, id DESC LIMIT ?3"
                ),
                params![workspace_id.as_str(), watch_id.as_str(), limit],
                hit_row,
            ),
            None => codec::query_vec(
                conn,
                &format!(
                    "SELECT {HIT_COLUMNS} FROM watch_hits
                     WHERE workspace_id = ?1
                     ORDER BY matched_at DESC, id DESC LIMIT ?2"
                ),
                params![workspace_id.as_str(), limit],
                hit_row,
            ),
        })
        .await
    }
}
