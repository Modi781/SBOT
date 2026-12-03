-- Device-bound tasks: a task can target one registered device and is blocked
-- while that device is offline.

ALTER TABLE tasks ADD COLUMN device_id TEXT REFERENCES devices (id) ON DELETE SET NULL;

CREATE INDEX IF NOT EXISTS idx_tasks_device ON tasks (device_id, state);
