//! In-crate integration tests for the SQLite store.

use chrono::Duration;
use rusqlite::{Connection, params};
use sbot_domain::{
    ActionRequest, Approval, ApprovalDecision, ApprovalDelegation, ApprovalState, Artifact,
    AutonomyLevel, Bot, BotId, BotKind, Channel, ChannelKind, ContextPack, ContextPackId,
    ContextPackState, ContextSource, ContextSourceKind, DelegationId, DelegationScope,
    DelegationState, Device, DeviceStatus, EmailDraft, EmailDraftState, EventKind, Feedback,
    FeedbackId, FeedbackKind, FeedbackState, Mandate, MemberRole, MemberStatus, Memory, MemoryKind,
    MemoryScope, MemorySource, MemoryState, MemoryTier, Notification, NotificationCategory,
    NotificationState, OutboxEntry, OutboxState, Project, ProjectId, ProjectItem, ProjectItemKind,
    ProjectPolicy, ProjectStatus, Receipt, RiskLevel, Run, RunState, Sensitivity, Skill, SkillId,
    SkillPermissions, SkillState, SkillStep, Subscription, SubscriptionId, SubscriptionKind,
    SubscriptionState, Task, TaskReport, TaskState, Thread, Trigger, TriggerContent,
    TriggerDisposition, UndoState, Watch, WatchAction, WatchCondition, WatchFeedback, WatchHit,
    WatchHitId, WatchId, WatchOutcome, Workspace, WorkspaceId, WorkspaceMember,
};
use serde_json::json;

use crate::{OutboxCancelOutcome, Store, StoreError};

/// Fixture timestamps at the millisecond precision persisted by SQLite.
fn now_ms() -> chrono::DateTime<chrono::Utc> {
    sbot_domain::from_epoch_millis(sbot_domain::epoch_millis(sbot_domain::now()))
}

fn workspace() -> Workspace {
    Workspace {
        id: WorkspaceId::new(),
        name: "Test workspace".to_owned(),
        settings: json!({}),
        created_at: now_ms(),
    }
}

fn channel(workspace_id: WorkspaceId) -> Channel {
    Channel {
        id: sbot_domain::ChannelId::new(),
        workspace_id,
        kind: ChannelKind::Cli,
        config: json!({}),
        enabled: true,
        read_position: None,
        created_at: now_ms(),
    }
}

fn task(workspace_id: WorkspaceId, thread_id: Option<sbot_domain::ThreadId>) -> Task {
    Task {
        id: sbot_domain::TaskId::new(),
        workspace_id,
        thread_id,
        title: "Investigate incident".to_owned(),
        state: TaskState::Proposed,
        mandate: Mandate::for_task("investigate the incident", "user"),
        policy_version: 1,
        device_id: None,
        project_id: None,
        skill_id: None,
        bot_id: None,
        memory_mode: Default::default(),
        created_at: now_ms(),
        ended_at: None,
    }
}

fn project(workspace_id: WorkspaceId, name: &str) -> Project {
    Project {
        id: ProjectId::new(),
        workspace_id,
        name: name.to_owned(),
        goal: Some(format!("goal for {name}")),
        status: ProjectStatus::Active,
        policy: ProjectPolicy {
            autonomy: Some(AutonomyLevel::L3),
            risk_ceiling: Some(RiskLevel::R1),
            memory_scope: Some("project".to_owned()),
        },
        members: vec!["alice".to_owned(), "bob".to_owned()],
        created_by: "alice".to_owned(),
        created_at: now_ms(),
        updated_at: now_ms(),
    }
}

fn skill(workspace_id: WorkspaceId, skill_key: &str, version: u32, state: SkillState) -> Skill {
    Skill {
        id: SkillId::new(),
        skill_key: skill_key.to_owned(),
        workspace_id,
        project_id: None,
        name: "Release checklist".to_owned(),
        description: Some("Verified release steps".to_owned()),
        version,
        state,
        steps: vec![SkillStep {
            tool: "shell.exec".to_owned(),
            risk: Some(RiskLevel::R2),
            approved: Some(true),
            arguments: json!({"command": "cargo test"}),
            summary: "tool shell.exec".to_owned(),
        }],
        permissions: SkillPermissions {
            tools: vec!["shell.exec".to_owned()],
            max_risk: Some(RiskLevel::R2),
            requires_approval: true,
        },
        source_task_id: Some(sbot_domain::TaskId::new()),
        created_by: "extractor".to_owned(),
        created_at: now_ms(),
        updated_at: now_ms(),
    }
}

fn run(task_id: sbot_domain::TaskId) -> Run {
    Run {
        id: sbot_domain::RunId::new(),
        task_id,
        state: RunState::Starting,
        model: Some("test-model".to_owned()),
        started_at: now_ms(),
        ended_at: None,
        report: None,
    }
}

fn approval(
    workspace_id: WorkspaceId,
    task_id: sbot_domain::TaskId,
    run_id: sbot_domain::RunId,
) -> Approval {
    let id = sbot_domain::ApprovalId::new();
    Approval {
        id,
        workspace_id,
        task_id,
        run_id,
        action: ActionRequest {
            tool: "shell".to_owned(),
            arguments: json!({"cmd": "ls"}),
            summary: "list files".to_owned(),
            impact: "read-only".to_owned(),
            preview: None,
            reversible: true,
            compensator: None,
            idempotency_key: format!("approval-{id}"),
        },
        risk: RiskLevel::R2,
        policy_rule_id: Some("default".to_owned()),
        state: ApprovalState::Pending,
        requested_at: now_ms(),
        expires_at: now_ms() + Duration::minutes(5),
        decided_at: None,
        decided_by: None,
        delegation_id: None,
        decision: None,
        second_confirmed: false,
    }
}

fn memory(
    workspace_id: WorkspaceId,
    title: &str,
    content: &str,
    state: MemoryState,
    tier: MemoryTier,
) -> Memory {
    Memory {
        id: sbot_domain::MemoryId::new(),
        workspace_id,
        project_id: None,
        scope: MemoryScope::Workspace,
        scope_id: workspace_id.as_str(),
        tier,
        kind: MemoryKind::Fact,
        title: title.to_owned(),
        content: content.to_owned(),
        source: MemorySource::User,
        source_ref: Some("test".to_owned()),
        confidence: 0.9,
        sensitivity: Sensitivity::Internal,
        state,
        pinned: matches!(tier, MemoryTier::Core),
        superseded_by: None,
        valid_from: Some(now_ms()),
        valid_to: None,
        created_at: now_ms(),
        updated_at: now_ms(),
    }
}

fn notification(
    workspace_id: WorkspaceId,
    user_id: &str,
    category: NotificationCategory,
) -> Notification {
    Notification {
        id: sbot_domain::NotificationId::new(),
        workspace_id,
        user_id: user_id.to_owned(),
        category,
        priority: category.priority(),
        state: NotificationState::Queued,
        title: category.label().to_owned(),
        body: "body".to_owned(),
        why: "because".to_owned(),
        payload: json!({}),
        created_at: now_ms(),
        read_at: None,
        snoozed_until: None,
        batch_id: None,
    }
}

fn outbox(workspace_id: WorkspaceId, key: &str, entry_id: sbot_domain::OutboxId) -> OutboxEntry {
    OutboxEntry {
        id: entry_id,
        workspace_id,
        channel_id: None,
        idempotency_key: key.to_owned(),
        payload: json!({"text": "hello"}),
        state: OutboxState::Pending,
        attempts: 0,
        next_attempt_at: None,
        created_at: now_ms(),
    }
}

async fn seed(store: &Store) -> (Workspace, Channel, Thread) {
    let workspace = store.create_workspace(workspace()).await.unwrap();
    let channel = store.ensure_channel(channel(workspace.id)).await.unwrap();
    let thread = store
        .get_or_create_thread(channel.id, "external-1", Some("Test thread"))
        .await
        .unwrap();
    (workspace, channel, thread)
}

#[tokio::test]
async fn get_channel_and_thread_return_stored_rows_and_none() {
    let store = Store::open_in_memory().unwrap();
    let (_workspace, channel, thread) = seed(&store).await;

    assert_eq!(
        store.get_channel(channel.id).await.unwrap(),
        Some(channel.clone())
    );
    assert_eq!(
        store.get_thread(thread.id).await.unwrap(),
        Some(thread.clone())
    );
    assert!(
        store
            .get_channel(sbot_domain::ChannelId::new())
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .get_thread(sbot_domain::ThreadId::new())
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn thread_tasks_and_subscriptions_are_filtered_and_bounded() {
    let store = Store::open_in_memory().unwrap();
    let (workspace, channel, thread) = seed(&store).await;
    let other_thread = store
        .get_or_create_thread(channel.id, "external-2", None)
        .await
        .unwrap();

    let older = Task {
        thread_id: Some(thread.id),
        created_at: now_ms() - Duration::seconds(10),
        ..task(workspace.id, Some(thread.id))
    };
    let older_id = older.id;
    store
        .create_task_with_run(older, run(older_id))
        .await
        .unwrap();
    let newer = Task {
        thread_id: Some(thread.id),
        ..task(workspace.id, Some(thread.id))
    };
    let newer_id = newer.id;
    store
        .create_task_with_run(newer, run(newer_id))
        .await
        .unwrap();
    let elsewhere = Task {
        thread_id: Some(other_thread.id),
        ..task(workspace.id, Some(other_thread.id))
    };
    let elsewhere_id = elsewhere.id;
    store
        .create_task_with_run(elsewhere, run(elsewhere_id))
        .await
        .unwrap();

    // Newest first, only rows attached to the requested thread.
    let tasks = store.list_tasks_for_thread(thread.id, 10).await.unwrap();
    assert_eq!(
        tasks.iter().map(|task| task.id).collect::<Vec<_>>(),
        vec![newer_id, older_id]
    );
    assert_eq!(
        store
            .list_tasks_for_thread(thread.id, 1)
            .await
            .unwrap()
            .len(),
        1
    );

    let mut older_subscription = subscription(
        workspace.id,
        Some(thread.id),
        SubscriptionKind::Thread,
        "thread/external-1",
    );
    older_subscription.created_at = now_ms() - Duration::days(1);
    older_subscription.updated_at = older_subscription.created_at;
    let older_subscription = store.create_subscription(older_subscription).await.unwrap();
    let newer_subscription = store
        .create_subscription(subscription(
            workspace.id,
            Some(thread.id),
            SubscriptionKind::Pr,
            "pr/1",
        ))
        .await
        .unwrap();
    let other_subscription = store
        .create_subscription(subscription(
            workspace.id,
            Some(other_thread.id),
            SubscriptionKind::Thread,
            "thread/external-2",
        ))
        .await
        .unwrap();

    let subscriptions = store
        .list_subscriptions_for_thread(thread.id, 10)
        .await
        .unwrap();
    assert_eq!(
        subscriptions
            .iter()
            .map(|subscription| subscription.id)
            .collect::<Vec<_>>(),
        vec![newer_subscription.id, older_subscription.id]
    );
    assert!(
        !subscriptions
            .iter()
            .any(|subscription| subscription.id == other_subscription.id)
    );
    assert_eq!(
        store
            .list_subscriptions_for_thread(thread.id, 1)
            .await
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn open_applies_migration_and_persists() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nested").join("sbot.db");
    let workspace = workspace();
    {
        let store = Store::open(&path).unwrap();
        assert!(store.list_workspaces().await.unwrap().is_empty());
        store.create_workspace(workspace.clone()).await.unwrap();

        let conn = Connection::open(&path).unwrap();
        for table in [
            "workspaces",
            "channels",
            "threads",
            "triggers",
            "trigger_threads",
            "tasks",
            "subscriptions",
            "thread_task_subscriptions",
            "runs",
            "approvals",
            "workspace_members",
            "approval_delegations",
            "artifacts",
            "memories",
            "devices",
            "outbox",
            "notifications",
            "receipts",
            "context_packs",
            "memory_versions",
            "feedback",
            "subscriptions",
            "watches",
            "watch_hits",
            "projects",
            "project_items",
            "events",
            "app_settings",
            "audit_log",
            "audit_anchors",
            "memories_fts",
        ] {
            let found: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE name = ?1",
                    [table],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(found, 1, "missing table {table}");
        }
        let journal_mode: String = conn
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .unwrap();
        assert_eq!(journal_mode, "wal");
        let immutable = conn
            .execute("UPDATE events SET kind = 'tampered'", [])
            .unwrap_err();
        assert!(immutable.to_string().contains("immutable"));
    }

    // Reopening runs the migration check again and sees persisted data.
    let store = Store::open(&path).unwrap();
    assert_eq!(
        store.get_workspace(workspace.id).await.unwrap().unwrap(),
        workspace
    );
}

#[test]
fn latest_schema_version_matches_migration_head() {
    assert_eq!(
        crate::MIGRATIONS.last().map(|(version, _)| *version),
        Some(crate::LATEST_SCHEMA_VERSION)
    );
}

#[tokio::test]
async fn migration_0006_adds_supersede_columns_to_existing_db() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy.db");
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (
                 version    INTEGER PRIMARY KEY,
                 applied_at INTEGER NOT NULL
             );",
        )
        .unwrap();
        for (version, sql) in [
            (1_i64, crate::MIGRATION_0001),
            (2, crate::MIGRATION_0002),
            (3, crate::MIGRATION_0003),
            (4, crate::MIGRATION_0004),
            (5, crate::MIGRATION_0005),
        ] {
            conn.execute_batch(sql).unwrap();
            conn.execute(
                "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, 0)",
                [version],
            )
            .unwrap();
        }
    }

    // Reopening applies migration 6 only.
    let store = Store::open(&path).unwrap();
    let conn = Connection::open(&path).unwrap();
    let mut columns = Vec::new();
    {
        let mut stmt = conn.prepare("PRAGMA table_info(memories)").unwrap();
        let rows = stmt.query_map([], |row| row.get::<_, String>(1)).unwrap();
        for name in rows {
            columns.push(name.unwrap());
        }
    }
    for expected in ["superseded_by", "valid_from", "valid_to"] {
        assert!(
            columns.iter().any(|name| name == expected),
            "missing column {expected}: {columns:?}"
        );
    }
    let version: i64 = conn
        .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert!(
        version >= 6,
        "expected at least migration 0006, got {version}"
    );
    drop(store);
}

#[tokio::test]
async fn migration_0010_adds_feedback_table_to_existing_db() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy-feedback.db");
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (
                 version    INTEGER PRIMARY KEY,
                 applied_at INTEGER NOT NULL
             );",
        )
        .unwrap();
        for (version, sql) in [
            (1_i64, crate::MIGRATION_0001),
            (2, crate::MIGRATION_0002),
            (3, crate::MIGRATION_0003),
            (4, crate::MIGRATION_0004),
            (5, crate::MIGRATION_0005),
            (6, crate::MIGRATION_0006),
            (7, crate::MIGRATION_0007),
            (8, crate::MIGRATION_0008),
            (9, crate::MIGRATION_0009),
        ] {
            conn.execute_batch(sql).unwrap();
            conn.execute(
                "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, 0)",
                [version],
            )
            .unwrap();
        }
    }

    // Reopening applies migration 10 and creates the feedback projection.
    let store = Store::open(&path).unwrap();
    let conn = Connection::open(&path).unwrap();
    let found: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE name = 'feedback'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(found, 1, "migration 0010 must create the feedback table");
    let version: i64 = conn
        .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert!(
        version >= 15,
        "expected migration head >= 15, got {version}"
    );
    drop(store);
}

#[tokio::test]
async fn migration_0011_renames_internal_bindings_and_adds_user_subscriptions() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy-subscriptions.db");
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (
                 version    INTEGER PRIMARY KEY,
                 applied_at INTEGER NOT NULL
             );",
        )
        .unwrap();
        for (version, sql) in [
            (1_i64, crate::MIGRATION_0001),
            (2, crate::MIGRATION_0002),
            (3, crate::MIGRATION_0003),
            (4, crate::MIGRATION_0004),
            (5, crate::MIGRATION_0005),
            (6, crate::MIGRATION_0006),
            (7, crate::MIGRATION_0007),
            (8, crate::MIGRATION_0008),
            (9, crate::MIGRATION_0009),
            (10, crate::MIGRATION_0010),
        ] {
            conn.execute_batch(sql).unwrap();
            conn.execute(
                "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, 0)",
                [version],
            )
            .unwrap();
        }
    }

    // Reopening applies migration 11: the old thread->task projection is kept
    // under its new name and the user subscription table is created.
    let store = Store::open(&path).unwrap();
    let conn = Connection::open(&path).unwrap();
    for table in ["thread_task_subscriptions", "subscriptions"] {
        let found: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE name = ?1",
                [table],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(found, 1, "migration 0011 must provide {table}");
    }
    let columns: Vec<String> = {
        let mut stmt = conn.prepare("PRAGMA table_info(subscriptions)").unwrap();
        let rows = stmt.query_map([], |row| row.get::<_, String>(1)).unwrap();
        rows.map(Result::unwrap).collect()
    };
    for expected in ["workspace_id", "target", "last_activity_at"] {
        assert!(
            columns.iter().any(|name| name == expected),
            "missing column {expected}: {columns:?}"
        );
    }
    let version: i64 = conn
        .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert!(
        version >= 15,
        "expected migration head >= 15, got {version}"
    );
    drop(store);
}

#[tokio::test]
async fn migration_0012_adds_watch_tables_to_existing_db() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy-watches.db");
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (
                 version    INTEGER PRIMARY KEY,
                 applied_at INTEGER NOT NULL
             );",
        )
        .unwrap();
        for (version, sql) in [
            (1_i64, crate::MIGRATION_0001),
            (2, crate::MIGRATION_0002),
            (3, crate::MIGRATION_0003),
            (4, crate::MIGRATION_0004),
            (5, crate::MIGRATION_0005),
            (6, crate::MIGRATION_0006),
            (7, crate::MIGRATION_0007),
            (8, crate::MIGRATION_0008),
            (9, crate::MIGRATION_0009),
            (10, crate::MIGRATION_0010),
            (11, crate::MIGRATION_0011),
        ] {
            conn.execute_batch(sql).unwrap();
            conn.execute(
                "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, 0)",
                [version],
            )
            .unwrap();
        }
    }

    // Reopening applies migration 12 and creates the watch projections.
    let store = Store::open(&path).unwrap();
    let conn = Connection::open(&path).unwrap();
    for table in ["watches", "watch_hits"] {
        let found: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE name = ?1",
                [table],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(found, 1, "migration 0012 must create {table}");
    }
    let columns: Vec<String> = {
        let mut stmt = conn.prepare("PRAGMA table_info(watch_hits)").unwrap();
        let rows = stmt.query_map([], |row| row.get::<_, String>(1)).unwrap();
        rows.map(Result::unwrap).collect()
    };
    for expected in ["watch_id", "trigger_id", "outcome", "payload_json"] {
        assert!(
            columns.iter().any(|name| name == expected),
            "missing column {expected}: {columns:?}"
        );
    }
    let version: i64 = conn
        .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert!(
        version >= 15,
        "expected migration head >= 15, got {version}"
    );
    drop(store);
}

#[tokio::test]
async fn migration_0013_adds_projects_and_task_project_id_to_existing_db() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy-projects.db");
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (
                 version    INTEGER PRIMARY KEY,
                 applied_at INTEGER NOT NULL
             );",
        )
        .unwrap();
        for (version, sql) in [
            (1_i64, crate::MIGRATION_0001),
            (2, crate::MIGRATION_0002),
            (3, crate::MIGRATION_0003),
            (4, crate::MIGRATION_0004),
            (5, crate::MIGRATION_0005),
            (6, crate::MIGRATION_0006),
            (7, crate::MIGRATION_0007),
            (8, crate::MIGRATION_0008),
            (9, crate::MIGRATION_0009),
            (10, crate::MIGRATION_0010),
            (11, crate::MIGRATION_0011),
            (12, crate::MIGRATION_0012),
        ] {
            conn.execute_batch(sql).unwrap();
            conn.execute(
                "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, 0)",
                [version],
            )
            .unwrap();
        }
    }

    // Reopening applies migration 13: project tables and tasks.project_id.
    let store = Store::open(&path).unwrap();
    let conn = Connection::open(&path).unwrap();
    for table in ["projects", "project_items"] {
        let found: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE name = ?1",
                [table],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(found, 1, "migration 0013 must create {table}");
    }
    let columns: Vec<String> = {
        let mut stmt = conn.prepare("PRAGMA table_info(tasks)").unwrap();
        let rows = stmt.query_map([], |row| row.get::<_, String>(1)).unwrap();
        rows.map(Result::unwrap).collect()
    };
    assert!(
        columns.iter().any(|name| name == "project_id"),
        "missing tasks.project_id: {columns:?}"
    );
    let columns: Vec<String> = {
        let mut stmt = conn.prepare("PRAGMA table_info(project_items)").unwrap();
        let rows = stmt.query_map([], |row| row.get::<_, String>(1)).unwrap();
        rows.map(Result::unwrap).collect()
    };
    for expected in ["project_id", "workspace_id", "kind", "item_id"] {
        assert!(
            columns.iter().any(|name| name == expected),
            "missing column {expected}: {columns:?}"
        );
    }
    let version: i64 = conn
        .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert!(
        version >= 15,
        "expected migration head >= 15, got {version}"
    );
    drop(store);
}

#[tokio::test]
async fn migration_0014_adds_skills_table_to_existing_db() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy-skills.db");
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (
                 version    INTEGER PRIMARY KEY,
                 applied_at INTEGER NOT NULL
             );",
        )
        .unwrap();
        for (version, sql) in [
            (1_i64, crate::MIGRATION_0001),
            (2, crate::MIGRATION_0002),
            (3, crate::MIGRATION_0003),
            (4, crate::MIGRATION_0004),
            (5, crate::MIGRATION_0005),
            (6, crate::MIGRATION_0006),
            (7, crate::MIGRATION_0007),
            (8, crate::MIGRATION_0008),
            (9, crate::MIGRATION_0009),
            (10, crate::MIGRATION_0010),
            (11, crate::MIGRATION_0011),
            (12, crate::MIGRATION_0012),
            (13, crate::MIGRATION_0013),
        ] {
            conn.execute_batch(sql).unwrap();
            conn.execute(
                "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, 0)",
                [version],
            )
            .unwrap();
        }
    }

    // Reopening applies migration 14 and creates the skill projection.
    let store = Store::open(&path).unwrap();
    let conn = Connection::open(&path).unwrap();
    let found: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE name = 'skills'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(found, 1, "migration 0014 must create the skills table");
    let columns: Vec<String> = {
        let mut stmt = conn.prepare("PRAGMA table_info(skills)").unwrap();
        let rows = stmt.query_map([], |row| row.get::<_, String>(1)).unwrap();
        rows.map(Result::unwrap).collect()
    };
    for expected in [
        "id",
        "skill_key",
        "workspace_id",
        "project_id",
        "version",
        "state",
        "steps_json",
        "permissions_json",
        "source_task_id",
    ] {
        assert!(
            columns.iter().any(|name| name == expected),
            "missing column {expected}: {columns:?}"
        );
    }
    let version: i64 = conn
        .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(version, crate::LATEST_SCHEMA_VERSION);
    drop(store);
}

#[tokio::test]
async fn migration_0015_adds_skill_id_to_existing_tasks() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy-skill-tasks.db");
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (
                 version    INTEGER PRIMARY KEY,
                 applied_at INTEGER NOT NULL
             );",
        )
        .unwrap();
        for (version, sql) in [
            (1_i64, crate::MIGRATION_0001),
            (2, crate::MIGRATION_0002),
            (3, crate::MIGRATION_0003),
            (4, crate::MIGRATION_0004),
            (5, crate::MIGRATION_0005),
            (6, crate::MIGRATION_0006),
            (7, crate::MIGRATION_0007),
            (8, crate::MIGRATION_0008),
            (9, crate::MIGRATION_0009),
            (10, crate::MIGRATION_0010),
            (11, crate::MIGRATION_0011),
            (12, crate::MIGRATION_0012),
            (13, crate::MIGRATION_0013),
            (14, crate::MIGRATION_0014),
        ] {
            conn.execute_batch(sql).unwrap();
            conn.execute(
                "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, 0)",
                [version],
            )
            .unwrap();
        }
    }

    // Reopening applies migration 15: tasks gain a nullable skill reference
    // and the lookup index for skill lineage/reuse queries.
    let store = Store::open(&path).unwrap();
    let conn = Connection::open(&path).unwrap();
    let columns: Vec<String> = {
        let mut stmt = conn.prepare("PRAGMA table_info(tasks)").unwrap();
        let rows = stmt.query_map([], |row| row.get::<_, String>(1)).unwrap();
        rows.map(Result::unwrap).collect()
    };
    assert!(
        columns.iter().any(|name| name == "skill_id"),
        "migration 0015 must add tasks.skill_id: {columns:?}"
    );
    let index: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = 'idx_tasks_skill'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(index, 1, "migration 0015 must create idx_tasks_skill");
    let version: i64 = conn
        .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(version, crate::LATEST_SCHEMA_VERSION);
    drop(store);
}

#[tokio::test]
async fn migration_0016_adds_device_quota_columns_with_defaults() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy-device-quotas.db");
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (
                 version    INTEGER PRIMARY KEY,
                 applied_at INTEGER NOT NULL
             );",
        )
        .unwrap();
        for (version, sql) in [
            (1_i64, crate::MIGRATION_0001),
            (2, crate::MIGRATION_0002),
            (3, crate::MIGRATION_0003),
            (4, crate::MIGRATION_0004),
            (5, crate::MIGRATION_0005),
            (6, crate::MIGRATION_0006),
            (7, crate::MIGRATION_0007),
            (8, crate::MIGRATION_0008),
            (9, crate::MIGRATION_0009),
            (10, crate::MIGRATION_0010),
            (11, crate::MIGRATION_0011),
            (12, crate::MIGRATION_0012),
            (13, crate::MIGRATION_0013),
            (14, crate::MIGRATION_0014),
            (15, crate::MIGRATION_0015),
        ] {
            conn.execute_batch(sql).unwrap();
            conn.execute(
                "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, 0)",
                [version],
            )
            .unwrap();
        }
        // Pre-existing devices gain the default quota: one concurrent task
        // and an unlimited daily quota.
        conn.execute(
            "INSERT INTO workspaces (id, name, settings_json, created_at)
             VALUES ('ws_legacy', 'legacy', '{}', 0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO devices
                 (id, workspace_id, name, platform, public_key, capabilities_json,
                  status, last_seen_at)
             VALUES ('dev_legacy', 'ws_legacy', 'legacy', 'linux', '', '[]', 'online', NULL)",
            [],
        )
        .unwrap();
    }

    let store = Store::open(&path).unwrap();
    let conn = Connection::open(&path).unwrap();
    let columns: Vec<String> = {
        let mut stmt = conn.prepare("PRAGMA table_info(devices)").unwrap();
        let rows = stmt.query_map([], |row| row.get::<_, String>(1)).unwrap();
        rows.map(Result::unwrap).collect()
    };
    for expected in ["max_concurrent_tasks", "max_daily_tasks"] {
        assert!(
            columns.iter().any(|name| name == expected),
            "migration 0016 must add devices.{expected}: {columns:?}"
        );
    }
    let (concurrent, daily): (i64, i64) = conn
        .query_row(
            "SELECT max_concurrent_tasks, max_daily_tasks FROM devices WHERE id = 'dev_legacy'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(concurrent, 1);
    assert_eq!(daily, 0);
    let version: i64 = conn
        .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(version, crate::LATEST_SCHEMA_VERSION);
    drop(store);
}

#[tokio::test]
async fn migration_0017_adds_watch_suppression_defaults() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy-watch-suppression.db");
    let workspace_id = WorkspaceId::new();
    let channel_id = sbot_domain::ChannelId::new();
    let thread_id = sbot_domain::ThreadId::new();
    let watch_id = WatchId::new();
    let trigger_id = sbot_domain::TriggerId::new();
    let hit_id = WatchHitId::new();
    let timestamp = sbot_domain::epoch_millis(now_ms());
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (
                 version    INTEGER PRIMARY KEY,
                 applied_at INTEGER NOT NULL
             );",
        )
        .unwrap();
        for (version, sql) in [
            (1_i64, crate::MIGRATION_0001),
            (2, crate::MIGRATION_0002),
            (3, crate::MIGRATION_0003),
            (4, crate::MIGRATION_0004),
            (5, crate::MIGRATION_0005),
            (6, crate::MIGRATION_0006),
            (7, crate::MIGRATION_0007),
            (8, crate::MIGRATION_0008),
            (9, crate::MIGRATION_0009),
            (10, crate::MIGRATION_0010),
            (11, crate::MIGRATION_0011),
            (12, crate::MIGRATION_0012),
            (13, crate::MIGRATION_0013),
            (14, crate::MIGRATION_0014),
            (15, crate::MIGRATION_0015),
            (16, crate::MIGRATION_0016),
        ] {
            conn.execute_batch(sql).unwrap();
            conn.execute(
                "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, 0)",
                [version],
            )
            .unwrap();
        }
        // A pre-0017 watch and hit must gain the new defaults: unlimited
        // hourly cap and unrated feedback.
        conn.execute(
            "INSERT INTO workspaces (id, name, settings_json, created_at)
             VALUES (?1, 'legacy', '{}', ?2)",
            params![workspace_id.as_str(), timestamp],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO channels (id, workspace_id, kind, config_json, enabled, created_at)
             VALUES (?1, ?2, 'cli', '{}', 1, ?3)",
            params![channel_id.as_str(), workspace_id.as_str(), timestamp],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO threads (id, workspace_id, channel_id, external_id, title, state, created_at)
             VALUES (?1, ?2, ?3, 'legacy-thread', NULL, 'open', ?4)",
            params![
                thread_id.as_str(),
                workspace_id.as_str(),
                channel_id.as_str(),
                timestamp
            ],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO triggers
                 (id, workspace_id, channel_id, thread_id, external_id, actor, content_json,
                  disposition, received_at)
             VALUES (?1, ?2, ?3, ?4, 'legacy-trigger', 'alice', '{}', 'accepted', ?5)",
            params![
                trigger_id.as_str(),
                workspace_id.as_str(),
                channel_id.as_str(),
                thread_id.as_str(),
                timestamp
            ],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO watches
                 (id, workspace_id, name, enabled, condition_json, action, cooldown_secs,
                  created_by, created_at, updated_at)
             VALUES (?1, ?2, 'legacy watch', 1, '{}', 'notify', 0, 'operator', ?3, ?3)",
            params![watch_id.as_str(), workspace_id.as_str(), timestamp],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO watch_hits
                 (id, watch_id, workspace_id, trigger_id, matched_at, action, outcome,
                  task_id, payload_json)
             VALUES (?1, ?2, ?3, ?4, ?5, 'notify', 'notified', NULL, '{}')",
            params![
                hit_id.as_str(),
                watch_id.as_str(),
                workspace_id.as_str(),
                trigger_id.as_str(),
                timestamp
            ],
        )
        .unwrap();
    }

    let store = Store::open(&path).unwrap();
    let watch = store.get_watch(watch_id).await.unwrap().unwrap();
    assert_eq!(
        watch.max_hits_per_hour, 0,
        "existing watches must default to an unlimited hourly cap"
    );
    let hits = store.list_watch_hits(workspace_id, None, 10).await.unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].feedback, None);
    let conn = Connection::open(&path).unwrap();
    let version: i64 = conn
        .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(version, crate::LATEST_SCHEMA_VERSION);
    drop(store);
}

#[tokio::test]
async fn event_seq_is_workspace_monotonic_and_ordered() {
    let store = Store::open_in_memory().unwrap();
    let (ws, channel, _thread) = seed(&store).await;
    assert_eq!(store.latest_seq(ws.id).await.unwrap(), 3);

    let events = store.events_since(ws.id, 0, 100).await.unwrap();
    assert_eq!(
        events.iter().map(|event| event.seq).collect::<Vec<_>>(),
        vec![1, 2, 3]
    );
    assert_eq!(events[0].kind, EventKind::WorkspaceCreated);
    assert_eq!(events[1].kind, EventKind::ChannelCreated);
    assert_eq!(events[2].kind, EventKind::ThreadCreated);

    let page = store.events_since(ws.id, 1, 1).await.unwrap();
    assert_eq!(page.len(), 1);
    assert_eq!(page[0].seq, 2);
    assert!(store.events_since(ws.id, 3, 100).await.unwrap().is_empty());

    let custom = store
        .append_event(
            ws.id,
            EventKind::WatchdogAlert,
            "watchdog",
            json!({"message": "stale run"}),
        )
        .await
        .unwrap();
    assert_eq!(custom.seq, 4);
    assert_eq!(store.latest_seq(ws.id).await.unwrap(), 4);

    // A second workspace starts its own sequence at 1.
    let other = store
        .create_workspace(crate::tests::workspace())
        .await
        .unwrap();
    assert_eq!(store.latest_seq(other.id).await.unwrap(), 1);
    let _ = channel;
}

#[tokio::test]
async fn aggregate_event_query_matches_ids_and_payload_references() {
    let store = Store::open_in_memory().unwrap();
    let (workspace, _channel, _thread) = seed(&store).await;

    let task_event = store
        .append_event(
            workspace.id,
            EventKind::TaskStateChanged,
            "task_a",
            json!({"task_id": "task_a", "from": "running", "to": "done"}),
        )
        .await
        .unwrap();
    let tool_event = store
        .append_event(
            workspace.id,
            EventKind::ToolCallStarted,
            "call_1",
            json!({"task_id": "task_a", "run_id": "run_a", "tool": "fs.list"}),
        )
        .await
        .unwrap();
    let run_event = store
        .append_event(
            workspace.id,
            EventKind::RunStateChanged,
            "run_a",
            json!({"task_id": "task_a", "run_id": "run_a", "to": "completed"}),
        )
        .await
        .unwrap();
    let unrelated = store
        .append_event(
            workspace.id,
            EventKind::WatchdogAlert,
            "watchdog",
            json!({"message": "stale run"}),
        )
        .await
        .unwrap();

    let ids = vec!["task_a".to_owned(), "run_a".to_owned(), "task_a".to_owned()];
    let events = store
        .list_aggregate_events(workspace.id, &ids, 100)
        .await
        .unwrap();
    assert_eq!(
        events.iter().map(|event| event.seq).collect::<Vec<_>>(),
        vec![task_event.seq, tool_event.seq, run_event.seq],
        "events are ascending and duplicate ids are ignored"
    );
    assert!(events.iter().all(|event| event.seq != unrelated.seq));

    let bounded = store
        .list_aggregate_events(workspace.id, &ids, 2)
        .await
        .unwrap();
    assert_eq!(bounded.len(), 2);

    assert!(
        store
            .list_aggregate_events(workspace.id, &[], 100)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .list_aggregate_events(workspace.id, &["missing".to_owned()], 100)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .list_aggregate_events(workspace.id, &ids, 0)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn task_and_run_transitions_are_validated() {
    let store = Store::open_in_memory().unwrap();
    let (workspace, _channel, thread) = seed(&store).await;
    let task = task(workspace.id, Some(thread.id));
    let run = run(task.id);
    let (task, run) = store
        .create_task_with_run(task.clone(), run.clone())
        .await
        .unwrap();

    let running = store
        .update_task_state(task.id, TaskState::Running, Some("started"))
        .await
        .unwrap();
    assert_eq!(running.state, TaskState::Running);
    assert!(running.ended_at.is_none());

    let done = store
        .update_task_state(task.id, TaskState::Done, None)
        .await
        .unwrap();
    assert_eq!(done.state, TaskState::Done);
    assert!(done.ended_at.is_some());

    let err = store
        .update_task_state(task.id, TaskState::Running, None)
        .await
        .unwrap_err();
    assert!(matches!(err, StoreError::InvalidTransition { .. }));

    let running = store
        .update_run_state(run.id, RunState::Running, None)
        .await
        .unwrap();
    assert_eq!(running.state, RunState::Running);
    let completed = store
        .update_run_state(run.id, RunState::Completed, Some("finished"))
        .await
        .unwrap();
    assert!(completed.ended_at.is_some());
    let err = store
        .update_run_state(run.id, RunState::Running, None)
        .await
        .unwrap_err();
    assert!(matches!(err, StoreError::InvalidTransition { .. }));

    let report = TaskReport {
        summary: "all good".to_owned(),
        artifacts: Vec::new(),
        cost_micros: 10,
        duration_ms: 20,
        citations: Vec::new(),
    };
    let reported = store.set_run_report(run.id, report.clone()).await.unwrap();
    assert_eq!(reported.report, Some(report));
    assert_eq!(
        store.get_task(task.id).await.unwrap().unwrap().state,
        TaskState::Done
    );
    assert_eq!(
        store
            .list_tasks(workspace.id, Some(TaskState::Done), 10)
            .await
            .unwrap()
            .len(),
        1
    );
    assert_eq!(store.list_runs(task.id).await.unwrap().len(), 1);
}

#[tokio::test]
async fn set_task_device_preserves_state_and_emits_binding_event() {
    let store = Store::open_in_memory().unwrap();
    let (workspace, _channel, thread) = seed(&store).await;
    let task = task(workspace.id, Some(thread.id));
    let run = run(task.id);
    let (task, _run) = store.create_task_with_run(task, run).await.unwrap();
    store
        .update_task_state(task.id, TaskState::Running, None)
        .await
        .unwrap();
    let device = Device {
        id: sbot_domain::DeviceId::new(),
        workspace_id: workspace.id,
        name: "target".to_owned(),
        platform: "linux".to_owned(),
        public_key: "pk".to_owned(),
        capabilities: Vec::new(),
        status: DeviceStatus::Online,
        last_seen_at: Some(now_ms()),
        max_concurrent_tasks: 1,
        max_daily_tasks: 0,
    };
    store.register_device(device.clone()).await.unwrap();
    let device_id = device.id;

    let bound = store.set_task_device(task.id, device_id).await.unwrap();
    assert_eq!(bound.device_id, Some(device_id));
    assert_eq!(
        bound.state,
        TaskState::Running,
        "device rebinding must preserve the task state"
    );
    let stored = store.get_task(task.id).await.unwrap().expect("task");
    assert_eq!(stored.device_id, Some(device_id));
    assert_eq!(stored.state, TaskState::Running);

    let events = store.events_since(workspace.id, 0, 100).await.unwrap();
    let event = events
        .iter()
        .rev()
        .find(|event| {
            event.kind == EventKind::TaskStateChanged
                && event.aggregate_id == task.id.as_str()
                && event.payload["transition"] == "device_updated"
        })
        .expect("device update event");
    assert_eq!(event.payload["device_id"], device_id.to_string());
    assert_eq!(event.payload["state"], "running");

    // Re-binding to the same device is a no-op and does not append a second
    // event.
    let before = events.len();
    let unchanged = store.set_task_device(task.id, device_id).await.unwrap();
    assert_eq!(unchanged.device_id, Some(device_id));
    assert_eq!(
        store
            .events_since(workspace.id, 0, 100)
            .await
            .unwrap()
            .len(),
        before
    );

    let err = store
        .set_task_device(sbot_domain::TaskId::new(), sbot_domain::DeviceId::new())
        .await
        .unwrap_err();
    assert!(matches!(err, StoreError::NotFound { kind: "task", .. }));
}

#[tokio::test]
async fn bot_approvals_join_tasks_and_filter_by_state() {
    let store = Store::open_in_memory().unwrap();
    let (workspace, _channel, thread) = seed(&store).await;
    let bot = store
        .create_bot(Bot {
            id: BotId::new(),
            workspace_id: workspace.id,
            name: "Approvals".to_owned(),
            instructions: String::new(),
            model: None,
            worker_model: None,
            reasoning_effort: None,
            approval_mode: Default::default(),
            is_default: true,
            kind: BotKind::User,
            created_at: now_ms(),
            updated_at: now_ms(),
        })
        .await
        .unwrap();

    let mut owned = task(workspace.id, Some(thread.id));
    owned.bot_id = Some(bot.id);
    let owned_run = run(owned.id);
    let (owned, owned_run) = store.create_task_with_run(owned, owned_run).await.unwrap();
    store
        .update_task_state(owned.id, TaskState::Running, None)
        .await
        .unwrap();
    store
        .update_task_state(owned.id, TaskState::WaitingApproval, None)
        .await
        .unwrap();
    store
        .create_approval(approval(workspace.id, owned.id, owned_run.id))
        .await
        .unwrap();

    let other = task(workspace.id, None);
    let other_run = run(other.id);
    let (other, other_run) = store.create_task_with_run(other, other_run).await.unwrap();
    store
        .update_task_state(other.id, TaskState::Running, None)
        .await
        .unwrap();
    store
        .update_task_state(other.id, TaskState::WaitingApproval, None)
        .await
        .unwrap();
    store
        .create_approval(approval(workspace.id, other.id, other_run.id))
        .await
        .unwrap();

    let pending = store
        .list_bot_approvals(bot.id, Some(ApprovalState::Pending), 10)
        .await
        .unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].task_id, owned.id);

    let all = store.list_bot_approvals(bot.id, None, 10).await.unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].task_id, owned.id);

    let empty = store
        .list_bot_approvals(bot.id, Some(ApprovalState::Approved), 10)
        .await
        .unwrap();
    assert!(empty.is_empty());
}

#[tokio::test]
async fn rejected_approval_moves_task_to_waiting_input() {
    let store = Store::open_in_memory().unwrap();
    let (workspace, _channel, thread) = seed(&store).await;
    let task = task(workspace.id, Some(thread.id));
    let run = run(task.id);
    let (task, run) = store.create_task_with_run(task, run).await.unwrap();
    store
        .update_task_state(task.id, TaskState::Running, None)
        .await
        .unwrap();
    store
        .update_task_state(task.id, TaskState::WaitingApproval, None)
        .await
        .unwrap();

    let approval = store
        .create_approval(approval(workspace.id, task.id, run.id))
        .await
        .unwrap();
    assert_eq!(
        store
            .list_approvals(workspace.id, Some(ApprovalState::Pending))
            .await
            .unwrap()
            .len(),
        1
    );

    let decided = store
        .decide_approval(
            approval.id,
            ApprovalState::Rejected,
            Some(ApprovalDecision::Reject {
                reason: Some("not now".to_owned()),
            }),
            "user-1",
            false,
        )
        .await
        .unwrap();
    assert_eq!(decided.state, ApprovalState::Rejected);
    assert_eq!(decided.decided_by.as_deref(), Some("user-1"));
    assert!(decided.decided_at.is_some());

    let task = store.get_task(task.id).await.unwrap().unwrap();
    assert_eq!(task.state, TaskState::WaitingInput);
    assert!(task.ended_at.is_none());

    let err = store
        .decide_approval(
            approval.id,
            ApprovalState::Approved,
            Some(ApprovalDecision::Approve),
            "user-1",
            false,
        )
        .await
        .unwrap_err();
    assert!(matches!(err, StoreError::InvalidTransition { .. }));
}

#[tokio::test]
async fn trigger_insert_is_idempotent_on_external_id() {
    let store = Store::open_in_memory().unwrap();
    let (workspace, channel, thread) = seed(&store).await;
    let first = Trigger {
        id: sbot_domain::TriggerId::new(),
        workspace_id: workspace.id,
        channel_id: channel.id,
        thread_id: thread.id,
        external_id: Some("msg-1".to_owned()),
        actor: Some("alice".to_owned()),
        content: TriggerContent::text("hello"),
        disposition: TriggerDisposition::Accepted,
        received_at: now_ms(),
    };
    let (stored, inserted) = store.insert_trigger(first.clone()).await.unwrap();
    assert!(inserted);
    assert_eq!(stored.id, first.id);

    let mut duplicate = first.clone();
    duplicate.id = sbot_domain::TriggerId::new();
    duplicate.content = TriggerContent::text("hello again");
    let (stored, inserted) = store.insert_trigger(duplicate).await.unwrap();
    assert!(!inserted);
    assert_eq!(stored.id, first.id);
    assert_eq!(stored.content.text, "hello");
    assert_eq!(store.list_triggers(thread.id).await.unwrap().len(), 1);
    assert_eq!(store.find_trigger(first.id).await.unwrap().unwrap(), first);
}

#[tokio::test]
async fn list_recent_triggers_returns_the_tail_in_receive_order() {
    let store = Store::open_in_memory().unwrap();
    let (workspace, channel, thread) = seed(&store).await;
    let mut ids = Vec::new();
    for index in 0..3 {
        let trigger = Trigger {
            id: sbot_domain::TriggerId::new(),
            workspace_id: workspace.id,
            channel_id: channel.id,
            thread_id: thread.id,
            external_id: Some(format!("msg-{index}")),
            actor: Some("alice".to_owned()),
            content: TriggerContent::text(format!("message {index}")),
            disposition: TriggerDisposition::Accepted,
            received_at: now_ms() + Duration::seconds(index),
        };
        ids.push(trigger.id);
        store.insert_trigger(trigger).await.unwrap();
    }

    let recent = store.list_recent_triggers(thread.id, 2).await.unwrap();
    assert_eq!(
        recent.iter().map(|trigger| trigger.id).collect::<Vec<_>>(),
        vec![ids[1], ids[2]]
    );
    assert_eq!(
        store
            .list_recent_triggers(thread.id, 10)
            .await
            .unwrap()
            .len(),
        3
    );
}

async fn outbox_state(store: &Store, id: sbot_domain::OutboxId) -> String {
    store
        .with_read(|conn| {
            conn.query_row(
                "SELECT state FROM outbox WHERE id = ?1",
                params![id.as_str()],
                |row| row.get(0),
            )
            .map_err(StoreError::from)
        })
        .await
        .unwrap()
}

#[tokio::test]
async fn outbox_is_idempotent_and_tracks_attempts() {
    let store = Store::open_in_memory().unwrap();
    let (workspace, _channel, _thread) = seed(&store).await;
    let first_id = sbot_domain::OutboxId::new();
    let (entry, inserted) = store
        .enqueue_outbox(outbox(workspace.id, "delivery-1", first_id))
        .await
        .unwrap();
    assert!(inserted);
    assert_eq!(entry.id, first_id);

    let duplicate = outbox(workspace.id, "delivery-1", sbot_domain::OutboxId::new());
    let (entry, inserted) = store.enqueue_outbox(duplicate).await.unwrap();
    assert!(!inserted);
    assert_eq!(entry.id, first_id);
    assert_eq!(
        store
            .list_pending_outbox(workspace.id, 10)
            .await
            .unwrap()
            .len(),
        1
    );

    let sent = store.mark_outbox_sent(first_id).await.unwrap();
    assert_eq!(sent.state, OutboxState::Sent);
    assert!(
        store
            .list_pending_outbox(workspace.id, 10)
            .await
            .unwrap()
            .is_empty()
    );

    let failing_id = sbot_domain::OutboxId::new();
    store
        .enqueue_outbox(outbox(workspace.id, "delivery-2", failing_id))
        .await
        .unwrap();
    let failed = store.mark_outbox_failed(failing_id).await.unwrap();
    assert_eq!(failed.state, OutboxState::Failed);
    assert_eq!(failed.attempts, 1);
}

#[tokio::test]
async fn outbox_claim_transitions_pending_to_sending_once() {
    let store = Store::open_in_memory().unwrap();
    let (workspace, _channel, _thread) = seed(&store).await;
    let id = sbot_domain::OutboxId::new();
    store
        .enqueue_outbox(outbox(workspace.id, "claim-1", id))
        .await
        .unwrap();

    assert!(store.claim_outbox(id).await.unwrap());
    assert_eq!(outbox_state(&store, id).await, "sending");
    assert!(!store.claim_outbox(id).await.unwrap());
    assert!(
        store
            .list_pending_outbox(workspace.id, 10)
            .await
            .unwrap()
            .is_empty()
    );

    let missing = sbot_domain::OutboxId::new();
    assert!(!store.claim_outbox(missing).await.unwrap());
}

#[tokio::test]
async fn outbox_retry_reschedules_and_emits_queued_event() {
    let store = Store::open_in_memory().unwrap();
    let (workspace, _channel, _thread) = seed(&store).await;
    let id = sbot_domain::OutboxId::new();
    store
        .enqueue_outbox(outbox(workspace.id, "retry-1", id))
        .await
        .unwrap();
    assert!(store.claim_outbox(id).await.unwrap());

    let next = now_ms() + Duration::seconds(30);
    let updated = store
        .mark_outbox_retry(id, next, "adapter unavailable")
        .await
        .unwrap();
    assert_eq!(updated.state, OutboxState::Pending);
    assert_eq!(updated.attempts, 1);
    assert_eq!(updated.next_attempt_at, Some(next));
    assert_eq!(outbox_state(&store, id).await, "pending");
    assert!(
        store
            .list_pending_outbox(workspace.id, 10)
            .await
            .unwrap()
            .is_empty(),
        "future next_attempt_at must not be listed as ready"
    );

    let events = store.events_since(workspace.id, 0, 100).await.unwrap();
    let retry = events
        .iter()
        .rev()
        .find(|event| event.kind == EventKind::OutboxQueued)
        .expect("retry event");
    assert_eq!(retry.aggregate_id, id.as_str());
    assert_eq!(retry.payload["transition"], "retry");
    assert_eq!(retry.payload["reason"], "adapter unavailable");

    // A retry scheduled in the past is immediately visible again.
    assert!(store.claim_outbox(id).await.unwrap());
    let due = store
        .mark_outbox_retry(id, now_ms() - Duration::seconds(1), "retry now")
        .await
        .unwrap();
    assert_eq!(due.attempts, 2);
    assert_eq!(
        store
            .list_pending_outbox(workspace.id, 10)
            .await
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn outbox_dead_letter_is_terminal_and_emits_event() {
    let store = Store::open_in_memory().unwrap();
    let (workspace, _channel, _thread) = seed(&store).await;
    let id = sbot_domain::OutboxId::new();
    store
        .enqueue_outbox(outbox(workspace.id, "dead-1", id))
        .await
        .unwrap();
    assert!(store.claim_outbox(id).await.unwrap());

    let dead = store
        .mark_outbox_dead_lettered(id, "unknown adapter")
        .await
        .unwrap();
    assert_eq!(dead.state, OutboxState::DeadLettered);
    assert_eq!(dead.attempts, 1);
    assert_eq!(dead.next_attempt_at, None);
    assert_eq!(outbox_state(&store, id).await, "dead_lettered");
    assert!(!store.claim_outbox(id).await.unwrap());
    assert!(
        store
            .list_pending_outbox(workspace.id, 10)
            .await
            .unwrap()
            .is_empty()
    );

    let events = store.events_since(workspace.id, 0, 100).await.unwrap();
    let dead_event = events
        .iter()
        .rev()
        .find(|event| event.kind == EventKind::OutboxDeadLettered)
        .expect("dead-letter event");
    assert_eq!(dead_event.aggregate_id, id.as_str());
    assert_eq!(dead_event.payload["transition"], "dead_lettered");
    assert_eq!(dead_event.payload["reason"], "unknown adapter");
}

#[tokio::test]
async fn outbox_cancel_by_key_dead_letters_unless_sent_or_inflight() {
    let store = Store::open_in_memory().unwrap();
    let (workspace, _channel, _thread) = seed(&store).await;

    let pending = sbot_domain::OutboxId::new();
    store
        .enqueue_outbox(outbox(workspace.id, "cancel-1", pending))
        .await
        .unwrap();
    let cancelled = store
        .cancel_outbox_by_key(workspace.id, "cancel-1")
        .await
        .unwrap();
    let OutboxCancelOutcome::Cancelled(entry) = cancelled else {
        panic!("expected cancellation, got {cancelled:?}");
    };
    assert_eq!(entry.id, pending);
    assert_eq!(entry.state, OutboxState::DeadLettered);
    assert_eq!(
        entry.attempts, 0,
        "cancellation must not count as an attempt"
    );
    assert_eq!(entry.next_attempt_at, None);
    assert_eq!(outbox_state(&store, pending).await, "dead_lettered");

    let events = store.events_since(workspace.id, 0, 100).await.unwrap();
    let dead_event = events
        .iter()
        .rev()
        .find(|event| event.kind == EventKind::OutboxDeadLettered)
        .expect("cancel event");
    assert_eq!(dead_event.aggregate_id, pending.as_str());
    assert_eq!(dead_event.payload["transition"], "cancelled");
    assert_eq!(dead_event.payload["reason"], "cancelled before delivery");

    // Cancelling again is an idempotent dead-letter update.
    let again = store
        .cancel_outbox_by_key(workspace.id, "cancel-1")
        .await
        .unwrap();
    assert!(matches!(again, OutboxCancelOutcome::Cancelled(_)));

    let delivered = sbot_domain::OutboxId::new();
    store
        .enqueue_outbox(outbox(workspace.id, "cancel-2", delivered))
        .await
        .unwrap();
    store.mark_outbox_sent(delivered).await.unwrap();
    assert_eq!(
        store
            .cancel_outbox_by_key(workspace.id, "cancel-2")
            .await
            .unwrap(),
        OutboxCancelOutcome::AlreadySent
    );

    let inflight = sbot_domain::OutboxId::new();
    store
        .enqueue_outbox(outbox(workspace.id, "cancel-3", inflight))
        .await
        .unwrap();
    assert!(store.claim_outbox(inflight).await.unwrap());
    assert_eq!(
        store
            .cancel_outbox_by_key(workspace.id, "cancel-3")
            .await
            .unwrap(),
        OutboxCancelOutcome::InFlight
    );

    assert_eq!(
        store
            .cancel_outbox_by_key(workspace.id, "missing")
            .await
            .unwrap(),
        OutboxCancelOutcome::NotFound
    );
}

#[tokio::test]
async fn outbox_requeue_recovers_only_inflight_entries() {
    let store = Store::open_in_memory().unwrap();
    let (workspace, _channel, _thread) = seed(&store).await;
    let inflight = sbot_domain::OutboxId::new();
    let delivered = sbot_domain::OutboxId::new();
    store
        .enqueue_outbox(outbox(workspace.id, "requeue-1", inflight))
        .await
        .unwrap();
    store
        .enqueue_outbox(outbox(workspace.id, "requeue-2", delivered))
        .await
        .unwrap();
    assert!(store.claim_outbox(inflight).await.unwrap());
    assert!(store.claim_outbox(delivered).await.unwrap());
    store.mark_outbox_sent(delivered).await.unwrap();

    assert_eq!(store.requeue_inflight_outbox().await.unwrap(), 1);
    assert_eq!(outbox_state(&store, inflight).await, "pending");
    assert_eq!(outbox_state(&store, delivered).await, "sent");
    assert_eq!(
        store
            .list_pending_outbox(workspace.id, 10)
            .await
            .unwrap()
            .len(),
        1
    );
    assert_eq!(store.requeue_inflight_outbox().await.unwrap(), 0);

    let events = store.events_since(workspace.id, 0, 100).await.unwrap();
    let requeued = events
        .iter()
        .rev()
        .find(|event| event.kind == EventKind::OutboxQueued)
        .expect("requeue event");
    assert_eq!(requeued.aggregate_id, inflight.as_str());
    assert_eq!(requeued.payload["transition"], "requeued");
}

#[tokio::test]
async fn memory_fts_supports_chinese_and_english_prefix_search() {
    let store = Store::open_in_memory().unwrap();
    let workspace = store.create_workspace(workspace()).await.unwrap();

    let chinese = memory(
        workspace.id,
        "记忆系统偏好",
        "用户希望回答简洁",
        MemoryState::Active,
        MemoryTier::Semantic,
    );
    let english = memory(
        workspace.id,
        "Rust async runtime",
        "prefer tokio for services",
        MemoryState::Active,
        MemoryTier::Semantic,
    );
    let archived = memory(
        workspace.id,
        "记忆归档条目",
        "old content",
        MemoryState::Archived,
        MemoryTier::Semantic,
    );
    let core = memory(
        workspace.id,
        "项目约束",
        "always run clippy",
        MemoryState::Active,
        MemoryTier::Core,
    );
    for memory in [&chinese, &english, &archived, &core] {
        store.insert_memory(memory.clone()).await.unwrap();
    }

    let hits = store
        .search_memories(workspace.id, "记忆", 10)
        .await
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id, chinese.id);

    let hits = store
        .search_memories(workspace.id, "rust", 10)
        .await
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id, english.id);

    // Archived memories never surface; operators in user input are neutralized.
    assert!(
        store
            .search_memories(workspace.id, "old", 10)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .search_memories(workspace.id, "\"记忆\" OR (old)", 10)
            .await
            .is_ok()
    );
    assert!(
        store
            .search_memories(workspace.id, "!!! ___", 10)
            .await
            .unwrap()
            .is_empty()
    );

    let updated = Memory {
        title: "记忆系统 设置偏好".to_owned(),
        ..chinese.clone()
    };
    store.update_memory(updated).await.unwrap();
    assert_eq!(
        store
            .search_memories(workspace.id, "设置", 10)
            .await
            .unwrap()
            .len(),
        1
    );

    let core_memories = store.list_core_memories(workspace.id).await.unwrap();
    assert_eq!(core_memories.len(), 1);
    assert_eq!(core_memories[0].id, core.id);

    store.delete_memory(chinese.id).await.unwrap();
    assert!(store.get_memory(chinese.id).await.unwrap().is_none());
    assert!(
        store
            .search_memories(workspace.id, "记忆", 10)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn project_memories_are_partitioned_from_workspace_recall() {
    let store = Store::open_in_memory().unwrap();
    let (workspace, _channel, _thread) = seed(&store).await;
    let project = store
        .create_project(project(workspace.id, "Atlas"))
        .await
        .unwrap();
    let other_project = store
        .create_project(crate::tests::project(workspace.id, "Borealis"))
        .await
        .unwrap();

    let mut project_memory = memory(
        workspace.id,
        "Atlas deploy window",
        "PROJECT-ATLAS deploys on Friday",
        MemoryState::Active,
        MemoryTier::Semantic,
    );
    project_memory.project_id = Some(project.id);
    project_memory.scope = MemoryScope::Project;
    project_memory.scope_id = project.id.to_string();
    let mut project_core = memory(
        workspace.id,
        "Atlas staging policy",
        "PROJECT-ATLAS always uses staging",
        MemoryState::Active,
        MemoryTier::Core,
    );
    project_core.project_id = Some(project.id);
    project_core.scope = MemoryScope::Project;
    project_core.scope_id = project.id.to_string();
    let mut other_memory = memory(
        workspace.id,
        "Atlas other project",
        "PROJECT-ATLAS belongs to Borealis",
        MemoryState::Active,
        MemoryTier::Semantic,
    );
    other_memory.project_id = Some(other_project.id);
    other_memory.scope = MemoryScope::Project;
    other_memory.scope_id = other_project.id.to_string();
    let workspace_memory = memory(
        workspace.id,
        "Atlas workspace note",
        "PROJECT-ATLAS is a workspace fact",
        MemoryState::Active,
        MemoryTier::Semantic,
    );
    let workspace_core = memory(
        workspace.id,
        "Workspace core",
        "always answer in Chinese",
        MemoryState::Active,
        MemoryTier::Core,
    );
    for memory in [
        &project_memory,
        &project_core,
        &other_memory,
        &workspace_memory,
        &workspace_core,
    ] {
        store.insert_memory(memory.clone()).await.unwrap();
    }

    let all = store
        .list_project_memories(workspace.id, project.id, None)
        .await
        .unwrap();
    assert_eq!(all.len(), 2);
    assert!(
        all.iter()
            .all(|memory| memory.project_id == Some(project.id))
    );
    let active = store
        .list_project_memories(workspace.id, project.id, Some(&[MemoryState::Active]))
        .await
        .unwrap();
    assert_eq!(active.len(), 2);
    assert!(
        store
            .list_project_memories(workspace.id, project.id, Some(&[MemoryState::Archived]))
            .await
            .unwrap()
            .is_empty()
    );

    // Another workspace cannot see the project partition even with the id.
    let other_workspace = store
        .create_workspace(crate::tests::workspace())
        .await
        .unwrap();
    assert!(
        store
            .list_project_memories(other_workspace.id, project.id, None)
            .await
            .unwrap()
            .is_empty()
    );

    // Project search stays inside the project; workspace search excludes it.
    let project_hits = store
        .search_project_memories(workspace.id, project.id, "PROJECT-ATLAS", 10)
        .await
        .unwrap();
    let project_ids = project_hits
        .iter()
        .map(|memory| memory.id)
        .collect::<Vec<_>>();
    assert!(project_ids.contains(&project_memory.id));
    assert!(project_ids.contains(&project_core.id));
    assert!(!project_ids.contains(&other_memory.id));

    let workspace_hits = store
        .search_workspace_memories(workspace.id, "PROJECT-ATLAS", 10)
        .await
        .unwrap();
    assert_eq!(workspace_hits.len(), 1);
    assert_eq!(workspace_hits[0].id, workspace_memory.id);

    let workspace_core_hits = store
        .list_workspace_core_memories(workspace.id)
        .await
        .unwrap();
    assert_eq!(workspace_core_hits.len(), 1);
    assert_eq!(workspace_core_hits[0].id, workspace_core.id);
}

#[tokio::test]
async fn delete_memory_cascades_optional_vector_table() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vectors.db");
    let store = Store::open(&path).unwrap();
    let workspace = store.create_workspace(workspace()).await.unwrap();
    let memory = memory(
        workspace.id,
        "记忆向量",
        "embeddings live beside memories",
        MemoryState::Active,
        MemoryTier::Semantic,
    );
    store.insert_memory(memory.clone()).await.unwrap();

    let conn = Connection::open(&path).unwrap();
    conn.execute_batch("CREATE TABLE memory_vec (memory_id TEXT PRIMARY KEY);")
        .unwrap();
    conn.execute(
        "INSERT INTO memory_vec (memory_id) VALUES (?1)",
        [memory.id.as_str()],
    )
    .unwrap();

    store.delete_memory(memory.id).await.unwrap();
    let remaining: i64 = conn
        .query_row("SELECT COUNT(*) FROM memory_vec", [], |row| row.get(0))
        .unwrap();
    assert_eq!(remaining, 0);
}

#[tokio::test]
async fn supersede_memory_marks_old_row_and_hides_it_from_recall() {
    let store = Store::open_in_memory().unwrap();
    let workspace = store.create_workspace(workspace()).await.unwrap();
    let old = memory(
        workspace.id,
        "Deploy target",
        "Deploy target is staging",
        MemoryState::Active,
        MemoryTier::Semantic,
    );
    let new = memory(
        workspace.id,
        "Deploy target",
        "Deploy target is production",
        MemoryState::Active,
        MemoryTier::Semantic,
    );
    store.insert_memory(old.clone()).await.unwrap();
    store.insert_memory(new.clone()).await.unwrap();

    let at = now_ms();
    let superseded = store.supersede_memory(old.id, new.id, at).await.unwrap();
    assert_eq!(superseded.state, MemoryState::Superseded);
    assert_eq!(superseded.superseded_by, Some(new.id));
    assert_eq!(superseded.valid_from, Some(old.created_at));
    assert_eq!(superseded.valid_to, Some(at));

    let stored = store.get_memory(old.id).await.unwrap().unwrap();
    assert_eq!(stored.state, MemoryState::Superseded);
    assert_eq!(stored.valid_to, Some(at));

    let versions = store.list_memory_versions(old.id, 10).await.unwrap();
    assert_eq!(versions.len(), 2);
    assert_eq!(versions[0].state, MemoryState::Superseded);

    let hits = store
        .search_memories(workspace.id, "Deploy", 10)
        .await
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id, new.id);

    let events = store.events_since(workspace.id, 0, 100).await.unwrap();
    assert!(events.iter().any(|event| {
        event.kind == EventKind::MemoryUpdated && event.aggregate_id == old.id.as_str()
    }));

    // Superseding twice is a conflict, never a silent no-op.
    assert!(matches!(
        store
            .supersede_memory(old.id, new.id, at)
            .await
            .unwrap_err(),
        StoreError::Conflict(_)
    ));
}

#[tokio::test]
async fn supersede_memory_rejects_core_pinned_and_archived_rows() {
    let store = Store::open_in_memory().unwrap();
    let workspace = store.create_workspace(workspace()).await.unwrap();
    let replacement = memory(
        workspace.id,
        "Replacement",
        "Replacement fact",
        MemoryState::Active,
        MemoryTier::Semantic,
    );
    store.insert_memory(replacement.clone()).await.unwrap();

    let core = memory(
        workspace.id,
        "Protected core",
        "Protected core fact",
        MemoryState::Active,
        MemoryTier::Core,
    );
    store.insert_memory(core.clone()).await.unwrap();
    assert!(matches!(
        store
            .supersede_memory(core.id, replacement.id, now_ms())
            .await
            .unwrap_err(),
        StoreError::Validation(_)
    ));

    let mut pinned = memory(
        workspace.id,
        "Pinned",
        "Pinned fact",
        MemoryState::Active,
        MemoryTier::Semantic,
    );
    pinned.pinned = true;
    store.insert_memory(pinned.clone()).await.unwrap();
    assert!(matches!(
        store
            .supersede_memory(pinned.id, replacement.id, now_ms())
            .await
            .unwrap_err(),
        StoreError::Validation(_)
    ));

    let archived = memory(
        workspace.id,
        "Archived",
        "Archived fact",
        MemoryState::Archived,
        MemoryTier::Semantic,
    );
    store.insert_memory(archived.clone()).await.unwrap();
    assert!(matches!(
        store
            .supersede_memory(archived.id, replacement.id, now_ms())
            .await
            .unwrap_err(),
        StoreError::InvalidTransition { .. }
    ));
}

#[tokio::test]
async fn deleting_supersede_target_keeps_reference_and_removes_indexes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("supersede-delete.db");
    let store = Store::open(&path).unwrap();
    let workspace = store.create_workspace(workspace()).await.unwrap();
    let old = memory(
        workspace.id,
        "Deploy target",
        "Deploy target is staging",
        MemoryState::Active,
        MemoryTier::Semantic,
    );
    let new = memory(
        workspace.id,
        "Deploy target",
        "Deploy target is production",
        MemoryState::Active,
        MemoryTier::Semantic,
    );
    store.insert_memory(old.clone()).await.unwrap();
    store.insert_memory(new.clone()).await.unwrap();
    store
        .supersede_memory(old.id, new.id, now_ms())
        .await
        .unwrap();

    let conn = Connection::open(&path).unwrap();
    conn.execute_batch("CREATE TABLE memory_vec (memory_id TEXT PRIMARY KEY);")
        .unwrap();
    for id in [old.id, new.id] {
        conn.execute(
            "INSERT INTO memory_vec (memory_id) VALUES (?1)",
            [id.as_str()],
        )
        .unwrap();
    }

    // Deleting the replacement keeps the predecessor's superseded_by pointer.
    store.delete_memory(new.id).await.unwrap();
    let predecessor = store.get_memory(old.id).await.unwrap().unwrap();
    assert_eq!(predecessor.superseded_by, Some(new.id));
    assert_eq!(predecessor.state, MemoryState::Superseded);
    assert!(
        store
            .search_memories(workspace.id, "production", 10)
            .await
            .unwrap()
            .is_empty()
    );

    // Deleting the superseded predecessor removes its FTS and vector rows.
    store.delete_memory(old.id).await.unwrap();
    assert!(store.get_memory(old.id).await.unwrap().is_none());
    assert!(
        store
            .search_memories(workspace.id, "staging", 10)
            .await
            .unwrap()
            .is_empty()
    );
    let remaining: i64 = conn
        .query_row("SELECT COUNT(*) FROM memory_vec", [], |row| row.get(0))
        .unwrap();
    assert_eq!(remaining, 0);
}

#[tokio::test]
async fn interruption_count_excludes_completed_and_silenced() {
    let store = Store::open_in_memory().unwrap();
    let workspace = store.create_workspace(workspace()).await.unwrap();
    for category in [
        NotificationCategory::NeedsDecision,
        NotificationCategory::PendingApproval,
        NotificationCategory::Completed,
        NotificationCategory::Silenced,
        NotificationCategory::Anomaly,
    ] {
        store
            .create_notification(notification(workspace.id, "alice", category))
            .await
            .unwrap();
    }
    store
        .create_notification(notification(
            workspace.id,
            "bob",
            NotificationCategory::NeedsInput,
        ))
        .await
        .unwrap();

    assert_eq!(
        store
            .count_interruptions_today(workspace.id, "alice")
            .await
            .unwrap(),
        3
    );
    assert_eq!(
        store
            .count_interruptions_today(workspace.id, "bob")
            .await
            .unwrap(),
        1
    );

    let notifications = store.list_notifications(workspace.id, false).await.unwrap();
    assert_eq!(notifications.len(), 6);
    let first = notifications[0].clone();
    store
        .update_notification_state(first.id, NotificationState::Dismissed)
        .await
        .unwrap();
    assert_eq!(
        store
            .list_notifications(workspace.id, false)
            .await
            .unwrap()
            .len(),
        5
    );
    assert_eq!(
        store
            .list_notifications(workspace.id, true)
            .await
            .unwrap()
            .len(),
        6
    );

    let snoozed = store
        .snooze_notification(first.id, now_ms() + Duration::hours(1))
        .await
        .unwrap();
    assert_eq!(snoozed.state, NotificationState::Snoozed);
    assert!(snoozed.snoozed_until.is_some());
}

#[tokio::test]
async fn interruption_count_only_counts_delivered_actionable_notifications() {
    let store = Store::open_in_memory().unwrap();
    let workspace = store.create_workspace(workspace()).await.unwrap();

    async fn seed(
        store: &Store,
        workspace: WorkspaceId,
        category: NotificationCategory,
        payload: serde_json::Value,
    ) {
        let mut item = notification(workspace, "alice", category);
        item.payload = payload;
        store.create_notification(item).await.unwrap();
    }

    // Delivered and pre-metadata actionable rows count.
    seed(
        &store,
        workspace.id,
        NotificationCategory::NeedsDecision,
        json!({ "digest": false, "attention": "deliver" }),
    )
    .await;
    seed(
        &store,
        workspace.id,
        NotificationCategory::NeedsInput,
        json!({}),
    )
    .await;
    seed(
        &store,
        workspace.id,
        NotificationCategory::Anomaly,
        json!({ "digest": false, "attention": "deliver" }),
    )
    .await;
    // Digest copies are stored but do not interrupt.
    seed(
        &store,
        workspace.id,
        NotificationCategory::PendingApproval,
        json!({ "digest": true, "attention": "digest" }),
    )
    .await;
    seed(
        &store,
        workspace.id,
        NotificationCategory::NeedsDecision,
        json!({ "digest": true, "attention": "digest" }),
    )
    .await;
    // Completed and silenced never count, even without a digest flag.
    seed(
        &store,
        workspace.id,
        NotificationCategory::Completed,
        json!({ "digest": false }),
    )
    .await;
    seed(
        &store,
        workspace.id,
        NotificationCategory::Silenced,
        json!({}),
    )
    .await;

    assert_eq!(
        store
            .count_interruptions_today(workspace.id, "alice")
            .await
            .unwrap(),
        3
    );
    // Every notification is retained for the inbox/brief.
    assert_eq!(
        store
            .list_notifications(workspace.id, true)
            .await
            .unwrap()
            .len(),
        7
    );
}

#[tokio::test]
async fn notification_state_update_stamps_read_at() {
    let store = Store::open_in_memory().unwrap();
    let workspace = store.create_workspace(workspace()).await.unwrap();
    let notification = store
        .create_notification(notification(
            workspace.id,
            "alice",
            NotificationCategory::NeedsInput,
        ))
        .await
        .unwrap();
    assert!(notification.read_at.is_none());
    let read = store
        .update_notification_state(notification.id, NotificationState::Read)
        .await
        .unwrap();
    assert!(read.read_at.is_some());
}

#[tokio::test]
async fn audit_chain_is_tamper_evident() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("audit.db");
    let store = Store::open(&path).unwrap();
    let workspace = store.create_workspace(workspace()).await.unwrap();

    let first = store
        .append_audit(
            workspace.id,
            "user-1",
            "settings.update",
            "workspace",
            json!({"language": "zh"}),
        )
        .await
        .unwrap();
    let second = store
        .append_audit(
            workspace.id,
            "user-1",
            "memory.delete",
            "memory",
            json!({"count": 1}),
        )
        .await
        .unwrap();
    let third = store
        .append_audit(
            workspace.id,
            "system",
            "watchdog.alert",
            "run",
            json!({"stale": true}),
        )
        .await
        .unwrap();

    assert!(first.prev_hash.is_empty());
    assert_eq!(second.prev_hash, first.hash);
    assert_eq!(third.prev_hash, second.hash);
    assert_eq!(first.hash.len(), 64);
    assert!(store.verify_audit_chain(workspace.id).await.unwrap());

    let entries = store.list_audit(workspace.id, 10).await.unwrap();
    assert_eq!(entries.len(), 3);
    assert_eq!(
        entries
            .iter()
            .map(|entry| entry.id.as_str())
            .collect::<Vec<_>>(),
        vec![first.id.as_str(), second.id.as_str(), third.id.as_str()]
    );

    let conn = Connection::open(&path).unwrap();
    conn.execute(
        "UPDATE audit_log SET actor = 'attacker' WHERE id = ?1",
        [&second.id],
    )
    .unwrap();
    assert!(!store.verify_audit_chain(workspace.id).await.unwrap());
}

#[tokio::test]
async fn audit_list_filters_keep_chain_order() {
    let store = Store::open_in_memory().unwrap();
    let workspace = store.create_workspace(workspace()).await.unwrap();

    let first = store
        .append_audit(
            workspace.id,
            "user-1",
            "settings.update",
            "workspace",
            json!({"language": "zh"}),
        )
        .await
        .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    let second = store
        .append_audit(
            workspace.id,
            "user-1",
            "memory.delete",
            "memory",
            json!({"count": 1}),
        )
        .await
        .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    let third = store
        .append_audit(
            workspace.id,
            "system",
            "tool.call",
            "run",
            json!({"tool": "fs.read"}),
        )
        .await
        .unwrap();

    let ids = |entries: Vec<crate::AuditEntry>| {
        entries
            .into_iter()
            .map(|entry| entry.id)
            .collect::<Vec<_>>()
    };

    let all = store
        .list_audit_between(workspace.id, None, None, None, 10)
        .await
        .unwrap();
    assert_eq!(
        ids(all),
        vec![first.id.clone(), second.id.clone(), third.id.clone()]
    );

    let since = store
        .list_audit_between(workspace.id, Some(second.ts), None, None, 10)
        .await
        .unwrap();
    assert_eq!(ids(since), vec![second.id.clone(), third.id.clone()]);

    let until = store
        .list_audit_between(workspace.id, None, Some(second.ts), None, 10)
        .await
        .unwrap();
    assert_eq!(ids(until), vec![first.id.clone(), second.id.clone()]);

    let filtered = store
        .list_audit_between(workspace.id, None, None, Some("MEMORY"), 10)
        .await
        .unwrap();
    assert_eq!(ids(filtered), vec![second.id.clone()]);

    let limited = store
        .list_audit_between(workspace.id, None, None, None, 2)
        .await
        .unwrap();
    assert_eq!(ids(limited), vec![first.id.clone(), second.id.clone()]);

    let none = store
        .list_audit_between(workspace.id, None, None, Some("does-not-exist"), 10)
        .await
        .unwrap();
    assert!(none.is_empty());
}

#[tokio::test]
async fn audit_export_is_jsonl_and_redacts_detail_secrets() {
    let store = Store::open_in_memory().unwrap();
    let workspace = store.create_workspace(workspace()).await.unwrap();

    store
        .append_audit(
            workspace.id,
            "user-1",
            "settings.update",
            "workspace",
            json!({"language": "zh"}),
        )
        .await
        .unwrap();
    store
        .append_audit(
            workspace.id,
            "system",
            "credential.use",
            "provider",
            json!({
                "provider": "openai",
                "access_token": "tok_super_secret",
                "nested": {
                    "password": "hunter2",
                    "apiKey": "sk-live-secret",
                    "note": "kept"
                },
                "items": [{"client_secret": "shh"}]
            }),
        )
        .await
        .unwrap();

    let jsonl = store.export_audit_jsonl(workspace.id).await.unwrap();
    assert_eq!(jsonl.lines().count(), 2);
    assert!(jsonl.ends_with('\n'));
    assert!(!jsonl.contains("tok_super_secret"));
    assert!(!jsonl.contains("hunter2"));
    assert!(!jsonl.contains("sk-live-secret"));
    assert!(!jsonl.contains("shh"));

    let second: crate::AuditEntry = serde_json::from_str(jsonl.lines().nth(1).unwrap()).unwrap();
    assert_eq!(second.detail["provider"], "openai");
    assert_eq!(second.detail["access_token"], "[redacted]");
    assert_eq!(second.detail["nested"]["password"], "[redacted]");
    assert_eq!(second.detail["nested"]["apiKey"], "[redacted]");
    assert_eq!(second.detail["nested"]["note"], "kept");
    assert_eq!(second.detail["items"][0]["client_secret"], "[redacted]");

    // Field order is stable across exports (serde struct order).
    let first_line = jsonl.lines().next().unwrap();
    let id_at = first_line.find("\"id\"").unwrap();
    let hash_at = first_line.find("\"hash\"").unwrap();
    let prev_at = first_line.find("\"prev_hash\"").unwrap();
    assert!(id_at < first_line.find("\"detail\"").unwrap());
    assert!(first_line.find("\"detail\"").unwrap() < prev_at);
    assert!(prev_at < hash_at);
}

#[tokio::test]
async fn audit_prune_anchors_retained_chain_and_is_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("audit-prune.db");
    let store = Store::open(&path).unwrap();
    let workspace = store.create_workspace(workspace()).await.unwrap();

    let _first = store
        .append_audit(
            workspace.id,
            "user-1",
            "settings.update",
            "workspace",
            json!({}),
        )
        .await
        .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    let second = store
        .append_audit(workspace.id, "user-1", "memory.delete", "memory", json!({}))
        .await
        .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    let third = store
        .append_audit(workspace.id, "system", "tool.call", "run", json!({}))
        .await
        .unwrap();

    let report = store
        .prune_audit_before(workspace.id, third.ts)
        .await
        .unwrap();
    assert_eq!(report.entries_pruned, 2);
    assert_eq!(report.head_hash, second.hash);
    let anchor = store.audit_anchor(workspace.id).await.unwrap().unwrap();
    assert_eq!(anchor.workspace_id, workspace.id);
    assert_eq!(anchor.head_hash, second.hash);
    assert_eq!(anchor.pruned_through_ts, Some(second.ts));
    assert_eq!(anchor.entries_pruned, 2);

    let retained = store.list_audit(workspace.id, 10).await.unwrap();
    assert_eq!(retained.len(), 1);
    assert_eq!(retained[0].id, third.id);
    assert!(store.verify_audit_chain(workspace.id).await.unwrap());

    // Repeating the same cutoff prunes nothing and keeps the anchor.
    let again = store
        .prune_audit_before(workspace.id, third.ts)
        .await
        .unwrap();
    assert_eq!(again.entries_pruned, 0);
    assert_eq!(again.head_hash, second.hash);
    let anchor = store.audit_anchor(workspace.id).await.unwrap().unwrap();
    assert_eq!(anchor.entries_pruned, 2);

    // The retained chain continues from the last retained entry.
    let fourth = store
        .append_audit(workspace.id, "system", "watchdog.alert", "run", json!({}))
        .await
        .unwrap();
    assert_eq!(fourth.prev_hash, third.hash);
    assert!(store.verify_audit_chain(workspace.id).await.unwrap());

    let all = store
        .prune_audit_before(workspace.id, chrono::Utc::now() + Duration::seconds(1))
        .await
        .unwrap();
    assert_eq!(all.entries_pruned, 2);
    assert_eq!(all.head_hash, fourth.hash);
    assert!(store.list_audit(workspace.id, 10).await.unwrap().is_empty());

    let fifth = store
        .append_audit(workspace.id, "system", "budget.exhausted", "run", json!({}))
        .await
        .unwrap();
    assert_eq!(fifth.prev_hash, fourth.hash);
    assert!(store.verify_audit_chain(workspace.id).await.unwrap());

    // Tampering with a retained (post-prune) row is still detected.
    let conn = Connection::open(&path).unwrap();
    conn.execute(
        "UPDATE audit_log SET actor = 'attacker' WHERE id = ?1",
        [&fifth.id],
    )
    .unwrap();
    assert!(!store.verify_audit_chain(workspace.id).await.unwrap());

    // Pruning never touches the append-only event log.
    let events = store
        .events_since(workspace.id, 0, usize::MAX)
        .await
        .unwrap();
    assert!(!events.is_empty());
}

#[tokio::test]
async fn settings_stats_and_artifact_round_trip() {
    let store = Store::open_in_memory().unwrap();
    let (workspace, _channel, thread) = seed(&store).await;
    let task = task(workspace.id, Some(thread.id));
    let run = run(task.id);
    let (task, _run) = store.create_task_with_run(task, run).await.unwrap();

    store
        .set_setting(workspace.id, "language", json!("zh"))
        .await
        .unwrap();
    assert_eq!(
        store.get_setting(workspace.id, "language").await.unwrap(),
        Some(json!("zh"))
    );
    let settings = store
        .set_settings(workspace.id, json!({"language": "en", "theme": "dark"}))
        .await
        .unwrap();
    assert_eq!(settings["theme"], json!("dark"));

    assert!(
        store
            .get_app_setting("watchdog_rules")
            .await
            .unwrap()
            .is_none()
    );
    store
        .set_app_setting("watchdog_rules", json!({"no_progress_secs": 30}))
        .await
        .unwrap();
    assert_eq!(
        store.get_app_setting("watchdog_rules").await.unwrap(),
        Some(json!({"no_progress_secs": 30}))
    );
    store
        .set_app_setting("watchdog_rules", json!({"no_progress_secs": 60}))
        .await
        .unwrap();
    assert_eq!(
        store.get_app_setting("watchdog_rules").await.unwrap(),
        Some(json!({"no_progress_secs": 60}))
    );

    let artifact = store
        .create_artifact(Artifact {
            id: sbot_domain::ArtifactId::new(),
            task_id: task.id,
            kind: "report".to_owned(),
            uri: "file:///tmp/report.md".to_owned(),
            metadata: json!({"bytes": 42}),
            created_at: now_ms(),
        })
        .await
        .unwrap();
    assert_eq!(store.list_artifacts(task.id).await.unwrap(), vec![artifact]);

    store
        .create_notification(notification(
            workspace.id,
            "alice",
            NotificationCategory::PendingApproval,
        ))
        .await
        .unwrap();
    let stats = store.stats(workspace.id).await.unwrap();
    assert_eq!(stats.tasks, 1);
    assert_eq!(stats.pending_notifications, 1);
    assert!(stats.events >= 5);
}

#[tokio::test]
async fn receipt_and_device_lifecycle() {
    let store = Store::open_in_memory().unwrap();
    let (workspace, _channel, thread) = seed(&store).await;
    let task = task(workspace.id, Some(thread.id));
    let initial_run = run(task.id);
    let (task, _run) = store.create_task_with_run(task, initial_run).await.unwrap();

    let receipt = Receipt {
        id: sbot_domain::ReceiptId::new(),
        workspace_id: workspace.id,
        task_id: task.id,
        actions: Vec::new(),
        state: UndoState::NotReversible,
        undo_expires_at: None,
        undone_at: None,
        created_at: now_ms(),
    };
    store.upsert_receipt(receipt.clone()).await.unwrap();
    let action = sbot_domain::ReceiptAction {
        tool: "shell".to_owned(),
        summary: "ls".to_owned(),
        arguments_digest: "sha256:00".to_owned(),
        affected: None,
        preview: None,
        result: Some("ok".to_owned()),
        cost_micros: 0,
        duration_ms: 1,
        reversible: false,
        compensated: false,
        at: now_ms(),
    };
    let with_action = store.add_receipt_action(task.id, action).await.unwrap();
    assert_eq!(with_action.actions.len(), 1);
    let undone = store
        .set_receipt_undo(task.id, UndoState::Undone, Some(now_ms()))
        .await
        .unwrap();
    assert_eq!(undone.state, UndoState::Undone);
    assert_eq!(
        store.get_receipt(task.id).await.unwrap().unwrap().state,
        UndoState::Undone
    );

    let device = Device {
        id: sbot_domain::DeviceId::new(),
        workspace_id: workspace.id,
        name: "laptop".to_owned(),
        platform: "linux".to_owned(),
        public_key: "pk".to_owned(),
        capabilities: vec!["notify".to_owned()],
        status: DeviceStatus::Offline,
        last_seen_at: None,
        max_concurrent_tasks: 1,
        max_daily_tasks: 0,
    };
    let registered = store.register_device(device.clone()).await.unwrap();
    assert_eq!(registered, device);
    assert_eq!(
        store.register_device(device.clone()).await.unwrap().status,
        DeviceStatus::Offline
    );
    let online = store
        .update_device_status(device.id, DeviceStatus::Online)
        .await
        .unwrap();
    assert_eq!(online.status, DeviceStatus::Online);
    assert_eq!(store.list_devices(workspace.id).await.unwrap().len(), 1);

    assert_eq!(
        store
            .get_device(device.id)
            .await
            .unwrap()
            .expect("device")
            .id,
        device.id
    );
    let touched = store
        .touch_device(
            device.id,
            DeviceStatus::Online,
            now_ms(),
            Some(vec!["shell".to_owned()]),
        )
        .await
        .unwrap();
    assert_eq!(touched.status, DeviceStatus::Online);
    assert_eq!(touched.capabilities, vec!["shell".to_owned()]);
    assert!(touched.last_seen_at.is_some());
    let due = store
        .list_devices_due_offline(now_ms() + chrono::Duration::seconds(5))
        .await
        .unwrap();
    assert!(due.iter().any(|candidate| candidate.id == device.id));

    let bound = Task {
        id: sbot_domain::TaskId::new(),
        device_id: Some(device.id),
        ..task.clone()
    };
    let bound_run = run(bound.id);
    store
        .create_task_with_run(bound.clone(), bound_run)
        .await
        .unwrap();
    let for_device = store.list_tasks_for_device(device.id, true).await.unwrap();
    assert_eq!(for_device.len(), 1);
    assert_eq!(for_device[0].id, bound.id);
    assert_eq!(for_device[0].device_id, Some(device.id));
}

#[tokio::test]
async fn device_quotas_persist_emit_an_event_and_counts_are_scoped() {
    let store = Store::open_in_memory().unwrap();
    let (workspace, _channel, thread) = seed(&store).await;
    let device = Device {
        id: sbot_domain::DeviceId::new(),
        workspace_id: workspace.id,
        name: "quota-device".to_owned(),
        platform: "linux".to_owned(),
        public_key: "pk".to_owned(),
        capabilities: vec!["shell".to_owned()],
        status: DeviceStatus::Online,
        last_seen_at: Some(now_ms()),
        max_concurrent_tasks: 1,
        max_daily_tasks: 0,
    };
    let other = Device {
        id: sbot_domain::DeviceId::new(),
        workspace_id: workspace.id,
        name: "other-device".to_owned(),
        ..device.clone()
    };
    store.register_device(device.clone()).await.unwrap();
    store.register_device(other.clone()).await.unwrap();

    let updated = store.update_device_quotas(device.id, 3, 5).await.unwrap();
    assert_eq!(updated.max_concurrent_tasks, 3);
    assert_eq!(updated.max_daily_tasks, 5);
    let fetched = store.get_device(device.id).await.unwrap().expect("device");
    assert_eq!(fetched.max_concurrent_tasks, 3);
    assert_eq!(fetched.max_daily_tasks, 5);

    let events = store.events_since(workspace.id, 0, 100).await.unwrap();
    let event = events
        .iter()
        .rev()
        .find(|event| {
            event.kind == EventKind::DeviceStatusChanged
                && event.aggregate_id == device.id.as_str()
                && event.payload["transition"] == "quotas_updated"
        })
        .expect("quota update event");
    assert_eq!(event.payload["max_concurrent_tasks"], 3);
    assert_eq!(event.payload["max_daily_tasks"], 5);

    // Invalid values are rejected before touching the stored row.
    for (concurrent, daily) in [(0, 0), (65, 0), (1, 10_001)] {
        let error = store
            .update_device_quotas(device.id, concurrent, daily)
            .await
            .unwrap_err();
        assert!(
            matches!(error, StoreError::Domain(_) | StoreError::Validation(_)),
            "{concurrent}/{daily}: {error}"
        );
    }
    assert_eq!(
        store
            .get_device(device.id)
            .await
            .unwrap()
            .expect("device")
            .max_concurrent_tasks,
        3,
        "invalid updates must not persist"
    );

    let running = Task {
        id: sbot_domain::TaskId::new(),
        device_id: Some(device.id),
        ..task(workspace.id, Some(thread.id))
    };
    let running = store
        .create_task_with_run(running.clone(), run(running.id))
        .await
        .unwrap()
        .0;
    store
        .update_task_state(running.id, TaskState::Running, None)
        .await
        .unwrap();

    let blocked = Task {
        id: sbot_domain::TaskId::new(),
        device_id: Some(device.id),
        ..task(workspace.id, Some(thread.id))
    };
    let blocked = store
        .create_task_with_run(blocked.clone(), run(blocked.id))
        .await
        .unwrap()
        .0;
    store
        .update_task_state(blocked.id, TaskState::Running, None)
        .await
        .unwrap();
    store
        .update_task_state(blocked.id, TaskState::Blocked, Some("capacity"))
        .await
        .unwrap();

    let done = Task {
        id: sbot_domain::TaskId::new(),
        device_id: Some(device.id),
        ..task(workspace.id, Some(thread.id))
    };
    let done = store
        .create_task_with_run(done.clone(), run(done.id))
        .await
        .unwrap()
        .0;
    store
        .update_task_state(done.id, TaskState::Running, None)
        .await
        .unwrap();
    store
        .update_task_state(done.id, TaskState::Done, None)
        .await
        .unwrap();

    let other_running = Task {
        id: sbot_domain::TaskId::new(),
        device_id: Some(other.id),
        ..task(workspace.id, Some(thread.id))
    };
    let other_running = store
        .create_task_with_run(other_running.clone(), run(other_running.id))
        .await
        .unwrap()
        .0;
    store
        .update_task_state(other_running.id, TaskState::Running, None)
        .await
        .unwrap();

    // Blocked queued tasks and terminal tasks do not occupy a slot.
    assert_eq!(
        store
            .count_active_tasks_for_device(device.id)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        store.count_active_tasks_for_device(other.id).await.unwrap(),
        1
    );

    let since = now_ms() - Duration::days(1);
    assert_eq!(
        store
            .count_tasks_created_for_device_since(device.id, since)
            .await
            .unwrap(),
        3
    );
    assert_eq!(
        store
            .count_tasks_created_for_device_since(other.id, since)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        store
            .count_tasks_created_for_device_since(device.id, now_ms() + Duration::seconds(1))
            .await
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn upsert_enrolled_device_rotates_credentials_and_preserves_state() {
    let store = Store::open_in_memory().unwrap();
    let (workspace, _channel, _thread) = seed(&store).await;
    let device = Device {
        id: sbot_domain::DeviceId::new(),
        workspace_id: workspace.id,
        name: "enrolled".to_owned(),
        platform: "linux".to_owned(),
        public_key: "fp-one".to_owned(),
        capabilities: vec!["fs.read".to_owned()],
        status: DeviceStatus::Online,
        last_seen_at: Some(now_ms()),
        max_concurrent_tasks: 3,
        max_daily_tasks: 9,
    };
    store.upsert_enrolled_device(device.clone()).await.unwrap();

    let rotated = Device {
        name: "renamed".to_owned(),
        platform: "darwin".to_owned(),
        public_key: "fp-two".to_owned(),
        capabilities: vec!["fs.read".to_owned(), "shell.exec".to_owned()],
        ..device.clone()
    };
    let updated = store.upsert_enrolled_device(rotated).await.unwrap();
    assert_eq!(updated.public_key, "fp-two");
    assert_eq!(updated.name, "renamed");
    assert_eq!(updated.platform, "darwin");
    assert_eq!(updated.capabilities.len(), 2);
    // Liveness and quotas belong to the running Core, not to enrollment.
    assert_eq!(updated.status, DeviceStatus::Online);
    assert_eq!(updated.max_concurrent_tasks, 3);
    assert_eq!(updated.max_daily_tasks, 9);

    let events = store.events_since(workspace.id, 0, 100).await.unwrap();
    let event = events
        .iter()
        .rev()
        .find(|event| {
            event.kind == EventKind::DeviceStatusChanged
                && event.aggregate_id == device.id.as_str()
                && event.payload["transition"] == "enrolled"
        })
        .expect("enrollment rotation event");
    assert_eq!(event.payload["public_key"], "fp-two");
    assert_eq!(store.list_devices(workspace.id).await.unwrap().len(), 1);
}

fn cost_action(
    tool: &str,
    cost_micros: u64,
    at: chrono::DateTime<chrono::Utc>,
) -> sbot_domain::ReceiptAction {
    sbot_domain::ReceiptAction {
        tool: tool.to_owned(),
        summary: format!("{tool} action"),
        arguments_digest: "sha256:00".to_owned(),
        affected: None,
        preview: None,
        result: Some("ok".to_owned()),
        cost_micros,
        duration_ms: 1,
        reversible: false,
        compensated: false,
        at,
    }
}

#[tokio::test]
async fn cost_aggregation_filters_since_and_workspace() {
    let store = Store::open_in_memory().unwrap();
    let (workspace, _channel, _thread) = seed(&store).await;
    let other = store
        .create_workspace(Workspace {
            id: WorkspaceId::new(),
            name: "Other workspace".to_owned(),
            settings: json!({}),
            created_at: now_ms(),
        })
        .await
        .unwrap();

    let first = task(workspace.id, None);
    let first_id = first.id;
    let (first, _) = store
        .create_task_with_run(first, run(first_id))
        .await
        .unwrap();
    let second = task(workspace.id, None);
    let second_id = second.id;
    let (second, _) = store
        .create_task_with_run(second, run(second_id))
        .await
        .unwrap();
    // A task in another workspace receives the same amount; it must never leak.
    let foreign = task(other.id, None);
    let foreign_id = foreign.id;
    store
        .create_task_with_run(foreign, run(foreign_id))
        .await
        .unwrap();

    let day_one = chrono::DateTime::parse_from_rfc3339("2026-12-01T08:00:00Z")
        .unwrap()
        .with_timezone(&chrono::Utc);
    let day_two = chrono::DateTime::parse_from_rfc3339("2026-12-02T08:00:00Z")
        .unwrap()
        .with_timezone(&chrono::Utc);
    let cutoff = chrono::DateTime::parse_from_rfc3339("2026-12-02T00:00:00Z")
        .unwrap()
        .with_timezone(&chrono::Utc);

    let receipt = |task_id: sbot_domain::TaskId,
                   workspace_id: WorkspaceId,
                   actions: Vec<sbot_domain::ReceiptAction>| Receipt {
        id: sbot_domain::ReceiptId::new(),
        workspace_id,
        task_id,
        actions,
        state: UndoState::NotReversible,
        undo_expires_at: None,
        undone_at: None,
        created_at: day_one,
    };
    store
        .upsert_receipt(receipt(
            first.id,
            workspace.id,
            vec![
                cost_action("shell", 100, day_one),
                cost_action("fs.write", 200, day_two),
            ],
        ))
        .await
        .unwrap();
    store
        .upsert_receipt(receipt(
            second.id,
            workspace.id,
            vec![cost_action("shell", 300, day_two)],
        ))
        .await
        .unwrap();
    store
        .upsert_receipt(receipt(
            foreign_id,
            other.id,
            vec![cost_action("shell", 400, day_two)],
        ))
        .await
        .unwrap();

    assert_eq!(
        store.cost_since(workspace.id, cutoff).await.unwrap(),
        500,
        "only actions at or after the cutoff count"
    );
    let totals = store
        .cost_totals(workspace.id, chrono::DateTime::UNIX_EPOCH)
        .await
        .unwrap();
    assert_eq!(totals.micros, 600);
    assert_eq!(totals.calls, 3);

    let by_day = store
        .cost_by_day(workspace.id, chrono::DateTime::UNIX_EPOCH)
        .await
        .unwrap();
    assert_eq!(by_day.len(), 2);
    assert_eq!(by_day[0].date, "2026-12-01");
    assert_eq!(by_day[0].micros, 100);
    assert_eq!(by_day[0].calls, 1);
    assert_eq!(by_day[1].date, "2026-12-02");
    assert_eq!(by_day[1].micros, 500);
    assert_eq!(by_day[1].calls, 2);

    let by_task = store.cost_by_task(workspace.id, 20).await.unwrap();
    assert_eq!(by_task.len(), 2);
    // Equal cost breaks the tie on action count, then name.
    assert_eq!(by_task[0].task_id, first.id);
    assert_eq!(by_task[0].name, first.title);
    assert_eq!(by_task[0].micros, 300);
    assert_eq!(by_task[0].calls, 2);
    assert_eq!(by_task[1].task_id, second.id);
    assert_eq!(by_task[1].micros, 300);
    assert_eq!(by_task[1].calls, 1);
    assert_eq!(store.cost_by_task(workspace.id, 1).await.unwrap().len(), 1);

    // Workspace isolation: the other workspace totals include only its receipt.
    let other_totals = store
        .cost_totals(other.id, chrono::DateTime::UNIX_EPOCH)
        .await
        .unwrap();
    assert_eq!(other_totals.micros, 400);
    assert_eq!(other_totals.calls, 1);
    assert_eq!(
        store
            .cost_since(WorkspaceId::new(), chrono::DateTime::UNIX_EPOCH)
            .await
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn cost_queries_return_empty_results_without_receipts() {
    let store = Store::open_in_memory().unwrap();
    let (workspace, _channel, _thread) = seed(&store).await;
    assert_eq!(
        store
            .cost_since(workspace.id, chrono::DateTime::UNIX_EPOCH)
            .await
            .unwrap(),
        0
    );
    assert!(
        store
            .cost_by_day(workspace.id, chrono::DateTime::UNIX_EPOCH)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .cost_by_task(workspace.id, 20)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn email_draft_state_machine_and_listing() {
    let store = Store::open_in_memory().unwrap();
    let workspace = store.get_or_create_default_workspace().await.unwrap();
    let now = now_ms();
    let draft = EmailDraft {
        id: sbot_domain::EmailDraftId::new(),
        workspace_id: workspace.id,
        to_address: "owner@example.com".to_owned(),
        subject: "Status".to_owned(),
        body: "All good".to_owned(),
        in_reply_to: Some("<parent@example.com>".to_owned()),
        references: vec!["<parent@example.com>".to_owned()],
        state: EmailDraftState::Draft,
        created_by: "local".to_owned(),
        created_at: now,
        updated_at: now,
        approved_at: None,
        rejected_at: None,
        error: None,
    };
    let stored = store.create_email_draft(draft.clone()).await.unwrap();
    assert_eq!(stored, draft);
    assert_eq!(
        store
            .list_email_drafts(workspace.id, None, 10)
            .await
            .unwrap()
            .len(),
        1
    );

    let pending = store
        .transition_email_draft(draft.id, EmailDraftState::PendingApproval, now, None)
        .await
        .unwrap();
    assert_eq!(pending.state, EmailDraftState::PendingApproval);
    assert!(
        store
            .transition_email_draft(draft.id, EmailDraftState::Queued, now, None)
            .await
            .is_err()
    );
    let approved = store
        .transition_email_draft(draft.id, EmailDraftState::Approved, now, None)
        .await
        .unwrap();
    assert!(approved.approved_at.is_some());
    let queued = store
        .transition_email_draft(draft.id, EmailDraftState::Queued, now, None)
        .await
        .unwrap();
    assert_eq!(queued.state, EmailDraftState::Queued);
    assert_eq!(
        store
            .list_email_drafts(workspace.id, Some(EmailDraftState::Queued), 10)
            .await
            .unwrap()
            .len(),
        1
    );
    assert!(store.get_email_draft(draft.id).await.unwrap().is_some());
}

#[tokio::test]
async fn email_draft_cancel_is_idempotent_from_queued() {
    let store = Store::open_in_memory().unwrap();
    let workspace = store.get_or_create_default_workspace().await.unwrap();
    let now = now_ms();
    let draft = EmailDraft {
        id: sbot_domain::EmailDraftId::new(),
        workspace_id: workspace.id,
        to_address: "owner@example.com".to_owned(),
        subject: "Cancel me".to_owned(),
        body: "Body".to_owned(),
        in_reply_to: None,
        references: Vec::new(),
        state: EmailDraftState::Draft,
        created_by: "local".to_owned(),
        created_at: now,
        updated_at: now,
        approved_at: None,
        rejected_at: None,
        error: None,
    };
    store.create_email_draft(draft.clone()).await.unwrap();
    store
        .transition_email_draft(draft.id, EmailDraftState::PendingApproval, now, None)
        .await
        .unwrap();
    store
        .transition_email_draft(draft.id, EmailDraftState::Approved, now, None)
        .await
        .unwrap();
    store
        .transition_email_draft(draft.id, EmailDraftState::Queued, now, None)
        .await
        .unwrap();

    let cancelled = store
        .cancel_email_draft(draft.id, Some("user changed their mind"))
        .await
        .unwrap();
    assert_eq!(cancelled.state, EmailDraftState::Rejected);
    assert!(cancelled.rejected_at.is_some());
    assert_eq!(cancelled.error.as_deref(), Some("user changed their mind"));

    let again = store.cancel_email_draft(draft.id, None).await.unwrap();
    assert_eq!(again, cancelled, "repeated cancellation is a no-op");

    let events = store.events_since(workspace.id, 0, 100).await.unwrap();
    assert!(
        events
            .iter()
            .any(|event| event.kind == EventKind::EmailDraftUpdated
                && event.aggregate_id == draft.id.as_str()
                && event.payload["state"] == json!("rejected"))
    );
}

#[tokio::test]
async fn default_workspace_is_created_once() {
    let store = Store::open_in_memory().unwrap();
    let first = store.get_or_create_default_workspace().await.unwrap();
    let second = store.get_or_create_default_workspace().await.unwrap();
    assert_eq!(first.id, second.id);
    assert_eq!(store.list_workspaces().await.unwrap().len(), 1);
}

fn context_pack(workspace_id: WorkspaceId, name: &str) -> ContextPack {
    ContextPack {
        id: ContextPackId::new(),
        workspace_id,
        task_id: None,
        name: Some(name.to_owned()),
        sources: vec![
            ContextSource {
                kind: ContextSourceKind::File,
                uri: "notes.md".to_owned(),
                label: Some("notes".to_owned()),
            },
            ContextSource {
                kind: ContextSourceKind::Url,
                uri: "https://example.com/article".to_owned(),
                label: None,
            },
        ],
        state: ContextPackState::Active,
        created_at: now_ms(),
    }
}

#[tokio::test]
async fn context_pack_crud_attach_and_workspace_isolation() {
    let store = Store::open_in_memory().unwrap();
    let (ws, _channel, thread) = seed(&store).await;
    let other = store.create_workspace(workspace()).await.unwrap();

    let pack = store
        .create_context_pack(context_pack(ws.id, "Research"))
        .await
        .unwrap();
    assert_eq!(pack.sources.len(), 2);
    assert_eq!(
        store.get_context_pack(pack.id).await.unwrap(),
        Some(pack.clone())
    );

    let other_pack = store
        .create_context_pack(context_pack(other.id, "Other"))
        .await
        .unwrap();
    let listed = store.list_context_packs(ws.id, None).await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, pack.id);
    assert_eq!(
        store
            .list_context_packs(other.id, None)
            .await
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        store
            .list_context_packs(ws.id, Some(ContextPackState::Archived))
            .await
            .unwrap()
            .len(),
        0
    );

    let updated_sources = vec![ContextSource {
        kind: ContextSourceKind::Folder,
        uri: "docs".to_owned(),
        label: None,
    }];
    let updated = store
        .update_context_pack_sources(pack.id, updated_sources.clone())
        .await
        .unwrap();
    assert_eq!(updated.sources, updated_sources);

    let task = task(ws.id, Some(thread.id));
    let run = run(task.id);
    let (task, _run) = store.create_task_with_run(task, run).await.unwrap();
    let attached = store
        .attach_context_pack_to_task(pack.id, task.id)
        .await
        .unwrap();
    assert_eq!(attached.task_id, Some(task.id));
    let active = store
        .active_context_pack_for_task(task.id)
        .await
        .unwrap()
        .expect("attached pack");
    assert_eq!(active.id, pack.id);

    // Idempotent re-attach.
    let again = store
        .attach_context_pack_to_task(pack.id, task.id)
        .await
        .unwrap();
    assert_eq!(again.task_id, Some(task.id));

    // Attaching across workspaces is rejected.
    let err = store
        .attach_context_pack_to_task(other_pack.id, task.id)
        .await
        .unwrap_err();
    assert!(matches!(err, StoreError::Validation(_)));

    let archived = store.archive_context_pack(pack.id).await.unwrap();
    assert_eq!(archived.state, ContextPackState::Archived);
    assert!(
        store
            .active_context_pack_for_task(task.id)
            .await
            .unwrap()
            .is_none()
    );
    // Re-archiving is idempotent.
    assert_eq!(
        store.archive_context_pack(pack.id).await.unwrap().state,
        ContextPackState::Archived
    );

    // Deleting a pack never deletes or blocks the attached task.
    store.delete_context_pack(pack.id).await.unwrap();
    assert!(store.get_context_pack(pack.id).await.unwrap().is_none());
    assert_eq!(store.get_task(task.id).await.unwrap().unwrap().id, task.id);
    assert!(store.delete_context_pack(pack.id).await.is_err());

    // Audit events carry change markers but never source bodies.
    let events = store.events_since(ws.id, 0, 100).await.unwrap();
    let changes: Vec<String> = events
        .iter()
        .filter(|event| event.kind == EventKind::AuditRecorded)
        .filter_map(|event| event.payload.get("change"))
        .filter_map(serde_json::Value::as_str)
        .filter(|change| change.starts_with("context_pack_"))
        .map(str::to_owned)
        .collect();
    for expected in [
        "context_pack_created",
        "context_pack_updated",
        "context_pack_attached",
        "context_pack_archived",
        "context_pack_deleted",
    ] {
        assert!(
            changes.iter().any(|change| change == expected),
            "missing audit change {expected}: {changes:?}"
        );
    }
    assert!(
        events
            .iter()
            .all(|event| !event.payload.to_string().contains("source body")),
        "audit events must not contain source content"
    );

    // Creation can attach directly, but only to a task in the pack workspace.
    let preattached = store
        .create_context_pack(ContextPack {
            id: ContextPackId::new(),
            task_id: Some(task.id),
            ..context_pack(ws.id, "Preattached")
        })
        .await
        .unwrap();
    assert_eq!(preattached.task_id, Some(task.id));
    let wrong_task = store
        .create_context_pack(ContextPack {
            id: ContextPackId::new(),
            task_id: Some(task.id),
            ..context_pack(other.id, "Wrong task workspace")
        })
        .await
        .unwrap_err();
    assert!(matches!(wrong_task, StoreError::Validation(_)));
}

async fn memory_version_count(store: &Store, memory_id: sbot_domain::MemoryId) -> i64 {
    store
        .with_read(|conn| {
            conn.query_row(
                "SELECT COUNT(*) FROM memory_versions WHERE memory_id = ?1",
                [memory_id.as_str()],
                |row| row.get(0),
            )
            .map_err(StoreError::from)
        })
        .await
        .unwrap()
}

#[tokio::test]
async fn memory_insert_records_initial_version() {
    let store = Store::open_in_memory().unwrap();
    let ws = store.create_workspace(workspace()).await.unwrap();
    let mem = memory(
        ws.id,
        "Style",
        "Use USD",
        MemoryState::Active,
        MemoryTier::Core,
    );
    store.insert_memory(mem.clone()).await.unwrap();

    let versions = store.list_memory_versions(mem.id, 10).await.unwrap();
    assert_eq!(versions.len(), 1);
    assert_eq!(versions[0].version, 1);
    assert_eq!(versions[0].title, "Style");
    assert_eq!(versions[0].content, "Use USD");
    assert_eq!(versions[0].tier, MemoryTier::Core);
    assert_eq!(versions[0].state, MemoryState::Active);
    assert_eq!(versions[0].edited_by, "user");
    assert!(versions[0].reason.is_none());
    assert!(versions[0].source_ref.as_deref() == Some("test"));

    let fetched = store.get_memory_version(mem.id, 1).await.unwrap();
    assert_eq!(fetched.id, versions[0].id);
}

#[tokio::test]
async fn memory_noop_update_does_not_append_a_version() {
    let store = Store::open_in_memory().unwrap();
    let ws = store.create_workspace(workspace()).await.unwrap();
    let mem = memory(
        ws.id,
        "Region",
        "EMEA",
        MemoryState::Active,
        MemoryTier::Semantic,
    );
    store.insert_memory(mem.clone()).await.unwrap();

    let unchanged = store.get_memory(mem.id).await.unwrap().unwrap();
    store.update_memory(unchanged).await.unwrap();
    assert_eq!(memory_version_count(&store, mem.id).await, 1);

    // Changes outside the versioned field set (scope/sensitivity/source_ref)
    // do not create versions either.
    let mut unversioned = store.get_memory(mem.id).await.unwrap().unwrap();
    unversioned.scope_id = "another-scope".to_owned();
    unversioned.sensitivity = Sensitivity::Secret;
    unversioned.source_ref = Some("other".to_owned());
    store.update_memory(unversioned).await.unwrap();
    assert_eq!(memory_version_count(&store, mem.id).await, 1);
}

#[tokio::test]
async fn memory_updates_append_versions_newest_first() {
    let store = Store::open_in_memory().unwrap();
    let ws = store.create_workspace(workspace()).await.unwrap();
    let mem = memory(
        ws.id,
        "Report",
        "daily",
        MemoryState::Candidate,
        MemoryTier::Semantic,
    );
    store.insert_memory(mem.clone()).await.unwrap();

    let mut updated = store.get_memory(mem.id).await.unwrap().unwrap();
    updated.title = "Report cadence".to_owned();
    updated.content = "weekly".to_owned();
    store
        .update_memory_audited(updated, "user", Some("correct cadence".to_owned()))
        .await
        .unwrap();

    let mut archived = store.get_memory(mem.id).await.unwrap().unwrap();
    archived.state = MemoryState::Archived;
    store.update_memory(archived).await.unwrap();

    let versions = store.list_memory_versions(mem.id, 10).await.unwrap();
    assert_eq!(versions.len(), 3);
    assert_eq!(
        versions.iter().map(|v| v.version).collect::<Vec<_>>(),
        vec![3, 2, 1]
    );
    assert_eq!(versions[1].title, "Report cadence");
    assert_eq!(versions[1].content, "weekly");
    assert_eq!(versions[1].edited_by, "user");
    assert_eq!(versions[1].reason.as_deref(), Some("correct cadence"));
    assert_eq!(versions[0].state, MemoryState::Archived);
    assert_eq!(versions[2].state, MemoryState::Candidate);

    // Limits apply to the newest versions.
    let limited = store.list_memory_versions(mem.id, 1).await.unwrap();
    assert_eq!(limited.len(), 1);
    assert_eq!(limited[0].version, 3);
}

#[tokio::test]
async fn memory_rollback_restores_snapshot_and_appends_version() {
    let store = Store::open_in_memory().unwrap();
    let ws = store.create_workspace(workspace()).await.unwrap();
    let mem = memory(
        ws.id,
        "Release",
        "v1",
        MemoryState::Active,
        MemoryTier::Semantic,
    );
    store.insert_memory(mem.clone()).await.unwrap();

    let mut changed = store.get_memory(mem.id).await.unwrap().unwrap();
    changed.title = "Release plan".to_owned();
    changed.content = "v2".to_owned();
    changed.state = MemoryState::Archived;
    changed.pinned = true;
    changed.confidence = 0.4;
    store.update_memory(changed).await.unwrap();

    let restored = store
        .rollback_memory(mem.id, 1, "user", Some("revert accidental edit".to_owned()))
        .await
        .unwrap();
    assert_eq!(restored.title, "Release");
    assert_eq!(restored.content, "v1");
    assert_eq!(restored.state, MemoryState::Active);
    assert!(!restored.pinned);
    assert_eq!(restored.confidence, 0.9);
    assert!(restored.updated_at >= mem.updated_at);

    let stored = store.get_memory(mem.id).await.unwrap().unwrap();
    assert_eq!(stored.title, "Release");
    assert_eq!(stored.content, "v1");

    let versions = store.list_memory_versions(mem.id, 10).await.unwrap();
    assert_eq!(versions.len(), 3);
    assert_eq!(versions[0].version, 3);
    assert_eq!(versions[0].title, "Release");
    assert_eq!(versions[0].edited_by, "user");
    assert_eq!(
        versions[0].reason.as_deref(),
        Some("revert accidental edit")
    );
    // History is preserved.
    assert_eq!(versions[1].version, 2);
    assert_eq!(versions[1].content, "v2");
    assert_eq!(versions[2].version, 1);
}

#[tokio::test]
async fn memory_version_lookup_and_rollback_reject_mismatches() {
    let store = Store::open_in_memory().unwrap();
    let ws = store.create_workspace(workspace()).await.unwrap();
    let first = memory(
        ws.id,
        "First",
        "one",
        MemoryState::Active,
        MemoryTier::Semantic,
    );
    let second = memory(
        ws.id,
        "Second",
        "two",
        MemoryState::Active,
        MemoryTier::Semantic,
    );
    store.insert_memory(first.clone()).await.unwrap();
    store.insert_memory(second.clone()).await.unwrap();

    let mut changed = store.get_memory(first.id).await.unwrap().unwrap();
    changed.content = "one, revised".to_owned();
    store.update_memory(changed).await.unwrap();

    // Version 2 exists for `first`, not for `second`.
    assert!(matches!(
        store.get_memory_version(second.id, 2).await.unwrap_err(),
        StoreError::NotFound {
            kind: "memory_version",
            ..
        }
    ));
    assert!(matches!(
        store
            .rollback_memory(second.id, 2, "user", None)
            .await
            .unwrap_err(),
        StoreError::NotFound {
            kind: "memory_version",
            ..
        }
    ));
    assert!(matches!(
        store
            .rollback_memory(first.id, 0, "user", None)
            .await
            .unwrap_err(),
        StoreError::Validation(_)
    ));
    assert_eq!(memory_version_count(&store, second.id).await, 1);
}

#[tokio::test]
async fn deleting_a_memory_cascades_its_versions() {
    let store = Store::open_in_memory().unwrap();
    let ws = store.create_workspace(workspace()).await.unwrap();
    let mem = memory(
        ws.id,
        "Temporary",
        "remove me",
        MemoryState::Active,
        MemoryTier::Semantic,
    );
    store.insert_memory(mem.clone()).await.unwrap();

    let mut changed = store.get_memory(mem.id).await.unwrap().unwrap();
    changed.content = "updated before delete".to_owned();
    store.update_memory(changed).await.unwrap();
    assert_eq!(memory_version_count(&store, mem.id).await, 2);

    store.delete_memory(mem.id).await.unwrap();
    assert_eq!(memory_version_count(&store, mem.id).await, 0);
    assert!(matches!(
        store.list_memory_versions(mem.id, 10).await.unwrap_err(),
        StoreError::NotFound { kind: "memory", .. }
    ));
}

fn member(
    workspace_id: WorkspaceId,
    user_id: &str,
    role: MemberRole,
    status: MemberStatus,
) -> WorkspaceMember {
    WorkspaceMember {
        workspace_id,
        user_id: user_id.to_owned(),
        role,
        status,
        created_at: now_ms(),
    }
}

fn delegation(
    workspace_id: WorkspaceId,
    from_user: &str,
    to_user: &str,
    scope: DelegationScope,
    scope_ref: Option<&str>,
    expires_at: Option<chrono::DateTime<chrono::Utc>>,
) -> ApprovalDelegation {
    ApprovalDelegation {
        id: DelegationId::new(),
        workspace_id,
        from_user: from_user.to_owned(),
        to_user: to_user.to_owned(),
        scope,
        scope_ref: scope_ref.map(str::to_owned),
        state: DelegationState::Active,
        expires_at,
        created_at: now_ms(),
    }
}

#[tokio::test]
async fn members_upsert_replace_and_keep_a_single_owner() {
    let store = Store::open_in_memory().unwrap();
    let ws = store.create_workspace(workspace()).await.unwrap();

    let alice = member(ws.id, "alice", MemberRole::Owner, MemberStatus::Active);
    let created_at = alice.created_at;
    let stored = store.upsert_member(alice).await.unwrap();
    assert_eq!(stored.role, MemberRole::Owner);
    assert_eq!(stored.status, MemberStatus::Active);

    // A second non-revoked owner is rejected while alice still owns the workspace.
    assert!(matches!(
        store
            .upsert_member(member(
                ws.id,
                "bob",
                MemberRole::Owner,
                MemberStatus::Active
            ))
            .await
            .unwrap_err(),
        StoreError::Conflict(_)
    ));

    // Re-upserting the same user replaces role/status but keeps created_at.
    let updated = store
        .upsert_member(member(
            ws.id,
            "alice",
            MemberRole::Approver,
            MemberStatus::Invited,
        ))
        .await
        .unwrap();
    assert_eq!(updated.role, MemberRole::Approver);
    assert_eq!(updated.status, MemberStatus::Invited);
    assert_eq!(updated.created_at, created_at);
    assert_eq!(store.list_members(ws.id).await.unwrap().len(), 1);

    // Once the owner role is gone another owner may be added.
    store
        .set_member_status(ws.id, "alice", MemberStatus::Revoked)
        .await
        .unwrap();
    store
        .upsert_member(member(
            ws.id,
            "bob",
            MemberRole::Owner,
            MemberStatus::Active,
        ))
        .await
        .unwrap();
    assert_eq!(store.list_members(ws.id).await.unwrap().len(), 2);
    assert_eq!(
        store
            .get_member(ws.id, "alice")
            .await
            .unwrap()
            .unwrap()
            .status,
        MemberStatus::Revoked
    );
    assert!(store.get_member(ws.id, "nobody").await.unwrap().is_none());
    assert!(matches!(
        store
            .upsert_member(member(
                ws.id,
                "  ",
                MemberRole::Member,
                MemberStatus::Active
            ))
            .await
            .unwrap_err(),
        StoreError::Validation(_)
    ));
    assert!(matches!(
        store
            .set_member_status(ws.id, "nobody", MemberStatus::Active)
            .await
            .unwrap_err(),
        StoreError::NotFound { kind: "member", .. }
    ));
}

#[tokio::test]
async fn delegations_validate_and_resolve_approval_rule_scopes() {
    let store = Store::open_in_memory().unwrap();
    let ws = store.create_workspace(workspace()).await.unwrap();
    let approval_ref = "apr_01J8Z9V6R6A0M2N4P6Q8S0T2V0";
    let now = now_ms();

    // Self-delegation, empty participants and past expiry are rejected.
    for invalid in [
        delegation(
            ws.id,
            "alice",
            "alice",
            DelegationScope::Approval,
            None,
            None,
        ),
        delegation(ws.id, "alice", "  ", DelegationScope::Approval, None, None),
        delegation(
            ws.id,
            "alice",
            "bob",
            DelegationScope::Approval,
            None,
            Some(now - Duration::minutes(1)),
        ),
    ] {
        assert!(matches!(
            store.create_delegation(invalid).await.unwrap_err(),
            StoreError::Validation(_)
        ));
    }

    let specific = store
        .create_delegation(delegation(
            ws.id,
            "owner",
            "alice",
            DelegationScope::Approval,
            Some(approval_ref),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(specific.state, DelegationState::Active);
    assert_eq!(
        store.get_delegation(specific.id).await.unwrap(),
        Some(specific.clone())
    );

    let found = store
        .active_delegation_for(
            ws.id,
            "alice",
            DelegationScope::Approval,
            Some(approval_ref),
            now,
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(found.id, specific.id);
    assert!(
        store
            .active_delegation_for(
                ws.id,
                "alice",
                DelegationScope::Approval,
                Some("apr_other"),
                now
            )
            .await
            .unwrap()
            .is_none()
    );

    // A global approval delegation matches any approval.
    let global = store
        .create_delegation(delegation(
            ws.id,
            "owner",
            "carol",
            DelegationScope::Approval,
            None,
            None,
        ))
        .await
        .unwrap();
    assert_eq!(
        store
            .active_delegation_for(
                ws.id,
                "carol",
                DelegationScope::Approval,
                Some("apr_other"),
                now
            )
            .await
            .unwrap()
            .unwrap()
            .id,
        global.id
    );

    // Rule delegations match their exact policy rule, not approvals.
    let rule = store
        .create_delegation(delegation(
            ws.id,
            "owner",
            "dave",
            DelegationScope::Rule,
            Some("email-send-needs-approval"),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(
        store
            .active_delegation_for(
                ws.id,
                "dave",
                DelegationScope::Rule,
                Some("email-send-needs-approval"),
                now
            )
            .await
            .unwrap()
            .unwrap()
            .id,
        rule.id
    );
    assert!(
        store
            .active_delegation_for(ws.id, "dave", DelegationScope::Rule, Some("other"), now)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .active_delegation_for(ws.id, "dave", DelegationScope::Approval, None, now)
            .await
            .unwrap()
            .is_none()
    );

    // Channel delegations never authorize an approval in M1.
    store
        .create_delegation(delegation(
            ws.id,
            "owner",
            "erin",
            DelegationScope::Channel,
            Some("ch_01J8Z9V6R6A0M2N4P6Q8S0T2V0"),
            None,
        ))
        .await
        .unwrap();
    assert!(
        store
            .active_delegation_for(ws.id, "erin", DelegationScope::Approval, None, now)
            .await
            .unwrap()
            .is_none()
    );

    // Revocation removes it from active lookups but keeps it in history.
    store.revoke_delegation(specific.id).await.unwrap();
    assert!(
        store
            .active_delegation_for(
                ws.id,
                "alice",
                DelegationScope::Approval,
                Some(approval_ref),
                now
            )
            .await
            .unwrap()
            .is_none()
    );
    let active = store.list_delegations(ws.id, false).await.unwrap();
    assert!(
        active
            .iter()
            .all(|item| item.state == DelegationState::Active)
    );
    let all = store.list_delegations(ws.id, true).await.unwrap();
    assert!(all.iter().any(|item| item.id == specific.id));
    // Revoking twice is idempotent.
    let revoked = store.revoke_delegation(specific.id).await.unwrap();
    assert_eq!(revoked.state, DelegationState::Revoked);
    assert!(matches!(
        store
            .revoke_delegation(DelegationId::new())
            .await
            .unwrap_err(),
        StoreError::NotFound {
            kind: "delegation",
            ..
        }
    ));
}

#[tokio::test]
async fn expired_delegations_are_not_active() {
    let store = Store::open_in_memory().unwrap();
    let ws = store.create_workspace(workspace()).await.unwrap();
    let created = store
        .create_delegation(delegation(
            ws.id,
            "owner",
            "alice",
            DelegationScope::Approval,
            None,
            Some(now_ms() + Duration::minutes(10)),
        ))
        .await
        .unwrap();

    let later = now_ms() + Duration::minutes(11);
    assert!(
        store
            .active_delegation_for(ws.id, "alice", DelegationScope::Approval, None, later)
            .await
            .unwrap()
            .is_none()
    );
    // The row is still stored; only effective lookups treat it as expired.
    assert_eq!(
        store.list_delegations(ws.id, true).await.unwrap()[0].id,
        created.id
    );
}

#[tokio::test]
async fn recording_a_delegation_survives_the_approval_decision() {
    let store = Store::open_in_memory().unwrap();
    let ws = store.create_workspace(workspace()).await.unwrap();
    let task = task(ws.id, None);
    let run = run(task.id);
    let approval = approval(ws.id, task.id, run.id);
    let approval_id = approval.id;
    store.create_task_with_run(task, run).await.unwrap();
    store.create_approval(approval).await.unwrap();
    let delegation_id = DelegationId::new().to_string();

    let recorded = store
        .set_approval_delegation(approval_id, Some(&delegation_id), "alice")
        .await
        .unwrap();
    assert_eq!(
        recorded.delegation_id.as_deref(),
        Some(delegation_id.as_str())
    );
    assert_eq!(recorded.decided_by.as_deref(), Some("alice"));

    let decided = store
        .decide_approval(
            approval_id,
            ApprovalState::Approved,
            Some(ApprovalDecision::Approve),
            "alice",
            false,
        )
        .await
        .unwrap();
    assert_eq!(decided.delegation_id, Some(delegation_id));
    assert_eq!(decided.decided_by.as_deref(), Some("alice"));

    // A terminal approval cannot take a late delegation record.
    assert!(matches!(
        store
            .set_approval_delegation(approval_id, None, "bob")
            .await
            .unwrap_err(),
        StoreError::Conflict(_)
    ));
}

#[tokio::test]
async fn integrity_check_reports_ok_and_schema_version() {
    let store = Store::open_in_memory().expect("store");
    store
        .get_or_create_default_workspace()
        .await
        .expect("workspace");
    let report = store.integrity_check().await.expect("integrity");
    assert_eq!(report.quick_check, "ok");
    assert_eq!(report.foreign_key_violations, 0);
    // Migrations are forward-only and the expected head grows over time.
    assert!(
        report.schema_version >= 13,
        "schema version should include every embedded migration: {report:?}"
    );
    assert!(report.ok);
}

#[tokio::test]
async fn backup_copies_events_and_refuses_overwrite() {
    let dir = tempfile::tempdir().expect("tempdir");
    let database = dir.path().join("sbot.db");
    let store = Store::open(&database).expect("store");
    let workspace = store
        .get_or_create_default_workspace()
        .await
        .expect("workspace");
    let latest = store.latest_seq(workspace.id).await.expect("seq");
    assert!(latest > 0);

    let destination = dir.path().join("nested/backups/sbot-backup.db");
    let bytes = store.backup_to(&destination, false).await.expect("backup");
    assert!(bytes > 0);
    assert!(destination.exists());

    let copy = Store::open(&destination).expect("open backup");
    assert_eq!(
        copy.latest_seq(workspace.id).await.expect("backup seq"),
        latest
    );
    let report = copy.integrity_check().await.expect("backup integrity");
    assert!(report.ok);

    assert!(matches!(
        store.backup_to(&destination, false).await,
        Err(StoreError::Conflict(_))
    ));
}

#[tokio::test]
async fn rebuild_repairs_corrupt_projection_and_preserves_events() {
    let dir = tempfile::tempdir().expect("tempdir");
    let database = dir.path().join("sbot.db");
    let store = Store::open(&database).expect("store");
    let workspace = store
        .get_or_create_default_workspace()
        .await
        .expect("workspace");

    let draft = task(workspace.id, None);
    let (task, run) = store
        .create_task_with_run(draft.clone(), run(draft.id))
        .await
        .expect("task and run");
    let task = store
        .update_task_state(task.id, TaskState::Running, Some("test"))
        .await
        .expect("task running");
    let run = store
        .update_run_state(run.id, RunState::Running, Some("test"))
        .await
        .expect("run running");
    let report = TaskReport {
        summary: "completed by test".to_owned(),
        ..TaskReport::default()
    };
    store
        .set_run_report(run.id, report.clone())
        .await
        .expect("report");
    let run = store
        .update_run_state(run.id, RunState::Completed, Some("test"))
        .await
        .expect("run completed");
    let task = store
        .update_task_state(task.id, TaskState::Done, Some("test"))
        .await
        .expect("task done");
    let latest = store.latest_seq(workspace.id).await.expect("seq");
    let events_before = store
        .events_since(workspace.id, 0, usize::MAX)
        .await
        .expect("events");

    {
        let conn = Connection::open(&database).expect("raw connection");
        conn.execute(
            "UPDATE tasks SET state = 'running', title = 'corrupted', ended_at = NULL
             WHERE id = ?1",
            params![task.id.as_str()],
        )
        .expect("corrupt task");
        conn.execute(
            "UPDATE runs SET state = 'waiting_input', report_json = NULL, ended_at = NULL
             WHERE id = ?1",
            params![run.id.as_str()],
        )
        .expect("corrupt run");
    }

    let rebuilt = store
        .rebuild_task_projections(workspace.id)
        .await
        .expect("rebuild");
    assert!(rebuilt.scanned_events >= 7);
    assert_eq!(rebuilt.repaired_tasks, 1);
    assert_eq!(rebuilt.repaired_runs, 1);

    let repaired_task = store
        .get_task(task.id)
        .await
        .expect("task")
        .expect("task exists");
    assert_eq!(repaired_task.state, TaskState::Done);
    assert_eq!(repaired_task.title, "Investigate incident");
    assert!(repaired_task.ended_at.is_some());
    let repaired_run = store
        .get_run(run.id)
        .await
        .expect("run")
        .expect("run exists");
    assert_eq!(repaired_run.state, RunState::Completed);
    assert_eq!(repaired_run.report, Some(report));
    assert!(repaired_run.ended_at.is_some());

    let events_after = store
        .events_since(workspace.id, 0, usize::MAX)
        .await
        .expect("events");
    assert_eq!(events_after, events_before);
    assert_eq!(
        store.latest_seq(workspace.id).await.expect("seq"),
        latest,
        "events are never rewritten by a rebuild"
    );

    let again = store
        .rebuild_task_projections(workspace.id)
        .await
        .expect("second rebuild");
    assert_eq!(again.repaired_tasks, 0);
    assert_eq!(again.repaired_runs, 0);
}

#[tokio::test]
async fn unfinished_queries_filter_terminal_states_and_workspace() {
    let store = Store::open_in_memory().expect("store");
    let alpha = store
        .get_or_create_default_workspace()
        .await
        .expect("alpha");
    let beta = store
        .create_workspace(Workspace {
            id: WorkspaceId::new(),
            name: "Beta".to_owned(),
            settings: json!({}),
            created_at: now_ms(),
        })
        .await
        .expect("beta");

    let draft = task(alpha.id, None);
    let (alpha_task, alpha_run) = store
        .create_task_with_run(draft.clone(), run(draft.id))
        .await
        .expect("alpha task");
    store
        .update_task_state(alpha_task.id, TaskState::Running, Some("test"))
        .await
        .expect("alpha task running");
    store
        .update_run_state(alpha_run.id, RunState::Running, Some("test"))
        .await
        .expect("alpha run running");

    let draft = task(beta.id, None);
    let (beta_task, beta_run) = store
        .create_task_with_run(draft.clone(), run(draft.id))
        .await
        .expect("beta task");
    store
        .update_task_state(beta_task.id, TaskState::Running, Some("test"))
        .await
        .expect("beta task running");
    store
        .update_run_state(beta_run.id, RunState::Running, Some("test"))
        .await
        .expect("beta run running");

    let draft = task(alpha.id, None);
    let (done_task, done_run) = store
        .create_task_with_run(draft.clone(), run(draft.id))
        .await
        .expect("done task");
    store
        .update_task_state(done_task.id, TaskState::Running, Some("test"))
        .await
        .expect("done task running");
    store
        .update_run_state(done_run.id, RunState::Running, Some("test"))
        .await
        .expect("done run running");
    store
        .update_run_state(done_run.id, RunState::Completed, Some("test"))
        .await
        .expect("done run completed");
    store
        .update_task_state(done_task.id, TaskState::Done, Some("test"))
        .await
        .expect("done task done");

    let all_tasks = store.list_unfinished_tasks(None).await.expect("all tasks");
    assert_eq!(all_tasks.len(), 2);
    let alpha_tasks = store
        .list_unfinished_tasks(Some(alpha.id))
        .await
        .expect("alpha tasks");
    assert_eq!(alpha_tasks.len(), 1);
    assert_eq!(alpha_tasks[0].id, alpha_task.id);

    let all_runs = store.list_unfinished_runs(None).await.expect("all runs");
    assert_eq!(all_runs.len(), 2);
    let beta_runs = store
        .list_unfinished_runs(Some(beta.id))
        .await
        .expect("beta runs");
    assert_eq!(beta_runs.len(), 1);
    assert_eq!(beta_runs[0].id, beta_run.id);
}

#[tokio::test]
async fn replay_workspace_visits_every_event_in_order() {
    let store = Store::open_in_memory().expect("store");
    let workspace = store
        .get_or_create_default_workspace()
        .await
        .expect("workspace");
    for _ in 0..5 {
        store
            .append_event(
                workspace.id,
                EventKind::TriggerFiltered,
                "replay-test",
                json!({}),
            )
            .await
            .expect("event");
    }

    let mut seqs = Vec::new();
    let visited = store
        .replay_workspace(workspace.id, |event| {
            seqs.push(event.seq);
            Ok(())
        })
        .await
        .expect("replay");
    assert_eq!(visited as usize, seqs.len());
    assert_eq!(visited, 6, "workspace_created plus five events");
    assert!(seqs.windows(2).all(|pair| pair[0] < pair[1]));
    assert_eq!(
        seqs.last().copied(),
        Some(store.latest_seq(workspace.id).await.expect("seq"))
    );
}

fn terminal_task(workspace_id: WorkspaceId) -> Task {
    Task {
        state: TaskState::Done,
        ended_at: Some(now_ms()),
        ..task(workspace_id, None)
    }
}

fn task_notification(
    workspace_id: WorkspaceId,
    task_id: sbot_domain::TaskId,
    title: &str,
) -> Notification {
    let mut notification = notification(workspace_id, "alice", NotificationCategory::NeedsInput);
    notification.title = title.to_owned();
    notification.payload = json!({ "task_id": task_id, "prompt": "sensitive prompt" });
    notification
}

#[tokio::test]
async fn purge_task_deletes_owned_rows_events_and_notifications_but_keeps_audit() {
    let store = Store::open_in_memory().unwrap();
    let (workspace, _channel, thread) = seed(&store).await;
    let target = Task {
        thread_id: Some(thread.id),
        ..terminal_task(workspace.id)
    };
    let target_run = run(target.id);
    let (target, target_run) = store
        .create_task_with_run(target, target_run)
        .await
        .unwrap();
    let approval = store
        .create_approval(approval(workspace.id, target.id, target_run.id))
        .await
        .unwrap();
    let _artifact = store
        .create_artifact(Artifact {
            id: sbot_domain::ArtifactId::new(),
            task_id: target.id,
            kind: "report".to_owned(),
            uri: "file:///tmp/report.md".to_owned(),
            metadata: json!({"bytes": 1}),
            created_at: now_ms(),
        })
        .await
        .unwrap();
    let _receipt = store
        .upsert_receipt(Receipt {
            id: sbot_domain::ReceiptId::new(),
            workspace_id: workspace.id,
            task_id: target.id,
            actions: Vec::new(),
            state: UndoState::NotReversible,
            undo_expires_at: None,
            undone_at: None,
            created_at: now_ms(),
        })
        .await
        .unwrap();
    let _notice = store
        .create_notification(task_notification(workspace.id, target.id, "Purge me"))
        .await
        .unwrap();
    // A second task and an unrelated notification must survive untouched.
    let survivor = terminal_task(workspace.id);
    let survivor_id = survivor.id;
    let (survivor, _survivor_run) = store
        .create_task_with_run(survivor, run(survivor_id))
        .await
        .unwrap();
    let unrelated = store
        .create_notification(notification(
            workspace.id,
            "bob",
            NotificationCategory::Completed,
        ))
        .await
        .unwrap();
    let audit = store
        .append_audit(
            workspace.id,
            "local",
            "settings.update",
            "workspace",
            json!({"task_id": target.id}),
        )
        .await
        .unwrap();
    let before = store.stats(workspace.id).await.unwrap();

    let report = store.purge_task(target.id).await.unwrap();

    assert_eq!(
        report,
        crate::TaskPurgeReport {
            task_id: target.id,
            runs: 1,
            approvals: 1,
            artifacts: 1,
            receipts: 1,
            // task_created, run_started, approval_requested, artifact_created,
            // receipt_created and notification_created.
            events: 6,
            notifications: 1,
        }
    );
    assert_eq!(store.get_task(target.id).await.unwrap(), None);
    assert!(store.list_runs(target.id).await.unwrap().is_empty());
    assert!(store.list_artifacts(target.id).await.unwrap().is_empty());
    assert_eq!(store.get_receipt(target.id).await.unwrap(), None);
    assert!(store.get_approval(approval.id).await.unwrap().is_none());
    assert_eq!(
        store.list_notifications(workspace.id, true).await.unwrap(),
        vec![unrelated.clone()]
    );

    // The other task's rows and events stay intact.
    assert!(store.get_task(survivor.id).await.unwrap().is_some());
    assert_eq!(store.list_runs(survivor.id).await.unwrap().len(), 1);
    assert_eq!(
        store.stats(workspace.id).await.unwrap().events,
        before.events - report.events
    );

    // Audit rows are retained and the chain still verifies.
    let audit_entries = store.list_audit(workspace.id, 10).await.unwrap();
    assert_eq!(audit_entries.len(), 1);
    assert_eq!(audit_entries[0].id, audit.id);
    assert!(store.verify_audit_chain(workspace.id).await.unwrap());

    // Purging again reports the task as missing.
    assert!(matches!(
        store.purge_task(target.id).await.unwrap_err(),
        StoreError::NotFound { kind: "task", .. }
    ));
    assert_eq!(
        store.get_task(survivor.id).await.unwrap().unwrap().state,
        TaskState::Done
    );
}

#[tokio::test]
async fn purge_task_rejects_missing_and_non_terminal_tasks() {
    let store = Store::open_in_memory().unwrap();
    let (workspace, _channel, _thread) = seed(&store).await;

    let missing = sbot_domain::TaskId::new();
    let error = store.purge_task(missing).await.unwrap_err();
    assert!(matches!(error, StoreError::NotFound { kind: "task", .. }));

    let running = Task {
        state: TaskState::Running,
        ..task(workspace.id, None)
    };
    let running_id = running.id;
    let (running, _run) = store
        .create_task_with_run(running, run(running_id))
        .await
        .unwrap();
    let error = store.purge_task(running.id).await.unwrap_err();
    assert!(matches!(error, StoreError::Conflict(_)));
    assert!(store.get_task(running.id).await.unwrap().is_some());

    // An audit-only workspace is untouched by a rejected purge.
    assert!(store.verify_audit_chain(workspace.id).await.unwrap());
}

#[tokio::test]
async fn purge_workspace_deletes_all_owned_rows_and_keeps_other_workspaces() {
    let store = Store::open_in_memory().unwrap();
    let (target, target_channel, target_thread) = seed(&store).await;

    let task = Task {
        thread_id: Some(target_thread.id),
        ..terminal_task(target.id)
    };
    let task_id = task.id;
    let (task, task_run) = store
        .create_task_with_run(task, run(task_id))
        .await
        .unwrap();
    let _approval = store
        .create_approval(approval(target.id, task.id, task_run.id))
        .await
        .unwrap();
    let _artifact = store
        .create_artifact(Artifact {
            id: sbot_domain::ArtifactId::new(),
            task_id: task.id,
            kind: "report".to_owned(),
            uri: "file:///tmp/workspace-report.md".to_owned(),
            metadata: json!({"bytes": 2}),
            created_at: now_ms(),
        })
        .await
        .unwrap();
    let _receipt = store
        .upsert_receipt(Receipt {
            id: sbot_domain::ReceiptId::new(),
            workspace_id: target.id,
            task_id: task.id,
            actions: Vec::new(),
            state: UndoState::NotReversible,
            undo_expires_at: None,
            undone_at: None,
            created_at: now_ms(),
        })
        .await
        .unwrap();
    let _memory = store
        .insert_memory(memory(
            target.id,
            "Workspace fact",
            "must be deleted",
            MemoryState::Active,
            MemoryTier::Semantic,
        ))
        .await
        .unwrap();
    let pack = store
        .create_context_pack(context_pack(target.id, "Workspace pack"))
        .await
        .unwrap();
    let device = Device {
        id: sbot_domain::DeviceId::new(),
        workspace_id: target.id,
        name: "phone".to_owned(),
        platform: "android".to_owned(),
        public_key: "pk".to_owned(),
        capabilities: vec!["notify".to_owned()],
        status: DeviceStatus::Offline,
        last_seen_at: None,
        max_concurrent_tasks: 1,
        max_daily_tasks: 0,
    };
    store.register_device(device).await.unwrap();
    let _notice = store
        .create_notification(notification(
            target.id,
            "alice",
            NotificationCategory::Completed,
        ))
        .await
        .unwrap();

    // Keep one retained audit row and one retention anchor.
    store
        .append_audit(
            target.id,
            "local",
            "seed",
            "workspace",
            json!({"note": "old"}),
        )
        .await
        .unwrap();
    let pruned = store
        .prune_audit_before(target.id, now_ms() + Duration::days(1))
        .await
        .unwrap();
    assert_eq!(pruned.entries_pruned, 1);
    assert!(store.audit_anchor(target.id).await.unwrap().is_some());
    let _audit = store
        .append_audit(
            target.id,
            "local",
            "settings.update",
            "workspace",
            json!({"note": "kept until purge"}),
        )
        .await
        .unwrap();
    let target_events = store.latest_seq(target.id).await.unwrap();
    assert!(target_events > 0);

    // A second workspace with its own data must survive untouched.
    let other = store.create_workspace(workspace()).await.unwrap();
    let other_channel = store.ensure_channel(channel(other.id)).await.unwrap();
    let other_task = terminal_task(other.id);
    let other_task_id = other_task.id;
    let (other_task, _other_run) = store
        .create_task_with_run(other_task, run(other_task_id))
        .await
        .unwrap();
    store
        .append_audit(other.id, "local", "seed", "workspace", json!({}))
        .await
        .unwrap();
    let other_events = store.latest_seq(other.id).await.unwrap();

    let report = store.purge_workspace(target.id).await.unwrap();
    assert_eq!(
        report,
        crate::WorkspacePurgeReport {
            workspace_id: target.id,
            name: "Test workspace".to_owned(),
            tasks: 1,
            runs: 1,
            approvals: 1,
            artifacts: 1,
            receipts: 1,
            memories: 1,
            context_packs: 1,
            channels: 1,
            devices: 1,
            events: target_events,
            audit_entries: 1,
            new_default_workspace: None,
        }
    );

    // Every workspace-owned row is gone, including explicitly deleted tables.
    assert!(store.get_workspace(target.id).await.unwrap().is_none());
    assert!(store.list_channels(target.id).await.unwrap().is_empty());
    assert!(store.list_threads(target.id).await.unwrap().is_empty());
    assert!(
        store
            .list_tasks(target.id, None, 100)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .list_memories(target.id, None)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .list_context_packs(target.id, None)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(store.list_devices(target.id).await.unwrap().is_empty());
    assert!(store.list_audit(target.id, 10).await.unwrap().is_empty());
    assert!(store.audit_anchor(target.id).await.unwrap().is_none());
    assert_eq!(store.latest_seq(target.id).await.unwrap(), 0);
    assert!(store.get_context_pack(pack.id).await.unwrap().is_none());
    assert!(
        store
            .get_channel(target_channel.id)
            .await
            .unwrap()
            .is_none()
    );

    // The append-only trigger is back.
    let trigger = store
        .query_pragma_i64(
            "SELECT COUNT(*) FROM sqlite_master
             WHERE type = 'trigger' AND name = 'events_immutable_delete'",
        )
        .await
        .unwrap();
    assert_eq!(trigger, 1);

    // The other workspace keeps its data, events and audit chain.
    assert_eq!(
        store.get_workspace(other.id).await.unwrap(),
        Some(other.clone())
    );
    assert_eq!(
        store.list_channels(other.id).await.unwrap(),
        vec![other_channel]
    );
    assert!(store.get_task(other_task.id).await.unwrap().is_some());
    assert_eq!(store.latest_seq(other.id).await.unwrap(), other_events);
    assert_eq!(store.list_audit(other.id, 10).await.unwrap().len(), 1);
    assert!(store.verify_audit_chain(other.id).await.unwrap());
}

#[tokio::test]
async fn purge_workspace_rejects_non_terminal_tasks_and_recreates_the_last_workspace() {
    let store = Store::open_in_memory().unwrap();
    let (only, _channel, _thread) = seed(&store).await;

    let missing = WorkspaceId::new();
    let error = store.purge_workspace(missing).await.unwrap_err();
    assert!(matches!(
        error,
        StoreError::NotFound {
            kind: "workspace",
            ..
        }
    ));

    let running = Task {
        state: TaskState::Running,
        ..task(only.id, None)
    };
    let running_id = running.id;
    let (running, _run) = store
        .create_task_with_run(running, run(running_id))
        .await
        .unwrap();
    let error = store.purge_workspace(only.id).await.unwrap_err();
    assert!(matches!(
        error,
        StoreError::Conflict(ref message) if message == "workspace has non-terminal tasks"
    ));
    assert!(store.get_workspace(only.id).await.unwrap().is_some());
    assert!(store.get_task(running.id).await.unwrap().is_some());

    store
        .update_task_state(running.id, TaskState::Done, Some("finished"))
        .await
        .unwrap();
    let report = store.purge_workspace(only.id).await.unwrap();
    assert_eq!(report.tasks, 1);
    assert_eq!(report.runs, 1);
    let fresh = report
        .new_default_workspace
        .expect("the last workspace is recreated");
    assert_ne!(fresh, only.id);

    let workspaces = store.list_workspaces().await.unwrap();
    assert_eq!(workspaces.len(), 1);
    assert_eq!(workspaces[0].id, fresh);
    assert_eq!(workspaces[0].name, "Default");
    assert_eq!(workspaces[0].settings, json!({}));

    let events = store.events_since(fresh, 0, 10).await.unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, EventKind::WorkspaceCreated);
    assert_eq!(events[0].aggregate_id, fresh.as_str());
    assert_eq!(store.latest_seq(fresh).await.unwrap(), 1);
    assert!(store.list_tasks(fresh, None, 10).await.unwrap().is_empty());
    assert!(store.list_channels(fresh).await.unwrap().is_empty());
}

#[tokio::test]
async fn database_lock_returns_busy_error_then_recovers() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("chaos-lock.db");
    // Short busy timeout: production uses 5s, but a fault test must fail fast.
    let store =
        Store::open_with_busy_timeout(&path, std::time::Duration::from_millis(100)).unwrap();
    let (workspace, _channel, _thread) = seed(&store).await;

    let raw = Connection::open(&path).unwrap();
    raw.busy_timeout(std::time::Duration::from_millis(50))
        .unwrap();
    raw.execute_batch("BEGIN IMMEDIATE;").unwrap();

    let error = store
        .append_event(
            workspace.id,
            EventKind::WatchdogAlert,
            "locked-writer",
            json!({ "probe": true }),
        )
        .await
        .unwrap_err();
    match &error {
        StoreError::Sqlite(rusqlite::Error::SqliteFailure(inner, _)) => assert!(
            matches!(
                inner.code,
                rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
            ),
            "expected a busy/locked error, got {:?}",
            inner.code
        ),
        other => panic!("expected a clean sqlite busy error, got {other:?}"),
    }

    // Releasing the lock must leave the store usable; no poisoned connection
    // or half-applied transaction.
    raw.execute_batch("ROLLBACK;").unwrap();
    drop(raw);
    let event = store
        .append_event(
            workspace.id,
            EventKind::WatchdogAlert,
            "locked-writer",
            json!({ "probe": true, "retry": true }),
        )
        .await
        .expect("retry after the lock is released");
    assert!(event.seq > 1);
    let report = store.integrity_check().await.expect("integrity");
    assert!(report.ok, "{report:?}");
}

#[tokio::test]
async fn sqlite_full_returns_clean_error_and_keeps_data_readable() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("chaos-full.db");
    let store = Store::open(&path).unwrap();
    let (workspace, _channel, _thread) = seed(&store).await;
    let seeded_events = store.stats(workspace.id).await.unwrap().events;

    // Cap the database just above its current size. `max_page_count` is
    // per-connection, so this affects only the store connection.
    let pages = store.query_pragma_i64("PRAGMA page_count").await.unwrap();
    store
        .execute_pragma(&format!("PRAGMA max_page_count = {}", pages + 4))
        .await
        .unwrap();

    let payload = "x".repeat(8 * 1024);
    let mut full_error = None;
    let mut succeeded = 0_u64;
    for index in 0..500 {
        let result = store
            .append_event(
                workspace.id,
                EventKind::RunDelta,
                format!("full-{index}"),
                json!({ "index": index, "blob": payload }),
            )
            .await;
        match result {
            Ok(_) => succeeded += 1,
            Err(err) => {
                full_error = Some(err);
                break;
            }
        }
    }
    let error = full_error.expect("max_page_count must trigger SQLITE_FULL");
    match &error {
        StoreError::Sqlite(rusqlite::Error::SqliteFailure(inner, _)) => assert_eq!(
            inner.code,
            rusqlite::ErrorCode::DiskFull,
            "expected SQLITE_FULL, got {:?}",
            inner.code
        ),
        other => panic!("expected a clean storage error, got {other:?}"),
    }

    // The failed transaction rolled back: no panic, no corruption, prior rows
    // still readable.
    let report = store.integrity_check().await.expect("integrity");
    assert!(report.ok, "{report:?}");
    assert!(store.get_workspace(workspace.id).await.unwrap().is_some());
    let stats = store.stats(workspace.id).await.unwrap();
    assert_eq!(
        stats.events,
        seeded_events + succeeded,
        "the failing write must roll back while earlier writes stay committed"
    );
    let events = store.events_since(workspace.id, 0, 500).await.unwrap();
    assert_eq!(events.len() as u64, seeded_events + succeeded);
}

#[tokio::test]
async fn events_since_is_ordered_and_duplicate_free() {
    let store = Store::open_in_memory().unwrap();
    let workspace = store.create_workspace(workspace()).await.unwrap();
    let baseline = store
        .events_since(workspace.id, 0, 100)
        .await
        .unwrap()
        .len();

    for index in 0..25_u64 {
        store
            .append_event(
                workspace.id,
                EventKind::RunDelta,
                format!("agg-{index}"),
                json!({ "index": index }),
            )
            .await
            .unwrap();
    }

    let events = store.events_since(workspace.id, 0, 100).await.unwrap();
    assert_eq!(events.len(), baseline + 25);
    let mut previous = 0;
    let mut ids = std::collections::HashSet::new();
    for event in &events {
        assert!(
            event.seq > previous,
            "seq must be strictly ascending: {previous} then {}",
            event.seq
        );
        previous = event.seq;
        assert!(ids.insert(event.id.to_string()), "duplicate event id");
    }

    // Resuming after a cursor returns each later event exactly once.
    let cursor = events[baseline + 9].seq;
    let later = store.events_since(workspace.id, cursor, 100).await.unwrap();
    assert_eq!(later.len(), events.len() - (baseline + 10));
    assert_eq!(later[0].seq, events[baseline + 10].seq);
    assert!(later.iter().all(|event| event.seq > cursor));
}

#[tokio::test]
async fn feedback_create_list_and_update_emit_events() {
    let store = Store::open_in_memory().unwrap();
    let default_workspace = store.get_or_create_default_workspace().await.unwrap();
    let other_workspace = store.create_workspace(workspace()).await.unwrap();
    let task = task(default_workspace.id, None);
    let task_id = task.id;
    let run = run(task_id);
    let run_id = run.id;
    let (_, stored_run) = store
        .create_task_with_run(task, run)
        .await
        .expect("task and run");
    assert_eq!(stored_run.id, run_id);

    let baseline = store
        .events_since(default_workspace.id, 0, 100)
        .await
        .unwrap()
        .len();
    let feedback = Feedback {
        id: FeedbackId::new(),
        workspace_id: default_workspace.id,
        task_id: Some(task_id),
        run_id: Some(run_id),
        kind: FeedbackKind::Correction,
        comment: Some("Use the staging bucket".to_owned()),
        created_by: "alice".to_owned(),
        created_at: now_ms(),
        state: FeedbackState::Linked,
        processed_at: None,
        metadata: json!({"source": "web"}),
    };
    let created = store.create_feedback(feedback.clone()).await.unwrap();
    assert_eq!(created, feedback);

    let events = store
        .events_since(default_workspace.id, 0, 100)
        .await
        .unwrap();
    assert_eq!(events.len(), baseline + 1);
    let recorded = events.last().unwrap();
    assert_eq!(recorded.kind, EventKind::FeedbackRecorded);
    assert_eq!(recorded.aggregate_id, created.id.to_string());
    assert_eq!(recorded.payload["kind"], "correction");
    assert_eq!(recorded.payload["comment"], "Use the staging bucket");

    // Newest first and filtered by task.
    let second = Feedback {
        id: FeedbackId::new(),
        workspace_id: default_workspace.id,
        task_id: None,
        run_id: None,
        kind: FeedbackKind::Up,
        comment: None,
        created_by: "bob".to_owned(),
        created_at: now_ms() + Duration::milliseconds(5),
        state: FeedbackState::New,
        processed_at: None,
        metadata: json!({}),
    };
    store.create_feedback(second.clone()).await.unwrap();
    let all = store
        .list_feedback(default_workspace.id, None, 10)
        .await
        .unwrap();
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].id, second.id);
    assert_eq!(all[1].id, created.id);
    let by_task = store
        .list_feedback(default_workspace.id, Some(task_id), 10)
        .await
        .unwrap();
    assert_eq!(by_task, vec![created.clone()]);

    // Workspace isolation: another workspace never sees either record.
    assert!(
        store
            .list_feedback(other_workspace.id, None, 10)
            .await
            .unwrap()
            .is_empty()
    );

    // State updates append a second event with the same aggregate id.
    let processed_at = now_ms() + Duration::seconds(3);
    let processed = store
        .update_feedback_state(created.id, FeedbackState::Processed, Some(processed_at))
        .await
        .unwrap();
    assert_eq!(processed.state, FeedbackState::Processed);
    assert_eq!(processed.processed_at, Some(processed_at));
    assert_eq!(processed.comment, created.comment);
    let events = store
        .events_since(default_workspace.id, 0, 100)
        .await
        .unwrap();
    let updated = events.last().unwrap();
    assert_eq!(updated.kind, EventKind::FeedbackUpdated);
    assert_eq!(updated.aggregate_id, created.id.to_string());
    assert_eq!(updated.payload["state"], "processed");
    assert_eq!(
        store.get_feedback(created.id).await.unwrap(),
        Some(processed)
    );
}

#[tokio::test]
async fn feedback_mark_processed_merges_metadata_and_emits_event() {
    let store = Store::open_in_memory().unwrap();
    let workspace = store.get_or_create_default_workspace().await.unwrap();
    let feedback = Feedback {
        id: FeedbackId::new(),
        workspace_id: workspace.id,
        task_id: None,
        run_id: None,
        kind: FeedbackKind::Remember,
        comment: Some("Prefer concise commit messages".to_owned()),
        created_by: "alice".to_owned(),
        created_at: now_ms(),
        state: FeedbackState::New,
        processed_at: None,
        metadata: json!({"source": "web", "keep": 1}),
    };
    let created = store.create_feedback(feedback).await.unwrap();

    let processed = store
        .mark_feedback_processed(
            created.id,
            json!({
                "candidate_memory_id": "mem_candidate_1",
                "processed_by": "local",
                "keep": 2,
            }),
        )
        .await
        .unwrap();
    assert_eq!(processed.state, FeedbackState::Processed);
    assert!(processed.processed_at.is_some());
    assert_eq!(processed.comment, created.comment);
    assert_eq!(processed.metadata["source"], "web");
    assert_eq!(processed.metadata["keep"], 2);
    assert_eq!(processed.metadata["candidate_memory_id"], "mem_candidate_1");
    assert_eq!(processed.metadata["processed_by"], "local");

    let stored = store.get_feedback(created.id).await.unwrap().unwrap();
    assert_eq!(stored, processed);

    let events = store.events_since(workspace.id, 0, 100).await.unwrap();
    let updated = events
        .iter()
        .rev()
        .find(|event| event.kind == EventKind::FeedbackUpdated)
        .expect("feedback_updated event");
    assert_eq!(updated.aggregate_id, created.id.to_string());
    assert_eq!(updated.payload["state"], "processed");
    assert_eq!(
        updated.payload["metadata"]["candidate_memory_id"],
        "mem_candidate_1"
    );
    assert_eq!(updated.payload["metadata"]["source"], "web");

    // Non-object patches are rejected before the row changes.
    assert!(matches!(
        store
            .mark_feedback_processed(created.id, json!("not-an-object"))
            .await
            .unwrap_err(),
        StoreError::Validation(_)
    ));
    assert_eq!(
        store.get_feedback(created.id).await.unwrap().unwrap(),
        processed
    );

    assert!(matches!(
        store
            .mark_feedback_processed(FeedbackId::new(), json!({}))
            .await
            .unwrap_err(),
        StoreError::NotFound {
            kind: "feedback",
            ..
        }
    ));
}

#[tokio::test]
async fn feedback_rejects_unknown_or_cross_workspace_links() {
    let store = Store::open_in_memory().unwrap();
    let default_workspace = store.get_or_create_default_workspace().await.unwrap();
    let other = store.create_workspace(workspace()).await.unwrap();
    let other_task = task(other.id, None);
    let other_task_id = other_task.id;
    store
        .create_task_with_run(other_task, run(other_task_id))
        .await
        .expect("other task");

    let missing = Feedback {
        id: FeedbackId::new(),
        workspace_id: default_workspace.id,
        task_id: Some(sbot_domain::TaskId::new()),
        run_id: None,
        kind: FeedbackKind::Down,
        comment: None,
        created_by: "alice".to_owned(),
        created_at: now_ms(),
        state: FeedbackState::Linked,
        processed_at: None,
        metadata: json!({}),
    };
    assert!(matches!(
        store.create_feedback(missing).await.unwrap_err(),
        StoreError::NotFound { kind: "task", .. }
    ));

    let cross_workspace = Feedback {
        id: FeedbackId::new(),
        workspace_id: default_workspace.id,
        task_id: Some(other_task_id),
        run_id: None,
        kind: FeedbackKind::Down,
        comment: None,
        created_by: "alice".to_owned(),
        created_at: now_ms(),
        state: FeedbackState::Linked,
        processed_at: None,
        metadata: json!({}),
    };
    assert!(matches!(
        store.create_feedback(cross_workspace).await.unwrap_err(),
        StoreError::Conflict(_)
    ));

    let unknown_run = Feedback {
        id: FeedbackId::new(),
        workspace_id: default_workspace.id,
        task_id: None,
        run_id: Some(sbot_domain::RunId::new()),
        kind: FeedbackKind::Forget,
        comment: None,
        created_by: "alice".to_owned(),
        created_at: now_ms(),
        state: FeedbackState::New,
        processed_at: None,
        metadata: json!({}),
    };
    assert!(matches!(
        store.create_feedback(unknown_run).await.unwrap_err(),
        StoreError::NotFound { kind: "run", .. }
    ));

    assert!(matches!(
        store
            .update_feedback_state(FeedbackId::new(), FeedbackState::Processed, None)
            .await
            .unwrap_err(),
        StoreError::NotFound {
            kind: "feedback",
            ..
        }
    ));

    // Nothing was inserted and no feedback events were emitted.
    assert!(
        store
            .list_feedback(default_workspace.id, None, 10)
            .await
            .unwrap()
            .is_empty()
    );
    let feedback_events = store
        .events_since(other.id, 0, 100)
        .await
        .unwrap()
        .into_iter()
        .filter(|event| {
            matches!(
                event.kind,
                EventKind::FeedbackRecorded | EventKind::FeedbackUpdated
            )
        })
        .count();
    assert_eq!(feedback_events, 0);
}

fn subscription(
    workspace_id: WorkspaceId,
    thread_id: Option<sbot_domain::ThreadId>,
    kind: SubscriptionKind,
    target: &str,
) -> Subscription {
    Subscription {
        id: SubscriptionId::new(),
        workspace_id,
        kind,
        target: target.to_owned(),
        thread_id,
        label: Some("Release watch".to_owned()),
        state: SubscriptionState::Active,
        created_by: "alice".to_owned(),
        created_at: now_ms(),
        updated_at: now_ms(),
        last_activity_at: None,
    }
}

#[tokio::test]
async fn subscription_create_list_update_delete_and_activity() {
    let store = Store::open_in_memory().unwrap();
    let default_workspace = store.get_or_create_default_workspace().await.unwrap();
    let other_workspace = store.create_workspace(workspace()).await.unwrap();
    let other_channel = store
        .ensure_channel(channel(other_workspace.id))
        .await
        .unwrap();
    let other_thread = store
        .get_or_create_thread(other_channel.id, "other-thread", None)
        .await
        .unwrap();
    let channel = store
        .ensure_channel(channel(default_workspace.id))
        .await
        .unwrap();
    let thread = store
        .get_or_create_thread(channel.id, "release-thread", None)
        .await
        .unwrap();

    // Unknown or cross-workspace threads are rejected before insert.
    assert!(matches!(
        store
            .create_subscription(subscription(
                default_workspace.id,
                Some(sbot_domain::ThreadId::new()),
                SubscriptionKind::Thread,
                "thread/missing",
            ))
            .await
            .unwrap_err(),
        StoreError::NotFound { kind: "thread", .. }
    ));
    assert!(matches!(
        store
            .create_subscription(subscription(
                default_workspace.id,
                Some(other_thread.id),
                SubscriptionKind::Thread,
                "thread/cross",
            ))
            .await
            .unwrap_err(),
        StoreError::Conflict(_)
    ));

    let baseline = store
        .events_since(default_workspace.id, 0, 200)
        .await
        .unwrap()
        .len();
    let first = subscription(
        default_workspace.id,
        Some(thread.id),
        SubscriptionKind::EmailThread,
        "mail/thread-1",
    );
    let created = store.create_subscription(first.clone()).await.unwrap();
    assert_eq!(created, first);
    let events = store
        .events_since(default_workspace.id, 0, 200)
        .await
        .unwrap();
    assert_eq!(events.len(), baseline + 1);
    let recorded = events.last().unwrap();
    assert_eq!(recorded.kind, EventKind::SubscriptionCreated);
    assert_eq!(recorded.aggregate_id, created.id.to_string());
    assert_eq!(recorded.payload["kind"], "email_thread");
    assert_eq!(recorded.payload["target"], "mail/thread-1");

    // The same target is unique inside a workspace but not across workspaces.
    let duplicate = Subscription {
        id: SubscriptionId::new(),
        ..first.clone()
    };
    assert!(matches!(
        store.create_subscription(duplicate).await.unwrap_err(),
        StoreError::Conflict(_)
    ));
    let other = subscription(
        other_workspace.id,
        Some(other_thread.id),
        SubscriptionKind::EmailThread,
        "mail/thread-1",
    );
    store.create_subscription(other.clone()).await.unwrap();

    // A second, untouched subscription sorts after the most recent activity.
    let second = subscription(default_workspace.id, None, SubscriptionKind::Pr, "pr/42");
    let second = store.create_subscription(second).await.unwrap();
    let activity_at = now_ms() + Duration::seconds(1);
    assert_eq!(
        store
            .touch_subscription_activity(default_workspace.id, thread.id, activity_at)
            .await
            .unwrap(),
        1
    );
    let touched = store.get_subscription(created.id).await.unwrap().unwrap();
    assert_eq!(touched.last_activity_at, Some(activity_at));
    let listed = store
        .list_subscriptions(default_workspace.id, None, 10)
        .await
        .unwrap();
    assert_eq!(listed, vec![touched.clone(), second.clone()]);

    // Activity is monotonic and ignores muted subscriptions.
    assert_eq!(
        store
            .touch_subscription_activity(default_workspace.id, thread.id, now_ms())
            .await
            .unwrap(),
        0
    );
    let muted = store
        .update_subscription_state(created.id, SubscriptionState::Muted)
        .await
        .unwrap();
    assert_eq!(muted.state, SubscriptionState::Muted);
    assert_eq!(
        store
            .touch_subscription_activity(
                default_workspace.id,
                thread.id,
                activity_at + Duration::seconds(5),
            )
            .await
            .unwrap(),
        0
    );
    assert!(
        store
            .list_subscriptions(default_workspace.id, Some(SubscriptionState::Archived), 10)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        store
            .list_subscriptions(default_workspace.id, Some(SubscriptionState::Muted), 10)
            .await
            .unwrap(),
        vec![muted.clone()]
    );

    // Workspace isolation covers reads and activity touches.
    assert!(
        store
            .list_subscriptions(other_workspace.id, None, 10)
            .await
            .unwrap()
            .iter()
            .all(|row| row.workspace_id == other_workspace.id)
    );
    assert_eq!(
        store
            .touch_subscription_activity(other_workspace.id, thread.id, activity_at)
            .await
            .unwrap(),
        0
    );

    let archived = store
        .update_subscription_state(created.id, SubscriptionState::Archived)
        .await
        .unwrap();
    let events = store
        .events_since(default_workspace.id, 0, 200)
        .await
        .unwrap();
    let updated = events.last().unwrap();
    assert_eq!(updated.kind, EventKind::SubscriptionUpdated);
    assert_eq!(updated.aggregate_id, created.id.to_string());
    assert_eq!(updated.payload["state"], "archived");

    let deleted = store.delete_subscription(created.id).await.unwrap();
    assert_eq!(deleted, archived);
    assert!(store.get_subscription(created.id).await.unwrap().is_none());
    let events = store
        .events_since(default_workspace.id, 0, 200)
        .await
        .unwrap();
    let removed = events.last().unwrap();
    assert_eq!(removed.kind, EventKind::SubscriptionDeleted);
    assert_eq!(removed.aggregate_id, created.id.to_string());
    assert_eq!(removed.payload["target"], "mail/thread-1");
    assert!(matches!(
        store.delete_subscription(created.id).await.unwrap_err(),
        StoreError::NotFound {
            kind: "subscription",
            ..
        }
    ));
}

#[tokio::test]
async fn subscription_thread_delete_detaches_and_workspace_purge_cascades() {
    let store = Store::open_in_memory().unwrap();
    let (workspace, _channel, thread) = seed(&store).await;
    let subscription = store
        .create_subscription(subscription(
            workspace.id,
            Some(thread.id),
            SubscriptionKind::GroupTopic,
            "group/topic-1",
        ))
        .await
        .unwrap();

    // Threads have no store-level delete; the FK contract still detaches.
    store
        .execute_pragma(&format!("DELETE FROM threads WHERE id = '{}'", thread.id))
        .await
        .unwrap();
    let detached = store
        .get_subscription(subscription.id)
        .await
        .unwrap()
        .unwrap();
    assert!(detached.thread_id.is_none());

    // Purging the owning workspace removes the subscription.
    let report = store.purge_workspace(workspace.id).await.unwrap();
    assert_eq!(report.workspace_id, workspace.id);
    assert!(
        store
            .get_subscription(subscription.id)
            .await
            .unwrap()
            .is_none()
    );
}

fn watch_fixture(
    workspace_id: WorkspaceId,
    name: &str,
    action: WatchAction,
    cooldown_secs: u64,
) -> Watch {
    Watch {
        id: WatchId::new(),
        workspace_id,
        name: name.to_owned(),
        enabled: true,
        condition: WatchCondition {
            channel_kinds: vec![ChannelKind::Cli],
            actors: vec!["alice".to_owned()],
            keywords_all: vec!["deploy".to_owned()],
            keywords_any: vec!["failed".to_owned(), "error".to_owned()],
            case_insensitive: true,
        },
        action,
        cooldown_secs,
        max_hits_per_hour: 0,
        created_by: "operator".to_owned(),
        created_at: now_ms(),
        updated_at: now_ms(),
    }
}

fn trigger_fixture(
    workspace: &Workspace,
    channel: &Channel,
    thread: &Thread,
    external_id: &str,
    actor: &str,
    text: &str,
) -> Trigger {
    Trigger {
        id: sbot_domain::TriggerId::new(),
        workspace_id: workspace.id,
        channel_id: channel.id,
        thread_id: thread.id,
        external_id: Some(external_id.to_owned()),
        actor: Some(actor.to_owned()),
        content: TriggerContent::text(text),
        disposition: TriggerDisposition::Accepted,
        received_at: now_ms(),
    }
}

fn watch_hit_fixture(
    watch: &Watch,
    trigger: &Trigger,
    outcome: WatchOutcome,
    matched_at: chrono::DateTime<chrono::Utc>,
) -> WatchHit {
    WatchHit {
        id: WatchHitId::new(),
        watch_id: watch.id,
        workspace_id: watch.workspace_id,
        trigger_id: trigger.id,
        matched_at,
        action: watch.action,
        outcome,
        task_id: None,
        feedback: None,
        payload: json!({"channel": "cli", "actor": "alice"}),
    }
}

#[tokio::test]
async fn watch_create_list_update_delete_and_events() {
    let store = Store::open_in_memory().unwrap();
    let (workspace, _channel, _thread) = seed(&store).await;

    let mut fixture = watch_fixture(workspace.id, "  Deploy failures  ", WatchAction::Notify, 30);
    fixture.condition.actors = vec![" alice ".to_owned(), "alice".to_owned()];
    fixture.max_hits_per_hour = 25;
    let created = store.create_watch(fixture.clone()).await.unwrap();
    assert_eq!(created.name, "Deploy failures");
    assert_eq!(created.condition.actors, vec!["alice".to_owned()]);
    assert_eq!(created.max_hits_per_hour, 25);
    assert!(created.enabled);
    assert_eq!(created.created_by, "operator");

    let listed = store.list_watches(workspace.id, true, 10).await.unwrap();
    assert_eq!(listed, vec![created.clone()]);
    assert_eq!(
        store.get_watch(created.id).await.unwrap(),
        Some(created.clone())
    );

    let mut updated = created.clone();
    updated.name = "Deploy failures v2".to_owned();
    updated.action = WatchAction::AutoTask;
    updated.cooldown_secs = 300;
    updated.max_hits_per_hour = 5;
    updated.enabled = false;
    updated.condition.keywords_all = vec!["deploy".to_owned(), "prod".to_owned()];
    updated.updated_at = now_ms() + Duration::seconds(1);
    let updated = store.update_watch(updated).await.unwrap();
    assert_eq!(updated.name, "Deploy failures v2");
    assert_eq!(updated.action, WatchAction::AutoTask);
    assert_eq!(updated.max_hits_per_hour, 5);
    assert!(!updated.enabled);
    assert_eq!(updated.created_at, created.created_at);
    assert_eq!(updated.created_by, created.created_by);
    assert!(updated.updated_at > created.updated_at);
    assert!(
        store
            .list_watches(workspace.id, true, 10)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        store.list_watches(workspace.id, false, 10).await.unwrap(),
        vec![updated.clone()]
    );

    let removed = store.delete_watch(created.id).await.unwrap();
    assert_eq!(removed, updated);
    assert!(store.get_watch(created.id).await.unwrap().is_none());

    let kinds: Vec<EventKind> = store
        .events_since(workspace.id, 0, 100)
        .await
        .unwrap()
        .into_iter()
        .map(|event| event.kind)
        .filter(|kind| {
            matches!(
                kind,
                EventKind::WatchCreated | EventKind::WatchUpdated | EventKind::WatchDeleted
            )
        })
        .collect();
    assert_eq!(
        kinds,
        vec![
            EventKind::WatchCreated,
            EventKind::WatchUpdated,
            EventKind::WatchDeleted
        ]
    );
}

#[tokio::test]
async fn watch_validation_and_workspace_isolation() {
    let store = Store::open_in_memory().unwrap();
    let (workspace, _channel, _thread) = seed(&store).await;
    let other = store
        .create_workspace(crate::tests::workspace())
        .await
        .unwrap();

    let mut invalid = watch_fixture(workspace.id, "bad", WatchAction::Notify, 0);
    invalid.condition.keywords_all = vec!["  ".to_owned()];
    assert!(matches!(
        store.create_watch(invalid).await.unwrap_err(),
        StoreError::Validation(_)
    ));
    let mut invalid = watch_fixture(workspace.id, "  ", WatchAction::Notify, 0);
    invalid.name = "  ".to_owned();
    assert!(matches!(
        store.create_watch(invalid).await.unwrap_err(),
        StoreError::Validation(_)
    ));
    let mut excessive_cap = watch_fixture(workspace.id, "cap", WatchAction::Notify, 0);
    excessive_cap.max_hits_per_hour = 1_001;
    assert!(matches!(
        store.create_watch(excessive_cap).await.unwrap_err(),
        StoreError::Validation(_)
    ));
    let mut missing_workspace = watch_fixture(WorkspaceId::new(), "orphan", WatchAction::Notify, 0);
    missing_workspace.workspace_id = WorkspaceId::new();
    assert!(matches!(
        store.create_watch(missing_workspace).await.unwrap_err(),
        StoreError::NotFound {
            kind: "workspace",
            ..
        }
    ));

    let watch = store
        .create_watch(watch_fixture(
            workspace.id,
            "workspace scoped",
            WatchAction::Notify,
            0,
        ))
        .await
        .unwrap();
    assert!(
        store
            .list_watches(other.id, false, 10)
            .await
            .unwrap()
            .is_empty()
    );

    // Moving a watch across workspaces is rejected; the row stays put.
    let mut moved = watch.clone();
    moved.workspace_id = other.id;
    assert!(matches!(
        store.update_watch(moved).await.unwrap_err(),
        StoreError::Conflict(_)
    ));
    assert_eq!(
        store
            .get_watch(watch.id)
            .await
            .unwrap()
            .unwrap()
            .workspace_id,
        workspace.id
    );
}

#[tokio::test]
async fn watch_hits_track_cooldown_order_and_cascade() {
    let store = Store::open_in_memory().unwrap();
    let (workspace, channel, thread) = seed(&store).await;
    let watch = store
        .create_watch(watch_fixture(
            workspace.id,
            "hit ordering",
            WatchAction::Notify,
            60,
        ))
        .await
        .unwrap();
    let first_trigger = trigger_fixture(
        &workspace,
        &channel,
        &thread,
        "msg-1",
        "alice",
        "deploy failed",
    );
    let second_trigger = trigger_fixture(
        &workspace,
        &channel,
        &thread,
        "msg-2",
        "alice",
        "deploy error",
    );
    store.insert_trigger(first_trigger.clone()).await.unwrap();
    store.insert_trigger(second_trigger.clone()).await.unwrap();

    assert!(store.last_watch_hit_at(watch.id).await.unwrap().is_none());
    let base = now_ms();
    let first = store
        .record_watch_hit(watch_hit_fixture(
            &watch,
            &first_trigger,
            WatchOutcome::Notified,
            base,
        ))
        .await
        .unwrap();
    let second = store
        .record_watch_hit(watch_hit_fixture(
            &watch,
            &second_trigger,
            WatchOutcome::Suppressed,
            base + Duration::seconds(5),
        ))
        .await
        .unwrap();
    assert_eq!(
        store.last_watch_hit_at(watch.id).await.unwrap(),
        Some(base + Duration::seconds(5))
    );

    let hits = store
        .list_watch_hits(workspace.id, Some(watch.id), 10)
        .await
        .unwrap();
    assert_eq!(
        hits.iter().map(|hit| hit.id).collect::<Vec<_>>(),
        vec![second.id, first.id],
        "hits are newest first"
    );
    assert_eq!(hits[0].outcome, WatchOutcome::Suppressed);
    assert_eq!(hits[1].payload["actor"], "alice");

    // Missing triggers and cross-workspace watches are rejected.
    let mut missing_trigger =
        watch_hit_fixture(&watch, &first_trigger, WatchOutcome::Ignored, now_ms());
    missing_trigger.trigger_id = sbot_domain::TriggerId::new();
    assert!(matches!(
        store.record_watch_hit(missing_trigger).await.unwrap_err(),
        StoreError::NotFound {
            kind: "trigger",
            ..
        }
    ));
    let other = store
        .create_workspace(crate::tests::workspace())
        .await
        .unwrap();
    let mut cross_workspace =
        watch_hit_fixture(&watch, &first_trigger, WatchOutcome::Notified, now_ms());
    cross_workspace.workspace_id = other.id;
    assert!(matches!(
        store.record_watch_hit(cross_workspace).await.unwrap_err(),
        StoreError::Conflict(_)
    ));
    assert!(
        store
            .list_watch_hits(other.id, None, 10)
            .await
            .unwrap()
            .is_empty()
    );

    // Deleting the watch cascades its hits but leaves the trigger and event log.
    store.delete_watch(watch.id).await.unwrap();
    assert!(
        store
            .list_watch_hits(workspace.id, None, 10)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .find_trigger(first_trigger.id)
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn watch_actionable_hit_cap_excludes_suppressed_and_feedback_round_trips() {
    let store = Store::open_in_memory().unwrap();
    let (workspace, channel, thread) = seed(&store).await;
    let watch = store
        .create_watch(watch_fixture(
            workspace.id,
            "hourly cap",
            WatchAction::Notify,
            0,
        ))
        .await
        .unwrap();
    let base = now_ms();
    let mut triggers = Vec::new();
    for index in 0..4 {
        let trigger = trigger_fixture(
            &workspace,
            &channel,
            &thread,
            &format!("cap-{index}"),
            "alice",
            "deploy failed",
        );
        store.insert_trigger(trigger.clone()).await.unwrap();
        triggers.push(trigger);
    }

    // One actionable hit outside the window does not consume the cap.
    store
        .record_watch_hit(watch_hit_fixture(
            &watch,
            &triggers[0],
            WatchOutcome::Notified,
            base - Duration::hours(2),
        ))
        .await
        .unwrap();
    let notified = store
        .record_watch_hit(watch_hit_fixture(
            &watch,
            &triggers[1],
            WatchOutcome::Notified,
            base - Duration::minutes(20),
        ))
        .await
        .unwrap();
    store
        .record_watch_hit(watch_hit_fixture(
            &watch,
            &triggers[2],
            WatchOutcome::Ignored,
            base - Duration::minutes(10),
        ))
        .await
        .unwrap();
    store
        .record_watch_hit(watch_hit_fixture(
            &watch,
            &triggers[3],
            WatchOutcome::Suppressed,
            base - Duration::minutes(1),
        ))
        .await
        .unwrap();

    let since = base - Duration::hours(1);
    assert_eq!(
        store
            .count_actionable_watch_hits_since(watch.id, since)
            .await
            .unwrap(),
        2,
        "suppressed rows and hits older than the window must not count"
    );
    assert_eq!(
        store
            .count_actionable_watch_hits_since(watch.id, base + Duration::minutes(1))
            .await
            .unwrap(),
        0,
        "a window with no hits counts zero"
    );

    // Feedback is stored on the hit and returned by the list projection.
    assert_eq!(
        store
            .get_watch_hit(notified.id)
            .await
            .unwrap()
            .unwrap()
            .feedback,
        None
    );
    let rated = store
        .set_watch_hit_feedback(notified.id, WatchFeedback::Useful)
        .await
        .unwrap();
    assert_eq!(rated.feedback, Some(WatchFeedback::Useful));
    let listed = store
        .list_watch_hits(workspace.id, Some(watch.id), 10)
        .await
        .unwrap();
    let stored = listed.iter().find(|hit| hit.id == notified.id).unwrap();
    assert_eq!(stored.feedback, Some(WatchFeedback::Useful));

    // A real transition emits one updated WatchHit event.
    let feedback_events = |events: &[sbot_domain::EventEnvelope]| {
        events
            .iter()
            .filter(|event| {
                event.kind == EventKind::WatchHit
                    && event.payload["transition"] == json!("feedback_set")
            })
            .count()
    };
    let events = store.events_since(workspace.id, 0, 100).await.unwrap();
    assert_eq!(feedback_events(&events), 1);
    store
        .set_watch_hit_feedback(notified.id, WatchFeedback::Useful)
        .await
        .unwrap();
    let events = store.events_since(workspace.id, 0, 100).await.unwrap();
    assert_eq!(feedback_events(&events), 1, "same verdict is a no-op");

    // Correcting the verdict updates it and emits a second transition.
    let corrected = store
        .set_watch_hit_feedback(notified.id, WatchFeedback::FalsePositive)
        .await
        .unwrap();
    assert_eq!(corrected.feedback, Some(WatchFeedback::FalsePositive));
    let events = store.events_since(workspace.id, 0, 100).await.unwrap();
    assert_eq!(feedback_events(&events), 2);

    // Re-setting the same verdict is a no-op: no third event.
    store
        .set_watch_hit_feedback(notified.id, WatchFeedback::FalsePositive)
        .await
        .unwrap();
    let events = store.events_since(workspace.id, 0, 100).await.unwrap();
    assert_eq!(feedback_events(&events), 2);
    assert!(
        events
            .iter()
            .filter(|event| {
                event.kind == EventKind::WatchHit
                    && event.payload["transition"] == json!("feedback_set")
            })
            .all(|event| event.payload["watch_id"] == json!(watch.id)),
        "feedback events carry the hit's watch id"
    );
    assert!(
        events
            .iter()
            .filter(|event| {
                event.kind == EventKind::WatchHit
                    && event.payload["transition"] == json!("feedback_set")
            })
            .all(|event| event.payload.get("trigger_text").is_none()),
        "feedback events must not copy trigger text"
    );

    assert!(matches!(
        store
            .set_watch_hit_feedback(WatchHitId::new(), WatchFeedback::Useful)
            .await
            .unwrap_err(),
        StoreError::NotFound {
            kind: "watch hit",
            ..
        }
    ));
}

#[tokio::test]
async fn project_crud_unique_name_status_and_delete() {
    let store = Store::open_in_memory().unwrap();
    let (workspace, _channel, _thread) = seed(&store).await;
    let first = project(workspace.id, "Release 2.0");
    let created = store.create_project(first.clone()).await.unwrap();
    assert_eq!(created, first);
    assert_eq!(
        store.get_project(first.id).await.unwrap(),
        Some(first.clone())
    );

    // Names are unique per workspace, not globally.
    assert!(matches!(
        store
            .create_project(project(workspace.id, "Release 2.0"))
            .await
            .unwrap_err(),
        StoreError::Conflict(_)
    ));
    assert!(matches!(
        store
            .create_project(Project {
                name: "   ".to_owned(),
                ..project(workspace.id, "unused")
            })
            .await
            .unwrap_err(),
        StoreError::Validation(_)
    ));
    let other = store
        .create_workspace(crate::tests::workspace())
        .await
        .unwrap();
    assert!(
        store
            .create_project(project(other.id, "Release 2.0"))
            .await
            .is_ok()
    );

    let updated = store
        .update_project(
            first.id,
            Some("Release 2.1".to_owned()),
            Some("new goal".to_owned()),
            Some(ProjectPolicy {
                autonomy: Some(AutonomyLevel::L1),
                risk_ceiling: Some(RiskLevel::R0),
                memory_scope: Some("  project  ".to_owned()),
            }),
            Some(vec!["carol".to_owned(), "carol".to_owned()]),
        )
        .await
        .unwrap();
    assert_eq!(updated.name, "Release 2.1");
    assert_eq!(updated.goal.as_deref(), Some("new goal"));
    assert_eq!(updated.policy.autonomy, Some(AutonomyLevel::L1));
    assert_eq!(updated.policy.memory_scope.as_deref(), Some("project"));
    assert_eq!(updated.members, vec!["carol".to_owned()]);

    // An empty goal clears it; omitted fields keep their values.
    let cleared = store
        .update_project(first.id, None, Some(String::new()), None, None)
        .await
        .unwrap();
    assert!(cleared.goal.is_none());
    assert_eq!(cleared.name, "Release 2.1");

    let archived = store
        .set_project_status(first.id, ProjectStatus::Archived)
        .await
        .unwrap();
    assert_eq!(archived.status, ProjectStatus::Archived);
    assert!(matches!(
        store
            .set_project_status(first.id, ProjectStatus::Archived)
            .await
            .unwrap_err(),
        StoreError::InvalidTransition { .. }
    ));
    let active = store
        .list_projects(workspace.id, Some(ProjectStatus::Active), 10)
        .await
        .unwrap();
    assert!(active.is_empty());
    let archived_list = store
        .list_projects(workspace.id, Some(ProjectStatus::Archived), 10)
        .await
        .unwrap();
    assert_eq!(archived_list.len(), 1);
    assert_eq!(archived_list[0].id, first.id);

    let restored = store
        .set_project_status(first.id, ProjectStatus::Active)
        .await
        .unwrap();
    assert_eq!(restored.status, ProjectStatus::Active);
    assert!(matches!(
        store
            .set_project_status(first.id, ProjectStatus::Active)
            .await
            .unwrap_err(),
        StoreError::InvalidTransition { .. }
    ));

    let deleted = store.delete_project(first.id).await.unwrap();
    assert_eq!(deleted.id, first.id);
    assert!(store.get_project(first.id).await.unwrap().is_none());
    assert!(matches!(
        store.delete_project(first.id).await.unwrap_err(),
        StoreError::NotFound { .. }
    ));

    let kinds = store
        .events_since(workspace.id, 0, 100)
        .await
        .unwrap()
        .into_iter()
        .map(|event| event.kind)
        .collect::<Vec<_>>();
    for expected in [
        EventKind::ProjectCreated,
        EventKind::ProjectUpdated,
        EventKind::ProjectArchived,
        EventKind::ProjectRestored,
        EventKind::ProjectDeleted,
    ] {
        assert!(kinds.contains(&expected), "missing {expected:?}: {kinds:?}");
    }
}

#[tokio::test]
async fn project_items_are_unique_and_queryable() {
    let store = Store::open_in_memory().unwrap();
    let (workspace, _channel, _thread) = seed(&store).await;
    let first = store
        .create_project(project(workspace.id, "First"))
        .await
        .unwrap();
    let second = store
        .create_project(project(workspace.id, "Second"))
        .await
        .unwrap();
    let task_id = sbot_domain::TaskId::new();

    let item_id = task_id.to_string();
    let mut item = ProjectItem::new(
        first.id,
        workspace.id,
        ProjectItemKind::Task,
        item_id.clone(),
    );
    item.created_at = now_ms();
    let stored = store.add_project_item(item.clone()).await.unwrap();
    assert_eq!(stored, item);
    assert!(matches!(
        store.add_project_item(item.clone()).await.unwrap_err(),
        StoreError::Conflict(_)
    ));
    let other_item = store
        .add_project_item(ProjectItem::new(
            second.id,
            workspace.id,
            ProjectItemKind::Task,
            item_id.clone(),
        ))
        .await
        .unwrap();
    let decision = store
        .add_project_item(ProjectItem::new(
            first.id,
            workspace.id,
            ProjectItemKind::Decision,
            "decision-1",
        ))
        .await
        .unwrap();

    let all = store.list_project_items(first.id, None).await.unwrap();
    assert_eq!(all.len(), 2);
    let tasks = store
        .list_project_items(first.id, Some(ProjectItemKind::Task))
        .await
        .unwrap();
    assert_eq!(tasks, vec![item.clone()]);

    let projects = store
        .projects_for_item(workspace.id, ProjectItemKind::Task, &item_id)
        .await
        .unwrap();
    let ids = projects
        .iter()
        .map(|project| project.id)
        .collect::<Vec<_>>();
    assert!(ids.contains(&first.id) && ids.contains(&second.id));
    assert!(
        store
            .projects_for_item(workspace.id, ProjectItemKind::Artifact, &item_id)
            .await
            .unwrap()
            .is_empty()
    );

    // A project/workspace mismatch is rejected before writing.
    let foreign_workspace = store
        .create_workspace(crate::tests::workspace())
        .await
        .unwrap();
    assert!(matches!(
        store
            .add_project_item(ProjectItem::new(
                first.id,
                foreign_workspace.id,
                ProjectItemKind::Thread,
                "thread-1",
            ))
            .await
            .unwrap_err(),
        StoreError::Validation(_)
    ));

    let removed = store
        .remove_project_item(first.id, ProjectItemKind::Task, &item_id)
        .await
        .unwrap();
    assert_eq!(removed.id, item.id);
    assert!(matches!(
        store
            .remove_project_item(first.id, ProjectItemKind::Task, &item_id)
            .await
            .unwrap_err(),
        StoreError::NotFound { .. }
    ));
    assert_eq!(
        store.list_project_items(first.id, None).await.unwrap(),
        vec![decision]
    );
    let _ = other_item;
}

#[tokio::test]
async fn task_project_id_persists_lists_isolates_and_cascades() {
    let store = Store::open_in_memory().unwrap();
    let (workspace, _channel, _thread) = seed(&store).await;
    let first = store
        .create_project(project(workspace.id, "First"))
        .await
        .unwrap();
    let second = store
        .create_project(project(workspace.id, "Second"))
        .await
        .unwrap();

    let mut first_task = task(workspace.id, None);
    first_task.project_id = Some(first.id);
    let first_task_id = first_task.id;
    store
        .create_task_with_run(first_task, run(first_task_id))
        .await
        .unwrap();
    let mut second_task = task(workspace.id, None);
    second_task.project_id = Some(second.id);
    let second_task_id = second_task.id;
    store
        .create_task_with_run(second_task, run(second_task_id))
        .await
        .unwrap();
    let loose = task(workspace.id, None);
    let loose_id = loose.id;
    store
        .create_task_with_run(loose, run(loose_id))
        .await
        .unwrap();

    let stored = store.get_task(first_task_id).await.unwrap().unwrap();
    assert_eq!(stored.project_id, Some(first.id));
    assert!(
        store
            .get_task(loose_id)
            .await
            .unwrap()
            .unwrap()
            .project_id
            .is_none()
    );

    let first_tasks = store.list_tasks_by_project(first.id, 10).await.unwrap();
    assert_eq!(first_tasks.len(), 1);
    assert_eq!(first_tasks[0].id, first_task_id);
    let second_tasks = store.list_tasks_by_project(second.id, 10).await.unwrap();
    assert_eq!(second_tasks.len(), 1);
    assert_eq!(second_tasks[0].id, second_task_id);

    // Task creation attributes a task item automatically.
    let items = store
        .list_project_items(first.id, Some(ProjectItemKind::Task))
        .await
        .unwrap();
    assert!(
        items
            .iter()
            .any(|item| item.item_id == first_task_id.to_string())
    );

    // A task cannot be attributed to a project in another workspace.
    let other = store
        .create_workspace(crate::tests::workspace())
        .await
        .unwrap();
    let mut cross = task(other.id, None);
    cross.project_id = Some(first.id);
    let cross_id = cross.id;
    assert!(matches!(
        store
            .create_task_with_run(cross, run(cross_id))
            .await
            .unwrap_err(),
        StoreError::Validation(_)
    ));

    // Deleting the project cascades items and detaches tasks without deleting them.
    store.delete_project(first.id).await.unwrap();
    assert!(
        store
            .list_project_items(first.id, None)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .list_tasks_by_project(first.id, 10)
            .await
            .unwrap()
            .is_empty()
    );
    let detached = store.get_task(first_task_id).await.unwrap().unwrap();
    assert!(detached.project_id.is_none());
    assert_eq!(
        store
            .list_tasks_by_project(second.id, 10)
            .await
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn project_task_attribution_rows_and_purge_cleanup() {
    let store = Store::open_in_memory().unwrap();
    let (workspace, _channel, thread) = seed(&store).await;
    let project = store
        .create_project(project(workspace.id, "Attribution"))
        .await
        .unwrap();

    let mut project_task = task(workspace.id, Some(thread.id));
    project_task.project_id = Some(project.id);
    project_task.state = TaskState::Failed;
    project_task.ended_at = Some(now_ms());
    let task_id = project_task.id;
    let run = run(task_id);
    let run_id = run.id;
    store.create_task_with_run(project_task, run).await.unwrap();

    // Task and thread attribution are written with the task row.
    let items = store.list_project_items(project.id, None).await.unwrap();
    assert!(
        items
            .iter()
            .any(|item| item.kind == ProjectItemKind::Task && item.item_id == task_id.to_string())
    );
    assert!(
        items
            .iter()
            .any(|item| item.kind == ProjectItemKind::Thread
                && item.item_id == thread.id.to_string())
    );

    let pack = store
        .create_context_pack(ContextPack {
            id: ContextPackId::new(),
            workspace_id: workspace.id,
            task_id: None,
            name: Some("Project pack".to_owned()),
            sources: Vec::new(),
            state: ContextPackState::Active,
            created_at: now_ms(),
        })
        .await
        .unwrap();
    let item = store
        .add_project_item_if_project(
            project.id,
            workspace.id,
            ProjectItemKind::ContextPack,
            pack.id.as_str(),
        )
        .await
        .unwrap()
        .expect("context pack item");
    assert_eq!(item.kind, ProjectItemKind::ContextPack);
    assert!(
        store
            .add_project_item_if_project(
                project.id,
                workspace.id,
                ProjectItemKind::ContextPack,
                pack.id.as_str(),
            )
            .await
            .unwrap()
            .is_none(),
        "item attribution is idempotent"
    );

    let artifact = store
        .create_artifact(Artifact {
            id: sbot_domain::ArtifactId::new(),
            task_id,
            kind: "undo".to_owned(),
            uri: "backup.txt".to_owned(),
            metadata: json!({"action_index": 0}),
            created_at: now_ms(),
        })
        .await
        .unwrap();
    assert!(
        store
            .add_project_item_if_project(
                project.id,
                workspace.id,
                ProjectItemKind::Artifact,
                artifact.id.as_str(),
            )
            .await
            .unwrap()
            .is_some()
    );

    let approval = store
        .create_approval(approval(workspace.id, task_id, run_id))
        .await
        .unwrap();
    assert!(
        store
            .add_project_item_if_project(
                project.id,
                workspace.id,
                ProjectItemKind::Decision,
                approval.id.as_str(),
            )
            .await
            .unwrap()
            .is_some()
    );

    let items = store.list_project_items(project.id, None).await.unwrap();
    assert_eq!(items.len(), 5);
    for kind in [
        ProjectItemKind::Task,
        ProjectItemKind::Thread,
        ProjectItemKind::Artifact,
        ProjectItemKind::ContextPack,
        ProjectItemKind::Decision,
    ] {
        assert!(
            items.iter().any(|item| item.kind == kind),
            "missing {kind:?} item"
        );
    }

    // A workspace task creates no project attribution even with a thread.
    let workspace_task = task(workspace.id, Some(thread.id));
    let workspace_task_id = workspace_task.id;
    store
        .create_task_with_run(workspace_task, crate::tests::run(workspace_task_id))
        .await
        .unwrap();
    let items = store.list_project_items(project.id, None).await.unwrap();
    assert!(
        !items
            .iter()
            .any(|item| item.item_id == workspace_task_id.to_string())
    );

    // Purging the task removes its task/artifact/decision rows and events;
    // thread and context-pack rows are project metadata and stay.
    store.purge_task(task_id).await.unwrap();
    let remaining = store.list_project_items(project.id, None).await.unwrap();
    let kinds = remaining.iter().map(|item| item.kind).collect::<Vec<_>>();
    assert_eq!(kinds.len(), 2);
    assert!(kinds.contains(&ProjectItemKind::Thread));
    assert!(kinds.contains(&ProjectItemKind::ContextPack));
    assert!(!kinds.contains(&ProjectItemKind::Task));
    assert!(!kinds.contains(&ProjectItemKind::Artifact));
    assert!(!kinds.contains(&ProjectItemKind::Decision));
    let events = store.events_since(workspace.id, 0, 1_000).await.unwrap();
    assert!(
        events
            .iter()
            .filter(|event| event.kind == EventKind::ProjectItemAdded)
            .all(|event| event.payload["item_id"] != json!(artifact.id.as_str()))
    );
    assert!(
        events
            .iter()
            .filter(|event| event.kind == EventKind::ProjectItemAdded)
            .all(|event| event.payload["item_id"] != json!(approval.id.as_str()))
    );
}

#[tokio::test]
async fn skill_create_get_list_versions_and_validation() {
    let store = Store::open_in_memory().unwrap();
    let (workspace, _channel, _thread) = seed(&store).await;
    let key = SkillId::new().as_str();
    let first = store
        .create_skill(skill(workspace.id, &key, 1, SkillState::Draft))
        .await
        .unwrap();

    assert_eq!(
        store.get_skill(first.id).await.unwrap(),
        Some(first.clone())
    );
    assert_eq!(
        store
            .list_skills(workspace.id, Some(SkillState::Draft), 10)
            .await
            .unwrap(),
        vec![first.clone()]
    );
    assert!(store.next_skill_version(workspace.id, &key).await.unwrap() == 2);

    // The same lineage/version pair is unique per workspace.
    assert!(matches!(
        store
            .create_skill(skill(workspace.id, &key, 1, SkillState::Draft))
            .await
            .unwrap_err(),
        StoreError::Conflict(_)
    ));
    let second = store
        .create_skill(skill(workspace.id, &key, 2, SkillState::Draft))
        .await
        .unwrap();
    assert_eq!(second.version, 2);
    assert_eq!(
        store
            .list_skills(workspace.id, None, 10)
            .await
            .unwrap()
            .len(),
        2
    );
    assert!(
        store
            .list_skills(workspace.id, Some(SkillState::Active), 10)
            .await
            .unwrap()
            .is_empty()
    );

    let mut invalid = skill(workspace.id, &key, 3, SkillState::Draft);
    invalid.name = "   ".to_owned();
    assert!(matches!(
        store.create_skill(invalid).await.unwrap_err(),
        StoreError::Validation(_)
    ));
    let mut invalid = skill(workspace.id, &key, 0, SkillState::Draft);
    invalid.created_by = "extractor".to_owned();
    assert!(matches!(
        store.create_skill(invalid).await.unwrap_err(),
        StoreError::Validation(_)
    ));
    assert!(store.next_skill_version(workspace.id, " ").await.is_err());
}

#[tokio::test]
async fn task_skill_lineage_round_trips_lists_and_checks_workspace() {
    let store = Store::open_in_memory().unwrap();
    let (workspace, _channel, _thread) = seed(&store).await;
    let key = SkillId::new().as_str();
    let skill = store
        .create_skill(skill(workspace.id, &key, 1, SkillState::Active))
        .await
        .unwrap();

    let mut guided = task(workspace.id, None);
    guided.skill_id = Some(skill.id);
    let guided_id = guided.id;
    store
        .create_task_with_run(guided, run(guided_id))
        .await
        .expect("guided task");
    let loaded = store.get_task(guided_id).await.unwrap().expect("task");
    assert_eq!(loaded.skill_id, Some(skill.id));

    let unguided = task(workspace.id, None);
    let unguided_id = unguided.id;
    store
        .create_task_with_run(unguided, run(unguided_id))
        .await
        .expect("unguided task");
    assert_eq!(
        store
            .list_tasks_by_skill(skill.id, 10)
            .await
            .unwrap()
            .iter()
            .map(|task| task.id)
            .collect::<Vec<_>>(),
        vec![guided_id]
    );

    // The skill must belong to the task workspace.
    let other = store
        .create_workspace(Workspace {
            id: WorkspaceId::new(),
            name: "Other workspace".to_owned(),
            settings: json!({}),
            created_at: now_ms(),
        })
        .await
        .unwrap();
    let mut foreign = task(other.id, None);
    foreign.skill_id = Some(skill.id);
    let foreign_id = foreign.id;
    assert!(matches!(
        store
            .create_task_with_run(foreign, run(foreign_id))
            .await
            .unwrap_err(),
        StoreError::Validation(_)
    ));

    // Archiving the skill does not block retry lineage: the store checks the
    // workspace but deliberately not the skill state.
    store.archive_skill(skill.id).await.unwrap();
    let mut retried = task(workspace.id, None);
    retried.skill_id = Some(skill.id);
    let retried_id = retried.id;
    let (stored, _run) = store
        .create_task_with_run(retried, run(retried_id))
        .await
        .expect("retry lineage");
    assert_eq!(stored.skill_id, Some(skill.id));
}

#[tokio::test]
async fn skill_update_only_drafts_and_activation_archives_previous_version() {
    let store = Store::open_in_memory().unwrap();
    let (workspace, _channel, _thread) = seed(&store).await;
    let key = SkillId::new().as_str();
    let first = store
        .create_skill(skill(workspace.id, &key, 1, SkillState::Draft))
        .await
        .unwrap();

    let updated = store
        .update_skill_content(
            first.id,
            Some("  Reviewed skill  ".to_owned()),
            Some("reviewed description".to_owned()),
            Some(vec![SkillStep {
                tool: " fs.read ".to_owned(),
                risk: Some(RiskLevel::R0),
                approved: None,
                arguments: json!({"path": "README.md"}),
                summary: String::new(),
            }]),
            Some(SkillPermissions {
                tools: vec![" fs.read ".to_owned(), "fs.read".to_owned()],
                max_risk: Some(RiskLevel::R0),
                requires_approval: false,
            }),
        )
        .await
        .unwrap();
    assert_eq!(updated.name, "Reviewed skill");
    assert_eq!(updated.description.as_deref(), Some("reviewed description"));
    assert_eq!(updated.steps[0].summary, "tool fs.read");
    assert_eq!(updated.permissions.tools, vec!["fs.read"]);
    assert!(!updated.permissions.requires_approval);

    let active = store.activate_skill(updated.id).await.unwrap();
    assert_eq!(active.state, SkillState::Active);
    assert!(matches!(
        store
            .update_skill_content(active.id, Some("blocked".to_owned()), None, None, None)
            .await
            .unwrap_err(),
        StoreError::Validation(_)
    ));

    let second = store
        .create_skill(skill(workspace.id, &key, 2, SkillState::Draft))
        .await
        .unwrap();
    let second_active = store.activate_skill(second.id).await.unwrap();
    assert_eq!(second_active.state, SkillState::Active);
    let first_now = store.get_skill(first.id).await.unwrap().unwrap();
    assert_eq!(first_now.state, SkillState::Archived);
    assert_eq!(
        store
            .list_skills(workspace.id, Some(SkillState::Active), 10)
            .await
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        store
            .list_skills(workspace.id, Some(SkillState::Archived), 10)
            .await
            .unwrap()
            .len(),
        1
    );

    // Archived rows neither reactivate nor archive twice.
    assert!(matches!(
        store.activate_skill(first.id).await.unwrap_err(),
        StoreError::InvalidTransition { .. }
    ));
    let archived = store.archive_skill(second.id).await.unwrap();
    assert_eq!(archived.state, SkillState::Archived);
    assert!(matches!(
        store.archive_skill(second.id).await.unwrap_err(),
        StoreError::InvalidTransition { .. }
    ));

    let events = store.events_since(workspace.id, 0, 100).await.unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|event| event.kind == EventKind::SkillCreated)
            .count(),
        2
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| event.kind == EventKind::SkillUpdated)
            .count(),
        1
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| event.kind == EventKind::SkillActivated)
            .count(),
        2
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| event.kind == EventKind::SkillArchived)
            .count(),
        2
    );
}

#[tokio::test]
async fn skills_are_workspace_isolated_and_project_delete_detaches() {
    let store = Store::open_in_memory().unwrap();
    let (first_workspace, _channel, _thread) = seed(&store).await;
    let second_workspace = store
        .create_workspace(crate::tests::workspace())
        .await
        .unwrap();
    let key = SkillId::new().as_str();

    let first = store
        .create_skill(skill(first_workspace.id, &key, 1, SkillState::Draft))
        .await
        .unwrap();
    let second = store
        .create_skill(skill(second_workspace.id, &key, 1, SkillState::Draft))
        .await
        .unwrap();
    assert_eq!(
        store
            .list_skills(first_workspace.id, None, 10)
            .await
            .unwrap(),
        vec![first.clone()]
    );
    assert_eq!(
        store
            .list_skills(second_workspace.id, None, 10)
            .await
            .unwrap(),
        vec![second.clone()]
    );
    // The same key starts again at version 1 in another workspace.
    assert_eq!(
        store
            .next_skill_version(second_workspace.id, &key)
            .await
            .unwrap(),
        2
    );

    let project = store
        .create_project(project(first_workspace.id, "Skill project"))
        .await
        .unwrap();
    let mut attached = skill(
        first_workspace.id,
        &SkillId::new().as_str(),
        1,
        SkillState::Draft,
    );
    attached.project_id = Some(project.id);
    let attached = store.create_skill(attached).await.unwrap();
    assert_eq!(attached.project_id, Some(project.id));

    // A project in another workspace cannot own the skill.
    let mut cross = skill(
        second_workspace.id,
        &SkillId::new().as_str(),
        1,
        SkillState::Draft,
    );
    cross.project_id = Some(project.id);
    assert!(matches!(
        store.create_skill(cross).await.unwrap_err(),
        StoreError::Validation(_)
    ));

    store.delete_project(project.id).await.unwrap();
    let detached = store.get_skill(attached.id).await.unwrap().unwrap();
    assert!(detached.project_id.is_none());
}

#[tokio::test]
async fn skill_rows_are_removed_with_their_source_task_and_workspace() {
    let store = Store::open_in_memory().unwrap();
    let (workspace, _channel, _thread) = seed(&store).await;

    let target = terminal_task(workspace.id);
    let target_id = target.id;
    let run = run(target_id);
    store.create_task_with_run(target, run).await.unwrap();

    let key = SkillId::new().as_str();
    let mut derived = skill(workspace.id, &key, 1, SkillState::Draft);
    derived.source_task_id = Some(target_id);
    let derived_id = derived.id;
    let derived = store.create_skill(derived).await.unwrap();
    assert_eq!(
        store.draft_skill_for_task(target_id).await.unwrap(),
        Some(derived.clone())
    );

    store.purge_task(target_id).await.unwrap();
    assert!(store.get_skill(derived_id).await.unwrap().is_none());
    let events = store.events_since(workspace.id, 0, 1_000).await.unwrap();
    assert!(
        !events
            .iter()
            .any(|event| event.aggregate_id == derived_id.as_str()),
        "skill events must not outlive the purged task"
    );

    // Deleting the workspace cascades every remaining skill row.
    let survivor = store
        .create_skill(skill(
            workspace.id,
            &SkillId::new().as_str(),
            1,
            SkillState::Active,
        ))
        .await
        .unwrap();
    let report = store.purge_workspace(workspace.id).await.unwrap();
    assert_eq!(report.workspace_id, workspace.id);
    assert!(store.get_skill(survivor.id).await.unwrap().is_none());
}

#[tokio::test]
async fn skill_new_version_forks_lineage_and_keeps_content_independent() {
    let store = Store::open_in_memory().unwrap();
    let (workspace, _channel, _thread) = seed(&store).await;
    let key = SkillId::new().as_str();
    let first = store
        .create_skill(skill(workspace.id, &key, 1, SkillState::Draft))
        .await
        .unwrap();
    let first = store.activate_skill(first.id).await.unwrap();
    assert_eq!(first.state, SkillState::Active);

    let second = store
        .new_skill_version(first.id, "  reviewer  ")
        .await
        .unwrap();
    assert_ne!(second.id, first.id);
    assert_eq!(second.version, 2);
    assert_eq!(second.state, SkillState::Draft);
    assert_eq!(second.skill_key, first.skill_key);
    assert_eq!(second.workspace_id, first.workspace_id);
    assert_eq!(second.project_id, first.project_id);
    assert_eq!(second.source_task_id, first.source_task_id);
    assert_eq!(second.name, first.name);
    assert_eq!(second.description, first.description);
    assert_eq!(second.steps, first.steps);
    assert_eq!(second.permissions, first.permissions);
    assert_eq!(second.created_by, "reviewer");

    // Forking does not change the source version; it stays active until the
    // new draft is activated.
    let source_before = store.get_skill(first.id).await.unwrap().unwrap();
    assert_eq!(source_before.state, SkillState::Active);

    let edited = store
        .update_skill_content(
            second.id,
            Some("Release v2".to_owned()),
            Some("second revision".to_owned()),
            Some(vec![SkillStep {
                tool: "fs.read".to_owned(),
                risk: Some(RiskLevel::R0),
                approved: None,
                arguments: json!({"path": "CHANGELOG.md"}),
                summary: "read the changelog".to_owned(),
            }]),
            Some(SkillPermissions {
                tools: vec!["fs.read".to_owned()],
                max_risk: Some(RiskLevel::R0),
                requires_approval: false,
            }),
        )
        .await
        .unwrap();
    assert_eq!(edited.id, second.id);
    assert_eq!(edited.name, "Release v2");
    assert_eq!(edited.steps.len(), 1);
    assert_eq!(edited.steps[0].tool, "fs.read");

    let source_after = store.get_skill(first.id).await.unwrap().unwrap();
    assert_eq!(source_after.name, source_before.name);
    assert_eq!(source_after.description, source_before.description);
    assert_eq!(source_after.steps, source_before.steps);
    assert_eq!(source_after.permissions, source_before.permissions);
    assert_eq!(source_after.state, SkillState::Active);

    let activated = store.activate_skill(second.id).await.unwrap();
    assert_eq!(activated.state, SkillState::Active);
    assert_eq!(activated.name, "Release v2");
    let first_now = store.get_skill(first.id).await.unwrap().unwrap();
    assert_eq!(first_now.state, SkillState::Archived);

    let listed = store.list_skills(workspace.id, None, 10).await.unwrap();
    assert_eq!(listed.len(), 2);
    assert!(listed.iter().any(|skill| skill.id == first.id
        && skill.version == 1
        && skill.state == SkillState::Archived));
    assert!(listed.iter().any(|skill| skill.id == second.id
        && skill.version == 2
        && skill.state == SkillState::Active));

    // Archived versions remain forkable; the lineage continues at version 3.
    let third = store.new_skill_version(first.id, "reviewer").await.unwrap();
    assert_eq!(third.version, 3);
    assert_eq!(third.state, SkillState::Draft);
    assert_eq!(third.skill_key, key);
    assert_eq!(third.source_task_id, first.source_task_id);
    assert_eq!(
        store.next_skill_version(workspace.id, &key).await.unwrap(),
        4
    );
    assert!(matches!(
        store.new_skill_version(first.id, "   ").await.unwrap_err(),
        StoreError::Validation(_)
    ));
}
