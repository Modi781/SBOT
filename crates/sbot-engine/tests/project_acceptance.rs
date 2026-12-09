//! M2-G4 project acceptance gate.
//!
//! End-to-end checks against an in-memory store and the scripted mock model:
//! a project's memory partition is recalled across tasks inside that project,
//! stays isolated from workspace tasks and from other projects, and archiving /
//! restoring a project preserves tasks, memories and attribution while gating
//! new work.

use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use tempfile::TempDir;

use sbot_domain::{
    AutonomyLevel, ContextPack, ContextPackId, ContextPackState, Memory, MemoryId, MemoryKind,
    MemoryScope, MemorySource, MemoryState, MemoryTier, Project, ProjectId, ProjectItemKind,
    ProjectPolicy, ProjectStatus, RiskLevel, Sensitivity, Task, TaskId, TaskState, WorkspaceId,
};
use sbot_engine::{CreateTaskRequest, Engine, EngineApi, EngineConfig, EngineDeps, EngineError};
use sbot_memory::{MemoryPort, MemoryService, MemorySettings, StoreMemoryRepository};
use sbot_model::{
    Capabilities, ChatRole, CompletionEvent, Gateway, MockProvider, ModelProvider, ModelSpec,
};
use sbot_policy::PolicyEngine;
use sbot_store::Store;
use sbot_tools::ToolRegistry;

/// A project fact stated in task A and expected in later project tasks.
const PROJECT_SENTENCE: &str = "Remember the ORBITAL launch code is BLUE-FALCON";
const PROJECT_INPUT: &str = PROJECT_SENTENCE;
/// Every term must prefix-match the stored memory: the store turns user text
/// into an FTS5 AND query.
const PROJECT_QUERY_TITLE: &str = "ORBITAL";
const PROJECT_QUERY_INPUT: &str = "ORBITAL launch code?";
/// A second project's fact, deliberately close in wording.
const OTHER_SENTENCE: &str = "Remember the ORBITAL launch code is RED-DRAGON";
/// Archive/restore fixture.
const ARCHIVE_SENTENCE: &str = "Remember the ATLAS launch code is GREEN-COMET";

const WAIT_DEADLINE: Duration = Duration::from_secs(30);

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

            model_gateway: Arc::new(sbot_engine::ModelGatewayService::empty(store.clone())),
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

/// A test-side memory service over the same store as the engine.
fn memory_service(store: &Arc<Store>) -> MemoryService<StoreMemoryRepository> {
    MemoryService::new(
        Arc::new(StoreMemoryRepository::new(Arc::clone(store))),
        MemorySettings::default(),
    )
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

fn project_fixture(workspace: WorkspaceId, name: &str) -> Project {
    let now = Utc::now();
    Project {
        id: ProjectId::new(),
        workspace_id: workspace,
        name: name.to_owned(),
        goal: Some(format!("{name} goal")),
        status: ProjectStatus::Active,
        policy: ProjectPolicy {
            autonomy: Some(AutonomyLevel::L2),
            risk_ceiling: Some(RiskLevel::R1),
            memory_scope: Some("project".to_owned()),
        },
        members: Vec::new(),
        created_by: "tester".to_owned(),
        created_at: now,
        updated_at: now,
    }
}

fn project_memory(
    workspace: WorkspaceId,
    project: ProjectId,
    title: &str,
    content: &str,
) -> Memory {
    Memory {
        id: MemoryId::new(),
        workspace_id: workspace,
        project_id: Some(project),
        scope: MemoryScope::Project,
        scope_id: project.to_string(),
        tier: MemoryTier::Semantic,
        kind: MemoryKind::Fact,
        title: title.to_owned(),
        content: content.to_owned(),
        source: MemorySource::User,
        source_ref: Some("seed".to_owned()),
        confidence: 0.9,
        sensitivity: Sensitivity::Internal,
        state: MemoryState::Active,
        pinned: false,
        superseded_by: None,
        valid_from: Some(Utc::now()),
        valid_to: None,
        created_at: Utc::now(),
        updated_at: Utc::now(),
    }
}

fn context_pack(workspace: WorkspaceId, name: &str) -> ContextPack {
    ContextPack {
        id: ContextPackId::new(),
        workspace_id: workspace,
        task_id: None,
        name: Some(name.to_owned()),
        sources: Vec::new(),
        state: ContextPackState::Active,
        created_at: Utc::now(),
    }
}

/// One scripted worker response.
fn done() -> Vec<CompletionEvent> {
    vec![
        CompletionEvent::TextDelta("done".to_owned()),
        CompletionEvent::Done,
    ]
}

async fn wait_task_state(store: &Store, task_id: TaskId, target: TaskState) -> Task {
    let deadline = tokio::time::Instant::now() + WAIT_DEADLINE;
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

/// Extraction runs after the task is marked done, so poll for the candidate.
async fn wait_project_candidate(
    store: &Store,
    workspace: WorkspaceId,
    project: ProjectId,
    needle: &str,
) -> Memory {
    let deadline = tokio::time::Instant::now() + WAIT_DEADLINE;
    loop {
        let candidates = store
            .list_project_memories(workspace, project, Some(&[MemoryState::Candidate]))
            .await
            .expect("project candidates");
        if let Some(candidate) = candidates
            .into_iter()
            .find(|memory| memory.content.contains(needle))
        {
            return candidate;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for a project candidate containing {needle}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// System prompt of the most recent worker request.
fn last_system_prompt(provider: &MockProvider) -> String {
    let requests = provider.requests();
    let request = requests.last().expect("at least one model request");
    let system: Vec<String> = request
        .messages
        .iter()
        .filter(|message| message.role == ChatRole::System)
        .map(|message| message.content_text().to_owned())
        .collect();
    assert!(
        !system.is_empty(),
        "the worker request must carry a system message"
    );
    system.join("\n")
}

/// Slice out the first block delimited by `open`/`close` in `prompt`.
fn block<'a>(prompt: &'a str, open: &str, close: &str) -> Option<&'a str> {
    let start = prompt.find(open)?;
    let tail = &prompt[start..];
    let end = tail.find(close)? + close.len();
    Some(&tail[..end])
}

async fn create_project_task(
    harness: &Harness,
    project: ProjectId,
    title: &str,
    input: &str,
) -> TaskId {
    let mut create = request(title, input);
    create.project_id = Some(project);
    harness
        .engine
        .create_task(create)
        .await
        .expect("create project task")
        .task
        .id
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn project_cross_task_recall_and_isolation() {
    let provider = Arc::new(MockProvider::scripted(vec![done(), done(), done(), done()]));
    let harness = build_harness(provider.clone(), "mock").await;
    let service = memory_service(&harness.store);

    let project = harness
        .store
        .create_project(project_fixture(harness.workspace, "Orbital"))
        .await
        .expect("project");
    let other_project = harness
        .store
        .create_project(project_fixture(harness.workspace, "Lunar"))
        .await
        .expect("other project");

    // Task A states a fact; the project task extracts it into the project
    // partition as a candidate.
    let task_a = create_project_task(&harness, project.id, "Orbital memory", PROJECT_INPUT).await;
    wait_task_state(&harness.store, task_a, TaskState::Done).await;

    let candidate =
        wait_project_candidate(&harness.store, harness.workspace, project.id, "BLUE-FALCON").await;
    assert_eq!(candidate.state, MemoryState::Candidate);
    assert_eq!(candidate.scope, MemoryScope::Project);
    assert_eq!(candidate.project_id, Some(project.id));
    assert_eq!(candidate.scope_id, project.id.to_string());

    // An explicit review makes the candidate recallable.
    let outcome = service
        .review_candidate(candidate.id, true, "tester")
        .await
        .expect("approve candidate");
    assert_eq!(outcome.memory.state, MemoryState::Active);
    let memory = harness
        .store
        .get_memory(candidate.id)
        .await
        .expect("get memory")
        .expect("memory exists");
    assert_eq!(memory.state, MemoryState::Active);
    assert!(memory.content.contains("BLUE-FALCON"));

    // Task B in the same project recalls the fact across tasks.
    let task_b = create_project_task(
        &harness,
        project.id,
        PROJECT_QUERY_TITLE,
        PROJECT_QUERY_INPUT,
    )
    .await;
    wait_task_state(&harness.store, task_b, TaskState::Done).await;

    let system = last_system_prompt(&provider);
    assert!(
        system.contains("BLUE-FALCON"),
        "cross-task project recall must inject the prior fact: {system}"
    );
    let memory_block =
        block(&system, "<memory trust=", "</memory>").expect("recall memory block present");
    assert!(
        memory_block.contains(&format!("<recall id=\"{}\"", memory.id)),
        "the recall block must carry the project memory id: {memory_block}"
    );
    assert!(
        memory_block.contains("BLUE-FALCON"),
        "the recall block must carry the project fact: {memory_block}"
    );

    // A workspace task with the same query stays outside the partition.
    let created = harness
        .engine
        .create_task(request(PROJECT_QUERY_TITLE, PROJECT_QUERY_INPUT))
        .await
        .expect("create workspace task");
    wait_task_state(&harness.store, created.task.id, TaskState::Done).await;
    let system = last_system_prompt(&provider);
    assert!(
        !system.contains("BLUE-FALCON"),
        "a workspace task must not receive project memory: {system}"
    );
    assert!(
        !system.contains(&format!("id=\"{}\"", memory.id)),
        "a workspace task must not receive the project memory id: {system}"
    );

    // A second project with a similar fact only sees its own memory.
    let other_memory = project_memory(
        harness.workspace,
        other_project.id,
        "Lunar launch code",
        OTHER_SENTENCE,
    );
    service
        .remember(other_memory.clone())
        .await
        .expect("seed other project memory");
    let task_other = create_project_task(
        &harness,
        other_project.id,
        PROJECT_QUERY_TITLE,
        PROJECT_QUERY_INPUT,
    )
    .await;
    wait_task_state(&harness.store, task_other, TaskState::Done).await;

    let system = last_system_prompt(&provider);
    assert!(
        system.contains(&format!("<recall id=\"{}\"", other_memory.id)),
        "the other project must recall its own memory: {system}"
    );
    assert!(
        system.contains("RED-DRAGON"),
        "the other project's fact must reach the prompt: {system}"
    );
    assert!(
        !system.contains("BLUE-FALCON"),
        "cross-project recall must stay isolated: {system}"
    );
    assert!(
        !system.contains(&format!("id=\"{}\"", memory.id)),
        "another project must not receive the first project's memory id: {system}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn archive_restore_preserves_project_data() {
    let provider = Arc::new(MockProvider::scripted(vec![done(), done()]));
    let harness = build_harness(provider, "mock").await;
    let service = memory_service(&harness.store);

    let project = harness
        .store
        .create_project(project_fixture(harness.workspace, "Atlas archive"))
        .await
        .expect("project");
    let pack = harness
        .store
        .create_context_pack(context_pack(harness.workspace, "Atlas archive pack"))
        .await
        .expect("context pack");

    let mut create = request("Atlas memory", ARCHIVE_SENTENCE);
    create.project_id = Some(project.id);
    create.context_pack_id = Some(pack.id);
    let created = harness
        .engine
        .create_task(create)
        .await
        .expect("create task T");
    let task = wait_task_state(&harness.store, created.task.id, TaskState::Done).await;
    assert_eq!(task.project_id, Some(project.id));

    let candidate =
        wait_project_candidate(&harness.store, harness.workspace, project.id, "GREEN-COMET").await;
    let outcome = service
        .review_candidate(candidate.id, true, "tester")
        .await
        .expect("approve project memory");
    let memory = outcome.memory;
    assert_eq!(memory.state, MemoryState::Active);
    assert_eq!(memory.project_id, Some(project.id));

    // Task and context pack attribution are part of the project aggregate.
    let task_items = harness
        .store
        .list_project_items(project.id, Some(ProjectItemKind::Task))
        .await
        .expect("task items");
    assert!(
        task_items
            .iter()
            .any(|item| item.item_id == task.id.to_string()),
        "the task must stay attributed to its project: {task_items:?}"
    );
    let pack_items = harness
        .store
        .list_project_items(project.id, Some(ProjectItemKind::ContextPack))
        .await
        .expect("context pack items");
    assert!(
        pack_items
            .iter()
            .any(|item| item.item_id == pack.id.to_string()),
        "the context pack must stay attributed to its project: {pack_items:?}"
    );

    // Archive only changes the status; data stays readable.
    let archived = harness
        .store
        .set_project_status(project.id, ProjectStatus::Archived)
        .await
        .expect("archive project");
    assert_eq!(archived.status, ProjectStatus::Archived);
    assert_eq!(
        harness
            .store
            .get_project(project.id)
            .await
            .expect("get project")
            .expect("project exists")
            .status,
        ProjectStatus::Archived
    );
    let stored_task = harness
        .store
        .get_task(task.id)
        .await
        .expect("get task")
        .expect("task exists");
    assert_eq!(stored_task.state, TaskState::Done);
    assert_eq!(stored_task.project_id, Some(project.id));
    let stored_memory = harness
        .store
        .get_memory(memory.id)
        .await
        .expect("get memory")
        .expect("memory exists");
    assert_eq!(stored_memory.state, MemoryState::Active);
    assert_eq!(stored_memory.content, memory.content);
    assert_eq!(stored_memory.project_id, Some(project.id));

    // An archived project rejects new work.
    let mut blocked = request("Atlas blocked", "This task must be rejected");
    blocked.project_id = Some(project.id);
    let error = harness.engine.create_task(blocked).await.unwrap_err();
    assert!(
        matches!(error, EngineError::Validation(_)),
        "archived projects reject new tasks: {error:?}"
    );

    // The project overview sources remain complete while archived.
    let tasks = harness
        .store
        .list_tasks_by_project(project.id, 50)
        .await
        .expect("project tasks");
    assert!(
        tasks.iter().any(|task| task.id == stored_task.id),
        "archiving must not drop the project task: {tasks:?}"
    );
    let memories = harness
        .store
        .list_project_memories(harness.workspace, project.id, None)
        .await
        .expect("project memories");
    assert!(
        memories.iter().any(|memory| memory.id == stored_memory.id),
        "archiving must not drop the project memory: {memories:?}"
    );
    let items = harness
        .store
        .list_project_items(project.id, None)
        .await
        .expect("project items");
    assert!(
        items.iter().any(|item| item.item_id == task.id.to_string()),
        "archiving must not drop project items: {items:?}"
    );

    // Restore makes the project writable again.
    let restored = harness
        .store
        .set_project_status(project.id, ProjectStatus::Active)
        .await
        .expect("restore project");
    assert_eq!(restored.status, ProjectStatus::Active);

    let task2 = create_project_task(
        &harness,
        project.id,
        "Atlas follow-up",
        "Continue the ATLAS project work",
    )
    .await;
    let task2 = wait_task_state(&harness.store, task2, TaskState::Done).await;
    assert_eq!(task2.project_id, Some(project.id));

    // Every row survives the archive/restore round trip.
    for task_id in [task.id, task2.id] {
        assert!(
            harness
                .store
                .get_task(task_id)
                .await
                .expect("get task")
                .is_some(),
            "task {task_id} must stay readable after restore"
        );
    }
    assert!(
        harness
            .store
            .get_memory(memory.id)
            .await
            .expect("get memory")
            .is_some(),
        "the project memory must stay readable after restore"
    );
    let tasks = harness
        .store
        .list_tasks_by_project(project.id, 50)
        .await
        .expect("project tasks after restore");
    assert!(tasks.iter().any(|task| task.id == stored_task.id));
    assert!(tasks.iter().any(|task| task.id == task2.id));
    let memories = harness
        .store
        .list_project_memories(harness.workspace, project.id, None)
        .await
        .expect("project memories after restore");
    assert!(
        memories.iter().any(|entry| entry.id == stored_memory.id),
        "the project memory must stay in the project partition"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn project_archive_does_not_leak_or_mutate_other_projects() {
    let provider = Arc::new(MockProvider::scripted(vec![done(), done(), done()]));
    let harness = build_harness(provider, "mock").await;

    let first = harness
        .store
        .create_project(project_fixture(harness.workspace, "First project"))
        .await
        .expect("first project");
    let second = harness
        .store
        .create_project(project_fixture(harness.workspace, "Second project"))
        .await
        .expect("second project");

    let first_task =
        create_project_task(&harness, first.id, "First task", "First project work").await;
    wait_task_state(&harness.store, first_task, TaskState::Done).await;
    let second_task =
        create_project_task(&harness, second.id, "Second task", "Second project work").await;
    wait_task_state(&harness.store, second_task, TaskState::Done).await;

    harness
        .store
        .set_project_status(first.id, ProjectStatus::Archived)
        .await
        .expect("archive first project");
    assert_eq!(
        harness
            .store
            .get_project(first.id)
            .await
            .expect("first project")
            .expect("first project exists")
            .status,
        ProjectStatus::Archived
    );
    assert_eq!(
        harness
            .store
            .get_project(second.id)
            .await
            .expect("second project")
            .expect("second project exists")
            .status,
        ProjectStatus::Active
    );

    // The first project keeps its history but refuses new work.
    let first_tasks = harness
        .store
        .list_tasks_by_project(first.id, 50)
        .await
        .expect("first tasks");
    assert!(first_tasks.iter().any(|task| task.id == first_task));
    let mut blocked = request("Blocked task", "Must not be created");
    blocked.project_id = Some(first.id);
    assert!(matches!(
        harness.engine.create_task(blocked).await.unwrap_err(),
        EngineError::Validation(_)
    ));

    // The second project is unaffected and still accepts tasks.
    let second_tasks = harness
        .store
        .list_tasks_by_project(second.id, 50)
        .await
        .expect("second tasks");
    assert!(second_tasks.iter().any(|task| task.id == second_task));

    let follow_up = create_project_task(
        &harness,
        second.id,
        "Second follow-up",
        "Second project follow-up",
    )
    .await;
    wait_task_state(&harness.store, follow_up, TaskState::Done).await;
    let second_tasks = harness
        .store
        .list_tasks_by_project(second.id, 50)
        .await
        .expect("second tasks after follow-up");
    assert!(second_tasks.iter().any(|task| task.id == second_task));
    assert!(second_tasks.iter().any(|task| task.id == follow_up));
    let first_tasks = harness
        .store
        .list_tasks_by_project(first.id, 50)
        .await
        .expect("first tasks after second project work");
    assert!(
        !first_tasks.iter().any(|task| task.id == follow_up),
        "work in another project must not be attributed to the archived project"
    );
}
