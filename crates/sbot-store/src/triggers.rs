//! Trigger persistence and channel-level idempotency.

use rusqlite::params;
use sbot_domain::{EventKind, ThreadId, Trigger, TriggerDisposition, TriggerId, WorkspaceId};

use crate::codec;
use crate::rows;
use crate::{Store, StoreError, append_event_tx};

const TRIGGER_COLUMNS: &str = "id, workspace_id, channel_id, thread_id, external_id, actor,
     content_json, disposition, received_at";

impl Store {
    /// Insert a trigger, deduplicating on `(channel_id, external_id)`.
    ///
    /// Returns `(trigger, inserted)`. When the external id already exists the
    /// stored trigger is returned with `inserted = false` and no event is
    /// appended, because no state changed.
    pub async fn insert_trigger(&self, trigger: Trigger) -> Result<(Trigger, bool), StoreError> {
        let trigger = Trigger {
            received_at: codec::truncate(trigger.received_at),
            ..trigger
        };
        self.with_write(|conn| {
            if let Some(external_id) = trigger.external_id.as_deref() {
                let existing = codec::query_opt(
                    conn,
                    &format!(
                        "SELECT {TRIGGER_COLUMNS} FROM triggers
                         WHERE channel_id = ?1 AND external_id = ?2"
                    ),
                    params![trigger.channel_id.as_str(), external_id],
                    rows::trigger,
                )?;
                if let Some(existing) = existing {
                    return Ok((existing, false));
                }
            }

            let content_json = codec::to_json(&trigger.content, "trigger.content")?;
            let disposition = codec::wire(&trigger.disposition)?;
            conn.execute(
                "INSERT INTO triggers
                     (id, workspace_id, channel_id, thread_id, external_id, actor,
                      content_json, disposition, received_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    trigger.id.as_str(),
                    trigger.workspace_id.as_str(),
                    trigger.channel_id.as_str(),
                    trigger.thread_id.as_str(),
                    &trigger.external_id,
                    &trigger.actor,
                    content_json,
                    &disposition,
                    codec::millis(trigger.received_at),
                ],
            )
            .map_err(|err| {
                codec::conflict(err, format!("trigger already exists: {}", trigger.id))
            })?;
            conn.execute(
                "INSERT OR IGNORE INTO trigger_threads (trigger_id, thread_id, relation)
                 VALUES (?1, ?2, 'primary')",
                params![trigger.id.as_str(), trigger.thread_id.as_str()],
            )?;

            let kind = match trigger.disposition {
                TriggerDisposition::Pending | TriggerDisposition::Accepted => {
                    EventKind::TriggerReceived
                }
                TriggerDisposition::Filtered => EventKind::TriggerFiltered,
                TriggerDisposition::Duplicate => EventKind::TriggerDuplicate,
            };
            append_event_tx(
                conn,
                trigger.workspace_id,
                kind,
                trigger.id.as_str(),
                codec::to_value(&trigger, "trigger")?,
            )?;
            Ok((trigger, true))
        })
        .await
    }

    /// Fetch a trigger by id.
    pub async fn find_trigger(&self, id: TriggerId) -> Result<Option<Trigger>, StoreError> {
        self.with_read(|conn| {
            codec::query_opt(
                conn,
                &format!("SELECT {TRIGGER_COLUMNS} FROM triggers WHERE id = ?1"),
                params![id.as_str()],
                rows::trigger,
            )
        })
        .await
    }

    /// List triggers attached to a thread in receive order.
    pub async fn list_triggers(&self, thread_id: ThreadId) -> Result<Vec<Trigger>, StoreError> {
        self.with_read(|conn| {
            codec::query_vec(
                conn,
                &format!(
                    "SELECT {TRIGGER_COLUMNS} FROM triggers
                     WHERE thread_id = ?1 ORDER BY received_at ASC, id ASC"
                ),
                params![thread_id.as_str()],
                rows::trigger,
            )
        })
        .await
    }

    /// Pending triggers that lost their queue row in a crash between the two
    /// inserts. Startup recovery re-enqueues them for the resolved bot.
    pub async fn list_pending_triggers_without_job(
        &self,
        limit: usize,
    ) -> Result<Vec<Trigger>, StoreError> {
        let limit = codec::sql_limit(limit);
        self.with_read(|conn| {
            codec::query_vec(
                conn,
                "SELECT t.* FROM triggers t
                 LEFT JOIN inbound_jobs j ON j.trigger_id = t.id
                 WHERE t.disposition = 'pending' AND j.id IS NULL
                 ORDER BY t.received_at ASC, t.id ASC
                 LIMIT ?1",
                params![limit],
                rows::trigger,
            )
        })
        .await
    }

    /// Settle a queued trigger after the main agent decided.
    ///
    /// Only `Pending -> Accepted|Filtered` is a real transition. Repeating the
    /// same disposition is idempotent, which keeps replayed inbound jobs safe.
    pub async fn update_trigger_disposition(
        &self,
        id: TriggerId,
        next: TriggerDisposition,
    ) -> Result<Trigger, StoreError> {
        if next == TriggerDisposition::Duplicate {
            return Err(StoreError::Validation(
                "a queued trigger cannot settle as duplicate".to_owned(),
            ));
        }
        self.with_write(move |conn| {
            let trigger = codec::query_opt(
                conn,
                &format!("SELECT {TRIGGER_COLUMNS} FROM triggers WHERE id = ?1"),
                params![id.as_str()],
                rows::trigger,
            )?
            .ok_or_else(|| StoreError::NotFound {
                kind: "trigger",
                id: id.to_string(),
            })?;
            if trigger.disposition == next {
                return Ok(trigger);
            }
            if trigger.disposition != TriggerDisposition::Pending {
                return Err(StoreError::InvalidTransition {
                    from: trigger.disposition.as_str().to_owned(),
                    to: next.as_str().to_owned(),
                });
            }
            conn.execute(
                "UPDATE triggers SET disposition = ?2 WHERE id = ?1",
                params![trigger.id.as_str(), codec::wire(&next)?],
            )?;
            let updated = Trigger {
                disposition: next,
                ..trigger
            };
            append_event_tx(
                conn,
                updated.workspace_id,
                EventKind::TriggerRouted,
                updated.id.as_str(),
                serde_json::json!({
                    "trigger_id": updated.id,
                    "thread_id": updated.thread_id,
                    "disposition": updated.disposition.as_str(),
                }),
            )?;
            Ok(updated)
        })
        .await
    }

    /// List the last `limit` triggers for a thread in ascending receive order.
    ///
    /// The SQL query keeps the newest rows with a bounded `LIMIT`, then the
    /// small result is reversed so callers can render a chronological tail
    /// without loading a potentially unbounded thread history.
    pub async fn list_recent_triggers(
        &self,
        thread_id: ThreadId,
        limit: usize,
    ) -> Result<Vec<Trigger>, StoreError> {
        let limit = codec::sql_limit(limit);
        let mut triggers = self
            .with_read(|conn| {
                codec::query_vec(
                    conn,
                    &format!(
                        "SELECT {TRIGGER_COLUMNS} FROM triggers
                         WHERE thread_id = ?1
                         ORDER BY received_at DESC, id DESC LIMIT ?2"
                    ),
                    params![thread_id.as_str(), limit],
                    rows::trigger,
                )
            })
            .await?;
        triggers.reverse();
        Ok(triggers)
    }

    /// Newest triggers for one workspace, used by the memory-event backfill.
    /// Bounded by `limit` so a large workspace is processed in batches; the
    /// newest first order matches what users usually ask about.
    pub async fn list_workspace_triggers(
        &self,
        workspace_id: WorkspaceId,
        limit: usize,
    ) -> Result<Vec<Trigger>, StoreError> {
        let limit = codec::sql_limit(limit);
        self.with_read(move |conn| {
            codec::query_vec(
                conn,
                &format!(
                    "SELECT {TRIGGER_COLUMNS} FROM triggers
                     WHERE workspace_id = ?1
                     ORDER BY received_at DESC, id DESC LIMIT ?2"
                ),
                params![workspace_id.as_str(), limit],
                rows::trigger,
            )
        })
        .await
    }
}
