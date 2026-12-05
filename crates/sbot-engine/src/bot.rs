//! Main-agent prompt and tool definitions.
//!
//! The bot is a planner, dispatcher and aggregator. Its only tools create or
//! inspect worker tasks and read/write long-term memory; it never receives the
//! execution tools mounted on a worker run.

use std::time::Duration;

use serde_json::json;

use sbot_domain::{Bot, BotMessage, BotMessageRole, Task, TaskReport, TaskState};
use sbot_model::{ChatMessage, ToolDefinition};

/// Wall-clock budget for one bot planning turn.
pub(crate) const BOT_TURN_TIMEOUT: Duration = Duration::from_secs(180);
/// Model rounds per bot turn. A round can batch several dispatches.
pub(crate) const BOT_MAX_STEPS: usize = 8;
/// Transcript messages loaded into one bot turn.
pub(crate) const BOT_HISTORY_LIMIT: usize = 40;
/// Conversation messages returned to a UI snapshot.
pub(crate) const BOT_VIEW_MESSAGE_LIMIT: usize = 200;
/// Worker tasks returned to a UI snapshot.
pub(crate) const BOT_VIEW_TASK_LIMIT: usize = 50;
/// Thread slices returned to the conversation switcher.
pub(crate) const BOT_VIEW_THREAD_LIMIT: usize = 50;
/// Upper bound for a user message or bot reply.
pub(crate) const BOT_MESSAGE_MAX_CHARS: usize = 20_000;
/// Per-message clip when rebuilding model history.
const BOT_HISTORY_CLIP_CHARS: usize = 4_000;

/// The bot's fixed operating instructions.
pub(crate) fn system_prompt(bot: &Bot, memory_block: Option<&str>, workers: &[Task]) -> String {
    let mut prompt = format!(
        "You are {name}, the user's main agent (Bot) in SBOT.\n\
         You plan, schedule, dispatch and aggregate work. You NEVER execute work yourself:\n\
         - You have no shell, file, browser, mail, calendar or code-execution tools.\n\
         - Any real-world action MUST be delegated to an isolated worker with worker.dispatch.\n\
         - Workers run in the background and report back automatically. A report appears in this\n\
           conversation as a [worker report] message. Use worker.status or worker.list when you\n\
           need the current state before deciding.\n\
         - Never claim a worker finished unless a report or worker.status confirms it.\n\
         - You may answer questions, explain a plan, ask clarifying questions and summarize\n\
           reports directly; that is not execution.\n\
         - Reply in the user's language. Be concise and concrete.\n\
         - Use memory.save when the user asks you to remember something or states a durable\n\
           preference, constraint or decision. Use memory.search when past context matters.\n\
         - Do not dispatch a worker for a purely conversational request.\n",
        name = bot.name
    );
    if !bot.instructions.trim().is_empty() {
        prompt.push_str("\nUser instructions for this bot:\n");
        prompt.push_str(bot.instructions.trim());
        prompt.push('\n');
    }
    if let Some(block) = memory_block.filter(|block| !block.trim().is_empty()) {
        prompt.push_str("\nLong-term memory:\n");
        prompt.push_str(block);
        prompt.push('\n');
    }
    prompt.push_str("\nCurrent workers:\n");
    if workers.is_empty() {
        prompt.push_str("(none)\n");
    } else {
        for task in workers.iter().take(20) {
            prompt.push_str(&format!(
                "- {} [{}] {}: {}\n",
                task.id,
                state_label(task.state),
                task.title,
                task.mandate.goal.replace('\n', " ")
            ));
        }
    }
    prompt.push_str(
        "\nTool rules:\n\
         1. worker.dispatch creates one isolated worker. Give it a self-contained goal; the worker\n\
            cannot see this conversation.\n\
         2. Dispatch independent work in separate calls; do not serialize unrelated tasks.\n\
         3. After dispatching, tell the user what was delegated and that reports will follow.\n\
         4. When a worker report arrives, aggregate it: state the result, key evidence, open\n\
            questions and whether anything still needs the user's decision.\n",
    );
    prompt
}

/// Tools exposed to the bot model. These are handled by the engine, not the
/// worker tool registry, so the main agent cannot touch execution surfaces.
pub(crate) fn tools() -> Vec<ToolDefinition> {
    vec![
        ToolDefinition {
            name: "worker.dispatch".to_owned(),
            description: "Dispatch one isolated worker task. The worker executes tools and reports back to this conversation.".to_owned(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "title": { "type": "string", "description": "Short worker task title (max 120 chars)." },
                    "goal": { "type": "string", "description": "Self-contained instructions for the worker. It cannot see the chat history." },
                    "thread_id": { "type": "string", "description": "Optional primary thread id; defaults to the inbound thread that woke this turn." },
                    "subscribe_threads": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Additional thread ids whose follow-up events should direct-pass to this worker."
                    }
                },
                "required": ["title", "goal"],
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "worker.speculate".to_owned(),
            description: "Dispatch a background speculative candidate. Its result is delivered only when it is valuable; otherwise it is silently discarded.".to_owned(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "title": { "type": "string", "description": "Short candidate title (max 120 chars)." },
                    "goal": { "type": "string", "description": "What to prepare, reproduce or draft in the background." }
                },
                "required": ["title", "goal"],
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "worker.list".to_owned(),
            description: "List the workers dispatched by this bot, newest first.".to_owned(),
            parameters: json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "worker.status".to_owned(),
            description: "Read one worker's current state and latest report.".to_owned(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "task_id": { "type": "string", "description": "Worker task id, e.g. task_01..." }
                },
                "required": ["task_id"],
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "worker.send".to_owned(),
            description: "Send an additional instruction to a running or waiting worker.".to_owned(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "task_id": { "type": "string" },
                    "message": { "type": "string" }
                },
                "required": ["task_id", "message"],
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "worker.stop".to_owned(),
            description: "Stop one worker task owned by this bot.".to_owned(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "task_id": { "type": "string" }
                },
                "required": ["task_id"],
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "worker.subscribe".to_owned(),
            description: "Subscribe a worker to an additional thread so its follow-up events direct-pass to the worker.".to_owned(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "task_id": { "type": "string" },
                    "thread_id": { "type": "string" }
                },
                "required": ["task_id", "thread_id"],
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "worker.unsubscribe".to_owned(),
            description: "Remove a worker from a thread; the next event falls back to this bot.".to_owned(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "task_id": { "type": "string" },
                    "thread_id": { "type": "string" }
                },
                "required": ["task_id", "thread_id"],
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "context.expand".to_owned(),
            description: "Expand one stable id (trigger/thread/task/run/memory/approval/context) into a compact summary and next-hop refs.".to_owned(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "kind": { "type": "string", "enum": ["trigger", "thread", "task", "run", "memory", "approval", "context"] },
                    "id": { "type": "string" }
                },
                "required": ["kind", "id"],
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "memory.save".to_owned(),
            description: "Persist a durable fact, preference, decision or constraint for future conversations.".to_owned(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "title": { "type": "string", "description": "One-line label." },
                    "content": { "type": "string", "description": "The durable memory content." },
                    "kind": { "type": "string", "enum": ["fact", "preference", "decision", "constraint", "summary"] }
                },
                "required": ["title", "content"],
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "memory.search".to_owned(),
            description: "Search long-term memory for relevant context.".to_owned(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string" }
                },
                "required": ["query"],
                "additionalProperties": false
            }),
        },
    ]
}

/// Rebuild model history from the durable transcript.
///
/// Worker reports and local notices enter as user-tagged context so the model
/// distinguishes them from the human user without inventing a new chat role.
pub(crate) fn history(messages: &[BotMessage]) -> Vec<ChatMessage> {
    messages
        .iter()
        .filter_map(|message| {
            let content = clip(&message.content, BOT_HISTORY_CLIP_CHARS);
            match message.role {
                BotMessageRole::User => Some(ChatMessage::user(content)),
                BotMessageRole::Assistant => Some(ChatMessage::assistant(content)),
                BotMessageRole::Report => Some(ChatMessage::user(format!(
                    "[worker report from {}]\n{content}",
                    message
                        .task_id
                        .map(|id| id.to_string())
                        .unwrap_or_else(|| "a worker".to_owned())
                ))),
                BotMessageRole::Event => {
                    Some(ChatMessage::user(format!("[inbound event]\n{content}")))
                }
                // Local turn failures are for the user, not planning context.
                BotMessageRole::System => None,
            }
        })
        .collect()
}

/// Format a worker lifecycle report for the bot transcript.
pub(crate) fn report_content(
    task: &Task,
    state: TaskState,
    reason: Option<&str>,
    report: Option<&TaskReport>,
) -> String {
    let mut text = format!(
        "Worker \"{}\" ({}) is {}.",
        task.title,
        task.id,
        state_label(state)
    );
    match state {
        TaskState::Done => {
            if let Some(report) = report {
                if !report.summary.trim().is_empty() {
                    text.push_str("\nSummary: ");
                    text.push_str(report.summary.trim());
                }
                if !report.artifacts.is_empty() {
                    text.push_str(&format!("\nArtifacts: {} item(s).", report.artifacts.len()));
                }
                if !report.citations.is_empty() {
                    text.push_str(&format!("\nCitations: {}.", report.citations.join(", ")));
                }
            }
        }
        TaskState::WaitingApproval => {
            text.push_str(
                "\nThe worker is waiting for the user's approval. Tell the user which action \
                 needs a decision and that it is available in the inbox.",
            );
        }
        TaskState::WaitingInput => {
            text.push_str("\nThe worker needs input or a decision before it can continue.");
        }
        TaskState::Blocked => {
            text.push_str("\nThe worker is blocked and will resume when its device is available.");
        }
        TaskState::Failed | TaskState::Cancelled | TaskState::Rejected => {
            text.push_str(
                "\nThe worker did not complete. Tell the user what failed and what can be retried.",
            );
        }
        _ => {}
    }
    if let Some(reason) = reason.filter(|value| !value.trim().is_empty()) {
        text.push_str("\nReason: ");
        text.push_str(reason.trim());
    }
    text
}

/// Clip a string to `max` characters on a char boundary.
pub(crate) fn clip(value: &str, max: usize) -> String {
    if value.chars().count() <= max {
        return value.to_owned();
    }
    let clipped: String = value.chars().take(max).collect();
    format!("{clipped}…")
}

/// Wire label for a task state (matches `sbot-domain` serde names).
pub(crate) fn state_label(state: TaskState) -> &'static str {
    match state {
        TaskState::Proposed => "proposed",
        TaskState::Running => "running",
        TaskState::Paused => "paused",
        TaskState::WaitingApproval => "waiting_approval",
        TaskState::WaitingInput => "waiting_input",
        TaskState::Blocked => "blocked",
        TaskState::Done => "done",
        TaskState::Failed => "failed",
        TaskState::Cancelled => "cancelled",
        TaskState::Rejected => "rejected",
        TaskState::Discarded => "discarded",
    }
}

/// Derive a short task title when the model omits or overshoots one.
pub(crate) fn title_from_goal(goal: &str) -> String {
    let first = goal.lines().next().unwrap_or(goal).trim();
    let clipped = clip(first, 80);
    if clipped.is_empty() {
        "Worker task".to_owned()
    } else {
        clipped
    }
}

/// Fixed operating prompt for the system watchdog agent.
pub(crate) fn watchdog_system_prompt(bot: &Bot) -> String {
    format!(
        "You are {name}, the independent Watchdog of SBOT. You observe task runs, devices and
         infrastructure alerts. You do NOT execute user work and you do NOT receive shell/file/
         browser tools. Use run.inspect, run.trace, run.prompt, run.restart, run.terminate,
         run.notify, device.inspect and policy.preview to diagnose and act. Prefer the least destructive action:
         notify or prompt before restarting, and restart before terminating. Explain what you
         observed, what you did and what still needs a human. Be concise.",
        name = bot.name
    )
}

/// Tools exposed to the watchdog agent. These are handled by the engine and
/// deliberately exclude every execution surface.
pub(crate) fn watchdog_tools() -> Vec<ToolDefinition> {
    fn task_tool(name: &str, description: &str) -> ToolDefinition {
        ToolDefinition {
            name: name.to_owned(),
            description: description.to_owned(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "task_id": { "type": "string" }
                },
                "required": ["task_id"],
                "additionalProperties": false
            }),
        }
    }
    vec![
        task_tool(
            "run.inspect",
            "Read a task's state, latest report and recent trace.",
        ),
        task_tool("run.trace", "Read a task's redacted tool/model trace."),
        TaskToolBuilder::prompt(),
        task_tool(
            "run.restart",
            "Stop a running task and retry it as a fresh run.",
        ),
        task_tool(
            "run.terminate",
            "Stop a running task and leave it cancelled.",
        ),
        ToolDefinition {
            name: "run.notify".to_owned(),
            description: "Raise one anomaly notification for a task.".to_owned(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "task_id": { "type": "string" },
                    "title": { "type": "string" },
                    "body": { "type": "string" }
                },
                "required": ["task_id", "title", "body"],
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "device.inspect".to_owned(),
            description: "List devices and their current status.".to_owned(),
            parameters: json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "policy.preview".to_owned(),
            description: "Preview whether a tool call would be allowed, require approval or be denied under the current policy. This does not execute anything.".to_owned(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "tool": { "type": "string" },
                    "arguments": { "type": "object" },
                    "risk": { "type": "string", "enum": ["R0", "R1", "R2", "R3"] },
                    "autonomy": { "type": "string", "enum": ["L0", "L1", "L2", "L3", "L4"] }
                },
                "required": ["tool"],
                "additionalProperties": false
            }),
        },
    ]
}

struct TaskToolBuilder;

impl TaskToolBuilder {
    fn prompt() -> ToolDefinition {
        ToolDefinition {
            name: "run.prompt".to_owned(),
            description: "Send a diagnostic prompt into a running task's next model step."
                .to_owned(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "task_id": { "type": "string" },
                    "message": { "type": "string" }
                },
                "required": ["task_id", "message"],
                "additionalProperties": false
            }),
        }
    }
}
