-- Projects group tasks and related items under one goal.
--
-- `projects` is a workspace-scoped aggregate: the name is unique per
-- workspace, `policy_json` stores a ProjectPolicy (autonomy, risk ceiling,
-- memory scope) and `members_json` a simple list of user ids for M2.
-- `project_items` attributes tasks, threads, artifacts, context packs and
-- decisions to a project. Tasks additionally carry `project_id` for cheap
-- filtering; a deleted project detaches its tasks instead of deleting them.

CREATE TABLE IF NOT EXISTS projects (
    id           TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    name         TEXT NOT NULL,
    goal         TEXT,
    status       TEXT NOT NULL DEFAULT 'active', -- active | archived
    policy_json  TEXT NOT NULL DEFAULT '{}',
    members_json TEXT NOT NULL DEFAULT '[]',
    created_by   TEXT NOT NULL,
    created_at   INTEGER NOT NULL,
    updated_at   INTEGER NOT NULL,
    UNIQUE (workspace_id, name)
);

CREATE INDEX IF NOT EXISTS idx_projects_workspace_status_updated
    ON projects (workspace_id, status, updated_at DESC);

CREATE TABLE IF NOT EXISTS project_items (
    id           TEXT PRIMARY KEY,
    project_id   TEXT NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    workspace_id TEXT NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    kind         TEXT NOT NULL, -- task | thread | artifact | context_pack | decision
    item_id      TEXT NOT NULL,
    created_at   INTEGER NOT NULL,
    UNIQUE (project_id, kind, item_id)
);

CREATE INDEX IF NOT EXISTS idx_project_items_project_kind
    ON project_items (project_id, kind);

ALTER TABLE tasks ADD COLUMN project_id TEXT REFERENCES projects (id) ON DELETE SET NULL;

CREATE INDEX IF NOT EXISTS idx_tasks_project ON tasks (project_id, state);
