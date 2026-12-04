-- Tasks may be created from an active reviewed skill (prompt-guided reuse).
--
-- `skill_id` is lineage only: it records which skill version guided the task
-- goal. It never makes the task a deterministic replay, and it does not
-- pre-approve any tool call. Deleting a skill (or its workspace) detaches the
-- task instead of cascading, because the task already carries the composed
-- goal and remains retryable.

ALTER TABLE tasks ADD COLUMN skill_id TEXT REFERENCES skills (id) ON DELETE SET NULL;
CREATE INDEX IF NOT EXISTS idx_tasks_skill ON tasks (skill_id, state);
