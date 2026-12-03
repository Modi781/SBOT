-- SBOT SQLite schema, migration 0004: memory version history.
--
-- Every memory insertion records version 1; later updates that change any of
-- title/content/tier/kind/state/confidence/pinned append the next version.
-- Rollback restores a snapshot into `memories` and appends a new version
-- instead of deleting history. Hard-deleting a memory cascades its versions.

CREATE TABLE IF NOT EXISTS memory_versions (
    id           TEXT PRIMARY KEY,
    memory_id    TEXT NOT NULL REFERENCES memories (id) ON DELETE CASCADE,
    workspace_id TEXT NOT NULL,
    version      INTEGER NOT NULL,
    title        TEXT NOT NULL,
    content      TEXT NOT NULL,
    tier         TEXT NOT NULL,
    kind         TEXT NOT NULL,
    state        TEXT NOT NULL,
    confidence   REAL NOT NULL,
    pinned       INTEGER NOT NULL,
    source_ref   TEXT,
    edited_by    TEXT NOT NULL,
    reason       TEXT,
    created_at   INTEGER NOT NULL,
    UNIQUE (memory_id, version)
);

CREATE INDEX IF NOT EXISTS idx_memory_versions_memory
    ON memory_versions (memory_id, version DESC);
