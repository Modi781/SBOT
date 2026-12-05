-- Process-wide settings that are not owned by one workspace.
--
-- Currently used for the runtime watchdog rule set so an operator-confirmed
-- update survives a daemon restart. Values are JSON and versioned by key.

CREATE TABLE IF NOT EXISTS app_settings (
    key        TEXT PRIMARY KEY,
    value_json TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);
