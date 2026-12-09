-- Per-bot worker model override.
--
-- NULL follows the bot's router model. A value is a canonical model
-- reference or role name used when the bot dispatches worker tasks.
ALTER TABLE bots ADD COLUMN worker_model TEXT;
