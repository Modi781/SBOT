-- Watch rules: declarative, replayable triggers over inbound activity.
--
-- A watch combines optional channel/actor/keyword filters with one action.
-- `condition_json` stores the normalized `WatchCondition`; `action` is one of
-- notify, auto_task or ignore. `watch_hits` is an append-only evaluation log:
-- every matched trigger produces a row, including cooldown-suppressed and
-- shadowed matches, so operators can replay why an action did or did not run.

CREATE TABLE IF NOT EXISTS watches (
    id             TEXT PRIMARY KEY,
    workspace_id   TEXT NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    name           TEXT NOT NULL,
    enabled        INTEGER NOT NULL DEFAULT 1,
    condition_json TEXT NOT NULL,
    action         TEXT NOT NULL,          -- notify | auto_task | ignore
    cooldown_secs  INTEGER NOT NULL DEFAULT 0,
    created_by     TEXT NOT NULL,
    created_at     INTEGER NOT NULL,
    updated_at     INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_watches_workspace_enabled_created
    ON watches (workspace_id, enabled, created_at);

CREATE TABLE IF NOT EXISTS watch_hits (
    id             TEXT PRIMARY KEY,
    watch_id       TEXT NOT NULL REFERENCES watches (id) ON DELETE CASCADE,
    workspace_id   TEXT NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    trigger_id     TEXT NOT NULL REFERENCES triggers (id) ON DELETE CASCADE,
    matched_at     INTEGER NOT NULL,
    action         TEXT NOT NULL,
    outcome        TEXT NOT NULL,          -- notified | task_created | ignored | suppressed
    task_id        TEXT,
    payload_json   TEXT NOT NULL DEFAULT '{}'
);

CREATE INDEX IF NOT EXISTS idx_watch_hits_watch_matched
    ON watch_hits (watch_id, matched_at DESC);
CREATE INDEX IF NOT EXISTS idx_watch_hits_workspace_matched
    ON watch_hits (workspace_id, matched_at DESC);
