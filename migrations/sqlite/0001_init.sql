-- SBOT SQLite schema, migration 0001.
--
-- Owned by the `sbot-store` crate and embedded with `include_str!`.
-- Timestamps are INTEGER epoch milliseconds. Enumerations are stored as the
-- same snake_case wire strings used by `sbot-domain` serde representations.

CREATE TABLE IF NOT EXISTS workspaces (
    id            TEXT PRIMARY KEY,
    name          TEXT NOT NULL,
    settings_json TEXT NOT NULL DEFAULT '{}',
    created_at    INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS channels (
    id            TEXT PRIMARY KEY,
    workspace_id  TEXT NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    kind          TEXT NOT NULL,
    config_json   TEXT NOT NULL DEFAULT '{}',
    enabled       INTEGER NOT NULL DEFAULT 1,
    read_position TEXT,
    created_at    INTEGER NOT NULL,
    UNIQUE (workspace_id, kind)
);

CREATE INDEX IF NOT EXISTS idx_channels_workspace ON channels (workspace_id, created_at);

CREATE TABLE IF NOT EXISTS threads (
    id           TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    channel_id   TEXT NOT NULL REFERENCES channels (id) ON DELETE CASCADE,
    external_id  TEXT NOT NULL,
    title        TEXT,
    state        TEXT NOT NULL,
    created_at   INTEGER NOT NULL,
    UNIQUE (channel_id, external_id)
);

CREATE INDEX IF NOT EXISTS idx_threads_workspace ON threads (workspace_id, created_at);

CREATE TABLE IF NOT EXISTS triggers (
    id            TEXT PRIMARY KEY,
    workspace_id  TEXT NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    channel_id    TEXT NOT NULL REFERENCES channels (id) ON DELETE CASCADE,
    thread_id     TEXT NOT NULL REFERENCES threads (id) ON DELETE CASCADE,
    external_id   TEXT,
    actor         TEXT,
    content_json  TEXT NOT NULL,
    disposition   TEXT NOT NULL,
    received_at   INTEGER NOT NULL,
    UNIQUE (channel_id, external_id)
);

CREATE INDEX IF NOT EXISTS idx_triggers_thread ON triggers (thread_id, received_at);

CREATE TABLE IF NOT EXISTS trigger_threads (
    trigger_id TEXT NOT NULL REFERENCES triggers (id) ON DELETE CASCADE,
    thread_id  TEXT NOT NULL REFERENCES threads (id) ON DELETE CASCADE,
    relation   TEXT NOT NULL,
    PRIMARY KEY (trigger_id, thread_id)
);

CREATE TABLE IF NOT EXISTS tasks (
    id             TEXT PRIMARY KEY,
    workspace_id   TEXT NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    thread_id      TEXT REFERENCES threads (id) ON DELETE SET NULL,
    title          TEXT NOT NULL,
    state          TEXT NOT NULL,
    mandate_json   TEXT NOT NULL,
    policy_version INTEGER NOT NULL,
    created_at     INTEGER NOT NULL,
    ended_at       INTEGER
);

CREATE INDEX IF NOT EXISTS idx_tasks_ws_state ON tasks (workspace_id, state, created_at);

CREATE TABLE IF NOT EXISTS subscriptions (
    thread_id  TEXT NOT NULL REFERENCES threads (id) ON DELETE CASCADE,
    task_id    TEXT NOT NULL REFERENCES tasks (id) ON DELETE CASCADE,
    kind       TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (thread_id, task_id)
);

CREATE INDEX IF NOT EXISTS idx_subscriptions_task ON subscriptions (task_id);

CREATE TABLE IF NOT EXISTS runs (
    id          TEXT PRIMARY KEY,
    task_id     TEXT NOT NULL REFERENCES tasks (id) ON DELETE CASCADE,
    state       TEXT NOT NULL,
    model       TEXT,
    started_at  INTEGER NOT NULL,
    ended_at    INTEGER,
    report_json TEXT
);

CREATE INDEX IF NOT EXISTS idx_runs_task ON runs (task_id, started_at);

CREATE TABLE IF NOT EXISTS approvals (
    id               TEXT PRIMARY KEY,
    workspace_id     TEXT NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    task_id          TEXT NOT NULL REFERENCES tasks (id) ON DELETE CASCADE,
    run_id           TEXT NOT NULL REFERENCES runs (id) ON DELETE CASCADE,
    action_json      TEXT NOT NULL,
    risk             TEXT NOT NULL,
    policy_rule_id   TEXT,
    state            TEXT NOT NULL,
    requested_at     INTEGER NOT NULL,
    expires_at       INTEGER NOT NULL,
    decided_at       INTEGER,
    decided_by       TEXT,
    delegation_id    TEXT,
    decision_json    TEXT,
    second_confirmed INTEGER NOT NULL DEFAULT 0
);

CREATE INDEX IF NOT EXISTS idx_approvals_state ON approvals (state, requested_at);
CREATE INDEX IF NOT EXISTS idx_approvals_expires ON approvals (state, expires_at);
CREATE INDEX IF NOT EXISTS idx_approvals_workspace ON approvals (workspace_id, requested_at);

CREATE TABLE IF NOT EXISTS workspace_members (
    workspace_id TEXT NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    user_id      TEXT NOT NULL,
    role         TEXT NOT NULL,
    status       TEXT NOT NULL,
    created_at   INTEGER NOT NULL,
    PRIMARY KEY (workspace_id, user_id)
);

CREATE INDEX IF NOT EXISTS idx_members_user ON workspace_members (workspace_id, status);

CREATE TABLE IF NOT EXISTS approval_delegations (
    id           TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    from_user    TEXT NOT NULL,
    to_user      TEXT NOT NULL,
    scope        TEXT NOT NULL,
    scope_ref    TEXT,
    state        TEXT NOT NULL,
    expires_at   INTEGER,
    created_at   INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_delegations_user
    ON approval_delegations (workspace_id, to_user, state);

CREATE TABLE IF NOT EXISTS artifacts (
    id            TEXT PRIMARY KEY,
    task_id       TEXT NOT NULL REFERENCES tasks (id) ON DELETE CASCADE,
    kind          TEXT NOT NULL,
    uri           TEXT NOT NULL,
    metadata_json TEXT NOT NULL DEFAULT '{}',
    created_at    INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_artifacts_task ON artifacts (task_id, created_at);

CREATE TABLE IF NOT EXISTS receipts (
    id              TEXT PRIMARY KEY,
    workspace_id    TEXT NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    task_id         TEXT NOT NULL UNIQUE REFERENCES tasks (id) ON DELETE CASCADE,
    actions_json    TEXT NOT NULL DEFAULT '[]',
    state           TEXT NOT NULL,
    undo_expires_at INTEGER,
    undone_at       INTEGER,
    created_at      INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS notifications (
    id            TEXT PRIMARY KEY,
    workspace_id  TEXT NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    user_id       TEXT NOT NULL,
    category      TEXT NOT NULL,
    priority      TEXT NOT NULL,
    state         TEXT NOT NULL,
    title         TEXT NOT NULL,
    body          TEXT NOT NULL,
    why           TEXT NOT NULL,
    payload_json  TEXT NOT NULL DEFAULT '{}',
    created_at    INTEGER NOT NULL,
    read_at       INTEGER,
    snoozed_until INTEGER,
    batch_id      TEXT
);

CREATE INDEX IF NOT EXISTS idx_notifications_user
    ON notifications (workspace_id, user_id, state, created_at);

CREATE TABLE IF NOT EXISTS devices (
    id                TEXT PRIMARY KEY,
    workspace_id      TEXT NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    name              TEXT NOT NULL,
    platform          TEXT NOT NULL,
    public_key        TEXT NOT NULL,
    capabilities_json TEXT NOT NULL DEFAULT '[]',
    status            TEXT NOT NULL,
    last_seen_at      INTEGER
);

CREATE INDEX IF NOT EXISTS idx_devices_workspace ON devices (workspace_id, status);

CREATE TABLE IF NOT EXISTS outbox (
    id              TEXT PRIMARY KEY,
    workspace_id    TEXT NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    channel_id      TEXT REFERENCES channels (id) ON DELETE SET NULL,
    idempotency_key TEXT NOT NULL,
    payload_json    TEXT NOT NULL,
    state           TEXT NOT NULL,
    attempts        INTEGER NOT NULL DEFAULT 0,
    next_attempt_at INTEGER,
    created_at      INTEGER NOT NULL,
    UNIQUE (workspace_id, idempotency_key)
);

CREATE INDEX IF NOT EXISTS idx_outbox_state ON outbox (state, next_attempt_at);
CREATE INDEX IF NOT EXISTS idx_outbox_workspace ON outbox (workspace_id, created_at);

CREATE TABLE IF NOT EXISTS memories (
    id           TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    project_id   TEXT,
    scope_type   TEXT NOT NULL,
    scope_id     TEXT NOT NULL,
    tier         TEXT NOT NULL,
    kind         TEXT NOT NULL,
    title        TEXT NOT NULL,
    content      TEXT NOT NULL,
    search_text  TEXT NOT NULL,
    content_hash TEXT NOT NULL,
    confidence   REAL NOT NULL,
    sensitivity  TEXT NOT NULL,
    state        TEXT NOT NULL,
    pinned       INTEGER NOT NULL DEFAULT 0,
    source_type  TEXT NOT NULL,
    source_ref   TEXT,
    created_at   INTEGER NOT NULL,
    updated_at   INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_memories_scope
    ON memories (workspace_id, scope_type, scope_id, state);
CREATE INDEX IF NOT EXISTS idx_memories_tier ON memories (workspace_id, tier, state);
CREATE INDEX IF NOT EXISTS idx_memories_hash ON memories (workspace_id, content_hash);

CREATE VIRTUAL TABLE IF NOT EXISTS memories_fts USING fts5(
    title,
    search_text,
    content = 'memories',
    content_rowid = 'rowid',
    tokenize = 'unicode61'
);

CREATE TRIGGER IF NOT EXISTS memories_fts_ai AFTER INSERT ON memories BEGIN
    INSERT INTO memories_fts (rowid, title, search_text)
    VALUES (new.rowid, new.title, new.search_text);
END;

CREATE TRIGGER IF NOT EXISTS memories_fts_ad AFTER DELETE ON memories BEGIN
    INSERT INTO memories_fts (memories_fts, rowid, title, search_text)
    VALUES ('delete', old.rowid, old.title, old.search_text);
END;

CREATE TRIGGER IF NOT EXISTS memories_fts_au AFTER UPDATE ON memories BEGIN
    INSERT INTO memories_fts (memories_fts, rowid, title, search_text)
    VALUES ('delete', old.rowid, old.title, old.search_text);
    INSERT INTO memories_fts (rowid, title, search_text)
    VALUES (new.rowid, new.title, new.search_text);
END;

CREATE TABLE IF NOT EXISTS events (
    id             TEXT PRIMARY KEY,
    v              INTEGER NOT NULL DEFAULT 1,
    workspace_id   TEXT NOT NULL,
    seq            INTEGER NOT NULL,
    kind           TEXT NOT NULL,
    aggregate_id   TEXT NOT NULL,
    causation_id   TEXT,
    correlation_id TEXT,
    payload_json   TEXT NOT NULL,
    created_at     INTEGER NOT NULL,
    UNIQUE (workspace_id, seq)
);

CREATE INDEX IF NOT EXISTS idx_events_ws_seq ON events (workspace_id, seq);

-- Events are append-only. These triggers make accidental UPDATE/DELETE fail
-- even for callers that bypass the Store API.
CREATE TRIGGER IF NOT EXISTS events_immutable_update BEFORE UPDATE ON events BEGIN
    SELECT RAISE (ABORT, 'events are immutable');
END;

CREATE TRIGGER IF NOT EXISTS events_immutable_delete BEFORE DELETE ON events BEGIN
    SELECT RAISE (ABORT, 'events are immutable');
END;

CREATE TABLE IF NOT EXISTS audit_log (
    id          TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL,
    ts          INTEGER NOT NULL,
    actor       TEXT NOT NULL,
    action      TEXT NOT NULL,
    target      TEXT NOT NULL,
    detail_json TEXT NOT NULL,
    prev_hash   TEXT NOT NULL,
    hash        TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_audit_workspace ON audit_log (workspace_id, ts);
