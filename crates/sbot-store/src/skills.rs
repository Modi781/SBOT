//! Skill persistence: reviewable, versioned task trajectories.
//!
//! A skill row is immutable content plus a lifecycle:
//! `draft` (editable) -> `active` (selected version) -> `archived`.
//! Versions of one `skill_key` lineage share the same key; activating a draft
//! archives the other active rows of that lineage in the same transaction.
//! Revising an active version always forks [`Store::new_skill_version`] into a
//! new draft; the active row is never edited in place.
//!
//! `source_task_id` has no foreign key. Callers filter it as a plain string:
//! extraction uses it for idempotency and task purge deletes derived drafts
//! explicitly.

use rusqlite::{Connection, params};
use sbot_domain::{EventKind, Skill, SkillPermissions, SkillState, SkillStep, WorkspaceId};

use crate::codec;
use crate::rows;
use crate::{Store, StoreError, append_event_tx};

const SKILL_COLUMNS: &str = "id, skill_key, workspace_id, project_id, name, description, version, \
                             state, steps_json, permissions_json, source_task_id, created_by, \
                             created_at, updated_at";

/// Maximum rows returned by `skills.list`, regardless of the request.
pub const SKILL_LIST_MAX: usize = 500;
/// Maximum characters accepted for a skill name.
pub const SKILL_NAME_MAX: usize = 200;
/// Maximum characters accepted for a skill description.
pub const SKILL_DESCRIPTION_MAX: usize = 8_000;
/// Maximum steps stored in one skill version.
pub const SKILL_STEP_MAX: usize = 1_000;

pub(crate) fn fetch_skill(
    conn: &Connection,
    id: sbot_domain::SkillId,
) -> Result<Skill, StoreError> {
    codec::query_opt(
        conn,
        &format!("SELECT {SKILL_COLUMNS} FROM skills WHERE id = ?1"),
        params![id.as_str()],
        rows::skill,
    )?
    .ok_or_else(|| StoreError::NotFound {
        kind: "skill",
        id: id.to_string(),
    })
}

fn validate_name(name: &str) -> Result<String, StoreError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(StoreError::Validation(
            "skill.name must not be empty".to_owned(),
        ));
    }
    if name.chars().count() > SKILL_NAME_MAX {
        return Err(StoreError::Validation(format!(
            "skill.name exceeds {SKILL_NAME_MAX} characters"
        )));
    }
    Ok(name.to_owned())
}

fn normalize_description(description: Option<String>) -> Result<Option<String>, StoreError> {
    let description = description
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty());
    if description
        .as_deref()
        .is_some_and(|text| text.chars().count() > SKILL_DESCRIPTION_MAX)
    {
        return Err(StoreError::Validation(format!(
            "skill.description exceeds {SKILL_DESCRIPTION_MAX} characters"
        )));
    }
    Ok(description)
}

fn normalize_steps(steps: Vec<SkillStep>) -> Result<Vec<SkillStep>, StoreError> {
    if steps.len() > SKILL_STEP_MAX {
        return Err(StoreError::Validation(format!(
            "skill.steps exceed {SKILL_STEP_MAX} entries"
        )));
    }
    let mut out = Vec::with_capacity(steps.len());
    for step in steps {
        let tool = step.tool.trim().to_owned();
        if tool.is_empty() {
            return Err(StoreError::Validation(
                "skill step tool must not be empty".to_owned(),
            ));
        }
        let mut summary = step.summary.trim().to_owned();
        if summary.is_empty() {
            summary = format!("tool {tool}");
        }
        out.push(SkillStep {
            tool,
            summary,
            ..step
        });
    }
    Ok(out)
}

fn normalize_permissions(permissions: SkillPermissions) -> SkillPermissions {
    let mut tools = Vec::new();
    for tool in permissions.tools {
        let tool = tool.trim().to_owned();
        if !tool.is_empty() && !tools.contains(&tool) {
            tools.push(tool);
        }
    }
    SkillPermissions {
        tools,
        ..permissions
    }
}

fn normalize_skill(skill: Skill) -> Result<Skill, StoreError> {
    if skill.version == 0 {
        return Err(StoreError::Validation(
            "skill.version must be at least 1".to_owned(),
        ));
    }
    let skill_key = skill.skill_key.trim().to_owned();
    if skill_key.is_empty() {
        return Err(StoreError::Validation(
            "skill.skill_key must not be empty".to_owned(),
        ));
    }
    let created_by = skill.created_by.trim().to_owned();
    if created_by.is_empty() {
        return Err(StoreError::Validation(
            "skill.created_by must not be empty".to_owned(),
        ));
    }
    Ok(Skill {
        skill_key,
        name: validate_name(&skill.name)?,
        description: normalize_description(skill.description)?,
        steps: normalize_steps(skill.steps)?,
        permissions: normalize_permissions(skill.permissions),
        created_by,
        created_at: codec::truncate(skill.created_at),
        updated_at: codec::truncate(skill.updated_at),
        ..skill
    })
}

fn next_skill_version_tx(
    conn: &Connection,
    workspace_id: WorkspaceId,
    skill_key: &str,
) -> Result<u32, StoreError> {
    let version: i64 = conn.query_row(
        "SELECT COALESCE(MAX(version), 0) + 1 FROM skills
         WHERE workspace_id = ?1 AND skill_key = ?2",
        params![workspace_id.as_str(), skill_key],
        |row| row.get(0),
    )?;
    codec::to_u32(version, "skill.version")
}

fn insert_skill_tx(conn: &Connection, skill: &Skill) -> Result<(), StoreError> {
    conn.execute(
        "INSERT INTO skills
             (id, skill_key, workspace_id, project_id, name, description, version,
              state, steps_json, permissions_json, source_task_id, created_by,
              created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
        params![
            skill.id.as_str(),
            &skill.skill_key,
            skill.workspace_id.as_str(),
            skill.project_id.map(|id| id.as_str()),
            &skill.name,
            skill.description.as_deref(),
            i64::from(skill.version),
            codec::wire(&skill.state)?,
            codec::to_json(&skill.steps, "skill.steps")?,
            codec::to_json(&skill.permissions, "skill.permissions")?,
            skill.source_task_id.map(|id| id.as_str()),
            &skill.created_by,
            codec::millis(skill.created_at),
            codec::millis(skill.updated_at),
        ],
    )
    .map_err(|error| {
        codec::conflict(
            error,
            format!(
                "skill {} version {} already exists in workspace {}",
                skill.skill_key, skill.version, skill.workspace_id
            ),
        )
    })?;
    append_event_tx(
        conn,
        skill.workspace_id,
        EventKind::SkillCreated,
        skill.id.as_str(),
        codec::to_value(skill, "skill")?,
    )?;
    Ok(())
}

impl Store {
    /// Insert one skill version and emit `skill_created`.
    ///
    /// `(workspace_id, skill_key, version)` is unique. A project reference must
    /// belong to the same workspace; a deleted project detaches the skill.
    pub async fn create_skill(&self, skill: Skill) -> Result<Skill, StoreError> {
        let skill = normalize_skill(skill)?;
        self.with_write(move |conn| {
            let workspace_exists: i64 = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM workspaces WHERE id = ?1)",
                params![skill.workspace_id.as_str()],
                |row| row.get(0),
            )?;
            if workspace_exists == 0 {
                return Err(StoreError::NotFound {
                    kind: "workspace",
                    id: skill.workspace_id.to_string(),
                });
            }
            if let Some(project_id) = skill.project_id {
                let project = crate::projects::fetch_project(conn, project_id)?;
                if project.workspace_id != skill.workspace_id {
                    return Err(StoreError::Validation(format!(
                        "project {project_id} belongs to another workspace"
                    )));
                }
            }
            insert_skill_tx(conn, &skill)?;
            Ok(skill)
        })
        .await
    }

    /// Fork a new draft version from any existing version of a skill lineage.
    ///
    /// The source may be `draft`, `active` or `archived`: forking is the only
    /// way to revise an active version, because `update_skill_content` rejects
    /// non-draft rows. The new row keeps the source `skill_key`, workspace,
    /// project, name, description, steps, permissions and `source_task_id`,
    /// receives the next version in the lineage, and starts as a `draft`.
    /// `created_by` is the caller-supplied actor.
    pub async fn new_skill_version(
        &self,
        id: sbot_domain::SkillId,
        created_by: &str,
    ) -> Result<Skill, StoreError> {
        let created_by = created_by.trim().to_owned();
        if created_by.is_empty() {
            return Err(StoreError::Validation(
                "skill.created_by must not be empty".to_owned(),
            ));
        }
        self.with_write(move |conn| {
            let source = fetch_skill(conn, id)?;
            let version = next_skill_version_tx(conn, source.workspace_id, &source.skill_key)?;
            let now = codec::now_millis();
            let skill = Skill {
                id: sbot_domain::SkillId::new(),
                version,
                state: SkillState::Draft,
                created_by,
                created_at: now,
                updated_at: now,
                ..source
            };
            insert_skill_tx(conn, &skill)?;
            Ok(skill)
        })
        .await
    }

    /// Fetch one skill version by id.
    pub async fn get_skill(&self, id: sbot_domain::SkillId) -> Result<Option<Skill>, StoreError> {
        self.with_read(|conn| {
            codec::query_opt(
                conn,
                &format!("SELECT {SKILL_COLUMNS} FROM skills WHERE id = ?1"),
                params![id.as_str()],
                rows::skill,
            )
        })
        .await
    }

    /// List skills in a workspace, most recently updated first.
    pub async fn list_skills(
        &self,
        workspace_id: WorkspaceId,
        state: Option<SkillState>,
        limit: usize,
    ) -> Result<Vec<Skill>, StoreError> {
        let limit = codec::sql_limit(limit.min(SKILL_LIST_MAX));
        self.with_read(|conn| match state {
            Some(state) => codec::query_vec(
                conn,
                &format!(
                    "SELECT {SKILL_COLUMNS} FROM skills
                     WHERE workspace_id = ?1 AND state = ?2
                     ORDER BY updated_at DESC, id DESC LIMIT ?3"
                ),
                params![workspace_id.as_str(), codec::wire(&state)?, limit],
                rows::skill,
            ),
            None => codec::query_vec(
                conn,
                &format!(
                    "SELECT {SKILL_COLUMNS} FROM skills
                     WHERE workspace_id = ?1
                     ORDER BY updated_at DESC, id DESC LIMIT ?2"
                ),
                params![workspace_id.as_str(), limit],
                rows::skill,
            ),
        })
        .await
    }

    /// Fetch the newest draft derived from `task_id`, if any.
    ///
    /// Used by extraction for idempotency. `source_task_id` is an unindexed
    /// logical reference by design; the query filters it as a plain string.
    pub async fn draft_skill_for_task(
        &self,
        task_id: sbot_domain::TaskId,
    ) -> Result<Option<Skill>, StoreError> {
        self.with_read(|conn| {
            codec::query_opt(
                conn,
                &format!(
                    "SELECT {SKILL_COLUMNS} FROM skills
                     WHERE source_task_id = ?1 AND state = ?2
                     ORDER BY version DESC, updated_at DESC LIMIT 1"
                ),
                params![task_id.as_str(), codec::wire(&SkillState::Draft)?],
                rows::skill,
            )
        })
        .await
    }

    /// Replace draft content (name, description, steps, permissions).
    ///
    /// Only `draft` rows are editable; editing an active or archived version
    /// returns a validation error so review always happens on a draft. `None`
    /// keeps the current value; an empty `description` clears it.
    pub async fn update_skill_content(
        &self,
        id: sbot_domain::SkillId,
        name: Option<String>,
        description: Option<String>,
        steps: Option<Vec<SkillStep>>,
        permissions: Option<SkillPermissions>,
    ) -> Result<Skill, StoreError> {
        let name = name.map(|name| validate_name(&name)).transpose()?;
        let description = description
            .map(|text| normalize_description(Some(text)))
            .transpose()?;
        let steps = steps.map(normalize_steps).transpose()?;
        let permissions = permissions.map(normalize_permissions);
        self.with_write(move |conn| {
            let skill = fetch_skill(conn, id)?;
            if !skill.state.is_draft() {
                return Err(StoreError::Validation(format!(
                    "skill {id} is {} and can no longer be edited",
                    skill.state.as_str()
                )));
            }
            let updated = Skill {
                name: name.unwrap_or(skill.name),
                description: description.unwrap_or(skill.description),
                steps: steps.unwrap_or(skill.steps),
                permissions: permissions.unwrap_or(skill.permissions),
                updated_at: codec::now_millis(),
                ..skill
            };
            conn.execute(
                "UPDATE skills
                 SET name = ?2, description = ?3, steps_json = ?4, permissions_json = ?5,
                     updated_at = ?6
                 WHERE id = ?1",
                params![
                    id.as_str(),
                    &updated.name,
                    updated.description.as_deref(),
                    codec::to_json(&updated.steps, "skill.steps")?,
                    codec::to_json(&updated.permissions, "skill.permissions")?,
                    codec::millis(updated.updated_at),
                ],
            )?;
            append_event_tx(
                conn,
                updated.workspace_id,
                EventKind::SkillUpdated,
                updated.id.as_str(),
                codec::to_value(&updated, "skill")?,
            )?;
            Ok(updated)
        })
        .await
    }

    /// Activate one draft and archive the other active versions of its lineage.
    ///
    /// The whole switch runs in one write transaction, so readers never observe
    /// two active rows for the same `(workspace_id, skill_key)` and every
    /// archived row gets its own `skill_archived` event.
    pub async fn activate_skill(&self, id: sbot_domain::SkillId) -> Result<Skill, StoreError> {
        self.with_write(move |conn| {
            let skill = fetch_skill(conn, id)?;
            if !skill.state.is_draft() {
                return Err(StoreError::InvalidTransition {
                    from: skill.state.as_str().to_owned(),
                    to: SkillState::Active.as_str().to_owned(),
                });
            }
            let updated_at = codec::now_millis();
            let active = codec::query_vec(
                conn,
                &format!(
                    "SELECT {SKILL_COLUMNS} FROM skills
                     WHERE workspace_id = ?1 AND skill_key = ?2 AND state = ?3"
                ),
                params![
                    skill.workspace_id.as_str(),
                    &skill.skill_key,
                    codec::wire(&SkillState::Active)?,
                ],
                rows::skill,
            )?;
            for previous in active {
                conn.execute(
                    "UPDATE skills SET state = ?2, updated_at = ?3 WHERE id = ?1",
                    params![
                        previous.id.as_str(),
                        codec::wire(&SkillState::Archived)?,
                        codec::millis(updated_at),
                    ],
                )?;
                let archived = Skill {
                    state: SkillState::Archived,
                    updated_at,
                    ..previous
                };
                append_event_tx(
                    conn,
                    archived.workspace_id,
                    EventKind::SkillArchived,
                    archived.id.as_str(),
                    codec::to_value(&archived, "skill")?,
                )?;
            }
            conn.execute(
                "UPDATE skills SET state = ?2, updated_at = ?3 WHERE id = ?1",
                params![
                    id.as_str(),
                    codec::wire(&SkillState::Active)?,
                    codec::millis(updated_at),
                ],
            )?;
            let updated = Skill {
                state: SkillState::Active,
                updated_at,
                ..skill
            };
            append_event_tx(
                conn,
                updated.workspace_id,
                EventKind::SkillActivated,
                updated.id.as_str(),
                codec::to_value(&updated, "skill")?,
            )?;
            Ok(updated)
        })
        .await
    }

    /// Archive a draft or active skill version and emit `skill_archived`.
    pub async fn archive_skill(&self, id: sbot_domain::SkillId) -> Result<Skill, StoreError> {
        self.with_write(move |conn| {
            let skill = fetch_skill(conn, id)?;
            if skill.state == SkillState::Archived {
                return Err(StoreError::InvalidTransition {
                    from: skill.state.as_str().to_owned(),
                    to: SkillState::Archived.as_str().to_owned(),
                });
            }
            let updated = Skill {
                state: SkillState::Archived,
                updated_at: codec::now_millis(),
                ..skill
            };
            conn.execute(
                "UPDATE skills SET state = ?2, updated_at = ?3 WHERE id = ?1",
                params![
                    id.as_str(),
                    codec::wire(&updated.state)?,
                    codec::millis(updated.updated_at),
                ],
            )?;
            append_event_tx(
                conn,
                updated.workspace_id,
                EventKind::SkillArchived,
                updated.id.as_str(),
                codec::to_value(&updated, "skill")?,
            )?;
            Ok(updated)
        })
        .await
    }

    /// Next unused version number for a lineage inside one workspace.
    pub async fn next_skill_version(
        &self,
        workspace_id: WorkspaceId,
        skill_key: &str,
    ) -> Result<u32, StoreError> {
        let skill_key = skill_key.trim().to_owned();
        if skill_key.is_empty() {
            return Err(StoreError::Validation(
                "skill_key must not be empty".to_owned(),
            ));
        }
        self.with_read(|conn| next_skill_version_tx(conn, workspace_id, &skill_key))
            .await
    }
}
