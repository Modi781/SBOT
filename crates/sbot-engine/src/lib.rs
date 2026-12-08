//! SBOT execution engine: router/eval, worker runs, approvals and receipts.

pub mod api;
pub mod attention;
mod bot;
pub mod budget;
mod context;
pub mod credentials;
pub mod diagnosis;
pub mod engine;
mod inbound;
pub mod latency;
pub mod memory_extract;
pub mod model_gateway;
pub mod skills;
pub mod trace;

pub use api::{
    ApprovalOutcome, BotDeletion, BotReadState, BotView, CreateBotRequest, CreateTaskRequest,
    CreatedTask, EngineApi, EngineError, EngineMetricsSnapshot, ExternalWatchdogReport,
    ExternalWatchdogView, InboundEvent, InboundOutcome, ModelProbe, ModelRoleView, PolicyOverview,
    PolicyPreview, PolicyPreviewRequest, PolicyRuleOverview, SecondCode, SourceTrust,
    StopAllFailure, TaskDetail, TaskStopAllOutcome, UndoOutcome, UpdateBotRequest, WatchEvaluation,
    WatchdogConfigView, WatchdogRulesPatch, WatchdogRulesProposal, WatchdogSnapshot,
    default_trust_for_source,
};
pub use attention::{
    AttentionConfig, AttentionGate, Brief, DeliveryDecision, InboxGroupCount, InterruptionRequest,
    SnoozeOption, build_brief, group_inbox, is_due, snooze_until, sort_by_need,
};
pub use credentials::{
    CREDENTIAL_SCHEME, CredentialBroker, CredentialError, CredentialHandle, MAX_REDACTED_BYTES,
    REDACTED_CREDENTIAL, Secret, SecretString, collect_handles, redact_secrets, redact_value,
    substitute_handles,
};
pub use diagnosis::{Diagnosis, diagnose_task};
pub use engine::{Engine, EngineConfig, EngineDeps, RecoveryReport};
pub use latency::{LATENCY_BUCKETS_MS, LatencyBucket, LatencyRecorder, LatencySnapshot};
pub use model_gateway::{
    ModelGatewayPolicyView, ModelGatewayService, ModelGatewayView, ModelProbeResult,
    ModelProviderInput, ModelProviderView, RemoteModel,
};
pub use skills::{MAX_ARGUMENT_CHARS, MAX_DESCRIPTION_CHARS, MAX_SCAN_EVENTS, extract_skill};
pub use trace::{TaskTrace, TraceRun, TraceStep, TraceTotals, build_task_trace};
