//! M1-H9 memory acceptance gate.
//!
//! End-to-end checks against the in-memory store and the scripted mock model:
//! cross-task recall of a reviewed conclusion, non-recall after deletion,
//! traceable context-pack citations, and the candidate review / core
//! promotion workflow.

use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use tempfile::TempDir;

use sbot_domain::{
    AutonomyLevel, ContextPack, ContextPackId, ContextPackState, ContextSource, ContextSourceKind,
    EventKind, Memory, MemoryScope, MemorySource, MemoryState, MemoryTier, Project, ProjectId,
    ProjectPolicy, ProjectStatus, RiskLevel, Sensitivity, Task, TaskId, TaskState, WorkspaceId,
};
use sbot_engine::{CreateTaskRequest, Engine, EngineApi, EngineConfig, EngineDeps};
use sbot_memory::{MemoryPort, MemoryService, MemorySettings, StoreMemoryRepository};
use sbot_model::{
    Capabilities, ChatRole, CompletionEvent, Gateway, MockProvider, ModelProvider, ModelSpec,
};
use sbot_policy::PolicyEngine;
use sbot_store::Store;
use sbot_tools::ToolRegistry;

/// The conclusion produced in one task and reused by a later task.
const RECALL_SENTENCE: &str = "PROJECT-PHOENIX launch date is Friday.";
/// The explicit-memory sentence that seeds the candidate memory.
const RECALL_INPUT: &str = "Remember the PROJECT-PHOENIX launch date is Friday.";
/// Recall query. Every term must prefix-match the stored memory: the store
/// turns user text into an FTS5 AND query.
const RECALL_QUERY_TITLE: &str = "Phoenix";
const RECALL_QUERY_INPUT: &str = "PROJECT-PHOENIX launch date?";
/// A stable preference used by the governance test.
const CORE_SENTENCE: &str = "Always use the staging database for tests.";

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
    dir: TempDir,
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
        dir,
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
    tier: MemoryTier,
    title: &str,
    content: &str,
) -> Memory {
    Memory {
        id: sbot_domain::MemoryId::new(),
        workspace_id: workspace,
        project_id: Some(project),
        scope: MemoryScope::Project,
        scope_id: project.to_string(),
        tier,
        kind: sbot_domain::MemoryKind::Fact,
        title: title.to_owned(),
        content: content.to_owned(),
        source: MemorySource::User,
        source_ref: Some("seed".to_owned()),
        confidence: 0.9,
        sensitivity: Sensitivity::Internal,
        state: MemoryState::Active,
        pinned: tier == MemoryTier::Core,
        superseded_by: None,
        valid_from: Some(Utc::now()),
        valid_to: None,
        created_at: Utc::now(),
        updated_at: Utc::now(),
    }
}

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
async fn wait_candidate(store: &Store, workspace: WorkspaceId, needle: &str) -> Memory {
    let deadline = tokio::time::Instant::now() + WAIT_DEADLINE;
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

fn context_pack(workspace: WorkspaceId, sources: Vec<ContextSource>) -> ContextPack {
    ContextPack {
        id: ContextPackId::new(),
        workspace_id: workspace,
        task_id: None,
        name: Some("Acceptance pack".to_owned()),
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
async fn cross_task_recall_uses_a_prior_conclusion() {
    let provider = Arc::new(MockProvider::scripted(vec![
        vec![
            CompletionEvent::TextDelta(RECALL_INPUT.to_owned()),
            CompletionEvent::Done,
        ],
        vec![
            CompletionEvent::TextDelta("done".to_owned()),
            CompletionEvent::Done,
        ],
    ]));
    let harness = build_harness(provider.clone(), "mock").await;
    let service = memory_service(&harness.store);

    // Task A states the conclusion; the engine extracts it as a candidate.
    let created = harness
        .engine
        .create_task(request("Phoenix", RECALL_INPUT))
        .await
        .expect("create task A");
    wait_task_state(&harness.store, created.task.id, TaskState::Done).await;

    let candidate = wait_candidate(&harness.store, harness.workspace, "PROJECT-PHOENIX").await;
    assert_eq!(candidate.state, MemoryState::Candidate);
    assert!(
        candidate.content.contains(RECALL_SENTENCE),
        "candidate must carry the conclusion: {}",
        candidate.content
    );

    // An explicit review is what makes the candidate recallable.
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

    // Task B reuses the conclusion from the previous task through recall.
    let created = harness
        .engine
        .create_task(request(RECALL_QUERY_TITLE, RECALL_QUERY_INPUT))
        .await
        .expect("create task B");
    wait_task_state(&harness.store, created.task.id, TaskState::Done).await;

    let system = last_system_prompt(&provider);
    assert!(
        system.contains(RECALL_SENTENCE),
        "cross-task recall must inject the prior conclusion: {system}"
    );
    // Episodes also mention the previous task, so prove the sentence arrives
    // inside the memory block, keyed by the reviewed memory id.
    let memory_block =
        block(&system, "<memory trust=", "</memory>").expect("recall memory block present");
    assert!(
        memory_block.contains(&format!("<recall id=\"{}\"", memory.id)),
        "recall block must carry the memory id: {memory_block}"
    );
    assert!(
        memory_block.contains(RECALL_SENTENCE),
        "recall block must carry the conclusion: {memory_block}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deleted_memory_is_not_recalled() {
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
    let harness = build_harness(provider.clone(), "mock").await;
    let service = memory_service(&harness.store);

    // Task A's report summary stays "done" so the conclusion only lives in the
    // user input and the extracted memory, never in episodic summaries.
    let created = harness
        .engine
        .create_task(request(RECALL_QUERY_TITLE, RECALL_INPUT))
        .await
        .expect("create task A");
    wait_task_state(&harness.store, created.task.id, TaskState::Done).await;

    let candidate = wait_candidate(&harness.store, harness.workspace, "PROJECT-PHOENIX").await;
    let outcome = service
        .review_candidate(candidate.id, true, "tester")
        .await
        .expect("approve candidate");
    let memory = outcome.memory;
    assert_eq!(memory.state, MemoryState::Active);

    // The engine's recall query is "<title> <input>"; prove it retrieves the
    // memory while it exists, so the later absence is meaningful.
    let recall_query = format!("{RECALL_QUERY_TITLE} {RECALL_QUERY_INPUT}");
    let before = service
        .recall(harness.workspace, &recall_query, 2_400)
        .await;
    assert!(
        before
            .relevant
            .iter()
            .any(|entry| entry.memory.id == memory.id),
        "the query must recall the memory while it exists: {before:?}"
    );

    service.forget(memory.id).await.expect("forget memory");
    assert!(
        harness
            .store
            .get_memory(memory.id)
            .await
            .expect("get memory")
            .is_none(),
        "forget must hard-delete the memory row"
    );
    let after = service
        .recall(harness.workspace, &recall_query, 2_400)
        .await;
    assert!(
        after.is_empty(),
        "deleted memory must not be recalled: {after:?}"
    );

    let created = harness
        .engine
        .create_task(request(RECALL_QUERY_TITLE, RECALL_QUERY_INPUT))
        .await
        .expect("create task B");
    wait_task_state(&harness.store, created.task.id, TaskState::Done).await;

    let system = last_system_prompt(&provider);
    assert!(
        !system.contains(RECALL_SENTENCE),
        "deleted memory must not reach the system prompt: {system}"
    );
    assert!(
        !system.contains(&format!("id=\"{}\"", memory.id)),
        "the deleted memory id must not appear in the prompt"
    );
    // Episodic recall is still active and cites the previous task, but it must
    // not resurrect the deleted memory body.
    assert!(
        system.contains("Past episodes"),
        "episodic recall should remain active: {system}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn context_pack_citations_are_traceable() {
    let provider = Arc::new(MockProvider::scripted(vec![vec![
        CompletionEvent::TextDelta("done".to_owned()),
        CompletionEvent::Done,
    ]]));
    let harness = build_harness(provider.clone(), "mock").await;
    std::fs::write(
        harness.dir.path().join("notes.md"),
        format!("{RECALL_SENTENCE}\n"),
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

    let mut create = request("Use pack", "Use the attached notes");
    create.context_pack_id = Some(pack.id);
    let created = harness.engine.create_task(create).await.expect("create");
    wait_task_state(&harness.store, created.task.id, TaskState::Done).await;

    let system = last_system_prompt(&provider);
    assert!(
        system.contains("<context_pack"),
        "context pack block must be injected: {system}"
    );
    assert!(
        system.contains("[source: notes]"),
        "source label must appear next to the content: {system}"
    );
    assert!(
        system.contains(RECALL_SENTENCE),
        "context pack content must be injected: {system}"
    );

    let detail = harness
        .engine
        .task_detail(created.task.id)
        .await
        .expect("detail");
    let report = detail
        .runs
        .last()
        .expect("run")
        .report
        .as_ref()
        .expect("report");
    assert!(
        report.citations.iter().any(|citation| citation == "notes"),
        "the run report must cite the pack source: {:?}",
        report.citations
    );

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
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn candidate_review_and_core_promotion_are_operable() {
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
    let harness = build_harness(provider.clone(), "mock").await;
    let service = memory_service(&harness.store);

    let created = harness
        .engine
        .create_task(request("Conventions", CORE_SENTENCE))
        .await
        .expect("create task A");
    wait_task_state(&harness.store, created.task.id, TaskState::Done).await;

    let candidate = wait_candidate(&harness.store, harness.workspace, "staging database").await;
    assert_eq!(candidate.state, MemoryState::Candidate);
    assert_eq!(candidate.content, CORE_SENTENCE);

    let approved = service
        .review_candidate(candidate.id, true, "tester")
        .await
        .expect("approve candidate");
    assert_eq!(approved.memory.state, MemoryState::Active);

    let promoted = service
        .promote_to_core(candidate.id, "tester")
        .await
        .expect("promote to core");
    assert_eq!(promoted.memory.tier, MemoryTier::Core);
    assert!(promoted.memory.pinned);
    assert_eq!(promoted.memory.state, MemoryState::Active);

    let stored = harness
        .store
        .get_memory(candidate.id)
        .await
        .expect("get memory")
        .expect("memory exists");
    assert_eq!(stored.tier, MemoryTier::Core);
    assert!(stored.pinned);
    assert_eq!(stored.state, MemoryState::Active);
    assert_eq!(stored.content, CORE_SENTENCE);

    let versions = service
        .memory_versions(candidate.id, 10)
        .await
        .expect("memory versions");
    assert!(
        !versions.is_empty(),
        "review and promotion must record versions"
    );
    assert_eq!(versions[0].tier, MemoryTier::Core);
    assert!(versions[0].pinned);

    // Core memories are pinned to the fixed prompt region, independent of the
    // current query, so an unrelated task still receives the preference.
    let created = harness
        .engine
        .create_task(request("Unrelated", "What is two plus two?"))
        .await
        .expect("create task B");
    wait_task_state(&harness.store, created.task.id, TaskState::Done).await;

    let system = last_system_prompt(&provider);
    assert!(
        system.contains(&format!("<core id=\"{}\"", candidate.id)),
        "core memory must be injected with its id: {system}"
    );
    assert!(
        system.contains("staging database"),
        "core memory content must reach an unrelated task: {system}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn project_memory_recall_is_partitioned_to_the_project() {
    let provider = Arc::new(MockProvider::scripted(vec![
        vec![
            CompletionEvent::TextDelta("done".to_owned()),
            CompletionEvent::Done,
        ],
        vec![
            CompletionEvent::TextDelta("done".to_owned()),
            CompletionEvent::Done,
        ],
        vec![
            CompletionEvent::TextDelta("done".to_owned()),
            CompletionEvent::Done,
        ],
    ]));
    let harness = build_harness(provider.clone(), "mock").await;
    let service = memory_service(&harness.store);
    let project = harness
        .store
        .create_project(project_fixture(harness.workspace, "Atlas"))
        .await
        .expect("project");
    let other_project = harness
        .store
        .create_project(project_fixture(harness.workspace, "Borealis"))
        .await
        .expect("other project");

    let project_fact = project_memory(
        harness.workspace,
        project.id,
        MemoryTier::Semantic,
        "Atlas deploy window",
        "PROJECT-ATLAS deploy window is Friday at noon.",
    );
    let project_core = project_memory(
        harness.workspace,
        project.id,
        MemoryTier::Core,
        "Atlas staging policy",
        "PROJECT-ATLAS always uses the staging database.",
    );
    let other_fact = project_memory(
        harness.workspace,
        other_project.id,
        MemoryTier::Semantic,
        "Borealis note",
        "PROJECT-ATLAS deploy window belongs to another project.",
    );
    let workspace_fact = Memory {
        title: "Atlas workspace note".to_owned(),
        content: "PROJECT-ATLAS deploy window is a workspace-wide fact.".to_owned(),
        ..project_memory(
            harness.workspace,
            project.id,
            MemoryTier::Semantic,
            "seed",
            "seed",
        )
    };
    let workspace_fact = Memory {
        project_id: None,
        scope: MemoryScope::Workspace,
        scope_id: harness.workspace.to_string(),
        ..workspace_fact
    };
    for memory in [&project_fact, &project_core, &other_fact, &workspace_fact] {
        service.remember(memory.clone()).await.expect("remember");
    }

    let query = "PROJECT-ATLAS deploy window";
    let mut create = request("Atlas", query);
    create.project_id = Some(project.id);
    let created = harness.engine.create_task(create).await.expect("create");
    wait_task_state(&harness.store, created.task.id, TaskState::Done).await;

    let system = last_system_prompt(&provider);
    assert!(
        system.contains(&format!("<recall id=\"{}\"", project_fact.id)),
        "project memory must be recalled for a project task: {system}"
    );
    assert!(
        system.contains(&project_fact.content),
        "project memory content must reach the prompt: {system}"
    );
    assert!(
        system.contains(&format!("<core id=\"{}\"", project_core.id)),
        "project core memory must stay in the core block: {system}"
    );

    // A task outside the project gets workspace memory, never the partition.
    let created = harness
        .engine
        .create_task(request("Atlas", query))
        .await
        .expect("create workspace task");
    wait_task_state(&harness.store, created.task.id, TaskState::Done).await;
    let system = last_system_prompt(&provider);
    assert!(
        system.contains(&workspace_fact.content),
        "workspace memory must remain visible: {system}"
    );
    assert!(
        !system.contains(&project_fact.content),
        "a workspace task must not receive project memory: {system}"
    );
    assert!(
        !system.contains(&format!("id=\"{}\"", project_fact.id)),
        "a workspace task must not receive the project memory id: {system}"
    );
    assert!(
        !system.contains(&project_core.content),
        "a workspace task must not receive project core memory: {system}"
    );

    // Another project is isolated even with a matching query.
    let mut create = request("Atlas", query);
    create.project_id = Some(other_project.id);
    let created = harness.engine.create_task(create).await.expect("create");
    wait_task_state(&harness.store, created.task.id, TaskState::Done).await;
    let system = last_system_prompt(&provider);
    assert!(
        system.contains(&other_fact.content),
        "the other project's own memory should be recalled: {system}"
    );
    assert!(
        !system.contains(&project_fact.content),
        "cross-project recall must stay isolated: {system}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn project_task_extraction_writes_project_scope() {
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
        .create_project(project_fixture(harness.workspace, "Orion"))
        .await
        .expect("project");

    let mut create = request("Orion budget", "Remember the ORION budget is 42 dollars.");
    create.project_id = Some(project.id);
    let created = harness.engine.create_task(create).await.expect("create");
    wait_task_state(&harness.store, created.task.id, TaskState::Done).await;

    let candidate =
        wait_project_candidate(&harness.store, harness.workspace, project.id, "ORION").await;
    assert_eq!(candidate.state, MemoryState::Candidate);
    assert_eq!(candidate.scope, MemoryScope::Project);
    assert_eq!(candidate.project_id, Some(project.id));
    assert_eq!(candidate.scope_id, project.id.to_string());

    // A workspace task still extracts into the workspace partition.
    let created = harness
        .engine
        .create_task(request(
            "Vega budget",
            "Remember the VEGA budget is 9 dollars.",
        ))
        .await
        .expect("create workspace task");
    wait_task_state(&harness.store, created.task.id, TaskState::Done).await;

    let candidate = wait_candidate(&harness.store, harness.workspace, "VEGA").await;
    assert_eq!(candidate.state, MemoryState::Candidate);
    assert_eq!(candidate.scope, MemoryScope::Workspace);
    assert_eq!(candidate.project_id, None);
    assert_eq!(candidate.scope_id, harness.workspace.to_string());
}
