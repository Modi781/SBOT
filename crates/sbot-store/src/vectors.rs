//! Memory embedding vector persistence (M1-H12).
//!
//! Vectors are stored as f32 little-endian BLOBs in `memory_vectors`, one row
//! per `(memory_id, model_id)`. Keeping vectors for more than one model lets a
//! quality switch rebuild the new index while the old model keeps serving
//! recall, then roll back without re-embedding.
//!
//! Every mutation appends an event in the same transaction: upserts and single
//! deletes emit `memory_updated` with a `change` marker, while bulk deletes for
//! one model emit `audit_recorded`. Embeddings themselves are never copied into
//! event payloads.

use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, params};
use sbot_domain::{EventKind, MemoryId, WorkspaceId};
use serde_json::json;

use crate::codec;
use crate::{MAX_VECTOR_DIM, Store, StoreError, append_event_tx};

const VECTOR_COLUMNS: &str =
    "memory_id, workspace_id, model_id, dim, content_hash, embedding, updated_at";

/// One stored embedding for a memory under a specific model.
#[derive(Debug, Clone, PartialEq)]
pub struct VectorRecord {
    pub memory_id: MemoryId,
    pub workspace_id: WorkspaceId,
    pub model_id: String,
    pub dim: usize,
    pub content_hash: String,
    pub embedding: Vec<f32>,
    pub updated_at: DateTime<Utc>,
}

/// Encode an embedding as little-endian f32 bytes.
pub fn encode_embedding(embedding: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(embedding.len() * 4);
    for value in embedding {
        out.extend_from_slice(&value.to_le_bytes());
    }
    out
}

/// Decode a little-endian f32 BLOB, validating the dimension and values.
pub fn decode_embedding(bytes: &[u8], dim: usize) -> Result<Vec<f32>, StoreError> {
    validate_dim(dim)?;
    let expected = dim
        .checked_mul(4)
        .ok_or_else(|| StoreError::Validation("embedding dimension overflows".to_owned()))?;
    if bytes.len() != expected {
        return Err(StoreError::Corrupt(format!(
            "embedding blob has {} bytes, expected {expected} for dim {dim}",
            bytes.len()
        )));
    }
    let mut out = Vec::with_capacity(dim);
    for chunk in bytes.as_chunks::<4>().0 {
        let value = f32::from_le_bytes(*chunk);
        if !value.is_finite() {
            return Err(StoreError::Corrupt(
                "embedding contains a non-finite value".to_owned(),
            ));
        }
        out.push(value);
    }
    Ok(out)
}

fn validate_dim(dim: usize) -> Result<(), StoreError> {
    if dim == 0 || dim >= MAX_VECTOR_DIM {
        return Err(StoreError::Validation(format!(
            "embedding dim must be between 1 and {}",
            MAX_VECTOR_DIM - 1
        )));
    }
    Ok(())
}

fn validate_record(record: &VectorRecord) -> Result<(), StoreError> {
    validate_dim(record.dim)?;
    if record.embedding.len() != record.dim {
        return Err(StoreError::Validation(format!(
            "embedding has {} values but record dim is {}",
            record.embedding.len(),
            record.dim
        )));
    }
    if record.model_id.trim().is_empty() {
        return Err(StoreError::Validation(
            "vector model_id must not be empty".to_owned(),
        ));
    }
    if record.content_hash.trim().is_empty() {
        return Err(StoreError::Validation(
            "vector content_hash must not be empty".to_owned(),
        ));
    }
    if record.embedding.iter().any(|value| !value.is_finite()) {
        return Err(StoreError::Validation(
            "embedding contains a non-finite value".to_owned(),
        ));
    }
    Ok(())
}

fn row_to_record(row: &rusqlite::Row<'_>) -> Result<VectorRecord, StoreError> {
    let memory_id: String = row.get("memory_id")?;
    let workspace_id: String = row.get("workspace_id")?;
    let dim: i64 = row.get("dim")?;
    let dim = codec::to_u32(dim, "memory_vectors.dim")? as usize;
    let bytes: Vec<u8> = row.get("embedding")?;
    Ok(VectorRecord {
        memory_id: codec::parse_id(&memory_id, "memory")?,
        workspace_id: codec::parse_id(&workspace_id, "workspace")?,
        model_id: row.get("model_id")?,
        dim,
        content_hash: row.get("content_hash")?,
        embedding: decode_embedding(&bytes, dim)?,
        updated_at: codec::time(row.get("updated_at")?),
    })
}

impl Store {
    /// Insert or replace the embedding for `(memory_id, model_id)`.
    ///
    /// The memory must already exist in the same workspace; a dimension that
    /// does not match the embedding or is outside `1..MAX_VECTOR_DIM` is
    /// rejected. Emits `memory_updated` with `{"change":"vector_upsert"}`.
    pub async fn upsert_memory_vector(
        &self,
        record: VectorRecord,
    ) -> Result<VectorRecord, StoreError> {
        validate_record(&record)?;
        let record = VectorRecord {
            updated_at: codec::truncate(record.updated_at),
            ..record
        };
        self.with_write(move |conn| {
            let memory_workspace: Option<String> = conn
                .query_row(
                    "SELECT workspace_id FROM memories WHERE id = ?1",
                    params![record.memory_id.as_str()],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(memory_workspace) = memory_workspace else {
                return Err(StoreError::NotFound {
                    kind: "memory",
                    id: record.memory_id.to_string(),
                });
            };
            if memory_workspace != record.workspace_id.as_str() {
                return Err(StoreError::Conflict(format!(
                    "memory {} belongs to workspace {memory_workspace}",
                    record.memory_id
                )));
            }

            let dim = i64::try_from(record.dim).map_err(|_| {
                StoreError::Validation("embedding dimension is out of range".to_owned())
            })?;
            let embedding = encode_embedding(&record.embedding);
            conn.execute(
                "INSERT INTO memory_vectors
                     (memory_id, workspace_id, model_id, dim, content_hash, embedding, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT (memory_id, model_id) DO UPDATE SET
                     workspace_id = excluded.workspace_id,
                     dim = excluded.dim,
                     content_hash = excluded.content_hash,
                     embedding = excluded.embedding,
                     updated_at = excluded.updated_at",
                params![
                    record.memory_id.as_str(),
                    record.workspace_id.as_str(),
                    &record.model_id,
                    dim,
                    &record.content_hash,
                    embedding,
                    codec::millis(record.updated_at),
                ],
            )?;
            append_event_tx(
                conn,
                record.workspace_id,
                EventKind::MemoryUpdated,
                record.memory_id.as_str(),
                json!({
                    "change": "vector_upsert",
                    "memory_id": record.memory_id,
                    "model_id": &record.model_id,
                    "dim": record.dim,
                    "content_hash": &record.content_hash,
                }),
            )?;
            Ok(record)
        })
        .await
    }

    /// Fetch one embedding for a memory and model.
    pub async fn get_memory_vector(
        &self,
        memory_id: MemoryId,
        model_id: &str,
    ) -> Result<Option<VectorRecord>, StoreError> {
        self.with_read(|conn| {
            codec::query_opt(
                conn,
                &format!(
                    "SELECT {VECTOR_COLUMNS} FROM memory_vectors
                     WHERE memory_id = ?1 AND model_id = ?2"
                ),
                params![memory_id.as_str(), model_id],
                row_to_record,
            )
        })
        .await
    }

    /// List vectors for one workspace/model, newest first.
    pub async fn list_memory_vectors(
        &self,
        workspace_id: WorkspaceId,
        model_id: &str,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<VectorRecord>, StoreError> {
        let limit = codec::sql_limit(limit);
        let offset = codec::sql_limit(offset);
        self.with_read(|conn| {
            codec::query_vec(
                conn,
                &format!(
                    "SELECT {VECTOR_COLUMNS} FROM memory_vectors
                     WHERE workspace_id = ?1 AND model_id = ?2
                     ORDER BY updated_at DESC, memory_id ASC
                     LIMIT ?3 OFFSET ?4"
                ),
                params![workspace_id.as_str(), model_id, limit, offset],
                row_to_record,
            )
        })
        .await
    }

    /// Delete one embedding. Returns whether a row was removed.
    pub async fn delete_memory_vector(
        &self,
        memory_id: MemoryId,
        model_id: &str,
    ) -> Result<bool, StoreError> {
        if model_id.trim().is_empty() {
            return Err(StoreError::Validation(
                "vector model_id must not be empty".to_owned(),
            ));
        }
        self.with_write(|conn| {
            let memory_workspace: Option<String> = conn
                .query_row(
                    "SELECT workspace_id FROM memories WHERE id = ?1",
                    params![memory_id.as_str()],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(memory_workspace) = memory_workspace else {
                return Ok(false);
            };
            let deleted = conn.execute(
                "DELETE FROM memory_vectors WHERE memory_id = ?1 AND model_id = ?2",
                params![memory_id.as_str(), model_id],
            )?;
            if deleted > 0 {
                let workspace_id: WorkspaceId = codec::parse_id(&memory_workspace, "workspace")?;
                append_event_tx(
                    conn,
                    workspace_id,
                    EventKind::MemoryUpdated,
                    memory_id.as_str(),
                    json!({
                        "change": "vector_delete",
                        "memory_id": memory_id,
                        "model_id": model_id,
                    }),
                )?;
            }
            Ok(deleted > 0)
        })
        .await
    }

    /// Delete every vector for one workspace/model. Returns the row count.
    pub async fn delete_memory_vectors_for_model(
        &self,
        workspace_id: WorkspaceId,
        model_id: &str,
    ) -> Result<u64, StoreError> {
        if model_id.trim().is_empty() {
            return Err(StoreError::Validation(
                "vector model_id must not be empty".to_owned(),
            ));
        }
        self.with_write(|conn| {
            let deleted = conn.execute(
                "DELETE FROM memory_vectors WHERE workspace_id = ?1 AND model_id = ?2",
                params![workspace_id.as_str(), model_id],
            )?;
            if deleted > 0 {
                let count = u64::try_from(deleted).unwrap_or(u64::MAX);
                append_event_tx(
                    conn,
                    workspace_id,
                    EventKind::AuditRecorded,
                    workspace_id.as_str(),
                    json!({
                        "change": "vectors_deleted_for_model",
                        "workspace_id": workspace_id,
                        "model_id": model_id,
                        "deleted": count,
                    }),
                )?;
                return Ok(count);
            }
            Ok(0)
        })
        .await
    }

    /// Count vectors for one workspace/model.
    pub async fn count_memory_vectors(
        &self,
        workspace_id: WorkspaceId,
        model_id: &str,
    ) -> Result<u64, StoreError> {
        self.with_read(|conn| {
            let count: i64 = conn.query_row(
                "SELECT COUNT(*) FROM memory_vectors WHERE workspace_id = ?1 AND model_id = ?2",
                params![workspace_id.as_str(), model_id],
                |row| row.get(0),
            )?;
            codec::to_u64(count, "memory_vectors.count")
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sbot_domain::{
        Memory, MemoryKind, MemoryScope, MemorySource, MemoryState, MemoryTier, Sensitivity,
        Workspace,
    };

    fn workspace() -> Workspace {
        Workspace {
            id: WorkspaceId::new(),
            name: "Vectors".to_owned(),
            settings: json!({}),
            created_at: codec::now_millis(),
        }
    }

    fn memory(workspace_id: WorkspaceId, title: &str, content: &str) -> Memory {
        Memory {
            id: MemoryId::new(),
            workspace_id,
            project_id: None,
            scope: MemoryScope::Workspace,
            scope_id: workspace_id.as_str(),
            tier: MemoryTier::Semantic,
            kind: MemoryKind::Fact,
            title: title.to_owned(),
            content: content.to_owned(),
            source: MemorySource::User,
            source_ref: Some("test".to_owned()),
            confidence: 0.9,
            sensitivity: Sensitivity::Internal,
            state: MemoryState::Active,
            pinned: false,
            superseded_by: None,
            valid_from: Some(codec::now_millis()),
            valid_to: None,
            created_at: codec::now_millis(),
            updated_at: codec::now_millis(),
        }
    }

    fn record(
        memory: &Memory,
        model_id: &str,
        content_hash: &str,
        embedding: &[f32],
    ) -> VectorRecord {
        VectorRecord {
            memory_id: memory.id,
            workspace_id: memory.workspace_id,
            model_id: model_id.to_owned(),
            dim: embedding.len(),
            content_hash: content_hash.to_owned(),
            embedding: embedding.to_owned(),
            updated_at: codec::now_millis(),
        }
    }

    #[test]
    fn embedding_blob_round_trips_little_endian_f32() {
        let values = [0.5, -1.25, 3.0];
        let bytes = encode_embedding(&values);
        assert_eq!(bytes.len(), 12);
        assert_eq!(&bytes[..4], &0.5_f32.to_le_bytes());
        assert_eq!(decode_embedding(&bytes, 3).unwrap(), values);
    }

    #[test]
    fn embedding_blob_rejects_bad_dimensions_and_values() {
        assert!(decode_embedding(&[0; 4], 2).is_err());
        assert!(decode_embedding(&[], 0).is_err());
        assert!(decode_embedding(&vec![0; MAX_VECTOR_DIM * 4], MAX_VECTOR_DIM).is_err());
        let mut bytes = encode_embedding(&[1.0]);
        bytes.splice(0..4, f32::NAN.to_le_bytes());
        assert!(decode_embedding(&bytes, 1).is_err());
    }

    #[tokio::test]
    async fn upsert_list_count_and_update_vectors() {
        let store = Store::open_in_memory().unwrap();
        let workspace = store.create_workspace(workspace()).await.unwrap();
        let first = memory(workspace.id, "first", "alpha");
        let second = memory(workspace.id, "second", "beta");
        store.insert_memory(first.clone()).await.unwrap();
        store.insert_memory(second.clone()).await.unwrap();

        store
            .upsert_memory_vector(record(&first, "model-a", "hash-1", &[0.1, 0.2, 0.3]))
            .await
            .unwrap();
        store
            .upsert_memory_vector(record(&second, "model-a", "hash-2", &[0.4, 0.5, 0.6]))
            .await
            .unwrap();
        assert_eq!(
            store
                .count_memory_vectors(workspace.id, "model-a")
                .await
                .unwrap(),
            2
        );

        let page = store
            .list_memory_vectors(workspace.id, "model-a", 1, 1)
            .await
            .unwrap();
        assert_eq!(page.len(), 1);
        let all = store
            .list_memory_vectors(workspace.id, "model-a", 10, 0)
            .await
            .unwrap();
        assert_eq!(all.len(), 2);
        assert!(all.iter().any(|vector| vector.memory_id == first.id));
        assert!(all.iter().any(|vector| vector.memory_id == second.id));

        store
            .upsert_memory_vector(record(&first, "model-a", "hash-updated", &[1.0, 0.0, 0.0]))
            .await
            .unwrap();
        assert_eq!(
            store
                .count_memory_vectors(workspace.id, "model-a")
                .await
                .unwrap(),
            2
        );
        let updated = store
            .get_memory_vector(first.id, "model-a")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(updated.content_hash, "hash-updated");
        assert_eq!(updated.embedding, vec![1.0, 0.0, 0.0]);

        let events = store.events_since(workspace.id, 0, 100).await.unwrap();
        assert!(events.iter().any(|event| {
            event.kind == EventKind::MemoryUpdated && event.payload["change"] == "vector_upsert"
        }));
    }

    #[tokio::test]
    async fn upsert_rejects_dimension_mismatch_and_unknown_memory() {
        let store = Store::open_in_memory().unwrap();
        let workspace = store.create_workspace(workspace()).await.unwrap();
        let item = memory(workspace.id, "first", "alpha");
        store.insert_memory(item.clone()).await.unwrap();

        let mut mismatched = record(&item, "model-a", "hash", &[0.1, 0.2]);
        mismatched.dim = 3;
        assert!(matches!(
            store.upsert_memory_vector(mismatched).await,
            Err(StoreError::Validation(_))
        ));

        let mut oversized = record(&item, "model-a", "hash", &[0.0; 3]);
        oversized.dim = MAX_VECTOR_DIM;
        oversized.embedding = vec![0.0; MAX_VECTOR_DIM];
        assert!(matches!(
            store.upsert_memory_vector(oversized).await,
            Err(StoreError::Validation(_))
        ));

        let orphan = VectorRecord {
            memory_id: MemoryId::new(),
            ..record(&item, "model-a", "hash", &[0.1, 0.2, 0.3])
        };
        assert!(matches!(
            store.upsert_memory_vector(orphan).await,
            Err(StoreError::NotFound { .. })
        ));
    }

    #[tokio::test]
    async fn deleting_a_memory_cascades_its_vectors() {
        let store = Store::open_in_memory().unwrap();
        let workspace = store.create_workspace(workspace()).await.unwrap();
        let item = memory(workspace.id, "first", "alpha");
        store.insert_memory(item.clone()).await.unwrap();
        store
            .upsert_memory_vector(record(&item, "model-a", "hash", &[0.1, 0.2, 0.3]))
            .await
            .unwrap();
        store
            .upsert_memory_vector(record(&item, "model-b", "hash", &[0.4, 0.5]))
            .await
            .unwrap();

        store.delete_memory(item.id).await.unwrap();
        assert!(
            store
                .get_memory_vector(item.id, "model-a")
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .get_memory_vector(item.id, "model-b")
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(
            store
                .count_memory_vectors(workspace.id, "model-a")
                .await
                .unwrap(),
            0
        );
        assert_eq!(
            store
                .count_memory_vectors(workspace.id, "model-b")
                .await
                .unwrap(),
            0
        );
    }

    #[tokio::test]
    async fn vectors_are_isolated_by_workspace_and_model() {
        let store = Store::open_in_memory().unwrap();
        let first_workspace = store.create_workspace(workspace()).await.unwrap();
        let second_workspace = store.create_workspace(workspace()).await.unwrap();
        let first = memory(first_workspace.id, "first", "alpha");
        let second = memory(second_workspace.id, "second", "beta");
        store.insert_memory(first.clone()).await.unwrap();
        store.insert_memory(second.clone()).await.unwrap();

        store
            .upsert_memory_vector(record(&first, "model-a", "hash-a", &[0.1, 0.2]))
            .await
            .unwrap();
        store
            .upsert_memory_vector(record(&first, "model-b", "hash-b", &[0.3, 0.4, 0.5]))
            .await
            .unwrap();
        store
            .upsert_memory_vector(record(&second, "model-a", "hash-c", &[0.6, 0.7]))
            .await
            .unwrap();

        assert_eq!(
            store
                .count_memory_vectors(first_workspace.id, "model-a")
                .await
                .unwrap(),
            1
        );
        assert_eq!(
            store
                .count_memory_vectors(second_workspace.id, "model-a")
                .await
                .unwrap(),
            1
        );

        let deleted = store
            .delete_memory_vectors_for_model(first_workspace.id, "model-a")
            .await
            .unwrap();
        assert_eq!(deleted, 1);
        assert_eq!(
            store
                .count_memory_vectors(first_workspace.id, "model-a")
                .await
                .unwrap(),
            0
        );
        assert_eq!(
            store
                .count_memory_vectors(first_workspace.id, "model-b")
                .await
                .unwrap(),
            1
        );
        assert_eq!(
            store
                .count_memory_vectors(second_workspace.id, "model-a")
                .await
                .unwrap(),
            1
        );
        assert!(
            store
                .delete_memory_vector(first.id, "model-b")
                .await
                .unwrap()
        );
        assert!(
            !store
                .delete_memory_vector(first.id, "model-b")
                .await
                .unwrap()
        );
    }
}
