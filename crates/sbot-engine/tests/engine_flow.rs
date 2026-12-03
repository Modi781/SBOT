//! End-to-end engine tests against an in-memory store, the builtin tool set,
//! the default policy and a scripted mock model.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::Utc;
use futures::StreamExt;
use futures::stream::BoxStream;
use serde_json::json;
use tempfile::TempDir;

use sbot_domain::{
    Approval, ApprovalDecision, ApprovalState, EventKind, Memory, MemoryId, MemoryKind,
    MemoryScope, MemorySource, MemoryState, MemoryTier, Notification, NotificationCategory,
    RiskLevel, RunState, Sensitivity, Task, TaskId, TaskState, UndoState, WorkspaceId,
};
use sbot_engine::{CreateTaskRequest, Engine, EngineApi, EngineConfig, EngineDeps};
use sbot_memory::{MemoryPort, MemoryService, MemorySettings, StoreMemoryRepository};
use sbot_model::{
    Capabilities, ChatRole, CompletionEvent, CompletionRequest, EmbeddingRequest, Gateway,
    MockProvider, ModelError, ModelProvider, ModelSpec, ToolCall,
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
    }
}

struct Harness {
    engine: Arc<Engine>,
    store: Arc<Store>,
    workspace: WorkspaceId,
    _dir: TempDir,
}

async fn build_harness(provider: Arc<dyn ModelProvider>, provider_id: &str) -> Harness {
    let dir = TempDir::new().expect("tempdir");
    let store = Arc::new(Store::open_in_memory().expect("store"));

    let mut gateway = Gateway::empty();
    gateway.register_provider(provider);
    gateway.register_model(provider_id, test_spec());
    let gateway = Arc::new(gateway);

    let memory: Arc<dyn MemoryPort> = Arc::new(MemoryService::new(
        Arc::new(StoreMemoryRepository::new(Arc::clone(&store))),
        MemorySettings::default(),
    ));

    let engine = Engine::new(
        EngineDeps {
            store: Arc::clone(&store),
            gateway,
            tools: Arc::new(ToolRegistry::builtin()),
            policy: Arc::new(PolicyEngine::from_default_toml().expect("policy")),
            memory,
        },
        EngineConfig {
            workspace_root: dir.path().to_path_buf(),
            worker_model: Some(format!("{provider_id}/test")),
            ..Default::default()
        },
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
        workspace_id: None,
        title: title.to_owned(),
        input: input.to_owned(),
        autonomy: None,
        risk_ceiling: None,
        idempotency_key: None,
        thread_id: None,
    }
}

fn shell_call(id: &str, command: &str) -> ToolCall {
    ToolCall {
        id: id.to_owned(),
        name: "shell.exec".to_owned(),
        arguments: json!({ "command": command }),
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
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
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
