//! Core domain entities shared by the engine, store and protocol layers.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::DomainError;
use crate::ids::{
    ApprovalId, ArtifactId, BotBindingId, BotId, BotMessageId, ChannelId, ContextPackId,
    DelegationId, DeviceCertificateId, DeviceId, EmailDraftId, FeedbackId, MemoryId,
    NotificationId, OutboxId, ProjectId, ReceiptId, RunId, SubscriptionId, TaskId, ThreadId,
    TriggerId, WorkspaceId,
};
use crate::risk::{
    ApprovalMode, AutonomyLevel, NotificationCategory, Priority, ReasoningEffort, RiskLevel,
};
use crate::state::{ApprovalState, ChannelState, RunState, TaskState, ThreadState};

fn default_true() -> bool {
    true
}

fn default_metadata() -> Value {
    Value::Object(Default::default())
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Workspace {
    pub id: WorkspaceId,
    pub name: String,
    #[serde(default = "default_metadata")]
    pub settings: Value,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ChannelKind {
    Cli,
    Feishu,
    Email,
    Webhook,
    Timer,
    Web,
    /// `as_str` and the persisted/JSON wire form are both `github`; the
    /// variant-level rename overrides serde's `git_hub` split.
    #[serde(rename = "github")]
    GitHub,
}

impl ChannelKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Cli => "cli",
            Self::Feishu => "feishu",
            Self::Email => "email",
            Self::Webhook => "webhook",
            Self::Timer => "timer",
            Self::Web => "web",
            Self::GitHub => "github",
        }
    }

    pub fn from_wire(value: &str) -> Option<Self> {
        Some(match value {
            "cli" => Self::Cli,
            "feishu" => Self::Feishu,
            "email" => Self::Email,
            "webhook" => Self::Webhook,
            "timer" => Self::Timer,
            "web" => Self::Web,
            "github" => Self::GitHub,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Channel {
    pub id: ChannelId,
    pub workspace_id: WorkspaceId,
    pub kind: ChannelKind,
    #[serde(default = "default_metadata")]
    pub config: Value,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub read_position: Option<String>,
    pub created_at: DateTime<Utc>,
}

impl Channel {
    pub fn state(&self) -> ChannelState {
        if self.enabled {
            ChannelState::Enabled
        } else {
            ChannelState::Disabled
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Thread {
    pub id: ThreadId,
    pub workspace_id: WorkspaceId,
    pub channel_id: ChannelId,
    pub external_id: String,
    pub title: Option<String>,
    pub state: ThreadState,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Attachment {
    pub name: String,
    pub uri: String,
    pub mime: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct TriggerContent {
    pub text: String,
    #[serde(default)]
    pub attachments: Vec<Attachment>,
    #[serde(default = "default_metadata")]
    pub metadata: Value,
}

impl TriggerContent {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            attachments: Vec::new(),
            metadata: default_metadata(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TriggerDisposition {
    /// Persisted before the main agent decides; the durable inbound queue
    /// resumes these after a restart.
    Pending,
    Accepted,
    Filtered,
    Duplicate,
}

impl TriggerDisposition {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Accepted => "accepted",
            Self::Filtered => "filtered",
            Self::Duplicate => "duplicate",
        }
    }

    pub fn from_wire(value: &str) -> Option<Self> {
        Some(match value {
            "pending" => Self::Pending,
            "accepted" => Self::Accepted,
            "filtered" => Self::Filtered,
            "duplicate" => Self::Duplicate,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Trigger {
    pub id: TriggerId,
    pub workspace_id: WorkspaceId,
    pub channel_id: ChannelId,
    pub thread_id: ThreadId,
    pub external_id: Option<String>,
    pub actor: Option<String>,
    pub content: TriggerContent,
    pub disposition: TriggerDisposition,
    pub received_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Mandate {
    pub goal: String,
    #[serde(default)]
    pub scope: Vec<String>,
    pub risk_ceiling: RiskLevel,
    #[serde(default)]
    pub autonomy: AutonomyLevel,
    /// Approval preset inherited from the dispatching bot (or the creator).
    #[serde(default)]
    pub approval_mode: ApprovalMode,
    pub created_by: String,
    pub source: String,
    #[serde(default)]
    pub notes: Option<String>,
}

impl Mandate {
    pub fn for_task(goal: impl Into<String>, created_by: impl Into<String>) -> Self {
        Self {
            goal: goal.into(),
            scope: Vec::new(),
            risk_ceiling: RiskLevel::R2,
            autonomy: AutonomyLevel::default(),
            approval_mode: ApprovalMode::default(),
            created_by: created_by.into(),
            source: "user".to_owned(),
            notes: None,
        }
    }
}

/// How a task uses long-term memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MemorySessionMode {
    /// Recall and extraction follow workspace defaults.
    #[default]
    Inherit,
    /// Recall is allowed, but the task must not write or extract memories.
    ReadOnly,
    /// Neither recall nor extraction.
    Off,
    /// Recall and extraction stay scoped to this task; nothing is promoted.
    Ephemeral,
}

impl MemorySessionMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Inherit => "inherit",
            Self::ReadOnly => "read_only",
            Self::Off => "off",
            Self::Ephemeral => "ephemeral",
        }
    }

    pub fn allows_recall(self) -> bool {
        matches!(self, Self::Inherit | Self::ReadOnly)
    }

    pub fn allows_extraction(self) -> bool {
        matches!(self, Self::Inherit)
    }
}

/// A user-created main agent.
///
/// A bot owns the conversation with the user and dispatches work to isolated
/// [`Task`] workers. It never executes tools itself: its only tools create,
/// inspect, message and stop worker tasks, plus read/write long-term memory.
/// Role of a bot in the workspace.
///
/// User bots are created and named by the user; watchdog bots are system-owned
/// and hidden from the ordinary bot list.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotKind {
    #[default]
    User,
    Watchdog,
}

impl BotKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Watchdog => "watchdog",
        }
    }

    pub fn from_wire(value: &str) -> Option<Self> {
        Some(match value {
            "user" => Self::User,
            "watchdog" => Self::Watchdog,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Bot {
    pub id: BotId,
    pub workspace_id: WorkspaceId,
    pub name: String,
    /// User-authored operating instructions appended to the bot's system prompt.
    #[serde(default)]
    pub instructions: String,
    /// Optional model override (role name or `provider/model`). `None` uses the
    /// engine's configured bot role.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Optional worker model override. `None` follows the router model above.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_model: Option<String>,
    /// Requested model reasoning effort. `None` lets the provider decide.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<ReasoningEffort>,
    /// How the bot's workers ask before changing things.
    #[serde(default)]
    pub approval_mode: ApprovalMode,
    /// Whether this bot is the workspace fallback for unbound inbound events.
    #[serde(default)]
    pub is_default: bool,
    #[serde(default)]
    pub kind: BotKind,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BotBinding {
    pub id: BotBindingId,
    pub workspace_id: WorkspaceId,
    pub bot_id: BotId,
    /// Channel-wide binding. Exactly one of `channel_id`/`thread_id` is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<ChannelId>,
    /// Thread override; wins over the channel binding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotMessageRole {
    User,
    Assistant,
    /// Internal worker lifecycle report injected into the bot context.
    Report,
    /// Local operational notice (for example a failed bot turn).
    System,
    /// Compact inbound-channel event (accepted, ignored, direct-passed, stopped).
    Event,
}

impl BotMessageRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Assistant => "assistant",
            Self::Report => "report",
            Self::System => "system",
            Self::Event => "event",
        }
    }

    pub fn from_wire(value: &str) -> Option<Self> {
        Some(match value {
            "user" => Self::User,
            "assistant" => Self::Assistant,
            "report" => Self::Report,
            "system" => Self::System,
            "event" => Self::Event,
            _ => return None,
        })
    }
}

/// One durable message in a bot conversation.
///
/// Worker reports carry the worker task id and the state that triggered the
/// report, so the event listener can deduplicate replayed events.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BotMessage {
    pub id: BotMessageId,
    pub bot_id: BotId,
    pub workspace_id: WorkspaceId,
    pub role: BotMessageRole,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<TaskId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_state: Option<TaskState>,
    /// Originating thread for inbound events and channel replies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    /// Originating channel for inbound events and channel replies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<ChannelId>,
    /// Trigger that produced an inbound event message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger_id: Option<TriggerId>,
    /// Durable idempotency key for replayed events. `None` for chat messages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dedupe_key: Option<String>,
    #[serde(default = "default_metadata")]
    pub metadata: Value,
    pub created_at: DateTime<Utc>,
}

/// One thread slice of a bot transcript.
///
/// The conversation switcher only needs the newest message per thread plus a
/// count, so this projection is computed in the store instead of loading full
/// transcripts. `preview` is clipped by the caller that renders it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BotThreadSummary {
    pub thread_id: ThreadId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<ChannelId>,
    pub message_count: u64,
    pub last_role: BotMessageRole,
    pub preview: String,
    pub last_at: DateTime<Utc>,
}

/// One row of the IM-style conversation list.
///
/// Kept separate from [`Bot`] so the rail can show a preview and an unread
/// badge for every bot without loading its transcript.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotConversationSummary {
    pub bot_id: BotId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_message_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub last_role: Option<BotMessageRole>,
    #[serde(default)]
    pub preview: String,
    /// Incoming messages (assistant/report/event/system) after the read mark.
    #[serde(default)]
    pub unread: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Task {
    pub id: TaskId,
    pub workspace_id: WorkspaceId,
    pub thread_id: Option<ThreadId>,
    pub title: String,
    pub state: TaskState,
    pub mandate: Mandate,
    pub policy_version: u64,
    /// Device this task is bound to, when it must execute on one machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_id: Option<DeviceId>,
    /// Project this task belongs to, when created under one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<ProjectId>,
    /// Reviewed skill version that guided this task's goal (M2-K3).
    ///
    /// Lineage only: it records which skill prompt was used, never a
    /// deterministic replay or a pre-approval of any tool call.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill_id: Option<crate::ids::SkillId>,
    /// Main agent that dispatched this worker task. `None` means a user or
    /// channel created the task directly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<BotId>,
    /// Per-task memory policy (H11).
    #[serde(default)]
    pub memory_mode: MemorySessionMode,
    pub created_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
}

impl Task {
    pub fn is_terminal(&self) -> bool {
        self.state.is_terminal()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct TaskReport {
    pub summary: String,
    #[serde(default)]
    pub artifacts: Vec<ArtifactId>,
    #[serde(default)]
    pub cost_micros: u64,
    #[serde(default)]
    pub duration_ms: u64,
    /// Labels of context-pack sources the model was instructed to cite.
    #[serde(default)]
    pub citations: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Run {
    pub id: RunId,
    pub task_id: TaskId,
    pub state: RunState,
    pub model: Option<String>,
    pub started_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
    pub report: Option<TaskReport>,
}

/// User signal captured from a task/run outcome.
///
/// Feedback is append-only intent, not a policy or memory mutation. L2/L3
/// consume it later to propose candidates and evaluate regressions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeedbackKind {
    Up,
    Down,
    Correction,
    Remember,
    Forget,
}

impl FeedbackKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Up => "up",
            Self::Down => "down",
            Self::Correction => "correction",
            Self::Remember => "remember",
            Self::Forget => "forget",
        }
    }

    pub fn from_wire(value: &str) -> Option<Self> {
        Some(match value {
            "up" => Self::Up,
            "down" => Self::Down,
            "correction" => Self::Correction,
            "remember" => Self::Remember,
            "forget" => Self::Forget,
            _ => return None,
        })
    }
}

/// Processing state for captured feedback.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeedbackState {
    /// Captured without a task/run link.
    New,
    /// Captured with a task and/or run link.
    Linked,
    /// Reviewed by the controller (L2/L3 hook point).
    Processed,
    /// Reviewed and intentionally discarded; the record remains.
    Dismissed,
}

impl FeedbackState {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::New => "new",
            Self::Linked => "linked",
            Self::Processed => "processed",
            Self::Dismissed => "dismissed",
        }
    }

    pub fn from_wire(value: &str) -> Option<Self> {
        Some(match value {
            "new" => Self::New,
            "linked" => Self::Linked,
            "processed" => Self::Processed,
            "dismissed" => Self::Dismissed,
            _ => return None,
        })
    }
}

/// One captured feedback record (`feedback`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Feedback {
    pub id: FeedbackId,
    pub workspace_id: WorkspaceId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<TaskId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<RunId>,
    pub kind: FeedbackKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    pub created_by: String,
    pub created_at: DateTime<Utc>,
    pub state: FeedbackState,
    pub processed_at: Option<DateTime<Utc>>,
    #[serde(default = "default_metadata")]
    pub metadata: Value,
}

/// What a user follows. The target is an external key owned by the provider
/// (PR number, mail thread id, chat topic); SBOT never polls it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubscriptionKind {
    Thread,
    Pr,
    EmailThread,
    GroupTopic,
}

impl SubscriptionKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Thread => "thread",
            Self::Pr => "pr",
            Self::EmailThread => "email_thread",
            Self::GroupTopic => "group_topic",
        }
    }

    pub fn from_wire(value: &str) -> Option<Self> {
        Some(match value {
            "thread" => Self::Thread,
            "pr" => Self::Pr,
            "email_thread" => Self::EmailThread,
            "group_topic" => Self::GroupTopic,
            _ => return None,
        })
    }
}

/// Lifecycle of a user subscription. Archived rows are kept for audit and can
/// be reactivated by setting the state back to `active`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubscriptionState {
    Active,
    Muted,
    Archived,
}

impl SubscriptionState {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Muted => "muted",
            Self::Archived => "archived",
        }
    }

    pub fn from_wire(value: &str) -> Option<Self> {
        Some(match value {
            "active" => Self::Active,
            "muted" => Self::Muted,
            "archived" => Self::Archived,
            _ => return None,
        })
    }
}

/// One generic user subscription (`subscriptions`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Subscription {
    pub id: SubscriptionId,
    pub workspace_id: WorkspaceId,
    pub kind: SubscriptionKind,
    pub target: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub state: SubscriptionState,
    pub created_by: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_activity_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ActionRequest {
    pub tool: String,
    #[serde(default = "default_metadata")]
    pub arguments: Value,
    pub summary: String,
    pub impact: String,
    pub preview: Option<String>,
    #[serde(default)]
    pub reversible: bool,
    pub compensator: Option<String>,
    pub idempotency_key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum ApprovalDecision {
    Approve,
    Reject { reason: Option<String> },
    ModifyApprove { arguments: Value },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Approval {
    pub id: ApprovalId,
    pub workspace_id: WorkspaceId,
    pub task_id: TaskId,
    pub run_id: RunId,
    pub action: ActionRequest,
    pub risk: RiskLevel,
    pub policy_rule_id: Option<String>,
    pub state: ApprovalState,
    pub requested_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub decided_at: Option<DateTime<Utc>>,
    pub decided_by: Option<String>,
    pub delegation_id: Option<String>,
    pub decision: Option<ApprovalDecision>,
    #[serde(default)]
    pub second_confirmed: bool,
}

/// Minimal M1 workspace role. Full team roles land in P1-07.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemberRole {
    Owner,
    Approver,
    Member,
}

impl MemberRole {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::Approver => "approver",
            Self::Member => "member",
        }
    }

    pub fn from_wire(value: &str) -> Option<Self> {
        Some(match value {
            "owner" => Self::Owner,
            "approver" => Self::Approver,
            "member" => Self::Member,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemberStatus {
    Active,
    Invited,
    Revoked,
}

impl MemberStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Invited => "invited",
            Self::Revoked => "revoked",
        }
    }

    pub fn from_wire(value: &str) -> Option<Self> {
        Some(match value {
            "active" => Self::Active,
            "invited" => Self::Invited,
            "revoked" => Self::Revoked,
            _ => return None,
        })
    }
}

/// One minimal M1 workspace member (`workspace_members`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkspaceMember {
    pub workspace_id: WorkspaceId,
    pub user_id: String,
    pub role: MemberRole,
    pub status: MemberStatus,
    pub created_at: DateTime<Utc>,
}

/// What an approval delegation applies to. `Approval` may target one approval
/// (`scope_ref = approval id`) or every approval (`scope_ref = None`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DelegationScope {
    Approval,
    Rule,
    Channel,
}

impl DelegationScope {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Approval => "approval",
            Self::Rule => "rule",
            Self::Channel => "channel",
        }
    }

    pub fn from_wire(value: &str) -> Option<Self> {
        Some(match value {
            "approval" => Self::Approval,
            "rule" => Self::Rule,
            "channel" => Self::Channel,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DelegationState {
    Active,
    Revoked,
    Expired,
}

impl DelegationState {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Revoked => "revoked",
            Self::Expired => "expired",
        }
    }

    pub fn from_wire(value: &str) -> Option<Self> {
        Some(match value {
            "active" => Self::Active,
            "revoked" => Self::Revoked,
            "expired" => Self::Expired,
            _ => return None,
        })
    }
}

/// An approval delegation from one user to another (`approval_delegations`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ApprovalDelegation {
    pub id: DelegationId,
    pub workspace_id: WorkspaceId,
    pub from_user: String,
    pub to_user: String,
    pub scope: DelegationScope,
    pub scope_ref: Option<String>,
    pub state: DelegationState,
    pub expires_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Artifact {
    pub id: ArtifactId,
    pub task_id: TaskId,
    pub kind: String,
    pub uri: String,
    #[serde(default = "default_metadata")]
    pub metadata: Value,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceStatus {
    Online,
    Offline,
    Revoked,
}

/// Hard ceiling for a device's concurrent task quota.
pub const DEVICE_MAX_CONCURRENT_TASKS_LIMIT: u32 = 64;
/// Hard ceiling for a device's daily task quota (`0` means unlimited).
pub const DEVICE_MAX_DAILY_TASKS_LIMIT: u32 = 10_000;
/// Default concurrent task quota for devices created without an explicit value.
pub const DEVICE_DEFAULT_MAX_CONCURRENT_TASKS: u32 = 1;

fn default_device_max_concurrent_tasks() -> u32 {
    DEVICE_DEFAULT_MAX_CONCURRENT_TASKS
}

/// Validate the per-device execution quotas.
///
/// Concurrent capacity must be at least one (a device that cannot run a task
/// is meaningless) and at most [`DEVICE_MAX_CONCURRENT_TASKS_LIMIT`]. The
/// daily quota uses `0` as "unlimited" and is capped at
/// [`DEVICE_MAX_DAILY_TASKS_LIMIT`].
pub fn validate_device_quotas(
    max_concurrent_tasks: u32,
    max_daily_tasks: u32,
) -> Result<(), DomainError> {
    if !(1..=DEVICE_MAX_CONCURRENT_TASKS_LIMIT).contains(&max_concurrent_tasks) {
        return Err(DomainError::Validation(format!(
            "max_concurrent_tasks must be between 1 and {DEVICE_MAX_CONCURRENT_TASKS_LIMIT}"
        )));
    }
    if max_daily_tasks > DEVICE_MAX_DAILY_TASKS_LIMIT {
        return Err(DomainError::Validation(format!(
            "max_daily_tasks must be between 0 and {DEVICE_MAX_DAILY_TASKS_LIMIT} (0 = unlimited)"
        )));
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Device {
    pub id: DeviceId,
    pub workspace_id: WorkspaceId,
    pub name: String,
    pub platform: String,
    pub public_key: String,
    #[serde(default)]
    pub capabilities: Vec<String>,
    pub status: DeviceStatus,
    pub last_seen_at: Option<DateTime<Utc>>,
    /// Maximum tasks that may occupy this device at the same time.
    #[serde(default = "default_device_max_concurrent_tasks")]
    pub max_concurrent_tasks: u32,
    /// Maximum tasks that may be created for this device per UTC day.
    /// `0` means unlimited.
    #[serde(default)]
    pub max_daily_tasks: u32,
}

/// One executor client certificate issued by the Core CA.
///
/// The device row keeps only the current fingerprint; this record retains the
/// serial number so revocation can be published as a CRL and rotation can
/// revoke the certificate it replaces.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeviceCertificate {
    pub id: DeviceCertificateId,
    pub device_id: DeviceId,
    pub workspace_id: WorkspaceId,
    /// Lowercase hex of the X.509 serial number.
    pub serial: String,
    /// Lowercase hex SHA-256 of the DER certificate.
    pub fingerprint: String,
    pub certificate_pem: String,
    pub issued_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoked_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EmailDraftState {
    Draft,
    PendingApproval,
    Approved,
    Rejected,
    Queued,
}

impl EmailDraftState {
    pub fn can_transition_to(&self, next: Self) -> bool {
        matches!(
            (self, next),
            (Self::Draft, Self::PendingApproval)
                | (Self::PendingApproval, Self::Approved | Self::Rejected)
                | (Self::Approved, Self::Queued)
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EmailDraft {
    pub id: EmailDraftId,
    pub workspace_id: WorkspaceId,
    pub to_address: String,
    pub subject: String,
    pub body: String,
    pub in_reply_to: Option<String>,
    #[serde(default)]
    pub references: Vec<String>,
    pub state: EmailDraftState,
    pub created_by: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub approved_at: Option<DateTime<Utc>>,
    pub rejected_at: Option<DateTime<Utc>>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UndoState {
    NotReversible,
    Available,
    Undone,
    Expired,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReceiptAction {
    pub tool: String,
    pub summary: String,
    pub arguments_digest: String,
    pub affected: Option<String>,
    pub preview: Option<String>,
    pub result: Option<String>,
    pub cost_micros: u64,
    pub duration_ms: u64,
    pub reversible: bool,
    pub compensated: bool,
    pub at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Receipt {
    pub id: ReceiptId,
    pub workspace_id: WorkspaceId,
    pub task_id: TaskId,
    #[serde(default)]
    pub actions: Vec<ReceiptAction>,
    pub state: UndoState,
    pub undo_expires_at: Option<DateTime<Utc>>,
    pub undone_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationState {
    Queued,
    Delivered,
    Read,
    Snoozed,
    Dismissed,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Notification {
    pub id: NotificationId,
    pub workspace_id: WorkspaceId,
    pub user_id: String,
    pub category: NotificationCategory,
    pub priority: Priority,
    pub state: NotificationState,
    pub title: String,
    pub body: String,
    pub why: String,
    #[serde(default = "default_metadata")]
    pub payload: Value,
    pub created_at: DateTime<Utc>,
    pub read_at: Option<DateTime<Utc>>,
    pub snoozed_until: Option<DateTime<Utc>>,
    pub batch_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutboxState {
    Pending,
    Sending,
    Sent,
    Failed,
    DeadLettered,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OutboxEntry {
    pub id: OutboxId,
    pub workspace_id: WorkspaceId,
    pub channel_id: Option<ChannelId>,
    pub idempotency_key: String,
    pub payload: Value,
    pub state: OutboxState,
    pub attempts: u32,
    pub next_attempt_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryScope {
    User,
    Workspace,
    Project,
    Session,
    /// Private memory of one main agent (scope_id is the bot id).
    Bot,
}

impl MemoryScope {
    pub fn as_str(&self) -> &str {
        match self {
            Self::User => "user",
            Self::Workspace => "workspace",
            Self::Project => "project",
            Self::Session => "session",
            Self::Bot => "bot",
        }
    }

    pub fn from_wire(value: &str) -> Option<Self> {
        Some(match value {
            "user" => Self::User,
            "workspace" => Self::Workspace,
            "project" => Self::Project,
            "session" => Self::Session,
            "bot" => Self::Bot,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryTier {
    Episodic,
    Semantic,
    Core,
}

impl MemoryTier {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Episodic => "episodic",
            Self::Semantic => "semantic",
            Self::Core => "core",
        }
    }

    pub fn from_wire(value: &str) -> Option<Self> {
        Some(match value {
            "episodic" => Self::Episodic,
            "semantic" => Self::Semantic,
            "core" => Self::Core,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryKind {
    Fact,
    Preference,
    Decision,
    Constraint,
    Summary,
    Skill,
}

impl MemoryKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Fact => "fact",
            Self::Preference => "preference",
            Self::Decision => "decision",
            Self::Constraint => "constraint",
            Self::Summary => "summary",
            Self::Skill => "skill",
        }
    }

    pub fn from_wire(value: &str) -> Option<Self> {
        Some(match value {
            "fact" => Self::Fact,
            "preference" => Self::Preference,
            "decision" => Self::Decision,
            "constraint" => Self::Constraint,
            "summary" => Self::Summary,
            "skill" => Self::Skill,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryState {
    Candidate,
    Active,
    Archived,
    Superseded,
    Deleted,
}

impl MemoryState {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Candidate => "candidate",
            Self::Active => "active",
            Self::Archived => "archived",
            Self::Superseded => "superseded",
            Self::Deleted => "deleted",
        }
    }

    pub fn from_wire(value: &str) -> Option<Self> {
        Some(match value {
            "candidate" => Self::Candidate,
            "active" => Self::Active,
            "archived" => Self::Archived,
            "superseded" => Self::Superseded,
            "deleted" => Self::Deleted,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemorySource {
    User,
    Native,
    Import,
}

impl MemorySource {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Native => "native",
            Self::Import => "import",
        }
    }

    pub fn from_wire(value: &str) -> Option<Self> {
        Some(match value {
            "user" => Self::User,
            "native" => Self::Native,
            "import" => Self::Import,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sensitivity {
    Public,
    Internal,
    Secret,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Memory {
    pub id: MemoryId,
    pub workspace_id: WorkspaceId,
    pub project_id: Option<ProjectId>,
    pub scope: MemoryScope,
    pub scope_id: String,
    pub tier: MemoryTier,
    pub kind: MemoryKind,
    pub title: String,
    pub content: String,
    pub source: MemorySource,
    pub source_ref: Option<String>,
    pub confidence: f32,
    pub sensitivity: Sensitivity,
    pub state: MemoryState,
    #[serde(default)]
    pub pinned: bool,
    /// Replacement memory when this one was superseded.
    #[serde(default)]
    pub superseded_by: Option<MemoryId>,
    /// Start of the interval in which this memory was considered valid.
    #[serde(default)]
    pub valid_from: Option<DateTime<Utc>>,
    /// End of validity. Set when the memory is superseded; `None` means open.
    #[serde(default)]
    pub valid_to: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// A memory that may conflict with a subject memory, with a similarity score.
///
/// Scores come from `conflict_score` in `sbot-store`: `1.0` means the
/// normalized title or content is equal, otherwise the value is the token
/// Jaccard similarity between both memories.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryConflict {
    pub memory: Memory,
    pub score: f32,
}

/// Where a context-pack source comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContextSourceKind {
    File,
    Folder,
    Url,
}

impl ContextSourceKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Folder => "folder",
            Self::Url => "url",
        }
    }

    pub fn from_wire(value: &str) -> Option<Self> {
        Some(match value {
            "file" => Self::File,
            "folder" => Self::Folder,
            "url" => Self::Url,
            _ => return None,
        })
    }
}

/// One workspace-relative file/folder or public HTTP(S) URL attached to a pack.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ContextSource {
    pub kind: ContextSourceKind,
    pub uri: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

impl ContextSource {
    /// Label used in prompts and citations: the user label or the URI.
    pub fn label(&self) -> &str {
        self.label.as_deref().unwrap_or(&self.uri)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContextPackState {
    Active,
    Archived,
}

impl ContextPackState {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Archived => "archived",
        }
    }

    pub fn from_wire(value: &str) -> Option<Self> {
        Some(match value {
            "active" => Self::Active,
            "archived" => Self::Archived,
            _ => return None,
        })
    }
}

/// A named set of sources injected into task runs and cited in reports.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ContextPack {
    pub id: ContextPackId,
    pub workspace_id: WorkspaceId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<TaskId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default)]
    pub sources: Vec<ContextSource>,
    pub state: ContextPackState,
    pub created_at: DateTime<Utc>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serde_round_trips_task() {
        let task = Task {
            id: TaskId::new(),
            workspace_id: WorkspaceId::new(),
            thread_id: None,
            title: "Research remote control".to_owned(),
            state: TaskState::Proposed,
            mandate: Mandate::for_task("research", "user"),
            policy_version: 1,
            device_id: None,
            project_id: None,
            skill_id: None,
            bot_id: None,
            memory_mode: Default::default(),
            created_at: crate::now(),
            ended_at: None,
        };
        let encoded = serde_json::to_string(&task).unwrap();
        let decoded: Task = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, task);
        assert!(!encoded.contains("\"project_id\""));
        assert!(!encoded.contains("\"skill_id\""));
        assert_eq!(decoded.project_id, None);
        assert_eq!(decoded.skill_id, None);
    }

    #[test]
    fn task_project_id_defaults_and_round_trips() {
        let project_id = ProjectId::new();
        let task = Task {
            id: TaskId::new(),
            workspace_id: WorkspaceId::new(),
            thread_id: None,
            title: "Project task".to_owned(),
            state: TaskState::Proposed,
            mandate: Mandate::for_task("project work", "user"),
            policy_version: 1,
            device_id: None,
            project_id: Some(project_id),
            skill_id: Some(crate::SkillId::new()),
            bot_id: None,
            memory_mode: Default::default(),
            created_at: crate::now(),
            ended_at: None,
        };
        let encoded = serde_json::to_value(&task).unwrap();
        assert_eq!(encoded["project_id"], project_id.to_string());
        assert_eq!(encoded["skill_id"], task.skill_id.unwrap().to_string());
        let decoded: Task = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded.project_id, Some(project_id));
        assert_eq!(decoded.skill_id, task.skill_id);

        let bare: Task = serde_json::from_value(serde_json::json!({
            "id": TaskId::new(),
            "workspace_id": WorkspaceId::new(),
            "thread_id": null,
            "title": "Legacy task",
            "state": "proposed",
            "mandate": Mandate::for_task("legacy", "user"),
            "policy_version": 1,
            "created_at": crate::now(),
            "ended_at": null,
        }))
        .unwrap();
        assert_eq!(bare.project_id, None);
    }

    #[test]
    fn approval_decision_modify_round_trips() {
        let decision = ApprovalDecision::ModifyApprove {
            arguments: serde_json::json!({"path": "report.md"}),
        };
        let encoded = serde_json::to_string(&decision).unwrap();
        let decoded: ApprovalDecision = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, decision);
    }

    #[test]
    fn member_and_delegation_round_trip_with_snake_case() {
        let member = WorkspaceMember {
            workspace_id: WorkspaceId::new(),
            user_id: "alice".to_owned(),
            role: MemberRole::Approver,
            status: MemberStatus::Active,
            created_at: crate::now(),
        };
        let encoded = serde_json::to_value(&member).unwrap();
        assert_eq!(encoded["role"], "approver");
        assert_eq!(encoded["status"], "active");
        let decoded: WorkspaceMember = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded, member);

        let delegation = ApprovalDelegation {
            id: DelegationId::new(),
            workspace_id: WorkspaceId::new(),
            from_user: "owner".to_owned(),
            to_user: "alice".to_owned(),
            scope: DelegationScope::Approval,
            scope_ref: Some("apr_01J8Z9V6R6A0M2N4P6Q8S0T2V0".to_owned()),
            state: DelegationState::Active,
            expires_at: None,
            created_at: crate::now(),
        };
        assert!(delegation.id.to_string().starts_with("dlg_"));
        let encoded = serde_json::to_value(&delegation).unwrap();
        assert_eq!(encoded["scope"], "approval");
        assert_eq!(encoded["state"], "active");
        let decoded: ApprovalDelegation = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded, delegation);
        assert_eq!(MemberRole::from_wire("owner"), Some(MemberRole::Owner));
        assert_eq!(
            MemberStatus::from_wire("invited"),
            Some(MemberStatus::Invited)
        );
        assert_eq!(
            DelegationScope::from_wire("rule"),
            Some(DelegationScope::Rule)
        );
        assert_eq!(
            DelegationState::from_wire("expired"),
            Some(DelegationState::Expired)
        );
    }

    #[test]
    fn context_pack_round_trips_and_uses_snake_case() {
        let pack = ContextPack {
            id: ContextPackId::new(),
            workspace_id: WorkspaceId::new(),
            task_id: None,
            name: Some("Research".to_owned()),
            sources: vec![
                ContextSource {
                    kind: ContextSourceKind::File,
                    uri: "notes.md".to_owned(),
                    label: Some("notes".to_owned()),
                },
                ContextSource {
                    kind: ContextSourceKind::Url,
                    uri: "https://example.com/article".to_owned(),
                    label: None,
                },
            ],
            state: ContextPackState::Active,
            created_at: crate::now(),
        };
        let encoded = serde_json::to_value(&pack).unwrap();
        assert_eq!(encoded["state"], "active");
        assert_eq!(encoded["sources"][0]["kind"], "file");
        assert_eq!(encoded["sources"][1]["kind"], "url");
        assert!(encoded["sources"][1].get("label").is_none());
        let decoded: ContextPack = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded, pack);
        assert_eq!(pack.sources[1].label(), "https://example.com/article");
    }

    #[test]
    fn feedback_round_trips_with_snake_case_wire_values() {
        let feedback = Feedback {
            id: FeedbackId::new(),
            workspace_id: WorkspaceId::new(),
            task_id: Some(TaskId::new()),
            run_id: Some(RunId::new()),
            kind: FeedbackKind::Correction,
            comment: Some("Use the staging bucket".to_owned()),
            created_by: "alice".to_owned(),
            created_at: crate::now(),
            state: FeedbackState::Linked,
            processed_at: None,
            metadata: serde_json::json!({"source": "web"}),
        };
        assert!(feedback.id.to_string().starts_with("fb_"));
        let encoded = serde_json::to_value(&feedback).unwrap();
        assert_eq!(encoded["kind"], "correction");
        assert_eq!(encoded["state"], "linked");
        assert_eq!(encoded["metadata"]["source"], "web");
        let decoded: Feedback = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded, feedback);

        for kind in [
            FeedbackKind::Up,
            FeedbackKind::Down,
            FeedbackKind::Correction,
            FeedbackKind::Remember,
            FeedbackKind::Forget,
        ] {
            assert_eq!(FeedbackKind::from_wire(kind.as_str()), Some(kind));
            assert_eq!(
                serde_json::to_string(&kind).unwrap(),
                format!("\"{}\"", kind.as_str())
            );
        }
        for state in [
            FeedbackState::New,
            FeedbackState::Linked,
            FeedbackState::Processed,
            FeedbackState::Dismissed,
        ] {
            assert_eq!(FeedbackState::from_wire(state.as_str()), Some(state));
            assert_eq!(
                serde_json::to_string(&state).unwrap(),
                format!("\"{}\"", state.as_str())
            );
        }
        assert_eq!(FeedbackKind::from_wire("maybe"), None);
        assert_eq!(FeedbackState::from_wire("done"), None);
    }

    #[test]
    fn subscription_round_trips_with_snake_case_wire_values() {
        let subscription = Subscription {
            id: SubscriptionId::new(),
            workspace_id: WorkspaceId::new(),
            kind: SubscriptionKind::EmailThread,
            target: "thread/CAM123".to_owned(),
            thread_id: Some(ThreadId::new()),
            label: Some("Release thread".to_owned()),
            state: SubscriptionState::Muted,
            created_by: "alice".to_owned(),
            created_at: crate::now(),
            updated_at: crate::now(),
            last_activity_at: None,
        };
        assert!(subscription.id.to_string().starts_with("sub_"));
        let encoded = serde_json::to_value(&subscription).unwrap();
        assert_eq!(encoded["kind"], "email_thread");
        assert_eq!(encoded["state"], "muted");
        assert!(encoded.get("last_activity_at").is_none());
        let decoded: Subscription = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded, subscription);

        for kind in [
            SubscriptionKind::Thread,
            SubscriptionKind::Pr,
            SubscriptionKind::EmailThread,
            SubscriptionKind::GroupTopic,
        ] {
            assert_eq!(SubscriptionKind::from_wire(kind.as_str()), Some(kind));
            assert_eq!(
                serde_json::to_string(&kind).unwrap(),
                format!("\"{}\"", kind.as_str())
            );
        }
        for state in [
            SubscriptionState::Active,
            SubscriptionState::Muted,
            SubscriptionState::Archived,
        ] {
            assert_eq!(SubscriptionState::from_wire(state.as_str()), Some(state));
            assert_eq!(
                serde_json::to_string(&state).unwrap(),
                format!("\"{}\"", state.as_str())
            );
        }
        assert_eq!(SubscriptionKind::from_wire("issue"), None);
        assert_eq!(SubscriptionState::from_wire("deleted"), None);
    }
}
