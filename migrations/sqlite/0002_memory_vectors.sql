-- SBOT SQLite schema, migration 0002: memory embedding vectors.
--
-- Vectors are stored as f32 little-endian BLOBs. The primary key is
-- (memory_id, model_id) so a memory can keep one vector per embedding model
-- while a new quality level is rebuilt in the background and the old model
-- stays active for rollback. Deleting a memory cascades all of its vectors.

CREATE TABLE IF NOT EXISTS memory_vectors (
    memory_id    TEXT NOT NULL REFERENCES memories (id) ON DELETE CASCADE,
    workspace_id TEXT NOT NULL,
    model_id     TEXT NOT NULL,
    dim          INTEGER NOT NULL,
    content_hash TEXT NOT NULL,
    embedding    BLOB NOT NULL,
    updated_at   INTEGER NOT NULL,
    PRIMARY KEY (memory_id, model_id)
);

CREATE INDEX IF NOT EXISTS idx_memory_vectors_ws_model
    ON memory_vectors (workspace_id, model_id);
