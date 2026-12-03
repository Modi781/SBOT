-- SBOT SQLite schema, migration 0006: memory supersession and validity.
--
-- A newer memory can supersede an older candidate/active memory. The older row
-- keeps its content, FTS entry and vectors for audit, but `state` becomes
-- `superseded`, `superseded_by` points at the replacement, and `valid_to`
-- records when it stopped being valid. `valid_from` starts at creation for new
-- rows and is backfilled from `created_at` when a legacy row is superseded.
--
-- Migrations are forward-only. The migrator records version 6 in
-- `schema_migrations` in the same transaction as these ALTER TABLE statements.

ALTER TABLE memories ADD COLUMN superseded_by TEXT;
ALTER TABLE memories ADD COLUMN valid_from INTEGER;
ALTER TABLE memories ADD COLUMN valid_to INTEGER;
