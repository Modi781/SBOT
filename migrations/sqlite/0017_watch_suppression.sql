-- Watch false-positive suppression.
--
-- `max_hits_per_hour` caps how many *actionable* hits (notified, task_created,
-- ignored) a watch may produce in a rolling hour. `0` means unlimited, which
-- keeps existing watches unconstrained. Suppressed hits are recorded but never
-- count toward the cap, so the cooldown/hourly audit trail cannot extend its
-- own quota.
--
-- `feedback` stores the operator's verdict on one recorded hit:
-- useful | false_positive | NULL (unrated). Feedback is advisory only; it
-- never rewrites the rule automatically.

ALTER TABLE watches ADD COLUMN max_hits_per_hour INTEGER NOT NULL DEFAULT 0;
ALTER TABLE watch_hits ADD COLUMN feedback TEXT;
