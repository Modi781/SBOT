-- Main agents (bots) and their durable conversations.
--
-- A bot is the user-facing orchestrator: it plans, dispatches isolated worker
-- tasks and aggregates their reports. A worker task records `bot_id` so its
-- lifecycle events can be routed back into the owning conversation.

CREATE TABLE IF NOT EXISTS bots (
    id               TEXT PRIMARY KEY,
    workspace_id     TEXT NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    name             TEXT NOT NULL,
    instructions     TEXT NOT NULL DEFAULT '',
    model            TEXT,
    created_at       INTEGER NOT NULL,
    updated_at       INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_bots_workspace ON bots (workspace_id, created_at);

CREATE TABLE IF NOT EXISTS bot_messages (
    id           TEXT PRIMARY KEY,
    bot_id       TEXT NOT NULL REFERENCES bots (id) ON DELETE CASCADE,
    workspace_id TEXT NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    role         TEXT NOT NULL,
    content      TEXT NOT NULL,
    task_id      TEXT,
    task_state   TEXT,
    metadata_json TEXT NOT NULL DEFAULT '{}',
    created_at   INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_bot_messages_bot
    ON bot_messages (bot_id, created_at, id);

CREATE INDEX IF NOT EXISTS idx_bot_messages_task
    ON bot_messages (bot_id, task_id, task_state);

-- Worker tasks dispatched by a bot. `ON DELETE SET NULL` keeps the task
-- history intact when a bot is removed.
ALTER TABLE tasks ADD COLUMN bot_id TEXT REFERENCES bots (id) ON DELETE SET NULL;

CREATE INDEX IF NOT EXISTS idx_tasks_bot ON tasks (bot_id, created_at);
