//! End-to-end engine tests against an in-memory store, the builtin tool set,
//! the default policy and a scripted mock model.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use chrono::Utc;
use futures::StreamExt;
use futures::stream::BoxStream;
use proptest::prelude::*;
use serde_json::json;
use tempfile::TempDir;

use sbot_domain::{
    Approval, ApprovalDecision, ApprovalMode, ApprovalState, Artifact, ArtifactId, AutonomyLevel,
    BotMessage, BotMessageId, BotMessageRole, ContextPack, ContextPackId, ContextPackState,
    ContextSource, ContextSourceKind, Device, DeviceId, DeviceStatus, EventKind, Mandate, Memory,
    MemoryId, MemoryKind, MemoryScope, MemorySessionMode, MemorySource, MemoryState, MemoryTier,
    Notification, NotificationCategory, Project, ProjectId, ProjectItemKind, ProjectPolicy,
    ProjectStatus, ReasoningEffort, Receipt, ReceiptAction, RiskLevel, Run, RunId, RunState,
    Sensitivity, Task, TaskId, TaskState, UndoState, Workspace, WorkspaceId,
};
use sbot_engine::{
    CreateBotRequest, CreateTaskRequest, Engine, EngineApi, EngineConfig, EngineDeps,
    UpdateBotRequest,
};
use sbot_memory::{MemoryPort, MemoryService, MemorySettings, StoreMemoryRepository};
use sbot_model::{
    Capabilities, ChatRole, CompletionEvent, CompletionRequest, EmbeddingRequest, Gateway,
    MockProvider, ModelError, ModelProvider, ModelSpec, Pricing, ReasoningSource, ReasoningSpec,
    RetryConfig, Role, ToolCall, Usage,
};
use sbot_policy::PolicyEngine;
use sbot_store::Store;
use sbot_tools::{ToolContext, ToolRegistry};
use sbot_watchdog::WatchdogConfig;

fn test_spec() -> ModelSpec {
    ModelSpec {
        id: "test".to_owned(),
        display_name: "Test".to_owned(),
        context_window: 200_000,
        max_output_tokens: 8_192,
        enabled: true,
        capabilities: Capabilities {
            streaming: true,
            tool_calls: true,
            parallel_tool_calls: true,
            vision: false,
            reasoning: true,
            json_mode: true,
            embeddings: false,
        },
        pricing: None,
        reasoning: None,
    }
}

fn spec_for(id: &str, pricing: Option<Pricing>) -> ModelSpec {
    let mut spec = test_spec();
    spec.id = id.to_owned();
    spec.display_name = id.to_owned();
    spec.pricing = pricing;
    spec
}

struct Harness {
    engine: Arc<Engine>,
    store: Arc<Store>,
    workspace: WorkspaceId,
    _dir: TempDir,
}

async fn build_harness(provider: Arc<dyn ModelProvider>, provider_id: &str) -> Harness {
    build_harness_with(provider, provider_id, |_| {}).await
}

async fn build_harness_with(
    provider: Arc<dyn ModelProvider>,
    provider_id: &str,
    configure: impl FnOnce(&mut EngineConfig),
) -> Harness {
    build_harness_full(provider, provider_id, |_| {}, configure).await
}

async fn build_harness_full(
    provider: Arc<dyn ModelProvider>,
    provider_id: &str,
    configure_gateway: impl FnOnce(&mut Gateway),
    configure: impl FnOnce(&mut EngineConfig),
) -> Harness {
    build_harness_full_with_tools(provider, provider_id, configure_gateway, |_| {}, configure).await
}

async fn build_harness_full_with_tools(
    provider: Arc<dyn ModelProvider>,
    provider_id: &str,
    configure_gateway: impl FnOnce(&mut Gateway),
    configure_tools: impl FnOnce(&mut ToolRegistry),
    configure: impl FnOnce(&mut EngineConfig),
) -> Harness {
    let dir = TempDir::new().expect("tempdir");
    let store = Arc::new(Store::open_in_memory().expect("store"));

    let mut gateway = Gateway::empty();
    gateway.register_provider(provider);
    gateway.register_model(provider_id, test_spec());
    configure_gateway(&mut gateway);
    let gateway = Arc::new(gateway);

    let memory: Arc<dyn MemoryPort> = Arc::new(MemoryService::new(
        Arc::new(StoreMemoryRepository::new(Arc::clone(&store))),
        MemorySettings::default(),
    ));

    let mut config = EngineConfig {
        workspace_root: dir.path().to_path_buf(),
        worker_model: Some(format!("{provider_id}/test")),
        ..Default::default()
    };
    configure(&mut config);
    let mut tools = ToolRegistry::builtin();
    configure_tools(&mut tools);
    let engine = Engine::new(
        EngineDeps {
            store: Arc::clone(&store),

            model_gateway: Arc::new(sbot_engine::ModelGatewayService::empty(store.clone())),
            gateway,
            tools: Arc::new(tools),
            policy: Arc::new(PolicyEngine::from_default_toml().expect("policy")),
            memory,
        },
        config,
    );
    engine.start().await.expect("start");
    let workspace = store
        .list_workspaces()
        .await
        .expect("workspaces")
        .first()
        .expect("default workspace")
        .id;
    Harness {
        engine,
        store,
        workspace,
        _dir: dir,
    }
}

fn request(title: &str, input: &str) -> CreateTaskRequest {
    CreateTaskRequest {
        scope: Vec::new(),
        workspace_id: None,
        title: title.to_owned(),
        input: input.to_owned(),
        autonomy: None,
        risk_ceiling: None,
        approval_mode: None,
        idempotency_key: None,
        thread_id: None,
        context_pack_id: None,
        model: None,
        device: None,
        required_capabilities: Vec::new(),
        project_id: None,
        memory_mode: None,
        skill_id: None,
        bot_id: None,
    }
}

fn shell_call(id: &str, command: &str) -> ToolCall {
    ToolCall {
        id: id.to_owned(),
        name: "shell.exec".to_owned(),
        arguments: json!({ "command": command }),
    }
}

fn background_shell_call(id: &str, command: &str) -> ToolCall {
    ToolCall {
        id: id.to_owned(),
        name: "shell.exec".to_owned(),
        arguments: json!({ "command": command, "background": true }),
    }
}

async fn wait_task_state(store: &Store, task_id: TaskId, target: TaskState) -> Task {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let task = store
            .get_task(task_id)
            .await
            .expect("get task")
            .expect("task exists");
        if task.state == target {
            return task;
        }
        assert!(
            !task.state.is_terminal(),
            "task reached terminal state {:?} while waiting for {target:?}",
            task.state
        );
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {target:?}; current state {:?}",
            task.state
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn register_device(
    store: &Store,
    workspace: WorkspaceId,
    name: &str,
    status: DeviceStatus,
) -> Device {
    let device = Device {
        id: DeviceId::new(),
        workspace_id: workspace,
        name: name.to_owned(),
        platform: "linux".to_owned(),
        public_key: String::new(),
        capabilities: vec!["shell".to_owned()],
        status,
        last_seen_at: Some(Utc::now()),
        max_concurrent_tasks: 1,
        max_daily_tasks: 0,
    };
    store
        .register_device(device.clone())
        .await
        .expect("register device");
    device
}

/// Insert a task and run in an exact lifecycle state without spawning a worker.
async fn seed_task_with_run(
    store: &Store,
    workspace: WorkspaceId,
    state: TaskState,
    run_state: RunState,
    device: Option<DeviceId>,
) -> (Task, Run) {
    let created_at = Utc::now();
    let task = Task {
        id: TaskId::new(),
        workspace_id: workspace,
        thread_id: None,
        title: "Seeded task".to_owned(),
        state,
        mandate: Mandate::for_task("seeded goal", "tester"),
        policy_version: 1,
        device_id: device,
        project_id: None,
        skill_id: None,
        bot_id: None,
        memory_mode: Default::default(),
        created_at,
        ended_at: None,
    };
    let run = Run {
        id: RunId::new(),
        task_id: task.id,
        state: run_state,
        model: Some("mock/test".to_owned()),
        started_at: created_at,
        ended_at: None,
        report: None,
    };
    store
        .create_task_with_run(task, run)
        .await
        .expect("seed task with run")
}

/// Extraction may be asynchronous, so poll for the candidate it persists.
async fn wait_memory_candidate(store: &Store, workspace: WorkspaceId, needle: &str) -> Memory {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let candidates = store
            .list_memories(workspace, Some(MemoryState::Candidate))
            .await
            .expect("candidates");
        if let Some(candidate) = candidates
            .into_iter()
            .find(|memory| memory.content.contains(needle))
        {
            return candidate;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for a candidate containing {needle}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn wait_notifications(
    store: &Store,
    workspace: WorkspaceId,
    category: NotificationCategory,
) -> Vec<Notification> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let notifications = store
            .list_notifications(workspace, false)
            .await
            .expect("notifications");
        let matching: Vec<Notification> = notifications
            .into_iter()
            .filter(|notification| notification.category == category)
            .collect();
        if !matching.is_empty() {
            return matching;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for a {category:?} notification"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn wait_pending_approval(engine: &Engine, task_id: TaskId) -> Approval {
    // Generous bound: the full workspace suite runs many engine tests in
    // parallel, so a 10s window is too tight on a loaded CI machine.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(180);
    loop {
        let detail = engine.task_detail(task_id).await.expect("task detail");
        if let Some(approval) = detail
            .approvals
            .iter()
            .find(|approval| approval.state == ApprovalState::Pending)
        {
            return approval.clone();
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for a pending approval"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn wait_tool_started(engine: &Engine, task_id: TaskId) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(180);
    loop {
        let detail = engine.task_detail(task_id).await.expect("task detail");
        if detail
            .events
            .iter()
            .any(|event| event.kind == EventKind::ToolCallStarted)
        {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for a tool call to start"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn approve_next_shell(engine: &Engine, task_id: TaskId) {
    let approval = wait_pending_approval(engine, task_id).await;
    engine
        .respond_approval(
            approval.id,
            ApprovalDecision::Approve,
            Some("tester".to_owned()),
            None,
        )
        .await
        .expect("approve shell");
}

fn chrono_duration(duration: Duration) -> chrono::Duration {
    chrono::Duration::from_std(duration).expect("duration fits chrono")
}

fn watchdog_config(
    no_progress: Duration,
    prompt: Duration,
    restart: Duration,
    terminate: Duration,
    long_task_grace: Duration,
) -> WatchdogConfig {
    WatchdogConfig {
        no_progress_after: chrono_duration(no_progress),
        prompt_after: chrono_duration(prompt),
        restart_after: chrono_duration(restart),
        terminate_after: chrono_duration(terminate),
        long_task_grace: chrono_duration(long_task_grace),
        loop_repeat_threshold: 100,
        ..Default::default()
    }
}

async fn wait_metrics_model_errors(engine: &Engine, at_least: u64) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        if engine.metrics_snapshot().await.model_errors >= at_least {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {at_least} model errors"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn happy_path_reaches_done_with_report_and_notification() {
    let provider = Arc::new(MockProvider::scripted(vec![vec![
        CompletionEvent::TextDelta("done".to_owned()),
        CompletionEvent::Done,
    ]]));
    let harness = build_harness(provider, "mock").await;

    let created = harness
        .engine
        .create_task(request("Say hi", "Say hi"))
        .await
        .expect("create");
    let task = wait_task_state(&harness.store, created.task.id, TaskState::Done).await;
    assert_eq!(task.state, TaskState::Done);

    let detail = harness
        .engine
        .task_detail(created.task.id)
        .await
        .expect("detail");
    let run = detail.runs.last().expect("run");
    assert_eq!(run.state, RunState::Completed);
    assert_eq!(
        run.report.as_ref().expect("report").summary.as_str(),
        "done"
    );
    assert!(detail.receipt.is_some(), "receipt must exist");
    assert!(
        detail
            .events
            .iter()
            .any(|event| event.kind == EventKind::TaskStateChanged)
    );
    assert!(
        detail
            .events
            .iter()
            .any(|event| event.kind == EventKind::RunStateChanged)
    );
    let completed = wait_notifications(
        &harness.store,
        task.workspace_id,
        NotificationCategory::Completed,
    )
    .await;
    assert_eq!(completed.len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn explicit_model_override_is_stored_and_used_for_cost() {
    let provider = Arc::new(MockProvider::scripted(vec![vec![
        CompletionEvent::Usage(Usage {
            input_tokens: 1_000_000,
            output_tokens: 0,
            cached_tokens: 0,
            reasoning_tokens: 0,
        }),
        CompletionEvent::TextDelta("done".to_owned()),
        CompletionEvent::Done,
    ]]));
    let harness = build_harness_full(
        provider.clone(),
        "mock",
        |gateway| {
            gateway.register_model(
                "mock",
                spec_for(
                    "alt",
                    Some(Pricing {
                        input_per_mtok: 2.0,
                        output_per_mtok: 8.0,
                        cached_input_per_mtok: None,
                        reasoning_per_mtok: None,
                    }),
                ),
            );
        },
        |_| {},
    )
    .await;

    let mut create = request("Override", "Use the alternate model");
    create.model = Some("mock/alt".to_owned());
    let created = harness.engine.create_task(create).await.expect("create");
    assert_eq!(created.run.model.as_deref(), Some("mock/alt"));

    wait_task_state(&harness.store, created.task.id, TaskState::Done).await;
    let detail = harness
        .engine
        .task_detail(created.task.id)
        .await
        .expect("detail");
    let run = detail.runs.last().expect("run");
    assert_eq!(run.model.as_deref(), Some("mock/alt"));
    let report = run.report.as_ref().expect("report");
    assert_eq!(report.summary, "done");
    assert!(
        report.cost_micros > 0,
        "the override model pricing must be used"
    );
    assert_eq!(provider.requests()[0].model.as_deref(), Some("alt"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn invalid_model_override_is_rejected_without_a_task() {
    let provider = Arc::new(MockProvider::new("mock"));
    let harness = build_harness(provider, "mock").await;

    let mut create = request("Bad model", "Bad model");
    create.model = Some("missing/model".to_owned());
    let error = harness
        .engine
        .create_task(create)
        .await
        .expect_err("an unknown provider must be rejected");
    assert!(
        matches!(error, sbot_engine::EngineError::Invalid(_)),
        "expected Invalid, got {error:?}"
    );

    let tasks = harness
        .store
        .list_tasks(harness.workspace, None, 100)
        .await
        .expect("tasks");
    assert!(
        tasks.is_empty(),
        "a rejected model override must not create a task"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn absent_model_keeps_the_configured_worker_model() {
    let provider = Arc::new(MockProvider::scripted(vec![vec![
        CompletionEvent::TextDelta("done".to_owned()),
        CompletionEvent::Done,
    ]]));
    let harness = build_harness(provider.clone(), "mock").await;

    let created = harness
        .engine
        .create_task(request("Default model", "Default model"))
        .await
        .expect("create");
    assert_eq!(created.run.model.as_deref(), Some("mock/test"));

    wait_task_state(&harness.store, created.task.id, TaskState::Done).await;
    assert_eq!(provider.requests()[0].model.as_deref(), Some("test"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn worker_model_role_is_stored_as_a_canonical_reference() {
    let provider = Arc::new(MockProvider::scripted(vec![vec![
        CompletionEvent::TextDelta("done".to_owned()),
        CompletionEvent::Done,
    ]]));
    let harness = build_harness_full(
        provider.clone(),
        "mock",
        |gateway| {
            gateway.register_model("mock", spec_for("alt", None));
            gateway.set_role_model(Role::Worker, "mock/alt");
        },
        |config| {
            config.worker_model = Some("worker".to_owned());
        },
    )
    .await;

    let created = harness
        .engine
        .create_task(request("Role model", "Role model"))
        .await
        .expect("create");
    assert_eq!(created.run.model.as_deref(), Some("mock/alt"));

    wait_task_state(&harness.store, created.task.id, TaskState::Done).await;
    assert_eq!(provider.requests()[0].model.as_deref(), Some("alt"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retry_inherits_the_previous_run_model() {
    let provider: Arc<dyn ModelProvider> = Arc::new(SlowProvider {
        delay: Duration::from_secs(5),
    });
    let harness = build_harness_full(
        provider,
        "slow",
        |gateway| {
            gateway.register_model("slow", spec_for("alt", None));
        },
        |_| {},
    )
    .await;

    let mut create = request("Slow override", "Do the slow thing");
    create.model = Some("slow/alt".to_owned());
    let created = harness.engine.create_task(create).await.expect("create");
    assert_eq!(created.run.model.as_deref(), Some("slow/alt"));
    harness
        .engine
        .stop_task(created.task.id)
        .await
        .expect("stop");

    let retried = harness
        .engine
        .retry_task(created.task.id)
        .await
        .expect("retry");
    assert_eq!(
        retried.run.model.as_deref(),
        Some("slow/alt"),
        "a retry must inherit the previous run's model"
    );
    let _ = harness.engine.stop_task(retried.task.id).await;
}

fn project_fixture(workspace: WorkspaceId, name: &str) -> Project {
    let now = Utc::now();
    Project {
        id: ProjectId::new(),
        workspace_id: workspace,
        name: name.to_owned(),
        goal: Some("project goal".to_owned()),
        status: ProjectStatus::Active,
        policy: ProjectPolicy {
            autonomy: Some(AutonomyLevel::L3),
            risk_ceiling: Some(RiskLevel::R1),
            memory_scope: Some("project".to_owned()),
        },
        members: vec!["alice".to_owned()],
        created_by: "alice".to_owned(),
        created_at: now,
        updated_at: now,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn create_task_inherits_project_policy_and_attributes_the_task() {
    let provider = Arc::new(MockProvider::scripted(vec![
        vec![
            CompletionEvent::TextDelta("done".to_owned()),
            CompletionEvent::Done,
        ],
        vec![
            CompletionEvent::TextDelta("done".to_owned()),
            CompletionEvent::Done,
        ],
    ]));
    let harness = build_harness(provider, "mock").await;
    let project = harness
        .store
        .create_project(project_fixture(harness.workspace, "Inherited"))
        .await
        .expect("project");

    let mut create = request("Project task", "Do project work");
    create.project_id = Some(project.id);
    let created = harness.engine.create_task(create).await.expect("create");
    assert_eq!(created.task.project_id, Some(project.id));
    assert_eq!(
        created.task.mandate.autonomy,
        AutonomyLevel::L3,
        "an omitted autonomy inherits the project policy"
    );
    assert_eq!(
        created.task.mandate.risk_ceiling,
        RiskLevel::R1,
        "an omitted risk ceiling inherits the project policy"
    );

    // Explicit request values always win over the project policy.
    let mut explicit = request("Explicit task", "Do explicit work");
    explicit.project_id = Some(project.id);
    explicit.autonomy = Some(AutonomyLevel::L0);
    explicit.risk_ceiling = Some(RiskLevel::R3);
    let explicit = harness.engine.create_task(explicit).await.expect("create");
    assert_eq!(explicit.task.mandate.autonomy, AutonomyLevel::L0);
    assert_eq!(explicit.task.mandate.risk_ceiling, RiskLevel::R3);

    let tasks = harness
        .store
        .list_tasks_by_project(project.id, 10)
        .await
        .expect("project tasks");
    let ids = tasks.iter().map(|task| task.id).collect::<Vec<_>>();
    assert!(ids.contains(&created.task.id));
    assert!(ids.contains(&explicit.task.id));
    let items = harness
        .store
        .list_project_items(project.id, Some(ProjectItemKind::Task))
        .await
        .expect("project items");
    assert!(
        items
            .iter()
            .any(|item| item.item_id == created.task.id.to_string())
    );

    let _ = harness.engine.stop_task(created.task.id).await;
    let _ = harness.engine.stop_task(explicit.task.id).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn archived_project_rejects_new_tasks_and_retry_inherits_project() {
    let provider: Arc<dyn ModelProvider> = Arc::new(SlowProvider {
        delay: Duration::from_secs(5),
    });
    let harness = build_harness(provider, "slow").await;
    let project = harness
        .store
        .create_project(project_fixture(harness.workspace, "Lifecycle"))
        .await
        .expect("project");

    let mut create = request("Project lifecycle", "Do lifecycle work");
    create.project_id = Some(project.id);
    let created = harness.engine.create_task(create).await.expect("create");
    harness
        .engine
        .stop_task(created.task.id)
        .await
        .expect("stop");

    let retried = harness
        .engine
        .retry_task(created.task.id)
        .await
        .expect("retry");
    assert_eq!(
        retried.task.project_id,
        Some(project.id),
        "a retry inherits the original project"
    );
    let _ = harness.engine.stop_task(retried.task.id).await;

    harness
        .store
        .set_project_status(project.id, ProjectStatus::Archived)
        .await
        .expect("archive");
    let mut blocked = request("Archived", "Should fail");
    blocked.project_id = Some(project.id);
    let error = harness.engine.create_task(blocked).await.unwrap_err();
    assert!(
        matches!(error, sbot_engine::EngineError::Validation(_)),
        "archived projects reject new tasks: {error:?}"
    );

    let archived_task = Task {
        id: TaskId::new(),
        workspace_id: harness.workspace,
        thread_id: None,
        title: "Archived project task".to_owned(),
        state: TaskState::Failed,
        mandate: Mandate::for_task("archived", "user"),
        policy_version: 1,
        device_id: None,
        project_id: Some(project.id),
        skill_id: None,
        bot_id: None,
        memory_mode: Default::default(),
        created_at: Utc::now(),
        ended_at: Some(Utc::now()),
    };
    let archived_task_id = archived_task.id;
    harness
        .store
        .create_task_with_run(
            archived_task,
            Run {
                id: RunId::new(),
                task_id: archived_task_id,
                state: RunState::Failed,
                model: None,
                started_at: Utc::now(),
                ended_at: Some(Utc::now()),
                report: None,
            },
        )
        .await
        .expect("seed archived project task");
    // The store allows seeding for history; the engine rejects the retry.
    let error = harness
        .engine
        .retry_task(archived_task_id)
        .await
        .unwrap_err();
    assert!(
        matches!(error, sbot_engine::EngineError::Validation(_)),
        "retrying into an archived project is rejected: {error:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn project_task_attributes_its_context_pack() {
    let provider: Arc<dyn ModelProvider> = Arc::new(SlowProvider {
        delay: Duration::from_secs(5),
    });
    let harness = build_harness(provider, "slow").await;
    let project = harness
        .store
        .create_project(project_fixture(harness.workspace, "Packed"))
        .await
        .expect("project");
    let pack = harness
        .store
        .create_context_pack(ContextPack {
            id: ContextPackId::new(),
            workspace_id: harness.workspace,
            task_id: None,
            name: Some("Project pack".to_owned()),
            sources: Vec::new(),
            state: ContextPackState::Active,
            created_at: Utc::now(),
        })
        .await
        .expect("context pack");

    let mut create = request("Packed task", "Use the project pack");
    create.project_id = Some(project.id);
    create.context_pack_id = Some(pack.id);
    let created = harness.engine.create_task(create).await.expect("create");
    let items = harness
        .store
        .list_project_items(project.id, Some(ProjectItemKind::ContextPack))
        .await
        .expect("project items");
    assert!(
        items.iter().any(|item| item.item_id == pack.id.to_string()),
        "the attached context pack must be attributed: {items:?}"
    );
    let _ = harness.engine.stop_task(created.task.id).await;

    // A workspace task attaches the pack but creates no project item.
    let workspace_pack = harness
        .store
        .create_context_pack(ContextPack {
            id: ContextPackId::new(),
            workspace_id: harness.workspace,
            task_id: None,
            name: Some("Workspace pack".to_owned()),
            sources: Vec::new(),
            state: ContextPackState::Active,
            created_at: Utc::now(),
        })
        .await
        .expect("workspace pack");
    let mut create = request("Workspace task", "Use the workspace pack");
    create.context_pack_id = Some(workspace_pack.id);
    let created = harness.engine.create_task(create).await.expect("create");
    let items = harness
        .store
        .list_project_items(project.id, None)
        .await
        .expect("project items");
    assert!(
        !items
            .iter()
            .any(|item| item.item_id == workspace_pack.id.to_string()),
        "a workspace task must not attribute its pack: {items:?}"
    );
    let _ = harness.engine.stop_task(created.task.id).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tool_path_executes_and_records_receipt_action() {
    let provider = Arc::new(MockProvider::scripted(vec![
        vec![
            CompletionEvent::ToolCall(ToolCall {
                id: "call-list".to_owned(),
                name: "fs.list".to_owned(),
                arguments: json!({ "path": "." }),
            }),
            CompletionEvent::Done,
        ],
        vec![
            CompletionEvent::TextDelta("listed".to_owned()),
            CompletionEvent::Done,
        ],
    ]));
    let harness = build_harness(provider, "mock").await;

    let created = harness
        .engine
        .create_task(request("List files", "List files"))
        .await
        .expect("create");
    wait_task_state(&harness.store, created.task.id, TaskState::Done).await;

    let detail = harness
        .engine
        .task_detail(created.task.id)
        .await
        .expect("detail");
    let receipt = detail.receipt.expect("receipt");
    assert_eq!(receipt.actions.len(), 1);
    assert_eq!(receipt.actions[0].tool, "fs.list");
    assert!(
        detail
            .events
            .iter()
            .any(|event| event.kind == EventKind::ToolCallStarted)
    );
    assert!(
        detail
            .events
            .iter()
            .any(|event| event.kind == EventKind::ToolCallFinished)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn task_trace_explains_tool_steps_and_totals() {
    let provider = Arc::new(MockProvider::scripted(vec![
        vec![
            CompletionEvent::ToolCall(ToolCall {
                id: "call-list".to_owned(),
                name: "fs.list".to_owned(),
                arguments: json!({ "path": "." }),
            }),
            CompletionEvent::Done,
        ],
        vec![
            CompletionEvent::TextDelta("listed".to_owned()),
            CompletionEvent::Done,
        ],
    ]));
    let harness = build_harness(provider, "mock").await;
    let created = harness
        .engine
        .create_task(request("Trace me", "Trace me"))
        .await
        .expect("create");
    wait_task_state(&harness.store, created.task.id, TaskState::Done).await;

    let trace = harness
        .engine
        .task_trace(created.task.id)
        .await
        .expect("trace");
    assert_eq!(trace.task_id, created.task.id);
    assert!(!trace.why.is_empty());
    assert_eq!(trace.runs.len(), 1);
    assert!(trace.totals.tool_calls >= 1);
    assert!(
        trace.runs[0]
            .steps
            .iter()
            .any(|step| step.kind == "tool" && step.tool.as_deref() == Some("fs.list")),
        "trace should name the executed tool: {:?}",
        trace.runs[0].steps
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn policy_overview_counts_hits_and_preview_is_side_effect_free() {
    let provider = Arc::new(MockProvider::scripted(vec![
        vec![
            CompletionEvent::ToolCall(ToolCall {
                id: "call-list".to_owned(),
                name: "fs.list".to_owned(),
                arguments: json!({ "path": "." }),
            }),
            CompletionEvent::Done,
        ],
        vec![
            CompletionEvent::TextDelta("listed".to_owned()),
            CompletionEvent::Done,
        ],
    ]));
    let harness = build_harness(provider, "mock").await;
    let created = harness
        .engine
        .create_task(request("Policy", "Policy"))
        .await
        .expect("create");
    wait_task_state(&harness.store, created.task.id, TaskState::Done).await;

    let overview = harness.engine.policy_overview();
    assert!(overview.version > 0);
    assert!(!overview.rules.is_empty());
    assert!(
        overview.rules.iter().any(|rule| rule.hits > 0),
        "at least one rule should have matched the tool call: {overview:?}"
    );

    let allow = harness
        .engine
        .policy_preview(sbot_engine::PolicyPreviewRequest {
            tool: "fs.read".to_owned(),
            arguments: json!({ "path": "notes.txt" }),
            risk: RiskLevel::R0,
            autonomy: AutonomyLevel::L2,
            workspace_risk_ceiling: Some(RiskLevel::R2),
        });
    assert_eq!(allow.decision, "allow");
    let high = harness
        .engine
        .policy_preview(sbot_engine::PolicyPreviewRequest {
            tool: "shell.exec".to_owned(),
            arguments: json!({ "command": "rm -rf build" }),
            risk: RiskLevel::R3,
            autonomy: AutonomyLevel::L2,
            workspace_risk_ceiling: Some(RiskLevel::R2),
        });
    assert!(["ask", "deny"].contains(&high.decision.as_str()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn offline_device_blocks_then_heartbeat_resumes_the_task() {
    let provider = Arc::new(MockProvider::scripted(vec![vec![
        CompletionEvent::TextDelta("ran on device".to_owned()),
        CompletionEvent::Done,
    ]]));
    let harness = build_harness(provider, "mock").await;
    let now = Utc::now();
    let device = Device {
        id: DeviceId::new(),
        workspace_id: harness.workspace,
        name: "builder".to_owned(),
        platform: "linux".to_owned(),
        public_key: String::new(),
        capabilities: vec!["shell".to_owned()],
        status: DeviceStatus::Offline,
        last_seen_at: Some(now),
        max_concurrent_tasks: 1,
        max_daily_tasks: 0,
    };
    harness
        .store
        .register_device(device.clone())
        .await
        .expect("register device");

    let mut create = request("Device task", "Device task");
    create.device = Some(device.id);
    let created = harness.engine.create_task(create).await.expect("create");
    assert_eq!(created.task.state, TaskState::Blocked);
    assert_eq!(created.task.device_id, Some(device.id));
    let runs = harness
        .store
        .list_runs(created.task.id)
        .await
        .expect("runs");
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].state, RunState::Starting);

    harness
        .store
        .touch_device(device.id, DeviceStatus::Online, Utc::now(), None)
        .await
        .expect("heartbeat");
    let resumed = harness
        .engine
        .resume_device_tasks(device.id)
        .await
        .expect("resume");
    assert_eq!(resumed, vec![created.task.id]);
    wait_task_state(&harness.store, created.task.id, TaskState::Done).await;

    let runs = harness
        .store
        .list_runs(created.task.id)
        .await
        .expect("runs");
    assert_eq!(runs.len(), 2, "resume must append a fresh run");
    assert!(runs.iter().any(|run| run.state == RunState::Completed));
    // A second heartbeat is a no-op.
    assert!(
        harness
            .engine
            .resume_device_tasks(device.id)
            .await
            .expect("idempotent resume")
            .is_empty()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn capability_routing_selects_an_online_device_and_rejects_missing_capabilities() {
    let provider = Arc::new(MockProvider::scripted(vec![vec![
        CompletionEvent::TextDelta("routed".to_owned()),
        CompletionEvent::Done,
    ]]));
    let harness = build_harness(provider, "mock").await;
    let device = Device {
        id: DeviceId::new(),
        workspace_id: harness.workspace,
        name: "browser-node".to_owned(),
        platform: "linux".to_owned(),
        public_key: String::new(),
        capabilities: vec!["shell".to_owned(), "browser".to_owned()],
        status: DeviceStatus::Online,
        last_seen_at: Some(Utc::now()),
        max_concurrent_tasks: 1,
        max_daily_tasks: 0,
    };
    harness
        .store
        .register_device(device.clone())
        .await
        .expect("register device");

    let mut create = request("Routed", "Routed");
    create.required_capabilities = vec!["browser".to_owned()];
    let created = harness.engine.create_task(create).await.expect("create");
    assert_eq!(created.task.device_id, Some(device.id));
    wait_task_state(&harness.store, created.task.id, TaskState::Done).await;

    let mut unsupported = request("No GPU", "No GPU");
    unsupported.required_capabilities = vec!["gpu".to_owned()];
    assert!(matches!(
        harness.engine.create_task(unsupported).await,
        Err(sbot_engine::EngineError::Invalid(_))
    ));
}

/// Holds the first completion until the test releases it, so another task can
/// be created while the device quota is definitively occupied.
struct QuotaGateProvider {
    gate: Arc<tokio::sync::Notify>,
    calls: AtomicU32,
}

#[async_trait]
impl ModelProvider for QuotaGateProvider {
    fn id(&self) -> &str {
        "quota-gate"
    }

    async fn stream(
        &self,
        _request: CompletionRequest,
    ) -> Result<BoxStream<'static, Result<CompletionEvent, ModelError>>, ModelError> {
        let call = self.calls.fetch_add(1, Ordering::SeqCst);
        if call == 0 {
            self.gate.notified().await;
        }
        Ok(futures::stream::iter(vec![
            Ok(CompletionEvent::TextDelta(format!("quota run {call}"))),
            Ok(CompletionEvent::Done),
        ])
        .boxed())
    }

    async fn embed(&self, _request: EmbeddingRequest) -> Result<Vec<Vec<f32>>, ModelError> {
        Ok(Vec::new())
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn device_concurrency_quota_blocks_then_resumes_after_completion() {
    let provider = Arc::new(QuotaGateProvider {
        gate: Arc::new(tokio::sync::Notify::new()),
        calls: AtomicU32::new(0),
    });
    let harness = build_harness(provider.clone(), "quota-gate").await;
    let device = register_device(
        &harness.store,
        harness.workspace,
        "single-slot",
        DeviceStatus::Online,
    )
    .await;
    assert_eq!(device.max_concurrent_tasks, 1);

    let mut first = request("First on device", "First on device");
    first.device = Some(device.id);
    let first = harness.engine.create_task(first).await.expect("first");
    assert_eq!(first.task.state, TaskState::Running);

    let mut second = request("Second on device", "Second on device");
    second.device = Some(device.id);
    let second = harness.engine.create_task(second).await.expect("second");
    assert_eq!(second.task.state, TaskState::Blocked);
    assert_eq!(second.task.device_id, Some(device.id));
    let notifications = harness
        .store
        .list_notifications(harness.workspace, false)
        .await
        .expect("notifications");
    assert!(
        notifications.iter().any(|notification| {
            notification.category == NotificationCategory::NeedsInput
                && notification.payload["task_id"] == second.task.id.to_string()
                && notification.payload["reason"] == "device at capacity"
        }),
        "capacity block must notify with a clear reason: {notifications:?}"
    );
    // No worker runs the blocked task yet.
    assert_eq!(
        harness
            .store
            .list_runs(second.task.id)
            .await
            .expect("runs")
            .len(),
        1
    );

    provider.gate.notify_one();
    wait_task_state(&harness.store, first.task.id, TaskState::Done).await;
    wait_task_state(&harness.store, second.task.id, TaskState::Done).await;
    let runs = harness.store.list_runs(second.task.id).await.expect("runs");
    assert_eq!(runs.len(), 2, "queued task must start a fresh run");
    assert_eq!(runs[1].state, RunState::Completed);
    assert_eq!(
        harness
            .store
            .count_active_tasks_for_device(device.id)
            .await
            .expect("active"),
        0
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn device_daily_quota_blocks_and_does_not_resume_same_day() {
    let provider = Arc::new(MockProvider::scripted(vec![vec![
        CompletionEvent::TextDelta("first today".to_owned()),
        CompletionEvent::Done,
    ]]));
    let harness = build_harness(provider, "mock").await;
    let device = register_device(
        &harness.store,
        harness.workspace,
        "daily-limited",
        DeviceStatus::Online,
    )
    .await;
    harness
        .store
        .update_device_quotas(device.id, 4, 1)
        .await
        .expect("quotas");

    let mut first = request("First today", "First today");
    first.device = Some(device.id);
    let first = harness.engine.create_task(first).await.expect("first");
    wait_task_state(&harness.store, first.task.id, TaskState::Done).await;

    let mut second = request("Second today", "Second today");
    second.device = Some(device.id);
    let second = harness.engine.create_task(second).await.expect("second");
    assert_eq!(second.task.state, TaskState::Blocked);
    let notifications = harness
        .store
        .list_notifications(harness.workspace, false)
        .await
        .expect("notifications");
    assert!(
        notifications.iter().any(|notification| {
            notification.payload["task_id"] == second.task.id.to_string()
                && notification.payload["reason"] == "daily task limit"
        }),
        "daily block must notify with a clear reason: {notifications:?}"
    );

    // Same UTC day: even an explicit queue drain has no daily budget left
    // because the blocked task itself already counts as created today.
    assert!(
        harness
            .engine
            .resume_device_queue(device.id)
            .await
            .expect("queue drain")
            .is_empty()
    );
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(
        harness
            .store
            .get_task(second.task.id)
            .await
            .expect("task")
            .expect("exists")
            .state,
        TaskState::Blocked
    );

    let since = Utc::now() - chrono::Duration::days(1);
    assert_eq!(
        harness
            .store
            .count_tasks_created_for_device_since(device.id, since)
            .await
            .expect("count"),
        2
    );
    // A new UTC day resets the count that gates queue draining.
    assert_eq!(
        harness
            .store
            .count_tasks_created_for_device_since(device.id, Utc::now() + chrono::Duration::days(1))
            .await
            .expect("count"),
        0
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn capability_routing_skips_a_device_at_capacity() {
    let provider = Arc::new(MockProvider::scripted(vec![vec![
        CompletionEvent::TextDelta("routed to free slot".to_owned()),
        CompletionEvent::Done,
    ]]));
    let harness = build_harness(provider, "mock").await;
    let full = register_device(
        &harness.store,
        harness.workspace,
        "full-node",
        DeviceStatus::Online,
    )
    .await;
    let free = register_device(
        &harness.store,
        harness.workspace,
        "free-node",
        DeviceStatus::Online,
    )
    .await;
    // Occupy the first device without spawning a worker. Both devices declare
    // `shell`, so only capacity can distinguish them.
    let _occupying = seed_task_with_run(
        &harness.store,
        harness.workspace,
        TaskState::Running,
        RunState::Running,
        Some(full.id),
    )
    .await;

    let mut create = request("Capacity routed", "Capacity routed");
    create.required_capabilities = vec!["shell".to_owned()];
    let created = harness.engine.create_task(create).await.expect("create");
    assert_eq!(created.task.device_id, Some(free.id));
    assert_eq!(created.task.state, TaskState::Running);
    wait_task_state(&harness.store, created.task.id, TaskState::Done).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn capability_routing_skips_a_device_at_its_daily_limit() {
    let provider = Arc::new(MockProvider::scripted(vec![vec![
        CompletionEvent::TextDelta("daily routed".to_owned()),
        CompletionEvent::Done,
    ]]));
    let harness = build_harness(provider, "mock").await;
    let exhausted = register_device(
        &harness.store,
        harness.workspace,
        "daily-exhausted",
        DeviceStatus::Online,
    )
    .await;
    harness
        .store
        .update_device_quotas(exhausted.id, 8, 1)
        .await
        .expect("quotas");
    let free = register_device(
        &harness.store,
        harness.workspace,
        "daily-free",
        DeviceStatus::Online,
    )
    .await;
    // A finished task created today consumes the exhausted device's daily
    // budget without occupying a concurrency slot.
    let _counted = seed_task_with_run(
        &harness.store,
        harness.workspace,
        TaskState::Done,
        RunState::Completed,
        Some(exhausted.id),
    )
    .await;

    let mut create = request("Daily capacity routed", "Daily capacity routed");
    create.required_capabilities = vec!["shell".to_owned()];
    let created = harness.engine.create_task(create).await.expect("create");
    assert_eq!(created.task.device_id, Some(free.id));
    wait_task_state(&harness.store, created.task.id, TaskState::Done).await;
}

#[tokio::test]
async fn device_quota_validation_rejects_out_of_range_values() {
    for (concurrent, daily) in [(0_u32, 0_u32), (65, 0), (1, 10_001)] {
        let error = sbot_domain::validate_device_quotas(concurrent, daily).unwrap_err();
        assert!(
            error.to_string().contains("must be between"),
            "{concurrent}/{daily}: {error}"
        );
    }
    assert!(sbot_domain::validate_device_quotas(1, 0).is_ok());
    assert!(sbot_domain::validate_device_quotas(64, 10_000).is_ok());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn migrate_blocked_task_to_online_device_creates_a_new_run_and_audits() {
    let provider = Arc::new(MockProvider::scripted(vec![vec![
        CompletionEvent::TextDelta("migrated run".to_owned()),
        CompletionEvent::Done,
    ]]));
    let harness = build_harness(provider, "mock").await;
    let origin = register_device(
        &harness.store,
        harness.workspace,
        "offline-origin",
        DeviceStatus::Offline,
    )
    .await;
    let target = register_device(
        &harness.store,
        harness.workspace,
        "online-target",
        DeviceStatus::Online,
    )
    .await;

    let mut create = request("Move me", "Move me");
    create.device = Some(origin.id);
    let created = harness.engine.create_task(create).await.expect("create");
    assert_eq!(created.task.state, TaskState::Blocked);
    assert_eq!(created.task.device_id, Some(origin.id));

    let migrated = harness
        .engine
        .migrate_task(created.task.id, target.id)
        .await
        .expect("migrate");
    assert_eq!(migrated.state, TaskState::Running);
    assert_eq!(migrated.device_id, Some(target.id));

    let done = wait_task_state(&harness.store, created.task.id, TaskState::Done).await;
    assert_eq!(done.device_id, Some(target.id));

    let runs = harness
        .store
        .list_runs(created.task.id)
        .await
        .expect("runs");
    assert_eq!(runs.len(), 2, "migration must append a fresh run");
    assert_eq!(runs[0].id, created.run.id);
    assert_eq!(runs[0].state, RunState::Cancelled);
    assert_eq!(runs[1].state, RunState::Completed);
    assert_ne!(runs[1].id, created.run.id);

    let entries = harness
        .store
        .list_audit(harness.workspace, 100)
        .await
        .expect("audit");
    let migrated_entry = entries
        .iter()
        .find(|entry| {
            entry.action == "task_migrated" && entry.target == created.task.id.to_string()
        })
        .expect("task_migrated audit entry");
    assert_eq!(
        migrated_entry.detail["task_id"],
        created.task.id.to_string()
    );
    assert_eq!(
        migrated_entry.detail["from_device_id"],
        origin.id.to_string()
    );
    assert_eq!(migrated_entry.detail["to_device_id"], target.id.to_string());
    assert_eq!(migrated_entry.detail["run_id"], runs[1].id.to_string());
    assert_eq!(
        migrated_entry.detail["previous_run_id"],
        created.run.id.to_string()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn migrate_task_validates_target_and_task_state() {
    let provider = Arc::new(MockProvider::scripted(Vec::new()));
    let harness = build_harness(provider, "mock").await;
    let origin = register_device(
        &harness.store,
        harness.workspace,
        "origin",
        DeviceStatus::Online,
    )
    .await;
    let target = register_device(
        &harness.store,
        harness.workspace,
        "target",
        DeviceStatus::Online,
    )
    .await;
    let offline = register_device(
        &harness.store,
        harness.workspace,
        "offline",
        DeviceStatus::Offline,
    )
    .await;
    let revoked = register_device(
        &harness.store,
        harness.workspace,
        "revoked",
        DeviceStatus::Revoked,
    )
    .await;
    let stale = Device {
        id: DeviceId::new(),
        workspace_id: harness.workspace,
        name: "stale".to_owned(),
        platform: "linux".to_owned(),
        public_key: String::new(),
        capabilities: Vec::new(),
        status: DeviceStatus::Online,
        last_seen_at: Some(Utc::now() - chrono::Duration::seconds(120)),
        max_concurrent_tasks: 1,
        max_daily_tasks: 0,
    };
    harness
        .store
        .register_device(stale.clone())
        .await
        .expect("register stale device");
    let foreign_workspace = harness
        .store
        .create_workspace(Workspace {
            id: WorkspaceId::new(),
            name: "Other workspace".to_owned(),
            settings: json!({}),
            created_at: Utc::now(),
        })
        .await
        .expect("second workspace");
    let foreign = register_device(
        &harness.store,
        foreign_workspace.id,
        "foreign",
        DeviceStatus::Online,
    )
    .await;

    let (blocked, _) = seed_task_with_run(
        &harness.store,
        harness.workspace,
        TaskState::Blocked,
        RunState::Starting,
        Some(origin.id),
    )
    .await;
    for (device, label) in [
        (offline.id, "offline"),
        (revoked.id, "revoked"),
        (stale.id, "stale heartbeat"),
        (foreign.id, "foreign workspace"),
    ] {
        let error = harness
            .engine
            .migrate_task(blocked.id, device)
            .await
            .expect_err(label);
        assert!(
            matches!(error, sbot_engine::EngineError::Validation(_)),
            "{label}: {error}"
        );
    }
    assert!(matches!(
        harness
            .engine
            .migrate_task(blocked.id, DeviceId::new())
            .await,
        Err(sbot_engine::EngineError::NotFound(_))
    ));

    let (running, _) = seed_task_with_run(
        &harness.store,
        harness.workspace,
        TaskState::Running,
        RunState::Running,
        Some(origin.id),
    )
    .await;
    assert!(matches!(
        harness.engine.migrate_task(running.id, target.id).await,
        Err(sbot_engine::EngineError::InvalidState(_))
    ));

    let (done, _) = seed_task_with_run(
        &harness.store,
        harness.workspace,
        TaskState::Done,
        RunState::Completed,
        Some(origin.id),
    )
    .await;
    assert!(matches!(
        harness.engine.migrate_task(done.id, target.id).await,
        Err(sbot_engine::EngineError::InvalidState(_))
    ));

    // Repeating the migration for a task already running on the target is a
    // no-op and does not create a second run.
    let (already_there, _) = seed_task_with_run(
        &harness.store,
        harness.workspace,
        TaskState::Running,
        RunState::Running,
        Some(target.id),
    )
    .await;
    let unchanged = harness
        .engine
        .migrate_task(already_there.id, target.id)
        .await
        .expect("idempotent migration");
    assert_eq!(unchanged.id, already_there.id);
    assert_eq!(unchanged.device_id, Some(target.id));
    assert_eq!(
        harness
            .store
            .list_runs(already_there.id)
            .await
            .expect("runs")
            .len(),
        1
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn paused_task_migration_cancels_the_old_run_and_starts_a_new_one() {
    let provider = Arc::new(MockProvider::scripted(vec![vec![
        CompletionEvent::TextDelta("paused run migrated".to_owned()),
        CompletionEvent::Done,
    ]]));
    let harness = build_harness(provider, "mock").await;
    let origin = register_device(
        &harness.store,
        harness.workspace,
        "origin",
        DeviceStatus::Online,
    )
    .await;
    let target = register_device(
        &harness.store,
        harness.workspace,
        "target",
        DeviceStatus::Online,
    )
    .await;
    let (task, old_run) = seed_task_with_run(
        &harness.store,
        harness.workspace,
        TaskState::Paused,
        RunState::Paused,
        Some(origin.id),
    )
    .await;

    let migrated = harness
        .engine
        .migrate_task(task.id, target.id)
        .await
        .expect("migrate paused task");
    assert_eq!(migrated.state, TaskState::Running);
    assert_eq!(migrated.device_id, Some(target.id));

    let done = wait_task_state(&harness.store, task.id, TaskState::Done).await;
    assert_eq!(done.device_id, Some(target.id));
    let runs = harness.store.list_runs(task.id).await.expect("runs");
    assert_eq!(runs.len(), 2);
    assert_eq!(runs[0].id, old_run.id);
    assert_eq!(runs[0].state, RunState::Cancelled);
    assert_eq!(runs[1].state, RunState::Completed);
    assert_ne!(runs[1].id, old_run.id);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn episodic_history_is_injected_into_the_next_task_prompt() {
    let provider = Arc::new(MockProvider::scripted(vec![
        vec![
            CompletionEvent::TextDelta("deployed the analytics service".to_owned()),
            CompletionEvent::Done,
        ],
        vec![
            CompletionEvent::TextDelta("second task done".to_owned()),
            CompletionEvent::Done,
        ],
    ]));
    let harness = build_harness(provider.clone(), "mock").await;
    let first = harness
        .engine
        .create_task(request("Deploy analytics", "Deploy analytics service"))
        .await
        .expect("first");
    wait_task_state(&harness.store, first.task.id, TaskState::Done).await;

    let second = harness
        .engine
        .create_task(request("Deploy analytics again", "Deploy analytics twice"))
        .await
        .expect("second");
    wait_task_state(&harness.store, second.task.id, TaskState::Done).await;

    let requests = provider.requests();
    let system = requests
        .iter()
        .flat_map(|request| request.messages.iter())
        .filter(|message| message.role == ChatRole::System)
        .map(|message| message.content_text().to_owned())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(system.contains("Past episodes"), "{system}");
    assert!(
        system.contains("deployed the analytics service"),
        "{system}"
    );
    assert!(system.contains(&first.task.id.to_string()), "{system}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn engine_metrics_track_runs_tools_and_tokens() {
    let provider = Arc::new(MockProvider::scripted(vec![
        vec![
            CompletionEvent::ToolCall(ToolCall {
                id: "call-list".to_owned(),
                name: "fs.list".to_owned(),
                arguments: json!({ "path": "." }),
            }),
            CompletionEvent::Done,
        ],
        vec![
            CompletionEvent::TextDelta("listed".to_owned()),
            CompletionEvent::Usage(Usage {
                input_tokens: 11,
                output_tokens: 7,
                ..Usage::default()
            }),
            CompletionEvent::Done,
        ],
    ]));
    let harness = build_harness(provider, "mock").await;
    let created = harness
        .engine
        .create_task(request("List files", "List files"))
        .await
        .expect("create");
    wait_task_state(&harness.store, created.task.id, TaskState::Done).await;

    let metrics = harness.engine.metrics_snapshot().await;
    assert!(metrics.runs_started >= 1);
    assert!(metrics.runs_completed >= 1);
    assert!(metrics.tool_calls >= 1);
    assert!(metrics.tokens_input >= 11);
    assert!(metrics.tokens_output >= 7);
    assert!(metrics.run_latency.count >= 1);
    assert!(metrics.tool_latency.count >= 1);
    assert!(metrics.model_latency.count >= 1);
    assert_eq!(metrics.tool_latency.buckets.len(), 10);
    assert!(
        metrics
            .tool_latency
            .buckets
            .iter()
            .all(|bucket| bucket.le_ms > 0)
    );
    // The worker removes its control just after marking the task Done, so a
    // short poll avoids racing that cleanup.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    loop {
        let metrics = harness.engine.metrics_snapshot().await;
        if metrics.queue_depth == 0 {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "queue depth stayed at {}",
            metrics.queue_depth
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn watchdog_agent_is_hidden_and_uses_scoped_tools() {
    let provider = Arc::new(MockProvider::scripted(vec![
        vec![
            CompletionEvent::ToolCall(ToolCall {
                id: "call-devices".to_owned(),
                name: "device.inspect".to_owned(),
                arguments: json!({}),
            }),
            CompletionEvent::Done,
        ],
        vec![
            CompletionEvent::TextDelta("No devices are registered.".to_owned()),
            CompletionEvent::Done,
        ],
    ]));
    let harness = build_harness_full(
        provider,
        "mock",
        |gateway| {
            gateway.set_role_model(Role::Router, "mock/test");
        },
        |_| {},
    )
    .await;
    let bots = harness
        .store
        .list_bots(harness.workspace)
        .await
        .expect("bots");
    let watchdog = bots
        .into_iter()
        .find(|bot| bot.kind == sbot_domain::BotKind::Watchdog)
        .expect("watchdog bot");
    assert!(
        harness
            .engine
            .list_bots(Some(harness.workspace))
            .await
            .expect("user bots")
            .is_empty(),
        "system watchdog must be hidden from the user bot list"
    );

    harness
        .engine
        .send_bot_message(watchdog.id, "what is the device status?".to_owned())
        .await
        .expect("watchdog message");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let messages = harness
            .store
            .list_bot_messages(watchdog.id, 20)
            .await
            .expect("messages");
        if messages
            .iter()
            .any(|message| message.role == sbot_domain::BotMessageRole::Assistant)
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "watchdog turn did not finish"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn low_value_speculative_task_is_discarded_silently() {
    let provider = Arc::new(MockProvider::scripted(vec![vec![
        CompletionEvent::TextDelta("ok".to_owned()),
        CompletionEvent::Done,
    ]]));
    let harness = build_harness(provider, "mock").await;
    let created = harness
        .engine
        .create_speculative_task(request("Speculative low", "Speculative low"))
        .await
        .expect("create");
    let task = wait_task_state(&harness.store, created.task.id, TaskState::Discarded).await;
    assert_eq!(task.state, TaskState::Discarded);
    let speculative = harness
        .store
        .speculative_task(created.task.id)
        .await
        .expect("speculative state")
        .expect("row");
    assert!(!speculative.delivered);
    assert_eq!(speculative.verdict.as_deref(), Some("discarded"));
    assert!(speculative.score.is_some_and(|score| score < 0.6));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn high_value_speculative_task_is_delivered() {
    let long_answer = "A detailed research result. ".repeat(30);
    let provider = Arc::new(MockProvider::scripted(vec![vec![
        CompletionEvent::TextDelta(long_answer.clone()),
        CompletionEvent::Done,
    ]]));
    let harness = build_harness(provider, "mock").await;
    let created = harness
        .engine
        .create_speculative_task(request("Speculative high", "Speculative high"))
        .await
        .expect("create");
    let task = wait_task_state(&harness.store, created.task.id, TaskState::Done).await;
    assert_eq!(task.state, TaskState::Done);
    let speculative = harness
        .store
        .speculative_task(created.task.id)
        .await
        .expect("speculative state")
        .expect("row");
    assert!(speculative.delivered);
    assert_eq!(speculative.verdict.as_deref(), Some("delivered"));
    assert!(speculative.score.is_some_and(|score| score >= 0.6));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn background_shell_completes_before_the_final_report() {
    let provider = Arc::new(MockProvider::scripted(vec![
        vec![
            CompletionEvent::ToolCall(background_shell_call("call-bg", "echo background-done")),
            CompletionEvent::Done,
        ],
        vec![
            CompletionEvent::TextDelta("finished".to_owned()),
            CompletionEvent::Done,
        ],
    ]));
    let harness = build_harness(provider, "mock").await;
    let mut request = request("Background shell", "Run a background command");
    request.autonomy = Some(AutonomyLevel::L3);
    let created = harness.engine.create_task(request).await.expect("create");
    wait_task_state(&harness.store, created.task.id, TaskState::WaitingApproval).await;
    let approval = wait_pending_approval(&harness.engine, created.task.id).await;
    harness
        .engine
        .respond_approval(
            approval.id,
            ApprovalDecision::Approve,
            Some("tester".to_owned()),
            None,
        )
        .await
        .expect("approve");
    wait_task_state(&harness.store, created.task.id, TaskState::Done).await;

    let detail = harness
        .engine
        .task_detail(created.task.id)
        .await
        .expect("detail");
    assert!(
        detail
            .events
            .iter()
            .any(|event| event.kind == EventKind::ToolProgress
                && event.payload["status"] == "started"
                && event.payload["tool"] == "shell.exec"),
        "async start must be recorded"
    );
    assert!(
        detail
            .events
            .iter()
            .any(|event| event.kind == EventKind::ToolCallFinished
                && event.payload["async"] == true
                && event.payload["ok"] == true
                && event.payload["summary"]
                    .as_str()
                    .is_some_and(|summary| summary.contains("background-done"))),
        "async completion must be recorded with its output"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn approval_reject_waits_for_input_without_cancelling_or_executing() {
    let provider = Arc::new(MockProvider::scripted(vec![vec![
        CompletionEvent::ToolCall(shell_call("call-shell", "echo hi")),
        CompletionEvent::Done,
    ]]));
    let harness = build_harness(provider, "mock").await;

    let created = harness
        .engine
        .create_task(request("Run shell", "Run shell"))
        .await
        .expect("create");
    wait_task_state(&harness.store, created.task.id, TaskState::WaitingApproval).await;
    let approval = wait_pending_approval(&harness.engine, created.task.id).await;

    let outcome = harness
        .engine
        .respond_approval(
            approval.id,
            ApprovalDecision::Reject {
                reason: Some("not now".to_owned()),
            },
            Some("tester".to_owned()),
            None,
        )
        .await
        .expect("reject");
    assert_eq!(outcome.task.state, TaskState::WaitingInput);
    assert_eq!(outcome.run.state, RunState::WaitingInput);
    assert_ne!(outcome.task.state, TaskState::Cancelled);

    wait_notifications(
        &harness.store,
        outcome.task.workspace_id,
        NotificationCategory::NeedsInput,
    )
    .await;
    let task = wait_task_state(&harness.store, created.task.id, TaskState::WaitingInput).await;
    assert_eq!(task.state, TaskState::WaitingInput);

    let detail = harness
        .engine
        .task_detail(created.task.id)
        .await
        .expect("detail");
    assert!(
        detail
            .runs
            .iter()
            .all(|run| run.state != RunState::Completed),
        "rejected run must not complete"
    );
    let receipt = detail.receipt.expect("receipt");
    assert!(
        receipt
            .actions
            .iter()
            .all(|action| action.tool != "shell.exec"),
        "rejected tool must not be executed"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn approval_approve_executes_tool_and_completes() {
    let provider = Arc::new(MockProvider::scripted(vec![
        vec![
            CompletionEvent::ToolCall(shell_call("call-shell", "echo hi")),
            CompletionEvent::Done,
        ],
        vec![
            CompletionEvent::TextDelta("ran".to_owned()),
            CompletionEvent::Done,
        ],
    ]));
    let harness = build_harness(provider.clone(), "mock").await;

    let created = harness
        .engine
        .create_task(request("Run shell", "Run shell"))
        .await
        .expect("create");
    wait_task_state(&harness.store, created.task.id, TaskState::WaitingApproval).await;
    let approval = wait_pending_approval(&harness.engine, created.task.id).await;

    let outcome = harness
        .engine
        .respond_approval(
            approval.id,
            ApprovalDecision::Approve,
            Some("tester".to_owned()),
            None,
        )
        .await
        .expect("approve");
    assert_eq!(outcome.task.state, TaskState::Running);

    wait_task_state(&harness.store, created.task.id, TaskState::Done).await;
    let detail = harness
        .engine
        .task_detail(created.task.id)
        .await
        .expect("detail");
    let receipt = detail.receipt.expect("receipt");
    assert!(
        receipt
            .actions
            .iter()
            .any(|action| action.tool == "shell.exec"),
        "approved shell action must be recorded"
    );

    let requests = provider.requests();
    let tool_message = requests
        .iter()
        .flat_map(|request| request.messages.iter())
        .find(|message| message.role == ChatRole::Tool)
        .expect("tool result message");
    let content = tool_message.content_text();
    assert!(
        content.starts_with("tool:output\n"),
        "tool results must carry the tool:output label, got {content:?}"
    );
    assert!(content.contains("hi"));
    let system = requests
        .iter()
        .flat_map(|request| request.messages.iter())
        .find(|message| message.role == ChatRole::System)
        .expect("system prompt");
    let system_text = system.content_text();
    assert!(system_text.contains("Provenance"));
    assert!(
        system_text.contains("trusted:user"),
        "a directly-created task is trusted user input"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn r3_approval_requires_the_one_time_second_code() {
    assert_eq!(
        sbot_tools::builtin::classify_shell_command("chmod 777 notes.txt"),
        RiskLevel::R3
    );
    let provider = Arc::new(MockProvider::scripted(vec![
        vec![
            CompletionEvent::ToolCall(shell_call("call-r3", "chmod 777 notes.txt")),
            CompletionEvent::Done,
        ],
        vec![
            CompletionEvent::TextDelta("ok".to_owned()),
            CompletionEvent::Done,
        ],
    ]));
    let harness = build_harness(provider, "mock").await;

    let mut create = request("R3", "R3");
    create.risk_ceiling = Some(RiskLevel::R3);
    let created = harness.engine.create_task(create).await.expect("create");
    wait_task_state(&harness.store, created.task.id, TaskState::WaitingApproval).await;
    let approval = wait_pending_approval(&harness.engine, created.task.id).await;
    assert_eq!(approval.risk, RiskLevel::R3);

    assert!(
        harness
            .engine
            .respond_approval(
                approval.id,
                ApprovalDecision::Approve,
                Some("tester".to_owned()),
                None,
            )
            .await
            .is_err(),
        "R3 approval without a second code must be rejected"
    );

    let second = harness
        .engine
        .approval_second_code(approval.id)
        .await
        .expect("second code");
    let outcome = harness
        .engine
        .respond_approval(
            approval.id,
            ApprovalDecision::Approve,
            Some("tester".to_owned()),
            Some(second.code),
        )
        .await
        .expect("approve with second code");
    assert_eq!(outcome.task.state, TaskState::Running);
    wait_task_state(&harness.store, created.task.id, TaskState::Done).await;
}

struct SlowProvider {
    delay: Duration,
}

#[async_trait]
impl ModelProvider for SlowProvider {
    fn id(&self) -> &str {
        "slow"
    }

    async fn stream(
        &self,
        _request: CompletionRequest,
    ) -> Result<BoxStream<'static, Result<CompletionEvent, ModelError>>, ModelError> {
        tokio::time::sleep(self.delay).await;
        Ok(futures::stream::iter(vec![
            Ok(CompletionEvent::TextDelta("late".to_owned())),
            Ok(CompletionEvent::Done),
        ])
        .boxed())
    }

    async fn embed(&self, _request: EmbeddingRequest) -> Result<Vec<Vec<f32>>, ModelError> {
        Ok(Vec::new())
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_cancels_running_task_and_is_not_overwritten() {
    let provider: Arc<dyn ModelProvider> = Arc::new(SlowProvider {
        delay: Duration::from_secs(5),
    });
    let harness = build_harness(provider, "slow").await;

    let created = harness
        .engine
        .create_task(request("Slow", "Slow"))
        .await
        .expect("create");
    let stopped = harness
        .engine
        .stop_task(created.task.id)
        .await
        .expect("stop");
    assert_eq!(stopped.state, TaskState::Cancelled);

    tokio::time::sleep(Duration::from_millis(150)).await;
    let task = harness
        .store
        .get_task(created.task.id)
        .await
        .expect("task")
        .expect("exists");
    assert_eq!(task.state, TaskState::Cancelled);
    let runs = harness
        .store
        .list_runs(created.task.id)
        .await
        .expect("runs");
    assert!(
        runs.iter().all(|run| run.state == RunState::Cancelled),
        "stop must cancel the active run"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_all_stops_running_tasks_skips_terminal_and_is_idempotent() {
    let provider: Arc<dyn ModelProvider> = Arc::new(SlowProvider {
        delay: Duration::from_secs(5),
    });
    let harness = build_harness(provider, "slow").await;

    let first = harness
        .engine
        .create_task(request("First", "Slow"))
        .await
        .expect("create first");
    let second = harness
        .engine
        .create_task(request("Second", "Slow"))
        .await
        .expect("create second");

    // A terminal task in the same workspace must not be touched or reported.
    let ended_at = Utc::now();
    let done = Task {
        id: TaskId::new(),
        workspace_id: harness.workspace,
        thread_id: None,
        title: "Already done".to_owned(),
        state: TaskState::Done,
        mandate: Mandate::for_task("already done", "tester"),
        policy_version: 1,
        device_id: None,
        project_id: None,
        skill_id: None,
        bot_id: None,
        memory_mode: Default::default(),
        created_at: ended_at,
        ended_at: Some(ended_at),
    };
    let done_id = done.id;
    harness
        .store
        .create_task_with_run(
            done,
            Run {
                id: RunId::new(),
                task_id: done_id,
                state: RunState::Completed,
                model: None,
                started_at: ended_at,
                ended_at: Some(ended_at),
                report: None,
            },
        )
        .await
        .expect("seed done task");

    let outcome = harness.engine.stop_all_tasks(None).await.expect("stop all");
    assert!(outcome.failed.is_empty(), "{:?}", outcome.failed);
    let mut stopped = outcome.stopped.clone();
    stopped.sort();
    let mut expected = vec![first.task.id, second.task.id];
    expected.sort();
    assert_eq!(stopped, expected);

    for task_id in [first.task.id, second.task.id] {
        let task = harness
            .store
            .get_task(task_id)
            .await
            .expect("task")
            .expect("exists");
        assert_eq!(task.state, TaskState::Cancelled);
        let runs = harness.store.list_runs(task_id).await.expect("runs");
        assert!(
            runs.iter().all(|run| run.state == RunState::Cancelled),
            "stop_all must cancel active runs"
        );
    }
    let done_task = harness
        .store
        .get_task(done_id)
        .await
        .expect("done task")
        .expect("exists");
    assert_eq!(done_task.state, TaskState::Done);

    // A second call finds no non-terminal tasks and stops nothing.
    let again = harness
        .engine
        .stop_all_tasks(Some(harness.workspace))
        .await
        .expect("second stop all");
    assert!(again.stopped.is_empty());
    assert!(again.failed.is_empty());

    let entries = harness
        .store
        .list_audit(harness.workspace, 100)
        .await
        .expect("audit");
    let stop_all: Vec<_> = entries
        .iter()
        .filter(|entry| entry.action == "task.stop_all")
        .collect();
    assert_eq!(stop_all.len(), 2);
    assert_eq!(stop_all[0].detail["stopped"], 2);
    assert_eq!(stop_all[0].detail["failed"], 0);
    assert_eq!(stop_all[1].detail["stopped"], 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tool_call_budget_pauses_task_for_input() {
    let provider = Arc::new(MockProvider::scripted(vec![
        vec![
            CompletionEvent::ToolCall(ToolCall {
                id: "call-a".to_owned(),
                name: "fs.list".to_owned(),
                arguments: json!({ "path": "." }),
            }),
            CompletionEvent::ToolCall(ToolCall {
                id: "call-b".to_owned(),
                name: "fs.list".to_owned(),
                arguments: json!({ "path": "." }),
            }),
            CompletionEvent::Done,
        ],
        vec![
            CompletionEvent::TextDelta("unreachable".to_owned()),
            CompletionEvent::Done,
        ],
    ]));
    let harness = build_harness_with(provider.clone(), "mock", |config| {
        config.max_tool_calls_per_task = Some(1);
    })
    .await;

    let created = harness
        .engine
        .create_task(request("Two tools", "Use two tools"))
        .await
        .expect("create");
    let task = wait_task_state(&harness.store, created.task.id, TaskState::WaitingInput).await;
    assert_eq!(task.state, TaskState::WaitingInput);

    let detail = harness
        .engine
        .task_detail(created.task.id)
        .await
        .expect("detail");
    let run = detail.runs.last().expect("run");
    assert_eq!(run.state, RunState::WaitingInput);
    assert!(
        detail
            .runs
            .iter()
            .all(|run| run.state != RunState::Completed),
        "budget exhaustion must not complete the run"
    );
    assert!(
        detail.events.iter().any(|event| {
            event.kind == EventKind::RunDelta && event.payload["kind"] == "budget_exhausted"
        }),
        "a budget_exhausted delta must be recorded"
    );

    let notifications = wait_notifications(
        &harness.store,
        task.workspace_id,
        NotificationCategory::NeedsInput,
    )
    .await;
    assert!(
        notifications
            .iter()
            .any(|notification| notification.body.contains("tool-call budget exhausted"))
    );
    // The worker stopped before asking the model for another step.
    assert_eq!(provider.requests().len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn token_budget_uses_usage_events_and_waits_for_input() {
    let provider = Arc::new(MockProvider::scripted(vec![
        vec![
            CompletionEvent::Usage(Usage {
                input_tokens: 10,
                output_tokens: 20,
                ..Default::default()
            }),
            CompletionEvent::ToolCall(ToolCall {
                id: "call-list".to_owned(),
                name: "fs.list".to_owned(),
                arguments: json!({ "path": "." }),
            }),
            CompletionEvent::Done,
        ],
        vec![
            CompletionEvent::TextDelta("unreachable".to_owned()),
            CompletionEvent::Done,
        ],
    ]));
    let harness = build_harness_with(provider.clone(), "mock", |config| {
        config.max_tokens_per_task = Some(10);
    })
    .await;

    let created = harness
        .engine
        .create_task(request("Token heavy", "Spend tokens"))
        .await
        .expect("create");
    let task = wait_task_state(&harness.store, created.task.id, TaskState::WaitingInput).await;
    assert_eq!(task.state, TaskState::WaitingInput);

    let detail = harness
        .engine
        .task_detail(created.task.id)
        .await
        .expect("detail");
    assert_eq!(
        detail.runs.last().expect("run").state,
        RunState::WaitingInput
    );
    assert!(
        detail
            .events
            .iter()
            .any(|event| event.payload["kind"] == "budget_exhausted"
                && event.payload["text"]
                    .as_str()
                    .is_some_and(|text| text.contains("token budget exhausted"))),
        "the delta must name the token budget without prompt text"
    );

    let notifications = wait_notifications(
        &harness.store,
        task.workspace_id,
        NotificationCategory::NeedsInput,
    )
    .await;
    assert!(
        notifications
            .iter()
            .any(|notification| notification.body.contains("token budget exhausted"))
    );
    assert_eq!(provider.requests().len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retry_cancelled_task_creates_a_new_task_with_the_same_goal() {
    let provider: Arc<dyn ModelProvider> = Arc::new(SlowProvider {
        delay: Duration::from_secs(5),
    });
    let harness = build_harness(provider, "slow").await;

    let created = harness
        .engine
        .create_task(request("Slow task", "Do the slow thing"))
        .await
        .expect("create");
    let stopped = harness
        .engine
        .stop_task(created.task.id)
        .await
        .expect("stop");
    assert_eq!(stopped.state, TaskState::Cancelled);

    let retried = harness
        .engine
        .retry_task(created.task.id)
        .await
        .expect("retry");
    assert_ne!(retried.task.id, created.task.id);
    assert_ne!(retried.run.id, created.run.id);
    assert_eq!(retried.run.task_id, retried.task.id);
    assert_eq!(retried.task.title, "Retry: Slow task");
    assert_eq!(retried.task.mandate.goal, "Do the slow thing");
    assert_eq!(retried.task.mandate.autonomy, created.task.mandate.autonomy);
    assert_eq!(
        retried.task.mandate.risk_ceiling,
        created.task.mandate.risk_ceiling
    );
    assert_eq!(
        retried.task.mandate.created_by,
        created.task.mandate.created_by
    );
    assert!(
        retried.task.thread_id.is_none(),
        "a retry must not inherit direct-pass routing"
    );

    // The original task is history and must not be mutated by the retry.
    let original = harness
        .store
        .get_task(created.task.id)
        .await
        .expect("task")
        .expect("exists");
    assert_eq!(original.state, TaskState::Cancelled);
    assert_eq!(original.title, "Slow task");
    let original_runs = harness
        .store
        .list_runs(created.task.id)
        .await
        .expect("runs");
    assert_eq!(original_runs.len(), 1);

    let audit = harness
        .store
        .list_audit(harness.workspace, 100)
        .await
        .expect("audit");
    assert!(audit.iter().any(|entry| entry.action == "task_retried"
        && entry.detail["old_task_id"] == json!(created.task.id)
        && entry.detail["task_id"] == json!(retried.task.id)));

    let _ = harness.engine.stop_task(retried.task.id).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retry_done_task_is_rejected() {
    let provider = Arc::new(MockProvider::scripted(vec![vec![
        CompletionEvent::TextDelta("done".to_owned()),
        CompletionEvent::Done,
    ]]));
    let harness = build_harness(provider, "mock").await;

    let created = harness
        .engine
        .create_task(request("Finished", "Finish"))
        .await
        .expect("create");
    wait_task_state(&harness.store, created.task.id, TaskState::Done).await;

    let error = harness
        .engine
        .retry_task(created.task.id)
        .await
        .expect_err("a done task cannot be retried");
    assert!(
        matches!(error, sbot_engine::EngineError::InvalidState(_)),
        "expected InvalidState, got {error:?}"
    );
    let tasks = harness
        .store
        .list_tasks(harness.workspace, None, 100)
        .await
        .expect("tasks");
    assert_eq!(tasks.len(), 1, "no new task may be created");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn idempotency_key_returns_the_same_task() {
    let provider = Arc::new(MockProvider::scripted(vec![
        vec![
            CompletionEvent::TextDelta("one".to_owned()),
            CompletionEvent::Done,
        ],
        vec![
            CompletionEvent::TextDelta("two".to_owned()),
            CompletionEvent::Done,
        ],
    ]));
    let harness = build_harness(provider, "mock").await;

    let mut create = request("Idempotent", "Idempotent");
    create.idempotency_key = Some("same-key".to_owned());
    let first = harness
        .engine
        .create_task(create.clone())
        .await
        .expect("first");
    let second = harness.engine.create_task(create).await.expect("second");
    assert_eq!(first.task.id, second.task.id);
    assert_eq!(first.run.id, second.run.id);

    let tasks = harness
        .store
        .list_tasks(harness.workspace, None, 100)
        .await
        .expect("tasks");
    assert_eq!(tasks.len(), 1);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(8))]

    #[test]
    fn create_task_is_idempotent_for_arbitrary_keys(
        keys in prop::collection::vec("[a-zA-Z0-9:_-]{1,40}", 5..=5),
    ) {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("runtime");
        runtime.block_on(async move {
            let provider = Arc::new(MockProvider::scripted(
                (0..5)
                    .map(|_| {
                        vec![
                            CompletionEvent::TextDelta("done".to_owned()),
                            CompletionEvent::Done,
                        ]
                    })
                    .collect(),
            ));
            let harness = build_harness(provider, "mock").await;
            let mut unique: HashSet<String> = HashSet::new();

            for key in keys {
                let mut create = request("Idempotent property", "Idempotent property");
                create.idempotency_key = Some(key.clone());
                let first = harness
                    .engine
                    .create_task(create.clone())
                    .await
                    .expect("first create");
                let second = harness
                    .engine
                    .create_task(create)
                    .await
                    .expect("second create");
                prop_assert_eq!(first.task.id, second.task.id);
                prop_assert_eq!(first.run.id, second.run.id);
                unique.insert(key);
            }

            let tasks = harness
                .store
                .list_tasks(harness.workspace, None, 100)
                .await
                .expect("tasks");
            prop_assert_eq!(tasks.len(), unique.len(), "one task per idempotency key");
            let task_ids: HashSet<TaskId> = tasks.iter().map(|task| task.id).collect();
            prop_assert_eq!(task_ids.len(), tasks.len(), "task ids must be unique");
            Ok(())
        })
        .expect("engine idempotency property");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn memory_injection_reaches_the_system_prompt() {
    let provider = Arc::new(MockProvider::scripted(vec![vec![
        CompletionEvent::TextDelta("done".to_owned()),
        CompletionEvent::Done,
    ]]));
    let harness = build_harness(provider.clone(), "mock").await;

    let at = Utc::now();
    harness
        .store
        .insert_memory(Memory {
            id: MemoryId::new(),
            workspace_id: harness.workspace,
            project_id: None,
            scope: MemoryScope::Workspace,
            scope_id: harness.workspace.to_string(),
            tier: MemoryTier::Core,
            kind: MemoryKind::Preference,
            title: "theme".to_owned(),
            content: "PREFER-DARK-MODE".to_owned(),
            source: MemorySource::User,
            source_ref: Some("test".to_owned()),
            confidence: 0.9,
            sensitivity: Sensitivity::Internal,
            state: MemoryState::Active,
            pinned: false,
            superseded_by: None,
            valid_from: Some(at),
            valid_to: None,
            created_at: at,
            updated_at: at,
        })
        .await
        .expect("memory");

    let created = harness
        .engine
        .create_task(request("Use memory", "Use memory"))
        .await
        .expect("create");
    wait_task_state(&harness.store, created.task.id, TaskState::Done).await;

    let requests = provider.requests();
    assert!(
        requests.iter().any(|request| request
            .messages
            .iter()
            .any(|message| message.role == ChatRole::System
                && message.content_text().contains("PREFER-DARK-MODE"))),
        "recalled core memory must be injected into the system prompt"
    );
}

/// One pinned core memory in a bot's private partition.
fn bot_private_memory(workspace: WorkspaceId, bot_id: sbot_domain::BotId, content: &str) -> Memory {
    let at = Utc::now();
    Memory {
        id: MemoryId::new(),
        workspace_id: workspace,
        project_id: None,
        scope: MemoryScope::Bot,
        scope_id: bot_id.to_string(),
        tier: MemoryTier::Core,
        kind: MemoryKind::Preference,
        title: "bot preference".to_owned(),
        content: content.to_owned(),
        source: MemorySource::User,
        source_ref: Some(format!("test:bot:{bot_id}")),
        confidence: 0.9,
        sensitivity: Sensitivity::Internal,
        state: MemoryState::Active,
        pinned: true,
        superseded_by: None,
        valid_from: Some(at),
        valid_to: None,
        created_at: at,
        updated_at: at,
    }
}

#[tokio::test]
async fn bot_turn_clamps_reasoning_effort_to_the_selected_model() {
    let provider = Arc::new(MockProvider::scripted(vec![vec![
        CompletionEvent::TextDelta("ok".to_owned()),
        CompletionEvent::Done,
    ]]));
    let harness = build_harness_full(
        provider.clone(),
        "mock",
        |gateway| {
            let mut spec = test_spec();
            spec.reasoning = Some(ReasoningSpec {
                levels: vec![ReasoningEffort::Max],
                default_level: None,
                supports_toggle: false,
                source: ReasoningSource::Catalog,
            });
            gateway.register_model("mock", spec);
        },
        |config| {
            config.bot_model = Some("mock/test".to_owned());
        },
    )
    .await;
    let bot = harness
        .engine
        .create_bot(CreateBotRequest {
            workspace_id: Some(harness.workspace),
            name: "Clamp".to_owned(),
            instructions: String::new(),
            model: Some("mock/test".to_owned()),
            worker_model: None,
        })
        .await
        .expect("bot");
    harness
        .engine
        .update_bot(UpdateBotRequest {
            bot_id: bot.id,
            name: None,
            instructions: None,
            model: None,
            worker_model: None,
            reasoning_effort: Some("high".to_owned()),
            approval_mode: None,
        })
        .await
        .expect("update");
    harness
        .engine
        .send_bot_message(bot.id, "plan".to_owned())
        .await
        .expect("message");

    for _ in 0..100 {
        if !provider.requests().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        provider.requests()[0].reasoning_effort,
        Some(ReasoningEffort::Max)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bot_turn_recalls_own_private_memory_only() {
    let provider = Arc::new(MockProvider::scripted(vec![vec![
        CompletionEvent::TextDelta("noted".to_owned()),
        CompletionEvent::Done,
    ]]));
    let harness = build_harness_with(provider.clone(), "mock", |config| {
        config.bot_model = Some("mock/test".to_owned());
    })
    .await;
    let atlas = harness
        .engine
        .create_bot(CreateBotRequest {
            workspace_id: Some(harness.workspace),
            name: "Atlas".to_owned(),
            instructions: String::new(),
            model: None,
            worker_model: None,
        })
        .await
        .expect("atlas");
    let beta = harness
        .engine
        .create_bot(CreateBotRequest {
            workspace_id: Some(harness.workspace),
            name: "Beta".to_owned(),
            instructions: String::new(),
            model: None,
            worker_model: None,
        })
        .await
        .expect("beta");

    for memory in [
        bot_private_memory(harness.workspace, atlas.id, "ATLAS-PRIVATE-PREFERENCE"),
        bot_private_memory(harness.workspace, beta.id, "BETA-PRIVATE-SECRET"),
    ] {
        harness
            .store
            .insert_memory(memory)
            .await
            .expect("bot memory");
    }
    let at = Utc::now();
    harness
        .store
        .insert_memory(Memory {
            id: MemoryId::new(),
            workspace_id: harness.workspace,
            project_id: None,
            scope: MemoryScope::Workspace,
            scope_id: harness.workspace.to_string(),
            tier: MemoryTier::Core,
            kind: MemoryKind::Fact,
            title: "shared".to_owned(),
            content: "SHARED-WORKSPACE-FACT".to_owned(),
            source: MemorySource::User,
            source_ref: Some("test:workspace".to_owned()),
            confidence: 0.9,
            sensitivity: Sensitivity::Internal,
            state: MemoryState::Active,
            pinned: true,
            superseded_by: None,
            valid_from: Some(at),
            valid_to: None,
            created_at: at,
            updated_at: at,
        })
        .await
        .expect("workspace memory");

    harness
        .engine
        .send_bot_message(atlas.id, "What do you remember?".to_owned())
        .await
        .expect("message");

    let mut replied = false;
    for _ in 0..100 {
        let messages = harness
            .store
            .list_bot_messages(atlas.id, 20)
            .await
            .expect("messages");
        if messages.iter().any(|message| {
            message.role == sbot_domain::BotMessageRole::Assistant && message.content == "noted"
        }) {
            replied = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(replied, "bot turn must answer");
    let beta_messages = harness
        .store
        .list_bot_messages(beta.id, 20)
        .await
        .expect("beta messages");
    assert!(
        beta_messages
            .iter()
            .all(|message| message.role != sbot_domain::BotMessageRole::User),
        "a chat message must stay in its own bot session"
    );

    let requests = provider.requests();
    let system = requests
        .iter()
        .flat_map(|request| request.messages.iter())
        .find(|message| {
            message.role == ChatRole::System && message.content_text().contains("You are Atlas")
        })
        .expect("Atlas system prompt")
        .content_text();
    assert!(system.contains("ATLAS-PRIVATE-PREFERENCE"), "{system}");
    assert!(system.contains("SHARED-WORKSPACE-FACT"), "{system}");
    assert!(
        !system.contains("BETA-PRIVATE-SECRET"),
        "one bot must not see another bot's private memory: {system}"
    );
    let atlas_session = format!("bot-{}", atlas.id);
    assert!(
        !requests.is_empty()
            && requests
                .iter()
                .all(|request| { request.session_id.as_deref() == Some(atlas_session.as_str()) }),
        "one bot must use one stable session id for every request"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bot_dispatch_applies_and_clamps_the_task_mandate() {
    let provider = Arc::new(MockProvider::scripted(vec![
        vec![
            CompletionEvent::ToolCall(ToolCall {
                id: "call-dispatch".to_owned(),
                name: "worker.dispatch".to_owned(),
                arguments: json!({
                    "title": "Research",
                    "goal": "research the market",
                    "scope": ["research", "docs", "research"],
                    "risk_ceiling": "R3",
                    "autonomy": "L4",
                    "model": "mock/test",
                    "memory_mode": "read_only"
                }),
            }),
            CompletionEvent::Done,
        ],
        vec![
            CompletionEvent::TextDelta("dispatched".to_owned()),
            CompletionEvent::Done,
        ],
        vec![
            CompletionEvent::TextDelta("worker done".to_owned()),
            CompletionEvent::Done,
        ],
    ]));
    let harness = build_harness_with(provider, "mock", |config| {
        config.bot_model = Some("mock/test".to_owned());
        config.risk_ceiling = RiskLevel::R1;
        config.autonomy = AutonomyLevel::L1;
    })
    .await;
    let bot = harness
        .engine
        .create_bot(CreateBotRequest {
            workspace_id: Some(harness.workspace),
            name: "Atlas".to_owned(),
            instructions: String::new(),
            model: None,
            worker_model: None,
        })
        .await
        .expect("bot");

    harness
        .engine
        .send_bot_message(bot.id, "delegate the research".to_owned())
        .await
        .expect("message");

    let mut task = None;
    for _ in 0..100 {
        if let Some(found) = harness
            .store
            .list_bot_tasks(bot.id, 10)
            .await
            .expect("tasks")
            .into_iter()
            .next()
        {
            task = Some(found);
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let task = task.expect("worker task");
    assert_eq!(
        task.mandate.scope,
        vec!["research".to_owned(), "docs".to_owned()]
    );
    assert_eq!(task.mandate.risk_ceiling, RiskLevel::R1);
    assert_eq!(task.mandate.autonomy, AutonomyLevel::L1);
    assert_eq!(task.memory_mode, MemorySessionMode::ReadOnly);
    let runs = harness.store.list_runs(task.id).await.expect("runs");
    assert_eq!(runs[0].model.as_deref(), Some("mock/test"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bot_replies_once_per_report_thread() {
    let provider = Arc::new(MockProvider::scripted(vec![
        vec![
            CompletionEvent::TextDelta("summary".to_owned()),
            CompletionEvent::Done,
        ],
        vec![
            CompletionEvent::TextDelta("summary".to_owned()),
            CompletionEvent::Done,
        ],
    ]));
    let harness = build_harness_with(provider, "mock", |config| {
        config.bot_model = Some("mock/test".to_owned());
    })
    .await;
    let bot = harness
        .engine
        .create_bot(CreateBotRequest {
            workspace_id: Some(harness.workspace),
            name: "Atlas".to_owned(),
            instructions: String::new(),
            model: None,
            worker_model: None,
        })
        .await
        .expect("bot");
    let channel = harness
        .store
        .ensure_channel(sbot_domain::Channel {
            id: sbot_domain::ChannelId::new(),
            workspace_id: harness.workspace,
            kind: sbot_domain::ChannelKind::Web,
            config: json!({}),
            enabled: true,
            read_position: None,
            created_at: Utc::now(),
        })
        .await
        .expect("channel");
    let first_thread = harness
        .store
        .get_or_create_thread(channel.id, "thread-a", Some("A"))
        .await
        .expect("thread a");
    let second_thread = harness
        .store
        .get_or_create_thread(channel.id, "thread-b", Some("B"))
        .await
        .expect("thread b");

    // Seed a covered watermark so the first report turn may group every
    // thread instead of taking the legacy no-watermark single-target path.
    let watermark_source = sbot_domain::BotMessage {
        id: sbot_domain::BotMessageId::new(),
        bot_id: bot.id,
        workspace_id: harness.workspace,
        role: sbot_domain::BotMessageRole::User,
        content: "ready".to_owned(),
        task_id: None,
        task_state: None,
        thread_id: None,
        channel_id: None,
        trigger_id: None,
        dedupe_key: None,
        metadata: json!({}),
        created_at: Utc::now(),
    };
    let watermark_source = harness
        .store
        .insert_bot_message(watermark_source)
        .await
        .expect("watermark source");
    harness
        .store
        .insert_bot_message(sbot_domain::BotMessage {
            id: sbot_domain::BotMessageId::new(),
            bot_id: bot.id,
            workspace_id: harness.workspace,
            role: sbot_domain::BotMessageRole::Assistant,
            content: "ready".to_owned(),
            task_id: None,
            task_state: None,
            thread_id: None,
            channel_id: None,
            trigger_id: None,
            dedupe_key: None,
            metadata: json!({ "context_through": watermark_source.id }),
            created_at: Utc::now(),
        })
        .await
        .expect("watermark assistant");

    for (thread, title) in [(&first_thread, "First"), (&second_thread, "Second")] {
        let task = Task {
            id: TaskId::new(),
            workspace_id: harness.workspace,
            thread_id: Some(thread.id),
            title: title.to_owned(),
            state: TaskState::Running,
            mandate: Mandate::for_task(title.to_owned(), "bot:Atlas"),
            policy_version: 1,
            device_id: None,
            project_id: None,
            skill_id: None,
            bot_id: Some(bot.id),
            memory_mode: Default::default(),
            created_at: Utc::now(),
            ended_at: None,
        };
        let run = Run {
            id: RunId::new(),
            task_id: task.id,
            state: RunState::Running,
            model: Some("mock/test".to_owned()),
            started_at: Utc::now(),
            ended_at: None,
            report: None,
        };
        let (task, _run) = harness
            .store
            .create_task_with_run(task, run)
            .await
            .expect("task");
        harness
            .store
            .update_task_state(task.id, TaskState::Done, Some("done"))
            .await
            .expect("done");
    }

    let mut assistant_threads = Vec::new();
    for _ in 0..100 {
        let messages = harness
            .store
            .list_bot_messages(bot.id, 50)
            .await
            .expect("messages");
        assistant_threads = messages
            .iter()
            .filter(|message| {
                message.role == sbot_domain::BotMessageRole::Assistant
                    && message.thread_id.is_some()
            })
            .filter_map(|message| message.thread_id)
            .collect();
        if assistant_threads.len() >= 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        assistant_threads.contains(&first_thread.id),
        "first thread needs a reply: {assistant_threads:?}"
    );
    assert!(
        assistant_threads.contains(&second_thread.id),
        "second thread needs a reply: {assistant_threads:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn memory_off_disables_recall_and_extraction() {
    let provider = Arc::new(MockProvider::scripted(vec![vec![
        CompletionEvent::TextDelta("prefers tea and writes rust".to_owned()),
        CompletionEvent::Done,
    ]]));
    let harness = build_harness(provider.clone(), "mock").await;
    let at = Utc::now();
    harness
        .store
        .insert_memory(Memory {
            id: MemoryId::new(),
            workspace_id: harness.workspace,
            project_id: None,
            scope: MemoryScope::Workspace,
            scope_id: harness.workspace.to_string(),
            tier: MemoryTier::Core,
            kind: MemoryKind::Preference,
            title: "theme".to_owned(),
            content: "PREFER-DARK-MODE".to_owned(),
            source: MemorySource::User,
            source_ref: Some("test".to_owned()),
            confidence: 0.9,
            sensitivity: Sensitivity::Internal,
            state: MemoryState::Active,
            pinned: false,
            superseded_by: None,
            valid_from: Some(at),
            valid_to: None,
            created_at: at,
            updated_at: at,
        })
        .await
        .expect("memory");

    let mut create = request("No memory", "Do not use memory");
    create.memory_mode = Some(sbot_domain::MemorySessionMode::Off);
    let created = harness.engine.create_task(create).await.expect("create");
    wait_task_state(&harness.store, created.task.id, TaskState::Done).await;

    let requests = provider.requests();
    assert!(
        !requests.iter().any(|request| request
            .messages
            .iter()
            .any(|message| message.content_text().contains("PREFER-DARK-MODE"))),
        "memory off must suppress recall injection"
    );
    assert!(
        harness
            .store
            .list_memories(harness.workspace, Some(sbot_domain::MemoryState::Candidate))
            .await
            .expect("candidates")
            .is_empty(),
        "memory off must suppress extraction"
    );
}

fn context_pack(workspace: WorkspaceId, sources: Vec<ContextSource>) -> ContextPack {
    ContextPack {
        id: ContextPackId::new(),
        workspace_id: workspace,
        task_id: None,
        name: Some("Test pack".to_owned()),
        sources,
        state: ContextPackState::Active,
        created_at: Utc::now(),
    }
}

fn file_source(uri: &str, label: &str) -> ContextSource {
    ContextSource {
        kind: ContextSourceKind::File,
        uri: uri.to_owned(),
        label: Some(label.to_owned()),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn context_pack_file_source_is_injected_and_cited() {
    let provider = Arc::new(MockProvider::scripted(vec![vec![
        CompletionEvent::TextDelta("done".to_owned()),
        CompletionEvent::Done,
    ]]));
    let harness = build_harness(provider.clone(), "mock").await;
    std::fs::write(
        harness._dir.path().join("notes.md"),
        "PROJECT-PHOENIX launch date is Friday\n",
    )
    .expect("write source file");
    let pack = harness
        .store
        .create_context_pack(context_pack(
            harness.workspace,
            vec![file_source("notes.md", "notes")],
        ))
        .await
        .expect("context pack");

    let mut create = request("Use pack", "Use pack");
    create.context_pack_id = Some(pack.id);
    let created = harness.engine.create_task(create).await.expect("create");
    wait_task_state(&harness.store, created.task.id, TaskState::Done).await;

    let requests = provider.requests();
    assert!(
        requests
            .iter()
            .any(|request| request.messages.iter().any(|message| {
                message.role == ChatRole::System
                    && message.content_text().contains("PROJECT-PHOENIX")
                    && message.content_text().contains("[source: notes]")
                    && message.content_text().contains("<context_pack")
            })),
        "context pack content and source label must be injected"
    );

    let detail = harness
        .engine
        .task_detail(created.task.id)
        .await
        .expect("detail");
    let loaded = detail
        .events
        .iter()
        .find(|event| event.kind == EventKind::ContextPackLoaded)
        .expect("context_pack_loaded event");
    assert_eq!(
        loaded.payload["context_pack_id"].as_str(),
        Some(pack.id.to_string().as_str())
    );
    assert_eq!(loaded.payload["source_count"].as_u64(), Some(1));
    assert_eq!(loaded.payload["failures"].as_array().unwrap().len(), 0);
    let report = detail.runs.last().unwrap().report.as_ref().unwrap();
    assert_eq!(report.citations, vec!["notes".to_owned()]);
    let stored = harness
        .store
        .get_context_pack(pack.id)
        .await
        .expect("get pack")
        .expect("pack exists");
    assert_eq!(stored.task_id, Some(created.task.id));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn context_budget_spills_large_reference_and_read_object_continues() {
    let provider = Arc::new(MockProvider::scripted(vec![vec![
        CompletionEvent::TextDelta("done".to_owned()),
        CompletionEvent::Done,
    ]]));
    let harness = build_harness_with(provider.clone(), "mock", |config| {
        config.context_budget_chars = 1_200;
    })
    .await;
    let large = format!("{}TAIL-MARKER-42", "A".repeat(8_000));
    std::fs::write(harness._dir.path().join("large.txt"), &large).expect("write source file");
    let pack = harness
        .store
        .create_context_pack(context_pack(
            harness.workspace,
            vec![file_source("large.txt", "large")],
        ))
        .await
        .expect("context pack");

    let mut create = request("Budgeted pack", "Use the large source");
    create.context_pack_id = Some(pack.id);
    let created = harness.engine.create_task(create).await.expect("create");
    wait_task_state(&harness.store, created.task.id, TaskState::Done).await;

    let requests = provider.requests();
    let system = requests
        .iter()
        .flat_map(|request| request.messages.iter())
        .filter(|message| message.role == ChatRole::System)
        .map(|message| message.content_text().to_owned())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(system.contains("context spilled"), "{system}");
    assert!(system.contains("read_object"), "{system}");
    assert!(
        !system.contains("TAIL-MARKER-42"),
        "spilled tail must stay out of the system prompt"
    );

    let spill_dir = harness._dir.path().join(".sbot/context");
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(&spill_dir)
        .expect("spill dir")
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("txt"))
        .collect();
    assert_eq!(files.len(), 1, "exactly one spill file: {files:?}");
    let spill_path = files.remove(0);
    let stored = std::fs::read_to_string(&spill_path).expect("spill content");
    assert!(stored.contains("TAIL-MARKER-42"));

    let id_marker = "read_object id=";
    let id_start = system.find(id_marker).expect("read_object id in prompt") + id_marker.len();
    let id: String = system[id_start..]
        .chars()
        .take_while(|character| character.is_ascii_hexdigit())
        .collect();
    let offset_marker = "offset=";
    let offset_start = system.rfind(offset_marker).expect("offset in prompt") + offset_marker.len();
    let offset: u64 = system[offset_start..]
        .chars()
        .take_while(|character| character.is_ascii_digit())
        .collect::<String>()
        .parse()
        .expect("offset number");

    let registry = ToolRegistry::builtin();
    let ctx = ToolContext::new(harness._dir.path()).expect("tool context");
    let output = registry
        .execute(
            "read_object",
            ctx,
            json!({ "id": id, "offset": offset, "max_chars": 32_000 }),
        )
        .await
        .expect("read_object");
    assert!(
        output.content.contains("TAIL-MARKER-42"),
        "read_object must reach the spilled tail"
    );
    let spill_id = spill_path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .expect("spill id");
    let sidecar =
        std::fs::read_to_string(spill_dir.join(format!("{spill_id}.json"))).expect("spill sidecar");
    assert!(
        sidecar.contains(&format!("context:{}", pack.id)),
        "{sidecar}"
    );
    assert!(
        output
            .metadata
            .get("refs")
            .and_then(|refs| refs.as_array())
            .is_some_and(|refs| refs.iter().any(|item| item
                .as_str()
                .is_some_and(|value| value.starts_with("context:")))),
        "read_object must return provenance refs: {:?}",
        output.metadata
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn context_expand_walks_task_and_run_refs() {
    let provider = Arc::new(MockProvider::scripted(vec![vec![
        CompletionEvent::TextDelta("done".to_owned()),
        CompletionEvent::Done,
    ]]));
    let harness = build_harness(provider, "mock").await;
    let created = harness
        .engine
        .create_task(request("Expandable", "Expandable"))
        .await
        .expect("create");
    wait_task_state(&harness.store, created.task.id, TaskState::Done).await;

    let task = harness
        .engine
        .expand_context(
            harness.workspace,
            "task".to_owned(),
            created.task.id.to_string(),
        )
        .await
        .expect("expand task");
    let refs = task["refs"].as_array().expect("refs");
    assert!(
        refs.iter()
            .any(|value| value == &format!("task:{}", created.task.id))
    );
    assert!(
        refs.iter()
            .any(|value| value == &format!("run:{}", created.run.id))
    );

    let run = harness
        .engine
        .expand_context(
            harness.workspace,
            "run".to_owned(),
            created.run.id.to_string(),
        )
        .await
        .expect("expand run");
    assert_eq!(run["task_id"], json!(created.task.id));

    let error = harness
        .engine
        .expand_context(
            harness.workspace,
            "task".to_owned(),
            "task_bogus".to_owned(),
        )
        .await;
    assert!(error.is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn context_pack_missing_file_still_runs_with_unavailable_note() {
    let provider = Arc::new(MockProvider::scripted(vec![vec![
        CompletionEvent::TextDelta("done".to_owned()),
        CompletionEvent::Done,
    ]]));
    let harness = build_harness(provider.clone(), "mock").await;
    let pack = harness
        .store
        .create_context_pack(context_pack(
            harness.workspace,
            vec![file_source("missing.md", "missing")],
        ))
        .await
        .expect("context pack");

    let mut create = request("Missing source", "Missing source");
    create.context_pack_id = Some(pack.id);
    let created = harness.engine.create_task(create).await.expect("create");
    wait_task_state(&harness.store, created.task.id, TaskState::Done).await;

    let requests = provider.requests();
    assert!(
        requests
            .iter()
            .any(|request| request.messages.iter().any(|message| {
                message.role == ChatRole::System
                    && message
                        .content_text()
                        .contains("[source unavailable: missing.md: unreadable]")
            })),
        "missing sources must degrade to an unavailable note"
    );
    let detail = harness
        .engine
        .task_detail(created.task.id)
        .await
        .expect("detail");
    let loaded = detail
        .events
        .iter()
        .find(|event| event.kind == EventKind::ContextPackLoaded)
        .expect("context_pack_loaded event");
    assert_eq!(loaded.payload["loaded"].as_u64(), Some(0));
    assert_eq!(
        loaded.payload["failures"][0]["category"].as_str(),
        Some("unreadable")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn context_pack_private_url_is_blocked_without_network() {
    let provider = Arc::new(MockProvider::scripted(vec![vec![
        CompletionEvent::TextDelta("done".to_owned()),
        CompletionEvent::Done,
    ]]));
    let harness = build_harness(provider.clone(), "mock").await;
    let url = "http://127.0.0.1:9/private";
    let pack = harness
        .store
        .create_context_pack(context_pack(
            harness.workspace,
            vec![ContextSource {
                kind: ContextSourceKind::Url,
                uri: url.to_owned(),
                label: Some("private".to_owned()),
            }],
        ))
        .await
        .expect("context pack");

    let mut create = request("Private URL", "Private URL");
    create.context_pack_id = Some(pack.id);
    let created = harness.engine.create_task(create).await.expect("create");
    wait_task_state(&harness.store, created.task.id, TaskState::Done).await;

    let requests = provider.requests();
    assert!(
        requests
            .iter()
            .any(|request| request.messages.iter().any(|message| {
                message.role == ChatRole::System
                    && message.content_text().contains(
                        "[source unavailable: http://127.0.0.1:9/private: blocked_private_host]",
                    )
            }))
    );
    let detail = harness
        .engine
        .task_detail(created.task.id)
        .await
        .expect("detail");
    let loaded = detail
        .events
        .iter()
        .find(|event| event.kind == EventKind::ContextPackLoaded)
        .expect("context_pack_loaded event");
    assert_eq!(
        loaded.payload["failures"][0]["category"].as_str(),
        Some("blocked_private_host")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn context_pack_from_another_workspace_is_rejected() {
    let provider = Arc::new(MockProvider::scripted(vec![vec![
        CompletionEvent::TextDelta("done".to_owned()),
        CompletionEvent::Done,
    ]]));
    let harness = build_harness(provider, "mock").await;
    let other = harness
        .store
        .create_workspace(Workspace {
            id: WorkspaceId::new(),
            name: "Other".to_owned(),
            settings: json!({}),
            created_at: Utc::now(),
        })
        .await
        .expect("other workspace");
    let pack = harness
        .store
        .create_context_pack(context_pack(
            other.id,
            vec![file_source("notes.md", "notes")],
        ))
        .await
        .expect("context pack");

    let mut create = request("Wrong workspace", "Wrong workspace");
    create.context_pack_id = Some(pack.id);
    let error = harness.engine.create_task(create).await.unwrap_err();
    assert!(
        matches!(error, sbot_engine::EngineError::Validation(_)),
        "cross-workspace pack must be rejected: {error:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undo_receipt_restores_written_file() {
    let provider = Arc::new(MockProvider::scripted(vec![
        vec![
            CompletionEvent::ToolCall(ToolCall {
                id: "call-write".to_owned(),
                name: "fs.write".to_owned(),
                arguments: json!({ "path": "notes.txt", "content": "hello" }),
            }),
            CompletionEvent::Done,
        ],
        vec![
            CompletionEvent::TextDelta("written".to_owned()),
            CompletionEvent::Done,
        ],
    ]));
    let harness = build_harness(provider, "mock").await;

    let created = harness
        .engine
        .create_task(request("Write", "Write"))
        .await
        .expect("create");
    wait_task_state(&harness.store, created.task.id, TaskState::Done).await;

    let detail = harness
        .engine
        .task_detail(created.task.id)
        .await
        .expect("detail");
    let receipt = detail.receipt.expect("receipt");
    assert_eq!(receipt.state, UndoState::Available);
    assert_eq!(receipt.actions.len(), 1);
    assert!(receipt.actions[0].reversible);
    let written = harness._dir.path().join("notes.txt");
    assert!(written.exists(), "tool must create the file");

    let outcome = harness
        .engine
        .undo_receipt(created.task.id, None)
        .await
        .expect("undo");
    assert_eq!(outcome.undone, 1);
    assert!(outcome.failures.is_empty());
    assert_eq!(outcome.receipt.state, UndoState::Undone);
    assert!(!written.exists(), "undo must remove the created file");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn irreversible_r1_tool_is_escalated_to_approval() {
    let provider = Arc::new(MockProvider::scripted(vec![vec![
        CompletionEvent::ToolCall(ToolCall {
            id: "call-clipboard".to_owned(),
            name: "clipboard.write".to_owned(),
            arguments: json!({ "text": "hello" }),
        }),
        CompletionEvent::Done,
    ]]));
    let harness = build_harness(provider, "mock").await;

    let created = harness
        .engine
        .create_task(request("Clipboard", "Copy"))
        .await
        .expect("create");
    let approval = wait_pending_approval(&harness.engine, created.task.id).await;

    assert_eq!(approval.risk, RiskLevel::R2);
    assert_eq!(approval.action.tool, "clipboard.write");
    assert!(!approval.action.reversible);
    assert!(approval.action.compensator.is_none());
    assert!(
        approval.action.impact.contains("manual repair"),
        "impact: {}",
        approval.action.impact
    );

    // Approval happens before execution; reject so nothing is written and no
    // pending approval is left behind.
    harness
        .engine
        .respond_approval(
            approval.id,
            ApprovalDecision::Reject {
                reason: Some("test rejects irreversible action".to_owned()),
            },
            Some("tester".to_owned()),
            None,
        )
        .await
        .expect("reject");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undo_failure_notifies_and_keeps_failed_state() {
    let provider = Arc::new(MockProvider::scripted(vec![vec![
        CompletionEvent::TextDelta("done".to_owned()),
        CompletionEvent::Done,
    ]]));
    let harness = build_harness(provider, "mock").await;

    let created = harness
        .engine
        .create_task(request("Undo failure", "Undo failure"))
        .await
        .expect("create");
    wait_task_state(&harness.store, created.task.id, TaskState::Done).await;

    let detail = harness
        .engine
        .task_detail(created.task.id)
        .await
        .expect("detail");
    let receipt = detail.receipt.expect("receipt");
    std::fs::create_dir_all(harness._dir.path().join(".sbot").join("undo")).expect("undo dir");
    harness
        .store
        .upsert_receipt(Receipt {
            actions: vec![ReceiptAction {
                tool: "fs.write".to_owned(),
                summary: "write notes.txt".to_owned(),
                arguments_digest: "digest".to_owned(),
                affected: Some("notes.txt".to_owned()),
                preview: None,
                result: None,
                cost_micros: 0,
                duration_ms: 0,
                reversible: true,
                compensated: false,
                at: Utc::now(),
            }],
            state: UndoState::Available,
            undo_expires_at: Some(Utc::now() + chrono::Duration::minutes(10)),
            ..receipt
        })
        .await
        .expect("receipt");
    harness
        .store
        .create_artifact(Artifact {
            id: ArtifactId::new(),
            task_id: created.task.id,
            kind: "undo".to_owned(),
            uri: ".sbot/undo/missing.bak".to_owned(),
            metadata: json!({ "action_index": 0 }),
            created_at: Utc::now(),
        })
        .await
        .expect("artifact");

    let outcome = harness
        .engine
        .undo_receipt(created.task.id, None)
        .await
        .expect("undo");
    assert!(!outcome.failures.is_empty(), "undo must report failures");
    assert_eq!(outcome.receipt.state, UndoState::Failed);

    let notifications = harness
        .store
        .list_notifications(harness.workspace, false)
        .await
        .expect("notifications");
    assert!(
        notifications.iter().any(|notification| {
            notification.category == NotificationCategory::Anomaly
                && notification.title.contains("Undo failed")
                && notification.payload["task_id"] == json!(created.task.id)
        }),
        "notifications: {notifications:?}"
    );
}

#[tokio::test]
async fn failed_undo_can_be_retried_idempotently() {
    let provider = Arc::new(MockProvider::scripted(vec![vec![
        CompletionEvent::TextDelta("done".to_owned()),
        CompletionEvent::Done,
    ]]));
    let harness = build_harness(provider, "mock").await;

    let created = harness
        .engine
        .create_task(request("Undo retry", "Undo retry"))
        .await
        .expect("create");
    wait_task_state(&harness.store, created.task.id, TaskState::Done).await;

    let detail = harness
        .engine
        .task_detail(created.task.id)
        .await
        .expect("detail");
    let receipt = detail.receipt.expect("receipt");
    let undo_dir = harness._dir.path().join(".sbot").join("undo");
    std::fs::create_dir_all(&undo_dir).expect("undo dir");
    harness
        .store
        .upsert_receipt(Receipt {
            actions: vec![ReceiptAction {
                tool: "fs.write".to_owned(),
                summary: "write notes.txt".to_owned(),
                arguments_digest: "digest".to_owned(),
                affected: Some("notes.txt".to_owned()),
                preview: None,
                result: None,
                cost_micros: 0,
                duration_ms: 0,
                reversible: true,
                compensated: false,
                at: Utc::now(),
            }],
            state: UndoState::Available,
            undo_expires_at: Some(Utc::now() + chrono::Duration::minutes(10)),
            ..receipt
        })
        .await
        .expect("receipt");
    harness
        .store
        .create_artifact(Artifact {
            id: ArtifactId::new(),
            task_id: created.task.id,
            kind: "undo".to_owned(),
            uri: ".sbot/undo/missing.bak".to_owned(),
            metadata: json!({ "action_index": 0 }),
            created_at: Utc::now(),
        })
        .await
        .expect("artifact");

    let failed = harness
        .engine
        .undo_receipt(created.task.id, None)
        .await
        .expect("first undo reports failures");
    assert!(!failed.failures.is_empty());
    assert_eq!(failed.receipt.state, UndoState::Failed);
    assert_eq!(failed.undone, 0);

    // Repair the missing backup, then retry the same receipt.
    std::fs::write(undo_dir.join("missing.bak"), "original notes\n").expect("backup");
    std::fs::write(
        undo_dir.join("missing.json"),
        json!({"path": "notes.txt", "existed": true}).to_string(),
    )
    .expect("backup metadata");

    let retried = harness
        .engine
        .undo_receipt(created.task.id, None)
        .await
        .expect("retry succeeds");
    assert!(retried.failures.is_empty(), "{:?}", retried.failures);
    assert_eq!(retried.undone, 1);
    assert_eq!(retried.receipt.state, UndoState::Undone);
    assert!(retried.receipt.actions[0].compensated);
    assert_eq!(
        std::fs::read_to_string(harness._dir.path().join("notes.txt")).expect("restored file"),
        "original notes\n"
    );

    // A completed undo is an idempotent no-op, not an error.
    let repeated = harness
        .engine
        .undo_receipt(created.task.id, None)
        .await
        .expect("repeated undo");
    assert_eq!(repeated.undone, 0);
    assert!(repeated.failures.is_empty());
    assert_eq!(repeated.receipt.state, UndoState::Undone);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn poller_broadcasts_events_to_subscribers() {
    let provider = Arc::new(MockProvider::scripted(vec![vec![
        CompletionEvent::TextDelta("done".to_owned()),
        CompletionEvent::Done,
    ]]));
    let harness = build_harness(provider, "mock").await;

    let mut receiver = harness.engine.subscribe();
    let _created = harness
        .engine
        .create_task(request("Sync", "Sync"))
        .await
        .expect("create");
    let event = tokio::time::timeout(Duration::from_secs(2), receiver.recv())
        .await
        .expect("event within two seconds")
        .expect("broadcast event");
    assert!(!event.aggregate_id.is_empty());
}

struct FlakyProvider {
    calls: AtomicU32,
    /// Keeps the run alive after the first error so the watchdog can observe
    /// the failure deterministically instead of racing a fast recovery.
    gate: Arc<tokio::sync::Notify>,
}

#[async_trait]
impl ModelProvider for FlakyProvider {
    fn id(&self) -> &str {
        "flaky"
    }

    async fn stream(
        &self,
        _request: CompletionRequest,
    ) -> Result<BoxStream<'static, Result<CompletionEvent, ModelError>>, ModelError> {
        if self.calls.fetch_add(1, Ordering::SeqCst) == 0 {
            return Err(ModelError::RateLimited {
                message: "429 too many requests".to_owned(),
                retry_after_ms: Some(10),
            });
        }
        // Hold the recovery open until the test has observed the watchdog
        // alert; this removes the race with a very fast second response.
        self.gate.notified().await;
        Ok(futures::stream::iter(vec![
            Ok(CompletionEvent::TextDelta("recovered".to_owned())),
            Ok(CompletionEvent::Done),
        ])
        .boxed())
    }

    async fn embed(&self, _request: EmbeddingRequest) -> Result<Vec<Vec<f32>>, ModelError> {
        Ok(Vec::new())
    }
}

fn watchdog_alert_actions(notifications: &[Notification]) -> Vec<String> {
    notifications
        .iter()
        .filter(|notification| notification.category == NotificationCategory::Anomaly)
        .filter_map(|notification| {
            notification
                .payload
                .get("action")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
        })
        .collect()
}

/// Serializes timing-sensitive watchdog integration tests: they use very
/// short thresholds and become unreliable when several run concurrently on a
/// loaded test runner.
static WATCHDOG_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn watchdog_alerts_but_does_not_restart_without_model_approval() {
    let _watchdog_guard = WATCHDOG_TEST_LOCK.lock().await;
    let provider = Arc::new(MockProvider::scripted(vec![vec![
        CompletionEvent::ToolCall(shell_call("stall", "sleep 10")),
        CompletionEvent::Done,
    ]]));
    let harness = build_harness_with(provider, "mock", |config| {
        config.watchdog = watchdog_config(
            Duration::from_millis(100),
            Duration::from_millis(100),
            Duration::from_millis(100),
            Duration::from_secs(3_600),
            Duration::from_millis(20),
        );
    })
    .await;

    let created = harness
        .engine
        .create_task(request("Stalled", "Stalled"))
        .await
        .expect("create");
    approve_next_shell(&harness.engine, created.task.id).await;
    wait_tool_started(&harness.engine, created.task.id).await;
    // Deterministic escalation: notify -> prompt -> restart.
    tokio::time::sleep(Duration::from_millis(150)).await;
    harness.engine.watchdog_tick().await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    harness.engine.watchdog_tick().await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    harness.engine.watchdog_tick().await;

    let notifications = harness
        .store
        .list_notifications(harness.workspace, true)
        .await
        .expect("notifications");
    let actions = watchdog_alert_actions(&notifications);
    assert!(
        actions.contains(&"restart_run".to_owned()),
        "actions: {actions:?}"
    );

    // The tick loop only raises an actionable alert. It must not kill or
    // replace the run before the watchdog agent (and policy) decides.
    let runs = harness
        .store
        .list_runs(created.task.id)
        .await
        .expect("runs");
    assert_eq!(runs.len(), 1, "tick must not append a replacement run");
    assert_eq!(runs[0].state, RunState::Running);
    let task = harness
        .store
        .get_task(created.task.id)
        .await
        .expect("task")
        .expect("task");
    assert_eq!(task.state, TaskState::Running);
    let audit = harness
        .store
        .list_audit(harness.workspace, 200)
        .await
        .expect("audit");
    assert!(
        !audit.iter().any(|entry| entry.action == "watchdog_restart"),
        "tick must not restart without the watchdog agent"
    );

    // The hidden watchdog agent receives an actionable event for its turn.
    let watchdog = harness
        .store
        .list_bots(harness.workspace)
        .await
        .expect("bots")
        .into_iter()
        .find(|bot| bot.kind == sbot_domain::BotKind::Watchdog)
        .expect("watchdog bot");
    let messages = harness
        .store
        .list_bot_messages(watchdog.id, 20)
        .await
        .expect("watchdog messages");
    assert!(
        messages.iter().any(|message| {
            message.role == sbot_domain::BotMessageRole::Event
                && message.metadata["requires_action"] == json!(true)
        }),
        "watchdog alert must be actionable"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn watchdog_alerts_but_does_not_terminate_without_model_approval() {
    let _watchdog_guard = WATCHDOG_TEST_LOCK.lock().await;
    let provider = Arc::new(MockProvider::scripted(vec![vec![
        CompletionEvent::ToolCall(shell_call("stuck", "sleep 10")),
        CompletionEvent::Done,
    ]]));
    let harness = build_harness_with(provider, "mock", |config| {
        config.watchdog = watchdog_config(
            Duration::ZERO,
            Duration::ZERO,
            Duration::from_secs(3_600),
            Duration::ZERO,
            Duration::from_millis(50),
        );
    })
    .await;

    let created = harness
        .engine
        .create_task(request("Stuck", "Stuck"))
        .await
        .expect("create");
    approve_next_shell(&harness.engine, created.task.id).await;
    wait_tool_started(&harness.engine, created.task.id).await;
    tokio::time::sleep(Duration::from_millis(80)).await;
    harness.engine.watchdog_tick().await;

    let task = harness
        .store
        .get_task(created.task.id)
        .await
        .expect("task")
        .expect("exists");
    assert_eq!(task.state, TaskState::Running);
    let runs = harness
        .store
        .list_runs(created.task.id)
        .await
        .expect("runs");
    assert_eq!(runs.len(), 1, "terminate must wait for the watchdog agent");
    assert_eq!(runs[0].state, RunState::Running);

    let notifications = harness
        .store
        .list_notifications(harness.workspace, true)
        .await
        .expect("notifications");
    assert!(
        watchdog_alert_actions(&notifications).contains(&"terminate_run".to_owned()),
        "expected a terminate alert"
    );
    let audit = harness
        .store
        .list_audit(harness.workspace, 200)
        .await
        .expect("audit");
    assert!(
        !audit
            .iter()
            .any(|entry| entry.action == "watchdog_terminate"),
        "tick must not terminate without the watchdog agent"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn healthy_long_tool_is_not_killed_by_the_watchdog() {
    let _watchdog_guard = WATCHDOG_TEST_LOCK.lock().await;
    let provider = Arc::new(MockProvider::scripted(vec![
        vec![
            CompletionEvent::ToolCall(shell_call("long", "sleep 0.4")),
            CompletionEvent::Done,
        ],
        vec![
            CompletionEvent::TextDelta("done".to_owned()),
            CompletionEvent::Done,
        ],
    ]));
    let harness = build_harness_with(provider, "mock", |config| {
        config.watchdog = watchdog_config(
            Duration::ZERO,
            Duration::ZERO,
            Duration::ZERO,
            Duration::ZERO,
            Duration::from_secs(3_600),
        );
    })
    .await;

    let created = harness
        .engine
        .create_task(request("Long", "Long"))
        .await
        .expect("create");
    approve_next_shell(&harness.engine, created.task.id).await;
    wait_tool_started(&harness.engine, created.task.id).await;
    for _ in 0..3 {
        tokio::time::sleep(Duration::from_millis(20)).await;
        harness.engine.watchdog_tick().await;
    }

    let task = harness
        .store
        .get_task(created.task.id)
        .await
        .expect("task")
        .expect("exists");
    assert_eq!(
        task.state,
        TaskState::Running,
        "a healthy long task must keep running"
    );
    let runs = harness
        .store
        .list_runs(created.task.id)
        .await
        .expect("runs");
    assert_eq!(runs.len(), 1, "the long task must not be restarted");
    let audit = harness
        .store
        .list_audit(harness.workspace, 200)
        .await
        .expect("audit");
    assert!(
        !audit
            .iter()
            .any(|entry| entry.action.starts_with("watchdog_restart")
                || entry.action.starts_with("watchdog_terminate")),
        "long task must not be restarted or terminated"
    );

    wait_task_state(&harness.store, created.task.id, TaskState::Done).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn queue_backlog_alert_is_not_spammed() {
    let _watchdog_guard = WATCHDOG_TEST_LOCK.lock().await;
    let provider = Arc::new(MockProvider::scripted(vec![
        vec![
            CompletionEvent::ToolCall(shell_call("backlog", "sleep 0.4")),
            CompletionEvent::Done,
        ],
        vec![
            CompletionEvent::TextDelta("done".to_owned()),
            CompletionEvent::Done,
        ],
    ]));
    let harness = build_harness_with(provider, "mock", |config| {
        config.watchdog = WatchdogConfig {
            backlog_threshold: 1,
            ..watchdog_config(
                Duration::from_secs(3_600),
                Duration::ZERO,
                Duration::ZERO,
                Duration::ZERO,
                Duration::from_secs(3_600),
            )
        };
    })
    .await;

    let created = harness
        .engine
        .create_task(request("Backlog", "Backlog"))
        .await
        .expect("create");
    approve_next_shell(&harness.engine, created.task.id).await;
    wait_tool_started(&harness.engine, created.task.id).await;

    harness.engine.watchdog_tick().await;
    harness.engine.watchdog_tick().await;

    let notifications = harness
        .store
        .list_notifications(harness.workspace, true)
        .await
        .expect("notifications");
    let backlog: Vec<&Notification> = notifications
        .iter()
        .filter(|notification| notification.body.contains("queue backlog"))
        .collect();
    assert_eq!(backlog.len(), 1, "backlog alert must be deduplicated");
    let audit = harness
        .store
        .list_audit(harness.workspace, 200)
        .await
        .expect("audit");
    assert_eq!(
        audit
            .iter()
            .filter(|entry| entry.action == "watchdog_alert")
            .count(),
        1
    );

    wait_task_state(&harness.store, created.task.id, TaskState::Done).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn repeated_model_errors_raise_an_infrastructure_alert() {
    let _watchdog_guard = WATCHDOG_TEST_LOCK.lock().await;
    let gate = Arc::new(tokio::sync::Notify::new());
    let provider = Arc::new(FlakyProvider {
        calls: AtomicU32::new(0),
        gate: Arc::clone(&gate),
    });
    let harness = build_harness_full(
        provider,
        "flaky",
        |gateway| {
            gateway.set_retry_config(RetryConfig {
                max_attempts: 1,
                base_backoff_ms: 1,
                max_backoff_ms: 1,
                jitter_ms: 0,
            });
        },
        |config| {
            config.watchdog = WatchdogConfig {
                error_threshold: 1,
                provider_error_threshold: 1,
                ..watchdog_config(
                    Duration::from_secs(3_600),
                    Duration::ZERO,
                    Duration::ZERO,
                    Duration::ZERO,
                    Duration::from_secs(3_600),
                )
            };
        },
    )
    .await;

    let created = harness
        .engine
        .create_task(request("Flaky", "Flaky"))
        .await
        .expect("create");
    wait_metrics_model_errors(&harness.engine, 1).await;
    harness.engine.watchdog_tick().await;

    let notifications = harness
        .store
        .list_notifications(harness.workspace, true)
        .await
        .expect("notifications");
    assert!(
        notifications
            .iter()
            .any(|notification| notification.body.contains("consecutive model errors")),
        "expected a model error alert"
    );
    assert!(
        notifications
            .iter()
            .any(|notification| notification.body.contains("provider error streak")),
        "expected a provider streak alert"
    );

    gate.notify_one();
    wait_task_state(&harness.store, created.task.id, TaskState::Done).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn model_extraction_persists_model_candidates() {
    let provider = Arc::new(MockProvider::scripted(vec![
        vec![
            CompletionEvent::TextDelta("done".to_owned()),
            CompletionEvent::Done,
        ],
        vec![
            CompletionEvent::TextDelta(
                r#"[{"title":"Deploy region","content":"The deploy region is eu-west-1.","kind":"fact","confidence":0.9}]"#
                    .to_owned(),
            ),
            CompletionEvent::Done,
        ],
    ]));
    let harness = build_harness_with(provider, "mock", |config| {
        config.memory_extraction_model = Some("mock/test".to_owned());
    })
    .await;

    let created = harness
        .engine
        .create_task(request("Deploy", "The deploy region is eu-west-1."))
        .await
        .expect("create");
    let task = wait_task_state(&harness.store, created.task.id, TaskState::Done).await;

    let candidate = wait_memory_candidate(&harness.store, task.workspace_id, "eu-west-1").await;
    assert_eq!(candidate.state, MemoryState::Candidate);
    assert_eq!(candidate.kind, MemoryKind::Fact);
    assert_eq!(candidate.scope, MemoryScope::Workspace);
    assert_eq!(candidate.project_id, None);
    assert_eq!(candidate.source.as_str(), "native");
    let expected_ref = task.id.to_string();
    assert_eq!(candidate.source_ref.as_deref(), Some(expected_ref.as_str()));
    assert!((candidate.confidence - 0.9).abs() < 0.01);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn model_extraction_writes_project_partition_for_project_tasks() {
    let provider = Arc::new(MockProvider::scripted(vec![
        vec![
            CompletionEvent::TextDelta("done".to_owned()),
            CompletionEvent::Done,
        ],
        vec![
            CompletionEvent::TextDelta(
                r#"[{"title":"Deploy region","content":"The deploy region is eu-west-2.","kind":"fact","confidence":0.9}]"#
                    .to_owned(),
            ),
            CompletionEvent::Done,
        ],
    ]));
    let harness = build_harness_with(provider, "mock", |config| {
        config.memory_extraction_model = Some("mock/test".to_owned());
    })
    .await;
    let project = harness
        .store
        .create_project(project_fixture(harness.workspace, "Extracted"))
        .await
        .expect("project");

    let mut create = request("Deploy", "The deploy region is eu-west-2.");
    create.project_id = Some(project.id);
    let created = harness.engine.create_task(create).await.expect("create");
    let task = wait_task_state(&harness.store, created.task.id, TaskState::Done).await;

    let candidate = wait_memory_candidate(&harness.store, task.workspace_id, "eu-west-2").await;
    assert_eq!(candidate.state, MemoryState::Candidate);
    assert_eq!(candidate.scope, MemoryScope::Project);
    assert_eq!(candidate.project_id, Some(project.id));
    assert_eq!(candidate.scope_id, project.id.to_string());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn model_extraction_falls_back_to_rule_based_on_invalid_json() {
    let provider = Arc::new(MockProvider::scripted(vec![
        vec![
            CompletionEvent::TextDelta("done".to_owned()),
            CompletionEvent::Done,
        ],
        vec![
            CompletionEvent::TextDelta("not json".to_owned()),
            CompletionEvent::Done,
        ],
    ]));
    let harness = build_harness_with(provider, "mock", |config| {
        config.memory_extraction_model = Some("mock/test".to_owned());
    })
    .await;

    let created = harness
        .engine
        .create_task(request(
            "Launch date",
            "Remember the launch date is Friday.",
        ))
        .await
        .expect("create");
    let task = wait_task_state(&harness.store, created.task.id, TaskState::Done).await;

    let candidate = wait_memory_candidate(
        &harness.store,
        task.workspace_id,
        "Remember the launch date is Friday",
    )
    .await;
    assert_eq!(candidate.state, MemoryState::Candidate);
    let expected_ref = task.id.to_string();
    assert_eq!(candidate.source_ref.as_deref(), Some(expected_ref.as_str()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_model_probes_the_worker_model() {
    let provider = Arc::new(MockProvider::scripted(vec![vec![
        CompletionEvent::TextDelta("OK".to_owned()),
        CompletionEvent::Done,
    ]]));
    let harness = build_harness(provider.clone(), "mock").await;

    let probe = harness.engine.test_model().await.expect("model probe");
    assert!(probe.ok, "probe failed: {}", probe.detail);
    assert_eq!(probe.model.as_deref(), Some("mock/test"));
    assert!(probe.latency_ms < 5_000, "probe must be bounded");
    assert!(
        probe.detail.contains("OK"),
        "detail should echo the tiny reply: {}",
        probe.detail
    );

    let requests = provider.requests();
    assert_eq!(requests.len(), 1, "exactly one probe request");
    assert_eq!(requests[0].max_tokens, Some(8));
    assert!(
        requests[0]
            .messages
            .iter()
            .any(|message| message.content.as_deref() == Some("Reply with the single word OK.")),
        "probe must send only the tiny connectivity prompt"
    );

    for marker in ["sk-", "Bearer ", "token=", "password="] {
        assert!(
            !probe.detail.contains(marker),
            "probe detail leaked {marker}: {}",
            probe.detail
        );
    }

    let roles = harness.engine.model_roles();
    let worker = roles
        .iter()
        .find(|role| role.role == "worker")
        .expect("worker role");
    assert_eq!(worker.model.as_deref(), Some("mock/test"));
}

/// Executor dispatcher used by the routing test: records calls and completes
/// them without running any local tool.
struct RecordingRemote {
    device_id: DeviceId,
    capabilities: HashSet<String>,
    calls: std::sync::Mutex<Vec<(String, serde_json::Value)>>,
}

#[async_trait]
impl sbot_tools::RemoteToolDispatcher for RecordingRemote {
    fn is_online(&self, device_id: DeviceId) -> bool {
        device_id == self.device_id
    }

    fn supports(&self, device_id: DeviceId, tool: &str) -> bool {
        self.is_online(device_id) && self.capabilities.contains(tool)
    }

    async fn invoke(
        &self,
        request: sbot_tools::RemoteInvoke,
    ) -> Result<sbot_tools::ToolStart, sbot_tools::ToolError> {
        if !self.supports(request.device_id, &request.tool) {
            return Err(sbot_tools::ToolError::Unsupported(format!(
                "recording remote does not provide {}",
                request.tool
            )));
        }
        self.calls
            .lock()
            .expect("calls")
            .push((request.tool.clone(), request.arguments.clone()));
        let output = sbot_tools::ToolOutput::new(format!("ran {} remotely", request.tool))
            .with_metadata(json!({ "remote": true, "device_id": request.device_id }));
        request.reporter.completed(output);
        Ok(sbot_tools::ToolStart::Started {
            handle: sbot_tools::ToolHandle::new(request.call_id, request.cancel),
            eta_ms: 0,
        })
    }

    async fn stop(&self, _device_id: DeviceId, _handle_id: &str, _reason: &str) {}
}

async fn register_online_device(
    store: &Store,
    workspace: WorkspaceId,
    device_id: DeviceId,
) -> Device {
    let device = Device {
        id: device_id,
        workspace_id: workspace,
        name: "remote device".to_owned(),
        platform: "linux".to_owned(),
        public_key: "fingerprint".to_owned(),
        capabilities: vec!["fs.write".to_owned()],
        status: DeviceStatus::Online,
        last_seen_at: Some(Utc::now()),
        max_concurrent_tasks: 1,
        max_daily_tasks: 0,
    };
    store
        .register_device(device)
        .await
        .expect("register device")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn device_bound_tasks_dispatch_tools_to_the_executor() {
    let provider = Arc::new(MockProvider::scripted(vec![
        vec![
            CompletionEvent::ToolCall(ToolCall {
                id: "call-remote".to_owned(),
                name: "fs.write".to_owned(),
                arguments: json!({ "path": "remote-only.txt", "content": "remote" }),
            }),
            CompletionEvent::Done,
        ],
        vec![
            CompletionEvent::TextDelta("finished".to_owned()),
            CompletionEvent::Done,
        ],
    ]));
    let device_id = DeviceId::new();
    let remote = Arc::new(RecordingRemote {
        device_id,
        capabilities: HashSet::from(["fs.write".to_owned()]),
        calls: std::sync::Mutex::new(Vec::new()),
    });
    let harness = build_harness_full_with_tools(
        provider,
        "mock",
        |_| {},
        {
            let remote = remote.clone();
            move |tools| tools.set_remote(remote)
        },
        |_| {},
    )
    .await;
    let device = register_online_device(&harness.store, harness.workspace, device_id).await;

    let mut create = request("Remote write", "Write the file");
    create.device = Some(device.id);
    let created = harness.engine.create_task(create).await.expect("create");
    wait_task_state(&harness.store, created.task.id, TaskState::Done).await;

    let recorded = remote.calls.lock().expect("calls").clone();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].0, "fs.write");
    assert_eq!(recorded[0].1["path"], "remote-only.txt");
    assert!(
        !harness._dir.path().join("remote-only.txt").exists(),
        "core must not run the tool locally for a device-bound task"
    );

    let detail = harness
        .engine
        .task_detail(created.task.id)
        .await
        .expect("detail");
    assert!(
        detail
            .events
            .iter()
            .any(|event| event.kind == EventKind::ToolCallFinished
                && event.payload["ok"] == true
                && event.payload["summary"]
                    .as_str()
                    .is_some_and(|summary| summary.contains("ran fs.write remotely"))),
        "remote completion must reach the tool receipt path"
    );
}

/// Dispatcher that hangs while marked offline and completes once back online.
struct FlakyRemote {
    device_id: DeviceId,
    online: std::sync::atomic::AtomicBool,
    calls: AtomicU32,
}

#[async_trait]
impl sbot_tools::RemoteToolDispatcher for FlakyRemote {
    fn is_online(&self, device_id: DeviceId) -> bool {
        device_id == self.device_id
    }

    fn supports(&self, device_id: DeviceId, tool: &str) -> bool {
        self.is_online(device_id) && tool == "fs.write"
    }

    async fn invoke(
        &self,
        request: sbot_tools::RemoteInvoke,
    ) -> Result<sbot_tools::ToolStart, sbot_tools::ToolError> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        // Keep the first run from racing through every scripted turn before
        // the test has a chance to simulate a disconnect.
        tokio::time::sleep(Duration::from_millis(100)).await;
        if self.online.load(Ordering::Relaxed) {
            request
                .reporter
                .completed(sbot_tools::ToolOutput::new("remote write complete"));
        }
        Ok(sbot_tools::ToolStart::Started {
            handle: sbot_tools::ToolHandle::new(request.call_id, request.cancel),
            eta_ms: 0,
        })
    }

    async fn stop(&self, _device_id: DeviceId, _handle_id: &str, _reason: &str) {}
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn executor_disconnect_blocks_the_task_and_reconnect_resumes_it() {
    let write_call = || {
        vec![
            CompletionEvent::ToolCall(ToolCall {
                id: format!("call-{}", ulid::Ulid::new()),
                name: "fs.write".to_owned(),
                arguments: json!({ "path": "resumable.txt", "content": "remote" }),
            }),
            CompletionEvent::Done,
        ]
    };
    let mut scripts: Vec<Vec<CompletionEvent>> = (0..7).map(|_| write_call()).collect();
    scripts.push(vec![
        CompletionEvent::TextDelta("finished".to_owned()),
        CompletionEvent::Done,
    ]);
    let provider = Arc::new(MockProvider::scripted(scripts));
    let device_id = DeviceId::new();
    let remote = Arc::new(FlakyRemote {
        device_id,
        online: std::sync::atomic::AtomicBool::new(false),
        calls: AtomicU32::new(0),
    });
    let harness = build_harness_full_with_tools(
        provider,
        "mock",
        |_| {},
        {
            let remote = remote.clone();
            move |tools| tools.set_remote(remote)
        },
        |_| {},
    )
    .await;
    let device = register_online_device(&harness.store, harness.workspace, device_id).await;

    let mut create = request("Resumable", "Write on the device");
    create.device = Some(device.id);
    let created = harness.engine.create_task(create).await.expect("create");
    wait_task_state(&harness.store, created.task.id, TaskState::Running).await;
    for _ in 0..200 {
        if remote.calls.load(Ordering::Relaxed) >= 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(remote.calls.load(Ordering::Relaxed) >= 1);

    harness
        .engine
        .device_disconnected(device.id)
        .await
        .expect("disconnect");
    wait_task_state(&harness.store, created.task.id, TaskState::Blocked).await;

    remote.online.store(true, Ordering::Relaxed);
    harness
        .store
        .touch_device(device.id, DeviceStatus::Online, Utc::now(), None)
        .await
        .expect("online");
    harness
        .engine
        .resume_device_tasks(device.id)
        .await
        .expect("resume");
    wait_task_state(&harness.store, created.task.id, TaskState::Done).await;
    assert!(remote.calls.load(Ordering::Relaxed) >= 2);
    assert!(
        !harness._dir.path().join("resumable.txt").exists(),
        "the tool must only run on the executor"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn watchdog_ask_runs_a_hidden_bot_turn() {
    let provider = Arc::new(MockProvider::scripted(vec![vec![
        CompletionEvent::TextDelta("The run is waiting for approval.".to_owned()),
        CompletionEvent::Done,
    ]]));
    let harness = build_harness_with(provider, "mock", |config| {
        config.bot_model = Some("mock/test".to_owned());
    })
    .await;
    let outcome = harness
        .engine
        .ask_watchdog(harness.workspace, "why is it stuck?".to_owned())
        .await
        .expect("ask watchdog");
    assert_eq!(outcome.message.role, sbot_domain::BotMessageRole::User);

    let mut reply = None;
    for _ in 0..100 {
        let messages = harness
            .store
            .list_bot_messages(outcome.bot_id, 20)
            .await
            .expect("bot messages");
        if let Some(message) = messages
            .iter()
            .find(|message| message.role == sbot_domain::BotMessageRole::Assistant)
        {
            reply = Some(message.content.clone());
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let reply = reply.expect("watchdog reply");
    assert!(reply.contains("waiting for approval"), "{reply}");

    // The system bot stays out of the user-facing list but is persisted.
    assert!(
        harness
            .engine
            .list_bots(Some(harness.workspace))
            .await
            .expect("list bots")
            .is_empty()
    );
    let bots = harness
        .store
        .list_bots(harness.workspace)
        .await
        .expect("stored bots");
    assert!(
        bots.iter()
            .any(|bot| bot.kind == sbot_domain::BotKind::Watchdog)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn watchdog_terminate_goes_through_the_approval_inbox() {
    let task = Task {
        id: TaskId::new(),
        workspace_id: WorkspaceId::new(),
        thread_id: None,
        title: "Stuck work".to_owned(),
        state: TaskState::Proposed,
        mandate: Mandate::for_task("do the work", "user"),
        policy_version: 1,
        device_id: None,
        project_id: None,
        skill_id: None,
        bot_id: None,
        memory_mode: Default::default(),
        created_at: Utc::now(),
        ended_at: None,
    };
    let task_id = task.id;
    let provider = Arc::new(MockProvider::scripted(vec![
        vec![
            CompletionEvent::ToolCall(ToolCall {
                id: "call-terminate".to_owned(),
                name: "run.terminate".to_owned(),
                arguments: json!({ "task_id": task_id }),
            }),
            CompletionEvent::Done,
        ],
        vec![
            CompletionEvent::TextDelta("Waiting for approval.".to_owned()),
            CompletionEvent::Done,
        ],
    ]));
    let harness = build_harness_with(provider, "mock", |config| {
        config.bot_model = Some("mock/test".to_owned());
    })
    .await;
    let task = Task {
        workspace_id: harness.workspace,
        ..task
    };
    harness
        .store
        .create_task_with_run(
            task.clone(),
            Run {
                id: RunId::new(),
                task_id,
                state: RunState::Starting,
                model: Some("mock".to_owned()),
                started_at: Utc::now(),
                ended_at: None,
                report: None,
            },
        )
        .await
        .expect("task");

    harness
        .engine
        .ask_watchdog(harness.workspace, "stop the stuck task".to_owned())
        .await
        .expect("watchdog turn");

    let mut approval = None;
    for _ in 0..100 {
        let pending = harness
            .store
            .list_approvals(harness.workspace, Some(ApprovalState::Pending))
            .await
            .expect("approvals");
        if let Some(found) = pending
            .into_iter()
            .find(|approval| approval.action.tool == "watchdog.run.terminate")
        {
            approval = Some(found);
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let approval = approval.expect("watchdog approval");
    assert_eq!(approval.task_id, task_id);
    assert_eq!(approval.risk, RiskLevel::R2);

    let outcome = harness
        .engine
        .respond_approval(
            approval.id,
            ApprovalDecision::Approve,
            Some("tester".to_owned()),
            None,
        )
        .await
        .expect("approve");
    assert_eq!(outcome.task.state, TaskState::Cancelled);
    let stored = harness
        .store
        .get_task(task_id)
        .await
        .expect("task")
        .expect("row");
    assert_eq!(stored.state, TaskState::Cancelled);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn watchdog_restart_approval_restarts_the_same_task() {
    let task = Task {
        id: TaskId::new(),
        workspace_id: WorkspaceId::new(),
        thread_id: None,
        title: "Restart me".to_owned(),
        state: TaskState::Proposed,
        mandate: Mandate::for_task("restart the work", "user"),
        policy_version: 1,
        device_id: None,
        project_id: None,
        skill_id: None,
        bot_id: None,
        memory_mode: Default::default(),
        created_at: Utc::now(),
        ended_at: None,
    };
    let task_id = task.id;
    let provider = Arc::new(MockProvider::scripted(vec![
        vec![
            CompletionEvent::ToolCall(ToolCall {
                id: "call-restart".to_owned(),
                name: "run.restart".to_owned(),
                arguments: json!({ "task_id": task_id }),
            }),
            CompletionEvent::Done,
        ],
        vec![
            CompletionEvent::TextDelta("Requested a restart.".to_owned()),
            CompletionEvent::Done,
        ],
    ]));
    let harness = build_harness_with(provider, "mock", |config| {
        config.bot_model = Some("mock/test".to_owned());
    })
    .await;
    let task = Task {
        workspace_id: harness.workspace,
        ..task
    };
    harness
        .store
        .create_task_with_run(
            task,
            Run {
                id: RunId::new(),
                task_id,
                state: RunState::Starting,
                model: Some("mock".to_owned()),
                started_at: Utc::now(),
                ended_at: None,
                report: None,
            },
        )
        .await
        .expect("task");

    harness
        .engine
        .ask_watchdog(harness.workspace, "restart the stuck task".to_owned())
        .await
        .expect("watchdog turn");

    let mut approval = None;
    for _ in 0..100 {
        let pending = harness
            .store
            .list_approvals(harness.workspace, Some(ApprovalState::Pending))
            .await
            .expect("approvals");
        if let Some(found) = pending
            .into_iter()
            .find(|approval| approval.action.tool == "watchdog.run.restart")
        {
            approval = Some(found);
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let approval = approval.expect("watchdog restart approval");
    let outcome = harness
        .engine
        .respond_approval(
            approval.id,
            ApprovalDecision::Approve,
            Some("tester".to_owned()),
            None,
        )
        .await
        .expect("approve");
    assert_eq!(outcome.task.id, task_id);
    assert_eq!(outcome.run.task_id, task_id);
    let current = harness
        .store
        .get_task(task_id)
        .await
        .expect("task")
        .expect("row");
    assert_ne!(current.state, TaskState::Cancelled);
    let runs = harness.store.list_runs(task_id).await.expect("runs");
    assert_eq!(runs.len(), 2, "restart appends a run for the same task");
    let old = runs
        .iter()
        .find(|run| run.id != outcome.run.id)
        .expect("old run");
    assert_eq!(old.state, RunState::Cancelled);
    let audit = harness
        .store
        .list_audit(harness.workspace, 200)
        .await
        .expect("audit");
    assert!(audit.iter().any(|entry| {
        entry.action == "watchdog_restart" && entry.target == task_id.to_string()
    }));
}

#[tokio::test]
async fn deleting_a_bot_requires_terminal_workers_and_skips_system_bots() {
    let provider = Arc::new(MockProvider::scripted(vec![]));
    let harness = build_harness(provider, "mock").await;

    let watchdog = harness
        .store
        .list_bots(harness.workspace)
        .await
        .expect("bots")
        .into_iter()
        .find(|bot| bot.kind == sbot_domain::BotKind::Watchdog)
        .expect("watchdog bot");
    assert!(matches!(
        harness.engine.delete_bot(watchdog.id).await,
        Err(sbot_engine::EngineError::Invalid(_))
    ));

    let bot = harness
        .engine
        .create_bot(CreateBotRequest {
            workspace_id: Some(harness.workspace),
            name: "Atlas".to_owned(),
            instructions: String::new(),
            model: None,
            worker_model: None,
        })
        .await
        .expect("bot");
    let task = Task {
        id: TaskId::new(),
        workspace_id: harness.workspace,
        thread_id: None,
        title: "Active work".to_owned(),
        state: TaskState::Proposed,
        mandate: Mandate::for_task("do the work", "user"),
        policy_version: 1,
        device_id: None,
        project_id: None,
        skill_id: None,
        bot_id: Some(bot.id),
        memory_mode: Default::default(),
        created_at: Utc::now(),
        ended_at: None,
    };
    harness
        .store
        .create_task_with_run(
            task.clone(),
            Run {
                id: RunId::new(),
                task_id: task.id,
                state: RunState::Starting,
                model: Some("mock".to_owned()),
                started_at: Utc::now(),
                ended_at: None,
                report: None,
            },
        )
        .await
        .expect("task");
    assert!(matches!(
        harness.engine.delete_bot(bot.id).await,
        Err(sbot_engine::EngineError::InvalidState(_))
    ));

    harness
        .store
        .update_task_state(task.id, TaskState::Cancelled, Some("test cleanup"))
        .await
        .expect("cancel");
    let deletion = harness.engine.delete_bot(bot.id).await.expect("delete");
    assert_eq!(deletion.bot_id, bot.id);
    assert!(harness.store.get_bot(bot.id).await.expect("get").is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bot_cockpit_updates_settings_pages_and_marks_read() {
    let provider = Arc::new(MockProvider::scripted(vec![]));
    let harness = build_harness(provider, "mock").await;
    let bot = harness
        .engine
        .create_bot(CreateBotRequest {
            workspace_id: Some(harness.workspace),
            name: "Cockpit".to_owned(),
            instructions: String::new(),
            model: None,
            worker_model: None,
        })
        .await
        .expect("bot");

    let updated = harness
        .engine
        .update_bot(UpdateBotRequest {
            bot_id: bot.id,
            name: None,
            instructions: None,
            model: Some("mock/test".to_owned()),
            worker_model: None,
            reasoning_effort: Some("high".to_owned()),
            approval_mode: Some(ApprovalMode::Confirm),
        })
        .await
        .expect("update");
    assert_eq!(updated.model.as_deref(), Some("mock/test"));
    assert_eq!(updated.reasoning_effort, Some(ReasoningEffort::High));
    assert_eq!(updated.approval_mode, ApprovalMode::Confirm);

    let base = Utc::now();
    let mut ids = Vec::new();
    for index in 0..5 {
        let message = harness
            .store
            .insert_bot_message(BotMessage {
                id: BotMessageId::new(),
                bot_id: bot.id,
                workspace_id: harness.workspace,
                role: BotMessageRole::Assistant,
                content: format!("message {index}"),
                task_id: None,
                task_state: None,
                thread_id: None,
                channel_id: None,
                trigger_id: None,
                dedupe_key: None,
                metadata: json!({}),
                created_at: base + chrono::Duration::milliseconds(index * 10),
            })
            .await
            .expect("message");
        ids.push(message.id);
    }

    let latest = harness
        .engine
        .get_bot_page(bot.id, None, None, Some(2))
        .await
        .expect("latest page");
    assert!(latest.has_more);
    assert_eq!(
        latest
            .messages
            .iter()
            .map(|message| message.id)
            .collect::<Vec<_>>(),
        vec![ids[3], ids[4]]
    );
    // The greeting is already read; the five test messages are unread.
    assert_eq!(latest.unread, 5);

    let older = harness
        .engine
        .get_bot_page(bot.id, None, Some(ids[3]), Some(2))
        .await
        .expect("older page");
    assert_eq!(
        older
            .messages
            .iter()
            .map(|message| message.id)
            .collect::<Vec<_>>(),
        vec![ids[1], ids[2]]
    );

    let read = harness
        .engine
        .mark_bot_read(bot.id, Some(ids[2]))
        .await
        .expect("mark read");
    assert_eq!(read.last_read_message_id, Some(ids[2]));
    assert_eq!(read.unread, 2);

    let all_read = harness
        .engine
        .mark_bot_read(bot.id, None)
        .await
        .expect("mark all read");
    assert_eq!(all_read.unread, 0);

    let conversations = harness
        .engine
        .list_bot_conversations(Some(harness.workspace))
        .await
        .expect("conversations");
    assert_eq!(conversations.len(), 1);
    assert_eq!(conversations[0].unread, 0);
    assert_eq!(conversations[0].preview, "message 4");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bot_memory_update_and_delete_tools_edit_only_owned_memories() {
    let memory_id = MemoryId::new();
    let provider = Arc::new(MockProvider::scripted(vec![
        vec![
            CompletionEvent::TextDelta("updating".to_owned()),
            CompletionEvent::ToolCall(ToolCall {
                id: "call-update".to_owned(),
                name: "memory.update".to_owned(),
                arguments: json!({ "memory_id": memory_id, "content": "新的内容" }),
            }),
            CompletionEvent::Done,
        ],
        vec![
            CompletionEvent::TextDelta("已更新".to_owned()),
            CompletionEvent::Done,
        ],
        vec![
            CompletionEvent::TextDelta("deleting".to_owned()),
            CompletionEvent::ToolCall(ToolCall {
                id: "call-delete".to_owned(),
                name: "memory.delete".to_owned(),
                arguments: json!({ "memory_id": memory_id }),
            }),
            CompletionEvent::Done,
        ],
        vec![
            CompletionEvent::TextDelta("已删除".to_owned()),
            CompletionEvent::Done,
        ],
    ]));
    let harness = build_harness_with(provider, "mock", |config| {
        config.bot_model = Some("mock/test".to_owned());
    })
    .await;
    let bot = harness
        .engine
        .create_bot(CreateBotRequest {
            workspace_id: Some(harness.workspace),
            name: "Memory".to_owned(),
            instructions: String::new(),
            model: None,
            worker_model: None,
        })
        .await
        .expect("bot");
    let created = sbot_domain::now();
    harness
        .store
        .insert_memory(Memory {
            id: memory_id,
            workspace_id: harness.workspace,
            project_id: None,
            scope: MemoryScope::Bot,
            scope_id: bot.id.to_string(),
            tier: MemoryTier::Semantic,
            kind: MemoryKind::Fact,
            title: "旧标题".to_owned(),
            content: "旧内容".to_owned(),
            source: MemorySource::Native,
            source_ref: Some(format!("bot:{}", bot.id)),
            confidence: 0.9,
            sensitivity: Sensitivity::Internal,
            state: MemoryState::Active,
            pinned: false,
            superseded_by: None,
            valid_from: Some(created),
            valid_to: None,
            created_at: created,
            updated_at: created,
        })
        .await
        .expect("memory");

    harness
        .engine
        .send_bot_message(bot.id, "更新那条记忆".to_owned())
        .await
        .expect("update message");
    let mut updated = false;
    for _ in 0..100 {
        let memory = harness
            .store
            .get_memory(memory_id)
            .await
            .expect("get")
            .unwrap();
        if memory.content == "新的内容" {
            updated = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(updated, "memory.update must change the owned memory");

    harness
        .engine
        .send_bot_message(bot.id, "删掉那条记忆".to_owned())
        .await
        .expect("delete message");
    let mut deleted = false;
    for _ in 0..100 {
        let memory = harness
            .store
            .get_memory(memory_id)
            .await
            .expect("get")
            .unwrap();
        if memory.state == MemoryState::Deleted {
            deleted = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(deleted, "memory.delete must soft-delete the owned memory");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dispatch_only_bot_turn_finishes_without_an_extra_model_round() {
    let provider = Arc::new(MockProvider::scripted(vec![vec![
        CompletionEvent::TextDelta("已记住这条偏好。".to_owned()),
        CompletionEvent::ToolCall(ToolCall {
            id: "call-save".to_owned(),
            name: "memory.save".to_owned(),
            arguments: json!({
                "title": "偏好",
                "content": "汇报要简短",
                "kind": "preference",
            }),
        }),
        CompletionEvent::Done,
    ]]));
    let harness = build_harness_with(provider.clone(), "mock", |config| {
        config.bot_model = Some("mock/test".to_owned());
    })
    .await;
    let bot = harness
        .engine
        .create_bot(CreateBotRequest {
            workspace_id: Some(harness.workspace),
            name: "Brief".to_owned(),
            instructions: String::new(),
            model: None,
            worker_model: None,
        })
        .await
        .expect("bot");

    harness
        .engine
        .send_bot_message(bot.id, "记住：汇报要简短".to_owned())
        .await
        .expect("message");

    let mut replied = false;
    for _ in 0..100 {
        let messages = harness
            .store
            .list_bot_messages(bot.id, 20)
            .await
            .expect("messages");
        if messages.iter().any(|message| {
            message.role == BotMessageRole::Assistant && message.content == "已记住这条偏好。"
        }) {
            replied = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(replied, "the bot must reply with the dispatch-round text");
    assert_eq!(
        provider.requests().len(),
        1,
        "a side-effect-only round with user-facing text must not call the model again"
    );
}
