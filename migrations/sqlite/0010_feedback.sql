-- Feedback capture: user ratings, corrections and remember/forget signals.
--
-- Feedback is append-only user intent captured for later candidate generation
-- (M2-L2) and regression evaluation (M2-L3). Nothing here changes rules or
-- memories automatically. `task_id` is nullable and detaches on task deletion
-- so workspace-level feedback survives while the record remains auditable.

CREATE TABLE IF NOT EXISTS feedback (
    id             TEXT PRIMARY KEY,
    workspace_id   TEXT NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    task_id        TEXT REFERENCES tasks (id) ON DELETE SET NULL,
    run_id         TEXT,
    kind           TEXT NOT NULL,
    comment        TEXT,
    created_by     TEXT NOT NULL,
    created_at     INTEGER NOT NULL,
    state          TEXT NOT NULL DEFAULT 'new',
    processed_at   INTEGER,
    metadata_json  TEXT NOT NULL DEFAULT '{}'
);

CREATE INDEX IF NOT EXISTS idx_feedback_workspace_created
    ON feedback (workspace_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_feedback_task ON feedback (task_id);
