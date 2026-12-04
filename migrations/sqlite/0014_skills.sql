-- Skills are reviewable, versioned trajectories extracted from successful tasks.
--
-- `skill_key` is the logical lineage (for example `skl_...`); every review
-- iteration of the same capability is a new row with the same key and a
-- higher `version`. `state` is draft -> active -> archived; activating one
-- version archives the other active rows of the same lineage.
--
-- `source_task_id` deliberately has no foreign key: a skill is derived,
-- reviewed content, not a task-owned row. Task purge deletes derived drafts
-- explicitly by filtering this column instead of relying on a cascade.
-- Deleting a project detaches the skill (`project_id` becomes NULL) and
-- deleting a workspace removes the whole lineage.

CREATE TABLE IF NOT EXISTS skills (
    id            TEXT PRIMARY KEY,
    skill_key     TEXT NOT NULL,
    workspace_id  TEXT NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    project_id    TEXT REFERENCES projects (id) ON DELETE SET NULL,
    name          TEXT NOT NULL,
    description   TEXT,
    version       INTEGER NOT NULL,
    state         TEXT NOT NULL DEFAULT 'draft', -- draft | active | archived
    steps_json    TEXT NOT NULL DEFAULT '[]',
    permissions_json TEXT NOT NULL DEFAULT '{}',
    source_task_id TEXT,
    created_by    TEXT NOT NULL,
    created_at    INTEGER NOT NULL,
    updated_at    INTEGER NOT NULL,
    UNIQUE (workspace_id, skill_key, version)
);

CREATE INDEX IF NOT EXISTS idx_skills_workspace_state_updated
    ON skills (workspace_id, state, updated_at DESC);

CREATE INDEX IF NOT EXISTS idx_skills_source_task
    ON skills (source_task_id);
