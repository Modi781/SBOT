//! Typed request/response payloads for the M1 method surface.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use sbot_domain::{
    Approval, ApprovalDecision, ApprovalDelegation, ApprovalMode, Artifact, AutonomyLevel,
    BotBinding, BotBindingId, BotMessageId, ChannelId, ChannelKind, ContextPack, ContextPackId,
    ContextSource, DelegationId, DelegationScope, EventEnvelope, Feedback, FeedbackId,
    FeedbackKind, FeedbackState, MemberRole, Memory, Notification, Project, ProjectId, ProjectItem,
    ProjectItemKind, ProjectPolicy, ProjectStatus, Receipt, ReasoningEffort, RiskLevel, Run,
    RunState, Skill, SkillId, SkillPermissions, SkillState, SkillStep, Subscription,
    SubscriptionId, SubscriptionKind, SubscriptionState, Task, TaskId, TaskState, Thread, ThreadId,
    Trigger,
    TriggerId, Watch, WatchAction, WatchCondition, WatchFeedback, WatchHit, WatchHitId, WatchId,
    Workspace, WorkspaceId, WorkspaceMember,
};

fn default_limit() -> usize {
    100
}

fn default_metadata() -> Value {
    Value::Object(Default::default())
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct WorkspaceListParams {}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceListResult {
    pub workspaces: Vec<sbot_domain::Workspace>,
}

/// Parameters for the local-only `workspace.purge` method.
///
/// `confirm_name` must exactly match the workspace name (case-sensitive). The
/// workspace id alone is too easy to copy from a log or another client.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspacePurgeParams {
    pub workspace_id: WorkspaceId,
    pub confirm_name: String,
}

/// Counts of rows removed by `workspace.purge`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspacePurgeReport {
    pub workspace_id: WorkspaceId,
    pub name: String,
    pub tasks: u64,
    pub runs: u64,
    pub approvals: u64,
    pub artifacts: u64,
    pub receipts: u64,
    pub memories: u64,
    pub context_packs: u64,
    pub channels: u64,
    pub devices: u64,
    pub events: u64,
    pub audit_entries: u64,
    /// Fresh replacement workspace when the purged one was the last.
    pub new_default_workspace: Option<WorkspaceId>,
}

/// Parameters for the local-only `workspace.export` method.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceExportParams {
    pub workspace_id: WorkspaceId,
    /// Destination file path. Its parent directory must already exist.
    pub path: String,
}

/// Channel metadata included in a workspace manifest.
///
/// Deliberately excludes `config`, which may contain webhook secrets, SMTP
/// passwords or API tokens.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceExportChannel {
    pub id: sbot_domain::ChannelId,
    pub kind: ChannelKind,
    pub enabled: bool,
    pub read_position: Option<String>,
    pub created_at: DateTime<Utc>,
}

/// Row counts for a workspace export manifest.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceExportCounts {
    pub tasks: u64,
    pub runs: u64,
    pub approvals: u64,
    pub artifacts: u64,
    pub receipts: u64,
    pub memories: u64,
    pub context_packs: u64,
    pub channels: u64,
    pub threads: u64,
    pub triggers: u64,
}

/// Portable JSON manifest written by `workspace.export`.
///
/// This is an inspection and partial-migration artifact, not a restorable
/// backup. It intentionally omits raw events, audit entries, channel
/// configuration/secrets and memory vectors. The authoritative whole-database
/// migration path remains `sbotd --backup-to` / `sbotd --restore-from`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceExportManifest {
    pub format_version: u32,
    pub exported_at: DateTime<Utc>,
    pub workspace: Workspace,
    /// The same value as `workspace.settings`, duplicated for convenience.
    pub settings: Value,
    pub channels: Vec<WorkspaceExportChannel>,
    pub tasks: Vec<Task>,
    pub runs: Vec<Run>,
    pub approvals: Vec<Approval>,
    pub artifacts: Vec<Artifact>,
    pub receipts: Vec<Receipt>,
    pub memories: Vec<Memory>,
    pub context_packs: Vec<ContextPack>,
    pub threads: Vec<Thread>,
    pub triggers: Vec<Trigger>,
    pub counts: WorkspaceExportCounts,
    pub migration_note: String,
}

/// Result of `workspace.export`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceExportResult {
    pub path: String,
    pub bytes: u64,
    pub generated_at: DateTime<Utc>,
    pub counts: WorkspaceExportCounts,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskCreateParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    pub title: String,
    pub input: String,
    #[serde(default)]
    pub device: Option<String>,
    #[serde(default)]
    pub autonomy: Option<AutonomyLevel>,
    #[serde(default)]
    pub risk_ceiling: Option<RiskLevel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_mode: Option<ApprovalMode>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
    /// Optional context pack to attach and inject into the run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_pack_id: Option<ContextPackId>,
    /// Attribute the task to an active project; its policy fills omitted
    /// autonomy and risk-ceiling values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<sbot_domain::ProjectId>,
    /// Per-task model override: a role name or a `provider/model` reference.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Required device capabilities for capability-based routing.
    #[serde(default)]
    pub required_capabilities: Vec<String>,
    /// Per-task memory mode: inherit/read_only/off/ephemeral.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_mode: Option<sbot_domain::MemorySessionMode>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskCreateResult {
    pub task: Task,
    pub run: Run,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskSendParams {
    pub task_id: sbot_domain::TaskId,
    pub message: String,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskIdParams {
    pub task_id: sbot_domain::TaskId,
}

/// `task.migrate` params. The target device must be online, in the task's
/// workspace, and must not carry a stale heartbeat timestamp.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskMigrateParams {
    pub task_id: sbot_domain::TaskId,
    pub device_id: sbot_domain::DeviceId,
}

/// `task.stop_all` params. `workspace_id: None` means the default workspace;
/// tasks in other workspaces are never stopped.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TaskStopAllParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StopAllFailure {
    pub task_id: sbot_domain::TaskId,
    pub error: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TaskStopAllResult {
    pub stopped: Vec<sbot_domain::TaskId>,
    pub failed: Vec<StopAllFailure>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskTraceParams {
    pub task_id: sbot_domain::TaskId,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct TaskTraceTotals {
    pub cost_micros: u64,
    pub tokens: u64,
    pub tool_calls: u64,
    pub approvals: u64,
    pub approval_wait_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskTraceStep {
    pub at: DateTime<Utc>,
    pub kind: String,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub risk: Option<RiskLevel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy_rule_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_id: Option<sbot_domain::ApprovalId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_micros: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskTraceRun {
    pub run_id: sbot_domain::RunId,
    pub state: RunState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub started_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    pub steps: Vec<TaskTraceStep>,
    pub totals: TaskTraceTotals,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskTraceResult {
    pub task_id: sbot_domain::TaskId,
    pub state: TaskState,
    pub why: String,
    pub runs: Vec<TaskTraceRun>,
    pub totals: TaskTraceTotals,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskListParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    #[serde(default)]
    pub state: Option<TaskState>,
    #[serde(default = "default_limit")]
    pub limit: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskListResult {
    pub tasks: Vec<Task>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskGetResult {
    pub task: Task,
    pub runs: Vec<Run>,
    pub artifacts: Vec<Artifact>,
    pub approvals: Vec<Approval>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt: Option<Receipt>,
    pub events: Vec<EventEnvelope>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BotCreateParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    pub name: String,
    #[serde(default)]
    pub instructions: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Empty string follows the router model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_model: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BotCreateResult {
    pub bot: sbot_domain::Bot,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BotListParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BotListResult {
    pub bots: Vec<sbot_domain::Bot>,
    /// Conversation rail rows with previews and unread counts.
    #[serde(default)]
    pub conversations: Vec<sbot_domain::BotConversationSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BotIdParams {
    pub bot_id: sbot_domain::BotId,
    /// Optional transcript filter for a bot that owns multiple threads.
    #[serde(default)]
    pub thread_id: Option<ThreadId>,
    /// Return messages older than this id. Absent loads the newest page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<BotMessageId>,
    /// Page size, clamped by the daemon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BotUpdateParams {
    pub bot_id: sbot_domain::BotId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    /// Empty string clears the override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Empty string or `router` follows the router model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_model: Option<String>,
    /// Empty string or `default` clears the effort override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_mode: Option<ApprovalMode>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BotUpdateResult {
    pub bot: sbot_domain::Bot,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BotMarkReadParams {
    pub bot_id: sbot_domain::BotId,
    /// Mark through this message. Absent marks the whole transcript read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<BotMessageId>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BotMarkReadResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_read_message_id: Option<BotMessageId>,
    pub unread: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BotSetDefaultParams {
    pub bot_id: sbot_domain::BotId,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BotBindParams {
    pub bot_id: sbot_domain::BotId,
    #[serde(default)]
    pub channel_id: Option<ChannelId>,
    #[serde(default)]
    pub thread_id: Option<ThreadId>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BotBindResult {
    pub binding: BotBinding,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BotUnbindParams {
    pub binding_id: BotBindingId,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BotBindingsParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    #[serde(default)]
    pub bot_id: Option<sbot_domain::BotId>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BotBindingsResult {
    pub bindings: Vec<BotBinding>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BotDeleteParams {
    pub bot_id: sbot_domain::BotId,
    /// Destructive operations require an explicit confirmation.
    #[serde(default)]
    pub confirm: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BotDeleteResult {
    pub bot_id: sbot_domain::BotId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub promoted_default: Option<sbot_domain::BotId>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BotThreadsParams {
    pub bot_id: sbot_domain::BotId,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BotThreadsResult {
    pub threads: Vec<sbot_domain::BotThreadSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskSubscribeParams {
    pub task_id: TaskId,
    pub thread_id: ThreadId,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskSubscribeResult {
    pub task_id: TaskId,
    pub thread_id: ThreadId,
    pub inserted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskUnsubscribeResult {
    pub task_id: TaskId,
    pub thread_id: ThreadId,
    pub removed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThreadSubscribersParams {
    pub thread_id: ThreadId,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThreadSubscriberView {
    pub task_id: TaskId,
    pub kind: String,
    pub state: TaskState,
    pub title: String,
    #[serde(default)]
    pub bot_id: Option<sbot_domain::BotId>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThreadSubscribersResult {
    pub subscribers: Vec<ThreadSubscriberView>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BotGetResult {
    pub bot: sbot_domain::Bot,
    pub messages: Vec<sbot_domain::BotMessage>,
    pub tasks: Vec<Task>,
    pub thinking: bool,
    /// Whether older messages can still be paged in.
    #[serde(default)]
    pub has_more: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_read_message_id: Option<BotMessageId>,
    #[serde(default)]
    pub unread: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BotMessageParams {
    pub bot_id: sbot_domain::BotId,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BotMessageResult {
    pub message: sbot_domain::BotMessage,
}

/// Output format for `task.export`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskExportFormat {
    #[default]
    Markdown,
    Json,
}

impl TaskExportFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Markdown => "markdown",
            Self::Json => "json",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskExportParams {
    pub task_id: sbot_domain::TaskId,
    /// Destination file path. Its parent directory must already exist.
    pub path: String,
    #[serde(default)]
    pub format: TaskExportFormat,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskExportResult {
    pub path: String,
    pub bytes: u64,
    pub format: TaskExportFormat,
    pub generated_at: DateTime<Utc>,
}

/// Parameters for the local-only `task.purge` method.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskPurgeParams {
    pub task_id: sbot_domain::TaskId,
    /// Destructive operations require an explicit confirmation.
    #[serde(default)]
    pub confirm: bool,
}

/// Counts of rows and events removed by `task.purge`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskPurgeReport {
    pub task_id: sbot_domain::TaskId,
    pub runs: u64,
    pub approvals: u64,
    pub artifacts: u64,
    pub receipts: u64,
    pub events: u64,
    pub notifications: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalListParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    #[serde(default)]
    pub state: Option<sbot_domain::ApprovalState>,
    #[serde(default = "default_limit")]
    pub limit: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalListResult {
    pub approvals: Vec<Approval>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalRespondParams {
    pub approval_id: sbot_domain::ApprovalId,
    pub decision: ApprovalDecision,
    #[serde(default)]
    pub decided_by: Option<String>,
    #[serde(default)]
    pub second_code: Option<String>,
    /// Optional approval delegation authorizing this decision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegation_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalRespondResult {
    pub approval: Approval,
    pub task: Task,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalSecondCodeParams {
    pub approval_id: sbot_domain::ApprovalId,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalSecondCodeResult {
    pub code: String,
    pub expires_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalBatchRespondParams {
    pub approvals: Vec<ApprovalRespondParams>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalBatchRespondResult {
    pub results: Vec<ApprovalRespondResult>,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemberListParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemberListResult {
    pub members: Vec<WorkspaceMember>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemberInviteParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    pub user_id: String,
    pub role: MemberRole,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemberInviteResult {
    pub member: WorkspaceMember,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemberRevokeParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    pub user_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemberRevokeResult {
    pub member: WorkspaceMember,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DelegationListParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    #[serde(default)]
    pub include_inactive: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DelegationListResult {
    pub delegations: Vec<ApprovalDelegation>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DelegationCreateParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    pub from_user: String,
    pub to_user: String,
    pub scope: DelegationScope,
    #[serde(default)]
    pub scope_ref: Option<String>,
    #[serde(default)]
    pub expires_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DelegationCreateResult {
    pub delegation: ApprovalDelegation,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DelegationRevokeParams {
    pub delegation_id: DelegationId,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DelegationRevokeResult {
    pub delegation: ApprovalDelegation,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReceiptGetParams {
    pub task_id: sbot_domain::TaskId,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReceiptGetResult {
    pub receipt: Option<Receipt>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReceiptUndoParams {
    pub task_id: sbot_domain::TaskId,
    #[serde(default)]
    pub action_index: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReceiptUndoResult {
    pub receipt: Receipt,
    pub undone: usize,
    pub failures: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotificationListParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    #[serde(default)]
    pub include_dismissed: bool,
    #[serde(default = "default_limit")]
    pub limit: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotificationListResult {
    pub notifications: Vec<Notification>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotificationAckParams {
    pub notification_id: sbot_domain::NotificationId,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotificationSnoozeParams {
    pub notification_id: sbot_domain::NotificationId,
    pub until: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InboxSummaryParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InboxGroup {
    pub category: sbot_domain::NotificationCategory,
    pub count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InboxSummaryResult {
    pub groups: Vec<InboxGroup>,
    pub interruptions_today: usize,
    pub interruption_budget: usize,
    pub do_not_disturb: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BriefParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BriefResult {
    pub generated_at: DateTime<Utc>,
    pub completed: usize,
    pub pending_decisions: usize,
    pub anomalies: usize,
    pub cost_micros: u64,
    pub summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DeviceListParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
}

/// Device quota counters exposed by `device.list`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeviceUsage {
    pub device_id: sbot_domain::DeviceId,
    /// Tasks currently occupying an execution slot on the device.
    pub active_tasks: u64,
    /// Tasks created for the device since the current UTC day started.
    pub tasks_created_today: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceListResult {
    pub devices: Vec<sbot_domain::Device>,
    #[serde(default)]
    pub paired_clients: Vec<PairedClient>,
    /// Per-device quota counters for the same workspace.
    #[serde(default)]
    pub usage: Vec<DeviceUsage>,
}

fn default_device_max_concurrent_tasks() -> u32 {
    sbot_domain::DEVICE_DEFAULT_MAX_CONCURRENT_TASKS
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceRegisterParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    pub name: String,
    pub platform: String,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_key: Option<String>,
    /// Maximum concurrent tasks; defaults to 1 for older clients.
    #[serde(default = "default_device_max_concurrent_tasks")]
    pub max_concurrent_tasks: u32,
    /// Maximum tasks created per UTC day; `0` means unlimited.
    #[serde(default)]
    pub max_daily_tasks: u32,
}

/// `device.quotas.set`: replace a device's execution quotas.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceQuotasSetParams {
    pub device_id: sbot_domain::DeviceId,
    pub max_concurrent_tasks: u32,
    pub max_daily_tasks: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceHeartbeatParams {
    pub device_id: sbot_domain::DeviceId,
    #[serde(default)]
    pub capabilities: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceResult {
    pub device: sbot_domain::Device,
    /// Tasks resumed by this heartbeat (empty on ordinary heartbeats).
    #[serde(default)]
    pub resumed_tasks: Vec<sbot_domain::TaskId>,
}

/// `device.enroll_ticket`: one-time ticket authorizing one executor enrollment.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DeviceEnrollTicketParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    /// Restrict the ticket to one device id; `None` lets the executor choose.
    #[serde(default)]
    pub device_id: Option<sbot_domain::DeviceId>,
    /// Lifetime in seconds; defaults to 15 minutes, clamped to 1..=60 minutes.
    #[serde(default)]
    pub ttl_secs: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceEnrollTicketResult {
    pub token: String,
    pub workspace_id: WorkspaceId,
    pub device_id: Option<sbot_domain::DeviceId>,
    pub expires_at: DateTime<Utc>,
    /// CA certificate PEM the executor must pin (`--ca-cert`).
    pub ca_pem: String,
    /// SHA-256 fingerprint of `ca_pem` for out-of-band verification.
    pub ca_fingerprint: String,
}

/// One connected executor session.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecutorSessionView {
    pub device_id: sbot_domain::DeviceId,
    pub workspace_id: WorkspaceId,
    pub session_id: String,
    pub connected_at: DateTime<Utc>,
    pub capabilities: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DeviceExecutorsResult {
    pub sessions: Vec<ExecutorSessionView>,
    /// Whether this Core has an executor listener configured.
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmailDraftCreateParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    pub to: String,
    pub subject: String,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_reply_to: Option<String>,
    #[serde(default)]
    pub references: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct EmailDraftListParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    #[serde(default)]
    pub state: Option<sbot_domain::EmailDraftState>,
    #[serde(default = "default_limit")]
    pub limit: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmailDraftIdParams {
    pub draft_id: sbot_domain::EmailDraftId,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct EmailDraftApproveParams {
    pub draft_id: sbot_domain::EmailDraftId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_by: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmailDraftRejectParams {
    pub draft_id: sbot_domain::EmailDraftId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmailDraftCancelParams {
    pub draft_id: sbot_domain::EmailDraftId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmailDraftResult {
    pub draft: sbot_domain::EmailDraft,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmailDraftListResult {
    pub drafts: Vec<sbot_domain::EmailDraft>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FeedbackCreateParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<sbot_domain::TaskId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<sbot_domain::RunId>,
    pub kind: FeedbackKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    #[serde(default = "default_metadata")]
    pub metadata: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FeedbackListParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<sbot_domain::TaskId>,
    #[serde(default = "default_limit")]
    pub limit: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FeedbackUpdateParams {
    pub feedback_id: FeedbackId,
    pub state: FeedbackState,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FeedbackProcessParams {
    pub feedback_id: FeedbackId,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FeedbackResult {
    pub feedback: Feedback,
}

/// Result of `feedback.process`: the updated feedback and, when the kind is
/// actionable, the candidate memory created for review.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FeedbackProcessResult {
    pub feedback: Feedback,
    pub candidate: Option<sbot_domain::Memory>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FeedbackListResult {
    pub feedback: Vec<Feedback>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubscriptionCreateParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    pub kind: SubscriptionKind,
    pub target: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubscriptionListParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<SubscriptionState>,
    #[serde(default = "default_limit")]
    pub limit: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubscriptionUpdateParams {
    pub subscription_id: SubscriptionId,
    pub state: SubscriptionState,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubscriptionDeleteParams {
    pub subscription_id: SubscriptionId,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubscriptionResult {
    pub subscription: Subscription,
}

/// One subscription row plus its read-time direct-pass computation.
///
/// `direct_pass` is never stored: the engine owns the thread-to-task binding
/// and the server asks it for the active task on every list request.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubscriptionView {
    #[serde(flatten)]
    pub subscription: Subscription,
    pub direct_pass: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<TaskId>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubscriptionListResult {
    pub subscriptions: Vec<SubscriptionView>,
}

/// Parameters for `threads.get`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThreadGetParams {
    pub thread_id: ThreadId,
}

/// Channel identity rendered next to a thread header.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThreadChannelView {
    pub id: ChannelId,
    pub kind: ChannelKind,
}

/// One inbound trigger as shown in a thread timeline.
///
/// `text` is clipped by the server (500 characters). `clipped` tells the UI
/// that the stored text was longer, so it can label the excerpt instead of
/// implying the message ended there. Trigger text is untrusted input: clients
/// must render it as text, never as markup.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThreadTriggerView {
    pub id: TriggerId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<String>,
    pub received_at: DateTime<Utc>,
    pub text: String,
    pub clipped: bool,
}

/// Task projection used by the thread detail table.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThreadTaskView {
    pub id: TaskId,
    pub title: String,
    pub state: TaskState,
    pub created_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<DateTime<Utc>>,
}

/// Project reference shown when at least one thread task is attributed.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThreadProjectView {
    pub id: ProjectId,
    pub name: String,
}

/// Result of `threads.get`: one read-only thread aggregate.
///
/// `triggers` holds the last 50 received triggers in ascending receive order;
/// `tasks` holds up to 100 workspace tasks attached to the thread, newest
/// first. `direct_pass_task` is computed from the engine's live thread binding
/// and is never stored. `subscriptions` contains only rows bound to this
/// thread (all states, most recently active first).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThreadGetResult {
    pub thread: Thread,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<ThreadChannelView>,
    pub triggers: Vec<ThreadTriggerView>,
    pub tasks: Vec<ThreadTaskView>,
    pub subscriptions: Vec<Subscription>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direct_pass_task: Option<TaskId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<ThreadProjectView>,
    pub generated_at: DateTime<Utc>,
}

/// Create one watch rule. The server fills creator and timestamps.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WatchCreateParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    pub name: String,
    pub condition: WatchCondition,
    pub action: WatchAction,
    #[serde(default)]
    pub cooldown_secs: u64,
    /// Maximum actionable hits per rolling hour; 0 (default) is unlimited.
    #[serde(default)]
    pub max_hits_per_hour: u32,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WatchListParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    #[serde(default)]
    pub enabled_only: bool,
    #[serde(default = "default_limit")]
    pub limit: usize,
}

/// Replace selected watch fields. Absent fields keep their current value.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WatchUpdateParams {
    pub watch_id: WatchId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<WatchCondition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<WatchAction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cooldown_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_hits_per_hour: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WatchDeleteParams {
    pub watch_id: WatchId,
}

/// Evaluate one watch against synthetic text without any side effects.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WatchTestParams {
    pub watch_id: WatchId,
    pub text: String,
    /// Omit to skip the channel filter (keyword/actor-only test).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_kind: Option<ChannelKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchTestResult {
    pub matched: bool,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WatchHitsParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watch_id: Option<WatchId>,
    #[serde(default = "default_limit")]
    pub limit: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WatchResult {
    pub watch: Watch,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WatchListResult {
    pub watches: Vec<Watch>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WatchHitsResult {
    pub hits: Vec<sbot_domain::WatchHit>,
}

/// Attach an operator verdict to one recorded watch hit (local-only).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchHitFeedbackParams {
    pub hit_id: WatchHitId,
    pub feedback: WatchFeedback,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WatchHitFeedbackResult {
    pub hit: WatchHit,
}

/// Create a project. The server fills the creator and timestamps.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectCreateParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<String>,
    #[serde(default)]
    pub policy: ProjectPolicy,
    #[serde(default)]
    pub members: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectListParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<ProjectStatus>,
    #[serde(default = "default_limit")]
    pub limit: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectIdParams {
    pub project_id: ProjectId,
}

/// Replace selected project fields. Absent fields keep their current value;
/// an empty `goal` string clears the goal.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectUpdateParams {
    pub project_id: ProjectId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy: Option<ProjectPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub members: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectTasksParams {
    pub project_id: ProjectId,
    #[serde(default = "default_limit")]
    pub limit: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectItemsParams {
    pub project_id: ProjectId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<ProjectItemKind>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectResult {
    pub project: Project,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectListResult {
    pub projects: Vec<Project>,
}

/// Project detail: the aggregate plus its attribution rows.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectGetResult {
    pub project: Project,
    pub items: Vec<ProjectItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectTasksResult {
    pub tasks: Vec<Task>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectItemsResult {
    pub items: Vec<ProjectItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectOverviewParams {
    pub project_id: ProjectId,
}

/// Attributed item ids grouped by [`ProjectItemKind`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectItemIds {
    #[serde(default)]
    pub task: Vec<String>,
    #[serde(default)]
    pub thread: Vec<String>,
    #[serde(default)]
    pub artifact: Vec<String>,
    #[serde(default)]
    pub context_pack: Vec<String>,
    #[serde(default)]
    pub decision: Vec<String>,
}

impl ProjectItemIds {
    pub fn push(&mut self, kind: ProjectItemKind, item_id: String) {
        match kind {
            ProjectItemKind::Task => self.task.push(item_id),
            ProjectItemKind::Thread => self.thread.push(item_id),
            ProjectItemKind::Artifact => self.artifact.push(item_id),
            ProjectItemKind::ContextPack => self.context_pack.push(item_id),
            ProjectItemKind::Decision => self.decision.push(item_id),
        }
    }
}

/// Aggregate sizes returned with a project overview.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectOverviewCounts {
    pub tasks: usize,
    pub items: usize,
    pub memories: usize,
}

/// One project overview.
///
/// `project` already carries policy, members and status; the top-level copies
/// keep the overview self-describing for clients that render sections without
/// reading the aggregate first. Tasks are bounded by the server (200), items
/// and memories have their own defensive caps.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectOverviewResult {
    pub project: Project,
    pub policy: ProjectPolicy,
    pub members: Vec<String>,
    pub status: ProjectStatus,
    pub tasks: Vec<Task>,
    pub items: Vec<ProjectItem>,
    pub items_by_kind: ProjectItemIds,
    pub memories: Vec<Memory>,
    pub counts: ProjectOverviewCounts,
    pub generated_at: DateTime<Utc>,
}

/// `skills.extract` params. The task must be `Done` and have tool events.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillExtractParams {
    pub task_id: TaskId,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillListParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<SkillState>,
    #[serde(default = "default_limit")]
    pub limit: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillIdParams {
    pub skill_id: SkillId,
}

/// Replace selected fields of a draft skill.
///
/// Only drafts are editable. Absent fields keep their current value; an empty
/// `description` clears it. `steps` and `permissions` are replaced wholesale
/// when supplied. Activating never auto-approves a sensitive step.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillUpdateParams {
    pub skill_id: SkillId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steps: Option<Vec<SkillStep>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permissions: Option<SkillPermissions>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillResult {
    pub skill: Skill,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillListResult {
    pub skills: Vec<Skill>,
}

/// `skills.reuse` params.
///
/// Prompt-guided reuse: the selected skill's tool names and summaries are
/// rendered into an ordinary task goal. `project_id` is explicit only; the
/// skill's own project is never inherited implicitly. `device` binds the new
/// task to a device like `task.create`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillReuseParams {
    pub skill_id: SkillId,
    pub input: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<sbot_domain::ProjectId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<sbot_domain::DeviceId>,
}

/// `skills.reuse` result: the guided task and its first run.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillReuseResult {
    pub task: Task,
    pub run: Run,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairedClient {
    pub sid: String,
    pub name: String,
    pub platform: String,
    pub created_at: DateTime<Utc>,
    pub last_seen_at: Option<DateTime<Utc>>,
    pub revoked: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceRevokeParams {
    pub device_id: sbot_domain::DeviceId,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MemoryListParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    #[serde(default)]
    pub state: Option<sbot_domain::MemoryState>,
    #[serde(default = "default_limit")]
    pub limit: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryListResult {
    pub memories: Vec<sbot_domain::Memory>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemorySearchParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    pub query: String,
    #[serde(default = "default_limit")]
    pub limit: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemorySearchResult {
    pub memories: Vec<sbot_domain::Memory>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MemoryEpisodesParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub thread_id: Option<sbot_domain::ThreadId>,
    #[serde(default)]
    pub task_id: Option<sbot_domain::TaskId>,
    #[serde(default)]
    pub limit: Option<usize>,
    /// Chained-recall traversal depth; ignored for plain searches.
    #[serde(default)]
    pub depth: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryEpisodesResult {
    /// Search hits, or the chain's primary episode when `task_id` is set.
    pub episodes: Vec<Value>,
    #[serde(default)]
    pub runs: Vec<sbot_domain::Run>,
    #[serde(default)]
    pub related: Vec<Value>,
    /// Chain reference-graph nodes (empty for searches).
    #[serde(default)]
    pub nodes: Vec<Value>,
    /// Chain reference-graph edges (empty for searches).
    #[serde(default)]
    pub edges: Vec<Value>,
    /// Whether a depth or node cap cut the chain traversal short.
    #[serde(default)]
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryCreateParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    pub title: String,
    pub content: String,
    #[serde(default)]
    pub tier: Option<sbot_domain::MemoryTier>,
    #[serde(default)]
    pub kind: Option<sbot_domain::MemoryKind>,
    #[serde(default)]
    pub scope: Option<sbot_domain::MemoryScope>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub source_ref: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryCreateResult {
    pub memory: sbot_domain::Memory,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryUpdateParams {
    pub memory_id: sbot_domain::MemoryId,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default)]
    pub state: Option<sbot_domain::MemoryState>,
    #[serde(default)]
    pub pinned: Option<bool>,
    #[serde(default)]
    pub confidence: Option<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryUpdateResult {
    pub memory: sbot_domain::Memory,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryDeleteParams {
    pub memory_id: sbot_domain::MemoryId,
    #[serde(default)]
    pub hard: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryDeleteResult {
    pub deleted: bool,
}

/// One immutable memory snapshot as exposed on the wire.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryVersion {
    pub id: String,
    pub version: i64,
    pub title: String,
    pub content: String,
    pub tier: sbot_domain::MemoryTier,
    pub kind: sbot_domain::MemoryKind,
    pub state: sbot_domain::MemoryState,
    pub confidence: f32,
    pub pinned: bool,
    #[serde(default)]
    pub source_ref: Option<String>,
    pub edited_by: String,
    #[serde(default)]
    pub reason: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryVersionsParams {
    pub memory_id: sbot_domain::MemoryId,
    #[serde(default = "default_limit")]
    pub limit: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryVersionsResult {
    pub versions: Vec<MemoryVersion>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryConflictsParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    pub memory_id: sbot_domain::MemoryId,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryConflictsResult {
    pub conflicts: Vec<sbot_domain::MemoryConflict>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryPromoteParams {
    pub memory_id: sbot_domain::MemoryId,
    /// Actor recorded in the version history; defaults to the local user.
    #[serde(default)]
    pub actor: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryPromoteResult {
    pub memory: sbot_domain::Memory,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryRollbackParams {
    pub memory_id: sbot_domain::MemoryId,
    pub version: i64,
    /// Actor recorded in the new version; defaults to the local user.
    #[serde(default)]
    pub actor: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryRollbackResult {
    pub memory: sbot_domain::Memory,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryReviewParams {
    pub memory_id: sbot_domain::MemoryId,
    /// `true` approves the candidate, `false` rejects it.
    pub approve: bool,
    /// Actor recorded in the version history; defaults to the local user.
    #[serde(default)]
    pub actor: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryReviewResult {
    pub memory: sbot_domain::Memory,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryExportParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    /// Destination path for the `.sbotmem` archive.
    pub path: String,
    #[serde(default = "default_true")]
    pub include_archived: bool,
    #[serde(default)]
    pub include_secret: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryExportResult {
    pub path: String,
    pub memories: usize,
    pub skipped_secret: usize,
    pub manifest: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryImportParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    /// Source path of the `.sbotmem` archive.
    pub path: String,
    /// `dry_run` (default), `merge`, or `replace_scope`.
    #[serde(default)]
    pub mode: String,
    #[serde(default)]
    pub include_secret: bool,
    #[serde(default)]
    pub promote_imported: bool,
    /// Must equal the target workspace id for `replace_scope`.
    #[serde(default)]
    pub confirm: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryImportResult {
    pub mode: String,
    pub read: usize,
    pub inserted: usize,
    pub duplicates: usize,
    pub quarantined: usize,
    pub replaced: usize,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextPackCreateParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub sources: Vec<ContextSource>,
    /// Optional task to attach immediately; the task must be in the workspace.
    #[serde(default)]
    pub task_id: Option<sbot_domain::TaskId>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextPackListParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextPackGetParams {
    /// Scope hint; paired tokens are bound to their workspace regardless.
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    pub context_pack_id: ContextPackId,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextPackUpdateParams {
    /// Scope hint; paired tokens are bound to their workspace regardless.
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    pub context_pack_id: ContextPackId,
    pub sources: Vec<ContextSource>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextPackDeleteParams {
    /// Scope hint; paired tokens are bound to their workspace regardless.
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    pub context_pack_id: ContextPackId,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextPackCreateResult {
    pub context_pack: ContextPack,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextPackListResult {
    pub context_packs: Vec<ContextPack>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextPackGetResult {
    pub context_pack: ContextPack,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextPackUpdateResult {
    pub context_pack: ContextPack,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextPackDeleteResult {
    pub deleted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PolicyGetParams {}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PolicyRuleView {
    pub id: String,
    pub effect: String,
    pub risk: RiskLevel,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default)]
    pub approvers: Vec<String>,
    pub hits: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PolicyGetResult {
    pub version: u64,
    pub policy: Value,
    #[serde(default)]
    pub rules: Vec<PolicyRuleView>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PolicyPreviewParams {
    pub tool: String,
    #[serde(default)]
    pub arguments: Value,
    pub risk: RiskLevel,
    pub autonomy: AutonomyLevel,
    #[serde(default)]
    pub workspace_risk_ceiling: Option<RiskLevel>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PolicyPreviewResult {
    pub decision: String,
    pub rule_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ttl_secs: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CostSummaryParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CostSummaryResult {
    /// Summary total: the larger of receipt-action cost and run-report cost for
    /// the most recent 500 tasks. Dimension rows are receipt-action based.
    pub total_micros: u64,
    pub tasks: usize,
    pub by_tool: Vec<CostBucket>,
    pub by_model: Vec<CostBucket>,
    /// Top tasks by receipt-action cost.
    #[serde(default)]
    pub by_task: Vec<CostBucket>,
    /// Every visible workspace, by receipt-action cost.
    #[serde(default)]
    pub by_workspace: Vec<CostBucket>,
    /// UTC days for the last 30 days, oldest first; days without actions are
    /// present with zero cost.
    #[serde(default)]
    pub by_day: Vec<CostDay>,
    /// Budget settings plus today/month usage for this workspace.
    #[serde(default)]
    pub budget: CostBudgetStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CostBucket {
    pub name: String,
    pub micros: u64,
    pub calls: u64,
}

/// One UTC day of cost. `date` is `YYYY-MM-DD`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CostDay {
    pub date: String,
    pub micros: u64,
    pub calls: u64,
}

/// Default alert threshold when a budget is stored without one.
pub const DEFAULT_COST_ALERT_PERCENT: u8 = 80;

fn default_cost_alert_percent() -> u8 {
    DEFAULT_COST_ALERT_PERCENT
}

/// Workspace budget stored under the `budget` key of workspace settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CostBudgetSettings {
    #[serde(default)]
    pub daily_micros: Option<u64>,
    #[serde(default)]
    pub monthly_micros: Option<u64>,
    /// Percentage of a configured budget that triggers the dashboard alert.
    #[serde(default = "default_cost_alert_percent")]
    pub alert_at_percent: u8,
}

impl Default for CostBudgetSettings {
    fn default() -> Self {
        Self {
            daily_micros: None,
            monthly_micros: None,
            alert_at_percent: DEFAULT_COST_ALERT_PERCENT,
        }
    }
}

/// Budget settings with the current UTC day/month usage and alert state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CostBudgetStatus {
    #[serde(default)]
    pub daily_micros: Option<u64>,
    #[serde(default)]
    pub monthly_micros: Option<u64>,
    #[serde(default)]
    pub alert_at_percent: u8,
    #[serde(default)]
    pub today_micros: u64,
    #[serde(default)]
    pub month_micros: u64,
    /// `None` when the corresponding budget is not configured.
    #[serde(default)]
    pub today_percent: Option<f64>,
    #[serde(default)]
    pub month_percent: Option<f64>,
    /// True when a configured budget reached its alert threshold.
    #[serde(default)]
    pub alert: bool,
}

impl Default for CostBudgetStatus {
    fn default() -> Self {
        Self {
            daily_micros: None,
            monthly_micros: None,
            alert_at_percent: DEFAULT_COST_ALERT_PERCENT,
            today_micros: 0,
            month_micros: 0,
            today_percent: None,
            month_percent: None,
            alert: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CostBudgetGetParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CostBudgetGetResult {
    pub budget: CostBudgetSettings,
    pub status: CostBudgetStatus,
}

/// Local-only budget replacement. Omitted budget fields clear that limit;
/// `alert_at_percent` defaults to 80 when omitted.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CostBudgetSetParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    #[serde(default)]
    pub daily_micros: Option<u64>,
    #[serde(default)]
    pub monthly_micros: Option<u64>,
    #[serde(default)]
    pub alert_at_percent: Option<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CostExportFormat {
    #[default]
    Csv,
    Json,
}

/// Local-only cost export. The destination's parent directory must exist.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CostExportParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    pub path: String,
    #[serde(default)]
    pub format: CostExportFormat,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CostExportResult {
    pub path: String,
    pub bytes: u64,
    pub format: CostExportFormat,
    pub generated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SettingsGetParams {}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SettingsGetResult {
    pub settings: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SettingsUpdateParams {
    pub settings: Value,
}

/// One row of the first-run onboarding checklist.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OnboardingStep {
    /// Stable step id: `workspace`, `model`, `channel`, `remote` or `complete`.
    pub id: String,
    pub title: String,
    /// `done`, `pending` or `optional`.
    pub status: String,
    pub detail: String,
    /// Actionable next step; empty when nothing is required.
    pub action: String,
    /// Whether the step relies on a fallback (offline mock, local-only, no domain).
    pub degraded: bool,
}

/// First-run onboarding state plus the live checklist.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OnboardingStatus {
    pub completed: bool,
    pub started_at: Option<DateTime<Utc>>,
    pub completed_at: Option<DateTime<Utc>>,
    /// Seconds since `started_at`, including after completion.
    pub elapsed_secs: Option<u64>,
    pub steps: Vec<OnboardingStep>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct OnboardingStatusParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct OnboardingStartParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct OnboardingCompleteParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OnboardingStatusResult {
    pub status: OnboardingStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncSinceParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    pub last_seq: u64,
    #[serde(default = "default_limit")]
    pub limit: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncSinceResult {
    pub events: Vec<EventEnvelope>,
    pub latest_seq: u64,
    pub has_more: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SyncStatusResult {
    pub latest_seq: u64,
    pub event_count: u64,
    pub workspace_id: Option<WorkspaceId>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PairingCreateParams {
    #[serde(default)]
    pub endpoint: Option<String>,
    #[serde(default)]
    pub connection_mode: Option<String>,
    /// Workspace the capability token is bound to; defaults to the daemon's
    /// default workspace.
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    /// Highest risk the token may authorize; defaults to `R2`.
    #[serde(default)]
    pub max_risk: Option<RiskLevel>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairingCreateResult {
    pub sid: String,
    pub code: String,
    pub endpoint: String,
    pub protocol_version: u32,
    pub expires_at: DateTime<Utc>,
    pub workspace_id: WorkspaceId,
    pub max_risk: RiskLevel,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairingClaimParams {
    pub sid: String,
    pub code: String,
    #[serde(default)]
    pub device_name: Option<String>,
    #[serde(default)]
    pub platform: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairingClaimResult {
    pub token: String,
    pub workspace_id: WorkspaceId,
    pub max_risk: RiskLevel,
    pub expires_at: DateTime<Utc>,
    pub capabilities: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairingStatusParams {
    pub sid: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairingStatusResult {
    pub sid: String,
    pub claimed: bool,
    pub expires_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairingRevokeParams {
    pub sid: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WatchdogStatusResult {
    pub running: bool,
    pub last_tick_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub active_runs: usize,
    pub alerts: Vec<Value>,
    /// Serialized `WatchdogConfigView` (rule and grace thresholds).
    #[serde(default)]
    pub config: Value,
    /// External `sbot-watchdogd` lease, when one is active.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external: Option<Value>,
}

/// `watchdog.tick`: run one control-loop pass on behalf of an external
/// `sbot-watchdogd`. Metadata identifies the process holding the lease.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WatchdogTickParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    #[serde(default)]
    pub pid: Option<u32>,
    #[serde(default)]
    pub hostname: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
}

/// `watchdog.ask`: talk to the workspace's hidden Watchdog bot.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WatchdogAskParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    pub message: String,
}

/// `watchdog.rules.propose`: validate a partial rule update without applying.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WatchdogRulesProposeParams {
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
    /// Replaces the whole long-task allowlist.
    #[serde(default)]
    pub long_task_tools: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WatchdogRulesProposalResult {
    pub proposal_id: String,
    pub expires_at: DateTime<Utc>,
    pub current: Value,
    pub proposed: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WatchdogRulesApplyParams {
    pub proposal_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WatchdogRulesApplyResult {
    pub config: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WatchdogAskResult {
    pub bot_id: sbot_domain::BotId,
    pub message: sbot_domain::BotMessage,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WatchdogDiagnoseParams {
    pub task_id: sbot_domain::TaskId,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WatchdogDiagnoseResult {
    pub task_id: sbot_domain::TaskId,
    pub state: TaskState,
    /// `rules` for the deterministic summary, `model` for a model rewrite.
    pub generated_by: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub summary: String,
    pub facts: Vec<String>,
    pub suggested_actions: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerHealthResult {
    pub ok: bool,
    pub version: String,
    pub protocol_version: u32,
    pub uptime_secs: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerInfoResult {
    pub version: String,
    pub protocol_version: u32,
    pub workspace_id: Option<WorkspaceId>,
    pub model: Option<String>,
    pub tls: bool,
    pub tunnel: Option<String>,
    /// Selected tunnel mode: `"off"`, `"quick"` or `"named"`.
    #[serde(default)]
    pub tunnel_mode: Option<String>,
    /// Whether the selected tunnel mode is demo-only (Quick Tunnel).
    #[serde(default)]
    pub tunnel_demo_only: bool,
}

/// Parameters for the read-only `health.status` method.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthStatusParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
}

/// Immutable listener/process facts in a health snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthServerView {
    pub uptime_secs: u64,
    pub version: String,
    pub tls: bool,
    /// Selected tunnel mode: `"off"`, `"quick"` or `"named"`.
    pub tunnel_mode: Option<String>,
    pub tunnel_demo_only: bool,
    pub model_name: Option<String>,
}

/// One channel entry. Channel configuration (and therefore secrets) is never
/// serialized; only the id, kind, display name and enabled state are exposed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthChannelView {
    pub id: sbot_domain::ChannelId,
    pub kind: String,
    pub name: Option<String>,
    pub enabled: bool,
    pub status: String,
}

/// One device entry used by the health center short list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthDeviceView {
    pub id: sbot_domain::DeviceId,
    pub name: String,
    pub status: String,
    pub last_seen_at: Option<DateTime<Utc>>,
    pub capabilities: Vec<String>,
}

/// Device counts plus a bounded short list.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthDeviceSummary {
    pub total: usize,
    pub online: usize,
    pub offline: usize,
    pub stale: usize,
    pub revoked: usize,
    pub devices: Vec<HealthDeviceView>,
}

/// Watchdog liveness and alert count (alert bodies stay on `watchdog.status`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthWatchdogView {
    pub running: bool,
    pub last_tick_at: Option<DateTime<Utc>>,
    pub active_runs: usize,
    pub alerts: usize,
}

/// One fixed latency histogram bucket in a health snapshot.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthLatencyBucket {
    pub le_ms: u64,
    pub count: u64,
}

/// Protocol-owned copy of an engine latency histogram snapshot.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthLatencyView {
    #[serde(default)]
    pub buckets: Vec<HealthLatencyBucket>,
    #[serde(default)]
    pub sum_ms: u64,
    #[serde(default)]
    pub count: u64,
}

/// Protocol-owned copy of the engine counters exposed by the health center.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthMetricsView {
    pub runs_started: u64,
    pub runs_completed: u64,
    pub runs_failed: u64,
    pub runs_cancelled: u64,
    pub tool_calls: u64,
    pub model_errors: u64,
    pub approvals_requested: u64,
    pub approvals_approved: u64,
    pub approvals_rejected: u64,
    pub tokens_input: u64,
    pub tokens_output: u64,
    pub cost_micros: u64,
    pub queue_depth: u64,
    #[serde(default)]
    pub run_latency: HealthLatencyView,
    #[serde(default)]
    pub tool_latency: HealthLatencyView,
    #[serde(default)]
    pub model_latency: HealthLatencyView,
}

/// One configured model role in the health snapshot.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthModelRole {
    pub role: String,
    pub model: Option<String>,
}

/// Protocol-owned copy of a model connectivity probe result.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthModelProbe {
    pub ok: bool,
    pub model: Option<String>,
    pub latency_ms: u64,
    pub detail: String,
}

/// Local store integrity and sizing facts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthStorageView {
    pub integrity_ok: bool,
    pub foreign_key_violations: usize,
    /// Database file size when the daemon reports the actual database path.
    pub db_bytes: Option<u64>,
    pub data_dir: Option<String>,
    pub workspace_root: String,
}

/// Controller/viewer summary from the pairing manager.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthPairingController {
    pub client_id: String,
    pub name: String,
    pub since: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthPairingView {
    pub role: String,
    pub controller: Option<HealthPairingController>,
    pub viewers: usize,
    pub stale: bool,
}

/// Aggregated health-center snapshot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HealthStatusResult {
    pub generated_at: DateTime<Utc>,
    pub server: HealthServerView,
    /// Configured gateway roles and their effective model references.
    pub providers: Vec<HealthModelRole>,
    pub channels: Vec<HealthChannelView>,
    pub devices: HealthDeviceSummary,
    pub watchdog: HealthWatchdogView,
    pub metrics: HealthMetricsView,
    pub storage: HealthStorageView,
    pub pairing: HealthPairingView,
    /// Stable, non-secret notices about subsystems that could not be read.
    #[serde(default)]
    pub warnings: Vec<String>,
}

/// Parameters for `health.test`.
///
/// `target` is `model`, `channel:<id>`, `device:<id>`, `tunnel` or `storage`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthTestParams {
    pub target: String,
}

/// Bounded probe result. Probe failures are reported as `ok: false` with a
/// redacted `detail`; they are not JSON-RPC errors.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthTestResult {
    pub target: String,
    pub ok: bool,
    pub latency_ms: u64,
    pub detail: String,
}

/// Parameters for the local-only `diagnostics.export` method.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagnosticsExportParams {
    /// Workspace used for policy/stat scoping; defaults to the first workspace.
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    /// Destination bundle path. Its parent directory must already exist.
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagnosticsExportResult {
    pub path: String,
    pub bytes: u64,
    pub generated_at: DateTime<Utc>,
    pub sections: Vec<String>,
}

/// Parameters for the read-only `privacy.status` method.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrivacyStatusParams {}

/// Local-first privacy and compliance posture.
///
/// Values are explicit booleans/strings rather than configuration knobs so a
/// client can render the current guarantees without guessing defaults.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrivacyStatus {
    /// All core state lives in the local SQLite store and workspace files.
    pub local_first: bool,
    /// Telemetry implementation state; M1 ships no telemetry code.
    pub telemetry: String,
    /// Enabling telemetry (when it exists) must be an explicit opt-in.
    pub telemetry_opt_in_required: bool,
    /// Diagnostics bundles are redacted before being written.
    pub diagnostics_redacted: bool,
    /// The web console asks for confirmation before exporting diagnostics.
    pub diagnostics_confirmation: bool,
    /// Retention used by scheduled cleanup. `0` disables cleanup.
    pub data_retention_days: u64,
    /// What is sent to the configured model provider during a run.
    pub model_data_policy: String,
    /// Local-only export paths that produce a user-controlled copy.
    pub export_targets: Vec<String>,
    /// Destructive paths that remove local data.
    pub delete_targets: Vec<String>,
}

/// One audit entry as returned on the wire. Detail values under secret-bearing
/// keys are already redacted by the server.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuditEntryView {
    pub id: String,
    pub workspace_id: WorkspaceId,
    pub ts: DateTime<Utc>,
    pub actor: String,
    pub action: String,
    pub target: String,
    pub detail: Value,
    pub prev_hash: String,
    pub hash: String,
}

/// Retention anchor for a pruned audit chain.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuditAnchorView {
    pub workspace_id: WorkspaceId,
    pub pruned_through_ts: Option<DateTime<Utc>>,
    pub head_hash: String,
    pub entries_pruned: u64,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditListParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    /// Inclusive lower bound on the entry timestamp.
    #[serde(default)]
    pub since: Option<DateTime<Utc>>,
    /// Inclusive upper bound on the entry timestamp.
    #[serde(default)]
    pub until: Option<DateTime<Utc>>,
    /// Case-insensitive substring matched against the action name.
    #[serde(default)]
    pub action: Option<String>,
    #[serde(default = "default_limit")]
    pub limit: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditListResult {
    pub entries: Vec<AuditEntryView>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AuditVerifyParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditVerifyResult {
    pub ok: bool,
    pub anchor: Option<AuditAnchorView>,
}

/// Parameters for the local-only `audit.export` method.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditExportParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    /// Destination JSONL path. Its parent directory must already exist.
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditExportResult {
    pub path: String,
    pub bytes: u64,
    /// Number of exported audit entries (JSON Lines).
    pub entries: u64,
    pub generated_at: DateTime<Utc>,
}

/// Parameters for the local-only `audit.prune` method.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditPruneParams {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    /// Prune the chain prefix strictly older than this timestamp.
    pub before: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditPruneResult {
    /// Entries deleted by this operation.
    pub entries_pruned: u64,
    /// Anchor head after pruning (empty when no anchor exists).
    pub head_hash: String,
    pub anchor: Option<AuditAnchorView>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModelGatewayGetParams {}

/// One model in the gateway view. Inputs reuse the same shape for saves.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModelSpecView {
    pub id: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub context_window: u32,
    #[serde(default)]
    pub max_output_tokens: u32,
    #[serde(default)]
    pub capabilities: ModelCapabilitiesView,
    #[serde(default)]
    pub pricing: Option<ModelPricingView>,
    /// Thinking-level metadata discovered or configured for this model.
    #[serde(default)]
    pub reasoning: Option<ReasoningSpecView>,
}

/// Wire shape for model-level thinking levels.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ReasoningSpecView {
    #[serde(default)]
    pub levels: Vec<ReasoningEffort>,
    #[serde(default)]
    pub default_level: Option<ReasoningEffort>,
    #[serde(default)]
    pub supports_toggle: bool,
    /// `unknown`, `provider`, `catalog` or `manual`.
    #[serde(default)]
    pub source: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModelCapabilitiesView {
    #[serde(default = "default_true")]
    pub streaming: bool,
    #[serde(default)]
    pub tool_calls: bool,
    #[serde(default)]
    pub parallel_tool_calls: bool,
    #[serde(default)]
    pub vision: bool,
    #[serde(default)]
    pub reasoning: bool,
    #[serde(default)]
    pub json_mode: bool,
    #[serde(default)]
    pub embeddings: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModelPricingView {
    #[serde(default)]
    pub input_per_mtok: f64,
    #[serde(default)]
    pub output_per_mtok: f64,
    #[serde(default)]
    pub cached_input_per_mtok: Option<f64>,
    #[serde(default)]
    pub reasoning_per_mtok: Option<f64>,
}

/// Provider row returned to the model gateway UI.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModelProviderView {
    pub id: String,
    pub display_name: String,
    #[serde(default)]
    pub template_id: Option<String>,
    pub protocol: String,
    pub base_url: String,
    pub auth: String,
    pub enabled: bool,
    pub has_key: bool,
    /// `local`, `env:NAME`, `config` or `none`.
    pub key_source: String,
    #[serde(default)]
    pub api_key_env: Option<String>,
    pub timeout_secs: u64,
    /// Optional header that receives the conversation session id.
    #[serde(default)]
    pub session_header: Option<String>,
    /// Optional User-Agent override.
    #[serde(default)]
    pub user_agent: Option<String>,
    #[serde(default)]
    pub models: Vec<ModelSpecView>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModelGatewayPolicyView {
    pub max_attempts: u32,
    pub base_backoff_ms: u64,
    pub max_backoff_ms: u64,
    pub per_provider_concurrency: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModelGatewayGetResult {
    pub providers: Vec<ModelProviderView>,
    #[serde(default)]
    pub roles: BTreeMap<String, String>,
    #[serde(default)]
    pub default_model: Option<String>,
    /// `providers.toml`, `defaults`, `stored` or `local`.
    pub source: String,
    pub policy: ModelGatewayPolicyView,
}

/// Provider input for `model.provider.save`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModelProviderInput {
    pub id: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub template_id: Option<String>,
    pub protocol: String,
    pub base_url: String,
    #[serde(default)]
    pub auth: String,
    #[serde(default)]
    pub api_key_env: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub timeout_secs: Option<u64>,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    /// Optional header that receives the conversation session id.
    #[serde(default)]
    pub session_header: Option<String>,
    /// Optional User-Agent override.
    #[serde(default)]
    pub user_agent: Option<String>,
    #[serde(default)]
    pub models: Vec<ModelSpecView>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelProviderSaveParams {
    pub provider: ModelProviderInput,
    /// Write-only key. `None` keeps the existing local key.
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub clear_api_key: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelProviderDeleteParams {
    pub provider_id: String,
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelProviderSetEnabledParams {
    pub provider_id: String,
    pub enabled: bool,
    /// Clear role/default references when disabling a referenced provider.
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelProviderReorderParams {
    pub provider_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelProviderTestParams {
    pub provider_id: String,
    #[serde(default)]
    pub model_id: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModelProviderTestResult {
    pub ok: bool,
    pub provider_id: String,
    #[serde(default)]
    pub model_id: Option<String>,
    pub latency_ms: u64,
    /// `ok`, `auth`, `rate_limit`, `server`, `network`, `invalid_request`,
    /// `unsupported`, `parse`, `timeout`, `disabled` or `unknown`.
    pub category: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelCatalogFetchParams {
    pub provider_id: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModelCatalogEntry {
    pub id: String,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub reasoning: Option<ReasoningSpecView>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModelCatalogFetchResult {
    pub provider_id: String,
    pub models: Vec<ModelCatalogEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelRoleSetParams {
    /// Gateway role (`router`, `worker`, `utility`, `judge`) or `default`.
    pub role: String,
    /// Canonical `provider/model`; `None` or empty clears the binding.
    #[serde(default)]
    pub model: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_create_params_parse_documented_example() {
        let raw = r#"{
            "workspace_id": "ws_01J8Z9V6R6A0M2N4P6Q8S0T2V0",
            "title": "Research competitors",
            "input": "focus on remote control",
            "device": "auto",
            "autonomy": "L2",
            "idempotency_key": "01J8Z9V6R6A0M2N4P6Q8S0T2V1"
        }"#;
        let params: TaskCreateParams = serde_json::from_str(raw).unwrap();
        assert_eq!(params.autonomy, Some(AutonomyLevel::L2));
    }

    #[test]
    fn task_migrate_params_round_trip() {
        let task_id = sbot_domain::TaskId::new();
        let device_id = sbot_domain::DeviceId::new();
        let params = TaskMigrateParams { task_id, device_id };
        let decoded: TaskMigrateParams =
            serde_json::from_str(&serde_json::to_string(&params).unwrap()).unwrap();
        assert_eq!(decoded.task_id, task_id);
        assert_eq!(decoded.device_id, device_id);
    }

    #[test]
    fn task_stop_all_params_and_result_round_trip() {
        let defaults: TaskStopAllParams = serde_json::from_str("{}").unwrap();
        assert!(defaults.workspace_id.is_none());

        let workspace_id = WorkspaceId::new();
        let params: TaskStopAllParams =
            serde_json::from_str(&format!(r#"{{"workspace_id": "{workspace_id}"}}"#)).unwrap();
        assert_eq!(params.workspace_id, Some(workspace_id));

        let stopped = vec![sbot_domain::TaskId::new(), sbot_domain::TaskId::new()];
        let result = TaskStopAllResult {
            stopped: stopped.clone(),
            failed: vec![StopAllFailure {
                task_id: sbot_domain::TaskId::new(),
                error: "invalid state: task is already Done".to_owned(),
            }],
        };
        let decoded: TaskStopAllResult =
            serde_json::from_str(&serde_json::to_string(&result).unwrap()).unwrap();
        assert_eq!(decoded.stopped, stopped);
        assert_eq!(decoded.failed.len(), 1);
        assert_eq!(decoded.failed[0].error, result.failed[0].error);
        assert_eq!(decoded.failed[0].task_id, result.failed[0].task_id);
    }

    #[test]
    fn task_trace_params_and_result_round_trip() {
        let task_id = sbot_domain::TaskId::new();
        let params: TaskTraceParams =
            serde_json::from_str(&format!(r#"{{"task_id": "{task_id}"}}"#)).unwrap();
        assert_eq!(params.task_id, task_id);

        let result = TaskTraceResult {
            task_id,
            state: TaskState::Done,
            why: "1 tool, 0 approvals".to_owned(),
            runs: vec![TaskTraceRun {
                run_id: sbot_domain::RunId::new(),
                state: RunState::Completed,
                model: Some("mock/test".to_owned()),
                started_at: Utc::now(),
                ended_at: Some(Utc::now()),
                duration_ms: Some(12),
                steps: vec![TaskTraceStep {
                    at: Utc::now(),
                    kind: "tool".to_owned(),
                    summary: "fs.list ok".to_owned(),
                    tool: Some("fs.list".to_owned()),
                    risk: Some(RiskLevel::R0),
                    policy_rule_id: None,
                    approval_id: None,
                    decided_by: None,
                    status: Some("ok".to_owned()),
                    duration_ms: Some(3),
                    cost_micros: Some(0),
                    tokens: None,
                }],
                totals: TaskTraceTotals {
                    tool_calls: 1,
                    ..TaskTraceTotals::default()
                },
            }],
            totals: TaskTraceTotals {
                tool_calls: 1,
                ..TaskTraceTotals::default()
            },
        };
        let decoded: TaskTraceResult =
            serde_json::from_str(&serde_json::to_string(&result).unwrap()).unwrap();
        assert_eq!(decoded.task_id, task_id);
        assert_eq!(decoded.runs[0].steps[0].tool.as_deref(), Some("fs.list"));
        assert_eq!(decoded.totals.tool_calls, 1);
    }

    #[test]
    fn watchdog_diagnose_params_and_result_round_trip() {
        let task_id = sbot_domain::TaskId::new();
        let params: WatchdogDiagnoseParams =
            serde_json::from_str(&format!(r#"{{"task_id": "{task_id}"}}"#)).unwrap();
        assert_eq!(params.task_id, task_id);

        let result = WatchdogDiagnoseResult {
            task_id,
            state: TaskState::Failed,
            generated_by: "model".to_owned(),
            model: Some("mock/test".to_owned()),
            summary: "The provider failed before any file was written.".to_owned(),
            facts: vec!["trace: 0 tools, 0 approvals".to_owned()],
            suggested_actions: vec!["Retry the task.".to_owned()],
        };
        let decoded: WatchdogDiagnoseResult =
            serde_json::from_str(&serde_json::to_string(&result).unwrap()).unwrap();
        assert_eq!(decoded.task_id, task_id);
        assert_eq!(decoded.state, TaskState::Failed);
        assert_eq!(decoded.generated_by, "model");
        assert_eq!(decoded.model.as_deref(), Some("mock/test"));
        assert_eq!(decoded.suggested_actions, vec!["Retry the task."]);
    }

    #[test]
    fn task_create_params_round_trip_memory_mode() {
        let params: TaskCreateParams =
            serde_json::from_str(r#"{"title":"t","input":"i","memory_mode":"read_only"}"#).unwrap();
        assert_eq!(
            params.memory_mode,
            Some(sbot_domain::MemorySessionMode::ReadOnly)
        );
        let encoded = serde_json::to_value(&params).unwrap();
        assert_eq!(encoded["memory_mode"], "read_only");
    }

    #[test]
    fn task_create_params_accept_project() {
        let project_id = ProjectId::new();
        let params: TaskCreateParams = serde_json::from_str(&format!(
            r#"{{"title":"t","input":"i","project_id":"{project_id}"}}"#
        ))
        .unwrap();
        assert_eq!(params.project_id, Some(project_id));

        let legacy: TaskCreateParams =
            serde_json::from_str(r#"{"title":"t","input":"i"}"#).unwrap();
        assert!(legacy.project_id.is_none());
    }

    #[test]
    fn project_params_and_results_round_trip() {
        let project_id = ProjectId::new();
        let create: ProjectCreateParams = serde_json::from_str(
            r#"{"name":"Release 2.0","goal":"ship","policy":{"autonomy":"L3","risk_ceiling":"R1","memory_scope":"project"},"members":["alice"]}"#,
        )
        .unwrap();
        assert_eq!(create.policy.autonomy, Some(AutonomyLevel::L3));
        assert_eq!(create.policy.risk_ceiling, Some(RiskLevel::R1));
        assert_eq!(create.members, vec!["alice"]);

        let defaults: ProjectCreateParams = serde_json::from_str(r#"{"name":"Bare"}"#).unwrap();
        assert!(defaults.goal.is_none());
        assert!(defaults.policy.is_empty());
        assert!(defaults.members.is_empty());

        let update: ProjectUpdateParams =
            serde_json::from_str(&format!(r#"{{"project_id":"{project_id}","goal":""}}"#)).unwrap();
        assert_eq!(update.project_id, project_id);
        assert_eq!(update.goal.as_deref(), Some(""));

        for status in [ProjectStatus::Active, ProjectStatus::Archived] {
            let list: ProjectListParams = serde_json::from_value(serde_json::json!({
                "status": status.as_str(),
            }))
            .unwrap();
            assert_eq!(list.status, Some(status));
        }

        let project = Project {
            id: project_id,
            workspace_id: WorkspaceId::new(),
            name: "Release 2.0".to_owned(),
            goal: Some("ship".to_owned()),
            status: ProjectStatus::Active,
            policy: ProjectPolicy {
                autonomy: Some(AutonomyLevel::L2),
                risk_ceiling: Some(RiskLevel::R2),
                memory_scope: None,
            },
            members: vec!["alice".to_owned()],
            created_by: "alice".to_owned(),
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        let encoded = serde_json::to_value(ProjectResult {
            project: project.clone(),
        })
        .unwrap();
        let decoded: ProjectResult = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded.project, project);

        let item = ProjectItem::new(
            project_id,
            project.workspace_id,
            ProjectItemKind::Task,
            TaskId::new().as_str(),
        );
        let encoded = serde_json::to_value(ProjectGetResult {
            project,
            items: vec![item.clone()],
        })
        .unwrap();
        let decoded: ProjectGetResult = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded.items, vec![item]);
        assert_eq!(decoded.items[0].kind, ProjectItemKind::Task);
    }

    #[test]
    fn project_overview_params_and_item_grouping_round_trip() {
        let project_id = ProjectId::new();
        let params: ProjectOverviewParams =
            serde_json::from_str(&format!(r#"{{"project_id":"{project_id}"}}"#)).unwrap();
        assert_eq!(params.project_id, project_id);

        let mut ids = ProjectItemIds::default();
        ids.push(ProjectItemKind::Task, "task_1".to_owned());
        ids.push(ProjectItemKind::Thread, "thr_1".to_owned());
        ids.push(ProjectItemKind::Artifact, "art_1".to_owned());
        ids.push(ProjectItemKind::ContextPack, "cp_1".to_owned());
        ids.push(ProjectItemKind::Decision, "apr_1".to_owned());
        let encoded = serde_json::to_value(&ids).unwrap();
        assert_eq!(encoded["context_pack"], serde_json::json!(["cp_1"]));
        let decoded: ProjectItemIds = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded, ids);

        let counts = ProjectOverviewCounts {
            tasks: 1,
            items: 5,
            memories: 2,
        };
        let encoded = serde_json::to_value(counts).unwrap();
        let decoded: ProjectOverviewCounts = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded, counts);
    }

    #[test]
    fn policy_preview_params_and_result_round_trip() {
        let params: PolicyPreviewParams = serde_json::from_str(
            r#"{"tool":"fs.write","arguments":{"path":"a"},"risk":"R2","autonomy":"L2"}"#,
        )
        .unwrap();
        assert_eq!(params.tool, "fs.write");
        assert_eq!(params.risk, RiskLevel::R2);
        assert!(params.workspace_risk_ceiling.is_none());

        let result = PolicyPreviewResult {
            decision: "ask".to_owned(),
            rule_id: "write.approval".to_owned(),
            reason: Some("needs approval".to_owned()),
            ttl_secs: Some(1800),
        };
        let decoded: PolicyPreviewResult =
            serde_json::from_str(&serde_json::to_string(&result).unwrap()).unwrap();
        assert_eq!(decoded, result);

        let rules = PolicyGetResult {
            version: 3,
            policy: serde_json::json!({"rules": []}),
            rules: vec![PolicyRuleView {
                id: "write.approval".to_owned(),
                effect: "ask".to_owned(),
                risk: RiskLevel::R2,
                reason: Some("needs approval".to_owned()),
                approvers: vec!["owner".to_owned()],
                hits: 4,
            }],
        };
        let decoded: PolicyGetResult =
            serde_json::from_str(&serde_json::to_string(&rules).unwrap()).unwrap();
        assert_eq!(decoded.rules[0].hits, 4);
    }

    #[test]
    fn device_register_and_heartbeat_round_trip() {
        let params: DeviceRegisterParams = serde_json::from_str(
            r#"{"name":"builder","platform":"linux","capabilities":["shell","fs"]}"#,
        )
        .unwrap();
        assert_eq!(params.name, "builder");
        assert_eq!(params.capabilities.len(), 2);
        // Older clients omit quotas: one concurrent task and unlimited daily.
        assert_eq!(params.max_concurrent_tasks, 1);
        assert_eq!(params.max_daily_tasks, 0);

        let quota_params: DeviceRegisterParams = serde_json::from_str(
            r#"{"name":"builder","platform":"linux","max_concurrent_tasks":4,"max_daily_tasks":20}"#,
        )
        .unwrap();
        assert_eq!(quota_params.max_concurrent_tasks, 4);
        assert_eq!(quota_params.max_daily_tasks, 20);
        let quota_device = sbot_domain::DeviceId::new();
        let quotas: DeviceQuotasSetParams = serde_json::from_str(&format!(
            r#"{{"device_id":"{quota_device}","max_concurrent_tasks":2,"max_daily_tasks":8}}"#
        ))
        .unwrap();
        assert_eq!(quotas.device_id, quota_device);
        assert_eq!(quotas.max_concurrent_tasks, 2);
        assert_eq!(quotas.max_daily_tasks, 8);

        // Device JSON from older daemons without quota fields still decodes
        // with the documented defaults.
        let old_device_id = sbot_domain::DeviceId::new();
        let old_workspace_id = sbot_domain::WorkspaceId::new();
        let device: sbot_domain::Device = serde_json::from_str(&format!(
            r#"{{"id":"{old_device_id}","workspace_id":"{old_workspace_id}","name":"old","platform":"linux","public_key":"","capabilities":[],"status":"online","last_seen_at":null}}"#
        ))
        .unwrap();
        assert_eq!(device.max_concurrent_tasks, 1);
        assert_eq!(device.max_daily_tasks, 0);

        let device_id = sbot_domain::DeviceId::new();
        let heartbeat: DeviceHeartbeatParams =
            serde_json::from_str(&format!(r#"{{"device_id":"{device_id}"}}"#)).unwrap();
        assert_eq!(heartbeat.device_id, device_id);
        let encoded = serde_json::to_value(&heartbeat).unwrap();
        assert_eq!(encoded["device_id"], device_id.to_string());
    }

    #[test]
    fn sync_result_round_trips() {
        let result = SyncSinceResult {
            events: Vec::new(),
            latest_seq: 42,
            has_more: false,
        };
        let encoded = serde_json::to_string(&result).unwrap();
        let decoded: SyncSinceResult = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded.latest_seq, 42);
    }

    #[test]
    fn memory_export_params_default_to_archived_included_secret_excluded() {
        let params: MemoryExportParams =
            serde_json::from_str(r#"{"path": "/tmp/out.sbotmem"}"#).unwrap();
        assert!(params.include_archived);
        assert!(!params.include_secret);
        assert!(params.workspace_id.is_none());
    }

    #[test]
    fn memory_import_params_default_to_empty_mode() {
        let params: MemoryImportParams =
            serde_json::from_str(r#"{"path": "/tmp/in.sbotmem"}"#).unwrap();
        assert_eq!(params.mode, "");
        assert!(!params.include_secret);
        assert!(!params.promote_imported);
        assert!(params.confirm.is_none());
    }

    #[test]
    fn context_pack_create_params_parse_sources() {
        let raw = r#"{
            "name": "Research",
            "sources": [
                {"kind": "file", "uri": "notes.md", "label": "notes"},
                {"kind": "folder", "uri": "docs"},
                {"kind": "url", "uri": "https://example.com/a"}
            ]
        }"#;
        let params: ContextPackCreateParams = serde_json::from_str(raw).unwrap();
        assert!(params.workspace_id.is_none());
        assert!(params.task_id.is_none());
        assert_eq!(params.name.as_deref(), Some("Research"));
        assert_eq!(params.sources.len(), 3);
        assert_eq!(params.sources[0].kind.as_str(), "file");
        assert_eq!(params.sources[0].label(), "notes");
        assert_eq!(params.sources[1].kind.as_str(), "folder");
        assert_eq!(params.sources[2].label(), "https://example.com/a");
    }

    #[test]
    fn context_pack_params_and_results_round_trip() {
        let id = ContextPackId::new();
        let raw = serde_json::to_string(&ContextPackGetParams {
            workspace_id: None,
            context_pack_id: id,
        })
        .unwrap();
        let decoded: ContextPackGetParams = serde_json::from_str(&raw).unwrap();
        assert_eq!(decoded.context_pack_id, id);

        let delete: ContextPackDeleteResult = serde_json::from_str(r#"{"deleted": true}"#).unwrap();
        assert!(delete.deleted);

        let update: ContextPackUpdateParams =
            serde_json::from_str(&format!(r#"{{"context_pack_id": "{id}", "sources": []}}"#))
                .unwrap();
        assert!(update.sources.is_empty());
    }

    #[test]
    fn member_and_delegation_params_parse_and_round_trip() {
        let invite: MemberInviteParams =
            serde_json::from_str(r#"{"user_id": "alice", "role": "approver"}"#).unwrap();
        assert!(invite.workspace_id.is_none());
        assert_eq!(invite.role, sbot_domain::MemberRole::Approver);
        assert!(
            serde_json::from_str::<MemberInviteParams>(r#"{"user_id": "alice", "role": "admin"}"#)
                .is_err()
        );

        let revoke: MemberRevokeParams = serde_json::from_str(r#"{"user_id": "alice"}"#).unwrap();
        assert_eq!(revoke.user_id, "alice");

        let create: DelegationCreateParams = serde_json::from_str(
            r#"{"from_user": "owner", "to_user": "alice", "scope": "rule",
                "scope_ref": "email-send-needs-approval",
                "expires_at": "2030-01-01T00:00:00Z"}"#,
        )
        .unwrap();
        assert_eq!(create.scope, sbot_domain::DelegationScope::Rule);
        assert_eq!(
            create.scope_ref.as_deref(),
            Some("email-send-needs-approval")
        );
        assert!(create.expires_at.is_some());
        assert!(
            serde_json::from_str::<DelegationCreateParams>(
                r#"{"from_user": "o", "to_user": "a", "scope": "project"}"#
            )
            .is_err()
        );

        let list: DelegationListParams = serde_json::from_str("{}").unwrap();
        assert!(!list.include_inactive);
        let delegation_id = sbot_domain::DelegationId::new();
        let revoke: DelegationRevokeParams =
            serde_json::from_str(&format!(r#"{{"delegation_id": "{delegation_id}"}}"#)).unwrap();
        assert_eq!(revoke.delegation_id, delegation_id);

        let respond: ApprovalRespondParams = serde_json::from_str(&format!(
            r#"{{"approval_id": "apr_01J8Z9V6R6A0M2N4P6Q8S0T2V0",
                 "decision": {{"kind": "approve"}}, "delegation_id": "{delegation_id}"}}"#
        ))
        .unwrap();
        let expected = delegation_id.to_string();
        assert_eq!(respond.delegation_id.as_deref(), Some(expected.as_str()));
        let encoded = serde_json::to_value(&respond).unwrap();
        assert_eq!(encoded["delegation_id"], expected);
    }

    #[test]
    fn task_create_params_accept_context_pack_id() {
        let id = ContextPackId::new();
        let params: TaskCreateParams = serde_json::from_str(&format!(
            r#"{{"title": "t", "input": "i", "context_pack_id": "{id}"}}"#
        ))
        .unwrap();
        assert_eq!(params.context_pack_id, Some(id));
    }

    #[test]
    fn task_create_params_round_trip_model_override() {
        let params: TaskCreateParams =
            serde_json::from_str(r#"{"title": "t", "input": "i", "model": "worker"}"#).unwrap();
        assert_eq!(params.model.as_deref(), Some("worker"));
        let encoded = serde_json::to_value(&params).unwrap();
        assert_eq!(encoded["model"], "worker");

        let params: TaskCreateParams =
            serde_json::from_str(r#"{"title": "t", "input": "i"}"#).unwrap();
        assert!(params.model.is_none());
        let encoded = serde_json::to_value(&params).unwrap();
        assert!(
            encoded.get("model").is_none(),
            "an absent model must stay absent on the wire"
        );
    }

    #[test]
    fn memory_version_params_and_results_round_trip() {
        let memory_id = sbot_domain::MemoryId::new();

        let params: MemoryVersionsParams =
            serde_json::from_str(&format!(r#"{{"memory_id": "{memory_id}"}}"#)).unwrap();
        assert_eq!(params.memory_id, memory_id);
        assert_eq!(params.limit, 100);

        let version = MemoryVersion {
            id: "mv_01J8Z9V6R6A0M2N4P6Q8S0T2V0".to_owned(),
            version: 2,
            title: "Style".to_owned(),
            content: "Use Chinese".to_owned(),
            tier: sbot_domain::MemoryTier::Core,
            kind: sbot_domain::MemoryKind::Preference,
            state: sbot_domain::MemoryState::Active,
            confidence: 0.9,
            pinned: true,
            source_ref: Some("conv_1".to_owned()),
            edited_by: "local".to_owned(),
            reason: Some("promoted to core".to_owned()),
            created_at: Utc::now(),
        };
        let result = MemoryVersionsResult {
            versions: vec![version],
        };
        let decoded: MemoryVersionsResult =
            serde_json::from_str(&serde_json::to_string(&result).unwrap()).unwrap();
        assert_eq!(decoded.versions.len(), 1);
        assert_eq!(decoded.versions[0].version, 2);
        assert_eq!(decoded.versions[0].tier, sbot_domain::MemoryTier::Core);
        assert!(decoded.versions[0].pinned);
        assert_eq!(
            decoded.versions[0].reason.as_deref(),
            Some("promoted to core")
        );

        let promote: MemoryPromoteParams =
            serde_json::from_str(&format!(r#"{{"memory_id": "{memory_id}"}}"#)).unwrap();
        assert!(promote.actor.is_none());

        let rollback: MemoryRollbackParams = serde_json::from_str(&format!(
            r#"{{"memory_id": "{memory_id}", "version": 1, "reason": "revert"}}"#
        ))
        .unwrap();
        assert_eq!(rollback.version, 1);
        assert!(rollback.actor.is_none());
        assert_eq!(rollback.reason.as_deref(), Some("revert"));

        let review: MemoryReviewParams = serde_json::from_str(&format!(
            r#"{{"memory_id": "{memory_id}", "approve": false}}"#
        ))
        .unwrap();
        assert!(!review.approve);
        assert!(review.actor.is_none());

        let update: MemoryReviewResult =
            serde_json::from_str(&format!(r#"{{"memory": {}}}"#, memory_json(memory_id))).unwrap();
        assert_eq!(update.memory.id, memory_id);
    }

    fn memory_json(memory_id: sbot_domain::MemoryId) -> String {
        // Minimal valid Memory payload for result envelope tests.
        format!(
            r#"{{"id": "{memory_id}", "workspace_id": "ws_01J8Z9V6R6A0M2N4P6Q8S0T2V0",
                "project_id": null, "scope": "workspace", "scope_id": "ws_01J8Z9V6R6A0M2N4P6Q8S0T2V0",
                "tier": "semantic", "kind": "fact", "title": "t", "content": "c",
                "source": "user", "source_ref": null, "confidence": 0.8,
                "sensitivity": "internal", "state": "active",
                "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"}}"#
        )
    }

    #[test]
    fn memory_import_result_round_trips() {
        let result = MemoryImportResult {
            mode: "merge".to_owned(),
            read: 2,
            inserted: 1,
            duplicates: 1,
            quarantined: 0,
            replaced: 0,
            errors: vec!["memories.jsonl line 3: invalid".to_owned()],
        };
        let encoded = serde_json::to_string(&result).unwrap();
        let decoded: MemoryImportResult = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded.mode, "merge");
        assert_eq!(decoded.read, 2);
        assert_eq!(decoded.errors.len(), 1);
    }

    #[test]
    fn task_export_params_default_to_markdown_and_round_trip() {
        let id = "task_01J8Z9V6R6A0M2N4P6Q8S0T2V0";
        let raw = format!(r#"{{"task_id": "{id}", "path": "/tmp/task.md"}}"#);
        let params: TaskExportParams = serde_json::from_str(&raw).unwrap();
        assert_eq!(params.format, TaskExportFormat::Markdown);
        assert_eq!(params.path, "/tmp/task.md");

        let json: TaskExportParams = serde_json::from_str(&format!(
            r#"{{"task_id": "{id}", "path": "/tmp/task.json", "format": "json"}}"#
        ))
        .unwrap();
        assert_eq!(json.format, TaskExportFormat::Json);
        assert!(
            serde_json::from_str::<TaskExportParams>(&format!(
                r#"{{"task_id": "{id}", "path": "x", "format": "pdf"}}"#
            ))
            .is_err()
        );

        let result = TaskExportResult {
            path: "/tmp/task.md".to_owned(),
            bytes: 42,
            format: TaskExportFormat::Markdown,
            generated_at: Utc::now(),
        };
        let decoded: TaskExportResult =
            serde_json::from_str(&serde_json::to_string(&result).unwrap()).unwrap();
        assert_eq!(decoded.format, TaskExportFormat::Markdown);
        assert_eq!(decoded.bytes, 42);
    }

    #[test]
    fn cost_export_defaults_to_csv_and_budget_settings_are_stable() {
        let params: CostExportParams =
            serde_json::from_str(r#"{"path": "/tmp/cost.csv"}"#).unwrap();
        assert_eq!(params.format, CostExportFormat::Csv);
        assert_eq!(params.path, "/tmp/cost.csv");
        let json: CostExportParams =
            serde_json::from_str(r#"{"path": "/tmp/cost.json", "format": "json"}"#).unwrap();
        assert_eq!(json.format, CostExportFormat::Json);
        assert!(
            serde_json::from_str::<CostExportParams>(r#"{"path": "x", "format": "pdf"}"#).is_err()
        );

        let budget = CostBudgetSettings::default();
        assert_eq!(budget.alert_at_percent, DEFAULT_COST_ALERT_PERCENT);
        assert_eq!(
            serde_json::from_str::<CostBudgetSettings>(r#"{"daily_micros": 1000}"#)
                .unwrap()
                .alert_at_percent,
            DEFAULT_COST_ALERT_PERCENT
        );
        let status = CostBudgetStatus {
            daily_micros: Some(1000),
            monthly_micros: None,
            alert_at_percent: 80,
            today_micros: 900,
            month_micros: 1200,
            today_percent: Some(90.0),
            month_percent: None,
            alert: true,
        };
        let encoded = serde_json::to_string(&status).unwrap();
        let decoded: CostBudgetStatus = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, status);

        let summary = CostSummaryResult {
            total_micros: 10,
            tasks: 1,
            by_tool: Vec::new(),
            by_model: Vec::new(),
            by_task: vec![CostBucket {
                name: "Task".to_owned(),
                micros: 10,
                calls: 2,
            }],
            by_workspace: Vec::new(),
            by_day: vec![CostDay {
                date: "2026-12-04".to_owned(),
                micros: 10,
                calls: 2,
            }],
            budget: status,
        };
        let decoded: CostSummaryResult =
            serde_json::from_str(&serde_json::to_string(&summary).unwrap()).unwrap();
        assert_eq!(decoded.by_task[0].name, "Task");
        assert_eq!(decoded.by_day[0].date, "2026-12-04");
        assert!(decoded.budget.alert);
    }

    #[test]
    fn task_purge_params_default_to_unconfirmed_and_report_round_trips() {
        let id = "task_01J8Z9V6R6A0M2N4P6Q8S0T2V0";
        let params: TaskPurgeParams =
            serde_json::from_str(&format!(r#"{{"task_id": "{id}"}}"#)).unwrap();
        assert_eq!(params.task_id.to_string(), id);
        assert!(!params.confirm);
        let confirmed: TaskPurgeParams =
            serde_json::from_str(&format!(r#"{{"task_id": "{id}", "confirm": true}}"#)).unwrap();
        assert!(confirmed.confirm);

        let report = TaskPurgeReport {
            task_id: confirmed.task_id,
            runs: 1,
            approvals: 2,
            artifacts: 3,
            receipts: 4,
            events: 5,
            notifications: 6,
        };
        let decoded: TaskPurgeReport =
            serde_json::from_str(&serde_json::to_string(&report).unwrap()).unwrap();
        assert_eq!(decoded, report);
    }

    #[test]
    fn workspace_purge_and_export_round_trip() {
        let id = "ws_01J8Z9V6R6A0M2N4P6Q8S0T2V0";
        let params: WorkspacePurgeParams = serde_json::from_str(&format!(
            r#"{{"workspace_id": "{id}", "confirm_name": "Personal"}}"#
        ))
        .unwrap();
        assert_eq!(params.workspace_id.to_string(), id);
        assert_eq!(params.confirm_name, "Personal");

        let report = WorkspacePurgeReport {
            workspace_id: params.workspace_id,
            name: params.confirm_name.clone(),
            tasks: 1,
            runs: 2,
            approvals: 3,
            artifacts: 4,
            receipts: 5,
            memories: 6,
            context_packs: 7,
            channels: 8,
            devices: 9,
            events: 10,
            audit_entries: 11,
            new_default_workspace: None,
        };
        let decoded: WorkspacePurgeReport =
            serde_json::from_str(&serde_json::to_string(&report).unwrap()).unwrap();
        assert_eq!(decoded, report);

        let export: WorkspaceExportParams = serde_json::from_str(&format!(
            r#"{{"workspace_id": "{id}", "path": "/tmp/ws.json"}}"#
        ))
        .unwrap();
        assert_eq!(export.path, "/tmp/ws.json");

        let counts = WorkspaceExportCounts {
            tasks: 1,
            runs: 2,
            approvals: 3,
            artifacts: 4,
            receipts: 5,
            memories: 6,
            context_packs: 7,
            channels: 8,
            threads: 9,
            triggers: 10,
        };
        let result = WorkspaceExportResult {
            path: export.path,
            bytes: 4096,
            generated_at: Utc::now(),
            counts,
        };
        let decoded: WorkspaceExportResult =
            serde_json::from_str(&serde_json::to_string(&result).unwrap()).unwrap();
        assert_eq!(decoded.counts, counts);
        assert_eq!(decoded.path, "/tmp/ws.json");
        assert_eq!(decoded.bytes, 4096);
    }

    #[test]
    fn privacy_status_round_trips() {
        let status = PrivacyStatus {
            local_first: true,
            telemetry: "disabled".to_owned(),
            telemetry_opt_in_required: true,
            diagnostics_redacted: true,
            diagnostics_confirmation: true,
            data_retention_days: 30,
            model_data_policy: "only run input".to_owned(),
            export_targets: vec!["task.export".to_owned()],
            delete_targets: vec!["task.purge".to_owned()],
        };
        let decoded: PrivacyStatus =
            serde_json::from_str(&serde_json::to_string(&status).unwrap()).unwrap();
        assert_eq!(decoded, status);

        let params: PrivacyStatusParams = serde_json::from_str("{}").unwrap();
        assert_eq!(params, PrivacyStatusParams {});
    }

    #[test]
    fn diagnostics_export_params_and_result_round_trip() {
        let params: DiagnosticsExportParams =
            serde_json::from_str(r#"{"path": "/tmp/sbot-diag.json"}"#).unwrap();
        assert_eq!(params.path, "/tmp/sbot-diag.json");
        assert!(params.workspace_id.is_none());

        let result = DiagnosticsExportResult {
            path: "/tmp/sbot-diag.json".to_owned(),
            bytes: 512,
            generated_at: Utc::now(),
            sections: vec!["build".to_owned(), "store".to_owned()],
        };
        let decoded: DiagnosticsExportResult =
            serde_json::from_str(&serde_json::to_string(&result).unwrap()).unwrap();
        assert_eq!(decoded.bytes, 512);
        assert_eq!(decoded.sections, vec!["build", "store"]);
    }

    #[test]
    fn audit_params_and_results_round_trip() {
        let workspace_id = WorkspaceId::new();
        let params: AuditListParams = serde_json::from_str(&format!(
            r#"{{"workspace_id": "{workspace_id}",
                 "since": "2026-01-01T00:00:00Z",
                 "until": "2026-02-01T00:00:00Z",
                 "action": "memory", "limit": 25}}"#
        ))
        .unwrap();
        assert_eq!(params.workspace_id, Some(workspace_id));
        assert_eq!(params.action.as_deref(), Some("memory"));
        assert_eq!(params.limit, 25);
        assert!(params.since.is_some());
        assert!(params.until.is_some());

        let defaults: AuditListParams = serde_json::from_str("{}").unwrap();
        assert_eq!(defaults.limit, 100);
        assert!(defaults.workspace_id.is_none());
        assert!(defaults.since.is_none());

        let entry = AuditEntryView {
            id: "aud_01J8Z9V6R6A0M2N4P6Q8S0T2V0".to_owned(),
            workspace_id,
            ts: Utc::now(),
            actor: "local".to_owned(),
            action: "memory.delete".to_owned(),
            target: "memory".to_owned(),
            detail: serde_json::json!({"api_key": "[redacted]"}),
            prev_hash: String::new(),
            hash: "a".repeat(64),
        };
        let list = AuditListResult {
            entries: vec![entry.clone()],
        };
        let decoded: AuditListResult =
            serde_json::from_str(&serde_json::to_string(&list).unwrap()).unwrap();
        assert_eq!(decoded.entries, vec![entry]);

        let anchor = AuditAnchorView {
            workspace_id,
            pruned_through_ts: Some(Utc::now()),
            head_hash: "b".repeat(64),
            entries_pruned: 7,
            created_at: Utc::now(),
        };
        let verify = AuditVerifyResult {
            ok: true,
            anchor: Some(anchor.clone()),
        };
        let decoded: AuditVerifyResult =
            serde_json::from_str(&serde_json::to_string(&verify).unwrap()).unwrap();
        assert!(decoded.ok);
        assert_eq!(decoded.anchor, Some(anchor.clone()));

        let prune: AuditPruneParams =
            serde_json::from_str(r#"{"before": "2026-01-01T00:00:00Z"}"#).unwrap();
        assert!(prune.workspace_id.is_none());
        assert_eq!(prune.before.to_rfc3339(), "2026-01-01T00:00:00+00:00");
        assert!(serde_json::from_str::<AuditPruneParams>(r#"{"before": "yesterday"}"#).is_err());

        let export = AuditExportResult {
            path: "/tmp/audit.jsonl".to_owned(),
            bytes: 128,
            entries: 2,
            generated_at: Utc::now(),
        };
        let decoded: AuditExportResult =
            serde_json::from_str(&serde_json::to_string(&export).unwrap()).unwrap();
        assert_eq!(decoded.entries, 2);
        assert_eq!(decoded.path, "/tmp/audit.jsonl");

        let pruned = AuditPruneResult {
            entries_pruned: 3,
            head_hash: anchor.head_hash.clone(),
            anchor: Some(anchor),
        };
        let decoded: AuditPruneResult =
            serde_json::from_str(&serde_json::to_string(&pruned).unwrap()).unwrap();
        assert_eq!(decoded.entries_pruned, 3);
        assert_eq!(decoded.head_hash, "b".repeat(64));
        assert!(decoded.anchor.is_some());

        let params: AuditExportParams =
            serde_json::from_str(r#"{"path": "/tmp/audit.jsonl"}"#).unwrap();
        assert!(params.workspace_id.is_none());
        assert_eq!(params.path, "/tmp/audit.jsonl");
    }

    #[test]
    fn feedback_params_and_results_round_trip() {
        let workspace_id = WorkspaceId::new();
        let task_id = sbot_domain::TaskId::new();
        let run_id = sbot_domain::RunId::new();
        let params: FeedbackCreateParams = serde_json::from_str(&format!(
            r#"{{"workspace_id": "{workspace_id}", "task_id": "{task_id}",
                 "run_id": "{run_id}", "kind": "correction",
                 "comment": "Use staging", "metadata": {{"source": "web"}}}}"#
        ))
        .unwrap();
        assert_eq!(params.workspace_id, Some(workspace_id));
        assert_eq!(params.task_id, Some(task_id));
        assert_eq!(params.run_id, Some(run_id));
        assert_eq!(params.kind, FeedbackKind::Correction);
        assert_eq!(params.comment.as_deref(), Some("Use staging"));
        assert_eq!(params.metadata["source"], "web");

        let defaults: FeedbackCreateParams = serde_json::from_str(r#"{"kind": "up"}"#).unwrap();
        assert_eq!(defaults.kind, FeedbackKind::Up);
        assert!(defaults.task_id.is_none());
        assert!(defaults.run_id.is_none());
        assert_eq!(defaults.metadata, serde_json::json!({}));

        let list: FeedbackListParams = serde_json::from_str("{}").unwrap();
        assert_eq!(list.limit, 100);
        assert!(list.task_id.is_none());

        let update: FeedbackUpdateParams = serde_json::from_str(
            r#"{"feedback_id": "fb_01J8Z9V6R6A0M2N4P6Q8S0T2V0", "state": "dismissed"}"#,
        )
        .unwrap();
        assert_eq!(update.state, FeedbackState::Dismissed);

        let feedback = Feedback {
            id: update.feedback_id,
            workspace_id,
            task_id: Some(task_id),
            run_id: None,
            kind: FeedbackKind::Remember,
            comment: Some("Always cite sources".to_owned()),
            created_by: "local".to_owned(),
            created_at: Utc::now(),
            state: FeedbackState::Linked,
            processed_at: None,
            metadata: serde_json::json!({}),
        };
        let result = FeedbackResult {
            feedback: feedback.clone(),
        };
        let decoded: FeedbackResult =
            serde_json::from_str(&serde_json::to_string(&result).unwrap()).unwrap();
        assert_eq!(decoded.feedback, feedback);

        let list = FeedbackListResult {
            feedback: vec![feedback],
        };
        let decoded: FeedbackListResult =
            serde_json::from_str(&serde_json::to_string(&list).unwrap()).unwrap();
        assert_eq!(decoded.feedback.len(), 1);
        assert_eq!(decoded.feedback[0].kind, FeedbackKind::Remember);
    }

    #[test]
    fn subscription_params_and_views_round_trip() {
        let workspace_id = WorkspaceId::new();
        let thread_id = ThreadId::new();
        let create: SubscriptionCreateParams = serde_json::from_str(&format!(
            r#"{{"workspace_id": "{workspace_id}", "kind": "pr", "target": "acme/repo#42",
                 "thread_id": "{thread_id}", "label": "Release PR"}}"#
        ))
        .unwrap();
        assert_eq!(create.kind, SubscriptionKind::Pr);
        assert_eq!(create.target, "acme/repo#42");
        assert_eq!(create.thread_id, Some(thread_id));
        assert_eq!(create.label.as_deref(), Some("Release PR"));

        let defaults: SubscriptionCreateParams =
            serde_json::from_str(r#"{"kind": "group_topic", "target": "chat/topic-1"}"#).unwrap();
        assert!(defaults.workspace_id.is_none());
        assert!(defaults.thread_id.is_none());
        assert!(defaults.label.is_none());

        let list: SubscriptionListParams = serde_json::from_str(r#"{"state": "active"}"#).unwrap();
        assert_eq!(list.limit, 100);
        assert_eq!(list.state, Some(SubscriptionState::Active));

        let update: SubscriptionUpdateParams = serde_json::from_str(
            r#"{"subscription_id": "sub_01J8Z9V6R6A0M2N4P6Q8S0T2V0", "state": "archived"}"#,
        )
        .unwrap();
        assert_eq!(update.state, SubscriptionState::Archived);
        let delete: SubscriptionDeleteParams =
            serde_json::from_str(r#"{"subscription_id": "sub_01J8Z9V6R6A0M2N4P6Q8S0T2V0"}"#)
                .unwrap();
        assert_eq!(delete.subscription_id, update.subscription_id);

        let subscription = Subscription {
            id: update.subscription_id,
            workspace_id,
            kind: SubscriptionKind::EmailThread,
            target: "mail/thread-1".to_owned(),
            thread_id: Some(thread_id),
            label: None,
            state: SubscriptionState::Active,
            created_by: "local".to_owned(),
            created_at: Utc::now(),
            updated_at: Utc::now(),
            last_activity_at: Some(Utc::now()),
        };
        let result = SubscriptionResult {
            subscription: subscription.clone(),
        };
        let decoded: SubscriptionResult =
            serde_json::from_str(&serde_json::to_string(&result).unwrap()).unwrap();
        assert_eq!(decoded.subscription, subscription);

        let view = SubscriptionView {
            subscription: subscription.clone(),
            direct_pass: true,
            task_id: Some(TaskId::new()),
        };
        let encoded = serde_json::to_value(&view).unwrap();
        assert_eq!(encoded["kind"], "email_thread");
        assert_eq!(encoded["direct_pass"], true);
        assert!(encoded.get("task_id").is_some());
        let decoded: SubscriptionView = serde_json::from_value(encoded).unwrap();
        assert!(decoded.direct_pass);
        assert_eq!(decoded.subscription, subscription);

        let list = SubscriptionListResult {
            subscriptions: vec![SubscriptionView {
                subscription,
                direct_pass: false,
                task_id: None,
            }],
        };
        let encoded = serde_json::to_value(&list).unwrap();
        assert!(encoded["subscriptions"][0].get("task_id").is_none());
        let decoded: SubscriptionListResult = serde_json::from_value(encoded).unwrap();
        assert!(!decoded.subscriptions[0].direct_pass);
    }

    #[test]
    fn thread_get_params_and_result_round_trip() {
        let workspace_id = WorkspaceId::new();
        let channel_id = ChannelId::new();
        let thread_id = ThreadId::new();
        let task_id = TaskId::new();
        let project_id = ProjectId::new();

        let params: ThreadGetParams =
            serde_json::from_str(&format!(r#"{{"thread_id": "{thread_id}"}}"#)).unwrap();
        assert_eq!(params.thread_id, thread_id);

        let thread = Thread {
            id: thread_id,
            workspace_id,
            channel_id,
            external_id: "external-1".to_owned(),
            title: Some("Release thread".to_owned()),
            state: sbot_domain::ThreadState::Active,
            created_at: Utc::now(),
        };
        let result = ThreadGetResult {
            thread: thread.clone(),
            channel: Some(ThreadChannelView {
                id: channel_id,
                kind: ChannelKind::GitHub,
            }),
            triggers: vec![ThreadTriggerView {
                id: TriggerId::new(),
                external_id: Some("comment-7".to_owned()),
                actor: Some("alice".to_owned()),
                received_at: Utc::now(),
                text: "ship it".to_owned(),
                clipped: true,
            }],
            tasks: vec![ThreadTaskView {
                id: task_id,
                title: "Ship release".to_owned(),
                state: TaskState::Running,
                created_at: Utc::now(),
                ended_at: None,
            }],
            subscriptions: Vec::new(),
            direct_pass_task: Some(task_id),
            project: Some(ThreadProjectView {
                id: project_id,
                name: "Release 2.0".to_owned(),
            }),
            generated_at: Utc::now(),
        };
        let encoded = serde_json::to_value(&result).unwrap();
        assert_eq!(encoded["thread"]["id"], thread_id.to_string());
        assert_eq!(encoded["channel"]["kind"], "github");
        assert_eq!(encoded["tasks"][0]["state"], "running");
        assert!(encoded["tasks"][0].get("ended_at").is_none());
        assert_eq!(encoded["direct_pass_task"], task_id.to_string());
        assert_eq!(encoded["project"]["name"], "Release 2.0");
        let decoded: ThreadGetResult = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded.thread, thread);
        assert_eq!(decoded.triggers.len(), 1);
        assert!(decoded.triggers[0].clipped);
        assert_eq!(decoded.subscriptions.len(), 0);
    }

    #[test]
    fn watch_params_and_results_round_trip() {
        let create: WatchCreateParams = serde_json::from_str(
            r#"{
                "name": "Deploy failures",
                "condition": {
                    "channel_kinds": ["cli", "webhook"],
                    "actors": ["alice"],
                    "keywords_all": ["deploy"],
                    "keywords_any": ["failed", "error"]
                },
                "action": "auto_task",
                "cooldown_secs": 120,
                "max_hits_per_hour": 10
            }"#,
        )
        .unwrap();
        assert_eq!(create.name, "Deploy failures");
        assert_eq!(create.action, WatchAction::AutoTask);
        assert!(create.enabled);
        assert!(create.condition.case_insensitive);
        assert_eq!(create.cooldown_secs, 120);
        assert_eq!(create.max_hits_per_hour, 10);

        let minimal: WatchCreateParams =
            serde_json::from_str(r#"{"name": "everything", "condition": {}, "action": "notify"}"#)
                .unwrap();
        assert_eq!(minimal.cooldown_secs, 0);
        assert_eq!(minimal.max_hits_per_hour, 0);
        assert!(minimal.enabled);

        let update: WatchUpdateParams = serde_json::from_str(
            r#"{"watch_id": "wh_01J8Z9V6R6A0M2N4P6Q8S0T2V0", "enabled": false, "max_hits_per_hour": 4}"#,
        )
        .unwrap();
        assert_eq!(update.enabled, Some(false));
        assert_eq!(update.max_hits_per_hour, Some(4));
        assert!(update.name.is_none());
        assert!(update.condition.is_none());

        let list: WatchListParams = serde_json::from_str(r#"{"enabled_only": true}"#).unwrap();
        assert!(list.enabled_only);
        assert_eq!(list.limit, 100);

        let test: WatchTestParams = serde_json::from_str(
            r#"{"watch_id": "wh_01J8Z9V6R6A0M2N4P6Q8S0T2V0", "text": "deploy failed", "channel_kind": "cli"}"#,
        )
        .unwrap();
        assert_eq!(test.channel_kind, Some(ChannelKind::Cli));
        assert!(test.actor.is_none());
        let result = WatchTestResult {
            matched: true,
            reason: "condition matched".to_owned(),
        };
        let decoded: WatchTestResult =
            serde_json::from_value(serde_json::to_value(&result).unwrap()).unwrap();
        assert_eq!(decoded, result);

        let hits: WatchHitsParams =
            serde_json::from_str(r#"{"watch_id": "wh_01J8Z9V6R6A0M2N4P6Q8S0T2V0", "limit": 5}"#)
                .unwrap();
        assert!(hits.watch_id.is_some());
        assert_eq!(hits.limit, 5);

        let feedback: WatchHitFeedbackParams = serde_json::from_str(
            r#"{"hit_id": "whh_01J8Z9V6R6A0M2N4P6Q8S0T2V0", "feedback": "false_positive"}"#,
        )
        .unwrap();
        assert_eq!(feedback.feedback, WatchFeedback::FalsePositive);
        assert_eq!(
            serde_json::to_value(&feedback).unwrap()["feedback"],
            "false_positive"
        );

        let now = Utc::now();
        let watch = Watch {
            id: WatchId::new(),
            workspace_id: WorkspaceId::new(),
            name: "Deploy failures".to_owned(),
            enabled: true,
            condition: create.condition.clone(),
            action: create.action,
            cooldown_secs: create.cooldown_secs,
            max_hits_per_hour: create.max_hits_per_hour,
            created_by: "alice".to_owned(),
            created_at: now,
            updated_at: now,
        };
        let result = WatchResult {
            watch: watch.clone(),
        };
        let encoded = serde_json::to_value(&result).unwrap();
        assert_eq!(encoded["watch"]["action"], "auto_task");
        assert_eq!(encoded["watch"]["condition"]["keywords_all"][0], "deploy");
        let decoded: WatchResult = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded.watch, watch);

        let list = WatchListResult {
            watches: vec![watch],
        };
        let decoded: WatchListResult =
            serde_json::from_value(serde_json::to_value(&list).unwrap()).unwrap();
        assert_eq!(decoded.watches.len(), 1);
    }

    #[test]
    fn skill_params_and_results_round_trip() {
        let extract: SkillExtractParams =
            serde_json::from_str(r#"{"task_id": "task_01J8Z9V6R6A0M2N4P6Q8S0T2V0"}"#).unwrap();
        assert_eq!(
            extract.task_id.to_string(),
            "task_01J8Z9V6R6A0M2N4P6Q8S0T2V0"
        );

        let list: SkillListParams = serde_json::from_str(r#"{"state": "draft"}"#).unwrap();
        assert_eq!(list.state, Some(SkillState::Draft));
        assert_eq!(list.limit, 100);
        assert!(list.workspace_id.is_none());

        let update: SkillUpdateParams = serde_json::from_value(serde_json::json!({
            "skill_id": "skl_01J8Z9V6R6A0M2N4P6Q8S0T2V0",
            "name": "Reviewed",
            "description": "Reviewed description",
            "steps": [
                {
                    "tool": "shell.exec",
                    "risk": "R2",
                    "approved": true,
                    "arguments": {"command": "cargo test"},
                    "summary": "tool shell.exec"
                }
            ],
            "permissions": {
                "tools": ["shell.exec"],
                "max_risk": "R2",
                "requires_approval": true
            }
        }))
        .unwrap();
        assert_eq!(update.name.as_deref(), Some("Reviewed"));
        assert!(update.steps.as_ref().is_some_and(|steps| steps.len() == 1));
        assert!(
            update
                .permissions
                .as_ref()
                .is_some_and(|permissions| permissions.requires_approval)
        );

        let now = Utc::now();
        let skill = Skill {
            id: SkillId::new(),
            skill_key: "skl_01J8Z9V6R6A0M2N4P6Q8S0T2V0".to_owned(),
            workspace_id: WorkspaceId::new(),
            project_id: None,
            name: "Reviewed".to_owned(),
            description: Some("Reviewed description".to_owned()),
            version: 1,
            state: SkillState::Draft,
            steps: update.steps.clone().unwrap_or_default(),
            permissions: update.permissions.clone().unwrap_or_default(),
            source_task_id: Some(extract.task_id),
            created_by: "extractor".to_owned(),
            created_at: now,
            updated_at: now,
        };
        let result = SkillResult {
            skill: skill.clone(),
        };
        let encoded = serde_json::to_value(&result).unwrap();
        assert_eq!(encoded["skill"]["state"], "draft");
        assert_eq!(encoded["skill"]["steps"][0]["risk"], "R2");
        assert_eq!(encoded["skill"]["permissions"]["max_risk"], "R2");
        let decoded: SkillResult = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded.skill, skill);

        let list_result = SkillListResult {
            skills: vec![skill],
        };
        let decoded: SkillListResult =
            serde_json::from_value(serde_json::to_value(&list_result).unwrap()).unwrap();
        assert_eq!(decoded.skills.len(), 1);

        // Reuse params default the optional project/device and result carries
        // the guided task plus its first run.
        let reuse: SkillReuseParams = serde_json::from_value(serde_json::json!({
            "skill_id": "skl_01J8Z9V6R6A0M2N4P6Q8S0T2V0",
            "input": "ship the release",
        }))
        .unwrap();
        assert!(reuse.project_id.is_none());
        assert!(reuse.device.is_none());
        let project_id = ProjectId::new();
        let device = sbot_domain::DeviceId::new();
        let explicit: SkillReuseParams = serde_json::from_value(serde_json::json!({
            "skill_id": reuse.skill_id,
            "input": "ship the release",
            "project_id": project_id,
            "device": device,
        }))
        .unwrap();
        assert_eq!(explicit.project_id, Some(project_id));
        assert_eq!(explicit.device, Some(device));

        let reuse_result = SkillReuseResult {
            task: Task {
                id: TaskId::new(),
                workspace_id: WorkspaceId::new(),
                thread_id: None,
                title: "Skill: Reviewed".to_owned(),
                state: TaskState::Proposed,
                mandate: sbot_domain::Mandate::for_task("guided goal", "user"),
                policy_version: 1,
                device_id: None,
                project_id: None,
                skill_id: Some(reuse.skill_id),
                bot_id: None,
                memory_mode: Default::default(),
                created_at: now,
                ended_at: None,
            },
            run: Run {
                id: sbot_domain::RunId::new(),
                task_id: TaskId::new(),
                state: RunState::Starting,
                model: None,
                started_at: now,
                ended_at: None,
                report: None,
            },
        };
        let encoded = serde_json::to_value(&reuse_result).unwrap();
        assert_eq!(encoded["task"]["skill_id"], reuse.skill_id.to_string());
        let decoded: SkillReuseResult = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded.task.skill_id, Some(reuse.skill_id));
    }
    #[test]
    fn bot_bind_params_accept_a_single_thread_target() {
        let bot_id = sbot_domain::BotId::new();
        let thread_id = sbot_domain::ThreadId::new();
        let params: BotBindParams = serde_json::from_value(serde_json::json!({
            "bot_id": bot_id,
            "thread_id": thread_id,
        }))
        .expect("bot bind params");
        assert_eq!(params.bot_id, bot_id);
        assert_eq!(params.thread_id, Some(thread_id));
        assert!(params.channel_id.is_none());

        let explicit: BotBindParams = serde_json::from_value(serde_json::json!({
            "bot_id": "bot_01M92ZHRZZJC5Q3Y6MF55WX5K3",
            "thread_id": "th_01M92ZHRZZJC5Q3Y6MF55WX5K3",
        }))
        .expect("explicit ids");
        assert_eq!(
            explicit.thread_id.unwrap().as_str(),
            "th_01M92ZHRZZJC5Q3Y6MF55WX5K3"
        );
    }
}
