//! Trigger persistence and channel-level idempotency.

use rusqlite::params;
use sbot_domain::{EventKind, ThreadId, Trigger, TriggerDisposition, TriggerId};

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
                TriggerDisposition::Accepted => EventKind::TriggerReceived,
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
}
