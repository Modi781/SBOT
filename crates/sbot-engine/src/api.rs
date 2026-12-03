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
    Approval, ApprovalDecision, ApprovalId, Artifact, AutonomyLevel, ChannelKind, ContextPackId,
    EventEnvelope, Receipt, RiskLevel, Run, Task, TaskId, ThreadId, WorkspaceId,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateTaskRequest {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    pub title: String,
    pub input: String,
    #[serde(default)]
    pub autonomy: Option<AutonomyLevel>,
    #[serde(default)]
    pub risk_ceiling: Option<RiskLevel>,
    /// Client-supplied idempotency key. The server/CLI generates one when absent.
    #[serde(default)]
    pub idempotency_key: Option<String>,
    #[serde(default)]
    pub thread_id: Option<ThreadId>,
    /// Optional context pack attached to the new task and injected into the run.
    #[serde(default)]
    pub context_pack_id: Option<ContextPackId>,
    /// Per-task model override: a role name (`router`, `worker`, `utility`,
    /// `judge`) or a `provider/model` reference. Absent keeps the configured
    /// worker model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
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

/// Point-in-time engine counters exposed through `/metrics` and diagnostics.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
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
    pub tokens_input: u64,
    pub tokens_output: u64,
    pub cost_micros: u64,
    pub queue_depth: u64,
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
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InboundOutcome {
    pub accepted: bool,
    #[serde(default)]
    pub task_id: Option<TaskId>,
    pub disposition: String,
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
    /// Explain what a task did: durable, redacted steps and totals.
    async fn task_trace(&self, task_id: TaskId) -> Result<crate::trace::TaskTrace, EngineError> {
        let _ = task_id;
        Err(EngineError::Invalid(
            "task trace is not supported by this engine".to_owned(),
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
    async fn watchdog_status(&self) -> Result<WatchdogSnapshot, EngineError>;
    fn subscribe(&self) -> broadcast::Receiver<EventEnvelope>;
}
