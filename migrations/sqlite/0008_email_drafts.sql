-- Email drafts: local drafting workflow with explicit approval before send.

CREATE TABLE IF NOT EXISTS email_drafts (
    id              TEXT PRIMARY KEY,
    workspace_id    TEXT NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    to_address      TEXT NOT NULL,
    subject         TEXT NOT NULL,
    body            TEXT NOT NULL,
    in_reply_to     TEXT,
    references_json TEXT NOT NULL DEFAULT '[]',
    state           TEXT NOT NULL,
    created_by      TEXT NOT NULL,
    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL,
    approved_at     INTEGER,
    rejected_at     INTEGER,
    error           TEXT
);

CREATE INDEX IF NOT EXISTS idx_email_drafts_workspace
    ON email_drafts (workspace_id, state, created_at);
