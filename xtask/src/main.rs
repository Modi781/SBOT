//! Repository automation tasks.
//!
//! `replay-bench` appends synthetic lifecycle events to a real SQLite store,
//! measures per-event append latency, then replays the workspace and rebuilds
//! the task/run projection. It prints a machine-readable JSON object followed
//! by a short human-readable line.

use std::time::Instant;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use sbot_domain::{
    EventKind, Mandate, Run, RunId, RunState, Task, TaskId, TaskReport, TaskState, WorkspaceId,
    epoch_millis, from_epoch_millis, now,
};
use sbot_store::Store;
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
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::ReplayBench { events, batch } => replay_bench(events, batch).await,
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
