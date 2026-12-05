-- Bot as the single orchestrator (Router) of one super-agent.
--
-- Every workspace has at most one default bot, and inbound channels/threads
-- may bind to a specific bot. Inbound events are queued durably before the
-- bot decides, so webhook latency is never coupled to a model call and a
-- restart can resume undecided events.

ALTER TABLE bots ADD COLUMN is_default INTEGER NOT NULL DEFAULT 0;
ALTER TABLE bots ADD COLUMN kind TEXT NOT NULL DEFAULT 'user';

CREATE UNIQUE INDEX IF NOT EXISTS idx_bots_one_default
    ON bots (workspace_id) WHERE is_default = 1;

CREATE TABLE IF NOT EXISTS bot_bindings (
    id           TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    bot_id       TEXT NOT NULL REFERENCES bots (id) ON DELETE CASCADE,
    channel_id   TEXT REFERENCES channels (id) ON DELETE CASCADE,
    thread_id    TEXT REFERENCES threads (id) ON DELETE CASCADE,
    created_at   INTEGER NOT NULL,
    -- Exactly one scope per row: channel binding or thread override.
    CHECK ((channel_id IS NOT NULL) <> (thread_id IS NOT NULL))
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_bot_bindings_channel
    ON bot_bindings (workspace_id, channel_id) WHERE channel_id IS NOT NULL;
CREATE UNIQUE INDEX IF NOT EXISTS idx_bot_bindings_thread
    ON bot_bindings (workspace_id, thread_id) WHERE thread_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_bot_bindings_bot
    ON bot_bindings (bot_id, created_at);

-- Bot transcript provenance and replay idempotency. Chat messages leave these
-- null; inbound events, worker reports and channel replies fill them in.
ALTER TABLE bot_messages ADD COLUMN thread_id TEXT REFERENCES threads (id) ON DELETE SET NULL;
ALTER TABLE bot_messages ADD COLUMN channel_id TEXT REFERENCES channels (id) ON DELETE SET NULL;
ALTER TABLE bot_messages ADD COLUMN trigger_id TEXT REFERENCES triggers (id) ON DELETE SET NULL;
ALTER TABLE bot_messages ADD COLUMN dedupe_key TEXT;

CREATE UNIQUE INDEX IF NOT EXISTS idx_bot_messages_dedupe
    ON bot_messages (dedupe_key) WHERE dedupe_key IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_bot_messages_thread
    ON bot_messages (bot_id, thread_id, created_at, id);

-- Durable inbound queue. A trigger is inserted with disposition 'pending' and
-- one job row; the per-bot batch worker claims jobs, asks the bot to decide,
-- and settles the trigger. Stale claims are requeued on startup.
CREATE TABLE IF NOT EXISTS inbound_jobs (
    id           TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    bot_id       TEXT NOT NULL REFERENCES bots (id) ON DELETE CASCADE,
    trigger_id   TEXT NOT NULL UNIQUE REFERENCES triggers (id) ON DELETE CASCADE,
    state        TEXT NOT NULL,              -- pending | claimed | done | failed
    attempts     INTEGER NOT NULL DEFAULT 0,
    available_at INTEGER NOT NULL,
    claimed_at   INTEGER,
    last_error   TEXT,
    created_at   INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_inbound_jobs_bot_state
    ON inbound_jobs (bot_id, state, available_at, created_at);
