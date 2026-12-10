//! Task, run, approval and artifact persistence with state machine checks.

use rusqlite::{Connection, params};
use sbot_domain::{
    Approval, ApprovalDecision, ApprovalId, ApprovalState, Artifact, BotId, EventKind, ProjectItem,
    ProjectItemKind, Run, RunId, RunState, Task, TaskId, TaskReport, TaskState, ThreadId,
    WorkspaceId,
};
use serde_json::json;

use crate::codec;
use crate::projects::{fetch_project, insert_project_item_if_absent_tx, insert_project_item_tx};
use crate::rows;
use crate::{Store, StoreError, append_event_tx};

const TASK_COLUMNS: &str = "id, workspace_id, thread_id, title, state, mandate_json, \
                            policy_version, device_id, project_id, skill_id, bot_id, \
                            memory_mode, created_at, ended_at";
const RUN_COLUMNS: &str = "id, task_id, state, model, started_at, ended_at, report_json";
const APPROVAL_COLUMNS: &str = "id, workspace_id, task_id, run_id, action_json, risk,
     policy_rule_id, state, requested_at, expires_at, decided_at, decided_by, delegation_id,
     decision_json, second_confirmed";
const APPROVAL_COLUMNS_QUALIFIED: &str = "a.id, a.workspace_id, a.task_id, a.run_id, \
     a.action_json, a.risk, a.policy_rule_id, a.state, a.requested_at, a.expires_at, \
     a.decided_at, a.decided_by, a.delegation_id, a.decision_json, a.second_confirmed";
const ARTIFACT_COLUMNS: &str = "id, task_id, kind, uri, metadata_json, created_at";

/// One task-to-thread binding. `primary` owns the reply target; `context`
/// subscriptions only receive follow-up events.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadTaskSubscription {
    pub thread_id: ThreadId,
    pub task_id: TaskId,
    pub kind: String,
}

/// A task joined with the subscription kind used for one thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubscribedTask {
    pub task: Task,
    pub kind: String,
}

pub(crate) fn fetch_task(conn: &Connection, id: TaskId) -> Result<Task, StoreError> {
    codec::query_opt(
        conn,
        &format!("SELECT {TASK_COLUMNS} FROM tasks WHERE id = ?1"),
        params![id.as_str()],
        rows::task,
    )?
    .ok_or_else(|| StoreError::NotFound {
        kind: "task",
        id: id.to_string(),
    })
}

pub(crate) fn fetch_run(conn: &Connection, id: RunId) -> Result<Run, StoreError> {
    codec::query_opt(
        conn,
        &format!("SELECT {RUN_COLUMNS} FROM runs WHERE id = ?1"),
        params![id.as_str()],
        rows::run,
    )?
    .ok_or_else(|| StoreError::NotFound {
        kind: "run",
        id: id.to_string(),
    })
}

fn fetch_approval(conn: &Connection, id: ApprovalId) -> Result<Approval, StoreError> {
    codec::query_opt(
        conn,
        &format!("SELECT {APPROVAL_COLUMNS} FROM approvals WHERE id = ?1"),
        params![id.as_str()],
        rows::approval,
    )?
    .ok_or_else(|| StoreError::NotFound {
        kind: "approval",
        id: id.to_string(),
    })
}

impl Store {
    /// Insert a task and its initial run atomically, emitting `task_created`
    /// and `run_started`.
    pub async fn create_task_with_run(
        &self,
        task: Task,
        run: Run,
    ) -> Result<(Task, Run), StoreError> {
        if run.task_id != task.id {
            return Err(StoreError::Validation(format!(
                "run {} does not belong to task {}",
                run.id, task.id
            )));
        }
        let task = Task {
            created_at: codec::truncate(task.created_at),
            ended_at: codec::opt_truncate(task.ended_at),
            ..task
        };
        let run = Run {
            started_at: codec::truncate(run.started_at),
            ended_at: codec::opt_truncate(run.ended_at),
            ..run
        };
        self.with_write(|conn| {
            if let Some(project_id) = task.project_id {
                let project = fetch_project(conn, project_id)?;
                if project.workspace_id != task.workspace_id {
                    return Err(StoreError::Validation(format!(
                        "project {project_id} belongs to another workspace"
                    )));
                }
            }
            // Skill lineage must stay inside the task workspace. State is not
            // checked here: a retry of a guided task inherits an archived
            // skill id because its goal already carries the guidance.
            if let Some(skill_id) = task.skill_id {
                let skill = crate::skills::fetch_skill(conn, skill_id)?;
                if skill.workspace_id != task.workspace_id {
                    return Err(StoreError::Validation(format!(
                        "skill {skill_id} belongs to another workspace"
                    )));
                }
            }
            let mandate_json = codec::to_json(&task.mandate, "task.mandate")?;
            conn.execute(
                "INSERT INTO tasks
                     (id, workspace_id, thread_id, title, state, mandate_json,
                      policy_version, device_id, project_id, skill_id, bot_id, memory_mode,
                      created_at, ended_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                params![
                    task.id.as_str(),
                    task.workspace_id.as_str(),
                    task.thread_id.map(|id| id.as_str()),
                    &task.title,
                    codec::wire(&task.state)?,
                    mandate_json,
                    codec::to_i64(task.policy_version, "task.policy_version")?,
                    task.device_id.map(|id| id.as_str()),
                    task.project_id.map(|id| id.as_str()),
                    task.skill_id.map(|id| id.as_str()),
                    task.bot_id.map(|id| id.as_str()),
                    codec::wire(&task.memory_mode)?,
                    codec::millis(task.created_at),
                    codec::opt_millis(task.ended_at),
                ],
            )
            .map_err(|err| codec::conflict(err, format!("task already exists: {}", task.id)))?;

            if let Some(thread_id) = task.thread_id {
                conn.execute(
                    "INSERT OR IGNORE INTO thread_task_subscriptions
                         (thread_id, task_id, kind, created_at)
                     VALUES (?1, ?2, 'primary', ?3)",
                    params![
                        thread_id.as_str(),
                        task.id.as_str(),
                        codec::millis(task.created_at),
                    ],
                )?;
            }

            let report_json = match &run.report {
                Some(report) => Some(codec::to_json(report, "run.report")?),
                None => None,
            };
            conn.execute(
                "INSERT INTO runs
                     (id, task_id, state, model, started_at, ended_at, report_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    run.id.as_str(),
                    run.task_id.as_str(),
                    codec::wire(&run.state)?,
                    &run.model,
                    codec::millis(run.started_at),
                    codec::opt_millis(run.ended_at),
                    report_json,
                ],
            )
            .map_err(|err| codec::conflict(err, format!("run already exists: {}", run.id)))?;

            append_event_tx(
                conn,
                task.workspace_id,
                EventKind::TaskCreated,
                task.id.as_str(),
                codec::to_value(&task, "task")?,
            )?;
            // Task attribution is part of the same transaction so a task with
            // `project_id` always has its project item row.
            if let Some(project_id) = task.project_id {
                let item = ProjectItem::new(
                    project_id,
                    task.workspace_id,
                    ProjectItemKind::Task,
                    task.id.as_str(),
                );
                insert_project_item_tx(conn, &item)?;
                // A project task's thread belongs to the same project. This row
                // is part of the task-creation transaction so the attribution
                // cannot be skipped by a crash between writes.
                if let Some(thread_id) = task.thread_id {
                    let item = ProjectItem::new(
                        project_id,
                        task.workspace_id,
                        ProjectItemKind::Thread,
                        thread_id.as_str(),
                    );
                    insert_project_item_if_absent_tx(conn, &item)?;
                }
            }
            append_event_tx(
                conn,
                task.workspace_id,
                EventKind::RunStarted,
                run.id.as_str(),
                codec::to_value(&run, "run")?,
            )?;
            Ok((task, run))
        })
        .await
    }

    /// Append a fresh run for an existing task and emit `run_started`.
    ///
    /// Used when the watchdog restarts a stalled run without creating a new
    /// task. The task row is untouched; callers are responsible for the task
    /// lifecycle state.
    pub async fn create_run(&self, run: Run) -> Result<Run, StoreError> {
        let run = Run {
            started_at: codec::truncate(run.started_at),
            ended_at: codec::opt_truncate(run.ended_at),
            ..run
        };
        self.with_write(|conn| {
            let task = fetch_task(conn, run.task_id)?;
            let report_json = match &run.report {
                Some(report) => Some(codec::to_json(report, "run.report")?),
                None => None,
            };
            conn.execute(
                "INSERT INTO runs
                     (id, task_id, state, model, started_at, ended_at, report_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    run.id.as_str(),
                    run.task_id.as_str(),
                    codec::wire(&run.state)?,
                    &run.model,
                    codec::millis(run.started_at),
                    codec::opt_millis(run.ended_at),
                    report_json,
                ],
            )
            .map_err(|err| codec::conflict(err, format!("run already exists: {}", run.id)))?;
            append_event_tx(
                conn,
                task.workspace_id,
                EventKind::RunStarted,
                run.id.as_str(),
                codec::to_value(&run, "run")?,
            )?;
            Ok(run)
        })
        .await
    }

    /// Fetch a task by id.
    pub async fn get_task(&self, id: TaskId) -> Result<Option<Task>, StoreError> {
        self.with_read(|conn| {
            codec::query_opt(
                conn,
                &format!("SELECT {TASK_COLUMNS} FROM tasks WHERE id = ?1"),
                params![id.as_str()],
                rows::task,
            )
        })
        .await
    }

    /// List tasks in a workspace, optionally filtered by state.
    pub async fn list_tasks(
        &self,
        workspace_id: WorkspaceId,
        state: Option<TaskState>,
        limit: usize,
    ) -> Result<Vec<Task>, StoreError> {
        let limit = codec::sql_limit(limit);
        self.with_read(|conn| match state {
            Some(state) => codec::query_vec(
                conn,
                &format!(
                    "SELECT {TASK_COLUMNS} FROM tasks
                     WHERE workspace_id = ?1 AND state = ?2
                     ORDER BY created_at DESC, id DESC LIMIT ?3"
                ),
                params![workspace_id.as_str(), codec::wire(&state)?, limit],
                rows::task,
            ),
            None => codec::query_vec(
                conn,
                &format!(
                    "SELECT {TASK_COLUMNS} FROM tasks
                     WHERE workspace_id = ?1
                     ORDER BY created_at DESC, id DESC LIMIT ?2"
                ),
                params![workspace_id.as_str(), limit],
                rows::task,
            ),
        })
        .await
    }

    /// List workspace tasks attached to one thread, newest first.
    ///
    /// The thread id is the only filter: callers that need a workspace check
    /// pass the thread fetched with [`Store::get_thread`]. `limit` is clamped
    /// to a sane SQL bound by the caller (and by the RPC layer).
    pub async fn list_tasks_for_thread(
        &self,
        thread_id: ThreadId,
        limit: usize,
    ) -> Result<Vec<Task>, StoreError> {
        let limit = codec::sql_limit(limit);
        self.with_read(|conn| {
            codec::query_vec(
                conn,
                &format!(
                    "SELECT {TASK_COLUMNS} FROM tasks
                     WHERE thread_id = ?1
                     ORDER BY created_at DESC, id DESC LIMIT ?2"
                ),
                params![thread_id.as_str(), limit],
                rows::task,
            )
        })
        .await
    }

    /// Subscribe an existing task to another thread (or reinforce the primary
    /// binding). Both rows must belong to the same workspace.
    pub async fn subscribe_task_to_thread(
        &self,
        workspace_id: WorkspaceId,
        thread_id: ThreadId,
        task_id: TaskId,
        kind: &str,
    ) -> Result<bool, StoreError> {
        if !matches!(kind, "primary" | "context") {
            return Err(StoreError::Validation(format!(
                "invalid thread subscription kind: {kind}"
            )));
        }
        let kind = kind.to_owned();
        self.with_write(move |conn| {
            let task_workspace: Option<String> = conn
                .query_row(
                    "SELECT workspace_id FROM tasks WHERE id = ?1",
                    params![task_id.as_str()],
                    |row| row.get(0),
                )
                .ok();
            if task_workspace != Some(workspace_id.as_str()) {
                return Err(StoreError::Validation(
                    "task belongs to another workspace".to_owned(),
                ));
            }
            let thread_workspace: Option<String> = conn
                .query_row(
                    "SELECT workspace_id FROM threads WHERE id = ?1",
                    params![thread_id.as_str()],
                    |row| row.get(0),
                )
                .ok();
            if thread_workspace != Some(workspace_id.as_str()) {
                return Err(StoreError::Validation(
                    "thread belongs to another workspace".to_owned(),
                ));
            }
            let inserted = conn.execute(
                "INSERT OR IGNORE INTO thread_task_subscriptions
                     (thread_id, task_id, kind, created_at)
                 VALUES (?1, ?2, ?3, ?4)",
                params![
                    thread_id.as_str(),
                    task_id.as_str(),
                    &kind,
                    codec::millis(codec::now_millis()),
                ],
            )?;
            if inserted == 0 && kind == "primary" {
                conn.execute(
                    "UPDATE thread_task_subscriptions SET kind = 'primary'
                     WHERE thread_id = ?1 AND task_id = ?2 AND kind != 'primary'",
                    params![thread_id.as_str(), task_id.as_str()],
                )?;
            }
            Ok(inserted > 0)
        })
        .await
    }

    /// Remove a task's subscription to one thread.
    pub async fn unsubscribe_task_from_thread(
        &self,
        workspace_id: WorkspaceId,
        thread_id: ThreadId,
        task_id: TaskId,
    ) -> Result<bool, StoreError> {
        self.with_write(move |conn| {
            let task_workspace: Option<String> = conn
                .query_row(
                    "SELECT workspace_id FROM tasks WHERE id = ?1",
                    params![task_id.as_str()],
                    |row| row.get(0),
                )
                .ok();
            if task_workspace != Some(workspace_id.as_str()) {
                return Err(StoreError::Validation(
                    "task belongs to another workspace".to_owned(),
                ));
            }
            let deleted = conn.execute(
                "DELETE FROM thread_task_subscriptions
                 WHERE thread_id = ?1 AND task_id = ?2",
                params![thread_id.as_str(), task_id.as_str()],
            )?;
            Ok(deleted > 0)
        })
        .await
    }

    /// Every subscription row for one thread, including inactive tasks.
    pub async fn list_thread_subscriptions(
        &self,
        thread_id: ThreadId,
    ) -> Result<Vec<ThreadTaskSubscription>, StoreError> {
        self.with_read(|conn| {
            codec::query_vec(
                conn,
                "SELECT thread_id, task_id, kind FROM thread_task_subscriptions
                 WHERE thread_id = ?1 ORDER BY created_at ASC, task_id ASC",
                params![thread_id.as_str()],
                |row| {
                    let thread_id: String = row.get(0)?;
                    let task_id: String = row.get(1)?;
                    Ok(ThreadTaskSubscription {
                        thread_id: codec::parse_id(&thread_id, "thread")?,
                        task_id: codec::parse_id(&task_id, "task")?,
                        kind: row.get(2)?,
                    })
                },
            )
        })
        .await
    }

    /// Every thread a task is subscribed to.
    pub async fn list_task_subscriptions(
        &self,
        task_id: TaskId,
    ) -> Result<Vec<ThreadTaskSubscription>, StoreError> {
        self.with_read(|conn| {
            codec::query_vec(
                conn,
                "SELECT thread_id, task_id, kind FROM thread_task_subscriptions
                 WHERE task_id = ?1 ORDER BY created_at ASC, thread_id ASC",
                params![task_id.as_str()],
                |row| {
                    let thread_id: String = row.get(0)?;
                    let task_id: String = row.get(1)?;
                    Ok(ThreadTaskSubscription {
                        thread_id: codec::parse_id(&thread_id, "thread")?,
                        task_id: codec::parse_id(&task_id, "task")?,
                        kind: row.get(2)?,
                    })
                },
            )
        })
        .await
    }

    /// Active non-terminal tasks subscribed to one thread, with their kind.
    ///
    /// This is the direct-pass query; terminal tasks stay in the join table
    /// for history but never receive new events.
    pub async fn list_active_tasks_subscribed_to_thread(
        &self,
        thread_id: ThreadId,
        limit: usize,
    ) -> Result<Vec<SubscribedTask>, StoreError> {
        let limit = codec::sql_limit(limit);
        self.with_read(|conn| {
            codec::query_vec(
                conn,
                "SELECT t.*, s.kind FROM thread_task_subscriptions s
                 JOIN tasks t ON t.id = s.task_id
                 WHERE s.thread_id = ?1
                   AND t.state NOT IN ('done', 'failed', 'cancelled', 'rejected')
                 ORDER BY t.created_at ASC, t.id ASC
                 LIMIT ?2",
                params![thread_id.as_str(), limit],
                |row| {
                    Ok(SubscribedTask {
                        task: rows::task(row)?,
                        kind: row.get("kind")?,
                    })
                },
            )
        })
        .await
    }

    /// List workspace tasks guided by one skill version, newest first.
    ///
    /// `skill_id` is lineage only; callers that need a workspace check pass the
    /// skill fetched with [`Store::get_skill`]. The limit is clamped by
    /// [`codec::sql_limit`] as with the other task list methods.
    pub async fn list_tasks_by_skill(
        &self,
        skill_id: sbot_domain::SkillId,
        limit: usize,
    ) -> Result<Vec<Task>, StoreError> {
        let limit = codec::sql_limit(limit);
        self.with_read(|conn| {
            codec::query_vec(
                conn,
                &format!(
                    "SELECT {TASK_COLUMNS} FROM tasks
                     WHERE skill_id = ?1
                     ORDER BY created_at DESC, id DESC LIMIT ?2"
                ),
                params![skill_id.as_str(), limit],
                rows::task,
            )
        })
        .await
    }

    /// Apply a validated task state transition.
    pub async fn update_task_state(
        &self,
        id: TaskId,
        next: TaskState,
        reason: Option<&str>,
    ) -> Result<Task, StoreError> {
        self.with_write(|conn| {
            let task = fetch_task(conn, id)?;
            if !task.state.can_transition_to(&next) {
                return Err(StoreError::InvalidTransition {
                    from: format!("{:?}", task.state),
                    to: format!("{next:?}"),
                });
            }
            let ended_at = task
                .ended_at
                .or_else(|| next.is_terminal().then(codec::now_millis));
            conn.execute(
                "UPDATE tasks SET state = ?2, ended_at = ?3 WHERE id = ?1",
                params![
                    id.as_str(),
                    codec::wire(&next)?,
                    codec::opt_millis(ended_at),
                ],
            )?;
            append_event_tx(
                conn,
                task.workspace_id,
                EventKind::TaskStateChanged,
                id.as_str(),
                json!({
                    "task_id": id,
                    "from": task.state,
                    "to": next,
                    "reason": reason,
                }),
            )?;
            Ok(Task {
                state: next,
                ended_at,
                ..task
            })
        })
        .await
    }

    /// Rebind a task to another device without changing its lifecycle state.
    ///
    /// A `TaskStateChanged` event with `transition: "device_updated"` records
    /// the binding change. When the task is already bound to `device_id` the
    /// row is left untouched and no event is appended.
    pub async fn set_task_device(
        &self,
        id: TaskId,
        device_id: sbot_domain::DeviceId,
    ) -> Result<Task, StoreError> {
        self.with_write(|conn| {
            let task = fetch_task(conn, id)?;
            if task.device_id == Some(device_id) {
                return Ok(task);
            }
            conn.execute(
                "UPDATE tasks SET device_id = ?2 WHERE id = ?1",
                params![id.as_str(), device_id.as_str()],
            )?;
            append_event_tx(
                conn,
                task.workspace_id,
                EventKind::TaskStateChanged,
                id.as_str(),
                json!({
                    "task_id": id,
                    "transition": "device_updated",
                    "from_device_id": task.device_id,
                    "device_id": device_id,
                    "state": task.state,
                }),
            )?;
            Ok(Task {
                device_id: Some(device_id),
                ..task
            })
        })
        .await
    }

    /// Fetch a run by id.
    pub async fn get_run(&self, id: RunId) -> Result<Option<Run>, StoreError> {
        self.with_read(|conn| {
            codec::query_opt(
                conn,
                &format!("SELECT {RUN_COLUMNS} FROM runs WHERE id = ?1"),
                params![id.as_str()],
                rows::run,
            )
        })
        .await
    }

    /// List runs for a task in start order.
    pub async fn list_runs(&self, task_id: TaskId) -> Result<Vec<Run>, StoreError> {
        self.with_read(|conn| {
            codec::query_vec(
                conn,
                &format!(
                    "SELECT {RUN_COLUMNS} FROM runs
                     WHERE task_id = ?1 ORDER BY started_at ASC, id ASC"
                ),
                params![task_id.as_str()],
                rows::run,
            )
        })
        .await
    }

    /// Apply a validated run state transition.
    pub async fn update_run_state(
        &self,
        id: RunId,
        next: RunState,
        reason: Option<&str>,
    ) -> Result<Run, StoreError> {
        self.with_write(|conn| {
            let run = fetch_run(conn, id)?;
            if !run.state.can_transition_to(&next) {
                return Err(StoreError::InvalidTransition {
                    from: format!("{:?}", run.state),
                    to: format!("{next:?}"),
                });
            }
            let ended_at = run
                .ended_at
                .or_else(|| next.is_terminal().then(codec::now_millis));
            conn.execute(
                "UPDATE runs SET state = ?2, ended_at = ?3 WHERE id = ?1",
                params![
                    id.as_str(),
                    codec::wire(&next)?,
                    codec::opt_millis(ended_at),
                ],
            )?;
            let task = fetch_task(conn, run.task_id)?;
            append_event_tx(
                conn,
                task.workspace_id,
                EventKind::RunStateChanged,
                id.as_str(),
                json!({
                    "run_id": id,
                    "task_id": run.task_id,
                    "from": run.state,
                    "to": next,
                    "reason": reason,
                }),
            )?;
            Ok(Run {
                state: next,
                ended_at,
                ..run
            })
        })
        .await
    }

    /// Attach a report to a run and emit `task_reported`.
    pub async fn set_run_report(
        &self,
        run_id: RunId,
        report: TaskReport,
    ) -> Result<Run, StoreError> {
        self.with_write(|conn| {
            let run = fetch_run(conn, run_id)?;
            let report_json = codec::to_json(&report, "run.report")?;
            conn.execute(
                "UPDATE runs SET report_json = ?2 WHERE id = ?1",
                params![run_id.as_str(), report_json],
            )?;
            let task = fetch_task(conn, run.task_id)?;
            append_event_tx(
                conn,
                task.workspace_id,
                EventKind::TaskReported,
                run_id.as_str(),
                json!({
                    "run_id": run_id,
                    "task_id": run.task_id,
                    "report": report,
                }),
            )?;
            Ok(Run {
                report: Some(report),
                ..run
            })
        })
        .await
    }

    /// Insert an approval request and emit `approval_requested`.
    pub async fn create_approval(&self, approval: Approval) -> Result<Approval, StoreError> {
        let approval = Approval {
            requested_at: codec::truncate(approval.requested_at),
            expires_at: codec::truncate(approval.expires_at),
            decided_at: codec::opt_truncate(approval.decided_at),
            ..approval
        };
        self.with_write(|conn| {
            let action_json = codec::to_json(&approval.action, "approval.action")?;
            let decision_json = match &approval.decision {
                Some(decision) => Some(codec::to_json(decision, "approval.decision")?),
                None => None,
            };
            conn.execute(
                "INSERT INTO approvals
                     (id, workspace_id, task_id, run_id, action_json, risk, policy_rule_id,
                      state, requested_at, expires_at, decided_at, decided_by, delegation_id,
                      decision_json, second_confirmed)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
                params![
                    approval.id.as_str(),
                    approval.workspace_id.as_str(),
                    approval.task_id.as_str(),
                    approval.run_id.as_str(),
                    action_json,
                    codec::wire(&approval.risk)?,
                    &approval.policy_rule_id,
                    codec::wire(&approval.state)?,
                    codec::millis(approval.requested_at),
                    codec::millis(approval.expires_at),
                    codec::opt_millis(approval.decided_at),
                    &approval.decided_by,
                    &approval.delegation_id,
                    decision_json,
                    i64::from(approval.second_confirmed),
                ],
            )
            .map_err(|err| {
                codec::conflict(err, format!("approval already exists: {}", approval.id))
            })?;
            append_event_tx(
                conn,
                approval.workspace_id,
                EventKind::ApprovalRequested,
                approval.id.as_str(),
                codec::to_value(&approval, "approval")?,
            )?;
            Ok(approval)
        })
        .await
    }

    /// Fetch an approval by id.
    pub async fn get_approval(&self, id: ApprovalId) -> Result<Option<Approval>, StoreError> {
        self.with_read(|conn| {
            codec::query_opt(
                conn,
                &format!("SELECT {APPROVAL_COLUMNS} FROM approvals WHERE id = ?1"),
                params![id.as_str()],
                rows::approval,
            )
        })
        .await
    }

    /// List approvals in a workspace, newest request first.
    pub async fn list_approvals(
        &self,
        workspace_id: WorkspaceId,
        state: Option<ApprovalState>,
    ) -> Result<Vec<Approval>, StoreError> {
        self.with_read(|conn| match state {
            Some(state) => codec::query_vec(
                conn,
                &format!(
                    "SELECT {APPROVAL_COLUMNS} FROM approvals
                     WHERE workspace_id = ?1 AND state = ?2
                     ORDER BY requested_at DESC, id DESC"
                ),
                params![workspace_id.as_str(), codec::wire(&state)?],
                rows::approval,
            ),
            None => codec::query_vec(
                conn,
                &format!(
                    "SELECT {APPROVAL_COLUMNS} FROM approvals
                     WHERE workspace_id = ?1
                     ORDER BY requested_at DESC, id DESC"
                ),
                params![workspace_id.as_str()],
                rows::approval,
            ),
        })
        .await
    }

    /// List approvals for tasks owned by one bot, newest request first.
    pub async fn list_bot_approvals(
        &self,
        bot_id: BotId,
        state: Option<ApprovalState>,
        limit: usize,
    ) -> Result<Vec<Approval>, StoreError> {
        let limit = codec::sql_limit(limit);
        self.with_read(|conn| match state {
            Some(state) => codec::query_vec(
                conn,
                &format!(
                    "SELECT {APPROVAL_COLUMNS_QUALIFIED} FROM approvals a
                     JOIN tasks t ON t.id = a.task_id
                     WHERE t.bot_id = ?1 AND a.state = ?2
                     ORDER BY a.requested_at DESC, a.id DESC
                     LIMIT ?3"
                ),
                params![bot_id.as_str(), codec::wire(&state)?, limit],
                rows::approval,
            ),
            None => codec::query_vec(
                conn,
                &format!(
                    "SELECT {APPROVAL_COLUMNS_QUALIFIED} FROM approvals a
                     JOIN tasks t ON t.id = a.task_id
                     WHERE t.bot_id = ?1
                     ORDER BY a.requested_at DESC, a.id DESC
                     LIMIT ?2"
                ),
                params![bot_id.as_str(), limit],
                rows::approval,
            ),
        })
        .await
    }

    /// Record the delegation that authorizes a pending approval decision.
    ///
    /// Called before [`Store::decide_approval`]; the subsequent decision keeps
    /// `delegation_id` and overwrites `decided_by` with the same delegate.
    pub async fn set_approval_delegation(
        &self,
        id: ApprovalId,
        delegation_id: Option<&str>,
        decided_by: &str,
    ) -> Result<Approval, StoreError> {
        if decided_by.trim().is_empty() {
            return Err(StoreError::Validation(
                "decided_by must not be empty".to_owned(),
            ));
        }
        let delegation_id = delegation_id.map(str::to_owned);
        let decided_by = decided_by.trim().to_owned();
        self.with_write(move |conn| {
            let approval = fetch_approval(conn, id)?;
            if approval.state != ApprovalState::Pending {
                return Err(StoreError::Conflict(format!(
                    "approval {id} is no longer pending"
                )));
            }
            conn.execute(
                "UPDATE approvals SET delegation_id = ?2, decided_by = ?3 WHERE id = ?1",
                params![id.as_str(), &delegation_id, &decided_by],
            )?;
            let updated = Approval {
                delegation_id,
                decided_by: Some(decided_by),
                ..approval
            };
            append_event_tx(
                conn,
                updated.workspace_id,
                EventKind::AuditRecorded,
                id.as_str(),
                json!({
                    "change": "approval_delegation_set",
                    "approval_id": id,
                    "delegation_id": &updated.delegation_id,
                    "decided_by": &updated.decided_by,
                }),
            )?;
            Ok(updated)
        })
        .await
    }

    /// Decide a pending approval, then move the task according to
    /// [`ApprovalState::to_task_state`].
    pub async fn decide_approval(
        &self,
        id: ApprovalId,
        state: ApprovalState,
        decision: Option<ApprovalDecision>,
        decided_by: &str,
        second_confirmed: bool,
    ) -> Result<Approval, StoreError> {
        if decided_by.trim().is_empty() {
            return Err(StoreError::Validation(
                "decided_by must not be empty".to_owned(),
            ));
        }
        let decided_by = decided_by.to_owned();
        self.with_write(move |conn| {
            let approval = fetch_approval(conn, id)?;
            if !approval.state.can_transition_to(&state) {
                return Err(StoreError::InvalidTransition {
                    from: format!("{:?}", approval.state),
                    to: format!("{state:?}"),
                });
            }
            let decided_at = codec::now_millis();
            let decision_json = match &decision {
                Some(decision) => Some(codec::to_json(decision, "approval.decision")?),
                None => None,
            };
            conn.execute(
                "UPDATE approvals
                 SET state = ?2, decided_at = ?3, decided_by = ?4,
                     decision_json = ?5, second_confirmed = ?6
                 WHERE id = ?1",
                params![
                    id.as_str(),
                    codec::wire(&state)?,
                    codec::millis(decided_at),
                    &decided_by,
                    decision_json,
                    i64::from(second_confirmed),
                ],
            )?;

            let updated = Approval {
                state,
                decided_at: Some(decided_at),
                decided_by: Some(decided_by),
                decision,
                second_confirmed,
                ..approval.clone()
            };
            append_event_tx(
                conn,
                approval.workspace_id,
                EventKind::ApprovalDecided,
                id.as_str(),
                codec::to_value(&updated, "approval")?,
            )?;

            if let Some(task_next) = state.to_task_state() {
                let task = fetch_task(conn, approval.task_id)?;
                if task.state != task_next {
                    if !task.state.can_transition_to(&task_next) {
                        return Err(StoreError::InvalidTransition {
                            from: format!("{:?}", task.state),
                            to: format!("{task_next:?}"),
                        });
                    }
                    let ended_at = task
                        .ended_at
                        .or_else(|| task_next.is_terminal().then(codec::now_millis));
                    conn.execute(
                        "UPDATE tasks SET state = ?2, ended_at = ?3 WHERE id = ?1",
                        params![
                            task.id.as_str(),
                            codec::wire(&task_next)?,
                            codec::opt_millis(ended_at),
                        ],
                    )?;
                    append_event_tx(
                        conn,
                        task.workspace_id,
                        EventKind::TaskStateChanged,
                        task.id.as_str(),
                        json!({
                            "task_id": task.id,
                            "from": task.state,
                            "to": task_next,
                            "reason": format!("approval {id} decided {state:?}"),
                        }),
                    )?;
                }
            }
            Ok(updated)
        })
        .await
    }

    /// Insert an artifact and emit `artifact_created`.
    pub async fn create_artifact(&self, artifact: Artifact) -> Result<Artifact, StoreError> {
        let artifact = Artifact {
            created_at: codec::truncate(artifact.created_at),
            ..artifact
        };
        self.with_write(|conn| {
            let workspace_id: WorkspaceId = conn
                .query_row(
                    "SELECT workspace_id FROM tasks WHERE id = ?1",
                    params![artifact.task_id.as_str()],
                    |row| row.get::<_, String>(0),
                )
                .map(|raw| codec::parse_id(&raw, "workspace"))
                .map_err(|err| match err {
                    rusqlite::Error::QueryReturnedNoRows => StoreError::NotFound {
                        kind: "task",
                        id: artifact.task_id.to_string(),
                    },
                    other => StoreError::Sqlite(other),
                })??;
            let metadata_json = codec::to_json(&artifact.metadata, "artifact.metadata")?;
            conn.execute(
                "INSERT INTO artifacts (id, task_id, kind, uri, metadata_json, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    artifact.id.as_str(),
                    artifact.task_id.as_str(),
                    &artifact.kind,
                    &artifact.uri,
                    metadata_json,
                    codec::millis(artifact.created_at),
                ],
            )
            .map_err(|err| {
                codec::conflict(err, format!("artifact already exists: {}", artifact.id))
            })?;
            append_event_tx(
                conn,
                workspace_id,
                EventKind::ArtifactCreated,
                artifact.id.as_str(),
                codec::to_value(&artifact, "artifact")?,
            )?;
            Ok(artifact)
        })
        .await
    }

    /// List artifacts for a task in creation order.
    pub async fn list_artifacts(&self, task_id: TaskId) -> Result<Vec<Artifact>, StoreError> {
        self.with_read(|conn| {
            codec::query_vec(
                conn,
                &format!(
                    "SELECT {ARTIFACT_COLUMNS} FROM artifacts
                     WHERE task_id = ?1 ORDER BY created_at ASC, id ASC"
                ),
                params![task_id.as_str()],
                rows::artifact,
            )
        })
        .await
    }
}
