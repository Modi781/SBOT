-- Generic user subscriptions: followed threads, PRs, mail threads and chat
-- topics. Activity is driven by inbound triggers, not by polling an external
-- provider. `thread_id` links a subscription to a local thread so the console
-- can compute whether a message currently direct-passes to an active task.
--
-- The M0 table of the same name only tracked internal thread -> task bindings.
-- Renaming it preserves that projection while this migration reuses the public
-- name for user-managed subscriptions.
ALTER TABLE subscriptions RENAME TO thread_task_subscriptions;
DROP INDEX IF EXISTS idx_subscriptions_task;
CREATE INDEX IF NOT EXISTS idx_thread_task_subscriptions_task
    ON thread_task_subscriptions (task_id);

CREATE TABLE IF NOT EXISTS subscriptions (
    id               TEXT PRIMARY KEY,
    workspace_id     TEXT NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    kind             TEXT NOT NULL,          -- thread | pr | email_thread | group_topic
    target           TEXT NOT NULL,          -- external thread/PR/topic key
    thread_id        TEXT REFERENCES threads (id) ON DELETE SET NULL,
    label            TEXT,
    state            TEXT NOT NULL DEFAULT 'active', -- active | muted | archived
    created_by       TEXT NOT NULL,
    created_at       INTEGER NOT NULL,
    updated_at       INTEGER NOT NULL,
    last_activity_at INTEGER,
    UNIQUE (workspace_id, kind, target)
);

CREATE INDEX IF NOT EXISTS idx_subscriptions_workspace_state
    ON subscriptions (workspace_id, state, last_activity_at DESC);
CREATE INDEX IF NOT EXISTS idx_subscriptions_thread ON subscriptions (thread_id);
