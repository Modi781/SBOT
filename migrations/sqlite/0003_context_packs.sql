-- SBOT SQLite schema, migration 0003: context packs v0.
--
-- Sources are stored as a JSON array of {kind, uri, label?} objects. A pack is
-- attached to at most one task; `task_id` is nullable and intentionally has no
-- foreign key so archiving or deleting a pack never cascades into tasks (and
-- task deletion in a future migration must not erase the pack record).

CREATE TABLE IF NOT EXISTS context_packs (
    id           TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL,
    task_id      TEXT,
    name         TEXT,
    sources_json TEXT NOT NULL,
    state        TEXT NOT NULL,
    created_at   INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_context_packs_ws_state
    ON context_packs (workspace_id, state);

CREATE INDEX IF NOT EXISTS idx_context_packs_task
    ON context_packs (task_id);
