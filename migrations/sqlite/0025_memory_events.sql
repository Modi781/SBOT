-- Entities and episodic memory events.
--
-- `memory_events` is a compact projection over interactions that already live
-- in a source store (triggers, email drafts, bot messages, commits). It keeps a
-- short summary plus a stable `detail_ref`; the source row remains the
-- authoritative copy. `entities` and `entity_aliases` give events a shared
-- identity across channels so recall can filter by person, project or topic
-- before ranking by text similarity.

CREATE TABLE IF NOT EXISTS entities (
    id            TEXT PRIMARY KEY,
    workspace_id  TEXT NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    kind          TEXT NOT NULL,
    name          TEXT NOT NULL,
    canonical_ref TEXT,
    created_at    INTEGER NOT NULL,
    updated_at    INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_entities_workspace
    ON entities (workspace_id, kind, name);

CREATE TABLE IF NOT EXISTS entity_aliases (
    workspace_id TEXT NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    entity_id    TEXT NOT NULL REFERENCES entities (id) ON DELETE CASCADE,
    kind         TEXT NOT NULL,
    value        TEXT NOT NULL,
    created_at   INTEGER NOT NULL,
    PRIMARY KEY (workspace_id, kind, value)
);

CREATE INDEX IF NOT EXISTS idx_entity_aliases_entity
    ON entity_aliases (entity_id);

CREATE TABLE IF NOT EXISTS memory_events (
    id           TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    kind         TEXT NOT NULL,
    occurred_at  INTEGER NOT NULL,
    observed_at  INTEGER NOT NULL,
    direction    TEXT,
    channel      TEXT,
    thread_ref   TEXT,
    summary      TEXT NOT NULL,
    excerpt      TEXT,
    detail_ref   TEXT NOT NULL,
    sensitivity  TEXT NOT NULL,
    dedupe_key   TEXT NOT NULL,
    created_at   INTEGER NOT NULL,
    UNIQUE (workspace_id, dedupe_key)
);

CREATE INDEX IF NOT EXISTS idx_memory_events_time
    ON memory_events (workspace_id, occurred_at DESC);
CREATE INDEX IF NOT EXISTS idx_memory_events_kind_time
    ON memory_events (workspace_id, kind, occurred_at DESC);
CREATE INDEX IF NOT EXISTS idx_memory_events_thread
    ON memory_events (workspace_id, thread_ref);

CREATE TABLE IF NOT EXISTS memory_event_entities (
    event_id  TEXT NOT NULL REFERENCES memory_events (id) ON DELETE CASCADE,
    entity_id TEXT NOT NULL REFERENCES entities (id) ON DELETE CASCADE,
    role      TEXT NOT NULL,
    PRIMARY KEY (event_id, entity_id, role)
);

CREATE INDEX IF NOT EXISTS idx_memory_event_entities_entity
    ON memory_event_entities (entity_id, event_id);

-- Semantic memories can also be attached to entities ("about", "decided_by").
CREATE TABLE IF NOT EXISTS memory_entities (
    memory_id TEXT NOT NULL REFERENCES memories (id) ON DELETE CASCADE,
    entity_id TEXT NOT NULL REFERENCES entities (id) ON DELETE CASCADE,
    role      TEXT NOT NULL,
    PRIMARY KEY (memory_id, entity_id, role)
);

CREATE INDEX IF NOT EXISTS idx_memory_entities_entity
    ON memory_entities (entity_id, memory_id);

CREATE VIRTUAL TABLE IF NOT EXISTS memory_events_fts USING fts5(
    summary,
    excerpt,
    content = 'memory_events',
    content_rowid = 'rowid',
    tokenize = 'unicode61'
);

CREATE TRIGGER IF NOT EXISTS memory_events_fts_ai AFTER INSERT ON memory_events BEGIN
    INSERT INTO memory_events_fts (rowid, summary, excerpt)
    VALUES (new.rowid, new.summary, coalesce(new.excerpt, ''));
END;

CREATE TRIGGER IF NOT EXISTS memory_events_fts_ad AFTER DELETE ON memory_events BEGIN
    INSERT INTO memory_events_fts (memory_events_fts, rowid, summary, excerpt)
    VALUES ('delete', old.rowid, old.summary, coalesce(old.excerpt, ''));
END;

CREATE TRIGGER IF NOT EXISTS memory_events_fts_au AFTER UPDATE ON memory_events BEGIN
    INSERT INTO memory_events_fts (memory_events_fts, rowid, summary, excerpt)
    VALUES ('delete', old.rowid, old.summary, coalesce(old.excerpt, ''));
    INSERT INTO memory_events_fts (rowid, summary, excerpt)
    VALUES (new.rowid, new.summary, coalesce(new.excerpt, ''));
END;
