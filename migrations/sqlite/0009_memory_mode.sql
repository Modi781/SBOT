-- Memory session mode per task: inherit | read_only | off | ephemeral.

ALTER TABLE tasks ADD COLUMN memory_mode TEXT NOT NULL DEFAULT 'inherit';
