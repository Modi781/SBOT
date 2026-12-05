-- Speculative candidates: background work whose delivery is gated by value.
--
-- The task row keeps the normal lifecycle; this side table records whether the
-- result was delivered or silently discarded, the value score and the reason.

CREATE TABLE IF NOT EXISTS speculative_tasks (
    task_id    TEXT PRIMARY KEY REFERENCES tasks (id) ON DELETE CASCADE,
    delivered  INTEGER NOT NULL DEFAULT 0,
    score      REAL,
    verdict    TEXT,
    reason     TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_speculative_tasks_delivered
    ON speculative_tasks (delivered, updated_at);
