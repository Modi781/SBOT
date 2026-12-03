//! Memory persistence, FTS5 search, core-memory listing and version history.

use chrono::{DateTime, Utc};
use rusqlite::{Connection, params};
use sbot_domain::{EventKind, Memory, MemoryId, MemoryKind, MemoryState, MemoryTier, WorkspaceId};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::codec;
use crate::rows;
use crate::{Store, StoreError, append_event_tx};

const MEMORY_COLUMNS: &str = "id, workspace_id, project_id, scope_type, scope_id, tier, kind,
     title, content, search_text, content_hash, confidence, sensitivity, state, pinned,
     source_type, source_ref, created_at, updated_at";

const VERSION_COLUMNS: &str = "id, version, title, content, tier, kind, state, confidence,
     pinned, source_ref, edited_by, reason, created_at";

/// One immutable snapshot of a memory's reviewable fields.
///
/// Versions are append-only: updates create a new row and rollback restores a
/// snapshot by writing a new version, so history is never rewritten.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryVersion {
    pub id: String,
    pub version: i64,
    pub title: String,
    pub content: String,
    pub tier: MemoryTier,
    pub kind: MemoryKind,
    pub state: MemoryState,
    pub confidence: f32,
    pub pinned: bool,
    pub source_ref: Option<String>,
    pub edited_by: String,
    pub reason: Option<String>,
    pub created_at: DateTime<Utc>,
}

fn fetch_memory(conn: &Connection, id: MemoryId) -> Result<Memory, StoreError> {
    codec::query_opt(
        conn,
        &format!("SELECT {MEMORY_COLUMNS} FROM memories WHERE id = ?1"),
        params![id.as_str()],
        rows::memory,
    )?
    .ok_or_else(|| StoreError::NotFound {
        kind: "memory",
        id: id.to_string(),
    })
}

fn fetch_memory_version(
    conn: &Connection,
    memory_id: MemoryId,
    version: i64,
) -> Result<MemoryVersion, StoreError> {
    fetch_memory_version_with_workspace(conn, memory_id, version).map(|(_, version)| version)
}

fn fetch_memory_version_with_workspace(
    conn: &Connection,
    memory_id: MemoryId,
    version: i64,
) -> Result<(String, MemoryVersion), StoreError> {
    let found = codec::query_opt(
        conn,
        &format!(
            "SELECT workspace_id, {VERSION_COLUMNS} FROM memory_versions
             WHERE memory_id = ?1 AND version = ?2"
        ),
        params![memory_id.as_str(), version],
        |row| {
            let workspace_id: String = row.get("workspace_id")?;
            rows::memory_version(row).map(|version| (workspace_id, version))
        },
    )?;
    found.ok_or_else(|| StoreError::NotFound {
        kind: "memory_version",
        id: format!("{memory_id}@{version}"),
    })
}

fn next_version(conn: &Connection, memory_id: MemoryId) -> Result<i64, StoreError> {
    let max: i64 = conn.query_row(
        "SELECT COALESCE(MAX(version), 0) FROM memory_versions WHERE memory_id = ?1",
        params![memory_id.as_str()],
        |row| row.get(0),
    )?;
    Ok(max.saturating_add(1))
}

fn insert_version_row(
    conn: &Connection,
    memory: &Memory,
    version: i64,
    edited_by: &str,
    reason: Option<&str>,
) -> Result<(), StoreError> {
    conn.execute(
        "INSERT INTO memory_versions
             (id, memory_id, workspace_id, version, title, content, tier, kind, state,
              confidence, pinned, source_ref, edited_by, reason, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
        params![
            format!("mv_{}", ulid::Ulid::new()),
            memory.id.as_str(),
            memory.workspace_id.as_str(),
            version,
            &memory.title,
            &memory.content,
            codec::wire(&memory.tier)?,
            codec::wire(&memory.kind)?,
            codec::wire(&memory.state)?,
            f64::from(memory.confidence),
            i64::from(memory.pinned),
            &memory.source_ref,
            edited_by,
            reason,
            codec::millis(codec::now_millis()),
        ],
    )?;
    Ok(())
}

/// Write the mutable memory columns shared by update and rollback.
fn write_memory_fields(conn: &Connection, memory: &Memory) -> Result<(), StoreError> {
    let search_text = format!("{}\n{}", memory.title, memory.content);
    let content_hash = codec::sha256_hex(memory.content.as_bytes());
    conn.execute(
        "UPDATE memories
         SET project_id = ?2, scope_type = ?3, scope_id = ?4, tier = ?5, kind = ?6,
             title = ?7, content = ?8, search_text = ?9, content_hash = ?10,
             confidence = ?11, sensitivity = ?12, state = ?13, pinned = ?14,
             source_type = ?15, source_ref = ?16, updated_at = ?17
         WHERE id = ?1",
        params![
            memory.id.as_str(),
            memory.project_id.map(|id| id.as_str()),
            codec::wire(&memory.scope)?,
            &memory.scope_id,
            codec::wire(&memory.tier)?,
            codec::wire(&memory.kind)?,
            &memory.title,
            &memory.content,
            search_text,
            content_hash,
            f64::from(memory.confidence),
            codec::wire(&memory.sensitivity)?,
            codec::wire(&memory.state)?,
            i64::from(memory.pinned),
            codec::wire(&memory.source)?,
            &memory.source_ref,
            codec::millis(memory.updated_at),
        ],
    )?;
    Ok(())
}

/// Fields whose change appends a new version.
fn versioned_fields_changed(left: &Memory, right: &Memory) -> bool {
    left.title != right.title
        || left.content != right.content
        || left.tier != right.tier
        || left.kind != right.kind
        || left.state != right.state
        || left.confidence != right.confidence
        || left.pinned != right.pinned
}

/// Build a safe FTS5 prefix query from arbitrary user input.
///
/// Only alphanumeric/underscore runs become terms and every term is emitted as
/// `<term>*`, so `记忆` matches the unicode61 token `记忆系统`. Reserved FTS5
/// boolean words are quoted so user text is never interpreted as an operator,
/// and all other operators/punctuation are stripped.
fn fts_prefix_query(query: &str) -> Option<String> {
    let mut terms = Vec::new();
    let mut current = String::new();
    for ch in query.chars() {
        if ch.is_alphanumeric() || ch == '_' {
            current.push(ch);
        } else if !current.is_empty() {
            terms.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        terms.push(current);
    }
    // A run of only underscores is not a useful FTS token.
    terms.retain(|term| term.chars().any(char::is_alphanumeric));
    if terms.is_empty() {
        return None;
    }
    Some(
        terms
            .iter()
            .take(32)
            .map(|term| {
                if term.eq_ignore_ascii_case("and")
                    || term.eq_ignore_ascii_case("or")
                    || term.eq_ignore_ascii_case("not")
                    || term.eq_ignore_ascii_case("near")
                {
                    format!("\"{term}\"")
                } else {
                    format!("{term}*")
                }
            })
            .collect::<Vec<_>>()
            .join(" AND "),
    )
}

impl Store {
    /// Insert a memory and emit `memory_created`.
    pub async fn insert_memory(&self, memory: Memory) -> Result<Memory, StoreError> {
        let memory = Memory {
            created_at: codec::truncate(memory.created_at),
            updated_at: codec::truncate(memory.updated_at),
            ..memory
        };
        self.with_write(|conn| {
            let search_text = format!("{}\n{}", memory.title, memory.content);
            let content_hash = codec::sha256_hex(memory.content.as_bytes());
            conn.execute(
                "INSERT INTO memories
                     (id, workspace_id, project_id, scope_type, scope_id, tier, kind,
                      title, content, search_text, content_hash, confidence, sensitivity,
                      state, pinned, source_type, source_ref, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13,
                         ?14, ?15, ?16, ?17, ?18, ?19)",
                params![
                    memory.id.as_str(),
                    memory.workspace_id.as_str(),
                    memory.project_id.map(|id| id.as_str()),
                    codec::wire(&memory.scope)?,
                    &memory.scope_id,
                    codec::wire(&memory.tier)?,
                    codec::wire(&memory.kind)?,
                    &memory.title,
                    &memory.content,
                    search_text,
                    content_hash,
                    f64::from(memory.confidence),
                    codec::wire(&memory.sensitivity)?,
                    codec::wire(&memory.state)?,
                    i64::from(memory.pinned),
                    codec::wire(&memory.source)?,
                    &memory.source_ref,
                    codec::millis(memory.created_at),
                    codec::millis(memory.updated_at),
                ],
            )
            .map_err(|err| codec::conflict(err, format!("memory already exists: {}", memory.id)))?;
            insert_version_row(conn, &memory, 1, memory.source.as_str(), None)?;
            append_event_tx(
                conn,
                memory.workspace_id,
                EventKind::MemoryCreated,
                memory.id.as_str(),
                codec::to_value(&memory, "memory")?,
            )?;
            Ok(memory)
        })
        .await
    }

    /// Fetch a memory by id.
    pub async fn get_memory(&self, id: MemoryId) -> Result<Option<Memory>, StoreError> {
        self.with_read(|conn| {
            codec::query_opt(
                conn,
                &format!("SELECT {MEMORY_COLUMNS} FROM memories WHERE id = ?1"),
                params![id.as_str()],
                rows::memory,
            )
        })
        .await
    }

    /// List memories in a workspace, optionally filtered by state.
    pub async fn list_memories(
        &self,
        workspace_id: WorkspaceId,
        state: Option<MemoryState>,
    ) -> Result<Vec<Memory>, StoreError> {
        self.with_read(|conn| match state {
            Some(state) => codec::query_vec(
                conn,
                &format!(
                    "SELECT {MEMORY_COLUMNS} FROM memories
                     WHERE workspace_id = ?1 AND state = ?2
                     ORDER BY updated_at DESC, id DESC"
                ),
                params![workspace_id.as_str(), codec::wire(&state)?],
                rows::memory,
            ),
            None => codec::query_vec(
                conn,
                &format!(
                    "SELECT {MEMORY_COLUMNS} FROM memories
                     WHERE workspace_id = ?1
                     ORDER BY updated_at DESC, id DESC"
                ),
                params![workspace_id.as_str()],
                rows::memory,
            ),
        })
        .await
    }

    /// Replace the mutable fields of an existing memory and emit `memory_updated`.
    ///
    /// A new version row is appended only when a versioned field actually
    /// changes; `edited_by` is recorded as `system`.
    pub async fn update_memory(&self, memory: Memory) -> Result<Memory, StoreError> {
        self.update_memory_audited(memory, "system", None).await
    }

    /// Update a memory and attribute the change to `edited_by`.
    ///
    /// Review/promote/rollback paths use this to keep an accurate audit trail
    /// in `memory_versions`; history rows are never deleted.
    pub async fn update_memory_audited(
        &self,
        memory: Memory,
        edited_by: impl Into<String>,
        reason: Option<String>,
    ) -> Result<Memory, StoreError> {
        let edited_by = edited_by.into();
        if edited_by.trim().is_empty() {
            return Err(StoreError::Validation("edited_by is required".to_owned()));
        }
        self.with_write(move |conn| {
            let existing = fetch_memory(conn, memory.id)?;
            if existing.workspace_id != memory.workspace_id {
                return Err(StoreError::Conflict(format!(
                    "memory {} belongs to workspace {}",
                    memory.id, existing.workspace_id
                )));
            }
            let updated_at = codec::now_millis();
            let updated = Memory {
                workspace_id: existing.workspace_id,
                created_at: existing.created_at,
                updated_at,
                ..memory
            };
            write_memory_fields(conn, &updated)?;
            if versioned_fields_changed(&existing, &updated) {
                let version = next_version(conn, updated.id)?;
                insert_version_row(conn, &updated, version, &edited_by, reason.as_deref())?;
            }
            append_event_tx(
                conn,
                updated.workspace_id,
                EventKind::MemoryUpdated,
                updated.id.as_str(),
                codec::to_value(&updated, "memory")?,
            )?;
            Ok(updated)
        })
        .await
    }

    /// List versions for a memory, newest first.
    pub async fn list_memory_versions(
        &self,
        memory_id: MemoryId,
        limit: usize,
    ) -> Result<Vec<MemoryVersion>, StoreError> {
        let limit = codec::sql_limit(limit);
        self.with_read(|conn| {
            // Surface a missing memory as `NotFound` instead of an empty list.
            fetch_memory(conn, memory_id)?;
            codec::query_vec(
                conn,
                &format!(
                    "SELECT {VERSION_COLUMNS} FROM memory_versions
                     WHERE memory_id = ?1
                     ORDER BY version DESC
                     LIMIT ?2"
                ),
                params![memory_id.as_str(), limit],
                rows::memory_version,
            )
        })
        .await
    }

    /// Fetch a single snapshot of a memory.
    pub async fn get_memory_version(
        &self,
        memory_id: MemoryId,
        version: i64,
    ) -> Result<MemoryVersion, StoreError> {
        self.with_read(|conn| fetch_memory_version(conn, memory_id, version))
            .await
    }

    /// Restore a historical snapshot and append a new version.
    ///
    /// The snapshot must belong to `memory_id` and its recorded workspace must
    /// match the memory's workspace. Version history is preserved: rollback is
    /// itself a new version attributed to `edited_by`.
    pub async fn rollback_memory(
        &self,
        memory_id: MemoryId,
        version: i64,
        edited_by: impl Into<String>,
        reason: Option<String>,
    ) -> Result<Memory, StoreError> {
        if version < 1 {
            return Err(StoreError::Validation(
                "version must be greater than zero".to_owned(),
            ));
        }
        let edited_by = edited_by.into();
        if edited_by.trim().is_empty() {
            return Err(StoreError::Validation("edited_by is required".to_owned()));
        }
        self.with_write(move |conn| {
            let current = fetch_memory(conn, memory_id)?;
            let (snapshot_workspace, snapshot) =
                fetch_memory_version_with_workspace(conn, memory_id, version)?;
            if snapshot_workspace != current.workspace_id.as_str() {
                return Err(StoreError::Conflict(format!(
                    "version {version} of memory {memory_id} belongs to another workspace"
                )));
            }
            let restored = Memory {
                title: snapshot.title,
                content: snapshot.content,
                tier: snapshot.tier,
                kind: snapshot.kind,
                state: snapshot.state,
                confidence: snapshot.confidence,
                pinned: snapshot.pinned,
                source_ref: snapshot.source_ref,
                updated_at: codec::now_millis(),
                ..current
            };
            write_memory_fields(conn, &restored)?;
            let next = next_version(conn, memory_id)?;
            insert_version_row(conn, &restored, next, &edited_by, reason.as_deref())?;
            append_event_tx(
                conn,
                restored.workspace_id,
                EventKind::MemoryUpdated,
                restored.id.as_str(),
                codec::to_value(&restored, "memory")?,
            )?;
            Ok(restored)
        })
        .await
    }

    /// Hard-delete a memory. The FTS delete trigger removes index rows and an
    /// optional `memory_vec` table (when an embedding extension is installed)
    /// is cleaned up in the same transaction.
    pub async fn delete_memory(&self, id: MemoryId) -> Result<(), StoreError> {
        self.with_write(|conn| {
            let memory = fetch_memory(conn, id)?;
            let content_hash = codec::sha256_hex(memory.content.as_bytes());
            conn.execute("DELETE FROM memories WHERE id = ?1", params![id.as_str()])?;
            let has_vectors: i64 = conn.query_row(
                "SELECT COUNT(*) FROM sqlite_master
                 WHERE type = 'table' AND name = 'memory_vec'",
                [],
                |row| row.get(0),
            )?;
            if has_vectors > 0 {
                conn.execute(
                    "DELETE FROM memory_vec WHERE memory_id = ?1",
                    params![id.as_str()],
                )?;
            }
            append_event_tx(
                conn,
                memory.workspace_id,
                EventKind::MemoryDeleted,
                id.as_str(),
                json!({
                    "id": id,
                    "workspace_id": memory.workspace_id,
                    "content_hash": content_hash,
                }),
            )?;
            Ok(())
        })
        .await
    }

    /// Full-text search active memories using BM25 ranking and prefix matching.
    pub async fn search_memories(
        &self,
        workspace_id: WorkspaceId,
        query: &str,
        limit: usize,
    ) -> Result<Vec<Memory>, StoreError> {
        let Some(match_query) = fts_prefix_query(query) else {
            return Ok(Vec::new());
        };
        let limit = codec::sql_limit(limit);
        self.with_read(|conn| {
            codec::query_vec(
                conn,
                "SELECT m.*
                 FROM memories_fts
                 JOIN memories m ON m.rowid = memories_fts.rowid
                 WHERE memories_fts MATCH ?1
                   AND m.workspace_id = ?2
                   AND m.state = 'active'
                 ORDER BY bm25(memories_fts), m.updated_at DESC, m.id DESC
                 LIMIT ?3",
                params![match_query, workspace_id.as_str(), limit],
                rows::memory,
            )
        })
        .await
    }

    /// List active core-tier memories for prompt injection.
    pub async fn list_core_memories(
        &self,
        workspace_id: WorkspaceId,
    ) -> Result<Vec<Memory>, StoreError> {
        self.with_read(|conn| {
            codec::query_vec(
                conn,
                &format!(
                    "SELECT {MEMORY_COLUMNS} FROM memories
                     WHERE workspace_id = ?1 AND tier = 'core' AND state = 'active'
                     ORDER BY pinned DESC, updated_at DESC, id DESC"
                ),
                params![workspace_id.as_str()],
                rows::memory,
            )
        })
        .await
    }
}
