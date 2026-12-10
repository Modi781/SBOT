//! Entity registry and episodic memory-event projections.
//!
//! Memory events are compact records of interactions that already live in a
//! source store. The source row (trigger, email draft, bot message, commit...)
//! remains authoritative; this module stores only the summary, the stable
//! `detail_ref`, and the entity links used for timeline queries.

use chrono::{DateTime, Utc};
use rusqlite::OptionalExtension;
use rusqlite::params;
use sbot_domain::{
    EmailDraftState, Entity, EntityAlias, EntityAliasKind, EntityId, EntityKind, MemoryEvent,
    MemoryEventDirection, MemoryEventId, MemoryEventKind, Sensitivity, TriggerDisposition,
    WorkspaceId,
};
use serde::{Deserialize, Serialize};

use crate::codec;
use crate::{Store, StoreError};

const ENTITY_COLUMNS: &str = "id, workspace_id, kind, name, canonical_ref, created_at, updated_at";
const ALIAS_COLUMNS: &str = "workspace_id, entity_id, kind, value, created_at";
const EVENT_COLUMNS: &str = "id, workspace_id, kind, occurred_at, observed_at, direction, \
                             channel, thread_ref, summary, excerpt, detail_ref, sensitivity, \
                             dedupe_key, created_at";

fn entity_row(row: &rusqlite::Row<'_>) -> Result<Entity, StoreError> {
    let id: String = row.get("id")?;
    let workspace_id: String = row.get("workspace_id")?;
    let kind: String = row.get("kind")?;
    Ok(Entity {
        id: codec::parse_id(&id, "entity")?,
        workspace_id: codec::parse_id(&workspace_id, "workspace")?,
        kind: codec::decode_wire(&kind, "entity.kind")?,
        name: row.get("name")?,
        canonical_ref: row.get("canonical_ref")?,
        created_at: codec::time(row.get("created_at")?),
        updated_at: codec::time(row.get("updated_at")?),
    })
}

fn alias_row(row: &rusqlite::Row<'_>) -> Result<EntityAlias, StoreError> {
    let workspace_id: String = row.get("workspace_id")?;
    let entity_id: String = row.get("entity_id")?;
    let kind: String = row.get("kind")?;
    Ok(EntityAlias {
        workspace_id: codec::parse_id(&workspace_id, "workspace")?,
        entity_id: codec::parse_id(&entity_id, "entity")?,
        kind: codec::decode_wire(&kind, "entity_alias.kind")?,
        value: row.get("value")?,
        created_at: codec::time(row.get("created_at")?),
    })
}

fn memory_event_row(row: &rusqlite::Row<'_>) -> Result<MemoryEvent, StoreError> {
    let id: String = row.get("id")?;
    let workspace_id: String = row.get("workspace_id")?;
    let kind: String = row.get("kind")?;
    let direction: Option<String> = row.get("direction")?;
    let sensitivity: String = row.get("sensitivity")?;
    Ok(MemoryEvent {
        id: codec::parse_id(&id, "memory event")?,
        workspace_id: codec::parse_id(&workspace_id, "workspace")?,
        kind: codec::decode_wire(&kind, "memory_event.kind")?,
        occurred_at: codec::time(row.get("occurred_at")?),
        observed_at: codec::time(row.get("observed_at")?),
        direction: direction
            .map(|value| codec::decode_wire(&value, "memory_event.direction"))
            .transpose()?,
        channel: row.get("channel")?,
        thread_ref: row.get("thread_ref")?,
        summary: row.get("summary")?,
        excerpt: row.get("excerpt")?,
        detail_ref: row.get("detail_ref")?,
        sensitivity: codec::decode_wire(&sensitivity, "memory_event.sensitivity")?,
        dedupe_key: row.get("dedupe_key")?,
        created_at: codec::time(row.get("created_at")?),
    })
}

/// Normalize aliases so the same address always resolves to the same entity.
///
/// Paths keep their case because repository paths can be case-sensitive; every
/// other alias kind is trimmed and lowercased.
fn normalize_alias(kind: EntityAliasKind, value: &str) -> String {
    let value = value.trim();
    match kind {
        EntityAliasKind::Path => value.to_owned(),
        EntityAliasKind::Email
        | EntityAliasKind::Im
        | EntityAliasKind::Handle
        | EntityAliasKind::Domain => value.to_lowercase(),
    }
}

/// Counters returned by [`Store::backfill_memory_events`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryBackfillReport {
    pub triggers_scanned: usize,
    pub drafts_scanned: usize,
    pub events_inserted: usize,
    pub entities_created: usize,
    pub skipped: usize,
}

fn clip_chars(value: &str, max: usize) -> String {
    if value.chars().count() <= max {
        return value.to_owned();
    }
    let clipped: String = value.chars().take(max).collect();
    format!("{clipped}…")
}

fn metadata_strings(metadata: &serde_json::Value, key: &str) -> Vec<String> {
    metadata
        .get(key)
        .and_then(serde_json::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// Resolve a person by email/handle alias, or create one when neither exists.
async fn ensure_person_entity(
    store: &Store,
    workspace_id: WorkspaceId,
    display: Option<&str>,
    email: Option<&str>,
    handle: Option<&str>,
    now: DateTime<Utc>,
    report: &mut MemoryBackfillReport,
) -> Result<Option<EntityId>, StoreError> {
    let email = email.map(str::trim).filter(|value| !value.is_empty());
    let handle = handle.map(str::trim).filter(|value| !value.is_empty());
    if let Some(email) = email
        && let Some(entity) = store
            .resolve_entity_alias(workspace_id, EntityAliasKind::Email, email)
            .await?
    {
        return Ok(Some(entity.id));
    }
    if let Some(handle) = handle
        && let Some(entity) = store
            .resolve_entity_alias(workspace_id, EntityAliasKind::Handle, handle)
            .await?
    {
        return Ok(Some(entity.id));
    }
    let Some(name) = display
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .or(email)
        .or(handle)
    else {
        return Ok(None);
    };
    let entity = store
        .insert_entity(Entity {
            id: EntityId::new(),
            workspace_id,
            kind: EntityKind::Person,
            name: name.to_owned(),
            canonical_ref: None,
            created_at: now,
            updated_at: now,
        })
        .await?;
    report.entities_created += 1;
    if let Some(email) = email {
        store
            .add_entity_alias(EntityAlias {
                workspace_id,
                entity_id: entity.id,
                kind: EntityAliasKind::Email,
                value: email.to_owned(),
                created_at: now,
            })
            .await?;
    }
    if let Some(handle) = handle {
        store
            .add_entity_alias(EntityAlias {
                workspace_id,
                entity_id: entity.id,
                kind: EntityAliasKind::Handle,
                value: handle.to_owned(),
                created_at: now,
            })
            .await?;
    }
    Ok(Some(entity.id))
}

impl Store {
    /// Insert one entity. The caller chooses the id so backfills stay
    /// idempotent when they run twice.
    pub async fn insert_entity(&self, entity: Entity) -> Result<Entity, StoreError> {
        if entity.name.trim().is_empty() {
            return Err(StoreError::Validation(
                "entity name must not be empty".to_owned(),
            ));
        }
        let entity = Entity {
            created_at: codec::truncate(entity.created_at),
            updated_at: codec::truncate(entity.updated_at),
            ..entity
        };
        self.with_write(move |conn| {
            conn.execute(
                "INSERT INTO entities
                     (id, workspace_id, kind, name, canonical_ref, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    entity.id.as_str(),
                    entity.workspace_id.as_str(),
                    entity.kind.as_str(),
                    &entity.name,
                    entity.canonical_ref.as_deref(),
                    codec::millis(entity.created_at),
                    codec::millis(entity.updated_at),
                ],
            )
            .map_err(|err| codec::conflict(err, format!("entity already exists: {}", entity.id)))?;
            Ok(entity)
        })
        .await
    }

    pub async fn get_entity(&self, id: EntityId) -> Result<Option<Entity>, StoreError> {
        self.with_read(|conn| {
            codec::query_opt(
                conn,
                &format!("SELECT {ENTITY_COLUMNS} FROM entities WHERE id = ?1"),
                params![id.as_str()],
                entity_row,
            )
        })
        .await
    }

    /// Attach one alias to an entity. Re-adding the same alias to the same
    /// entity is idempotent; pointing it at a different entity is a conflict.
    pub async fn add_entity_alias(&self, alias: EntityAlias) -> Result<EntityAlias, StoreError> {
        let value = normalize_alias(alias.kind, &alias.value);
        if value.is_empty() {
            return Err(StoreError::Validation(
                "entity alias value must not be empty".to_owned(),
            ));
        }
        let alias = EntityAlias {
            value,
            created_at: codec::truncate(alias.created_at),
            ..alias
        };
        self.with_write(move |conn| {
            let entity_workspace: Option<String> = conn
                .query_row(
                    "SELECT workspace_id FROM entities WHERE id = ?1",
                    params![alias.entity_id.as_str()],
                    |row| row.get(0),
                )
                .optional()?;
            let expected_workspace = alias.workspace_id.as_str();
            if entity_workspace.as_deref() != Some(expected_workspace.as_str()) {
                return Err(StoreError::Validation(
                    "entity alias must reference an entity in the same workspace".to_owned(),
                ));
            }
            let existing: Option<String> = conn
                .query_row(
                    "SELECT entity_id FROM entity_aliases
                     WHERE workspace_id = ?1 AND kind = ?2 AND value = ?3",
                    params![
                        alias.workspace_id.as_str(),
                        alias.kind.as_str(),
                        &alias.value
                    ],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(existing) = existing {
                if existing != alias.entity_id.as_str() {
                    return Err(StoreError::Conflict(format!(
                        "entity alias already belongs to another entity: {}",
                        alias.value
                    )));
                }
                return Ok(alias);
            }
            conn.execute(
                "INSERT INTO entity_aliases (workspace_id, entity_id, kind, value, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    alias.workspace_id.as_str(),
                    alias.entity_id.as_str(),
                    alias.kind.as_str(),
                    &alias.value,
                    codec::millis(alias.created_at),
                ],
            )?;
            Ok(alias)
        })
        .await
    }

    /// Resolve one alias to its entity inside a workspace.
    pub async fn resolve_entity_alias(
        &self,
        workspace_id: WorkspaceId,
        kind: EntityAliasKind,
        value: &str,
    ) -> Result<Option<Entity>, StoreError> {
        let value = normalize_alias(kind, value);
        if value.is_empty() {
            return Ok(None);
        }
        self.with_read(move |conn| {
            codec::query_opt(
                conn,
                "SELECT e.* FROM entity_aliases a
                 JOIN entities e ON e.id = a.entity_id
                 WHERE a.workspace_id = ?1 AND a.kind = ?2 AND a.value = ?3",
                params![workspace_id.as_str(), kind.as_str(), &value],
                entity_row,
            )
        })
        .await
    }

    pub async fn list_entity_aliases(
        &self,
        entity_id: EntityId,
    ) -> Result<Vec<EntityAlias>, StoreError> {
        self.with_read(move |conn| {
            codec::query_vec(
                conn,
                &format!(
                    "SELECT {ALIAS_COLUMNS} FROM entity_aliases
                     WHERE entity_id = ?1 ORDER BY kind ASC, value ASC"
                ),
                params![entity_id.as_str()],
                alias_row,
            )
        })
        .await
    }

    /// Resolve an exact entity name inside a workspace (case-insensitive).
    pub async fn find_entity_by_name(
        &self,
        workspace_id: WorkspaceId,
        name: &str,
    ) -> Result<Option<Entity>, StoreError> {
        let name = name.trim().to_owned();
        if name.is_empty() {
            return Ok(None);
        }
        self.with_read(move |conn| {
            codec::query_opt(
                conn,
                &format!(
                    "SELECT {ENTITY_COLUMNS} FROM entities
                     WHERE workspace_id = ?1 AND name = ?2 COLLATE NOCASE
                     ORDER BY updated_at DESC, id DESC LIMIT 1"
                ),
                params![workspace_id.as_str(), &name],
                entity_row,
            )
        })
        .await
    }

    /// Resolve an entity id, alias or exact name in one workspace.
    pub async fn resolve_entity(
        &self,
        workspace_id: WorkspaceId,
        query: &str,
    ) -> Result<Option<Entity>, StoreError> {
        let query = query.trim();
        if query.is_empty() {
            return Ok(None);
        }
        if let Ok(entity_id) = query.parse::<EntityId>() {
            return Ok(self
                .get_entity(entity_id)
                .await?
                .filter(|entity| entity.workspace_id == workspace_id));
        }
        for kind in [
            EntityAliasKind::Email,
            EntityAliasKind::Im,
            EntityAliasKind::Handle,
            EntityAliasKind::Domain,
            EntityAliasKind::Path,
        ] {
            if let Some(entity) = self.resolve_entity_alias(workspace_id, kind, query).await? {
                return Ok(Some(entity));
            }
        }
        self.find_entity_by_name(workspace_id, query).await
    }
    /// Insert one memory event, deduplicating on `(workspace_id, dedupe_key)`.
    ///
    /// Returns `(event, inserted)`. A duplicate returns the stored row with
    /// `inserted = false`, which makes backfills safe to re-run.
    pub async fn insert_memory_event(
        &self,
        event: MemoryEvent,
    ) -> Result<(MemoryEvent, bool), StoreError> {
        event.validate()?;
        let event = MemoryEvent {
            occurred_at: codec::truncate(event.occurred_at),
            observed_at: codec::truncate(event.observed_at),
            created_at: codec::truncate(event.created_at),
            ..event
        };
        self.with_write(move |conn| {
            let existing = codec::query_opt(
                conn,
                &format!(
                    "SELECT {EVENT_COLUMNS} FROM memory_events
                     WHERE workspace_id = ?1 AND dedupe_key = ?2"
                ),
                params![event.workspace_id.as_str(), &event.dedupe_key],
                memory_event_row,
            )?;
            if let Some(existing) = existing {
                return Ok((existing, false));
            }
            conn.execute(
                "INSERT INTO memory_events
                     (id, workspace_id, kind, occurred_at, observed_at, direction,
                      channel, thread_ref, summary, excerpt, detail_ref, sensitivity,
                      dedupe_key, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                params![
                    event.id.as_str(),
                    event.workspace_id.as_str(),
                    event.kind.as_str(),
                    codec::millis(event.occurred_at),
                    codec::millis(event.observed_at),
                    event.direction.map(|direction| direction.as_str()),
                    event.channel.as_deref(),
                    event.thread_ref.as_deref(),
                    &event.summary,
                    event.excerpt.as_deref(),
                    &event.detail_ref,
                    codec::wire(&event.sensitivity)?,
                    &event.dedupe_key,
                    codec::millis(event.created_at),
                ],
            )?;
            Ok((event, true))
        })
        .await
    }

    /// Link an event to an entity. `role` is free-form (`from`, `to`,
    /// `author`, `participant`, `mentions`...).
    pub async fn link_memory_event_entity(
        &self,
        event_id: MemoryEventId,
        entity_id: EntityId,
        role: &str,
    ) -> Result<(), StoreError> {
        let role = role.trim().to_lowercase();
        if role.is_empty() {
            return Err(StoreError::Validation(
                "memory event entity role must not be empty".to_owned(),
            ));
        }
        self.with_write(move |conn| {
            let event_workspace: Option<String> = conn
                .query_row(
                    "SELECT workspace_id FROM memory_events WHERE id = ?1",
                    params![event_id.as_str()],
                    |row| row.get(0),
                )
                .optional()?;
            let entity_workspace: Option<String> = conn
                .query_row(
                    "SELECT workspace_id FROM entities WHERE id = ?1",
                    params![entity_id.as_str()],
                    |row| row.get(0),
                )
                .optional()?;
            let (Some(event_workspace), Some(entity_workspace)) =
                (event_workspace, entity_workspace)
            else {
                return Err(StoreError::Validation(
                    "memory event or entity not found".to_owned(),
                ));
            };
            if event_workspace != entity_workspace {
                return Err(StoreError::Validation(
                    "memory event and entity must share a workspace".to_owned(),
                ));
            }
            conn.execute(
                "INSERT OR IGNORE INTO memory_event_entities (event_id, entity_id, role)
                 VALUES (?1, ?2, ?3)",
                params![event_id.as_str(), entity_id.as_str(), &role],
            )?;
            Ok(())
        })
        .await
    }

    /// List events for one workspace, optionally filtered by entity, kind and
    /// an inclusive time range. Ordered newest first.
    pub async fn list_memory_events(
        &self,
        workspace_id: WorkspaceId,
        entity_id: Option<EntityId>,
        kind: Option<MemoryEventKind>,
        from: Option<DateTime<Utc>>,
        to: Option<DateTime<Utc>>,
        limit: usize,
    ) -> Result<Vec<MemoryEvent>, StoreError> {
        let limit = codec::sql_limit(limit.clamp(1, 500));
        let kind = kind.map(|kind| kind.as_str().to_owned());
        let from = from.map(codec::millis);
        let to = to.map(codec::millis);
        self.with_read(move |conn| {
            codec::query_vec(
                conn,
                &format!(
                    "SELECT {EVENT_COLUMNS} FROM memory_events e
                     WHERE e.workspace_id = ?1
                       AND (?2 IS NULL OR e.kind = ?2)
                       AND (?3 IS NULL OR e.occurred_at >= ?3)
                       AND (?4 IS NULL OR e.occurred_at <= ?4)
                       AND (?5 IS NULL OR EXISTS (
                             SELECT 1 FROM memory_event_entities x
                             WHERE x.event_id = e.id AND x.entity_id = ?5))
                     ORDER BY e.occurred_at DESC, e.id DESC
                     LIMIT ?6"
                ),
                params![
                    workspace_id.as_str(),
                    kind,
                    from,
                    to,
                    entity_id.map(|id| id.as_str()),
                    limit
                ],
                memory_event_row,
            )
        })
        .await
    }

    /// Full-text search over event summaries and excerpts.
    pub async fn search_memory_events(
        &self,
        workspace_id: WorkspaceId,
        query: &str,
        limit: usize,
    ) -> Result<Vec<MemoryEvent>, StoreError> {
        let Some(match_query) = crate::memories::fts_prefix_query(query) else {
            return Ok(Vec::new());
        };
        let limit = codec::sql_limit(limit.clamp(1, 500));
        self.with_read(move |conn| {
            codec::query_vec(
                conn,
                "SELECT e.* FROM memory_events_fts
                 JOIN memory_events e ON e.rowid = memory_events_fts.rowid
                 WHERE memory_events_fts MATCH ?1
                   AND e.workspace_id = ?2
                 ORDER BY bm25(memory_events_fts), e.occurred_at DESC, e.id DESC
                 LIMIT ?3",
                params![match_query, workspace_id.as_str(), limit],
                memory_event_row,
            )
        })
        .await
    }

    /// Project existing triggers and queued email drafts into memory events.
    ///
    /// Dedupe keys make the pass idempotent, so callers can run it repeatedly
    /// without creating duplicate entities or events. Only email triggers and
    /// queued outbound drafts become email events; every other trigger becomes
    /// a chat event.
    pub async fn backfill_memory_events(
        &self,
        workspace_id: WorkspaceId,
        limit: usize,
    ) -> Result<MemoryBackfillReport, StoreError> {
        let limit = limit.clamp(1, 5_000);
        let triggers = self.list_workspace_triggers(workspace_id, limit).await?;
        let drafts = self
            .list_email_drafts(workspace_id, Some(EmailDraftState::Queued), limit)
            .await?;
        let mut report = MemoryBackfillReport {
            triggers_scanned: triggers.len(),
            drafts_scanned: drafts.len(),
            ..MemoryBackfillReport::default()
        };
        let now = Utc::now();

        for trigger in &triggers {
            // Filtered and duplicate triggers never reached the agent; keeping
            // them would add noise to every person timeline.
            if matches!(
                trigger.disposition,
                TriggerDisposition::Filtered | TriggerDisposition::Duplicate
            ) {
                report.skipped += 1;
                continue;
            }
            let metadata = &trigger.content.metadata;
            let source = metadata
                .get("source")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default();
            let is_email = matches!(source, "imap" | "email");
            let subject = clip_chars(
                metadata
                    .get("subject")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .trim(),
                200,
            );
            let sender_display = metadata.get("from").and_then(serde_json::Value::as_str);
            let actor = trigger.actor.as_deref();
            let occurred_at = if is_email {
                metadata
                    .get("date")
                    .and_then(serde_json::Value::as_str)
                    .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
                    .map(|time| time.with_timezone(&Utc))
                    .unwrap_or(trigger.received_at)
            } else {
                trigger.received_at
            };
            let summary = if is_email {
                format!(
                    "Email from {}: {}",
                    sender_display.or(actor).unwrap_or("unknown"),
                    if subject.trim().is_empty() {
                        "(no subject)"
                    } else {
                        subject.as_str()
                    }
                )
            } else {
                format!(
                    "{}: {}",
                    actor.unwrap_or("unknown"),
                    clip_chars(&trigger.content.text, 120)
                )
            };
            let channel = if is_email {
                "email".to_owned()
            } else if source.is_empty() {
                "chat".to_owned()
            } else {
                source.to_owned()
            };
            let event = MemoryEvent {
                id: MemoryEventId::new(),
                workspace_id,
                kind: if is_email {
                    MemoryEventKind::EmailReceived
                } else {
                    MemoryEventKind::ChatMessage
                },
                occurred_at,
                observed_at: trigger.received_at,
                direction: Some(MemoryEventDirection::Inbound),
                channel: Some(channel),
                thread_ref: Some(format!("thread:{}", trigger.thread_id)),
                summary,
                excerpt: Some(clip_chars(&trigger.content.text, 500)),
                detail_ref: format!("trigger:{}", trigger.id),
                sensitivity: Sensitivity::Internal,
                dedupe_key: format!("trigger:{}", trigger.id),
                created_at: now,
            };
            let (event, inserted) = self.insert_memory_event(event).await?;
            if inserted {
                report.events_inserted += 1;
            } else {
                report.skipped += 1;
            }

            let (email_alias, handle_alias) = match actor {
                Some(actor) if actor.contains('@') => (Some(actor), None),
                Some(actor) => (None, Some(actor)),
                None => (None, None),
            };
            if let Some(entity_id) = ensure_person_entity(
                self,
                workspace_id,
                sender_display,
                email_alias,
                handle_alias,
                now,
                &mut report,
            )
            .await?
            {
                self.link_memory_event_entity(event.id, entity_id, "from")
                    .await?;
            }
            if is_email {
                for address in metadata_strings(metadata, "to") {
                    if let Some(entity_id) = ensure_person_entity(
                        self,
                        workspace_id,
                        Some(address.as_str()),
                        Some(address.as_str()),
                        None,
                        now,
                        &mut report,
                    )
                    .await?
                    {
                        self.link_memory_event_entity(event.id, entity_id, "to")
                            .await?;
                    }
                }
            }
        }

        for draft in &drafts {
            let occurred_at = draft.approved_at.unwrap_or(draft.updated_at);
            let subject = clip_chars(draft.subject.trim(), 200);
            let event = MemoryEvent {
                id: MemoryEventId::new(),
                workspace_id,
                kind: MemoryEventKind::EmailSent,
                occurred_at,
                observed_at: draft.updated_at,
                direction: Some(MemoryEventDirection::Outbound),
                channel: Some("email".to_owned()),
                thread_ref: None,
                summary: format!(
                    "Email to {}: {}",
                    clip_chars(&draft.to_address, 200),
                    if subject.is_empty() {
                        "(no subject)"
                    } else {
                        subject.as_str()
                    }
                ),
                excerpt: Some(clip_chars(&draft.body, 500)),
                detail_ref: format!("email_draft:{}", draft.id),
                sensitivity: Sensitivity::Internal,
                dedupe_key: format!("email_draft:{}", draft.id),
                created_at: now,
            };
            let (event, inserted) = self.insert_memory_event(event).await?;
            if inserted {
                report.events_inserted += 1;
            } else {
                report.skipped += 1;
            }
            for address in draft
                .to_address
                .split(',')
                .map(str::trim)
                .filter(|value| !value.is_empty())
            {
                if let Some(entity_id) = ensure_person_entity(
                    self,
                    workspace_id,
                    Some(address),
                    Some(address),
                    None,
                    now,
                    &mut report,
                )
                .await?
                {
                    self.link_memory_event_entity(event.id, entity_id, "to")
                        .await?;
                }
            }
        }

        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sbot_domain::{
        Channel, ChannelId, ChannelKind, EmailDraft, EmailDraftId, EntityKind,
        MemoryEventDirection, Sensitivity, Trigger, TriggerContent, TriggerDisposition, TriggerId,
        now,
    };

    async fn store_with_workspace() -> (Store, WorkspaceId) {
        let store = Store::open_in_memory().expect("store");
        let workspace = store
            .get_or_create_default_workspace()
            .await
            .expect("workspace");
        (store, workspace.id)
    }

    fn entity(workspace_id: WorkspaceId, name: &str) -> Entity {
        Entity {
            id: EntityId::new(),
            workspace_id,
            kind: EntityKind::Person,
            name: name.to_owned(),
            canonical_ref: None,
            created_at: now(),
            updated_at: now(),
        }
    }

    fn event(
        workspace_id: WorkspaceId,
        kind: MemoryEventKind,
        summary: &str,
        dedupe_key: &str,
        occurred_at: DateTime<Utc>,
    ) -> MemoryEvent {
        MemoryEvent {
            id: MemoryEventId::new(),
            workspace_id,
            kind,
            occurred_at,
            observed_at: now(),
            direction: Some(MemoryEventDirection::Outbound),
            channel: Some("email".to_owned()),
            thread_ref: None,
            summary: summary.to_owned(),
            excerpt: Some(summary.to_owned()),
            detail_ref: format!("email_draft:{dedupe_key}"),
            sensitivity: Sensitivity::Internal,
            dedupe_key: dedupe_key.to_owned(),
            created_at: now(),
        }
    }

    #[tokio::test]
    async fn alias_resolution_is_workspace_scoped_and_normalized() {
        let (store, workspace) = store_with_workspace().await;
        let person = store
            .insert_entity(entity(workspace, "Alice"))
            .await
            .expect("entity");
        store
            .add_entity_alias(EntityAlias {
                workspace_id: workspace,
                entity_id: person.id,
                kind: EntityAliasKind::Email,
                value: " Alice@Example.com ".to_owned(),
                created_at: now(),
            })
            .await
            .expect("alias");

        let resolved = store
            .resolve_entity_alias(workspace, EntityAliasKind::Email, "alice@example.com")
            .await
            .expect("resolve")
            .expect("entity");
        assert_eq!(resolved.id, person.id);

        let other = store
            .insert_entity(entity(workspace, "Bob"))
            .await
            .expect("other");
        let conflict = store
            .add_entity_alias(EntityAlias {
                workspace_id: workspace,
                entity_id: other.id,
                kind: EntityAliasKind::Email,
                value: "alice@example.com".to_owned(),
                created_at: now(),
            })
            .await;
        assert!(matches!(conflict, Err(StoreError::Conflict(_))));
    }

    #[tokio::test]
    async fn events_dedupe_and_filter_by_entity_and_time() {
        let (store, workspace) = store_with_workspace().await;
        let alice = store
            .insert_entity(entity(workspace, "Alice"))
            .await
            .expect("entity");
        let earlier = now() - chrono::Duration::days(40);
        let (first, inserted) = store
            .insert_memory_event(event(
                workspace,
                MemoryEventKind::EmailSent,
                "Sent the contract to Alice",
                "emd_1",
                earlier,
            ))
            .await
            .expect("event");
        assert!(inserted);
        store
            .link_memory_event_entity(first.id, alice.id, "to")
            .await
            .expect("link");

        let (duplicate, inserted) = store
            .insert_memory_event(event(
                workspace,
                MemoryEventKind::EmailSent,
                "Sent the contract to Alice",
                "emd_1",
                earlier,
            ))
            .await
            .expect("duplicate");
        assert!(!inserted);
        assert_eq!(duplicate.id, first.id);

        let events = store
            .list_memory_events(workspace, Some(alice.id), None, None, None, 10)
            .await
            .expect("timeline");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].id, first.id);

        let recent = store
            .list_memory_events(
                workspace,
                None,
                Some(MemoryEventKind::EmailSent),
                Some(now() - chrono::Duration::days(30)),
                None,
                10,
            )
            .await
            .expect("recent");
        assert!(recent.is_empty());
    }

    #[tokio::test]
    async fn event_search_uses_fts() {
        let (store, workspace) = store_with_workspace().await;
        store
            .insert_memory_event(event(
                workspace,
                MemoryEventKind::EmailSent,
                "Contract renewal terms",
                "emd_2",
                now(),
            ))
            .await
            .expect("event");
        let hits = store
            .search_memory_events(workspace, "contract", 10)
            .await
            .expect("search");
        assert_eq!(hits.len(), 1);
    }

    #[tokio::test]
    async fn backfill_projects_email_triggers_and_sent_drafts() {
        let (store, workspace) = store_with_workspace().await;
        let channel = store
            .ensure_channel(Channel {
                id: ChannelId::new(),
                workspace_id: workspace,
                kind: ChannelKind::Email,
                config: serde_json::json!({}),
                enabled: true,
                read_position: None,
                created_at: now(),
            })
            .await
            .expect("channel");
        let thread = store
            .get_or_create_thread(channel.id, "thread-1", None)
            .await
            .expect("thread");
        let received = now() - chrono::Duration::days(35);
        store
            .insert_trigger(Trigger {
                id: TriggerId::new(),
                workspace_id: workspace,
                channel_id: channel.id,
                thread_id: thread.id,
                external_id: Some("msg-1".to_owned()),
                actor: Some("alice@example.com".to_owned()),
                content: TriggerContent {
                    text: "Please review the contract renewal terms.".to_owned(),
                    attachments: Vec::new(),
                    metadata: serde_json::json!({
                        "source": "imap",
                        "subject": "Contract renewal",
                        "from": "Alice",
                        "to": ["bob@example.com"],
                        "date": received.to_rfc3339(),
                        "message_id": "msg-1"
                    }),
                },
                disposition: TriggerDisposition::Accepted,
                received_at: received,
            })
            .await
            .expect("trigger");
        store
            .create_email_draft(EmailDraft {
                id: EmailDraftId::new(),
                workspace_id: workspace,
                to_address: "alice@example.com".to_owned(),
                subject: "Re: Contract renewal".to_owned(),
                body: "Agreed, I will send the signed copy tomorrow.".to_owned(),
                in_reply_to: Some("msg-1".to_owned()),
                references: Vec::new(),
                state: EmailDraftState::Queued,
                created_by: "user".to_owned(),
                created_at: now(),
                updated_at: now(),
                approved_at: Some(now()),
                rejected_at: None,
                error: None,
            })
            .await
            .expect("draft");

        let report = store
            .backfill_memory_events(workspace, 100)
            .await
            .expect("backfill");
        assert_eq!(report.triggers_scanned, 1);
        assert_eq!(report.drafts_scanned, 1);
        assert_eq!(report.events_inserted, 2);

        let alice = store
            .resolve_entity(workspace, "alice@example.com")
            .await
            .expect("resolve")
            .expect("alice");
        let events = store
            .list_memory_events(workspace, Some(alice.id), None, None, None, 10)
            .await
            .expect("timeline");
        assert_eq!(events.len(), 2);
        assert!(
            events
                .iter()
                .any(|event| event.kind == MemoryEventKind::EmailReceived)
        );
        assert!(
            events
                .iter()
                .any(|event| event.kind == MemoryEventKind::EmailSent)
        );

        let again = store
            .backfill_memory_events(workspace, 100)
            .await
            .expect("backfill again");
        assert_eq!(again.events_inserted, 0);
        assert_eq!(again.skipped, 2);
    }
}
