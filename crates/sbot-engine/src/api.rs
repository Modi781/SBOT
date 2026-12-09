//! Stable engine API consumed by the control-plane server and CLI.
//!
//! The engine owns task/run execution and approval coordination; the server
//! only validates transport input and calls this trait. Keeping the contract
//! here lets the server be tested with a fake engine.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;
use tokio::sync::broadcast;

use sbot_domain::{
    Approval, ApprovalDecision, ApprovalId, ApprovalMode, Artifact, AutonomyLevel, Bot, BotBinding,
    BotBindingId, BotConversationSummary, BotId, BotMessage, BotMessageId, BotThreadSummary,
    ChannelId, ChannelKind, ContextPackId, EventEnvelope, Receipt, RiskLevel, Run, Skill, Task,
    TaskId, ThreadId, WatchAction, WatchId, WatchOutcome, WorkspaceId,
};

use crate::latency::LatencySnapshot;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateTaskRequest {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    pub title: String,
    pub input: String,
    /// Prompt-level scope labels for this worker. Policy does not match on
    /// them yet; they are injected into the worker's system prompt.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scope: Vec<String>,
    #[serde(default)]
    pub autonomy: Option<AutonomyLevel>,
    #[serde(default)]
    pub risk_ceiling: Option<RiskLevel>,
    /// Approval preset for this task's tools. Absent inherits the dispatching
    /// bot's mode, else the policy default (autonomous).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_mode: Option<ApprovalMode>,
    /// Client-supplied idempotency key. The server/CLI generates one when absent.
    #[serde(default)]
    pub idempotency_key: Option<String>,
    #[serde(default)]
    pub thread_id: Option<ThreadId>,
    /// Optional context pack attached to the new task and injected into the run.
    #[serde(default)]
    pub context_pack_id: Option<ContextPackId>,
    /// Attribute the task to an active project in the same workspace. The
    /// project policy supplies autonomy/risk defaults for omitted values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<sbot_domain::ProjectId>,
    /// Per-task model override: a role name (`router`, `worker`, `utility`,
    /// `judge`) or a `provider/model` reference. Absent keeps the configured
    /// worker model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Bind the task to a registered device. Offline devices block the task
    /// until a heartbeat resumes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<sbot_domain::DeviceId>,
    /// Required device capabilities. When `device` is absent, the engine routes
    /// to the first online device that declares every capability.
    #[serde(default)]
    pub required_capabilities: Vec<String>,
    /// Per-task memory policy. Absent inherits workspace behavior.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_mode: Option<sbot_domain::MemorySessionMode>,
    /// Active reviewed skill version whose guidance shaped this task's input.
    ///
    /// Lineage only: the engine validates the skill belongs to the same
    /// workspace and is active, records the id on the task, and does not add
    /// any policy beyond the plain task path. `project_id` still supplies
    /// policy defaults; a skill's project is never inherited automatically.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill_id: Option<sbot_domain::SkillId>,
    /// Main agent that dispatched this worker task. Only the engine's bot
    /// runner sets this; user-created tasks leave it empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<BotId>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreatedTask {
    pub task: Task,
    pub run: Run,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalOutcome {
    pub approval: Approval,
    pub task: Task,
    pub run: Run,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UndoOutcome {
    pub receipt: Receipt,
    pub undone: usize,
    pub failures: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StopAllFailure {
    pub task_id: TaskId,
    pub error: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TaskStopAllOutcome {
    pub stopped: Vec<TaskId>,
    pub failed: Vec<StopAllFailure>,
}

/// Point-in-time engine counters and latency histograms exposed through
/// `/metrics` and diagnostics.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineMetricsSnapshot {
    pub runs_started: u64,
    pub runs_completed: u64,
    pub runs_failed: u64,
    pub runs_cancelled: u64,
    pub tool_calls: u64,
    pub model_errors: u64,
    pub approvals_requested: u64,
    pub approvals_approved: u64,
    pub approvals_rejected: u64,
    #[serde(default)]
    pub speculative_runs: u64,
    #[serde(default)]
    pub speculative_delivered: u64,
    #[serde(default)]
    pub speculative_discarded: u64,
    pub tokens_input: u64,
    pub tokens_output: u64,
    pub cost_micros: u64,
    /// Wall-clock run duration at terminal state (includes approval pauses).
    #[serde(default)]
    pub run_latency: LatencySnapshot,
    /// Wall-clock tool execution duration per call.
    #[serde(default)]
    pub tool_latency: LatencySnapshot,
    /// Wall-clock model round-trip duration per stream attempt.
    #[serde(default)]
    pub model_latency: LatencySnapshot,
    pub queue_depth: u64,
}

/// Configured model for one gateway role (or `default`).
///
/// `model` is a canonical `provider/model` reference when the configured
/// value resolves, otherwise the raw configuration value. `None` means the
/// role is not configured.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelRoleView {
    pub role: String,
    pub model: Option<String>,
}

/// Outcome of a minimal, bounded model connectivity probe.
///
/// The probe never carries credentials: `detail` is redacted and bounded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelProbe {
    pub ok: bool,
    pub model: Option<String>,
    pub latency_ms: u64,
    pub detail: String,
}

/// Policy rule and its in-process match count.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PolicyRuleOverview {
    pub id: String,
    pub effect: String,
    pub risk: RiskLevel,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default)]
    pub approvers: Vec<String>,
    pub hits: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PolicyOverview {
    pub version: u64,
    pub rules: Vec<PolicyRuleOverview>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PolicyPreviewRequest {
    pub tool: String,
    #[serde(default)]
    pub arguments: serde_json::Value,
    pub risk: RiskLevel,
    pub autonomy: AutonomyLevel,
    #[serde(default)]
    pub workspace_risk_ceiling: Option<RiskLevel>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PolicyPreview {
    /// `allow`, `ask` or `deny`.
    pub decision: String,
    pub rule_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ttl_secs: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskDetail {
    pub task: Task,
    pub runs: Vec<Run>,
    pub artifacts: Vec<Artifact>,
    pub approvals: Vec<Approval>,
    pub receipt: Option<Receipt>,
    pub events: Vec<EventEnvelope>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SecondCode {
    pub code: String,
    pub expires_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WatchdogSnapshot {
    pub running: bool,
    pub last_tick_at: Option<DateTime<Utc>>,
    pub active_runs: usize,
    pub alerts: Vec<Value>,
    #[serde(default)]
    pub config: WatchdogConfigView,
    /// External `sbot-watchdogd` lease, when one is driving the control loop.
    #[serde(default)]
    pub external: Option<ExternalWatchdogView>,
}

/// Metadata about an external watchdog process.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExternalWatchdogReport {
    pub pid: u32,
    pub hostname: String,
    pub version: String,
}

/// Result of `watchdog.ask`: the hidden bot id plus the user message that
/// started the turn. The reply arrives asynchronously in the bot transcript.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WatchdogAskOutcome {
    pub bot_id: sbot_domain::BotId,
    pub message: sbot_domain::BotMessage,
}

/// External watchdog liveness as reported by the last tick.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalWatchdogView {
    pub pid: u32,
    pub hostname: String,
    pub version: String,
    pub last_seen_at: DateTime<Utc>,
}

/// Wire-friendly view of the watchdog rule and grace configuration.
///
/// Durations are exposed as whole seconds so the Web console and CLI can
/// render them without a Rust-specific duration encoding. `long_task_tools`
/// is sorted for stable output.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct WatchdogConfigView {
    pub no_progress_secs: u64,
    pub prompt_secs: u64,
    pub restart_secs: u64,
    pub terminate_secs: u64,
    pub long_task_grace_secs: u64,
    pub loop_repeat_threshold: usize,
    pub error_threshold: u32,
    pub backlog_threshold: usize,
    pub provider_error_threshold: u32,
    pub long_task_tools: Vec<String>,
}

impl From<&sbot_watchdog::WatchdogConfig> for WatchdogConfigView {
    fn from(config: &sbot_watchdog::WatchdogConfig) -> Self {
        let secs = |duration: chrono::Duration| duration.num_seconds().max(0) as u64;
        let mut long_task_tools: Vec<String> = config.long_task_tools.iter().cloned().collect();
        long_task_tools.sort();
        Self {
            no_progress_secs: secs(config.no_progress_after),
            prompt_secs: secs(config.prompt_after),
            restart_secs: secs(config.restart_after),
            terminate_secs: secs(config.terminate_after),
            long_task_grace_secs: secs(config.long_task_grace),
            loop_repeat_threshold: config.loop_repeat_threshold,
            error_threshold: config.error_threshold,
            backlog_threshold: config.backlog_threshold,
            provider_error_threshold: config.provider_error_threshold,
            long_task_tools,
        }
    }
}

/// Partial update for the watchdog rules. Omitted fields keep their current
/// values; `long_task_tools` replaces the whole allowlist.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WatchdogRulesPatch {
    #[serde(default)]
    pub no_progress_secs: Option<u64>,
    #[serde(default)]
    pub prompt_secs: Option<u64>,
    #[serde(default)]
    pub restart_secs: Option<u64>,
    #[serde(default)]
    pub terminate_secs: Option<u64>,
    #[serde(default)]
    pub long_task_grace_secs: Option<u64>,
    #[serde(default)]
    pub loop_repeat_threshold: Option<usize>,
    #[serde(default)]
    pub error_threshold: Option<u32>,
    #[serde(default)]
    pub backlog_threshold: Option<usize>,
    #[serde(default)]
    pub provider_error_threshold: Option<u32>,
    #[serde(default)]
    pub long_task_tools: Option<Vec<String>>,
}

/// A validated rule change awaiting explicit confirmation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WatchdogRulesProposal {
    pub proposal_id: String,
    pub expires_at: DateTime<Utc>,
    pub current: WatchdogConfigView,
    pub proposed: WatchdogConfigView,
}

/// Trust classification of the content that started a task.
///
/// The label is carried into the system prompt so the model can distinguish
/// user instructions from channel/tool data. It is deliberately coarse: the
/// engine never has to trust a channel adapter's own claims.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceTrust {
    /// Instructions typed by the local user (CLI, desktop, local API).
    User,
    /// Chat/email channel content (Feishu, email/IMAP, Telegram, Slack, ...).
    Im,
    /// Public web ingress (webhook, HTTP, URL fetch, browser).
    Web,
    /// Tool output shown back to the model.
    Tool,
}

impl SourceTrust {
    /// Canonical label embedded in prompts and persisted with triggers.
    pub fn as_label(self) -> &'static str {
        match self {
            Self::User => "trusted:user",
            Self::Im => "untrusted:im",
            Self::Web => "untrusted:web",
            Self::Tool => "tool:output",
        }
    }

    /// Parse a canonical label (or the bare enum name) back into a trust.
    pub fn from_label(label: &str) -> Option<Self> {
        match label.trim().to_ascii_lowercase().as_str() {
            "trusted:user" | "user" => Some(Self::User),
            "untrusted:im" | "im" => Some(Self::Im),
            "untrusted:web" | "web" => Some(Self::Web),
            "tool:output" | "tool" => Some(Self::Tool),
            _ => None,
        }
    }
}

/// Conservative source-to-trust mapping for inbound events.
///
/// The supplied `source` wins; an empty source falls back to `metadata.source`.
/// Anything unrecognised is treated as untrusted chat content rather than
/// trusted instructions. Only `InboundEvent.trust` (set by a trusted caller)
/// may override the mapping: `metadata` is often attacker-controlled, so a
/// `metadata.trust` claim is deliberately ignored.
pub fn default_trust_for_source(source: &str, metadata: &Value) -> SourceTrust {
    let resolved = if source.trim().is_empty() {
        metadata
            .get("source")
            .and_then(Value::as_str)
            .unwrap_or_default()
    } else {
        source
    };
    let normalized = resolved.trim().to_ascii_lowercase();
    let head = normalized
        .split([':', '/'])
        .next()
        .unwrap_or(normalized.as_str());

    match head {
        "cli" | "desktop" | "local" => SourceTrust::User,
        "feishu" | "feishu_long" | "email" | "imap" | "telegram" | "slack" => SourceTrust::Im,
        "webhook" | "http" | "https" | "url" | "browser" => SourceTrust::Web,
        _ => SourceTrust::Im,
    }
}

/// Parameters for creating a user-facing main agent.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateBotRequest {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    pub name: String,
    #[serde(default)]
    pub instructions: String,
    /// Optional model override (role or `provider/model`). `None` uses the
    /// engine's configured bot role.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Optional worker model override. Absent or empty follows the router.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_model: Option<String>,
}

/// Patch one bot's cockpit settings.
///
/// Absent fields stay unchanged; an empty `model` / `reasoning_effort` string
/// clears the override and returns to the configured default. An empty or
/// `router` `worker_model` makes workers follow the router model.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct UpdateBotRequest {
    pub bot_id: BotId,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub instructions: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub worker_model: Option<String>,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    #[serde(default)]
    pub approval_mode: Option<ApprovalMode>,
}

/// Read state after advancing one bot's watermark.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotReadState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_read_message_id: Option<BotMessageId>,
    pub unread: u64,
}

/// One bot conversation snapshot: the bot, its transcript and its workers.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BotView {
    pub bot: Bot,
    pub messages: Vec<BotMessage>,
    pub tasks: Vec<Task>,
    /// True while a model turn is running for this bot.
    pub thinking: bool,
    /// Whether messages older than the returned page exist.
    #[serde(default)]
    pub has_more: bool,
    /// Newest message covered by the durable read mark, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_read_message_id: Option<BotMessageId>,
    /// Incoming messages after the read mark, workspace-wide for this bot.
    #[serde(default)]
    pub unread: u64,
}

/// Outcome of deleting one bot.
///
/// When the deleted bot was the workspace default, the oldest remaining user
/// bot is promoted and reported here so clients can explain the new fallback.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BotDeletion {
    pub bot_id: BotId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub promoted_default: Option<BotId>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InboundEvent {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    pub channel: ChannelKind,
    pub external_id: String,
    pub thread_external_id: String,
    #[serde(default)]
    pub actor: Option<String>,
    pub text: String,
    #[serde(default)]
    pub metadata: Value,
    /// Caller-supplied provenance override. When absent the engine derives a
    /// conservative label from `metadata.source` (or the channel).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trust: Option<SourceTrust>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InboundOutcome {
    pub accepted: bool,
    #[serde(default)]
    pub task_id: Option<TaskId>,
    pub disposition: String,
}

/// One watch evaluation performed for an accepted trigger.
///
/// Returned by the engine for logging and tests. The durable copy lives in
/// `watch_hits`; this is a compact projection of the same decision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchEvaluation {
    pub watch_id: WatchId,
    pub name: String,
    pub action: WatchAction,
    pub outcome: WatchOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<TaskId>,
}

#[derive(Debug, Error)]
pub enum EngineError {
    #[error("not found: {0}")]
    NotFound(String),
    #[error("invalid state: {0}")]
    InvalidState(String),
    #[error("policy denied: {0}")]
    PolicyDenied(String),
    #[error("validation failed: {0}")]
    Validation(String),
    #[error("invalid request: {0}")]
    Invalid(String),
    #[error("store error: {0}")]
    Store(String),
    #[error("model error: {0}")]
    Model(String),
    #[error("internal error: {0}")]
    Internal(String),
}

impl EngineError {
    pub fn code(&self) -> i64 {
        match self {
            Self::Validation(_) | Self::Invalid(_) => 40001,
            Self::PolicyDenied(_) => 40301,
            Self::NotFound(_) => 40401,
            Self::InvalidState(_) => 40902,
            Self::Store(_) | Self::Model(_) | Self::Internal(_) => 50001,
        }
    }
}

/// The engine surface used by protocol handlers. `subscribe` yields committed
/// domain events in `seq` order; clients catch up via `sync.since` separately.
#[async_trait]
pub trait EngineApi: Send + Sync {
    async fn create_task(&self, request: CreateTaskRequest) -> Result<CreatedTask, EngineError>;
    /// Create a background candidate whose result is gated by value. Engines
    /// without speculation report it as unsupported.
    async fn create_speculative_task(
        &self,
        request: CreateTaskRequest,
    ) -> Result<CreatedTask, EngineError> {
        let _ = request;
        Err(EngineError::Invalid(
            "speculative tasks are not supported by this engine".to_owned(),
        ))
    }
    /// Create a user-facing main agent. The default reports that the engine
    /// does not implement bot orchestration.
    async fn create_bot(&self, request: CreateBotRequest) -> Result<Bot, EngineError> {
        let _ = request;
        Err(EngineError::Invalid(
            "bots are not supported by this engine".to_owned(),
        ))
    }
    /// Patch one bot's cockpit settings.
    async fn update_bot(&self, request: UpdateBotRequest) -> Result<Bot, EngineError> {
        let _ = request;
        Err(EngineError::Invalid(
            "bots are not supported by this engine".to_owned(),
        ))
    }
    /// List a workspace's bots.
    async fn list_bots(&self, workspace_id: Option<WorkspaceId>) -> Result<Vec<Bot>, EngineError> {
        let _ = workspace_id;
        Err(EngineError::Invalid(
            "bots are not supported by this engine".to_owned(),
        ))
    }
    /// Conversation-list rows with previews and unread counts.
    async fn list_bot_conversations(
        &self,
        workspace_id: Option<WorkspaceId>,
    ) -> Result<Vec<BotConversationSummary>, EngineError> {
        let _ = workspace_id;
        Err(EngineError::Invalid(
            "bots are not supported by this engine".to_owned(),
        ))
    }
    /// Read one bot conversation with its workers.
    async fn get_bot(&self, bot_id: BotId) -> Result<BotView, EngineError> {
        let _ = bot_id;
        Err(EngineError::Invalid(
            "bots are not supported by this engine".to_owned(),
        ))
    }
    /// Read one page of a bot conversation, newest page first.
    async fn get_bot_page(
        &self,
        bot_id: BotId,
        thread_id: Option<ThreadId>,
        before: Option<BotMessageId>,
        limit: Option<usize>,
    ) -> Result<BotView, EngineError> {
        let _ = (bot_id, thread_id, before, limit);
        Err(EngineError::Invalid(
            "bots are not supported by this engine".to_owned(),
        ))
    }
    /// Advance one bot's read watermark and return the remaining unread count.
    async fn mark_bot_read(
        &self,
        bot_id: BotId,
        message_id: Option<BotMessageId>,
    ) -> Result<BotReadState, EngineError> {
        let _ = (bot_id, message_id);
        Err(EngineError::Invalid(
            "bots are not supported by this engine".to_owned(),
        ))
    }
    /// Read one bot conversation filtered to a single thread.
    async fn get_bot_thread(
        &self,
        bot_id: BotId,
        thread_id: ThreadId,
    ) -> Result<BotView, EngineError> {
        let _ = thread_id;
        self.get_bot(bot_id).await
    }
    /// List the thread slices present in one bot transcript, newest first.
    async fn list_bot_threads(&self, bot_id: BotId) -> Result<Vec<BotThreadSummary>, EngineError> {
        let _ = bot_id;
        Err(EngineError::Invalid(
            "bot threads are not supported by this engine".to_owned(),
        ))
    }
    /// Permanently delete one user bot and its transcript.
    async fn delete_bot(&self, bot_id: BotId) -> Result<BotDeletion, EngineError> {
        let _ = bot_id;
        Err(EngineError::Invalid(
            "bot deletion is not supported by this engine".to_owned(),
        ))
    }
    /// Append a user message and start one bot planning turn.
    async fn send_bot_message(
        &self,
        bot_id: BotId,
        content: String,
    ) -> Result<BotMessage, EngineError> {
        let _ = (bot_id, content);
        Err(EngineError::Invalid(
            "bots are not supported by this engine".to_owned(),
        ))
    }
    /// Make one bot the workspace fallback for unbound inbound events.
    async fn set_default_bot(&self, bot_id: BotId) -> Result<Bot, EngineError> {
        let _ = bot_id;
        Err(EngineError::Invalid(
            "bots are not supported by this engine".to_owned(),
        ))
    }
    /// Bind a bot to one channel or thread.
    async fn bind_bot(
        &self,
        bot_id: BotId,
        channel_id: Option<ChannelId>,
        thread_id: Option<ThreadId>,
    ) -> Result<BotBinding, EngineError> {
        let _ = (bot_id, channel_id, thread_id);
        Err(EngineError::Invalid(
            "bot bindings are not supported by this engine".to_owned(),
        ))
    }
    /// Remove one bot binding.
    async fn unbind_bot(&self, binding_id: BotBindingId) -> Result<BotBinding, EngineError> {
        let _ = binding_id;
        Err(EngineError::Invalid(
            "bot bindings are not supported by this engine".to_owned(),
        ))
    }
    /// List bot bindings in a workspace.
    async fn list_bot_bindings(
        &self,
        workspace_id: Option<WorkspaceId>,
        bot_id: Option<BotId>,
    ) -> Result<Vec<BotBinding>, EngineError> {
        let _ = (workspace_id, bot_id);
        Err(EngineError::Invalid(
            "bot bindings are not supported by this engine".to_owned(),
        ))
    }
    /// Subscribe an existing worker to another thread.
    async fn subscribe_task(
        &self,
        task_id: TaskId,
        thread_id: ThreadId,
    ) -> Result<bool, EngineError> {
        let _ = (task_id, thread_id);
        Err(EngineError::Invalid(
            "thread subscriptions are not supported by this engine".to_owned(),
        ))
    }
    /// Remove a worker from one thread.
    async fn unsubscribe_task(
        &self,
        task_id: TaskId,
        thread_id: ThreadId,
    ) -> Result<bool, EngineError> {
        let _ = (task_id, thread_id);
        Err(EngineError::Invalid(
            "thread subscriptions are not supported by this engine".to_owned(),
        ))
    }
    /// Expand one stable reference (trigger/thread/task/run/memory/approval/
    /// context) into a compact summary and next-hop refs.
    async fn expand_context(
        &self,
        workspace_id: WorkspaceId,
        kind: String,
        id: String,
    ) -> Result<Value, EngineError> {
        let _ = (workspace_id, kind, id);
        Err(EngineError::Invalid(
            "context expansion is not supported by this engine".to_owned(),
        ))
    }
    /// Active workers subscribed to a thread, with their subscription kind.
    async fn thread_subscribers(
        &self,
        thread_id: ThreadId,
    ) -> Result<Vec<(Task, String)>, EngineError> {
        let _ = thread_id;
        Err(EngineError::Invalid(
            "thread subscriptions are not supported by this engine".to_owned(),
        ))
    }
    async fn send_task(&self, task_id: TaskId, message: String) -> Result<(), EngineError>;
    async fn stop_task(&self, task_id: TaskId) -> Result<Task, EngineError>;
    /// Stop every non-terminal task in one workspace. `workspace_id: None`
    /// targets the engine's default workspace only; other workspaces are
    /// never touched. Tasks that are already terminal are skipped and are not
    /// reported as failures, so the call is idempotent.
    async fn stop_all_tasks(
        &self,
        workspace_id: Option<WorkspaceId>,
    ) -> Result<TaskStopAllOutcome, EngineError> {
        let _ = workspace_id;
        Err(EngineError::Invalid(
            "stop all is not supported by this engine".to_owned(),
        ))
    }
    /// In-process engine counters for the metrics endpoint and diagnostics.
    async fn metrics_snapshot(&self) -> EngineMetricsSnapshot {
        EngineMetricsSnapshot::default()
    }
    /// Configured model roles exposed by the health center.
    ///
    /// Engines without a gateway return an empty list.
    fn model_roles(&self) -> Vec<ModelRoleView> {
        Vec::new()
    }
    /// Run a minimal model completion to verify provider connectivity.
    ///
    /// Implementations must bound the probe (timeout) and redact errors. The
    /// default reports that the engine does not support probes.
    async fn test_model(&self) -> Result<ModelProbe, EngineError> {
        Err(EngineError::Invalid(
            "model probe is not supported by this engine".to_owned(),
        ))
    }
    /// Read the persisted global model gateway document as a UI view.
    fn model_gateway_view(&self) -> Result<crate::model_gateway::ModelGatewayView, EngineError> {
        Err(EngineError::Invalid(
            "model gateway is not supported by this engine".to_owned(),
        ))
    }
    /// Create or update one provider and install the new routing state.
    async fn model_provider_save(
        &self,
        _input: crate::model_gateway::ModelProviderInput,
    ) -> Result<crate::model_gateway::ModelGatewayView, EngineError> {
        Err(EngineError::Invalid(
            "model gateway is not supported by this engine".to_owned(),
        ))
    }
    async fn model_provider_delete(
        &self,
        _provider_id: &str,
        _force: bool,
    ) -> Result<crate::model_gateway::ModelGatewayView, EngineError> {
        Err(EngineError::Invalid(
            "model gateway is not supported by this engine".to_owned(),
        ))
    }
    async fn model_provider_set_enabled(
        &self,
        _provider_id: &str,
        _enabled: bool,
        _force: bool,
    ) -> Result<crate::model_gateway::ModelGatewayView, EngineError> {
        Err(EngineError::Invalid(
            "model gateway is not supported by this engine".to_owned(),
        ))
    }
    async fn model_provider_reorder(
        &self,
        _provider_ids: Vec<String>,
    ) -> Result<crate::model_gateway::ModelGatewayView, EngineError> {
        Err(EngineError::Invalid(
            "model gateway is not supported by this engine".to_owned(),
        ))
    }
    async fn model_provider_test(
        &self,
        _provider_id: &str,
        _model_id: Option<&str>,
    ) -> Result<crate::model_gateway::ModelProbeResult, EngineError> {
        Err(EngineError::Invalid(
            "model gateway is not supported by this engine".to_owned(),
        ))
    }
    async fn model_catalog_fetch(
        &self,
        _provider_id: &str,
    ) -> Result<Vec<crate::model_gateway::RemoteModel>, EngineError> {
        Err(EngineError::Invalid(
            "model gateway is not supported by this engine".to_owned(),
        ))
    }
    async fn model_role_set(
        &self,
        _role: &str,
        _model: Option<String>,
    ) -> Result<crate::model_gateway::ModelGatewayView, EngineError> {
        Err(EngineError::Invalid(
            "model gateway is not supported by this engine".to_owned(),
        ))
    }
    /// Explain what a task did: durable, redacted steps and totals.
    async fn task_trace(&self, task_id: TaskId) -> Result<crate::trace::TaskTrace, EngineError> {
        let _ = task_id;
        Err(EngineError::Invalid(
            "task trace is not supported by this engine".to_owned(),
        ))
    }
    /// Explain why a task is stuck, failed, waiting or done. Rule-based facts
    /// are always returned; an optional model may rewrite the summary.
    async fn diagnose_task(
        &self,
        task_id: TaskId,
    ) -> Result<crate::diagnosis::Diagnosis, EngineError> {
        let _ = task_id;
        Err(EngineError::Invalid(
            "diagnosis is not supported by this engine".to_owned(),
        ))
    }
    /// Resume blocked tasks bound to a device after a heartbeat.
    async fn resume_device_tasks(
        &self,
        device_id: sbot_domain::DeviceId,
    ) -> Result<Vec<TaskId>, EngineError> {
        let _ = device_id;
        Err(EngineError::Invalid(
            "device resume is not supported by this engine".to_owned(),
        ))
    }
    /// Move a non-running task to another online device in the same workspace.
    async fn migrate_task(
        &self,
        task_id: TaskId,
        device_id: sbot_domain::DeviceId,
    ) -> Result<Task, EngineError> {
        let _ = (task_id, device_id);
        Err(EngineError::Invalid(
            "device migration is not supported by this engine".to_owned(),
        ))
    }
    /// Effective policy rules and their in-process hit counts.
    async fn policy_overview(&self) -> PolicyOverview {
        PolicyOverview {
            version: 0,
            rules: Vec::new(),
        }
    }
    /// Evaluate a synthetic policy context without executing anything.
    async fn policy_preview(
        &self,
        request: PolicyPreviewRequest,
    ) -> Result<PolicyPreview, EngineError> {
        let _ = request;
        Err(EngineError::Invalid(
            "policy preview is not supported by this engine".to_owned(),
        ))
    }
    async fn pause_task(&self, task_id: TaskId) -> Result<Task, EngineError>;
    async fn resume_task(&self, task_id: TaskId) -> Result<Task, EngineError>;
    /// Create a fresh task/run from a failed, cancelled, rejected or blocked
    /// task. Terminal-but-completed tasks cannot be retried.
    async fn retry_task(&self, task_id: TaskId) -> Result<CreatedTask, EngineError> {
        let _ = task_id;
        Err(EngineError::InvalidState(
            "retry is not supported by this engine".to_owned(),
        ))
    }
    async fn submit_inbound(&self, event: InboundEvent) -> Result<InboundOutcome, EngineError>;
    async fn respond_approval(
        &self,
        approval_id: ApprovalId,
        decision: ApprovalDecision,
        decided_by: Option<String>,
        second_code: Option<String>,
    ) -> Result<ApprovalOutcome, EngineError>;
    /// Respond to an approval using a validated delegation.
    ///
    /// `delegation` is `(delegation_id, to_user)` after the server has checked
    /// state, scope and delegate. The default implementation ignores the
    /// delegation so fake engines keep compiling; the real engine records it on
    /// the approval before deciding. R3 second-code checks are never bypassed.
    async fn respond_approval_delegated(
        &self,
        approval_id: ApprovalId,
        decision: ApprovalDecision,
        decided_by: Option<String>,
        second_code: Option<String>,
        delegation: Option<(String, String)>,
    ) -> Result<ApprovalOutcome, EngineError> {
        let _ = delegation;
        self.respond_approval(approval_id, decision, decided_by, second_code)
            .await
    }
    async fn undo_receipt(
        &self,
        task_id: TaskId,
        action_index: Option<usize>,
    ) -> Result<UndoOutcome, EngineError>;
    /// Local-only one-time R3 confirmation code.
    async fn approval_second_code(
        &self,
        approval_id: ApprovalId,
    ) -> Result<SecondCode, EngineError>;
    async fn task_detail(&self, task_id: TaskId) -> Result<TaskDetail, EngineError>;
    /// Extract a reviewable draft skill from a `Done` task's tool trajectory.
    ///
    /// The implementation persists a new draft (or returns the existing draft
    /// derived from the same task) and never executes or replays the steps.
    /// Engines without durable event access report that extraction is
    /// unsupported.
    async fn extract_skill(&self, task_id: TaskId) -> Result<Skill, EngineError> {
        let _ = task_id;
        Err(EngineError::Invalid(
            "skill extraction is not supported by this engine".to_owned(),
        ))
    }
    /// Create an ordinary task guided by an active reviewed skill (M2-K3).
    ///
    /// The skill's steps are rendered into the task goal as text; nothing is
    /// replayed deterministically. Normal policy and approvals apply to every
    /// tool call, and a failed step falls back to ordinary retry. Engines
    /// without skill support report reuse as unsupported.
    async fn reuse_skill(
        &self,
        skill_id: sbot_domain::SkillId,
        input: String,
        project_id: Option<sbot_domain::ProjectId>,
        device: Option<sbot_domain::DeviceId>,
    ) -> Result<CreatedTask, EngineError> {
        let _ = (skill_id, input, project_id, device);
        Err(EngineError::Invalid(
            "skill reuse is not supported by this engine".to_owned(),
        ))
    }
    /// Return the active task a thread currently direct-passes to, if any.
    ///
    /// Subscriptions call this at read time to compute their direct-pass badge;
    /// the binding itself is owned by the engine and is never persisted on the
    /// subscription. Engines without thread routing return `None`.
    async fn thread_active_task(&self, thread_id: ThreadId) -> Option<TaskId> {
        let _ = thread_id;
        None
    }
    async fn watchdog_status(&self) -> Result<WatchdogSnapshot, EngineError>;
    /// Validate a rule patch and hold it for confirmation.
    async fn propose_watchdog_rules(
        &self,
        _patch: WatchdogRulesPatch,
    ) -> Result<WatchdogRulesProposal, EngineError> {
        Err(EngineError::Invalid(
            "watchdog rule updates are not supported by this engine".to_owned(),
        ))
    }
    /// Apply a previously proposed rule change.
    async fn apply_watchdog_rules(
        &self,
        _proposal_id: String,
    ) -> Result<WatchdogConfigView, EngineError> {
        Err(EngineError::Invalid(
            "watchdog rule updates are not supported by this engine".to_owned(),
        ))
    }
    /// Append a user message to the workspace's hidden Watchdog bot and run
    /// one turn. Engines without bot support report the feature as invalid.
    async fn ask_watchdog(
        &self,
        _workspace_id: WorkspaceId,
        _message: String,
    ) -> Result<WatchdogAskOutcome, EngineError> {
        Err(EngineError::Invalid(
            "watchdog conversations are not supported by this engine".to_owned(),
        ))
    }
    /// Run one watchdog pass, optionally leasing the loop to an external
    /// `sbot-watchdogd` process. Engines without a control loop only return
    /// their current status.
    async fn watchdog_tick_now(
        &self,
        _external: Option<ExternalWatchdogReport>,
    ) -> Result<WatchdogSnapshot, EngineError> {
        self.watchdog_status().await
    }
    /// Risk ceiling applied when a task omits `risk_ceiling`. The server
    /// compares it against a capability token's cap before creating the task.
    fn default_risk_ceiling(&self) -> RiskLevel {
        RiskLevel::R2
    }
    fn subscribe(&self) -> broadcast::Receiver<EventEnvelope>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn canonical_labels_round_trip() {
        assert_eq!(SourceTrust::User.as_label(), "trusted:user");
        assert_eq!(SourceTrust::Im.as_label(), "untrusted:im");
        assert_eq!(SourceTrust::Web.as_label(), "untrusted:web");
        assert_eq!(SourceTrust::Tool.as_label(), "tool:output");

        for trust in [
            SourceTrust::User,
            SourceTrust::Im,
            SourceTrust::Web,
            SourceTrust::Tool,
        ] {
            assert_eq!(SourceTrust::from_label(trust.as_label()), Some(trust));
        }
        assert_eq!(SourceTrust::from_label("bogus"), None);
    }

    #[test]
    fn source_mapping_matrix_is_conservative() {
        let none = Value::Null;
        for source in ["cli", "desktop", "local", "CLI", "cli:main"] {
            assert_eq!(
                default_trust_for_source(source, &none),
                SourceTrust::User,
                "{source} should be trusted user input"
            );
        }
        for source in [
            "feishu",
            "feishu_long",
            "email",
            "imap",
            "telegram",
            "slack",
            "timer",
            "unknown",
            "",
        ] {
            assert_eq!(
                default_trust_for_source(source, &none),
                SourceTrust::Im,
                "{source} should be untrusted chat content"
            );
        }
        for source in ["webhook", "http", "https", "url", "browser"] {
            assert_eq!(
                default_trust_for_source(source, &none),
                SourceTrust::Web,
                "{source} should be untrusted web content"
            );
        }
    }

    #[test]
    fn metadata_source_is_a_fallback_and_metadata_trust_is_ignored() {
        let metadata = json!({ "source": "feishu" });
        assert_eq!(default_trust_for_source("", &metadata), SourceTrust::Im);
        assert_eq!(
            default_trust_for_source(
                "webhook",
                &json!({ "source": "cli", "trust": "trusted:user" })
            ),
            SourceTrust::Web,
            "attacker-controlled metadata must not escalate trust"
        );
        assert_eq!(
            default_trust_for_source("cli", &json!({ "trust": "tool:output" })),
            SourceTrust::User,
            "only InboundEvent.trust may override the source mapping"
        );
    }

    #[test]
    fn watchdog_config_view_rounds_durations_and_sorts_tools() {
        let config = sbot_watchdog::WatchdogConfig {
            no_progress_after: chrono::Duration::milliseconds(1500),
            prompt_after: chrono::Duration::seconds(90),
            restart_after: chrono::Duration::seconds(180),
            terminate_after: chrono::Duration::seconds(240),
            loop_repeat_threshold: 7,
            long_task_tools: ["pty.exec".to_owned(), "browser.navigate".to_owned()]
                .into_iter()
                .collect(),
            long_task_grace: chrono::Duration::seconds(900),
            error_threshold: 4,
            backlog_threshold: 32,
            provider_error_threshold: 6,
        };
        let view = WatchdogConfigView::from(&config);
        assert_eq!(view.no_progress_secs, 1);
        assert_eq!(view.prompt_secs, 90);
        assert_eq!(view.restart_secs, 180);
        assert_eq!(view.terminate_secs, 240);
        assert_eq!(view.long_task_grace_secs, 900);
        assert_eq!(view.loop_repeat_threshold, 7);
        assert_eq!(view.error_threshold, 4);
        assert_eq!(view.backlog_threshold, 32);
        assert_eq!(view.provider_error_threshold, 6);
        assert_eq!(view.long_task_tools, vec!["browser.navigate", "pty.exec"]);
    }

    #[test]
    fn watchdog_snapshot_config_defaults_for_old_payloads() {
        let snapshot: WatchdogSnapshot = serde_json::from_value(json!({
            "running": false,
            "last_tick_at": null,
            "active_runs": 0,
            "alerts": [],
        }))
        .expect("snapshot without config");
        assert_eq!(snapshot.config, WatchdogConfigView::default());
    }

    #[test]
    fn inbound_event_trust_defaults_for_backward_compatibility() {
        let event: InboundEvent = serde_json::from_value(json!({
            "channel": "cli",
            "external_id": "msg-1",
            "thread_external_id": "thread-1",
            "text": "hello"
        }))
        .expect("legacy event deserializes");
        assert_eq!(event.trust, None);

        let explicit: InboundEvent = serde_json::from_value(json!({
            "channel": "cli",
            "external_id": "msg-1",
            "thread_external_id": "thread-1",
            "text": "hello",
            "trust": "web"
        }))
        .expect("explicit trust deserializes");
        assert_eq!(explicit.trust, Some(SourceTrust::Web));

        let serialized = serde_json::to_value(event).expect("serialize");
        assert!(
            serialized.get("trust").is_none(),
            "absent trust must not be serialized"
        );
    }
}
