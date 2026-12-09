//! M1-O2 chaos and fault-injection tests.
//!
//! These tests exercise the engine's recovery, device, model and dedupe paths
//! against real in-process components (SQLite, policy, tool registry) with
//! scripted providers. They intentionally avoid kernel-level faults: the
//! store-level SQLite lock/full cases live next to `sbot-store`'s other tests.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use chrono::Utc;
use futures::StreamExt;
use futures::stream::BoxStream;
use serde_json::json;
use tempfile::TempDir;

use sbot_domain::{
    ChannelKind, Device, DeviceId, DeviceStatus, EventKind, Mandate, Run, RunId, RunState, Task,
    TaskId, TaskState, WorkspaceId,
};
use sbot_engine::{CreateTaskRequest, Engine, EngineApi, EngineConfig, EngineDeps, InboundEvent};
use sbot_memory::{MemoryPort, MemoryService, MemorySettings, StoreMemoryRepository};
use sbot_model::{
    Capabilities, CompletionEvent, CompletionRequest, EmbeddingRequest, Gateway, MockProvider,
    ModelError, ModelProvider, ModelSpec, RetryConfig, Role,
};
use sbot_policy::PolicyEngine;
use sbot_store::Store;
use sbot_tools::ToolRegistry;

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
    let engine = Engine::new(
        EngineDeps {
            store: Arc::clone(&store),

            model_gateway: Arc::new(sbot_engine::ModelGatewayService::empty(store.clone())),
            gateway,
            tools: Arc::new(ToolRegistry::builtin()),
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

async fn wait_task_state(store: &Store, task_id: TaskId, target: TaskState) -> Task {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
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
            !task.state.is_terminal() || target == task.state,
            "task reached {:?} while waiting for {target:?}",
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

/// Wait until a run is no longer executing: either the task failed/blocked or
/// it was cancelled. Returns the task and its runs.
async fn wait_task_settled(store: &Store, task_id: TaskId) -> (Task, Vec<Run>) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let task = store
            .get_task(task_id)
            .await
            .expect("get task")
            .expect("task exists");
        if matches!(
            task.state,
            TaskState::Blocked | TaskState::Failed | TaskState::Cancelled
        ) {
            let runs = store.list_runs(task_id).await.expect("runs");
            return (task, runs);
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for a settled task; current state {:?}",
            task.state
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn core_crash_recovery_resumes_safe_work() {
    let provider = Arc::new(MockProvider::new("mock"));
    let harness = build_harness(provider, "mock").await;

    // Simulate rows left behind by a killed daemon: a task and run persisted
    // as running, with no in-process worker owning them. No tool call has
    // started, so replaying from the goal is safe.
    let task = Task {
        id: TaskId::new(),
        workspace_id: harness.workspace,
        thread_id: None,
        title: "Interrupted deploy".to_owned(),
        state: TaskState::Running,
        mandate: Mandate::for_task("deploy the service", "user"),
        policy_version: 1,
        device_id: None,
        project_id: None,
        skill_id: None,
        bot_id: None,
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
    let (task, run) = harness
        .store
        .create_task_with_run(task, run)
        .await
        .expect("seed interrupted task");

    let report = harness.engine.recover_interrupted_runs().await;
    assert_eq!(report.resumed_tasks, 1, "{report:?}");
    assert_eq!(report.blocked_tasks, 0, "{report:?}");
    assert_eq!(report.notifications, 0, "{report:?}");

    let recovered = harness
        .store
        .get_task(task.id)
        .await
        .expect("task")
        .expect("task exists");
    assert_eq!(recovered.state, TaskState::Running);
    assert!(recovered.ended_at.is_none());
    let old_run = harness
        .store
        .get_run(run.id)
        .await
        .expect("run")
        .expect("run exists");
    assert_eq!(old_run.state, RunState::Cancelled);
    let runs = harness.store.list_runs(task.id).await.expect("runs");
    assert_eq!(runs.len(), 2, "recovery must append a fresh run");
    assert!(
        runs.iter()
            .any(|candidate| candidate.id != run.id && !candidate.state.is_terminal())
    );

    // The replacement worker runs in-process and finishes the mock task.
    wait_task_state(&harness.store, task.id, TaskState::Done).await;

    let audit = harness
        .store
        .list_audit(harness.workspace, 200)
        .await
        .expect("audit");
    let entry = audit
        .iter()
        .find(|entry| entry.action == "recovery.resume")
        .expect("recovery audit entry");
    assert_eq!(
        entry
            .detail
            .get("task_id")
            .and_then(|id| id.as_str().map(str::to_owned)),
        Some(task.id.to_string())
    );
    assert_eq!(
        entry
            .detail
            .get("old_run_id")
            .and_then(|id| id.as_str().map(str::to_owned)),
        Some(run.id.to_string())
    );

    // A second recovery pass must not append another run.
    let repeated = harness.engine.recover_interrupted_runs().await;
    assert_eq!(repeated.resumed_tasks, 0, "{repeated:?}");
    assert_eq!(
        harness.store.list_runs(task.id).await.expect("runs").len(),
        2
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn core_crash_recovery_blocks_a_task_after_a_tool_started() {
    let provider = Arc::new(MockProvider::new("mock"));
    let harness = build_harness(provider, "mock").await;

    let task = Task {
        id: TaskId::new(),
        workspace_id: harness.workspace,
        thread_id: None,
        title: "Interrupted side effect".to_owned(),
        state: TaskState::Running,
        mandate: Mandate::for_task("send the report", "user"),
        policy_version: 1,
        device_id: None,
        project_id: None,
        skill_id: None,
        bot_id: None,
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
    let (task, run) = harness
        .store
        .create_task_with_run(task, run)
        .await
        .expect("seed interrupted task");
    harness
        .store
        .append_event(
            harness.workspace,
            EventKind::ToolCallStarted,
            "call-1",
            json!({
                "task_id": task.id,
                "run_id": run.id,
                "call_id": "call-1",
                "tool": "email.send",
            }),
        )
        .await
        .expect("tool start event");

    let report = harness.engine.recover_interrupted_runs().await;
    assert_eq!(report.blocked_tasks, 1, "{report:?}");
    assert_eq!(report.resumed_tasks, 0, "{report:?}");
    assert_eq!(report.notifications, 1, "{report:?}");

    let stored = harness
        .store
        .get_task(task.id)
        .await
        .expect("task")
        .expect("task exists");
    assert_eq!(stored.state, TaskState::Blocked);
    let stored_run = harness
        .store
        .get_run(run.id)
        .await
        .expect("run")
        .expect("run exists");
    assert_eq!(stored_run.state, RunState::Failed);
    assert_eq!(
        harness.store.list_runs(task.id).await.expect("runs").len(),
        1,
        "a side-effecting task must not be replayed"
    );

    let notifications = harness
        .store
        .list_notifications(harness.workspace, true)
        .await
        .expect("notifications");
    assert!(notifications.iter().any(|notification| {
        notification.payload["task_id"] == json!(task.id)
            && notification.body.contains("side effect")
    }));
    let audit = harness
        .store
        .list_audit(harness.workspace, 200)
        .await
        .expect("audit");
    assert!(
        audit
            .iter()
            .any(|entry| entry.action == "recovery.blocked" && entry.target == task.id.to_string())
    );

    // A repeated pass must not notify or append a run again.
    let repeated = harness.engine.recover_interrupted_runs().await;
    assert_eq!(repeated.blocked_tasks, 0, "{repeated:?}");
    assert_eq!(
        harness
            .store
            .list_notifications(harness.workspace, true)
            .await
            .expect("notifications")
            .len(),
        notifications.len()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recovery_defers_paused_work_and_resume_starts_a_new_run() {
    let provider = Arc::new(MockProvider::scripted(vec![vec![
        CompletionEvent::TextDelta("resumed".to_owned()),
        CompletionEvent::Done,
    ]]));
    let harness = build_harness(provider, "mock").await;
    let task = Task {
        id: TaskId::new(),
        workspace_id: harness.workspace,
        thread_id: None,
        title: "Paused work".to_owned(),
        state: TaskState::Paused,
        mandate: Mandate::for_task("finish paused work", "user"),
        policy_version: 1,
        device_id: None,
        project_id: None,
        skill_id: None,
        bot_id: None,
        memory_mode: Default::default(),
        created_at: Utc::now(),
        ended_at: None,
    };
    let run = Run {
        id: RunId::new(),
        task_id: task.id,
        state: RunState::Paused,
        model: Some("mock/test".to_owned()),
        started_at: Utc::now(),
        ended_at: None,
        report: None,
    };
    let (task, run) = harness
        .store
        .create_task_with_run(task, run)
        .await
        .expect("task");

    let report = harness.engine.recover_interrupted_runs().await;
    assert_eq!(report.deferred_tasks, 1, "{report:?}");
    assert_eq!(report.resumed_tasks, 0, "{report:?}");
    let paused = harness
        .store
        .get_task(task.id)
        .await
        .expect("task")
        .expect("task exists");
    assert_eq!(paused.state, TaskState::Paused);
    assert_eq!(
        harness.store.list_runs(task.id).await.expect("runs").len(),
        1
    );

    let resumed = harness.engine.resume_task(task.id).await.expect("resume");
    assert_eq!(resumed.state, TaskState::Running);
    let runs = harness.store.list_runs(task.id).await.expect("runs");
    assert_eq!(runs.len(), 2, "resume after restart appends a run");
    let old = runs
        .iter()
        .find(|candidate| candidate.id == run.id)
        .unwrap();
    assert_eq!(old.state, RunState::Cancelled);
    wait_task_state(&harness.store, task.id, TaskState::Done).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recovery_keeps_device_blocked_work_for_the_queue() {
    let provider = Arc::new(MockProvider::scripted(vec![vec![
        CompletionEvent::TextDelta("resumed".to_owned()),
        CompletionEvent::Done,
    ]]));
    let harness = build_harness(provider, "mock").await;
    let device = Device {
        id: DeviceId::new(),
        workspace_id: harness.workspace,
        name: "recovery-device".to_owned(),
        platform: "linux".to_owned(),
        public_key: String::new(),
        capabilities: Vec::new(),
        status: DeviceStatus::Offline,
        last_seen_at: None,
        max_concurrent_tasks: 1,
        max_daily_tasks: 0,
    };
    harness
        .store
        .register_device(device.clone())
        .await
        .expect("device");
    let task = Task {
        id: TaskId::new(),
        workspace_id: harness.workspace,
        thread_id: None,
        title: "Device recovered".to_owned(),
        state: TaskState::Blocked,
        mandate: Mandate::for_task("run on the device", "user"),
        policy_version: 1,
        device_id: Some(device.id),
        project_id: None,
        skill_id: None,
        bot_id: None,
        memory_mode: Default::default(),
        created_at: Utc::now(),
        ended_at: None,
    };
    let run = Run {
        id: RunId::new(),
        task_id: task.id,
        state: RunState::Starting,
        model: Some("mock/test".to_owned()),
        started_at: Utc::now(),
        ended_at: None,
        report: None,
    };
    let (task, run) = harness
        .store
        .create_task_with_run(task, run)
        .await
        .expect("task");

    let report = harness.engine.recover_interrupted_runs().await;
    assert_eq!(report.requeued_device_tasks, 1, "{report:?}");
    assert_eq!(report.resumed_tasks, 0, "{report:?}");
    let stored = harness
        .store
        .get_task(task.id)
        .await
        .expect("task")
        .expect("task exists");
    assert_eq!(stored.state, TaskState::Blocked);
    let old = harness
        .store
        .get_run(run.id)
        .await
        .expect("run")
        .expect("run exists");
    assert_eq!(old.state, RunState::Cancelled);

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
    assert_eq!(resumed, vec![task.id]);
    wait_task_state(&harness.store, task.id, TaskState::Done).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn device_offline_blocks_then_heartbeat_resumes() {
    let provider = Arc::new(MockProvider::scripted(vec![vec![
        CompletionEvent::TextDelta("ran on device".to_owned()),
        CompletionEvent::Done,
    ]]));
    let harness = build_harness(provider, "mock").await;

    let device = Device {
        id: DeviceId::new(),
        workspace_id: harness.workspace,
        name: "chaos-builder".to_owned(),
        platform: "linux".to_owned(),
        public_key: String::new(),
        capabilities: vec!["shell".to_owned()],
        status: DeviceStatus::Offline,
        last_seen_at: Some(Utc::now()),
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

    let notifications = harness
        .store
        .list_notifications(harness.workspace, true)
        .await
        .expect("notifications");
    assert!(
        notifications.iter().any(|notification| {
            notification
                .payload
                .get("task_id")
                .and_then(|id| id.as_str().map(str::to_owned))
                == Some(created.task.id.to_string())
        }),
        "blocked task must leave a notification"
    );

    // Heartbeat: the device comes back online and its blocked task resumes on
    // a fresh run.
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
    // A repeated heartbeat is a no-op.
    assert!(
        harness
            .engine
            .resume_device_tasks(device.id)
            .await
            .expect("idempotent resume")
            .is_empty()
    );
}

struct RateLimitOnce {
    attempts: AtomicU32,
}

#[async_trait]
impl ModelProvider for RateLimitOnce {
    fn id(&self) -> &str {
        "ratelimit"
    }

    async fn stream(
        &self,
        _request: CompletionRequest,
    ) -> Result<BoxStream<'static, Result<CompletionEvent, ModelError>>, ModelError> {
        if self.attempts.fetch_add(1, Ordering::SeqCst) == 0 {
            return Err(ModelError::RateLimited {
                message: "429 too many requests".to_owned(),
                retry_after_ms: Some(1),
            });
        }
        Ok(futures::stream::iter(vec![
            Ok(CompletionEvent::TextDelta("done".to_owned())),
            Ok(CompletionEvent::Done),
        ])
        .boxed())
    }

    async fn embed(&self, _request: EmbeddingRequest) -> Result<Vec<Vec<f32>>, ModelError> {
        Ok(Vec::new())
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn model_rate_limit_retries_then_completes() {
    let provider = Arc::new(RateLimitOnce {
        attempts: AtomicU32::new(0),
    });
    let harness = build_harness_full(
        provider.clone(),
        "ratelimit",
        |gateway| {
            gateway.set_retry_config(RetryConfig {
                max_attempts: 2,
                base_backoff_ms: 10,
                max_backoff_ms: 10,
                jitter_ms: 0,
            });
        },
        |_| {},
    )
    .await;

    let created = harness
        .engine
        .create_task(request("Rate limited", "Rate limited"))
        .await
        .expect("create");
    wait_task_state(&harness.store, created.task.id, TaskState::Done).await;

    assert!(
        provider.attempts.load(Ordering::SeqCst) >= 2,
        "gateway must retry the 429 at least once"
    );
    let metrics = harness.engine.metrics_snapshot().await;
    assert_eq!(metrics.runs_completed, 1, "{metrics:?}");
    assert_eq!(
        metrics.model_errors, 0,
        "a gateway-internal retry must not surface as an engine model error"
    );
}

struct HangProvider;

#[async_trait]
impl ModelProvider for HangProvider {
    fn id(&self) -> &str {
        "hang"
    }

    async fn stream(
        &self,
        _request: CompletionRequest,
    ) -> Result<BoxStream<'static, Result<CompletionEvent, ModelError>>, ModelError> {
        // The first stream item never resolves; the engine's run deadline must
        // win the select and drop this future.
        Ok(futures::stream::once(async {
            tokio::time::sleep(Duration::from_secs(60)).await;
            Ok(CompletionEvent::Done)
        })
        .boxed())
    }

    async fn embed(&self, _request: EmbeddingRequest) -> Result<Vec<Vec<f32>>, ModelError> {
        Ok(Vec::new())
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn model_hang_hits_run_timeout_and_fails_cleanly() {
    let provider = Arc::new(HangProvider);
    let harness = build_harness_with(provider, "hang", |config| {
        config.run_timeout = Duration::from_millis(300);
        config.max_steps = 3;
    })
    .await;

    let created = harness
        .engine
        .create_task(request("Hanging model", "Hanging model"))
        .await
        .expect("create");

    let (task, runs) = wait_task_settled(&harness.store, created.task.id).await;
    assert_ne!(task.state, TaskState::Running, "{task:?}");
    assert!(
        matches!(
            task.state,
            TaskState::Blocked | TaskState::Failed | TaskState::Cancelled
        ),
        "unexpected terminal state {:?}",
        task.state
    );
    assert!(
        runs.iter()
            .any(|run| matches!(run.state, RunState::Failed | RunState::Cancelled)),
        "hung run must be failed or cancelled: {runs:?}"
    );

    let report = harness.store.integrity_check().await.expect("integrity");
    assert!(report.ok, "store must stay intact: {report:?}");

    let notifications = harness
        .store
        .list_notifications(harness.workspace, true)
        .await
        .expect("notifications");
    assert!(
        notifications.iter().any(|notification| {
            notification
                .payload
                .get("task_id")
                .and_then(|id| id.as_str().map(str::to_owned))
                == Some(created.task.id.to_string())
                && (notification.body.contains("timed out")
                    || notification.title.contains("Task blocked"))
        }),
        "timed-out run must leave a failure notification: {notifications:?}"
    );

    let metrics = harness.engine.metrics_snapshot().await;
    assert!(metrics.runs_failed >= 1, "{metrics:?}");
    assert!(metrics.model_errors >= 1, "{metrics:?}");
}

fn inbound(external_id: &str, thread: &str, text: &str) -> InboundEvent {
    InboundEvent {
        workspace_id: None,
        channel: ChannelKind::Cli,
        external_id: external_id.to_owned(),
        thread_external_id: thread.to_owned(),
        actor: Some("alice".to_owned()),
        text: text.to_owned(),
        metadata: json!({}),
        trust: None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn duplicate_inbound_is_not_spawned_twice() {
    let accept = vec![
        CompletionEvent::TextDelta(r#"{"decision":"accept","title":"Fix CI"}"#.to_owned()),
        CompletionEvent::Done,
    ];
    let router = Arc::new(MockProvider::scripted_with_id(
        "router",
        vec![accept.clone(), accept],
    ));
    let worker = Arc::new(MockProvider::new("worker"));
    let harness = build_harness_full(
        router,
        "router",
        {
            let worker = Arc::clone(&worker);
            move |gateway| {
                gateway.register_provider(worker);
                gateway.register_model("worker", test_spec());
                gateway.set_role_model(Role::Router, "router/test");
            }
        },
        |config| {
            config.worker_model = Some("worker/test".to_owned());
        },
    )
    .await;

    let event = inbound("msg-dup-1", "thread-dup", "please fix CI");
    let first = harness
        .engine
        .submit_inbound(event.clone())
        .await
        .expect("first inbound");
    assert!(first.accepted);
    assert_eq!(first.disposition, "queued");

    let second = harness
        .engine
        .submit_inbound(event)
        .await
        .expect("duplicate inbound");
    assert!(!second.accepted);
    assert_eq!(second.disposition, "duplicate");
    assert!(second.task_id.is_none());

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let task = loop {
        let tasks = harness
            .store
            .list_tasks(harness.workspace, None, 100)
            .await
            .expect("tasks");
        if let Some(task) = tasks.first() {
            assert_eq!(tasks.len(), 1, "duplicate inbound must not create a task");
            break task.clone();
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "first inbound must create a task"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    };

    let threads = harness
        .store
        .list_threads(harness.workspace)
        .await
        .expect("threads");
    assert_eq!(threads.len(), 1);
    let triggers = harness
        .store
        .list_triggers(threads[0].id)
        .await
        .expect("triggers");
    assert_eq!(triggers.len(), 1, "duplicate trigger must be deduped");

    wait_task_state(&harness.store, task.id, TaskState::Done).await;
}
