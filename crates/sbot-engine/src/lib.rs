//! SBOT execution engine: router/eval, worker runs, approvals and receipts.

pub mod api;
pub mod attention;
pub mod engine;

pub use api::{
    ApprovalOutcome, CreateTaskRequest, CreatedTask, EngineApi, EngineError, InboundEvent,
    InboundOutcome, SecondCode, TaskDetail, UndoOutcome, WatchdogSnapshot,
};
pub use attention::{
    AttentionConfig, AttentionGate, Brief, DeliveryDecision, InboxGroupCount, InterruptionRequest,
    SnoozeOption, build_brief, group_inbox, is_due, snooze_until, sort_by_need,
};
pub use engine::{Engine, EngineConfig, EngineDeps};
