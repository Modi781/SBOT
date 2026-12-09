//! `sbot` command-line client.
//!
//! `--json` behaviour: every command prints the pretty-printed typed RPC result
//! or raw JSON result. `run` additionally prints the `task.create` result first;
//! unless `--detach`, it then emits one compact `task.get` result per poll that
//! contained new events (JSON Lines). Human hints while following (waiting for
//! approval/input, detach, failure) are sent to stderr so stdout stays
//! machine-readable.

mod cli;
mod render;
mod token;

use std::io::Write as _;
use std::time::{Duration, Instant};

use anyhow::{Context as _, anyhow, bail};
use chrono::{DateTime, TimeDelta, Utc};
use clap::Parser;
use sbot_client::{ClientConfig, ClientError, SbotClient, new_idempotency_key};
use sbot_domain::{
    Approval, ApprovalDecision, ApprovalDelegation, ApprovalId, ApprovalState, AutonomyLevel,
    ChannelKind, ContextPack, ContextPackId, ContextSource, ContextSourceKind, DelegationScope,
    FeedbackKind, MemberRole, Memory, MemoryId, MemoryKind, MemoryState, MemoryTier, Notification,
    NotificationId, NotificationState, ProjectId, ProjectPolicy, ProjectStatus, Receipt, RiskLevel,
    SkillId, SkillState, SubscriptionKind, SubscriptionState, TaskId, TaskReport, TaskState,
    WatchAction, WatchCondition, WatchFeedback, WatchHitId, WatchId, WorkspaceId, WorkspaceMember,
};
use sbot_protocol::methods;
use sbot_protocol::params::*;
use serde::Serialize;
use serde_json::{Value, json};

use crate::cli::{
    AuditCommand, BotCommand, Cli, Command, ContextCommand, DelegationCommand, DeviceCommand,
    DiagnosticsCommand, EmailCommand, FeedbackCommand, InboxCommand, MemberCommand, MemoryCommand,
    ProjectCommand, ReceiptCommand, SkillCommand, SubscriptionCommand, TaskCommand, ThreadCommand,
    WatchCommand, WatchdogCommand, WatchdogRulesCommand, WorkspaceCommand,
};
use crate::render::RenderedEvent;

const FOLLOW_INTERVAL: Duration = Duration::from_millis(500);
const FOLLOW_MAX: Duration = Duration::from_secs(600);

#[tokio::main]
async fn main() {
    if let Err(error) = run().await {
        eprintln!("error: {error:#}");
        std::process::exit(1);
    }
}

async fn run() -> anyhow::Result<()> {
    let cli = Cli::parse();

    // Validate command-specific enums before any network access.
    if let Command::Run {
        autonomy,
        risk_ceiling,
        ..
    } = &cli.command
    {
        if let Some(autonomy) = autonomy {
            parse_autonomy(autonomy)?;
        }
        if let Some(risk_ceiling) = risk_ceiling {
            parse_risk(risk_ceiling)?;
        }
    }

    let explicit_workspace = match cli.workspace.as_deref() {
        Some(raw) => Some(parse_workspace(raw)?),
        None => None,
    };
    let token = token::resolve(cli.token);

    let mut builder = ClientConfig::builder().base_url(&cli.url);
    if let Some(token) = token {
        builder = builder.token(token);
    }
    if let Some(workspace_id) = explicit_workspace {
        builder = builder.workspace_id(workspace_id);
    }
    if let Some(path) = cli.unix_socket.as_deref() {
        builder = builder.unix_socket(path);
    }
    let config = builder
        .build()
        .map_err(|error| map_client_error(error, &cli.url))?;
    let server = sanitize_url(&config.base_url);
    if config.token.is_none() && !token::is_loopback_url(&config.base_url) {
        bail!(
            "no token found for {server}: pass --token, set SBOT_TOKEN, or pair this device with `sbot device pair`"
        );
    }
    let client = SbotClient::new(config).map_err(|error| map_client_error(error, &server))?;

    // `--workspace` wins; otherwise default to the first workspace, as the CLI
    // help promises. Commands that do not touch workspace data skip the lookup.
    let workspace = if explicit_workspace.is_some() || !needs_default_workspace(&cli.command) {
        explicit_workspace
    } else {
        match client.list_workspaces().await {
            Ok(result) => result.workspaces.first().map(|workspace| workspace.id),
            Err(_) => None,
        }
    };

    let ctx = Ctx {
        client,
        workspace,
        out: Output { json: cli.json },
        server,
    };
    dispatch(ctx, cli.command).await
}

fn needs_default_workspace(command: &Command) -> bool {
    !matches!(
        command,
        Command::Workspaces
            | Command::Workspace { .. }
            | Command::Diagnostics { .. }
            | Command::Watchdog { .. }
            | Command::Device {
                command: DeviceCommand::Pair { .. }
                    | DeviceCommand::Status { .. }
                    | DeviceCommand::Revoke { .. },
            }
    )
}

struct Ctx {
    client: SbotClient,
    workspace: Option<WorkspaceId>,
    out: Output,
    server: String,
}

#[derive(Clone, Copy)]
struct Output {
    json: bool,
}

impl Output {
    fn result<T: Serialize>(&self, value: &T) -> anyhow::Result<()> {
        println!("{}", serde_json::to_string_pretty(value)?);
        Ok(())
    }

    fn line<T: Serialize>(&self, value: &T) -> anyhow::Result<()> {
        println!("{}", serde_json::to_string(value)?);
        Ok(())
    }

    fn ack(&self, message: &str) -> anyhow::Result<()> {
        if self.json {
            self.result(&json!({"ok": true}))
        } else {
            println!("{message}");
            Ok(())
        }
    }

    fn notice(&self, message: &str) {
        if self.json {
            eprintln!("{message}");
        } else {
            println!("{message}");
        }
    }

    fn emit_lines(&self, lines: &[String]) {
        if self.json {
            for line in lines {
                eprintln!("{line}");
            }
        } else {
            for line in lines {
                println!("{line}");
            }
        }
    }
}

trait ClientResultExt<T> {
    fn ctx(self, server: &str) -> anyhow::Result<T>;
}

impl<T> ClientResultExt<T> for Result<T, ClientError> {
    fn ctx(self, server: &str) -> anyhow::Result<T> {
        self.map_err(|error| map_client_error(error, server))
    }
}

async fn dispatch(ctx: Ctx, command: Command) -> anyhow::Result<()> {
    match command {
        Command::Run {
            prompt,
            title,
            autonomy,
            risk_ceiling,
            model,
            device,
            capabilities,
            memory,
            project,
            detach,
        } => {
            cmd_run(
                &ctx,
                prompt,
                title,
                autonomy,
                risk_ceiling,
                RunOverrides {
                    model,
                    device,
                    capabilities,
                    memory,
                    project,
                },
                detach,
            )
            .await
        }
        Command::Task { command } => cmd_task(&ctx, command).await,
        Command::Email { command } => cmd_email(&ctx, command).await,
        Command::Feedback { command } => cmd_feedback(&ctx, command).await,
        Command::Subscriptions { command } => cmd_subscriptions(&ctx, command).await,
        Command::Threads { command } => cmd_threads(&ctx, command).await,
        Command::Watches { command } => cmd_watches(&ctx, command).await,
        Command::Projects { command } => cmd_projects(&ctx, command).await,
        Command::Skills { command } => cmd_skills(&ctx, command).await,
        Command::StopAll => cmd_stop_all(&ctx).await,
        Command::Approve {
            approval_id,
            approve,
            reject,
            modify_args,
            by,
            second_code,
            delegation,
        } => {
            cmd_approve(
                &ctx,
                approval_id,
                approve,
                reject,
                modify_args,
                by,
                second_code,
                delegation,
            )
            .await
        }
        Command::Inbox { command } => cmd_inbox(&ctx, command).await,
        Command::Receipt { command } => cmd_receipt(&ctx, command).await,
        Command::Context { command } => cmd_context(&ctx, command).await,
        Command::Workspaces => cmd_workspaces(&ctx).await,
        Command::Workspace { command } => cmd_workspace(&ctx, command).await,
        Command::Memory { command } => cmd_memory(&ctx, command).await,
        Command::Bot { command } => cmd_bot(&ctx, command).await,
        Command::Device { command } => cmd_device(&ctx, command).await,
        Command::Member { command } => cmd_member(&ctx, command).await,
        Command::Delegation { command } => cmd_delegation(&ctx, command).await,
        Command::Status => cmd_status(&ctx).await,
        Command::Onboard { complete } => cmd_onboard(&ctx, complete).await,
        Command::Watchdog { command } => cmd_watchdog(&ctx, command).await,
        Command::Brief => cmd_brief(&ctx).await,
        Command::Diagnostics { command } => cmd_diagnostics(&ctx, command).await,
        Command::Audit { command } => cmd_audit(&ctx, command).await,
    }
}

// ---------------------------------------------------------------------------
// run / task
// ---------------------------------------------------------------------------

struct RunOverrides {
    model: Option<String>,
    device: Option<String>,
    capabilities: Vec<String>,
    memory: String,
    project: Option<String>,
}

async fn cmd_run(
    ctx: &Ctx,
    prompt: String,
    title: Option<String>,
    autonomy: Option<String>,
    risk_ceiling: Option<String>,
    overrides: RunOverrides,
    detach: bool,
) -> anyhow::Result<()> {
    let RunOverrides {
        model,
        device,
        capabilities,
        memory,
        project,
    } = overrides;
    let project_id = match project {
        Some(value) => Some(
            value
                .parse::<ProjectId>()
                .map_err(|_| anyhow!("invalid project id `{value}`"))?,
        ),
        None => None,
    };
    // Without a project the CLI keeps its documented L2/R2 defaults. With a
    // project, omitted flags stay None so the project policy can apply.
    let autonomy = match autonomy {
        Some(raw) => Some(parse_autonomy(&raw)?),
        None if project_id.is_some() => None,
        None => Some(AutonomyLevel::L2),
    };
    let risk = match risk_ceiling {
        Some(raw) => Some(parse_risk(&raw)?),
        None if project_id.is_some() => None,
        None => Some(RiskLevel::R2),
    };
    let memory_mode = match memory.trim().to_ascii_lowercase().as_str() {
        "inherit" => sbot_domain::MemorySessionMode::Inherit,
        "read_only" | "readonly" => sbot_domain::MemorySessionMode::ReadOnly,
        "off" => sbot_domain::MemorySessionMode::Off,
        "ephemeral" => sbot_domain::MemorySessionMode::Ephemeral,
        other => bail!("invalid memory mode `{other}`"),
    };
    let device = match device {
        Some(value) => Some(
            value
                .parse()
                .map_err(|_| anyhow::anyhow!("invalid device id `{value}`"))?,
        ),
        None => None,
    };
    let title = match title {
        Some(title) if !title.trim().is_empty() => title,
        _ => render::default_title(&prompt),
    };

    let params = TaskCreateParams {
        workspace_id: ctx.workspace,
        title,
        input: prompt,
        autonomy,
        risk_ceiling: risk,
        approval_mode: None,
        idempotency_key: Some(new_idempotency_key()),
        context_pack_id: None,
        project_id,
        model,
        device,
        required_capabilities: capabilities,
        memory_mode: Some(memory_mode),
    };
    let created = ctx.client.create_task(params).await.ctx(&ctx.server)?;

    if ctx.out.json {
        ctx.out.result(&created)?;
    } else {
        println!(
            "Created task {} (run {}, state {})",
            created.task.id,
            created.run.id,
            render::state_badge(created.task.state)
        );
    }

    if detach {
        if !ctx.out.json {
            println!(
                "Detached. Follow with: sbot task attach {}",
                created.task.id
            );
        }
        return Ok(());
    }

    let outcome = follow_task(ctx, created.task.id, 0, true).await?;
    finish_follow(created.task.id, outcome)
}

async fn cmd_task(ctx: &Ctx, command: TaskCommand) -> anyhow::Result<()> {
    match command {
        TaskCommand::List { state, limit } => {
            let state = match state {
                Some(raw) => Some(parse_task_state(&raw)?),
                None => None,
            };
            let result = ctx
                .client
                .list_tasks(TaskListParams {
                    workspace_id: ctx.workspace,
                    state,
                    limit,
                })
                .await
                .ctx(&ctx.server)?;

            if ctx.out.json {
                return ctx.out.result(&result);
            }
            if result.tasks.is_empty() {
                println!("No tasks.");
                return Ok(());
            }

            let now = Utc::now();
            println!(
                "{:<28} {:<18} {:<40} {:>8} UPDATED",
                "ID", "STATE", "TITLE", "COST"
            );
            for task in result.tasks {
                // `task.list` returns projections without run costs; the cost
                // column stays `-` and is available from `task get`.
                let updated = task.ended_at.unwrap_or(task.created_at);
                println!(
                    "{:<28} {:<18} {:<40} {:>8} {}",
                    task.id,
                    render::state_badge(task.state),
                    render::truncate(&task.title, 40),
                    "-",
                    render::format_relative(updated, now)
                );
            }
            Ok(())
        }
        TaskCommand::Get { task_id } => {
            let task_id = parse_task_id(&task_id)?;
            let result = ctx
                .client
                .get_task(TaskIdParams { task_id })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            print_task_detail(&result, Utc::now());
            Ok(())
        }
        TaskCommand::Trace { task_id } => {
            let task_id = parse_task_id(&task_id)?;
            let trace = ctx
                .client
                .task_trace(TaskTraceParams { task_id })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&trace);
            }
            println!("Task {} [{:?}]: {}", trace.task_id, trace.state, trace.why);
            for run in &trace.runs {
                println!(
                    "  Run {} ({:?}, model {})",
                    run.run_id,
                    run.state,
                    run.model.as_deref().unwrap_or("-")
                );
                for step in &run.steps {
                    let mut extras = Vec::new();
                    if let Some(duration) = step.duration_ms {
                        extras.push(format!("{duration}ms"));
                    }
                    if let Some(cost) = step.cost_micros {
                        extras.push(format!("${:.4}", cost as f64 / 1_000_000.0));
                    }
                    if !extras.is_empty() {
                        println!(
                            "    {} {:<8} {} ({})",
                            step.at.format("%H:%M:%S"),
                            step.kind,
                            step.summary,
                            extras.join(", ")
                        );
                    } else {
                        println!(
                            "    {} {:<8} {}",
                            step.at.format("%H:%M:%S"),
                            step.kind,
                            step.summary
                        );
                    }
                }
                println!(
                    "    totals: {} tools, {} approvals, {}ms wait, {} tokens, ${:.4}",
                    run.totals.tool_calls,
                    run.totals.approvals,
                    run.totals.approval_wait_ms,
                    run.totals.tokens,
                    run.totals.cost_micros as f64 / 1_000_000.0
                );
            }
            Ok(())
        }
        TaskCommand::Attach { task_id } => cmd_attach(ctx, &task_id).await,
        TaskCommand::Stop { task_id } => change_task(ctx, &task_id, TaskOp::Stop).await,
        TaskCommand::Pause { task_id } => change_task(ctx, &task_id, TaskOp::Pause).await,
        TaskCommand::Resume { task_id } => change_task(ctx, &task_id, TaskOp::Resume).await,
        TaskCommand::Retry { task_id } => {
            let task_id = parse_task_id(&task_id)?;
            let created = ctx
                .client
                .retry_task(TaskIdParams { task_id })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&created);
            }
            println!(
                "Created retry task {} (run {}) from {task_id}.",
                created.task.id, created.run.id
            );
            println!("Follow with: sbot task attach {}", created.task.id);
            Ok(())
        }
        TaskCommand::Migrate { task_id, device } => {
            let task_id = parse_task_id(&task_id)?;
            let device_id = parse_device_id(&device)?;
            let migrated = ctx
                .client
                .migrate_task(TaskMigrateParams { task_id, device_id })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&migrated);
            }
            println!(
                "Migrated task {} to device {}; new run {} started (task is {}).",
                migrated.task.id,
                device_id,
                migrated.run.id,
                render::state_badge(migrated.task.state)
            );
            Ok(())
        }
        TaskCommand::Export {
            task_id,
            path,
            format,
        } => {
            let task_id = parse_task_id(&task_id)?;
            let format = parse_export_format(&format)?;
            let result = ctx
                .client
                .export_task(TaskExportParams {
                    task_id,
                    path,
                    format,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!(
                "Exported task {task_id} to {} ({} bytes, {}).",
                result.path,
                result.bytes,
                result.format.as_str()
            );
            Ok(())
        }
        TaskCommand::Purge { task_id, yes } => {
            let task_id = parse_task_id(&task_id)?;
            if !yes {
                bail!(
                    "refusing to purge task {task_id} without --yes; this permanently deletes its local data"
                );
            }
            let report = ctx
                .client
                .purge_task(TaskPurgeParams {
                    task_id,
                    confirm: true,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&report);
            }
            println!(
                "Purged task {}: {} runs, {} approvals, {} artifacts, {} receipts, {} events, {} notifications.",
                report.task_id,
                report.runs,
                report.approvals,
                report.artifacts,
                report.receipts,
                report.events,
                report.notifications
            );
            println!("Audit entries were retained for accountability.");
            Ok(())
        }
        TaskCommand::Send { task_id, message } => {
            let task_id = parse_task_id(&task_id)?;
            let params = TaskSendParams {
                task_id,
                message,
                idempotency_key: Some(new_idempotency_key()),
            };
            ctx.client.send_task(params).await.ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&json!({"ok": true, "task_id": task_id}));
            }
            println!("Message sent to task {task_id}.");
            println!("Follow with: sbot task attach {task_id}");
            Ok(())
        }
    }
}

async fn cmd_attach(ctx: &Ctx, raw_task_id: &str) -> anyhow::Result<()> {
    let task_id = parse_task_id(raw_task_id)?;
    let result = ctx
        .client
        .get_task(TaskIdParams { task_id })
        .await
        .ctx(&ctx.server)?;

    if ctx.out.json {
        ctx.out.result(&result)?;
    } else {
        println!(
            "Task {} [{}] {}",
            result.task.id,
            render::state_badge(result.task.state),
            result.task.title
        );
    }

    let next_seq = result
        .events
        .iter()
        .map(|event| event.seq)
        .max()
        .unwrap_or(0);
    let state = result.task.state;

    if state.is_terminal() {
        if !ctx.out.json {
            print_final_details(&result);
        }
        let outcome = match state {
            TaskState::Failed => FollowEnd::Failed,
            TaskState::Done => FollowEnd::Done,
            _ => FollowEnd::Stopped,
        };
        return finish_follow(task_id, outcome);
    }

    if state == TaskState::WaitingApproval || state == TaskState::WaitingInput {
        print_waiting(ctx, &result);
        return Ok(());
    }

    if !ctx.out.json {
        println!("Following from seq {next_seq} (Ctrl-C to detach, 10 minute limit)...");
    }
    let outcome = follow_task(ctx, task_id, next_seq, false).await?;
    finish_follow(task_id, outcome)
}

async fn cmd_stop_all(ctx: &Ctx) -> anyhow::Result<()> {
    let result = ctx
        .client
        .stop_all_tasks(TaskStopAllParams {
            workspace_id: ctx.workspace,
        })
        .await
        .ctx(&ctx.server)?;
    if ctx.out.json {
        return ctx.out.result(&result);
    }
    let suffix = if result.stopped.len() == 1 { "" } else { "s" };
    println!(
        "Stopped {} task{}; {} failed.",
        result.stopped.len(),
        suffix,
        result.failed.len()
    );
    for failure in &result.failed {
        eprintln!("  {}: {}", failure.task_id, failure.error);
    }
    Ok(())
}

#[derive(Debug, Clone, Copy)]
enum TaskOp {
    Stop,
    Pause,
    Resume,
}

async fn change_task(ctx: &Ctx, raw_task_id: &str, op: TaskOp) -> anyhow::Result<()> {
    let task_id = parse_task_id(raw_task_id)?;
    let params = TaskIdParams { task_id };
    match op {
        TaskOp::Stop => ctx.client.stop_task(params).await.ctx(&ctx.server)?,
        TaskOp::Pause => ctx.client.pause_task(params).await.ctx(&ctx.server)?,
        TaskOp::Resume => ctx.client.resume_task(params).await.ctx(&ctx.server)?,
    }
    let task = ctx
        .client
        .get_task(TaskIdParams { task_id })
        .await
        .ctx(&ctx.server)?
        .task;

    if ctx.out.json {
        ctx.out.result(&task)
    } else {
        println!(
            "Task {} is now {}.",
            task.id,
            render::state_badge(task.state)
        );
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FollowEnd {
    Done,
    Failed,
    Stopped,
    Waiting,
    Detached,
    TimedOut,
}

fn finish_follow(task_id: TaskId, outcome: FollowEnd) -> anyhow::Result<()> {
    if outcome == FollowEnd::Failed {
        bail!("task {task_id} failed; inspect with `sbot task get {task_id}`");
    }
    Ok(())
}

/// Poll `task.get` every 500ms and print new events by sequence.
///
/// Delta events are concatenated on stdout. Polls are capped at ten minutes;
/// Ctrl-C detaches without stopping the task.
async fn follow_task(
    ctx: &Ctx,
    task_id: TaskId,
    mut last_seq: u64,
    mut first_json_poll: bool,
) -> anyhow::Result<FollowEnd> {
    let started = Instant::now();
    let mut delta_open = false;
    let interrupt = tokio::signal::ctrl_c();
    tokio::pin!(interrupt);

    loop {
        if started.elapsed() >= FOLLOW_MAX {
            if delta_open {
                println!();
            }
            ctx.out.notice(&format!(
                "Still running after 10 minutes. Follow later with: sbot task attach {task_id}"
            ));
            return Ok(FollowEnd::TimedOut);
        }

        let result = tokio::select! {
            _ = &mut interrupt => {
                return Ok(detach_notice(ctx, task_id, delta_open));
            }
            result = ctx.client.get_task(TaskIdParams { task_id }) => result.ctx(&ctx.server)?,
        };
        let mut events: Vec<_> = result
            .events
            .iter()
            .filter(|event| event.seq > last_seq)
            .collect();
        events.sort_by_key(|event| event.seq);
        let had_events = !events.is_empty();

        if ctx.out.json {
            for event in &events {
                last_seq = last_seq.max(event.seq);
            }
            if had_events || first_json_poll {
                ctx.out.line(&result)?;
            }
        } else {
            for event in &events {
                last_seq = last_seq.max(event.seq);
                match render::render_event(event) {
                    RenderedEvent::Delta(text) => {
                        print!("{text}");
                        std::io::stdout().flush()?;
                        delta_open = true;
                    }
                    RenderedEvent::Lines(lines) => {
                        if delta_open {
                            println!();
                            delta_open = false;
                        }
                        for line in lines {
                            println!("{line}");
                        }
                    }
                    RenderedEvent::Ignored => {}
                }
            }
        }
        first_json_poll = false;

        match result.task.state {
            TaskState::Done => {
                if delta_open {
                    println!();
                }
                if !ctx.out.json {
                    println!("Task {task_id} done.");
                    print_final_details(&result);
                }
                return Ok(FollowEnd::Done);
            }
            TaskState::Failed => {
                if delta_open {
                    println!();
                }
                if !ctx.out.json {
                    println!("Task {task_id} failed.");
                    print_final_details(&result);
                }
                return Ok(FollowEnd::Failed);
            }
            TaskState::Cancelled | TaskState::Rejected => {
                if delta_open {
                    println!();
                }
                if !ctx.out.json {
                    println!("Task {task_id} {}.", render::state_badge(result.task.state));
                    print_final_details(&result);
                }
                return Ok(FollowEnd::Stopped);
            }
            TaskState::WaitingApproval | TaskState::WaitingInput => {
                if delta_open {
                    println!();
                }
                print_waiting(ctx, &result);
                return Ok(FollowEnd::Waiting);
            }
            _ => {}
        }

        tokio::select! {
            _ = &mut interrupt => {
                return Ok(detach_notice(ctx, task_id, delta_open));
            }
            _ = tokio::time::sleep(FOLLOW_INTERVAL) => {}
        }
    }
}

fn detach_notice(ctx: &Ctx, task_id: TaskId, delta_open: bool) -> FollowEnd {
    if delta_open {
        println!();
    }
    ctx.out.notice(&format!(
        "Stopped following. The task continues; reattach with: sbot task attach {task_id}"
    ));
    FollowEnd::Detached
}

fn latest_report(result: &TaskGetResult) -> Option<&TaskReport> {
    result.runs.iter().rev().find_map(|run| run.report.as_ref())
}

fn print_final_report(report: &TaskReport) {
    let summary = if report.summary.trim().is_empty() {
        "(no summary)"
    } else {
        report.summary.trim()
    };
    println!("Final report: {summary}");
    println!(
        "  cost {}  duration {}  artifacts {}",
        render::format_cost(report.cost_micros),
        render::format_duration(report.duration_ms),
        report.artifacts.len()
    );
}

fn print_final_details(result: &TaskGetResult) {
    if let Some(report) = latest_report(result) {
        print_final_report(report);
    }
    if !result.artifacts.is_empty() {
        println!("Artifacts ({}):", result.artifacts.len());
        for artifact in &result.artifacts {
            println!("  {} {} {}", artifact.id, artifact.kind, artifact.uri);
        }
    }
}

fn print_waiting(ctx: &Ctx, result: &TaskGetResult) {
    let task_id = result.task.id;
    let mut lines = Vec::new();
    match result.task.state {
        TaskState::WaitingApproval => {
            let pending: Vec<&Approval> = result
                .approvals
                .iter()
                .filter(|approval| approval.state == ApprovalState::Pending)
                .collect();
            lines.push("Waiting for approval. Review and respond:".to_owned());
            if pending.is_empty() {
                lines.push("  sbot approve".to_owned());
            } else {
                for approval in pending {
                    let mut command = format!("  sbot approve {} --approve", approval.id);
                    if approval.risk == RiskLevel::R3 {
                        command.push_str(" --second-code <code>");
                    }
                    command.push_str(&format!(
                        "   # {} {} — {}",
                        render::risk_badge(approval.risk),
                        approval.action.tool,
                        render::truncate(&approval.action.summary, 60)
                    ));
                    lines.push(command);
                }
            }
            lines.push(format!("Then follow again: sbot task attach {task_id}"));
        }
        TaskState::WaitingInput => {
            lines.push("Waiting for input. Continue with:".to_owned());
            lines.push(format!("  sbot task send {task_id} \"your reply\""));
            lines.push(format!("Then follow again: sbot task attach {task_id}"));
        }
        _ => return,
    }
    ctx.out.emit_lines(&lines);
}

fn print_task_detail(result: &TaskGetResult, now: DateTime<Utc>) {
    let task = &result.task;
    println!("Task {}  [{}]", task.id, render::state_badge(task.state));
    println!("  title: {}", task.title);
    println!("  workspace: {}", task.workspace_id);
    println!(
        "  created: {} ({})",
        render::format_timestamp(task.created_at),
        render::format_relative(task.created_at, now)
    );
    if let Some(ended_at) = task.ended_at {
        println!(
            "  ended: {} ({})",
            render::format_timestamp(ended_at),
            render::format_relative(ended_at, now)
        );
    }
    println!(
        "  autonomy: {}  risk ceiling: {}  policy v{}",
        task.mandate.autonomy, task.mandate.risk_ceiling, task.policy_version
    );

    println!("Runs ({})", result.runs.len());
    for run in &result.runs {
        print_run(run, now);
    }

    println!("Approvals ({})", result.approvals.len());
    for approval in &result.approvals {
        println!(
            "  {}  [{}]  {}  task {}",
            approval.id,
            render::approval_state_label(approval.state),
            render::risk_badge(approval.risk),
            approval.task_id
        );
        println!("    {} — {}", approval.action.tool, approval.action.summary);
        println!(
            "    expires {} ({})",
            render::format_timestamp(approval.expires_at),
            render::format_remaining(approval.expires_at, now)
        );
        if let Some(decided_by) = approval.decided_by.as_deref() {
            println!("    decided by {decided_by}");
        }
    }

    println!("Artifacts ({})", result.artifacts.len());
    for artifact in &result.artifacts {
        println!("  {} {} {}", artifact.id, artifact.kind, artifact.uri);
    }

    match result.receipt.as_ref() {
        Some(receipt) => print_receipt(receipt, "", now),
        None => println!("Receipt: none"),
    }

    println!("Timeline ({})", result.events.len());
    let mut delta_buffer = String::new();
    for event in &result.events {
        match render::render_event(event) {
            RenderedEvent::Delta(text) => delta_buffer.push_str(&text),
            RenderedEvent::Lines(lines) => {
                flush_delta_buffer(&mut delta_buffer);
                for line in lines {
                    println!("  {line}");
                }
            }
            RenderedEvent::Ignored => {}
        }
    }
    flush_delta_buffer(&mut delta_buffer);
}

fn flush_delta_buffer(buffer: &mut String) {
    if !buffer.is_empty() {
        println!("  [text] {buffer}");
        buffer.clear();
    }
}

fn print_run(run: &sbot_domain::Run, now: DateTime<Utc>) {
    let duration = run
        .report
        .as_ref()
        .map(|report| report.duration_ms)
        .or_else(|| {
            run.ended_at
                .map(|ended_at| (ended_at - run.started_at).num_milliseconds().max(0) as u64)
        });
    let mut parts = vec![
        run.id.to_string(),
        render::run_state_label(run.state).to_owned(),
    ];
    if let Some(model) = run.model.as_deref() {
        parts.push(model.to_owned());
    }
    parts.push(format!(
        "started {} ({})",
        render::format_timestamp(run.started_at),
        render::format_relative(run.started_at, now)
    ));
    if let Some(duration) = duration {
        parts.push(render::format_duration(duration));
    }
    if let Some(report) = run.report.as_ref() {
        parts.push(render::format_cost(report.cost_micros));
    }
    println!("  {}", parts.join("  "));
    if let Some(summary) = run
        .report
        .as_ref()
        .map(|report| report.summary.trim())
        .filter(|summary| !summary.is_empty())
    {
        println!("    report: {summary}");
    }
}

// ---------------------------------------------------------------------------
// approvals
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
async fn cmd_approve(
    ctx: &Ctx,
    approval_id: Option<String>,
    approve: bool,
    reject: bool,
    modify_args: Option<String>,
    by: String,
    second_code: Option<String>,
    delegation: Option<String>,
) -> anyhow::Result<()> {
    let second_code = second_code
        .map(|code| code.trim().to_owned())
        .filter(|code| !code.is_empty());

    let Some(raw_id) = approval_id else {
        let result = ctx
            .client
            .list_approvals(ApprovalListParams {
                workspace_id: ctx.workspace,
                state: Some(ApprovalState::Pending),
                limit: 100,
            })
            .await
            .ctx(&ctx.server)?;
        if ctx.out.json {
            return ctx.out.result(&result);
        }
        print_approval_list(&result.approvals, Utc::now());
        return Ok(());
    };

    let approval_id = parse_approval_id(&raw_id)?;
    let approval = find_approval(ctx, approval_id).await?.with_context(|| {
        format!("approval {approval_id} not found; run `sbot approve` to list pending approvals")
    })?;

    let decision = if approve {
        Some(ApprovalDecision::Approve)
    } else if reject {
        Some(ApprovalDecision::Reject { reason: None })
    } else if let Some(raw) = modify_args {
        let arguments: Value = serde_json::from_str(&raw)
            .with_context(|| format!("--modify-args is not valid JSON: {raw}"))?;
        Some(ApprovalDecision::ModifyApprove { arguments })
    } else {
        None
    };

    let Some(decision) = decision else {
        if ctx.out.json {
            return ctx.out.result(&approval);
        }
        print_approval_detail(&approval, Utc::now());
        return Ok(());
    };

    if approval.risk == RiskLevel::R3 && second_code.is_none() {
        bail!(
            "approval {approval_id} is R3 and requires a second confirmation code; pass --second-code <code> or set SBOT_SECOND_CODE"
        );
    }

    let delegation_id = delegation
        .map(|id| id.trim().to_owned())
        .filter(|id| !id.is_empty());
    // With a delegation the server infers the delegate; only send `--by` when
    // the caller supplied something other than the local default.
    let decided_by = if delegation_id.is_some() && by == "local" {
        None
    } else {
        Some(by)
    };
    let result = ctx
        .client
        .respond_approval(ApprovalRespondParams {
            approval_id,
            decision,
            decided_by,
            second_code,
            delegation_id,
        })
        .await
        .ctx(&ctx.server)?;

    if ctx.out.json {
        return ctx.out.result(&result);
    }
    println!(
        "Approval {approval_id}: {}.",
        render::approval_state_label(result.approval.state)
    );
    println!(
        "Task {} is now {}.",
        result.task.id,
        render::state_badge(result.task.state)
    );
    if result.task.state == TaskState::WaitingInput {
        println!(
            "Continue with: sbot task send {} \"your reply\"",
            result.task.id
        );
    } else {
        println!("Follow with: sbot task attach {}", result.task.id);
    }
    Ok(())
}

async fn find_approval(ctx: &Ctx, approval_id: ApprovalId) -> anyhow::Result<Option<Approval>> {
    let result = ctx
        .client
        .list_approvals(ApprovalListParams {
            workspace_id: ctx.workspace,
            state: None,
            limit: 500,
        })
        .await
        .ctx(&ctx.server)?;
    Ok(result
        .approvals
        .into_iter()
        .find(|approval| approval.id == approval_id))
}

fn print_approval_list(approvals: &[Approval], now: DateTime<Utc>) {
    if approvals.is_empty() {
        println!("No pending approvals.");
        return;
    }
    println!("Pending approvals ({})", approvals.len());
    for approval in approvals {
        println!(
            "{}  {}  task {}",
            approval.id,
            render::risk_badge(approval.risk),
            approval.task_id
        );
        println!("  {} — {}", approval.action.tool, approval.action.summary);
        println!(
            "  expires {} ({})",
            render::format_timestamp(approval.expires_at),
            render::format_remaining(approval.expires_at, now)
        );
        if approval.risk == RiskLevel::R3 {
            println!("  R3 requires --second-code <code> when responding.");
        }
    }
}

fn print_approval_detail(approval: &Approval, now: DateTime<Utc>) {
    println!(
        "Approval {}  [{}]  {}",
        approval.id,
        render::approval_state_label(approval.state),
        render::risk_badge(approval.risk)
    );
    println!("  task: {}", approval.task_id);
    println!("  run: {}", approval.run_id);
    println!(
        "  requested: {} ({})",
        render::format_timestamp(approval.requested_at),
        render::format_relative(approval.requested_at, now)
    );
    println!(
        "  expires: {} ({})",
        render::format_timestamp(approval.expires_at),
        render::format_remaining(approval.expires_at, now)
    );
    if let Some(rule) = approval.policy_rule_id.as_deref() {
        println!("  policy rule: {rule}");
    }
    println!("  tool: {}", approval.action.tool);
    println!("  summary: {}", approval.action.summary);
    println!("  impact: {}", approval.action.impact);
    println!(
        "  reversible: {}",
        render::yes_no(approval.action.reversible)
    );
    if let Some(compensator) = approval.action.compensator.as_deref() {
        println!("  compensator: {compensator}");
    }
    if let Some(preview) = approval.action.preview.as_deref() {
        println!("  preview:");
        for line in preview.lines() {
            println!("    {line}");
        }
    }
    println!("  arguments:");
    let arguments = serde_json::to_string_pretty(&approval.action.arguments)
        .unwrap_or_else(|_| approval.action.arguments.to_string());
    for line in arguments.lines() {
        println!("    {line}");
    }

    if approval.state == ApprovalState::Pending {
        println!("Respond:");
        println!("  sbot approve {} --approve", approval.id);
        println!("  sbot approve {} --reject", approval.id);
        println!("  sbot approve {} --modify-args '<json>'", approval.id);
        if approval.risk == RiskLevel::R3 {
            println!(
                "  R3 requires a second confirmation code: add --second-code <code> (or SBOT_SECOND_CODE)."
            );
        }
    } else {
        if let Some(decided_by) = approval.decided_by.as_deref() {
            println!("  decided by: {decided_by}");
        }
        if let Some(decided_at) = approval.decided_at {
            println!(
                "  decided at: {} ({})",
                render::format_timestamp(decided_at),
                render::format_relative(decided_at, now)
            );
        }
        if let Some(decision) = approval.decision.as_ref() {
            println!("  decision: {}", decision_label(decision));
        }
    }
}

fn decision_label(decision: &ApprovalDecision) -> String {
    match decision {
        ApprovalDecision::Approve => "approved".to_owned(),
        ApprovalDecision::Reject { reason } => match reason {
            Some(reason) => format!("rejected ({reason})"),
            None => "rejected".to_owned(),
        },
        ApprovalDecision::ModifyApprove { .. } => "modified and approved".to_owned(),
    }
}

// ---------------------------------------------------------------------------
// inbox / receipt
// ---------------------------------------------------------------------------

async fn cmd_inbox(ctx: &Ctx, command: InboxCommand) -> anyhow::Result<()> {
    match command {
        InboxCommand::List { all, limit } => {
            let result = ctx
                .client
                .list_notifications(NotificationListParams {
                    workspace_id: ctx.workspace,
                    include_dismissed: all,
                    limit,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            print_inbox(&result.notifications, Utc::now());
            Ok(())
        }
        InboxCommand::Ack { notification_id } => {
            let notification_id = parse_notification_id(&notification_id)?;
            ctx.client
                .ack_notification(NotificationAckParams { notification_id })
                .await
                .ctx(&ctx.server)?;
            ctx.out
                .ack(&format!("Acknowledged notification {notification_id}."))
        }
        InboxCommand::Snooze {
            notification_id,
            hours,
        } => {
            let notification_id = parse_notification_id(&notification_id)?;
            let hours = i64::try_from(hours).context("--hours is too large")?;
            let delta = TimeDelta::try_hours(hours).context("--hours is out of range")?;
            let until = Utc::now()
                .checked_add_signed(delta)
                .context("snooze time is out of range")?;
            ctx.client
                .snooze_notification(NotificationSnoozeParams {
                    notification_id,
                    until,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&json!({
                    "ok": true,
                    "notification_id": notification_id,
                    "until": until,
                }));
            }
            println!(
                "Snoozed notification {notification_id} until {} ({}).",
                render::format_timestamp(until),
                render::format_relative(until, Utc::now())
            );
            Ok(())
        }
        InboxCommand::Summary => {
            let result = ctx
                .client
                .inbox_summary(InboxSummaryParams {
                    workspace_id: ctx.workspace,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!(
                "Interruptions today: {}/{}",
                result.interruptions_today, result.interruption_budget
            );
            println!("Do not disturb: {}", render::yes_no(result.do_not_disturb));
            println!("Groups:");
            if result.groups.is_empty() {
                println!("  none");
            } else {
                for group in &result.groups {
                    println!(
                        "  {}: {}",
                        render::category_label(group.category),
                        group.count
                    );
                }
            }
            Ok(())
        }
    }
}

fn print_inbox(notifications: &[Notification], now: DateTime<Utc>) {
    if notifications.is_empty() {
        println!("Inbox is empty.");
        return;
    }

    const ORDER: [sbot_domain::NotificationCategory; 6] = [
        sbot_domain::NotificationCategory::NeedsDecision,
        sbot_domain::NotificationCategory::NeedsInput,
        sbot_domain::NotificationCategory::PendingApproval,
        sbot_domain::NotificationCategory::Silenced,
        sbot_domain::NotificationCategory::Completed,
        sbot_domain::NotificationCategory::Anomaly,
    ];

    for category in ORDER {
        let items: Vec<&Notification> = notifications
            .iter()
            .filter(|notification| notification.category == category)
            .collect();
        if items.is_empty() {
            continue;
        }
        println!("{} ({})", render::category_label(category), items.len());
        for notification in items {
            let dismissed = if notification.state == NotificationState::Dismissed {
                " [dismissed]"
            } else {
                ""
            };
            println!(
                "  [{}] {}  {}{}",
                render::priority_label(notification.priority),
                notification.id,
                notification.title,
                dismissed
            );
            println!("      why: {}", notification.why);
            println!(
                "      created: {} ({})",
                render::format_timestamp(notification.created_at),
                render::format_relative(notification.created_at, now)
            );
        }
    }
}

async fn cmd_receipt(ctx: &Ctx, command: ReceiptCommand) -> anyhow::Result<()> {
    match command {
        ReceiptCommand::Get { task_id } => {
            let task_id = parse_task_id(&task_id)?;
            let result = ctx
                .client
                .get_receipt(ReceiptGetParams { task_id })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            match result.receipt.as_ref() {
                Some(receipt) => print_receipt(receipt, "", Utc::now()),
                None => println!("No receipt for task {task_id}."),
            }
            Ok(())
        }
        ReceiptCommand::Undo { task_id, action } => {
            let task_id = parse_task_id(&task_id)?;
            let result = ctx
                .client
                .undo_receipt(ReceiptUndoParams {
                    task_id,
                    action_index: action,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!(
                "Undo complete: {} action(s) undone, {} failure(s).",
                result.undone,
                result.failures.len()
            );
            println!(
                "Receipt {} is now {}.",
                result.receipt.id,
                render::undo_state_label(result.receipt.state)
            );
            for failure in &result.failures {
                println!("  failure: {failure}");
            }
            Ok(())
        }
    }
}

fn print_receipt(receipt: &Receipt, indent: &str, now: DateTime<Utc>) {
    println!(
        "{indent}Receipt {}  [{}]  actions {}",
        receipt.id,
        render::undo_state_label(receipt.state),
        receipt.actions.len()
    );
    match receipt.undo_expires_at {
        Some(until) => println!(
            "{indent}  undo window: {} ({})",
            render::format_timestamp(until),
            render::format_remaining(until, now)
        ),
        None => println!("{indent}  undo window: none"),
    }
    if let Some(undone_at) = receipt.undone_at {
        println!(
            "{indent}  undone at: {} ({})",
            render::format_timestamp(undone_at),
            render::format_relative(undone_at, now)
        );
    }

    for (index, action) in receipt.actions.iter().enumerate() {
        let undo = if action.compensated {
            "undone"
        } else if !action.reversible {
            "not_reversible"
        } else {
            render::undo_state_label(receipt.state)
        };
        println!(
            "{indent}  #{}  {} — {}",
            index + 1,
            action.tool,
            action.summary
        );
        let mut details = vec![
            render::format_cost(action.cost_micros),
            render::format_duration(action.duration_ms),
            format!("reversible {}", render::yes_no(action.reversible)),
            format!("undo {undo}"),
        ];
        if let Some(affected) = action.affected.as_deref() {
            details.insert(0, affected.to_owned());
        }
        println!("{indent}      {}", details.join("  "));
        if let Some(preview) = action.preview.as_deref() {
            println!("{indent}      preview: {}", render::truncate(preview, 200));
        }
        if let Some(result) = action.result.as_deref() {
            println!("{indent}      result: {}", render::truncate(result, 200));
        }
    }
}

// ---------------------------------------------------------------------------
// workspaces / memory / device / status / brief
// ---------------------------------------------------------------------------

async fn cmd_context(ctx: &Ctx, command: ContextCommand) -> anyhow::Result<()> {
    match command {
        ContextCommand::Create {
            name,
            files,
            folders,
            urls,
        } => {
            let mut sources = Vec::new();
            for uri in files {
                sources.push(ContextSource {
                    kind: ContextSourceKind::File,
                    uri,
                    label: None,
                });
            }
            for uri in folders {
                sources.push(ContextSource {
                    kind: ContextSourceKind::Folder,
                    uri,
                    label: None,
                });
            }
            for uri in urls {
                sources.push(ContextSource {
                    kind: ContextSourceKind::Url,
                    uri,
                    label: None,
                });
            }
            if sources.is_empty() {
                bail!("provide at least one --file, --folder or --url source");
            }
            let result = ctx
                .client
                .create_context_pack(ContextPackCreateParams {
                    workspace_id: ctx.workspace,
                    name: Some(name),
                    sources,
                    task_id: None,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!(
                "Created context pack {} ({} sources).",
                result.context_pack.id,
                result.context_pack.sources.len()
            );
            Ok(())
        }
        ContextCommand::List => {
            let result = ctx
                .client
                .list_context_packs(ContextPackListParams {
                    workspace_id: ctx.workspace,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            if result.context_packs.is_empty() {
                println!("No context packs.");
                return Ok(());
            }
            println!("{:<28} {:<10} {:<30} SOURCES", "ID", "STATE", "NAME");
            for pack in result.context_packs {
                println!(
                    "{:<28} {:<10} {:<30} {}",
                    pack.id,
                    pack.state.as_str(),
                    render::truncate(pack.name.as_deref().unwrap_or("-"), 30),
                    pack.sources.len()
                );
            }
            Ok(())
        }
        ContextCommand::Get { context_pack_id } => {
            let context_pack_id = parse_context_pack_id(&context_pack_id)?;
            let result = ctx
                .client
                .get_context_pack(ContextPackGetParams {
                    workspace_id: None,
                    context_pack_id,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            print_context_pack(&result.context_pack);
            Ok(())
        }
        ContextCommand::Delete { context_pack_id } => {
            let context_pack_id = parse_context_pack_id(&context_pack_id)?;
            let result = ctx
                .client
                .delete_context_pack(ContextPackDeleteParams {
                    workspace_id: None,
                    context_pack_id,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(
                    &json!({"deleted": result.deleted, "context_pack_id": context_pack_id}),
                );
            }
            println!("Deleted context pack {context_pack_id}.");
            Ok(())
        }
    }
}

fn print_context_pack(pack: &ContextPack) {
    println!("Context pack {}  [{}]", pack.id, pack.state.as_str());
    println!("  name: {}", pack.name.as_deref().unwrap_or("-"));
    println!(
        "  task: {}",
        pack.task_id
            .map_or_else(|| "-".to_owned(), |id| id.to_string())
    );
    println!("  sources: {}", pack.sources.len());
    for source in &pack.sources {
        match &source.label {
            Some(label) => println!("  - {} {} ({label})", source.kind.as_str(), source.uri),
            None => println!("  - {} {}", source.kind.as_str(), source.uri),
        }
    }
}

async fn cmd_workspaces(ctx: &Ctx) -> anyhow::Result<()> {
    let result = ctx.client.list_workspaces().await.ctx(&ctx.server)?;
    if ctx.out.json {
        return ctx.out.result(&result);
    }
    if result.workspaces.is_empty() {
        println!("No workspaces.");
        return Ok(());
    }
    println!("{:<28} NAME", "ID");
    for workspace in result.workspaces {
        println!("{:<28} {}", workspace.id, workspace.name);
    }
    Ok(())
}

async fn cmd_workspace(ctx: &Ctx, command: WorkspaceCommand) -> anyhow::Result<()> {
    match command {
        WorkspaceCommand::Export { workspace_id, path } => {
            let workspace_id = parse_workspace(&workspace_id)?;
            let result = ctx
                .client
                .export_workspace(WorkspaceExportParams { workspace_id, path })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!(
                "Exported workspace {} to {} ({} bytes).",
                workspace_id, result.path, result.bytes
            );
            let counts = result.counts;
            println!(
                "{} tasks, {} runs, {} approvals, {} artifacts, {} receipts, {} memories, {} context packs, {} channels, {} threads, {} triggers.",
                counts.tasks,
                counts.runs,
                counts.approvals,
                counts.artifacts,
                counts.receipts,
                counts.memories,
                counts.context_packs,
                counts.channels,
                counts.threads,
                counts.triggers
            );
            println!(
                "This manifest is for inspection or partial migration; use `sbotd --backup-to/--restore-from` for a restorable snapshot."
            );
            Ok(())
        }
        WorkspaceCommand::Purge {
            workspace_id,
            name,
            yes,
        } => {
            let workspace_id = parse_workspace(&workspace_id)?;
            if !yes {
                bail!(
                    "refusing to purge workspace {workspace_id} without --yes; this permanently deletes the workspace's tasks, memories, channels, settings and audit data"
                );
            }
            let report = ctx
                .client
                .purge_workspace(WorkspacePurgeParams {
                    workspace_id,
                    confirm_name: name,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&report);
            }
            println!(
                "Purged workspace {} ({}): {} tasks, {} runs, {} approvals, {} artifacts, {} receipts, {} memories, {} context packs, {} channels, {} devices, {} events, {} audit entries.",
                report.workspace_id,
                report.name,
                report.tasks,
                report.runs,
                report.approvals,
                report.artifacts,
                report.receipts,
                report.memories,
                report.context_packs,
                report.channels,
                report.devices,
                report.events,
                report.audit_entries
            );
            if let Some(fresh) = report.new_default_workspace {
                println!(
                    "That was the last workspace; a new empty default workspace {fresh} was created."
                );
            }
            Ok(())
        }
    }
}

async fn cmd_memory(ctx: &Ctx, command: MemoryCommand) -> anyhow::Result<()> {
    match command {
        MemoryCommand::List { state, limit } => {
            let state = match state {
                Some(raw) => Some(parse_memory_state(&raw)?),
                None => None,
            };
            let result = ctx
                .client
                .list_memories(MemoryListParams {
                    workspace_id: ctx.workspace,
                    state,
                    limit,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            print_memories(&result.memories, Utc::now());
            Ok(())
        }
        MemoryCommand::Search { query } => {
            let result = ctx
                .client
                .search_memories(MemorySearchParams {
                    workspace_id: ctx.workspace,
                    query,
                    limit: 50,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            print_memories(&result.memories, Utc::now());
            Ok(())
        }
        MemoryCommand::Episodes {
            query,
            thread,
            task,
            limit,
            depth,
        } => {
            let thread_id = match thread {
                Some(value) => Some(
                    value
                        .parse()
                        .map_err(|_| anyhow!("invalid thread id `{value}`"))?,
                ),
                None => None,
            };
            let task_id = match task {
                Some(value) => Some(
                    value
                        .parse()
                        .map_err(|_| anyhow!("invalid task id `{value}`"))?,
                ),
                None => None,
            };
            let result = ctx
                .client
                .memory_episodes(MemoryEpisodesParams {
                    workspace_id: ctx.workspace,
                    query,
                    thread_id,
                    task_id,
                    limit: Some(limit),
                    depth: Some(depth),
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            if task_id.is_some() {
                println!(
                    "Chain: {} nodes, {} edges (truncated: {})",
                    result.nodes.len(),
                    result.edges.len(),
                    if result.truncated { "yes" } else { "no" }
                );
            }
            println!("Episodes ({})", result.episodes.len());
            for episode in &result.episodes {
                println!(
                    "  {}  {}  {:?}  {}",
                    episode["task_id"], episode["created_at"], episode["state"], episode["title"]
                );
                if let Some(summary) = episode["summary"].as_str() {
                    println!("    {}", summary.chars().take(160).collect::<String>());
                }
            }
            if !result.related.is_empty() {
                println!("Related in the same thread ({})", result.related.len());
                for episode in &result.related {
                    println!(
                        "  {}  {:?}  {}",
                        episode["task_id"], episode["state"], episode["title"]
                    );
                }
            }
            Ok(())
        }
        MemoryCommand::Create {
            title,
            content,
            kind,
            tier,
            pinned,
        } => {
            let kind = parse_memory_kind(&kind)?;
            let tier = parse_memory_tier(&tier)?;
            let result = ctx
                .client
                .create_memory(MemoryCreateParams {
                    workspace_id: ctx.workspace,
                    title,
                    content,
                    tier: Some(tier),
                    kind: Some(kind),
                    scope: None,
                    pinned,
                    source_ref: None,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!(
                "Created memory {} ({}/{}){}.",
                result.memory.id,
                result.memory.tier.as_str(),
                result.memory.kind.as_str(),
                if result.memory.pinned { ", pinned" } else { "" }
            );
            Ok(())
        }
        MemoryCommand::Pin { memory_id, off } => {
            let memory_id = parse_memory_id(&memory_id)?;
            let pinned = !off;
            let result = ctx
                .client
                .update_memory(MemoryUpdateParams {
                    memory_id,
                    title: None,
                    content: None,
                    state: None,
                    pinned: Some(pinned),
                    confidence: None,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!(
                "{} memory {}.",
                if pinned { "Pinned" } else { "Unpinned" },
                result.memory.id
            );
            Ok(())
        }
        MemoryCommand::Delete { memory_id, archive } => {
            let memory_id = parse_memory_id(&memory_id)?;
            if archive {
                let result = ctx
                    .client
                    .update_memory(MemoryUpdateParams {
                        memory_id,
                        title: None,
                        content: None,
                        state: Some(MemoryState::Archived),
                        pinned: None,
                        confidence: None,
                    })
                    .await
                    .ctx(&ctx.server)?;
                if ctx.out.json {
                    return ctx.out.result(&result);
                }
                println!("Archived memory {}.", result.memory.id);
                return Ok(());
            }

            let result = ctx
                .client
                .delete_memory(MemoryDeleteParams {
                    memory_id,
                    hard: true,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            if result.deleted {
                println!("Deleted memory {memory_id}.");
            } else {
                println!("Memory {memory_id} was not deleted.");
            }
            Ok(())
        }
        MemoryCommand::Versions { memory_id, limit } => {
            let memory_id = parse_memory_id(&memory_id)?;
            let result = ctx
                .client
                .memory_versions(MemoryVersionsParams { memory_id, limit })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            if result.versions.is_empty() {
                println!("No versions.");
                return Ok(());
            }
            let now = Utc::now();
            for version in &result.versions {
                println!(
                    "v{}  [{}]  {}/{}{}  by {}  {} ({})",
                    version.version,
                    version.state.as_str(),
                    version.tier.as_str(),
                    version.kind.as_str(),
                    if version.pinned { "  pinned" } else { "" },
                    version.edited_by,
                    render::format_timestamp(version.created_at),
                    render::format_relative(version.created_at, now)
                );
                if let Some(reason) = &version.reason {
                    println!("  reason: {reason}");
                }
                println!("  {}", version.title);
            }
            Ok(())
        }
        MemoryCommand::Conflicts { memory_id } => {
            let memory_id = parse_memory_id(&memory_id)?;
            let result = ctx
                .client
                .memory_conflicts(MemoryConflictsParams {
                    workspace_id: None,
                    memory_id,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            if result.conflicts.is_empty() {
                println!("No significant conflicts.");
                return Ok(());
            }
            for conflict in &result.conflicts {
                let memory = &conflict.memory;
                println!(
                    "{:.2}  [{}]  {}/{}  {}",
                    conflict.score,
                    memory.state.as_str(),
                    memory.tier.as_str(),
                    memory.kind.as_str(),
                    memory.title
                );
                println!("  {}  {}", memory.id, memory.content);
            }
            Ok(())
        }
        MemoryCommand::Promote { memory_id } => {
            let memory_id = parse_memory_id(&memory_id)?;
            let result = ctx
                .client
                .promote_memory(MemoryPromoteParams {
                    memory_id,
                    actor: None,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!("Promoted memory {} to core (pinned).", result.memory.id);
            Ok(())
        }
        MemoryCommand::Review {
            memory_id,
            approve,
            reject,
        } => {
            let approve = match (approve, reject) {
                (true, false) => true,
                (false, true) => false,
                _ => bail!("specify --approve or --reject"),
            };
            let memory_id = parse_memory_id(&memory_id)?;
            let result = ctx
                .client
                .review_memory(MemoryReviewParams {
                    memory_id,
                    approve,
                    actor: None,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!(
                "{} memory {} ({}).",
                if approve { "Approved" } else { "Rejected" },
                result.memory.id,
                result.memory.state.as_str()
            );
            Ok(())
        }
        MemoryCommand::Rollback {
            memory_id,
            version,
            reason,
        } => {
            if version < 1 {
                bail!("version must be greater than zero");
            }
            let memory_id = parse_memory_id(&memory_id)?;
            let result = ctx
                .client
                .rollback_memory(MemoryRollbackParams {
                    memory_id,
                    version,
                    actor: None,
                    reason,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!(
                "Rolled back memory {} to v{} (now {}).",
                result.memory.id,
                version,
                result.memory.state.as_str()
            );
            Ok(())
        }
        MemoryCommand::Export {
            path,
            include_secret,
            exclude_archived,
        } => {
            let result = ctx
                .client
                .memory_export(MemoryExportParams {
                    workspace_id: ctx.workspace,
                    path,
                    include_archived: !exclude_archived,
                    include_secret,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!(
                "Exported {} memories to {} ({} secret memories skipped).",
                result.memories, result.path, result.skipped_secret
            );
            Ok(())
        }
        MemoryCommand::Import {
            path,
            dry_run: _,
            merge,
            replace,
            promote,
            include_secret,
            confirm,
        } => {
            // Dry run is the default; `--dry-run` is accepted explicitly.
            let mode = if replace {
                "replace_scope"
            } else if merge {
                "merge"
            } else {
                "dry_run"
            };
            let result = ctx
                .client
                .memory_import(MemoryImportParams {
                    workspace_id: ctx.workspace,
                    path,
                    mode: mode.to_owned(),
                    include_secret,
                    promote_imported: promote,
                    confirm,
                })
                .await
                .ctx(&ctx.server)?;
            for error in &result.errors {
                eprintln!("error: {error}");
            }
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!("Import mode: {}", result.mode);
            println!(
                "Read {} · inserted {} · duplicates {} · quarantined {} · replaced {}",
                result.read,
                result.inserted,
                result.duplicates,
                result.quarantined,
                result.replaced
            );
            Ok(())
        }
    }
}

fn print_memories(memories: &[Memory], now: DateTime<Utc>) {
    if memories.is_empty() {
        println!("No memories.");
        return;
    }
    for memory in memories {
        println!(
            "{}  [{}]  {}/{}{}  {}",
            memory.id,
            memory.state.as_str(),
            memory.tier.as_str(),
            memory.kind.as_str(),
            if memory.pinned { "  pinned" } else { "" },
            memory.title
        );
        println!(
            "  updated {} ({})",
            render::format_timestamp(memory.updated_at),
            render::format_relative(memory.updated_at, now)
        );
    }
}

async fn cmd_email(ctx: &Ctx, command: EmailCommand) -> anyhow::Result<()> {
    match command {
        EmailCommand::Create {
            to,
            subject,
            body,
            in_reply_to,
        } => {
            let result = ctx
                .client
                .create_email_draft(EmailDraftCreateParams {
                    workspace_id: ctx.workspace,
                    to,
                    subject,
                    body,
                    in_reply_to,
                    references: Vec::new(),
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!(
                "Created email draft {} ({:?})",
                result.draft.id, result.draft.state
            );
            Ok(())
        }
        EmailCommand::List { state, limit } => {
            let state = state.as_deref().map(parse_email_draft_state).transpose()?;
            let result = ctx
                .client
                .list_email_drafts(EmailDraftListParams {
                    workspace_id: ctx.workspace,
                    state,
                    limit,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!("Email drafts ({})", result.drafts.len());
            for draft in &result.drafts {
                println!(
                    "  {}  {:?}  {}  {}",
                    draft.id, draft.state, draft.to_address, draft.subject
                );
            }
            Ok(())
        }
        EmailCommand::Submit { draft_id } => {
            let result = ctx
                .client
                .submit_email_draft(EmailDraftIdParams {
                    draft_id: parse_email_draft_id(&draft_id)?,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!("Draft {} submitted for approval", result.draft.id);
            Ok(())
        }
        EmailCommand::Approve {
            draft_id,
            approved_by,
        } => {
            let result = ctx
                .client
                .approve_email_draft(EmailDraftApproveParams {
                    draft_id: parse_email_draft_id(&draft_id)?,
                    approved_by,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!(
                "Draft {} approved and queued for delivery ({:?})",
                result.draft.id, result.draft.state
            );
            Ok(())
        }
        EmailCommand::Reject { draft_id, reason } => {
            let result = ctx
                .client
                .reject_email_draft(EmailDraftRejectParams {
                    draft_id: parse_email_draft_id(&draft_id)?,
                    reason,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!("Draft {} rejected", result.draft.id);
            Ok(())
        }
        EmailCommand::Cancel { draft_id, reason } => {
            let result = ctx
                .client
                .cancel_email_draft(EmailDraftCancelParams {
                    draft_id: parse_email_draft_id(&draft_id)?,
                    reason,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!(
                "Draft {} cancelled ({:?})",
                result.draft.id, result.draft.state
            );
            Ok(())
        }
    }
}

async fn cmd_feedback(ctx: &Ctx, command: FeedbackCommand) -> anyhow::Result<()> {
    match command {
        FeedbackCommand::Add {
            task_id,
            kind,
            comment,
            run,
        } => {
            let task_id = parse_task_id(&task_id)?;
            let kind = parse_feedback_kind(&kind)?;
            let run_id = run
                .as_deref()
                .map(|raw| {
                    raw.parse()
                        .map_err(|error| anyhow!("invalid run id `{raw}`: {error}"))
                })
                .transpose()?;
            let result = ctx
                .client
                .create_feedback(FeedbackCreateParams {
                    workspace_id: ctx.workspace,
                    task_id: Some(task_id),
                    run_id,
                    kind,
                    comment,
                    metadata: json!({"source": "cli"}),
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!(
                "Recorded feedback {} ({}) for task {} [{}]",
                result.feedback.id,
                result.feedback.kind.as_str(),
                task_id,
                result.feedback.state.as_str()
            );
            Ok(())
        }
        FeedbackCommand::List { task, limit } => {
            let task_id = task.as_deref().map(parse_task_id).transpose()?;
            let result = ctx
                .client
                .list_feedback(FeedbackListParams {
                    workspace_id: ctx.workspace,
                    task_id,
                    limit,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            if result.feedback.is_empty() {
                println!("No feedback.");
                return Ok(());
            }
            let now = Utc::now();
            println!(
                "{:<28} {:<12} {:<10} {:<12} {:>10}  COMMENT",
                "ID", "KIND", "STATE", "BY", "WHEN"
            );
            for feedback in result.feedback {
                println!(
                    "{:<28} {:<12} {:<10} {:<12} {:>10}  {}",
                    feedback.id,
                    feedback.kind.as_str(),
                    feedback.state.as_str(),
                    render::truncate(&feedback.created_by, 12),
                    render::format_relative(feedback.created_at, now),
                    render::truncate(feedback.comment.as_deref().unwrap_or("-"), 60)
                );
            }
            Ok(())
        }
        FeedbackCommand::Process { feedback_id } => {
            let feedback_id = feedback_id
                .parse()
                .map_err(|error| anyhow!("invalid feedback id `{feedback_id}`: {error}"))?;
            let result = ctx
                .client
                .process_feedback(FeedbackProcessParams { feedback_id })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            match result.candidate {
                Some(candidate) => println!(
                    "Processed feedback {} -> candidate memory {} ({}, scope {}, id {})",
                    result.feedback.id,
                    candidate.id,
                    candidate.state.as_str(),
                    candidate.scope.as_str(),
                    candidate.scope_id
                ),
                None => println!(
                    "Processed feedback {}; a candidate already exists or none was created.",
                    result.feedback.id
                ),
            }
            println!("Review it in the memory console before it takes effect.");
            Ok(())
        }
    }
}

async fn cmd_subscriptions(ctx: &Ctx, command: SubscriptionCommand) -> anyhow::Result<()> {
    match command {
        SubscriptionCommand::List { state, limit } => {
            let state = state.as_deref().map(parse_subscription_state).transpose()?;
            let result = ctx
                .client
                .list_subscriptions(SubscriptionListParams {
                    workspace_id: ctx.workspace,
                    state,
                    limit,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            if result.subscriptions.is_empty() {
                println!("No subscriptions.");
                return Ok(());
            }
            let now = Utc::now();
            println!(
                "{:<28} {:<12} {:<10} {:<12} {:<8} {:<14} TARGET",
                "ID", "KIND", "STATE", "ACTIVITY", "DIRECT", "THREAD"
            );
            for view in result.subscriptions {
                let subscription = view.subscription;
                let activity = subscription
                    .last_activity_at
                    .map(|at| render::format_relative(at, now))
                    .unwrap_or_else(|| "never".to_owned());
                let thread = subscription
                    .thread_id
                    .map(|id| render::truncate(&id.to_string(), 14))
                    .unwrap_or_else(|| "—".to_owned());
                println!(
                    "{:<28} {:<12} {:<10} {:<12} {:<8} {:<14} {}",
                    subscription.id,
                    subscription.kind.as_str(),
                    subscription.state.as_str(),
                    activity,
                    if view.direct_pass { "yes" } else { "no" },
                    thread,
                    render::truncate(&subscription.target, 48)
                );
            }
            Ok(())
        }
        SubscriptionCommand::Add {
            kind,
            target,
            thread,
            label,
        } => {
            let kind = parse_subscription_kind(&kind)?;
            let thread_id = thread
                .as_deref()
                .map(|raw| {
                    raw.parse()
                        .map_err(|error| anyhow!("invalid thread id `{raw}`: {error}"))
                })
                .transpose()?;
            let result = ctx
                .client
                .create_subscription(SubscriptionCreateParams {
                    workspace_id: ctx.workspace,
                    kind,
                    target,
                    thread_id,
                    label,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!(
                "Subscribed {} to {} [{}]",
                result.subscription.id,
                result.subscription.target,
                result.subscription.state.as_str()
            );
            Ok(())
        }
        SubscriptionCommand::Mute { subscription_id } => {
            set_subscription_state(ctx, &subscription_id, SubscriptionState::Muted).await
        }
        SubscriptionCommand::Unmute { subscription_id } => {
            set_subscription_state(ctx, &subscription_id, SubscriptionState::Active).await
        }
        SubscriptionCommand::Archive { subscription_id } => {
            set_subscription_state(ctx, &subscription_id, SubscriptionState::Archived).await
        }
        SubscriptionCommand::Delete { subscription_id } => {
            let subscription_id = parse_subscription_id(&subscription_id)?;
            let result = ctx
                .client
                .delete_subscription(SubscriptionDeleteParams { subscription_id })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!(
                "Deleted subscription {} ({})",
                result.subscription.id,
                result.subscription.kind.as_str()
            );
            Ok(())
        }
    }
}

async fn cmd_threads(ctx: &Ctx, command: ThreadCommand) -> anyhow::Result<()> {
    match command {
        ThreadCommand::Show { thread_id } => {
            let thread_id = thread_id
                .parse()
                .map_err(|error| anyhow!("invalid thread id `{thread_id}`: {error}"))?;
            let result = ctx
                .client
                .get_thread(ThreadGetParams { thread_id })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!("Thread {}", result.thread.id);
            println!(
                "  title       {}",
                result.thread.title.as_deref().unwrap_or("—")
            );
            println!("  external    {}", result.thread.external_id);
            match &result.channel {
                Some(channel) => {
                    println!("  channel     {} ({})", channel.id, channel.kind.as_str())
                }
                None => println!("  channel     {}", result.thread.channel_id),
            }
            println!(
                "  created     {}",
                render::format_timestamp(result.thread.created_at)
            );
            match result.direct_pass_task {
                Some(task_id) => println!("  direct pass {task_id}"),
                None => println!("  direct pass no active task"),
            }
            if let Some(project) = &result.project {
                println!("  project     {} ({})", project.name, project.id);
            }
            if result.tasks.is_empty() {
                println!("Tasks: none");
            } else {
                println!("Tasks ({}):", result.tasks.len());
                for task in &result.tasks {
                    println!(
                        "  {:<28} {:<18} {}",
                        task.id,
                        render::state_badge(task.state),
                        render::truncate(&task.title, 60)
                    );
                }
            }
            if result.triggers.is_empty() {
                println!("Triggers: none");
            } else {
                println!("Triggers ({}, oldest first):", result.triggers.len());
                for trigger in &result.triggers {
                    let actor = trigger.actor.as_deref().unwrap_or("unknown");
                    let suffix = if trigger.clipped { "…" } else { "" };
                    println!(
                        "  {} {:<16} {}{}",
                        render::format_timestamp(trigger.received_at),
                        actor,
                        render::truncate(&trigger.text, 100),
                        suffix
                    );
                }
            }
            if result.subscriptions.is_empty() {
                println!("Subscriptions: none");
            } else {
                println!("Subscriptions ({}):", result.subscriptions.len());
                for subscription in &result.subscriptions {
                    println!(
                        "  {:<28} {:<14} {:<10} {}",
                        subscription.id,
                        subscription.kind.as_str(),
                        subscription.state.as_str(),
                        subscription
                            .label
                            .as_deref()
                            .unwrap_or(&subscription.target)
                    );
                }
            }
            Ok(())
        }
    }
}

async fn set_subscription_state(
    ctx: &Ctx,
    raw_id: &str,
    state: SubscriptionState,
) -> anyhow::Result<()> {
    let subscription_id = parse_subscription_id(raw_id)?;
    let result = ctx
        .client
        .update_subscription(SubscriptionUpdateParams {
            subscription_id,
            state,
        })
        .await
        .ctx(&ctx.server)?;
    if ctx.out.json {
        return ctx.out.result(&result);
    }
    println!(
        "Subscription {} is now {}",
        result.subscription.id,
        result.subscription.state.as_str()
    );
    Ok(())
}

fn parse_subscription_kind(value: &str) -> anyhow::Result<SubscriptionKind> {
    SubscriptionKind::from_wire(&value.trim().to_ascii_lowercase()).ok_or_else(|| {
        anyhow!("invalid subscription kind `{value}` (thread, pr, email_thread, group_topic)")
    })
}

async fn cmd_watches(ctx: &Ctx, command: WatchCommand) -> anyhow::Result<()> {
    match command {
        WatchCommand::List { enabled, limit } => {
            let result = ctx
                .client
                .list_watches(WatchListParams {
                    workspace_id: ctx.workspace,
                    enabled_only: enabled,
                    limit,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            if result.watches.is_empty() {
                println!("No watches.");
                return Ok(());
            }
            let now = Utc::now();
            println!(
                "{:<28} {:<8} {:<10} {:>8} {:<10} NAME",
                "ID", "STATE", "ACTION", "COOLDOWN", "CREATED"
            );
            for watch in result.watches {
                println!(
                    "{:<28} {:<8} {:<10} {:>7}s {:<10} {}",
                    watch.id,
                    if watch.enabled { "enabled" } else { "disabled" },
                    watch.action.as_str(),
                    watch.cooldown_secs,
                    render::format_relative(watch.created_at, now),
                    render::truncate(&watch.name, 48)
                );
            }
            Ok(())
        }
        WatchCommand::Add {
            name,
            action,
            channels,
            actors,
            keywords_all,
            keywords_any,
            cooldown,
            max_hits_hour,
            disabled,
            case_sensitive,
        } => {
            let action = parse_watch_action(&action)?;
            let channel_kinds = channels
                .iter()
                .map(|kind| parse_channel_kind(kind))
                .collect::<anyhow::Result<Vec<_>>>()?;
            let condition = WatchCondition {
                channel_kinds,
                actors,
                keywords_all,
                keywords_any,
                case_insensitive: !case_sensitive,
            };
            let result = ctx
                .client
                .create_watch(WatchCreateParams {
                    workspace_id: ctx.workspace,
                    name,
                    condition,
                    action,
                    cooldown_secs: cooldown,
                    max_hits_per_hour: max_hits_hour,
                    enabled: !disabled,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!(
                "Created watch {} ({}; {})",
                result.watch.id,
                result.watch.action.as_str(),
                if result.watch.enabled {
                    "enabled"
                } else {
                    "disabled"
                }
            );
            Ok(())
        }
        WatchCommand::Test {
            watch_id,
            text,
            channel,
            actor,
        } => {
            let watch_id = parse_watch_id(&watch_id)?;
            let channel_kind = channel.as_deref().map(parse_channel_kind).transpose()?;
            let result = ctx
                .client
                .test_watch(WatchTestParams {
                    watch_id,
                    text,
                    channel_kind,
                    actor,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!(
                "{}: {}",
                if result.matched {
                    "matched"
                } else {
                    "not matched"
                },
                result.reason
            );
            Ok(())
        }
        WatchCommand::Hits { watch, limit } => {
            let watch_id = watch.as_deref().map(parse_watch_id).transpose()?;
            let result = ctx
                .client
                .list_watch_hits(WatchHitsParams {
                    workspace_id: ctx.workspace,
                    watch_id,
                    limit,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            if result.hits.is_empty() {
                println!("No watch hits.");
                return Ok(());
            }
            let now = Utc::now();
            println!(
                "{:<26} {:<28} {:<14} {:<10} {:<14} {:<10} TASK",
                "HIT", "WATCH", "OUTCOME", "ACTION", "FEEDBACK", "WHEN"
            );
            for hit in result.hits {
                println!(
                    "{:<26} {:<28} {:<14} {:<10} {:<14} {:<10} {}",
                    hit.id,
                    render::truncate(&hit.watch_id.to_string(), 28),
                    hit.outcome.as_str(),
                    hit.action.as_str(),
                    hit.feedback.map(|value| value.as_str()).unwrap_or("-"),
                    render::format_relative(hit.matched_at, now),
                    hit.task_id
                        .map(|id| render::truncate(&id.to_string(), 26))
                        .unwrap_or_else(|| "-".to_owned())
                );
            }
            Ok(())
        }
        WatchCommand::HitFeedback { hit_id, feedback } => {
            let hit_id = parse_watch_hit_id(&hit_id)?;
            let feedback = parse_watch_feedback(&feedback)?;
            let result = ctx
                .client
                .set_watch_hit_feedback(WatchHitFeedbackParams { hit_id, feedback })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!("Rated hit {} as {}.", result.hit.id, feedback.as_str());
            Ok(())
        }
        WatchCommand::Delete { watch_id } => {
            let watch_id = parse_watch_id(&watch_id)?;
            let result = ctx
                .client
                .delete_watch(WatchDeleteParams { watch_id })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!("Deleted watch {} ({})", result.watch.id, result.watch.name);
            Ok(())
        }
        WatchCommand::Toggle { watch_id, state } => {
            let watch_id = parse_watch_id(&watch_id)?;
            let enabled = match state.trim().to_ascii_lowercase().as_str() {
                "on" | "enable" | "enabled" => true,
                "off" | "disable" | "disabled" => false,
                _ => bail!("invalid watch state `{state}` (on or off)"),
            };
            let result = ctx
                .client
                .update_watch(WatchUpdateParams {
                    watch_id,
                    name: None,
                    condition: None,
                    action: None,
                    cooldown_secs: None,
                    max_hits_per_hour: None,
                    enabled: Some(enabled),
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!(
                "Watch {} is now {}",
                result.watch.id,
                if result.watch.enabled {
                    "enabled"
                } else {
                    "disabled"
                }
            );
            Ok(())
        }
    }
}

async fn cmd_projects(ctx: &Ctx, command: ProjectCommand) -> anyhow::Result<()> {
    match command {
        ProjectCommand::List { status, limit } => {
            let status = status.as_deref().map(parse_project_status).transpose()?;
            let result = ctx
                .client
                .list_projects(ProjectListParams {
                    workspace_id: ctx.workspace,
                    status,
                    limit,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            if result.projects.is_empty() {
                println!("No projects.");
                return Ok(());
            }
            let now = Utc::now();
            println!(
                "{:<28} {:<10} {:<18} {:>7} {:<6} NAME",
                "ID", "STATUS", "UPDATED", "MEMBERS", "RISK"
            );
            for project in result.projects {
                println!(
                    "{:<28} {:<10} {:<18} {:>7} {:<6} {}",
                    project.id,
                    project.status.as_str(),
                    render::format_relative(project.updated_at, now),
                    project.members.len(),
                    project
                        .policy
                        .risk_ceiling
                        .map(|risk| risk.to_string())
                        .unwrap_or_else(|| "-".to_owned()),
                    render::truncate(&project.name, 48)
                );
            }
            Ok(())
        }
        ProjectCommand::Create {
            name,
            goal,
            autonomy,
            risk_ceiling,
            memory_scope,
            members,
        } => {
            let policy = ProjectPolicy {
                autonomy: autonomy.as_deref().map(parse_autonomy).transpose()?,
                risk_ceiling: risk_ceiling.as_deref().map(parse_risk).transpose()?,
                memory_scope,
            };
            let result = ctx
                .client
                .create_project(ProjectCreateParams {
                    workspace_id: ctx.workspace,
                    name,
                    goal,
                    policy,
                    members,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!(
                "Created project {} ({} · {})",
                result.project.id,
                result.project.name,
                result.project.status.as_str()
            );
            Ok(())
        }
        ProjectCommand::Show { project_id } => {
            let project_id = parse_project_id(&project_id)?;
            let result = ctx
                .client
                .get_project(ProjectIdParams { project_id })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            let project = &result.project;
            println!("Project {} [{}]", project.id, project.status.as_str());
            println!("  name:    {}", project.name);
            if let Some(goal) = &project.goal {
                println!("  goal:    {goal}");
            }
            println!(
                "  members: {}",
                if project.members.is_empty() {
                    "-".to_owned()
                } else {
                    project.members.join(", ")
                }
            );
            println!(
                "  policy:  autonomy={} risk={} memory_scope={}",
                project
                    .policy
                    .autonomy
                    .map(|value| value.to_string())
                    .unwrap_or_else(|| "inherit".to_owned()),
                project
                    .policy
                    .risk_ceiling
                    .map(|value| value.to_string())
                    .unwrap_or_else(|| "inherit".to_owned()),
                project.policy.memory_scope.as_deref().unwrap_or("-")
            );
            if result.items.is_empty() {
                println!("  items:   none");
            } else {
                println!("  items:");
                for item in result.items {
                    println!(
                        "    {:<13} {} ({})",
                        item.kind.as_str(),
                        item.item_id,
                        item.id
                    );
                }
            }
            Ok(())
        }
        ProjectCommand::Archive { project_id } => set_project_status(ctx, &project_id, true).await,
        ProjectCommand::Restore { project_id } => set_project_status(ctx, &project_id, false).await,
        ProjectCommand::Delete { project_id } => {
            let project_id = parse_project_id(&project_id)?;
            let result = ctx
                .client
                .delete_project(ProjectIdParams { project_id })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!(
                "Deleted project {} ({}); tasks keep their history",
                result.project.id, result.project.name
            );
            Ok(())
        }
        ProjectCommand::Tasks { project_id, limit } => {
            let project_id = parse_project_id(&project_id)?;
            let result = ctx
                .client
                .list_project_tasks(ProjectTasksParams { project_id, limit })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            if result.tasks.is_empty() {
                println!("No tasks in this project.");
                return Ok(());
            }
            let now = Utc::now();
            println!("{:<28} {:<14} {:<40} CREATED", "ID", "STATE", "TITLE");
            for task in result.tasks {
                println!(
                    "{:<28} {:<14} {:<40} {}",
                    task.id,
                    render::state_badge(task.state),
                    render::truncate(&task.title, 40),
                    render::format_relative(task.created_at, now)
                );
            }
            Ok(())
        }
    }
}

async fn set_project_status(ctx: &Ctx, raw_id: &str, archive: bool) -> anyhow::Result<()> {
    let project_id = parse_project_id(raw_id)?;
    let params = ProjectIdParams { project_id };
    let result = if archive {
        ctx.client.archive_project(params).await
    } else {
        ctx.client.restore_project(params).await
    }
    .ctx(&ctx.server)?;
    if ctx.out.json {
        return ctx.out.result(&result);
    }
    println!(
        "Project {} is now {}",
        result.project.id,
        result.project.status.as_str()
    );
    Ok(())
}

async fn cmd_skills(ctx: &Ctx, command: SkillCommand) -> anyhow::Result<()> {
    match command {
        SkillCommand::Extract { task_id } => {
            let task_id = parse_task_id(&task_id)?;
            let result = ctx
                .client
                .extract_skill(SkillExtractParams { task_id })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            let skill = &result.skill;
            println!(
                "Extracted skill {} v{} ({})",
                skill.id,
                skill.version,
                skill.state.as_str()
            );
            println!("  name:  {}", skill.name);
            if let Some(description) = &skill.description {
                println!("  about: {}", render::truncate(description, 80));
            }
            println!(
                "  tools: {}",
                if skill.permissions.tools.is_empty() {
                    "-".to_owned()
                } else {
                    skill.permissions.tools.join(", ")
                }
            );
            println!("  steps: {}", skill.steps.len());
            Ok(())
        }
        SkillCommand::List { state, limit } => {
            let state = state.as_deref().map(parse_skill_state).transpose()?;
            let result = ctx
                .client
                .list_skills(SkillListParams {
                    workspace_id: ctx.workspace,
                    state,
                    limit,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            if result.skills.is_empty() {
                println!("No skills.");
                return Ok(());
            }
            let now = Utc::now();
            println!(
                "{:<28} {:>7} {:<9} {:<4} {:>5} {:<30} NAME",
                "ID", "VERSION", "STATE", "RISK", "STEPS", "UPDATED"
            );
            for skill in result.skills {
                println!(
                    "{:<28} {:>7} {:<9} {:<4} {:>5} {:<30} {}",
                    skill.id,
                    skill.version,
                    skill.state.as_str(),
                    skill
                        .permissions
                        .max_risk
                        .map(|risk| risk.to_string())
                        .unwrap_or_else(|| "-".to_owned()),
                    skill.steps.len(),
                    render::format_relative(skill.updated_at, now),
                    render::truncate(&skill.name, 48)
                );
            }
            Ok(())
        }
        SkillCommand::Show { skill_id } => {
            let skill_id = parse_skill_id(&skill_id)?;
            let result = ctx
                .client
                .get_skill(SkillIdParams { skill_id })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            let skill = &result.skill;
            println!(
                "Skill {} v{} [{}]",
                skill.id,
                skill.version,
                skill.state.as_str()
            );
            println!("  key:      {}", skill.skill_key);
            println!("  name:     {}", skill.name);
            if let Some(description) = &skill.description {
                println!("  about:    {description}");
            }
            println!("  created:  {} by {}", skill.created_by, skill.created_at);
            println!(
                "  source:   {}",
                skill
                    .source_task_id
                    .map(|task_id| task_id.to_string())
                    .unwrap_or_else(|| "-".to_owned())
            );
            println!(
                "  project:  {}",
                skill
                    .project_id
                    .map(|project_id| project_id.to_string())
                    .unwrap_or_else(|| "-".to_owned())
            );
            println!(
                "  tools:    {}",
                if skill.permissions.tools.is_empty() {
                    "-".to_owned()
                } else {
                    skill.permissions.tools.join(", ")
                }
            );
            println!(
                "  risk:     {} (approval required: {})",
                skill
                    .permissions
                    .max_risk
                    .map(|risk| risk.to_string())
                    .unwrap_or_else(|| "-".to_owned()),
                if skill.permissions.requires_approval {
                    "yes"
                } else {
                    "no"
                }
            );
            if skill.steps.is_empty() {
                println!("  steps:    none");
            } else {
                println!("  steps:");
                for (index, step) in skill.steps.iter().enumerate() {
                    println!(
                        "    {}. {:<16} risk={:<4} approved={:<5} {}",
                        index + 1,
                        step.tool,
                        step.risk
                            .map(|risk| risk.to_string())
                            .unwrap_or_else(|| "-".to_owned()),
                        match step.approved {
                            Some(true) => "yes",
                            Some(false) => "no",
                            None => "-",
                        },
                        step.summary
                    );
                    println!(
                        "       {}",
                        render::truncate(&step.arguments.to_string(), 120)
                    );
                }
            }
            Ok(())
        }
        SkillCommand::Run {
            skill_id,
            input,
            project,
            device,
        } => {
            let skill_id = parse_skill_id(&skill_id)?;
            let project_id = project.as_deref().map(parse_project_id).transpose()?;
            let device = device.as_deref().map(parse_device_id).transpose()?;
            let result = ctx
                .client
                .reuse_skill(SkillReuseParams {
                    skill_id,
                    input,
                    project_id,
                    device,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!(
                "Started task {} {} from skill {}",
                result.task.id,
                render::state_badge(result.task.state),
                skill_id
            );
            println!("  run:      {}", result.run.id);
            println!("  title:    {}", result.task.title);
            Ok(())
        }
        SkillCommand::Update {
            skill_id,
            name,
            description,
        } => {
            if name.is_none() && description.is_none() {
                bail!("provide --name and/or --description");
            }
            let skill_id = parse_skill_id(&skill_id)?;
            let result = ctx
                .client
                .update_skill(SkillUpdateParams {
                    skill_id,
                    name,
                    description,
                    steps: None,
                    permissions: None,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!(
                "Updated skill {} ({} · {})",
                result.skill.id,
                result.skill.name,
                result.skill.state.as_str()
            );
            Ok(())
        }
        SkillCommand::Activate { skill_id } => set_skill_state(ctx, &skill_id, true).await,
        SkillCommand::NewVersion { skill_id } => {
            let skill_id = parse_skill_id(&skill_id)?;
            let result = ctx
                .client
                .new_skill_version(SkillIdParams { skill_id })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            let skill = &result.skill;
            println!(
                "Created skill {} v{} ({}) from lineage {}",
                skill.id,
                skill.version,
                skill.state.as_str(),
                skill.skill_key
            );
            Ok(())
        }
        SkillCommand::Archive { skill_id } => set_skill_state(ctx, &skill_id, false).await,
    }
}

async fn set_skill_state(ctx: &Ctx, raw_id: &str, activate: bool) -> anyhow::Result<()> {
    let skill_id = parse_skill_id(raw_id)?;
    let params = SkillIdParams { skill_id };
    let result = if activate {
        ctx.client.activate_skill(params).await
    } else {
        ctx.client.archive_skill(params).await
    }
    .ctx(&ctx.server)?;
    if ctx.out.json {
        return ctx.out.result(&result);
    }
    println!(
        "Skill {} v{} is now {}",
        result.skill.id,
        result.skill.version,
        result.skill.state.as_str()
    );
    Ok(())
}

fn parse_skill_id(raw: &str) -> anyhow::Result<SkillId> {
    raw.parse()
        .map_err(|error| anyhow!("invalid skill id `{raw}`: {error}"))
}

fn parse_skill_state(value: &str) -> anyhow::Result<SkillState> {
    SkillState::from_wire(&value.trim().to_ascii_lowercase())
        .ok_or_else(|| anyhow!("invalid skill state `{value}` (draft, active, archived)"))
}

fn parse_project_id(raw: &str) -> anyhow::Result<ProjectId> {
    raw.parse()
        .map_err(|error| anyhow!("invalid project id `{raw}`: {error}"))
}

fn parse_project_status(value: &str) -> anyhow::Result<ProjectStatus> {
    ProjectStatus::from_wire(&value.trim().to_ascii_lowercase())
        .ok_or_else(|| anyhow!("invalid project status `{value}` (active, archived)"))
}

fn parse_watch_id(raw: &str) -> anyhow::Result<WatchId> {
    raw.parse()
        .map_err(|error| anyhow!("invalid watch id `{raw}`: {error}"))
}

fn parse_watch_action(value: &str) -> anyhow::Result<WatchAction> {
    WatchAction::from_wire(&value.trim().to_ascii_lowercase())
        .ok_or_else(|| anyhow!("invalid watch action `{value}` (notify, auto_task, ignore)"))
}

fn parse_watch_hit_id(raw: &str) -> anyhow::Result<WatchHitId> {
    raw.trim()
        .parse()
        .map_err(|error| anyhow!("invalid watch hit id `{raw}`: {error}"))
}

fn parse_watch_feedback(value: &str) -> anyhow::Result<WatchFeedback> {
    let normalized = value.trim().to_ascii_lowercase().replace('-', "_");
    WatchFeedback::from_wire(&normalized)
        .ok_or_else(|| anyhow!("invalid watch feedback `{value}` (useful or false-positive)"))
}

fn parse_channel_kind(value: &str) -> anyhow::Result<ChannelKind> {
    ChannelKind::from_wire(&value.trim().to_ascii_lowercase()).ok_or_else(|| {
        anyhow!("invalid channel kind `{value}` (cli, feishu, email, webhook, timer, web, github)")
    })
}

fn parse_subscription_state(value: &str) -> anyhow::Result<SubscriptionState> {
    SubscriptionState::from_wire(&value.trim().to_ascii_lowercase())
        .ok_or_else(|| anyhow!("invalid subscription state `{value}` (active, muted, archived)"))
}

fn parse_subscription_id(raw: &str) -> anyhow::Result<sbot_domain::SubscriptionId> {
    raw.parse()
        .map_err(|error| anyhow!("invalid subscription id `{raw}`: {error}"))
}

fn parse_feedback_kind(value: &str) -> anyhow::Result<FeedbackKind> {
    FeedbackKind::from_wire(&value.trim().to_ascii_lowercase()).ok_or_else(|| {
        anyhow!("invalid feedback kind `{value}` (up, down, correction, remember, forget)")
    })
}

fn parse_email_draft_id(value: &str) -> anyhow::Result<sbot_domain::EmailDraftId> {
    value
        .parse()
        .map_err(|_| anyhow!("invalid email draft id `{value}`"))
}

fn parse_email_draft_state(value: &str) -> anyhow::Result<sbot_domain::EmailDraftState> {
    match value.trim().to_ascii_lowercase().as_str() {
        "draft" => Ok(sbot_domain::EmailDraftState::Draft),
        "pending_approval" | "pending" => Ok(sbot_domain::EmailDraftState::PendingApproval),
        "approved" => Ok(sbot_domain::EmailDraftState::Approved),
        "rejected" => Ok(sbot_domain::EmailDraftState::Rejected),
        "queued" => Ok(sbot_domain::EmailDraftState::Queued),
        other => bail!("invalid email draft state `{other}`"),
    }
}

/// Poll the bot transcript until this turn produces an assistant/system reply.
async fn wait_for_bot_reply(
    ctx: &Ctx,
    bot_id: sbot_domain::BotId,
    since: DateTime<Utc>,
) -> anyhow::Result<Option<String>> {
    let mut idle = 0;
    for _ in 0..240 {
        let view = ctx
            .client
            .get_bot(BotIdParams {
                bot_id,
                thread_id: None,
                before: None,
                limit: None,
            })
            .await
            .ctx(&ctx.server)?;
        if let Some(message) = view.messages.iter().rev().find(|message| {
            matches!(
                message.role,
                sbot_domain::BotMessageRole::Assistant | sbot_domain::BotMessageRole::System
            ) && message.created_at >= since
        }) {
            return Ok(Some(message.content.clone()));
        }
        if view.thinking {
            idle = 0;
        } else {
            idle += 1;
        }
        if idle >= 10 {
            return Ok(None);
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    Ok(None)
}

async fn cmd_bot(ctx: &Ctx, command: BotCommand) -> anyhow::Result<()> {
    match command {
        BotCommand::List => {
            let result = ctx
                .client
                .list_bots(BotListParams {
                    workspace_id: ctx.workspace,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!("Bots ({})", result.bots.len());
            for bot in &result.bots {
                println!(
                    "  {}  {}{}  kind={:?}  model={}",
                    bot.id,
                    bot.name,
                    if bot.is_default { "  [default]" } else { "" },
                    bot.kind,
                    bot.model.as_deref().unwrap_or("<role default>")
                );
            }
            Ok(())
        }
        BotCommand::Create {
            name,
            instructions,
            model,
        } => {
            let result = ctx
                .client
                .create_bot(BotCreateParams {
                    workspace_id: ctx.workspace,
                    name,
                    instructions,
                    model,
                    worker_model: None,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!(
                "Created bot {} ({}){}",
                result.bot.id,
                result.bot.name,
                if result.bot.is_default {
                    " as the workspace default"
                } else {
                    ""
                }
            );
            Ok(())
        }
        BotCommand::Get { bot_id, thread } => {
            let bot_id = parse_bot_id(&bot_id)?;
            let thread_id = thread.as_deref().map(parse_thread_id).transpose()?;
            let result = ctx
                .client
                .get_bot(BotIdParams {
                    bot_id,
                    thread_id,
                    before: None,
                    limit: None,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!(
                "Bot {} ({}){}{}",
                result.bot.name,
                result.bot.id,
                if result.bot.is_default {
                    " [default]"
                } else {
                    ""
                },
                if result.thinking { " [thinking]" } else { "" }
            );
            for message in &result.messages {
                let tag = match message.role {
                    sbot_domain::BotMessageRole::User => "you",
                    sbot_domain::BotMessageRole::Assistant => "bot",
                    sbot_domain::BotMessageRole::Event => "event",
                    sbot_domain::BotMessageRole::Report => "report",
                    sbot_domain::BotMessageRole::System => "system",
                };
                println!("  [{tag}] {}", message.content);
            }
            if !result.tasks.is_empty() {
                println!("Workers ({})", result.tasks.len());
                for task in &result.tasks {
                    println!("  {}  {}  {}", task.id, task.title, wire_label(&task.state));
                }
            }
            Ok(())
        }
        BotCommand::Say { bot_id, message } => {
            let bot_id = parse_bot_id(&bot_id)?;
            let result = ctx
                .client
                .send_bot_message(BotMessageParams {
                    bot_id,
                    content: message,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            match wait_for_bot_reply(ctx, bot_id, result.message.created_at).await? {
                Some(reply) => println!("{reply}"),
                None => println!("(no reply yet; the bot is still thinking)"),
            }
            Ok(())
        }
        BotCommand::SetDefault { bot_id } => {
            let bot_id = parse_bot_id(&bot_id)?;
            let result = ctx
                .client
                .set_default_bot(BotSetDefaultParams { bot_id })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!(
                "Bot {} ({}) is now the workspace default",
                result.bot.id, result.bot.name
            );
            Ok(())
        }
        BotCommand::Bind {
            bot_id,
            channel,
            thread,
        } => {
            if channel.is_none() == thread.is_none() {
                bail!("pass exactly one of --channel or --thread");
            }
            let bot_id = parse_bot_id(&bot_id)?;
            let channel_id = channel.as_deref().map(parse_channel_id).transpose()?;
            let thread_id = thread.as_deref().map(parse_thread_id).transpose()?;
            let result = ctx
                .client
                .bind_bot(BotBindParams {
                    bot_id,
                    channel_id,
                    thread_id,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            let target = result
                .binding
                .channel_id
                .map(|id| format!("channel {id}"))
                .or_else(|| result.binding.thread_id.map(|id| format!("thread {id}")))
                .unwrap_or_else(|| "workspace".to_owned());
            println!(
                "Bound bot {} to {} ({})",
                result.binding.bot_id, target, result.binding.id
            );
            Ok(())
        }
        BotCommand::Unbind { binding_id } => {
            let binding_id = parse_binding_id(&binding_id)?;
            let result = ctx
                .client
                .unbind_bot(BotUnbindParams { binding_id })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!("Removed binding {}", result.binding.id);
            Ok(())
        }
        BotCommand::Bindings { bot_id } => {
            let bot_id = bot_id.as_deref().map(parse_bot_id).transpose()?;
            let result = ctx
                .client
                .list_bot_bindings(BotBindingsParams {
                    workspace_id: ctx.workspace,
                    bot_id,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!("Bindings ({})", result.bindings.len());
            for binding in &result.bindings {
                let target = binding
                    .channel_id
                    .map(|id| format!("channel {id}"))
                    .or_else(|| binding.thread_id.map(|id| format!("thread {id}")))
                    .unwrap_or_else(|| "workspace".to_owned());
                println!(
                    "  {}  bot {}  {}  created {}",
                    binding.id,
                    binding.bot_id,
                    target,
                    render::format_timestamp(binding.created_at)
                );
            }
            Ok(())
        }
        BotCommand::Threads { bot_id } => {
            let bot_id = parse_bot_id(&bot_id)?;
            let result = ctx
                .client
                .list_bot_threads(BotThreadsParams { bot_id })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!("Threads ({})", result.threads.len());
            for thread in &result.threads {
                println!(
                    "  {}  {} 条  {}  {}",
                    thread.thread_id,
                    thread.message_count,
                    render::format_timestamp(thread.last_at),
                    crate::render::truncate(&thread.preview, 60)
                );
            }
            Ok(())
        }
        BotCommand::Delete { bot_id, yes } => {
            if !yes {
                bail!("deleting a bot is permanent; pass --yes to confirm");
            }
            let bot_id = parse_bot_id(&bot_id)?;
            let result = ctx
                .client
                .delete_bot(BotDeleteParams {
                    bot_id,
                    confirm: true,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!("Deleted bot {}", result.bot_id);
            if let Some(next) = result.promoted_default {
                println!("Bot {next} is now the workspace default");
            }
            Ok(())
        }
    }
}

async fn cmd_device(ctx: &Ctx, command: DeviceCommand) -> anyhow::Result<()> {
    match command {
        DeviceCommand::List => {
            let result = ctx
                .client
                .list_devices(DeviceListParams {
                    workspace_id: ctx.workspace,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }

            let now = Utc::now();
            println!("Devices ({})", result.devices.len());
            for device in &result.devices {
                let last_seen = device
                    .last_seen_at
                    .map(|ts| {
                        format!(
                            "{} ({})",
                            render::format_timestamp(ts),
                            render::format_relative(ts, now)
                        )
                    })
                    .unwrap_or_else(|| "never".to_owned());
                println!(
                    "  {}  {}  {}  {}  last seen {}",
                    device.id,
                    device.name,
                    device.platform,
                    wire_label(&device.status),
                    last_seen
                );
            }
            println!("Paired clients ({})", result.paired_clients.len());
            for client in &result.paired_clients {
                let last_seen = client
                    .last_seen_at
                    .map(|ts| render::format_relative(ts, now))
                    .unwrap_or_else(|| "never".to_owned());
                println!(
                    "  {}  {}  {}  created {}  last seen {}{}",
                    client.sid,
                    client.name,
                    client.platform,
                    render::format_timestamp(client.created_at),
                    last_seen,
                    if client.revoked { "  [revoked]" } else { "" }
                );
            }
            Ok(())
        }
        DeviceCommand::Register {
            name,
            platform,
            capabilities,
        } => {
            let result = ctx
                .client
                .register_device(DeviceRegisterParams {
                    workspace_id: ctx.workspace,
                    name,
                    platform,
                    capabilities,
                    public_key: None,
                    max_concurrent_tasks: sbot_domain::DEVICE_DEFAULT_MAX_CONCURRENT_TASKS,
                    max_daily_tasks: 0,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!(
                "Registered device {} ({}, {})",
                result.device.id, result.device.name, result.device.platform
            );
            Ok(())
        }
        DeviceCommand::Heartbeat { device_id } => {
            let device_id = device_id
                .parse()
                .map_err(|_| anyhow::anyhow!("invalid device id `{device_id}`"))?;
            let result = ctx
                .client
                .heartbeat_device(DeviceHeartbeatParams {
                    device_id,
                    capabilities: None,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!(
                "Device {} is {}; resumed {} task(s)",
                result.device.id,
                wire_label(&result.device.status),
                result.resumed_tasks.len()
            );
            Ok(())
        }
        DeviceCommand::EnrollTicket {
            device_id,
            ttl_secs,
            ca_out,
        } => {
            let device_id = device_id.as_deref().map(parse_device_id).transpose()?;
            let result = ctx
                .client
                .issue_device_enroll_ticket(DeviceEnrollTicketParams {
                    workspace_id: ctx.workspace,
                    device_id,
                    ttl_secs,
                })
                .await
                .ctx(&ctx.server)?;
            let written_ca = if let Some(path) = &ca_out {
                std::fs::write(path, &result.ca_pem)
                    .with_context(|| format!("writing {}", path.display()))?;
                Some(path.clone())
            } else {
                None
            };
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!("Enrollment ticket (single use): {}", result.token);
            println!("  workspace: {}", result.workspace_id);
            if let Some(device) = result.device_id {
                println!("  device: {device}");
            }
            println!("  expires: {}", render::format_timestamp(result.expires_at));
            println!("  CA fingerprint: {}", result.ca_fingerprint);
            if let Some(path) = written_ca {
                println!("  CA certificate: {}", path.display());
            }
            println!(
                "Run: sbot-executor enroll --core <host:port> --token <token>                  --device-id <dev_...> --workspace-id {} --ca-cert <ca.pem> --out-dir <dir>",
                result.workspace_id
            );
            Ok(())
        }
        DeviceCommand::Executors => {
            let result = ctx.client.list_executors().await.ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            if !result.enabled {
                println!("Remote executors are disabled on this daemon.");
                return Ok(());
            }
            println!("Executor sessions ({})", result.sessions.len());
            for session in &result.sessions {
                println!(
                    "  {}  {}  {}  tools={}  connected {}",
                    session.device_id,
                    session.workspace_id,
                    session.session_id,
                    session.capabilities.len(),
                    render::format_timestamp(session.connected_at)
                );
            }
            Ok(())
        }
        DeviceCommand::Quota {
            device_id,
            max_concurrent,
            max_daily,
        } => {
            let device_id = parse_device_id(&device_id)?;
            let result = ctx
                .client
                .set_device_quotas(DeviceQuotasSetParams {
                    device_id,
                    max_concurrent_tasks: max_concurrent,
                    max_daily_tasks: max_daily,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            let daily = if result.device.max_daily_tasks == 0 {
                "unlimited".to_owned()
            } else {
                result.device.max_daily_tasks.to_string()
            };
            println!(
                "Device {} quotas: max concurrent {}, max daily {}",
                result.device.id, result.device.max_concurrent_tasks, daily
            );
            Ok(())
        }
        DeviceCommand::Pair { mode, endpoint } => {
            let result = ctx
                .client
                .pairing_create(PairingCreateParams {
                    endpoint,
                    connection_mode: Some(mode),
                    ..Default::default()
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!("Pairing session {}", result.sid);
            println!("  code: {}", result.code);
            println!("  endpoint: {}", result.endpoint);
            println!("  protocol: {}", result.protocol_version);
            println!(
                "  expires: {} ({})",
                render::format_timestamp(result.expires_at),
                render::format_relative(result.expires_at, Utc::now())
            );
            println!(
                "Open {} and enter the code {}.",
                result.endpoint, result.code
            );
            Ok(())
        }
        DeviceCommand::Status { sid } => {
            let result = ctx
                .client
                .pairing_status(PairingStatusParams { sid })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!(
                "Pairing {}: {}  expires {} ({})",
                result.sid,
                if result.claimed {
                    "claimed"
                } else {
                    "waiting for claim"
                },
                render::format_timestamp(result.expires_at),
                render::format_relative(result.expires_at, Utc::now())
            );
            Ok(())
        }
        DeviceCommand::Revoke { sid } => {
            let params = PairingRevokeParams { sid: sid.clone() };
            let result = ctx
                .client
                .rpc(methods::PAIRING_REVOKE, serde_json::to_value(&params)?)
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!("Revoked pairing session {sid}.");
            Ok(())
        }
    }
}

fn print_member_list(members: &[WorkspaceMember]) {
    if members.is_empty() {
        println!("No members.");
        return;
    }
    println!("Members ({})", members.len());
    for member in members {
        println!(
            "  {}  {}  {}",
            member.user_id,
            member.role.as_str(),
            member.status.as_str()
        );
    }
}

fn print_delegation_list(delegations: &[ApprovalDelegation]) {
    if delegations.is_empty() {
        println!("No delegations.");
        return;
    }
    println!("Delegations ({})", delegations.len());
    for delegation in delegations {
        let target = delegation.scope_ref.as_deref().unwrap_or("*");
        let expires = delegation
            .expires_at
            .map(render::format_timestamp)
            .unwrap_or_else(|| "never".to_owned());
        println!(
            "  {}  {} -> {}  {}:{}  {}  expires {}",
            delegation.id,
            delegation.from_user,
            delegation.to_user,
            delegation.scope.as_str(),
            target,
            delegation.state.as_str(),
            expires
        );
    }
}

async fn cmd_member(ctx: &Ctx, command: MemberCommand) -> anyhow::Result<()> {
    match command {
        MemberCommand::List => {
            let result = ctx
                .client
                .list_members(MemberListParams {
                    workspace_id: ctx.workspace,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            print_member_list(&result.members);
            Ok(())
        }
        MemberCommand::Invite { user_id, role } => {
            let role = parse_member_role(&role)?;
            let result = ctx
                .client
                .invite_member(MemberInviteParams {
                    workspace_id: ctx.workspace,
                    user_id: user_id.clone(),
                    role,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!(
                "Member {user_id}: {} ({})",
                role.as_str(),
                result.member.status.as_str()
            );
            Ok(())
        }
        MemberCommand::Revoke { user_id } => {
            let result = ctx
                .client
                .revoke_member(MemberRevokeParams {
                    workspace_id: ctx.workspace,
                    user_id: user_id.clone(),
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!("Member {user_id}: {}", result.member.status.as_str());
            Ok(())
        }
    }
}

async fn cmd_delegation(ctx: &Ctx, command: DelegationCommand) -> anyhow::Result<()> {
    match command {
        DelegationCommand::List { all } => {
            let result = ctx
                .client
                .list_delegations(DelegationListParams {
                    workspace_id: ctx.workspace,
                    include_inactive: all,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            print_delegation_list(&result.delegations);
            Ok(())
        }
        DelegationCommand::Create {
            from,
            to,
            scope,
            scope_ref,
            expires,
        } => {
            let scope = parse_delegation_scope(&scope)?;
            let expires_at = expires
                .map(|raw| {
                    DateTime::parse_from_rfc3339(raw.trim())
                        .map(|ts| ts.with_timezone(&Utc))
                        .with_context(|| format!("--expires is not an RFC 3339 timestamp: {raw}"))
                })
                .transpose()?;
            let result = ctx
                .client
                .create_delegation(DelegationCreateParams {
                    workspace_id: ctx.workspace,
                    from_user: from,
                    to_user: to,
                    scope,
                    scope_ref,
                    expires_at,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            let delegation = &result.delegation;
            println!(
                "Delegation {}: {} -> {} ({} {}) {}",
                delegation.id,
                delegation.from_user,
                delegation.to_user,
                delegation.scope.as_str(),
                delegation.scope_ref.as_deref().unwrap_or("*"),
                delegation.state.as_str()
            );
            Ok(())
        }
        DelegationCommand::Revoke { delegation_id } => {
            let id = parse_delegation_id(&delegation_id)?;
            let result = ctx
                .client
                .revoke_delegation(DelegationRevokeParams { delegation_id: id })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!(
                "Delegation {delegation_id}: {}",
                result.delegation.state.as_str()
            );
            Ok(())
        }
    }
}

async fn cmd_diagnostics(ctx: &Ctx, command: DiagnosticsCommand) -> anyhow::Result<()> {
    match command {
        DiagnosticsCommand::Export { path } => {
            let result = ctx
                .client
                .diagnostics_export(DiagnosticsExportParams {
                    workspace_id: ctx.workspace,
                    path,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!(
                "Wrote diagnostics bundle to {} ({} bytes; sections: {})",
                result.path,
                result.bytes,
                result.sections.join(", ")
            );
            Ok(())
        }
    }
}

async fn cmd_audit(ctx: &Ctx, command: AuditCommand) -> anyhow::Result<()> {
    match command {
        AuditCommand::List {
            since,
            until,
            action,
            limit,
        } => {
            let since = since
                .as_deref()
                .map(|raw| parse_audit_timestamp(raw, "--since"))
                .transpose()?;
            let until = until
                .as_deref()
                .map(|raw| parse_audit_timestamp(raw, "--until"))
                .transpose()?;
            let result = ctx
                .client
                .audit_list(AuditListParams {
                    workspace_id: ctx.workspace,
                    since,
                    until,
                    action,
                    limit,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            if result.entries.is_empty() {
                println!("No audit entries.");
                return Ok(());
            }
            for entry in &result.entries {
                let hash = &entry.hash[..entry.hash.len().min(12)];
                println!(
                    "{}  {}  {}  {}  {}",
                    render::format_timestamp(entry.ts),
                    entry.actor,
                    entry.action,
                    entry.target,
                    hash
                );
            }
            Ok(())
        }
        AuditCommand::Verify => {
            let result = ctx
                .client
                .audit_verify(AuditVerifyParams {
                    workspace_id: ctx.workspace,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                ctx.out.result(&result)?;
                if !result.ok {
                    bail!("audit chain verification failed");
                }
                return Ok(());
            }
            match &result.anchor {
                Some(anchor) => println!(
                    "Audit chain {} (anchor {}; {} entries pruned through {}).",
                    if result.ok { "intact" } else { "BROKEN" },
                    &anchor.head_hash[..anchor.head_hash.len().min(12)],
                    anchor.entries_pruned,
                    anchor
                        .pruned_through_ts
                        .map(render::format_timestamp)
                        .unwrap_or_else(|| "-".to_owned())
                ),
                None => println!(
                    "Audit chain {} (no retention anchor).",
                    if result.ok { "intact" } else { "BROKEN" }
                ),
            }
            if !result.ok {
                bail!("audit chain verification failed");
            }
            Ok(())
        }
        AuditCommand::Export { out } => {
            let result = ctx
                .client
                .audit_export(AuditExportParams {
                    workspace_id: ctx.workspace,
                    path: out,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!(
                "Wrote {} audit entries to {} ({} bytes)",
                result.entries, result.path, result.bytes
            );
            Ok(())
        }
        AuditCommand::Prune { before } => {
            let before = parse_audit_timestamp(&before, "--before")?;
            let result = ctx
                .client
                .audit_prune(AuditPruneParams {
                    workspace_id: ctx.workspace,
                    before,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            println!(
                "Pruned {} audit entries; chain anchored at {}.",
                result.entries_pruned,
                &result.head_hash[..result.head_hash.len().min(12)]
            );
            Ok(())
        }
    }
}

fn parse_audit_timestamp(raw: &str, flag: &str) -> anyhow::Result<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(raw.trim())
        .map(|ts| ts.with_timezone(&Utc))
        .with_context(|| format!("{flag} is not an RFC 3339 timestamp: {raw}"))
}

async fn cmd_status(ctx: &Ctx) -> anyhow::Result<()> {
    let health = ctx.client.health().await.ctx(&ctx.server)?;
    let info = ctx.client.info().await.ctx(&ctx.server)?;
    let sync = ctx.client.sync_status().await.ctx(&ctx.server)?;
    let watchdog = ctx.client.watchdog_status().await.ctx(&ctx.server)?;
    let inbox = ctx
        .client
        .inbox_summary(InboxSummaryParams {
            workspace_id: ctx.workspace,
        })
        .await
        .ctx(&ctx.server)?;

    if ctx.out.json {
        return ctx.out.result(&json!({
            "health": &health,
            "info": &info,
            "sync": &sync,
            "watchdog": &watchdog,
            "inbox": &inbox,
        }));
    }

    let now = Utc::now();
    println!(
        "SBOT {}  {}  protocol {}  up {}",
        info.version,
        if health.ok { "healthy" } else { "unhealthy" },
        health.protocol_version,
        render::format_duration(health.uptime_secs.saturating_mul(1_000))
    );
    println!("  server: {}", ctx.server);
    println!(
        "  model: {}  TLS: {}  tunnel: {}",
        info.model.as_deref().unwrap_or("default"),
        render::yes_no(info.tls),
        info.tunnel.as_deref().unwrap_or("none")
    );
    let workspace = info
        .workspace_id
        .or(ctx.workspace)
        .map(|workspace| workspace.to_string())
        .unwrap_or_else(|| "all".to_owned());
    println!("  workspace: {workspace}");
    println!(
        "Sync: {} events, latest seq {}",
        sync.event_count, sync.latest_seq
    );
    let last_tick = watchdog
        .last_tick_at
        .map(|ts| render::format_relative(ts, now))
        .unwrap_or_else(|| "never".to_owned());
    println!(
        "Watchdog: {}  last tick {}  alerts {}",
        if watchdog.running {
            "running"
        } else {
            "stopped"
        },
        last_tick,
        watchdog.alerts.len()
    );
    println!(
        "Inbox: {}/{} interruptions  DND: {}",
        inbox.interruptions_today,
        inbox.interruption_budget,
        render::yes_no(inbox.do_not_disturb)
    );
    if !inbox.groups.is_empty() {
        let groups = inbox
            .groups
            .iter()
            .map(|group| format!("{} {}", render::category_label(group.category), group.count))
            .collect::<Vec<_>>()
            .join(", ");
        println!("  groups: {groups}");
    }
    Ok(())
}

const WATCHDOG_CONFIG_NOTE: &str = "Note: rule and grace changes are configuration-only in M1; edit config and restart the daemon (operator approval required).";

async fn cmd_onboard(ctx: &Ctx, complete: bool) -> anyhow::Result<()> {
    let result = if complete {
        ctx.client
            .onboarding_complete(OnboardingCompleteParams {
                workspace_id: ctx.workspace,
            })
            .await
    } else {
        ctx.client
            .onboarding_status(OnboardingStatusParams {
                workspace_id: ctx.workspace,
            })
            .await
    }
    .ctx(&ctx.server)?;

    if ctx.out.json {
        return ctx.out.result(&result);
    }

    let status = result.status;
    println!(
        "Onboarding: {}",
        if status.completed {
            "complete"
        } else {
            "in progress"
        }
    );
    println!(
        "  started: {}  elapsed: {}",
        status
            .started_at
            .map(render::format_timestamp)
            .unwrap_or_else(|| "not started".to_owned()),
        status
            .elapsed_secs
            .map(|secs| render::format_duration(secs.saturating_mul(1_000)))
            .unwrap_or_else(|| "—".to_owned())
    );
    if let Some(completed_at) = status.completed_at {
        println!("  completed: {}", render::format_timestamp(completed_at));
    }
    for step in &status.steps {
        println!(
            "  [{}] {} — {}",
            step.status.to_ascii_uppercase(),
            step.title,
            step.detail
        );
        if !step.action.is_empty() {
            println!("      action: {}", step.action);
        }
        if step.degraded {
            println!("      fallback: offline/local path is available");
        }
    }
    if !status.completed {
        println!("Finish with `sbot onboard --complete` once the required steps are ready.");
    }
    Ok(())
}

async fn cmd_watchdog(ctx: &Ctx, command: WatchdogCommand) -> anyhow::Result<()> {
    match command {
        WatchdogCommand::Status => {
            let watchdog = ctx.client.watchdog_status().await.ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&watchdog);
            }
            let now = Utc::now();
            let last_tick = watchdog
                .last_tick_at
                .map(|ts| render::format_relative(ts, now))
                .unwrap_or_else(|| "never".to_owned());
            println!(
                "Watchdog: {}  last tick {}  alerts {}",
                if watchdog.running {
                    "running"
                } else {
                    "stopped"
                },
                last_tick,
                watchdog.alerts.len()
            );
            for alert in &watchdog.alerts {
                let raw = serde_json::to_string(alert).unwrap_or_default();
                println!("  {}", render::truncate(&raw, 200));
            }
            if watchdog.alerts.is_empty() {
                println!("No watchdog alerts.");
            }
            println!("{WATCHDOG_CONFIG_NOTE}");
            Ok(())
        }
        WatchdogCommand::Ask { message } => {
            let result = ctx
                .client
                .ask_watchdog(WatchdogAskParams {
                    workspace_id: ctx.workspace,
                    message,
                })
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&result);
            }
            match wait_for_bot_reply(ctx, result.bot_id, result.message.created_at).await? {
                Some(reply) => println!("{reply}"),
                None => println!("(no reply yet; the watchdog is still thinking)"),
            }
            Ok(())
        }
        WatchdogCommand::Rules { command } => match command {
            WatchdogRulesCommand::Show => {
                let snapshot = ctx.client.watchdog_status().await.ctx(&ctx.server)?;
                if ctx.out.json {
                    return ctx.out.result(&snapshot.config);
                }
                println!("{}", serde_json::to_string_pretty(&snapshot.config)?);
                Ok(())
            }
            WatchdogRulesCommand::Propose {
                no_progress_secs,
                prompt_secs,
                restart_secs,
                terminate_secs,
                long_task_grace_secs,
                loop_repeat_threshold,
                error_threshold,
                backlog_threshold,
                provider_error_threshold,
                long_task_tools,
            } => {
                let proposal = ctx
                    .client
                    .propose_watchdog_rules(WatchdogRulesProposeParams {
                        no_progress_secs,
                        prompt_secs,
                        restart_secs,
                        terminate_secs,
                        long_task_grace_secs,
                        loop_repeat_threshold,
                        error_threshold,
                        backlog_threshold,
                        provider_error_threshold,
                        long_task_tools,
                    })
                    .await
                    .ctx(&ctx.server)?;
                if ctx.out.json {
                    return ctx.out.result(&proposal);
                }
                println!("Rule proposal {}", proposal.proposal_id);
                println!(
                    "  expires: {}",
                    render::format_timestamp(proposal.expires_at)
                );
                println!("  current:  {}", serde_json::to_string(&proposal.current)?);
                println!("  proposed: {}", serde_json::to_string(&proposal.proposed)?);
                println!(
                    "Apply with: sbot watchdog rules apply {}",
                    proposal.proposal_id
                );
                Ok(())
            }
            WatchdogRulesCommand::Apply { proposal_id } => {
                let result = ctx
                    .client
                    .apply_watchdog_rules(WatchdogRulesApplyParams { proposal_id })
                    .await
                    .ctx(&ctx.server)?;
                if ctx.out.json {
                    return ctx.out.result(&result);
                }
                println!(
                    "Watchdog rules updated: {}",
                    serde_json::to_string(&result.config)?
                );
                Ok(())
            }
        },
        WatchdogCommand::Diagnose { task_id } => {
            let task_id = parse_task_id(&task_id)?;
            let diagnosis = ctx
                .client
                .watchdog_diagnose(task_id)
                .await
                .ctx(&ctx.server)?;
            if ctx.out.json {
                return ctx.out.result(&diagnosis);
            }
            println!(
                "Task {} [{}]: {}",
                diagnosis.task_id,
                render::state_badge(diagnosis.state),
                diagnosis.summary
            );
            match diagnosis.generated_by.as_str() {
                "model" => println!(
                    "  generated by model {}",
                    diagnosis.model.as_deref().unwrap_or("-")
                ),
                _ => println!("  generated by rules"),
            }
            if !diagnosis.facts.is_empty() {
                println!("Facts:");
                for fact in &diagnosis.facts {
                    println!("  - {fact}");
                }
            }
            if !diagnosis.suggested_actions.is_empty() {
                println!("Suggested actions:");
                for action in &diagnosis.suggested_actions {
                    println!("  - {action}");
                }
            }
            println!("{WATCHDOG_CONFIG_NOTE}");
            Ok(())
        }
    }
}

async fn cmd_brief(ctx: &Ctx) -> anyhow::Result<()> {
    let result = ctx
        .client
        .brief(BriefParams {
            workspace_id: ctx.workspace,
        })
        .await
        .ctx(&ctx.server)?;
    if ctx.out.json {
        return ctx.out.result(&result);
    }

    println!(
        "Brief {} ({})",
        render::format_timestamp(result.generated_at),
        render::format_relative(result.generated_at, Utc::now())
    );
    if result.summary.trim().is_empty() {
        println!("(no summary)");
    } else {
        println!("{}", result.summary.trim());
    }
    println!(
        "Completed: {}  Pending decisions: {}  Anomalies: {}  Cost: {}",
        result.completed,
        result.pending_decisions,
        result.anomalies,
        render::format_cost(result.cost_micros)
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// parsing / errors
// ---------------------------------------------------------------------------

fn parse_autonomy(raw: &str) -> anyhow::Result<AutonomyLevel> {
    match raw.trim().to_ascii_uppercase().as_str() {
        "L0" => Ok(AutonomyLevel::L0),
        "L1" => Ok(AutonomyLevel::L1),
        "L2" => Ok(AutonomyLevel::L2),
        "L3" => Ok(AutonomyLevel::L3),
        "L4" => Ok(AutonomyLevel::L4),
        _ => bail!("invalid --autonomy `{raw}`; expected L0, L1, L2, L3 or L4"),
    }
}

fn parse_risk(raw: &str) -> anyhow::Result<RiskLevel> {
    match raw.trim().to_ascii_uppercase().as_str() {
        "R0" => Ok(RiskLevel::R0),
        "R1" => Ok(RiskLevel::R1),
        "R2" => Ok(RiskLevel::R2),
        "R3" => Ok(RiskLevel::R3),
        _ => bail!("invalid --risk-ceiling `{raw}`; expected R0, R1, R2 or R3"),
    }
}

fn parse_task_state(raw: &str) -> anyhow::Result<TaskState> {
    let value = raw.trim().to_ascii_lowercase();
    serde_json::from_value(Value::String(value)).map_err(|_| {
        anyhow!(
            "invalid --state `{raw}`; expected proposed, running, paused, waiting_approval, waiting_input, blocked, done, failed, cancelled or rejected"
        )
    })
}

fn parse_export_format(raw: &str) -> anyhow::Result<TaskExportFormat> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "markdown" | "md" => Ok(TaskExportFormat::Markdown),
        "json" => Ok(TaskExportFormat::Json),
        _ => bail!("invalid --format `{raw}`; expected markdown or json"),
    }
}

fn parse_memory_state(raw: &str) -> anyhow::Result<MemoryState> {
    MemoryState::from_wire(&raw.trim().to_ascii_lowercase()).ok_or_else(|| {
        anyhow!(
            "invalid --state `{raw}`; expected candidate, active, archived, superseded or deleted"
        )
    })
}

fn parse_memory_kind(raw: &str) -> anyhow::Result<MemoryKind> {
    MemoryKind::from_wire(&raw.trim().to_ascii_lowercase()).ok_or_else(|| {
        anyhow!("invalid --kind `{raw}`; expected fact, preference, decision, constraint, summary or skill")
    })
}

fn parse_memory_tier(raw: &str) -> anyhow::Result<MemoryTier> {
    MemoryTier::from_wire(&raw.trim().to_ascii_lowercase())
        .ok_or_else(|| anyhow!("invalid --tier `{raw}`; expected episodic, semantic or core"))
}

fn parse_workspace(raw: &str) -> anyhow::Result<WorkspaceId> {
    raw.parse()
        .map_err(|error| anyhow!("invalid workspace id `{raw}`: {error}"))
}

fn parse_task_id(raw: &str) -> anyhow::Result<TaskId> {
    raw.parse()
        .map_err(|error| anyhow!("invalid task id `{raw}`: {error}"))
}

fn parse_bot_id(raw: &str) -> anyhow::Result<sbot_domain::BotId> {
    raw.parse()
        .map_err(|error| anyhow!("invalid bot id `{raw}`: {error}"))
}

fn parse_thread_id(raw: &str) -> anyhow::Result<sbot_domain::ThreadId> {
    raw.parse()
        .map_err(|error| anyhow!("invalid thread id `{raw}`: {error}"))
}

fn parse_channel_id(raw: &str) -> anyhow::Result<sbot_domain::ChannelId> {
    raw.parse()
        .map_err(|error| anyhow!("invalid channel id `{raw}`: {error}"))
}

fn parse_binding_id(raw: &str) -> anyhow::Result<sbot_domain::BotBindingId> {
    raw.parse()
        .map_err(|error| anyhow!("invalid binding id `{raw}`: {error}"))
}

fn parse_device_id(raw: &str) -> anyhow::Result<sbot_domain::DeviceId> {
    raw.parse()
        .map_err(|error| anyhow!("invalid device id `{raw}`: {error}"))
}

fn parse_context_pack_id(raw: &str) -> anyhow::Result<ContextPackId> {
    raw.parse()
        .map_err(|error| anyhow!("invalid context pack id `{raw}`: {error}"))
}

fn parse_approval_id(raw: &str) -> anyhow::Result<ApprovalId> {
    raw.parse()
        .map_err(|error| anyhow!("invalid approval id `{raw}`: {error}"))
}

fn parse_delegation_id(raw: &str) -> anyhow::Result<sbot_domain::DelegationId> {
    raw.parse()
        .map_err(|error| anyhow!("invalid delegation id `{raw}`: {error}"))
}

fn parse_member_role(raw: &str) -> anyhow::Result<MemberRole> {
    MemberRole::from_wire(&raw.trim().to_ascii_lowercase())
        .ok_or_else(|| anyhow!("invalid --role `{raw}`; expected owner, approver or member"))
}

fn parse_delegation_scope(raw: &str) -> anyhow::Result<DelegationScope> {
    DelegationScope::from_wire(&raw.trim().to_ascii_lowercase())
        .ok_or_else(|| anyhow!("invalid --scope `{raw}`; expected approval, rule or channel"))
}

fn parse_notification_id(raw: &str) -> anyhow::Result<NotificationId> {
    raw.parse()
        .map_err(|error| anyhow!("invalid notification id `{raw}`: {error}"))
}

fn parse_memory_id(raw: &str) -> anyhow::Result<MemoryId> {
    raw.parse()
        .map_err(|error| anyhow!("invalid memory id `{raw}`: {error}"))
}

fn wire_label<T: Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_else(|| "unknown".to_owned())
}

fn sanitize_url(raw: &str) -> String {
    match url::Url::parse(raw) {
        Ok(mut url) => {
            let _ = url.set_username("");
            let _ = url.set_password(None);
            let mut text = url.to_string();
            while text.ends_with('/') {
                text.pop();
            }
            text
        }
        Err(_) => raw.to_owned(),
    }
}

fn map_client_error(error: ClientError, server: &str) -> anyhow::Error {
    use sbot_protocol::app_codes;

    let server = sanitize_url(server);
    match error {
        ClientError::Http {
            status: None,
            message,
        } => anyhow!(
            "sbotd is not running; start it with `sbotd` (cannot reach {server})\n  detail: {message}"
        ),
        ClientError::Http {
            status: Some(401), ..
        } => anyhow!(
            "authentication failed (HTTP 401) at {server}: check --token or SBOT_TOKEN, or pair this device with `sbot device pair`"
        ),
        ClientError::Http {
            status: Some(403), ..
        } => anyhow!(
            "forbidden (HTTP 403) at {server}: this command may require the local admin token"
        ),
        ClientError::Http {
            status: Some(status),
            message,
        } => anyhow!("server returned HTTP {status}: {message}"),
        ClientError::Rpc { code, message, .. } if code == app_codes::UNAUTHENTICATED => anyhow!(
            "not authenticated ({message}): check --token or SBOT_TOKEN, or pair this device with `sbot device pair`"
        ),
        ClientError::Rpc { code, message, .. } if code == app_codes::TOKEN_EXPIRED => {
            anyhow!("token expired ({message}): pair this device again with `sbot device pair`")
        }
        ClientError::Rpc {
            code,
            message,
            data,
        } if code == app_codes::POLICY_DENIED => {
            let mut text = format!("policy denied (code {code}): {message}");
            if let Some(data) = data {
                text.push_str("\n  data: ");
                text.push_str(&pretty_value(&data));
            }
            anyhow!(text)
        }
        ClientError::Rpc {
            code,
            message,
            data,
        } => {
            let mut text = format!("request failed (rpc {code}): {message}");
            if let Some(data) = data {
                text.push_str("\n  data: ");
                text.push_str(&pretty_value(&data));
            }
            anyhow!(text)
        }
        ClientError::Protocol(message) => anyhow!("unexpected server response: {message}"),
        ClientError::WebSocket(message) => anyhow!("websocket error: {message}"),
        ClientError::Timeout => anyhow!("request to {server} timed out; the server may be busy"),
        ClientError::Config(message) => anyhow!("configuration error: {message}"),
    }
}

fn pretty_value(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn autonomy_and_risk_parse_case_insensitively() {
        assert_eq!(parse_autonomy("l4").unwrap(), AutonomyLevel::L4);
        assert_eq!(parse_autonomy(" L2 ").unwrap(), AutonomyLevel::L2);
        assert_eq!(parse_risk("r0").unwrap(), RiskLevel::R0);
        assert_eq!(parse_risk("R3").unwrap(), RiskLevel::R3);
    }

    #[test]
    fn invalid_autonomy_and_risk_report_usage() {
        let autonomy = parse_autonomy("L9").unwrap_err().to_string();
        assert!(autonomy.contains("expected L0, L1, L2, L3 or L4"));
        let risk = parse_risk("R9").unwrap_err().to_string();
        assert!(risk.contains("expected R0, R1, R2 or R3"));
    }

    #[test]
    fn export_format_parses_case_insensitively() {
        assert_eq!(
            parse_export_format("markdown").unwrap(),
            TaskExportFormat::Markdown
        );
        assert_eq!(
            parse_export_format(" MD ").unwrap(),
            TaskExportFormat::Markdown
        );
        assert_eq!(parse_export_format("Json").unwrap(), TaskExportFormat::Json);
        let error = parse_export_format("pdf").unwrap_err().to_string();
        assert!(error.contains("expected markdown or json"));
    }

    #[test]
    fn url_sanitization_strips_credentials_and_trailing_slash() {
        assert_eq!(
            sanitize_url("https://user:secret@example.com/"),
            "https://example.com"
        );
        assert_eq!(
            sanitize_url("http://127.0.0.1:8787"),
            "http://127.0.0.1:8787"
        );
    }
}
