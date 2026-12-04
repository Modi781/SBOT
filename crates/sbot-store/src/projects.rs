//! Project aggregate and item attribution persistence.
//!
//! A project is a workspace-scoped goal. The aggregate stores policy defaults
//! and a simple user-id member list; item rows attribute tasks, threads,
//! artifacts, context packs and decisions. Task rows also carry `project_id`
//! so listing tasks for a project does not require a join. Archiving changes
//! only the status: task history and item rows stay intact.

use rusqlite::{Connection, params};
use sbot_domain::{
    EventKind, Project, ProjectId, ProjectItem, ProjectItemKind, ProjectPolicy, ProjectStatus,
    Task, WorkspaceId,
};

use crate::codec;
use crate::rows;
use crate::{Store, StoreError, append_event_tx};

const PROJECT_COLUMNS: &str = "id, workspace_id, name, goal, status, policy_json, members_json, \
                               created_by, created_at, updated_at";
const PROJECT_ITEM_COLUMNS: &str = "id, project_id, workspace_id, kind, item_id, created_at";
const TASK_COLUMNS: &str = "id, workspace_id, thread_id, title, state, mandate_json, \
                            policy_version, device_id, project_id, skill_id, bot_id, \
                            memory_mode, created_at, ended_at";

/// Maximum rows returned by `projects.list`, regardless of the request.
pub const PROJECT_LIST_MAX: usize = 500;
/// Maximum number of user ids stored on one project.
pub const PROJECT_MEMBER_MAX: usize = 100;

pub(crate) fn fetch_project(conn: &Connection, id: ProjectId) -> Result<Project, StoreError> {
    codec::query_opt(
        conn,
        &format!("SELECT {PROJECT_COLUMNS} FROM projects WHERE id = ?1"),
        params![id.as_str()],
        rows::project,
    )?
    .ok_or_else(|| StoreError::NotFound {
        kind: "project",
        id: id.to_string(),
    })
}

/// Insert one project item row and emit `project_item_added`.
///
/// The caller is responsible for validating that the project and item belong
/// to the same workspace. Used inside the task-creation transaction so task
/// attribution is atomic with the task row.
pub(crate) fn insert_project_item_tx(
    conn: &Connection,
    item: &ProjectItem,
) -> Result<(), StoreError> {
    conn.execute(
        "INSERT INTO project_items
             (id, project_id, workspace_id, kind, item_id, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            &item.id,
            item.project_id.as_str(),
            item.workspace_id.as_str(),
            codec::wire(&item.kind)?,
            &item.item_id,
            codec::millis(item.created_at),
        ],
    )
    .map_err(|error| {
        codec::conflict(
            error,
            format!(
                "project {} already has {} item {}",
                item.project_id,
                item.kind.as_str(),
                item.item_id
            ),
        )
    })?;
    append_event_tx(
        conn,
        item.workspace_id,
        EventKind::ProjectItemAdded,
        item.id.clone(),
        codec::to_value(item, "project_item")?,
    )?;
    Ok(())
}

/// Insert one project item row only when `(project_id, kind, item_id)` is new.
///
/// Returns `false` when the row already exists, so best-effort attribution can
/// be retried without error and without duplicating the event.
pub(crate) fn insert_project_item_if_absent_tx(
    conn: &Connection,
    item: &ProjectItem,
) -> Result<bool, StoreError> {
    let inserted = conn.execute(
        "INSERT OR IGNORE INTO project_items
             (id, project_id, workspace_id, kind, item_id, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            &item.id,
            item.project_id.as_str(),
            item.workspace_id.as_str(),
            codec::wire(&item.kind)?,
            &item.item_id,
            codec::millis(item.created_at),
        ],
    )?;
    if inserted == 0 {
        return Ok(false);
    }
    append_event_tx(
        conn,
        item.workspace_id,
        EventKind::ProjectItemAdded,
        item.id.clone(),
        codec::to_value(item, "project_item")?,
    )?;
    Ok(true)
}

fn normalize_members(members: Vec<String>) -> Result<Vec<String>, StoreError> {
    let mut out = Vec::new();
    for member in members {
        let member = member.trim().to_owned();
        if member.is_empty() {
            continue;
        }
        if !out.contains(&member) {
            out.push(member);
        }
    }
    if out.len() > PROJECT_MEMBER_MAX {
        return Err(StoreError::Validation(format!(
            "project members exceed {PROJECT_MEMBER_MAX}"
        )));
    }
    Ok(out)
}

fn normalize_policy(mut policy: ProjectPolicy) -> ProjectPolicy {
    policy.memory_scope = policy
        .memory_scope
        .map(|scope| scope.trim().to_owned())
        .filter(|scope| !scope.is_empty());
    policy
}

fn validate_name(name: &str) -> Result<String, StoreError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(StoreError::Validation(
            "project.name must not be empty".to_owned(),
        ));
    }
    if name.chars().count() > 200 {
        return Err(StoreError::Validation(
            "project.name exceeds 200 characters".to_owned(),
        ));
    }
    Ok(name.to_owned())
}

fn normalize_goal(goal: Option<String>) -> Result<Option<String>, StoreError> {
    let goal = goal
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty());
    if goal
        .as_deref()
        .is_some_and(|text| text.chars().count() > 8_000)
    {
        return Err(StoreError::Validation(
            "project.goal exceeds 8000 characters".to_owned(),
        ));
    }
    Ok(goal)
}

impl Store {
    /// Insert a project and emit `project_created`.
    ///
    /// Names are unique per workspace. Members are trimmed, de-duplicated and
    /// empty entries are dropped; the policy is stored as-is after trimming
    /// `memory_scope`.
    pub async fn create_project(&self, project: Project) -> Result<Project, StoreError> {
        let name = validate_name(&project.name)?;
        let goal = normalize_goal(project.goal)?;
        let members = normalize_members(project.members)?;
        let policy = normalize_policy(project.policy);
        if project.created_by.trim().is_empty() {
            return Err(StoreError::Validation(
                "project.created_by must not be empty".to_owned(),
            ));
        }
        let project = Project {
            name,
            goal,
            members,
            policy,
            created_at: codec::truncate(project.created_at),
            updated_at: codec::truncate(project.updated_at),
            ..project
        };
        self.with_write(move |conn| {
            let workspace_exists: i64 = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM workspaces WHERE id = ?1)",
                params![project.workspace_id.as_str()],
                |row| row.get(0),
            )?;
            if workspace_exists == 0 {
                return Err(StoreError::NotFound {
                    kind: "workspace",
                    id: project.workspace_id.to_string(),
                });
            }
            conn.execute(
                "INSERT INTO projects
                     (id, workspace_id, name, goal, status, policy_json, members_json,
                      created_by, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    project.id.as_str(),
                    project.workspace_id.as_str(),
                    &project.name,
                    project.goal.as_deref(),
                    codec::wire(&project.status)?,
                    codec::to_json(&project.policy, "project.policy")?,
                    codec::to_json(&project.members, "project.members")?,
                    &project.created_by,
                    codec::millis(project.created_at),
                    codec::millis(project.updated_at),
                ],
            )
            .map_err(|error| {
                codec::conflict(
                    error,
                    format!(
                        "project name `{}` already exists in workspace {}",
                        project.name, project.workspace_id
                    ),
                )
            })?;
            append_event_tx(
                conn,
                project.workspace_id,
                EventKind::ProjectCreated,
                project.id.as_str(),
                codec::to_value(&project, "project")?,
            )?;
            Ok(project)
        })
        .await
    }

    /// List projects in a workspace, most recently updated first.
    pub async fn list_projects(
        &self,
        workspace_id: WorkspaceId,
        status: Option<ProjectStatus>,
        limit: usize,
    ) -> Result<Vec<Project>, StoreError> {
        let limit = codec::sql_limit(limit.min(PROJECT_LIST_MAX));
        self.with_read(|conn| match status {
            Some(status) => codec::query_vec(
                conn,
                &format!(
                    "SELECT {PROJECT_COLUMNS} FROM projects
                     WHERE workspace_id = ?1 AND status = ?2
                     ORDER BY updated_at DESC, id DESC LIMIT ?3"
                ),
                params![workspace_id.as_str(), codec::wire(&status)?, limit],
                rows::project,
            ),
            None => codec::query_vec(
                conn,
                &format!(
                    "SELECT {PROJECT_COLUMNS} FROM projects
                     WHERE workspace_id = ?1
                     ORDER BY updated_at DESC, id DESC LIMIT ?2"
                ),
                params![workspace_id.as_str(), limit],
                rows::project,
            ),
        })
        .await
    }

    /// Fetch one project regardless of status.
    pub async fn get_project(&self, id: ProjectId) -> Result<Option<Project>, StoreError> {
        self.with_read(|conn| {
            codec::query_opt(
                conn,
                &format!("SELECT {PROJECT_COLUMNS} FROM projects WHERE id = ?1"),
                params![id.as_str()],
                rows::project,
            )
        })
        .await
    }

    /// Replace selected project fields and emit `project_updated`.
    ///
    /// `None` keeps the current value. `goal: Some("")` clears the goal;
    /// `members: Some(vec![])` clears the member list.
    pub async fn update_project(
        &self,
        id: ProjectId,
        name: Option<String>,
        goal: Option<String>,
        policy: Option<ProjectPolicy>,
        members: Option<Vec<String>>,
    ) -> Result<Project, StoreError> {
        let name = name.map(|name| validate_name(&name)).transpose()?;
        // Preserve the difference between "not supplied" and "supplied empty":
        // the latter clears an existing goal.
        let goal = goal.map(|goal| normalize_goal(Some(goal))).transpose()?;
        let members = members.map(normalize_members).transpose()?;
        let policy = policy.map(normalize_policy);
        self.with_write(move |conn| {
            let project = fetch_project(conn, id)?;
            let updated_at = codec::now_millis();
            let updated = Project {
                name: name.clone().unwrap_or(project.name),
                goal: goal.unwrap_or(project.goal),
                policy: policy.unwrap_or(project.policy),
                members: members.unwrap_or(project.members),
                updated_at,
                ..project
            };
            conn.execute(
                "UPDATE projects
                 SET name = ?2, goal = ?3, policy_json = ?4, members_json = ?5,
                     updated_at = ?6
                 WHERE id = ?1",
                params![
                    id.as_str(),
                    &updated.name,
                    updated.goal.as_deref(),
                    codec::to_json(&updated.policy, "project.policy")?,
                    codec::to_json(&updated.members, "project.members")?,
                    codec::millis(updated.updated_at),
                ],
            )
            .map_err(|error| {
                codec::conflict(
                    error,
                    format!(
                        "project name `{}` already exists in workspace {}",
                        updated.name, updated.workspace_id
                    ),
                )
            })?;
            append_event_tx(
                conn,
                updated.workspace_id,
                EventKind::ProjectUpdated,
                updated.id.as_str(),
                codec::to_value(&updated, "project")?,
            )?;
            Ok(updated)
        })
        .await
    }

    /// Move a project between `active` and `archived` and emit the matching
    /// archive/restore event.
    pub async fn set_project_status(
        &self,
        id: ProjectId,
        status: ProjectStatus,
    ) -> Result<Project, StoreError> {
        self.with_write(move |conn| {
            let project = fetch_project(conn, id)?;
            if project.status == status {
                return Err(StoreError::InvalidTransition {
                    from: project.status.as_str().to_owned(),
                    to: status.as_str().to_owned(),
                });
            }
            let updated_at = codec::now_millis();
            conn.execute(
                "UPDATE projects SET status = ?2, updated_at = ?3 WHERE id = ?1",
                params![
                    id.as_str(),
                    codec::wire(&status)?,
                    codec::millis(updated_at)
                ],
            )?;
            let updated = Project {
                status,
                updated_at,
                ..project
            };
            let kind = match status {
                ProjectStatus::Active => EventKind::ProjectRestored,
                ProjectStatus::Archived => EventKind::ProjectArchived,
            };
            append_event_tx(
                conn,
                updated.workspace_id,
                kind,
                updated.id.as_str(),
                codec::to_value(&updated, "project")?,
            )?;
            Ok(updated)
        })
        .await
    }

    /// Delete a project and emit `project_deleted`.
    ///
    /// Item rows cascade with the project. Tasks keep their history and have
    /// `project_id` set to NULL by the foreign key.
    pub async fn delete_project(&self, id: ProjectId) -> Result<Project, StoreError> {
        self.with_write(move |conn| {
            let project = fetch_project(conn, id)?;
            conn.execute("DELETE FROM projects WHERE id = ?1", params![id.as_str()])?;
            append_event_tx(
                conn,
                project.workspace_id,
                EventKind::ProjectDeleted,
                project.id.as_str(),
                codec::to_value(&project, "project")?,
            )?;
            Ok(project)
        })
        .await
    }

    /// Attribute one item to a project and emit `project_item_added`.
    ///
    /// The project must exist and belong to `item.workspace_id`;
    /// `(project_id, kind, item_id)` is unique.
    pub async fn add_project_item(&self, item: ProjectItem) -> Result<ProjectItem, StoreError> {
        if item.id.trim().is_empty() {
            return Err(StoreError::Validation(
                "project_item.id must not be empty".to_owned(),
            ));
        }
        if item.item_id.trim().is_empty() {
            return Err(StoreError::Validation(
                "project_item.item_id must not be empty".to_owned(),
            ));
        }
        let item = ProjectItem {
            created_at: codec::truncate(item.created_at),
            ..item
        };
        self.with_write(move |conn| {
            let project = fetch_project(conn, item.project_id)?;
            if project.workspace_id != item.workspace_id {
                return Err(StoreError::Validation(format!(
                    "project {} belongs to another workspace",
                    item.project_id
                )));
            }
            insert_project_item_tx(conn, &item)?;
            Ok(item)
        })
        .await
    }

    /// Best-effort item attribution used by task-adjacent writes.
    ///
    /// The project must exist in `workspace_id`; an existing
    /// `(project_id, kind, item_id)` row is left untouched and `None` is
    /// returned. A missing project is still an error so a caller modeling a
    /// project task cannot silently lose attribution, but callers on the task
    /// hot path log and continue instead of failing the task.
    pub async fn add_project_item_if_project(
        &self,
        project_id: ProjectId,
        workspace_id: WorkspaceId,
        kind: ProjectItemKind,
        item_id: impl Into<String>,
    ) -> Result<Option<ProjectItem>, StoreError> {
        let item_id = item_id.into();
        if item_id.trim().is_empty() {
            return Err(StoreError::Validation(
                "project_item.item_id must not be empty".to_owned(),
            ));
        }
        let item = ProjectItem::new(project_id, workspace_id, kind, item_id);
        let item = ProjectItem {
            created_at: codec::truncate(item.created_at),
            ..item
        };
        self.with_write(move |conn| {
            let project = fetch_project(conn, item.project_id)?;
            if project.workspace_id != item.workspace_id {
                return Err(StoreError::Validation(format!(
                    "project {} belongs to another workspace",
                    item.project_id
                )));
            }
            if insert_project_item_if_absent_tx(conn, &item)? {
                Ok(Some(item))
            } else {
                Ok(None)
            }
        })
        .await
    }

    /// Remove one attribution row and emit `project_item_removed`.
    pub async fn remove_project_item(
        &self,
        project_id: ProjectId,
        kind: ProjectItemKind,
        item_id: &str,
    ) -> Result<ProjectItem, StoreError> {
        let item_id = item_id.trim().to_owned();
        if item_id.is_empty() {
            return Err(StoreError::Validation(
                "project_item.item_id must not be empty".to_owned(),
            ));
        }
        self.with_write(move |conn| {
            let item = codec::query_opt(
                conn,
                &format!(
                    "SELECT {PROJECT_ITEM_COLUMNS} FROM project_items
                     WHERE project_id = ?1 AND kind = ?2 AND item_id = ?3"
                ),
                params![project_id.as_str(), codec::wire(&kind)?, item_id.as_str()],
                rows::project_item,
            )?
            .ok_or_else(|| StoreError::NotFound {
                kind: "project_item",
                id: format!("{}:{}:{}", project_id, kind.as_str(), item_id),
            })?;
            conn.execute("DELETE FROM project_items WHERE id = ?1", params![&item.id])?;
            append_event_tx(
                conn,
                item.workspace_id,
                EventKind::ProjectItemRemoved,
                item.id.clone(),
                codec::to_value(&item, "project_item")?,
            )?;
            Ok(item)
        })
        .await
    }

    /// List attribution rows for one project, optionally filtered by kind.
    pub async fn list_project_items(
        &self,
        project_id: ProjectId,
        kind: Option<ProjectItemKind>,
    ) -> Result<Vec<ProjectItem>, StoreError> {
        self.with_read(|conn| match kind {
            Some(kind) => codec::query_vec(
                conn,
                &format!(
                    "SELECT {PROJECT_ITEM_COLUMNS} FROM project_items
                     WHERE project_id = ?1 AND kind = ?2
                     ORDER BY created_at ASC, id ASC"
                ),
                params![project_id.as_str(), codec::wire(&kind)?],
                rows::project_item,
            ),
            None => codec::query_vec(
                conn,
                &format!(
                    "SELECT {PROJECT_ITEM_COLUMNS} FROM project_items
                     WHERE project_id = ?1
                     ORDER BY created_at ASC, id ASC"
                ),
                params![project_id.as_str()],
                rows::project_item,
            ),
        })
        .await
    }

    /// List projects in a workspace that attribute `(kind, item_id)`.
    pub async fn projects_for_item(
        &self,
        workspace_id: WorkspaceId,
        kind: ProjectItemKind,
        item_id: &str,
    ) -> Result<Vec<Project>, StoreError> {
        let item_id = item_id.trim().to_owned();
        if item_id.is_empty() {
            return Ok(Vec::new());
        }
        self.with_read(|conn| {
            codec::query_vec(
                conn,
                "SELECT p.id, p.workspace_id, p.name, p.goal, p.status, p.policy_json,
                        p.members_json, p.created_by, p.created_at, p.updated_at
                 FROM projects p
                 JOIN project_items i ON i.project_id = p.id
                 WHERE i.workspace_id = ?1 AND i.kind = ?2 AND i.item_id = ?3
                 ORDER BY p.updated_at DESC, p.id DESC",
                params![workspace_id.as_str(), codec::wire(&kind)?, item_id],
                rows::project,
            )
        })
        .await
    }

    /// List tasks attributed to a project, newest first.
    pub async fn list_tasks_by_project(
        &self,
        project_id: ProjectId,
        limit: usize,
    ) -> Result<Vec<Task>, StoreError> {
        let limit = codec::sql_limit(limit);
        self.with_read(|conn| {
            codec::query_vec(
                conn,
                &format!(
                    "SELECT {TASK_COLUMNS} FROM tasks
                     WHERE project_id = ?1
                     ORDER BY created_at DESC, id DESC LIMIT ?2"
                ),
                params![project_id.as_str(), limit],
                rows::task,
            )
        })
        .await
    }
}
