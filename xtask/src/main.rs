//! Repository automation tasks.
//!
//! `replay-bench` appends synthetic lifecycle events to a real SQLite store,
//! measures per-event append latency, then replays the workspace and rebuilds
//! the task/run projection. It prints a machine-readable JSON object followed
//! by a short human-readable line.
//!
//! `load-bench` measures the engine hot paths against an in-memory store with
//! mock providers: concurrent run throughput, inbound trigger ingestion with a
//! router that ignores everything, and approval-to-done latency. It never
//! touches the network and reports budgets as PASS/FAIL (`--enforce` makes a
//! failure exit nonzero).

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use async_trait::async_trait;
use clap::{Parser, Subcommand};
use futures::StreamExt;
use futures::stream::BoxStream;
use sbot_domain::{
    ApprovalDecision, ApprovalState, ChannelKind, EventKind, Mandate, Run, RunId, RunState, Task,
    TaskId, TaskReport, TaskState, WorkspaceId, epoch_millis, from_epoch_millis, now,
};
use sbot_engine::{CreateTaskRequest, Engine, EngineApi, EngineConfig, EngineDeps, InboundEvent};
use sbot_memory::{MemoryPort, MemoryService, MemorySettings, StoreMemoryRepository};
use sbot_model::{
    Capabilities, CompletionEvent, CompletionRequest, EmbeddingRequest, Gateway, MockProvider,
    ModelError, ModelProvider, ModelSpec, Role,
};
use sbot_policy::PolicyEngine;
use sbot_store::Store;
use sbot_tools::ToolRegistry;
use serde_json::{Value, json};

#[derive(Debug, Parser)]
#[command(name = "xtask", about = "SBOT repository automation")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Append N synthetic events, replay them and rebuild projections.
    ReplayBench {
        /// Number of synthetic lifecycle events to append.
        #[arg(long, default_value_t = 100_000)]
        events: u64,
        /// Event fetch/processing batch size.
        #[arg(long, default_value_t = 1_000)]
        batch: usize,
    },
    /// Measure concurrent runs, inbound trigger ingestion and approval latency.
    LoadBench {
        /// Number of concurrent runs to start.
        #[arg(long, default_value_t = 4)]
        runs: usize,
        /// Number of inbound triggers to route.
        #[arg(long, default_value_t = 1_000)]
        triggers: usize,
        /// Fail with a nonzero exit when any budget is exceeded.
        #[arg(long, default_value_t = false)]
        enforce: bool,
        /// Wall-clock budget for all concurrent runs.
        #[arg(long, env = "MAX_RUNS_MS", default_value_t = 10_000)]
        max_runs_ms: u64,
        /// Wall-clock budget for all inbound triggers.
        #[arg(long, env = "MAX_TRIGGERS_MS", default_value_t = 60_000)]
        max_triggers_ms: u64,
        /// Wall-clock budget from task creation to Done across one approval.
        #[arg(long, env = "MAX_APPROVAL_MS", default_value_t = 5_000)]
        max_approval_ms: u64,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::ReplayBench { events, batch } => replay_bench(events, batch).await,
        Command::LoadBench {
            runs,
            triggers,
            enforce,
            max_runs_ms,
            max_triggers_ms,
            max_approval_ms,
        } => {
            load_bench(LoadBenchOptions {
                runs,
                triggers,
                enforce,
                max_runs_ms,
                max_triggers_ms,
                max_approval_ms,
            })
            .await
        }
    }
}

async fn replay_bench(events: u64, batch: usize) -> Result<()> {
    if events == 0 {
        anyhow::bail!("--events must be greater than zero");
    }
    if batch == 0 {
        anyhow::bail!("--batch must be greater than zero");
    }

    let dir = tempfile::tempdir().context("creating temporary directory")?;
    let store = Store::open(dir.path().join("replay-bench.db")).context("opening store")?;
    let workspace: WorkspaceId = store
        .get_or_create_default_workspace()
        .await
        .context("creating workspace")?
        .id;

    let base_millis = epoch_millis(now());
    let mut group: Option<SyntheticGroup> = None;
    let mut latencies_micros: Vec<u64> = Vec::with_capacity(events as usize);

    for index in 0..events {
        let step = (index % LIFECYCLE.len() as u64) as usize;
        if step == 0 {
            group = Some(SyntheticGroup::new(workspace, base_millis + index as i64));
        }
        let group = group
            .as_ref()
            .context("synthetic lifecycle group was not initialized")?;
        let (kind, aggregate_id, payload) = lifecycle_event(step, group)?;

        let started = Instant::now();
        store
            .append_event(workspace, kind, aggregate_id, payload)
            .await
            .with_context(|| format!("appending synthetic event {index}"))?;
        latencies_micros.push(u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX));
    }

    let replay_started = Instant::now();
    let replayed = store
        .replay_workspace_batched(workspace, batch, |_event| Ok(()))
        .await
        .context("replaying events")?;
    let replay_ms = replay_started.elapsed().as_secs_f64() * 1_000.0;

    let rebuild_started = Instant::now();
    let rebuild = store
        .rebuild_task_projections(workspace)
        .await
        .context("rebuilding projections")?;
    let rebuild_ms = rebuild_started.elapsed().as_secs_f64() * 1_000.0;

    latencies_micros.sort_unstable();
    let p50 = percentile(&latencies_micros, 0.50);
    let p95 = percentile(&latencies_micros, 0.95);
    let max = latencies_micros.last().copied().unwrap_or(0);

    let summary = json!({
        "command": "replay-bench",
        "events": events,
        "batch": batch,
        "append": {
            "count": latencies_micros.len(),
            "p50_ms": micros_to_ms(p50),
            "p95_ms": micros_to_ms(p95),
            "max_ms": micros_to_ms(max),
        },
        "replay": {
            "events": replayed,
            "ms": round3(replay_ms),
            "events_per_sec": round3(per_second(replayed, replay_ms)),
        },
        "rebuild": {
            "scanned_events": rebuild.scanned_events,
            "repaired_tasks": rebuild.repaired_tasks,
            "repaired_runs": rebuild.repaired_runs,
            "ms": round3(rebuild_ms),
        },
    });
    println!("{}", serde_json::to_string(&summary)?);
    println!(
        "replay-bench: {events} events, append p50={}ms p95={}ms max={}ms; replay {replayed} events in {}ms; rebuild {} tasks/{} runs in {}ms",
        micros_to_ms(p50),
        micros_to_ms(p95),
        micros_to_ms(max),
        round3(replay_ms),
        rebuild.repaired_tasks,
        rebuild.repaired_runs,
        round3(rebuild_ms),
    );
    Ok(())
}

#[derive(Debug, Clone, Copy)]
struct LoadBenchOptions {
    runs: usize,
    triggers: usize,
    enforce: bool,
    max_runs_ms: u64,
    max_triggers_ms: u64,
    max_approval_ms: u64,
}

struct BenchHarness {
    engine: Arc<Engine>,
    store: Arc<Store>,
    workspace: WorkspaceId,
    _dir: tempfile::TempDir,
}

impl BenchHarness {
    /// Build an in-memory engine with a single mock provider registered for
    /// both the worker and router roles. No network, filesystem database or
    /// real model latency is involved.
    async fn build(
        provider: Arc<dyn ModelProvider>,
        provider_id: &str,
        concurrency: usize,
    ) -> Result<Self> {
        let dir = tempfile::tempdir().context("creating load-bench temp directory")?;
        let store = Arc::new(Store::open_in_memory().context("opening in-memory store")?);

        let mut gateway = Gateway::empty();
        gateway.register_provider(provider);
        gateway.register_model(provider_id, bench_spec());
        gateway.set_role_model(Role::Worker, format!("{provider_id}/test"));
        gateway.set_role_model(Role::Router, format!("{provider_id}/test"));
        // Keep the provider gate at least as wide as the run set so the
        // measurement reflects engine scheduling, not a mock queue.
        gateway.set_per_provider_concurrency(concurrency.max(1));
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
                policy: Arc::new(
                    PolicyEngine::from_default_toml().context("loading default policy")?,
                ),
                memory,
            },
            EngineConfig {
                workspace_root: dir.path().to_path_buf(),
                concurrency: concurrency.max(1),
                worker_model: Some(format!("{provider_id}/test")),
                ..Default::default()
            },
        );
        engine.start().await.context("starting engine")?;
        let workspace = store
            .list_workspaces()
            .await
            .context("listing workspaces")?
            .first()
            .map(|workspace| workspace.id)
            .context("engine did not create a default workspace")?;
        Ok(Self {
            engine,
            store,
            workspace,
            _dir: dir,
        })
    }
}

fn bench_spec() -> ModelSpec {
    ModelSpec {
        id: "test".to_owned(),
        display_name: "Load bench".to_owned(),
        context_window: 200_000,
        max_output_tokens: 8_192,
        enabled: true,
        capabilities: Capabilities {
            streaming: true,
            tool_calls: true,
            parallel_tool_calls: true,
            vision: false,
            reasoning: false,
            json_mode: true,
            embeddings: false,
        },
        pricing: None,
        reasoning: None,
    }
}

/// Router provider that always answers "ignore", so inbound triggers exercise
/// ingestion and router evaluation without spawning tasks or worker runs.
struct IgnoreRouter;

#[async_trait]
impl ModelProvider for IgnoreRouter {
    fn id(&self) -> &str {
        "ignore-router"
    }

    async fn stream(
        &self,
        _request: CompletionRequest,
    ) -> Result<BoxStream<'static, Result<CompletionEvent, ModelError>>, ModelError> {
        Ok(futures::stream::iter(vec![
            Ok(CompletionEvent::TextDelta(
                r#"{"decision":"ignore","reason":"load-bench"}"#.to_owned(),
            )),
            Ok(CompletionEvent::Done),
        ])
        .boxed())
    }

    async fn embed(&self, _request: EmbeddingRequest) -> Result<Vec<Vec<f32>>, ModelError> {
        Ok(Vec::new())
    }
}

async fn load_bench(options: LoadBenchOptions) -> Result<()> {
    if options.runs == 0 {
        anyhow::bail!("--runs must be greater than zero");
    }
    if options.triggers == 0 {
        anyhow::bail!("--triggers must be greater than zero");
    }

    let concurrent = bench_concurrent_runs(options.runs, options.max_runs_ms)
        .await
        .context("concurrent runs scenario")?;
    let triggers = bench_inbound_triggers(options.triggers, options.max_triggers_ms)
        .await
        .context("inbound triggers scenario")?;
    let approval = bench_approval_e2e(options.max_approval_ms)
        .await
        .context("approval scenario")?;

    let pass = concurrent.pass && triggers.pass && approval.pass;
    let summary = json!({
        "command": "load-bench",
        "runs": options.runs,
        "triggers": options.triggers,
        "enforce": options.enforce,
        "concurrent_runs": concurrent.value,
        "inbound_triggers": triggers.value,
        "approval_e2e": approval.value,
        "pass": pass,
        "status": status_label(pass),
    });
    println!("{}", serde_json::to_string(&summary)?);
    println!(
        "load-bench: runs={} {}ms; triggers={} {}ms ({} per minute); approval e2e {}ms; {} (budgets {}ms/{}ms/{}ms)",
        options.runs,
        concurrent.value["elapsed_ms"],
        options.triggers,
        triggers.value["elapsed_ms"],
        triggers.value["throughput_per_min"],
        approval.value["elapsed_ms"],
        status_label(pass),
        options.max_runs_ms,
        options.max_triggers_ms,
        options.max_approval_ms,
    );

    if options.enforce && !pass {
        anyhow::bail!("load-bench budgets failed (see JSON above)");
    }
    Ok(())
}

fn status_label(pass: bool) -> &'static str {
    if pass { "PASS" } else { "FAIL" }
}

struct ScenarioReport {
    value: Value,
    pass: bool,
}

async fn bench_concurrent_runs(runs: usize, budget_ms: u64) -> Result<ScenarioReport> {
    let reply = vec![
        CompletionEvent::TextDelta("load-bench done".to_owned()),
        CompletionEvent::Done,
    ];
    let provider = Arc::new(MockProvider::scripted_with_id("bench", vec![reply; runs]));
    let harness = BenchHarness::build(provider, "bench", runs).await?;

    let started = Instant::now();
    let mut task_ids = Vec::with_capacity(runs);
    for index in 0..runs {
        let created = harness
            .engine
            .create_task(bench_request(
                &format!("Load bench run {index}"),
                "Return a short answer for the load benchmark.",
            ))
            .await
            .with_context(|| format!("creating benchmark task {index}"))?;
        task_ids.push(created.task.id);
    }

    let mut waiters = Vec::with_capacity(runs);
    for task_id in task_ids {
        let store = Arc::clone(&harness.store);
        waiters.push(tokio::spawn(async move {
            wait_task_done(store, task_id, started, Duration::from_secs(120)).await
        }));
    }
    let mut latencies_micros = Vec::with_capacity(runs);
    for waiter in waiters {
        latencies_micros.push(
            waiter
                .await
                .context("joining run waiter")?
                .context("waiting for benchmark run")?,
        );
    }
    let elapsed_ms = elapsed_millis(started);
    latencies_micros.sort_unstable();
    let p50 = percentile(&latencies_micros, 0.50);
    let max = latencies_micros.last().copied().unwrap_or(0);
    let pass = elapsed_ms <= budget_ms as f64;

    Ok(ScenarioReport {
        value: json!({
            "count": runs,
            "elapsed_ms": round3(elapsed_ms),
            "p50_ms": micros_to_ms(p50),
            "max_ms": micros_to_ms(max),
            "budget_ms": budget_ms,
            "pass": pass,
            "status": status_label(pass),
        }),
        pass,
    })
}

async fn bench_inbound_triggers(triggers: usize, budget_ms: u64) -> Result<ScenarioReport> {
    let provider: Arc<dyn ModelProvider> = Arc::new(IgnoreRouter);
    let harness = BenchHarness::build(provider, "ignore-router", 4).await?;

    let started = Instant::now();
    let mut latencies_micros = Vec::with_capacity(triggers);
    let mut spawned = 0usize;
    for index in 0..triggers {
        // Distinct threads keep router evaluation independent and avoid
        // duplicating a previously persisted trigger.
        let event = InboundEvent {
            workspace_id: Some(harness.workspace),
            channel: ChannelKind::Cli,
            external_id: format!("load-bench-{index}"),
            thread_external_id: format!("load-bench-thread-{index}"),
            actor: Some("load-bench".to_owned()),
            text: format!("load-bench trigger {index}"),
            metadata: json!({}),
            trust: None,
        };
        let event_started = Instant::now();
        let outcome = harness
            .engine
            .submit_inbound(event)
            .await
            .with_context(|| format!("submitting inbound trigger {index}"))?;
        latencies_micros.push(elapsed_micros(event_started));
        if outcome.accepted || outcome.task_id.is_some() {
            spawned += 1;
        }
        if outcome.disposition != "filtered" {
            anyhow::bail!(
                "trigger {index} was not ignored by the router: disposition={}",
                outcome.disposition
            );
        }
    }
    let elapsed_ms = elapsed_millis(started);
    let mut sorted = latencies_micros;
    sorted.sort_unstable();
    let p50 = percentile(&sorted, 0.50);
    let max = sorted.last().copied().unwrap_or(0);
    let throughput_per_min = per_minute(triggers, elapsed_ms);
    let pass = elapsed_ms <= budget_ms as f64 && spawned == 0;

    Ok(ScenarioReport {
        value: json!({
            "count": triggers,
            "elapsed_ms": round3(elapsed_ms),
            "p50_ms": micros_to_ms(p50),
            "max_ms": micros_to_ms(max),
            "throughput_per_min": round3(throughput_per_min),
            "tasks_spawned": spawned,
            "budget_ms": budget_ms,
            "pass": pass,
            "status": status_label(pass),
        }),
        pass,
    })
}

async fn bench_approval_e2e(budget_ms: u64) -> Result<ScenarioReport> {
    let provider = Arc::new(MockProvider::scripted_with_id(
        "bench",
        vec![
            vec![
                CompletionEvent::ToolCall(sbot_model::ToolCall {
                    id: "load-bench-shell".to_owned(),
                    name: "shell.exec".to_owned(),
                    arguments: json!({ "command": "echo load-bench" }),
                }),
                CompletionEvent::Done,
            ],
            vec![
                CompletionEvent::TextDelta("load-bench approval done".to_owned()),
                CompletionEvent::Done,
            ],
        ],
    ));
    let harness = BenchHarness::build(provider, "bench", 1).await?;

    let started = Instant::now();
    let created = harness
        .engine
        .create_task(bench_request(
            "Load bench approval",
            "Run the benchmark shell command after approval.",
        ))
        .await
        .context("creating approval task")?;
    let approval = wait_pending_approval(
        &harness.store,
        harness.workspace,
        created.task.id,
        started,
        Duration::from_secs(120),
    )
    .await?;
    harness
        .engine
        .respond_approval(
            approval.id,
            ApprovalDecision::Approve,
            Some("load-bench".to_owned()),
            None,
        )
        .await
        .context("approving benchmark action")?;
    let elapsed_micros_value = wait_task_done(
        Arc::clone(&harness.store),
        created.task.id,
        started,
        Duration::from_secs(120),
    )
    .await?;
    let elapsed_ms = micros_to_ms(elapsed_micros_value);
    let pass = elapsed_ms <= budget_ms as f64;

    Ok(ScenarioReport {
        value: json!({
            "count": 1,
            "elapsed_ms": round3(elapsed_ms),
            "max_ms": round3(elapsed_ms),
            "budget_ms": budget_ms,
            "pass": pass,
            "status": status_label(pass),
        }),
        pass,
    })
}

fn bench_request(title: &str, input: &str) -> CreateTaskRequest {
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
        project_id: None,
        model: None,
        device: None,
        required_capabilities: Vec::new(),
        memory_mode: None,
        skill_id: None,
        bot_id: None,
    }
}

async fn wait_task_done(
    store: Arc<Store>,
    task_id: TaskId,
    started: Instant,
    timeout: Duration,
) -> Result<u64> {
    let deadline = started + timeout;
    loop {
        let task = store
            .get_task(task_id)
            .await
            .context("reading benchmark task")?
            .context("benchmark task disappeared")?;
        match task.state {
            TaskState::Done => return Ok(elapsed_micros(started)),
            state if state.is_terminal() => {
                anyhow::bail!("benchmark task {task_id} ended as {state:?}, expected Done")
            }
            _ => {}
        }
        if Instant::now() >= deadline {
            let runs = store.list_runs(task_id).await.unwrap_or_default();
            let run_states: Vec<String> = runs
                .iter()
                .map(|run| {
                    format!(
                        "{:?}{}",
                        run.state,
                        run.report
                            .as_ref()
                            .map(|report| format!(": {}", report.summary))
                            .unwrap_or_default()
                    )
                })
                .collect();
            anyhow::bail!(
                "benchmark task {task_id} did not reach Done within {timeout:?} (task={:?}, runs={run_states:?})",
                task.state
            );
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
}

async fn wait_pending_approval(
    store: &Store,
    workspace: WorkspaceId,
    task_id: TaskId,
    started: Instant,
    timeout: Duration,
) -> Result<sbot_domain::Approval> {
    let deadline = started + timeout;
    loop {
        let approvals = store
            .list_approvals(workspace, Some(ApprovalState::Pending))
            .await
            .context("listing pending approvals")?;
        if let Some(approval) = approvals
            .into_iter()
            .find(|approval| approval.task_id == task_id)
        {
            return Ok(approval);
        }
        if Instant::now() >= deadline {
            anyhow::bail!(
                "benchmark task {task_id} never requested an approval within {timeout:?}"
            );
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
}

fn elapsed_micros(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX)
}

fn elapsed_millis(started: Instant) -> f64 {
    started.elapsed().as_secs_f64() * 1_000.0
}

fn per_minute(count: usize, elapsed_ms: f64) -> f64 {
    if elapsed_ms <= 0.0 {
        return 0.0;
    }
    count as f64 * 60_000.0 / elapsed_ms
}

/// One task/run pair used to generate a realistic lifecycle.
struct SyntheticGroup {
    task: Task,
    run: Run,
}

impl SyntheticGroup {
    fn new(workspace: WorkspaceId, created_millis: i64) -> Self {
        let created_at = from_epoch_millis(created_millis);
        let task = Task {
            id: TaskId::new(),
            workspace_id: workspace,
            thread_id: None,
            title: "Replay benchmark task".to_owned(),
            state: TaskState::Proposed,
            mandate: Mandate::for_task("exercise event replay", "xtask"),
            policy_version: 1,
            device_id: None,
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
            state: RunState::Starting,
            model: Some("mock/replay-bench".to_owned()),
            started_at: created_at,
            ended_at: None,
            report: None,
        };
        Self { task, run }
    }
}

const LIFECYCLE: [&str; 7] = [
    "task_created",
    "run_started",
    "task_state_running",
    "run_state_running",
    "task_reported",
    "run_state_completed",
    "task_state_done",
];

fn lifecycle_event(step: usize, group: &SyntheticGroup) -> Result<(EventKind, String, Value)> {
    let task = &group.task;
    let run = &group.run;
    let event = match LIFECYCLE[step] {
        "task_created" => (
            EventKind::TaskCreated,
            task.id.to_string(),
            serde_json::to_value(task)?,
        ),
        "run_started" => (
            EventKind::RunStarted,
            run.id.to_string(),
            serde_json::to_value(run)?,
        ),
        "task_state_running" => (
            EventKind::TaskStateChanged,
            task.id.to_string(),
            json!({
                "task_id": task.id,
                "from": TaskState::Proposed,
                "to": TaskState::Running,
                "reason": "replay-bench",
            }),
        ),
        "run_state_running" => (
            EventKind::RunStateChanged,
            run.id.to_string(),
            json!({
                "run_id": run.id,
                "task_id": task.id,
                "from": RunState::Starting,
                "to": RunState::Running,
                "reason": "replay-bench",
            }),
        ),
        "task_reported" => (
            EventKind::TaskReported,
            run.id.to_string(),
            json!({
                "run_id": run.id,
                "task_id": task.id,
                "report": TaskReport {
                    summary: "replay benchmark report".to_owned(),
                    ..TaskReport::default()
                },
            }),
        ),
        "run_state_completed" => (
            EventKind::RunStateChanged,
            run.id.to_string(),
            json!({
                "run_id": run.id,
                "task_id": task.id,
                "from": RunState::Running,
                "to": RunState::Completed,
                "reason": "replay-bench",
            }),
        ),
        "task_state_done" => (
            EventKind::TaskStateChanged,
            task.id.to_string(),
            json!({
                "task_id": task.id,
                "from": TaskState::Running,
                "to": TaskState::Done,
                "reason": "replay-bench",
            }),
        ),
        other => anyhow::bail!("unknown lifecycle step {other}"),
    };
    Ok(event)
}

fn percentile(sorted_micros: &[u64], percentile: f64) -> u64 {
    if sorted_micros.is_empty() {
        return 0;
    }
    let index = ((sorted_micros.len() - 1) as f64 * percentile).round() as usize;
    sorted_micros[index.min(sorted_micros.len() - 1)]
}

fn micros_to_ms(micros: u64) -> f64 {
    round3(micros as f64 / 1_000.0)
}

fn per_second(count: u64, elapsed_ms: f64) -> f64 {
    if elapsed_ms <= 0.0 {
        return 0.0;
    }
    count as f64 / (elapsed_ms / 1_000.0)
}

fn round3(value: f64) -> f64 {
    (value * 1_000.0).round() / 1_000.0
}
