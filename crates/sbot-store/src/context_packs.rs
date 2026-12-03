//! Context pack v0 persistence.
//!
//! Packs are workspace-scoped and optionally attached to one task. Every
//! mutation appends an `audit_recorded` event with a `change:context_pack_*`
//! marker; source bodies are never written to the event log.

use rusqlite::{Connection, OptionalExtension, params};
use sbot_domain::{
    ContextPack, ContextPackId, ContextPackState, ContextSource, EventKind, TaskId, WorkspaceId,
};
use serde_json::json;

use crate::codec;
use crate::rows;
use crate::{Store, StoreError, append_event_tx};

const CONTEXT_PACK_COLUMNS: &str =
    "id, workspace_id, task_id, name, sources_json, state, created_at";
/// Bounds that keep malformed API input from bloating the projection.
const MAX_NAME_CHARS: usize = 200;
const MAX_SOURCES: usize = 64;
const MAX_URI_CHARS: usize = 4_096;
const MAX_LABEL_CHARS: usize = 200;

fn fetch_context_pack(conn: &Connection, id: ContextPackId) -> Result<ContextPack, StoreError> {
    codec::query_opt(
        conn,
        &format!("SELECT {CONTEXT_PACK_COLUMNS} FROM context_packs WHERE id = ?1"),
        params![id.as_str()],
        rows::context_pack,
    )?
    .ok_or_else(|| StoreError::NotFound {
        kind: "context_pack",
        id: id.to_string(),
    })
}

fn validate_sources(sources: &[ContextSource]) -> Result<(), StoreError> {
    if sources.len() > MAX_SOURCES {
        return Err(StoreError::Validation(format!(
            "context pack exceeds {MAX_SOURCES} sources"
        )));
    }
    for source in sources {
        if source.uri.trim().is_empty() {
            return Err(StoreError::Validation(
                "context source uri must not be empty".to_owned(),
            ));
        }
        if source.uri.chars().count() > MAX_URI_CHARS {
            return Err(StoreError::Validation(format!(
                "context source uri exceeds {MAX_URI_CHARS} characters"
            )));
        }
        if source.uri.chars().any(char::is_control) {
            return Err(StoreError::Validation(
                "context source uri contains control characters".to_owned(),
            ));
        }
        if let Some(label) = &source.label
            && label.chars().count() > MAX_LABEL_CHARS
        {
            return Err(StoreError::Validation(format!(
                "context source label exceeds {MAX_LABEL_CHARS} characters"
            )));
        }
    }
    Ok(())
}

fn verify_task_workspace(
    conn: &Connection,
    workspace_id: WorkspaceId,
    task_id: TaskId,
) -> Result<(), StoreError> {
    let task_workspace: Option<String> = conn
        .query_row(
            "SELECT workspace_id FROM tasks WHERE id = ?1",
            params![task_id.as_str()],
            |row| row.get(0),
        )
        .optional()?;
    let task_workspace = task_workspace.ok_or_else(|| StoreError::NotFound {
        kind: "task",
        id: task_id.to_string(),
    })?;
    let task_workspace: WorkspaceId = codec::parse_id(&task_workspace, "workspace")?;
    if task_workspace != workspace_id {
        return Err(StoreError::Validation(format!(
            "task {task_id} belongs to another workspace"
        )));
    }
    Ok(())
}

fn validate_name(name: &Option<String>) -> Result<(), StoreError> {
    let Some(name) = name else {
        return Ok(());
    };
    if name.trim().is_empty() {
        return Err(StoreError::Validation(
            "context pack name must not be empty".to_owned(),
        ));
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(StoreError::Validation(format!(
            "context pack name exceeds {MAX_NAME_CHARS} characters"
        )));
    }
    Ok(())
}

impl Store {
    /// Insert a context pack and emit `audit_recorded` with
    /// `change=context_pack_created`.
    pub async fn create_context_pack(&self, pack: ContextPack) -> Result<ContextPack, StoreError> {
        validate_name(&pack.name)?;
        validate_sources(&pack.sources)?;
        let pack = ContextPack {
            created_at: codec::truncate(pack.created_at),
            ..pack
        };
        self.with_write(|conn| {
            if let Some(task_id) = pack.task_id {
                verify_task_workspace(conn, pack.workspace_id, task_id)?;
            }
            let sources_json = codec::to_json(&pack.sources, "context_pack.sources")?;
            conn.execute(
                "INSERT INTO context_packs
                     (id, workspace_id, task_id, name, sources_json, state, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    pack.id.as_str(),
                    pack.workspace_id.as_str(),
                    pack.task_id.map(|id| id.as_str()),
                    &pack.name,
                    sources_json,
                    codec::wire(&pack.state)?,
                    codec::millis(pack.created_at),
                ],
            )
            .map_err(|err| {
                codec::conflict(err, format!("context pack already exists: {}", pack.id))
            })?;
            append_event_tx(
                conn,
                pack.workspace_id,
                EventKind::AuditRecorded,
                pack.id.as_str(),
                json!({
                    "change": "context_pack_created",
                    "context_pack_id": pack.id,
                    "workspace_id": pack.workspace_id,
                    "task_id": pack.task_id,
                    "name": pack.name,
                    "source_count": pack.sources.len(),
                }),
            )?;
            Ok(pack)
        })
        .await
    }

    /// Fetch a context pack by id.
    pub async fn get_context_pack(
        &self,
        id: ContextPackId,
    ) -> Result<Option<ContextPack>, StoreError> {
        self.with_read(|conn| {
            codec::query_opt(
                conn,
                &format!("SELECT {CONTEXT_PACK_COLUMNS} FROM context_packs WHERE id = ?1"),
                params![id.as_str()],
                rows::context_pack,
            )
        })
        .await
    }

    /// List workspace packs newest first, optionally filtered by state.
    pub async fn list_context_packs(
        &self,
        workspace_id: WorkspaceId,
        state: Option<ContextPackState>,
    ) -> Result<Vec<ContextPack>, StoreError> {
        self.with_read(|conn| match state {
            Some(state) => codec::query_vec(
                conn,
                &format!(
                    "SELECT {CONTEXT_PACK_COLUMNS} FROM context_packs
                     WHERE workspace_id = ?1 AND state = ?2
                     ORDER BY created_at DESC, id DESC"
                ),
                params![workspace_id.as_str(), codec::wire(&state)?],
                rows::context_pack,
            ),
            None => codec::query_vec(
                conn,
                &format!(
                    "SELECT {CONTEXT_PACK_COLUMNS} FROM context_packs
                     WHERE workspace_id = ?1
                     ORDER BY created_at DESC, id DESC"
                ),
                params![workspace_id.as_str()],
                rows::context_pack,
            ),
        })
        .await
    }

    /// The active pack currently attached to a task, if any.
    pub async fn active_context_pack_for_task(
        &self,
        task_id: TaskId,
    ) -> Result<Option<ContextPack>, StoreError> {
        self.with_read(|conn| {
            codec::query_opt(
                conn,
                &format!(
                    "SELECT {CONTEXT_PACK_COLUMNS} FROM context_packs
                     WHERE task_id = ?1 AND state = 'active'
                     ORDER BY created_at DESC, id DESC LIMIT 1"
                ),
                params![task_id.as_str()],
                rows::context_pack,
            )
        })
        .await
    }

    /// Replace a pack's sources and emit `change=context_pack_updated`.
    pub async fn update_context_pack_sources(
        &self,
        id: ContextPackId,
        sources: Vec<ContextSource>,
    ) -> Result<ContextPack, StoreError> {
        validate_sources(&sources)?;
        self.with_write(|conn| {
            let pack = fetch_context_pack(conn, id)?;
            let sources_json = codec::to_json(&sources, "context_pack.sources")?;
            conn.execute(
                "UPDATE context_packs SET sources_json = ?2 WHERE id = ?1",
                params![id.as_str(), sources_json],
            )?;
            append_event_tx(
                conn,
                pack.workspace_id,
                EventKind::AuditRecorded,
                pack.id.as_str(),
                json!({
                    "change": "context_pack_updated",
                    "context_pack_id": pack.id,
                    "workspace_id": pack.workspace_id,
                    "source_count": sources.len(),
                }),
            )?;
            Ok(ContextPack { sources, ..pack })
        })
        .await
    }

    /// Archive a pack. Idempotent when already archived.
    pub async fn archive_context_pack(&self, id: ContextPackId) -> Result<ContextPack, StoreError> {
        self.with_write(|conn| {
            let pack = fetch_context_pack(conn, id)?;
            if pack.state == ContextPackState::Archived {
                return Ok(pack);
            }
            conn.execute(
                "UPDATE context_packs SET state = 'archived' WHERE id = ?1",
                params![id.as_str()],
            )?;
            append_event_tx(
                conn,
                pack.workspace_id,
                EventKind::AuditRecorded,
                pack.id.as_str(),
                json!({
                    "change": "context_pack_archived",
                    "context_pack_id": pack.id,
                    "workspace_id": pack.workspace_id,
                }),
            )?;
            Ok(ContextPack {
                state: ContextPackState::Archived,
                ..pack
            })
        })
        .await
    }

    /// Delete a pack row and emit `change=context_pack_deleted`.
    ///
    /// Tasks are unaffected: the pack's `task_id` is not a foreign key and
    /// task deletion never touches packs.
    pub async fn delete_context_pack(&self, id: ContextPackId) -> Result<(), StoreError> {
        self.with_write(|conn| {
            let pack = fetch_context_pack(conn, id)?;
            conn.execute(
                "DELETE FROM context_packs WHERE id = ?1",
                params![id.as_str()],
            )?;
            append_event_tx(
                conn,
                pack.workspace_id,
                EventKind::AuditRecorded,
                pack.id.as_str(),
                json!({
                    "change": "context_pack_deleted",
                    "context_pack_id": pack.id,
                    "workspace_id": pack.workspace_id,
                    "task_id": pack.task_id,
                }),
            )?;
            Ok(())
        })
        .await
    }

    /// Attach an active pack to a task in the same workspace.
    ///
    /// Re-attaching the same task is idempotent and does not emit an event.
    pub async fn attach_context_pack_to_task(
        &self,
        id: ContextPackId,
        task_id: TaskId,
    ) -> Result<ContextPack, StoreError> {
        self.with_write(|conn| {
            let pack = fetch_context_pack(conn, id)?;
            if pack.state != ContextPackState::Active {
                return Err(StoreError::Conflict(format!(
                    "context pack {id} is archived"
                )));
            }
            if pack.task_id == Some(task_id) {
                return Ok(pack);
            }
            verify_task_workspace(conn, pack.workspace_id, task_id)?;
            conn.execute(
                "UPDATE context_packs SET task_id = ?2 WHERE id = ?1",
                params![id.as_str(), task_id.as_str()],
            )?;
            append_event_tx(
                conn,
                pack.workspace_id,
                EventKind::AuditRecorded,
                pack.id.as_str(),
                json!({
                    "change": "context_pack_attached",
                    "context_pack_id": pack.id,
                    "workspace_id": pack.workspace_id,
                    "task_id": task_id,
                }),
            )?;
            Ok(ContextPack {
                task_id: Some(task_id),
                ..pack
            })
        })
        .await
    }
}
