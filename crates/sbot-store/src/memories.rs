//! Memory persistence, FTS5 search and core-memory listing.

use rusqlite::{Connection, params};
use sbot_domain::{EventKind, Memory, MemoryId, MemoryState, WorkspaceId};
use serde_json::json;

use crate::codec;
use crate::rows;
use crate::{Store, StoreError, append_event_tx};

const MEMORY_COLUMNS: &str = "id, workspace_id, project_id, scope_type, scope_id, tier, kind,
     title, content, search_text, content_hash, confidence, sensitivity, state, pinned,
     source_type, source_ref, created_at, updated_at";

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
    pub async fn update_memory(&self, memory: Memory) -> Result<Memory, StoreError> {
        self.with_write(|conn| {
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
            let search_text = format!("{}\n{}", updated.title, updated.content);
            let content_hash = codec::sha256_hex(updated.content.as_bytes());
            conn.execute(
                "UPDATE memories
                 SET project_id = ?2, scope_type = ?3, scope_id = ?4, tier = ?5, kind = ?6,
                     title = ?7, content = ?8, search_text = ?9, content_hash = ?10,
                     confidence = ?11, sensitivity = ?12, state = ?13, pinned = ?14,
                     source_type = ?15, source_ref = ?16, updated_at = ?17
                 WHERE id = ?1",
                params![
                    updated.id.as_str(),
                    updated.project_id.map(|id| id.as_str()),
                    codec::wire(&updated.scope)?,
                    &updated.scope_id,
                    codec::wire(&updated.tier)?,
                    codec::wire(&updated.kind)?,
                    &updated.title,
                    &updated.content,
                    search_text,
                    content_hash,
                    f64::from(updated.confidence),
                    codec::wire(&updated.sensitivity)?,
                    codec::wire(&updated.state)?,
                    i64::from(updated.pinned),
                    codec::wire(&updated.source)?,
                    &updated.source_ref,
                    codec::millis(updated.updated_at),
                ],
            )?;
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
