//! Memory persistence, FTS5 search, core-memory listing and version history.

use chrono::{DateTime, Utc};
use rusqlite::{Connection, params};
use sbot_domain::{
    BotId, EventKind, Memory, MemoryConflict, MemoryId, MemoryKind, MemoryScope, MemoryState,
    MemoryTier, ProjectId, WorkspaceId,
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::codec;
use crate::rows;
use crate::{Store, StoreError, append_event_tx};

const MEMORY_COLUMNS: &str = "id, workspace_id, project_id, scope_type, scope_id, tier, kind,
     title, content, search_text, content_hash, confidence, sensitivity, state, pinned,
     superseded_by, valid_from, valid_to, source_type, source_ref, created_at, updated_at";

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
             superseded_by = ?15, valid_from = ?16, valid_to = ?17,
             source_type = ?18, source_ref = ?19, updated_at = ?20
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
            memory.superseded_by.map(|id| id.as_str()),
            codec::opt_millis(memory.valid_from),
            codec::opt_millis(memory.valid_to),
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
        || left.superseded_by != right.superseded_by
        || left.valid_from != right.valid_from
        || left.valid_to != right.valid_to
}

/// Build a safe FTS5 prefix query from arbitrary user input.
///
/// Only alphanumeric/underscore runs become terms and every term is emitted as
/// `<term>*`, so `记忆` matches the unicode61 token `记忆系统`. Reserved FTS5
/// boolean words are quoted so user text is never interpreted as an operator,
/// and all other operators/punctuation are stripped.
pub(crate) fn fts_prefix_query(query: &str) -> Option<String> {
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
        let created_at = codec::truncate(memory.created_at);
        let memory = Memory {
            created_at,
            updated_at: codec::truncate(memory.updated_at),
            valid_from: memory.valid_from.or(Some(created_at)),
            ..memory
        };
        self.with_write(|conn| {
            let search_text = format!("{}\n{}", memory.title, memory.content);
            let content_hash = codec::sha256_hex(memory.content.as_bytes());
            conn.execute(
                "INSERT INTO memories
                     (id, workspace_id, project_id, scope_type, scope_id, tier, kind,
                      title, content, search_text, content_hash, confidence, sensitivity,
                      state, pinned, superseded_by, valid_from, valid_to,
                      source_type, source_ref, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13,
                         ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22)",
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
                    memory.superseded_by.map(|id| id.as_str()),
                    codec::opt_millis(memory.valid_from),
                    codec::opt_millis(memory.valid_to),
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

    /// List memories partitioned to one project.
    ///
    /// `workspace_id` and `project_id` are both part of the predicate so a
    /// project-scoped query cannot cross either boundary. `states` filters the
    /// lifecycle state; `None` returns every state (the recall path passes
    /// `active` explicitly).
    pub async fn list_project_memories(
        &self,
        workspace_id: WorkspaceId,
        project_id: ProjectId,
        states: Option<&[MemoryState]>,
    ) -> Result<Vec<Memory>, StoreError> {
        let states_json = match states {
            Some(states) => {
                let names = states.iter().map(MemoryState::as_str).collect::<Vec<_>>();
                Some(codec::to_json(&names, "memory.states")?)
            }
            None => None,
        };
        self.with_read(move |conn| match states_json {
            Some(states_json) => codec::query_vec(
                conn,
                &format!(
                    "SELECT {MEMORY_COLUMNS} FROM memories
                     WHERE workspace_id = ?1 AND project_id = ?2
                       AND state IN (SELECT value FROM json_each(?3))
                     ORDER BY updated_at DESC, id DESC"
                ),
                params![workspace_id.as_str(), project_id.as_str(), states_json],
                rows::memory,
            ),
            None => codec::query_vec(
                conn,
                &format!(
                    "SELECT {MEMORY_COLUMNS} FROM memories
                     WHERE workspace_id = ?1 AND project_id = ?2
                     ORDER BY updated_at DESC, id DESC"
                ),
                params![workspace_id.as_str(), project_id.as_str()],
                rows::memory,
            ),
        })
        .await
    }

    /// Find active or candidate memories in the same scope and kind that may
    /// conflict with `exclude_id`.
    ///
    /// The subject memory is excluded from the result; every other row is
    /// scored against it with [`crate::conflict_score`]. Results are ordered by
    /// descending score, then most recently updated. Superseded, archived and
    /// deleted memories are never returned.
    pub async fn find_memory_conflicts(
        &self,
        workspace_id: WorkspaceId,
        scope: MemoryScope,
        scope_id: &str,
        kind: MemoryKind,
        exclude_id: MemoryId,
    ) -> Result<Vec<MemoryConflict>, StoreError> {
        let scope_id = scope_id.to_owned();
        self.with_read(move |conn| {
            let subject = fetch_memory(conn, exclude_id)?;
            let memories = codec::query_vec(
                conn,
                &format!(
                    "SELECT {MEMORY_COLUMNS} FROM memories
                     WHERE workspace_id = ?1
                       AND scope_type = ?2
                       AND scope_id = ?3
                       AND kind = ?4
                       AND state IN ('candidate', 'active')
                       AND id != ?5"
                ),
                params![
                    workspace_id.as_str(),
                    codec::wire(&scope)?,
                    scope_id,
                    codec::wire(&kind)?,
                    exclude_id.as_str(),
                ],
                rows::memory,
            )?;
            let mut conflicts = memories
                .into_iter()
                .map(|memory| MemoryConflict {
                    score: crate::conflict_score(
                        &subject.title,
                        &subject.content,
                        &memory.title,
                        &memory.content,
                    ),
                    memory,
                })
                .collect::<Vec<_>>();
            conflicts.sort_by(|left, right| {
                right
                    .score
                    .total_cmp(&left.score)
                    .then_with(|| right.memory.updated_at.cmp(&left.memory.updated_at))
                    .then_with(|| right.memory.id.cmp(&left.memory.id))
            });
            Ok(conflicts)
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

    /// Mark `old_id` as superseded by `new_id` at `at`.
    ///
    /// Only candidate or active, non-core, unpinned memories may be
    /// superseded. The old row keeps its content, FTS entry and vectors for
    /// audit, but its state becomes `superseded`, `superseded_by` points at
    /// the replacement, and `valid_to` closes the validity interval. A version
    /// snapshot and a `memory_updated` event are appended in the same
    /// transaction. Superseding an already superseded memory is an error.
    pub async fn supersede_memory(
        &self,
        old_id: MemoryId,
        new_id: MemoryId,
        at: DateTime<Utc>,
    ) -> Result<Memory, StoreError> {
        if old_id == new_id {
            return Err(StoreError::Validation(
                "a memory cannot supersede itself".to_owned(),
            ));
        }
        let at = codec::truncate(at);
        self.with_write(move |conn| {
            let existing = fetch_memory(conn, old_id)?;
            if existing.state == MemoryState::Superseded || existing.superseded_by.is_some() {
                return Err(StoreError::Conflict(format!(
                    "memory {old_id} is already superseded"
                )));
            }
            if !matches!(existing.state, MemoryState::Candidate | MemoryState::Active) {
                return Err(StoreError::InvalidTransition {
                    from: existing.state.as_str().to_owned(),
                    to: MemoryState::Superseded.as_str().to_owned(),
                });
            }
            if existing.tier == MemoryTier::Core || existing.pinned {
                return Err(StoreError::Validation(
                    "core or pinned memories cannot be superseded".to_owned(),
                ));
            }
            let replacement = fetch_memory(conn, new_id)?;
            if replacement.workspace_id != existing.workspace_id {
                return Err(StoreError::Conflict(format!(
                    "memory {new_id} belongs to another workspace"
                )));
            }
            let superseded = Memory {
                state: MemoryState::Superseded,
                superseded_by: Some(new_id),
                valid_from: existing.valid_from.or(Some(existing.created_at)),
                valid_to: Some(at),
                updated_at: at,
                ..existing
            };
            write_memory_fields(conn, &superseded)?;
            let version = next_version(conn, old_id)?;
            let reason = format!("superseded by {new_id}");
            insert_version_row(conn, &superseded, version, "system", Some(&reason))?;
            append_event_tx(
                conn,
                superseded.workspace_id,
                EventKind::MemoryUpdated,
                superseded.id.as_str(),
                codec::to_value(&superseded, "memory")?,
            )?;
            Ok(superseded)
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

    /// Full-text search active workspace-scoped memories.
    ///
    /// Unlike [`Store::search_memories`] this excludes project partitions;
    /// recall for a plain workspace task must not leak project-only knowledge.
    pub async fn search_workspace_memories(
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
                   AND m.scope_type = 'workspace'
                   AND m.project_id IS NULL
                 ORDER BY bm25(memories_fts), m.updated_at DESC, m.id DESC
                 LIMIT ?3",
                params![match_query, workspace_id.as_str(), limit],
                rows::memory,
            )
        })
        .await
    }

    /// Full-text search active memories partitioned to one project.
    pub async fn search_project_memories(
        &self,
        workspace_id: WorkspaceId,
        project_id: ProjectId,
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
                   AND m.project_id = ?3
                   AND m.state = 'active'
                   AND m.scope_type = 'project'
                 ORDER BY bm25(memories_fts), m.updated_at DESC, m.id DESC
                 LIMIT ?4",
                params![
                    match_query,
                    workspace_id.as_str(),
                    project_id.as_str(),
                    limit
                ],
                rows::memory,
            )
        })
        .await
    }

    /// List memories in one bot's private partition.
    ///
    /// The bot id is stored in `scope_id`, matching the project partition
    /// pattern; `workspace_id` is always part of the predicate so a bot query
    /// cannot cross a workspace boundary.
    pub async fn list_bot_memories(
        &self,
        workspace_id: WorkspaceId,
        bot_id: BotId,
        states: Option<&[MemoryState]>,
    ) -> Result<Vec<Memory>, StoreError> {
        let states_json = match states {
            Some(states) => {
                let names = states.iter().map(MemoryState::as_str).collect::<Vec<_>>();
                Some(codec::to_json(&names, "memory.states")?)
            }
            None => None,
        };
        self.with_read(move |conn| match states_json {
            Some(states_json) => codec::query_vec(
                conn,
                &format!(
                    "SELECT {MEMORY_COLUMNS} FROM memories
                     WHERE workspace_id = ?1 AND scope_type = 'bot' AND scope_id = ?2
                       AND state IN (SELECT value FROM json_each(?3))
                     ORDER BY updated_at DESC, id DESC"
                ),
                params![workspace_id.as_str(), bot_id.as_str(), states_json],
                rows::memory,
            ),
            None => codec::query_vec(
                conn,
                &format!(
                    "SELECT {MEMORY_COLUMNS} FROM memories
                     WHERE workspace_id = ?1 AND scope_type = 'bot' AND scope_id = ?2
                     ORDER BY updated_at DESC, id DESC"
                ),
                params![workspace_id.as_str(), bot_id.as_str()],
                rows::memory,
            ),
        })
        .await
    }

    /// Search active memories in one bot's private partition.
    pub async fn search_bot_memories(
        &self,
        workspace_id: WorkspaceId,
        bot_id: BotId,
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
                   AND m.scope_type = 'bot'
                   AND m.scope_id = ?3
                   AND m.state = 'active'
                 ORDER BY bm25(memories_fts), m.updated_at DESC, m.id DESC
                 LIMIT ?4",
                params![match_query, workspace_id.as_str(), bot_id.as_str(), limit],
                rows::memory,
            )
        })
        .await
    }

    /// List active core-tier workspace-scoped memories for prompt injection.
    ///
    /// Project core memories are listed separately by
    /// [`Store::list_project_memories`] so a workspace task never receives a
    /// project partition.
    pub async fn list_workspace_core_memories(
        &self,
        workspace_id: WorkspaceId,
    ) -> Result<Vec<Memory>, StoreError> {
        self.with_read(|conn| {
            codec::query_vec(
                conn,
                &format!(
                    "SELECT {MEMORY_COLUMNS} FROM memories
                     WHERE workspace_id = ?1 AND tier = 'core' AND state = 'active'
                       AND scope_type = 'workspace' AND project_id IS NULL
                     ORDER BY pinned DESC, updated_at DESC, id DESC"
                ),
                params![workspace_id.as_str()],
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
