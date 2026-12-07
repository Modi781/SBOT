-- Bot cockpit: per-agent model/approval settings and IM-style read marks.
--
-- `reasoning_effort` is nullable so existing bots keep the provider default.
-- `approval_mode` is the user-facing preset over policy (confirm / autonomous
-- / full access). Read marks live in their own table because they are a
-- per-client view concern, not part of the bot's configuration.

ALTER TABLE bots ADD COLUMN reasoning_effort TEXT;
ALTER TABLE bots ADD COLUMN approval_mode TEXT NOT NULL DEFAULT 'autonomous';

CREATE TABLE IF NOT EXISTS bot_reads (
    bot_id       TEXT PRIMARY KEY REFERENCES bots (id) ON DELETE CASCADE,
    -- (last_read_at, last_read_id) is the durable total order of the newest
    -- message the user has seen. Both zero/empty means nothing read yet.
    last_read_at INTEGER NOT NULL DEFAULT 0,
    last_read_id TEXT NOT NULL DEFAULT '',
    updated_at   INTEGER NOT NULL
);

-- Conversation list: newest message per bot plus the unread count, without
-- loading any transcript body. Covers the transcript range scan.
CREATE INDEX IF NOT EXISTS idx_bot_messages_bot_role
    ON bot_messages (bot_id, role, created_at, id);
