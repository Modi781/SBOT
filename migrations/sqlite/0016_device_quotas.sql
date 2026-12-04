-- Per-device execution quotas.
--
-- `max_concurrent_tasks` bounds how many tasks may occupy the device at the
-- same time. It is always at least 1 so a registered device can run work.
--
-- `max_daily_tasks` bounds how many tasks may be created for the device per
-- UTC day. `0` means unlimited, which keeps existing devices unconstrained.
--
-- Blocked tasks queued by capacity are not terminal; the engine starts them
-- FIFO when a slot frees. Running tasks are never preempted.

ALTER TABLE devices ADD COLUMN max_concurrent_tasks INTEGER NOT NULL DEFAULT 1;
ALTER TABLE devices ADD COLUMN max_daily_tasks INTEGER NOT NULL DEFAULT 0;
