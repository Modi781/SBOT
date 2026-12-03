-- SBOT SQLite schema, migration 0005: audit retention anchors.
--
-- Retention may prune an old prefix of the tamper-evident audit chain. The
-- surviving rows can no longer start from the genesis (empty) prev_hash, so the
-- anchor records the hash of the last pruned entry. Verification accepts a
-- retained chain whose first prev_hash equals the anchor head. Deleting an
-- anchor row does not restore pruned entries: the migration is forward-only.

CREATE TABLE IF NOT EXISTS audit_anchors (
    workspace_id      TEXT PRIMARY KEY,
    pruned_through_ts INTEGER,
    head_hash         TEXT NOT NULL,
    entries_pruned    INTEGER NOT NULL,
    created_at        INTEGER NOT NULL
);
