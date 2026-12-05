//! Append-only event envelope and event kinds.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ids::{EventId, WorkspaceId};

pub const EVENT_SCHEMA_VERSION: u16 = 1;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EventEnvelope {
    pub v: u16,
    pub id: EventId,
    pub workspace_id: WorkspaceId,
    pub seq: u64,
    pub ts: DateTime<Utc>,
    pub kind: EventKind,
    pub aggregate_id: String,
    pub causation_id: Option<EventId>,
    pub correlation_id: Option<String>,
    pub payload: Value,
}

impl EventEnvelope {
    pub fn new(
        workspace_id: WorkspaceId,
        seq: u64,
        kind: EventKind,
        aggregate_id: impl Into<String>,
        payload: Value,
    ) -> Self {
        Self {
            v: EVENT_SCHEMA_VERSION,
            id: EventId::new(),
            workspace_id,
            seq,
            ts: crate::now(),
            kind,
            aggregate_id: aggregate_id.into(),
            causation_id: None,
            correlation_id: None,
            payload,
        }
    }

    pub fn with_causation(mut self, causation_id: EventId) -> Self {
        self.causation_id = Some(causation_id);
        self
    }

    pub fn with_correlation(mut self, correlation_id: impl Into<String>) -> Self {
        self.correlation_id = Some(correlation_id.into());
        self
    }
}

macro_rules! event_kinds {
    ($($variant:ident => $wire:literal),+ $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum EventKind {
            $($variant),+
        }

        impl EventKind {
            pub fn as_str(&self) -> &'static str {
                match self {
                    $(Self::$variant => $wire),+
                }
            }

            pub fn from_wire(value: &str) -> Option<Self> {
                match value {
                    $($wire => Some(Self::$variant),)+
                    _ => None,
                }
            }

            pub fn all() -> &'static [EventKind] {
                &[$(Self::$variant),+]
            }
        }
    };
}

event_kinds! {
    WorkspaceCreated => "workspace_created",
    BotCreated => "bot_created",
    BotUpdated => "bot_updated",
    // A bot and its transcript were permanently removed.
    BotDeleted => "bot_deleted",
    BotMessageCreated => "bot_message_created",
    ChannelCreated => "channel_created",
    ThreadCreated => "thread_created",
    TriggerReceived => "trigger_received",
    TriggerFiltered => "trigger_filtered",
    TriggerDuplicate => "trigger_duplicate",
    // A queued trigger was accepted or filtered by the main agent.
    TriggerRouted => "trigger_routed",
    // A channel/thread binding changed for a bot.
    BotBindingChanged => "bot_binding_changed",
    TaskCreated => "task_created",
    TaskStateChanged => "task_state_changed",
    TaskReported => "task_reported",
    RunStarted => "run_started",
    RunStateChanged => "run_state_changed",
    RunDelta => "run_delta",
    ToolCallStarted => "tool_call_started",
    ToolCallFinished => "tool_call_finished",
    ToolProgress => "tool_progress",
    ApprovalRequested => "approval_requested",
    ApprovalDecided => "approval_decided",
    ArtifactCreated => "artifact_created",
    ReceiptCreated => "receipt_created",
    ReceiptUpdated => "receipt_updated",
    NotificationCreated => "notification_created",
    NotificationUpdated => "notification_updated",
    OutboxQueued => "outbox_queued",
    OutboxSent => "outbox_sent",
    OutboxDeadLettered => "outbox_dead_lettered",
    EmailDraftUpdated => "email_draft_updated",
    DeviceRegistered => "device_registered",
    DeviceStatusChanged => "device_status_changed",
    MemoryCreated => "memory_created",
    MemoryUpdated => "memory_updated",
    MemoryDeleted => "memory_deleted",
    ContextPackLoaded => "context_pack_loaded",
    ContextBudgeted => "context_budgeted",
    FeedbackRecorded => "feedback_recorded",
    FeedbackUpdated => "feedback_updated",
    SubscriptionCreated => "subscription_created",
    SubscriptionUpdated => "subscription_updated",
    SubscriptionDeleted => "subscription_deleted",
    WatchCreated => "watch_created",
    WatchUpdated => "watch_updated",
    WatchDeleted => "watch_deleted",
    WatchHit => "watch_hit",
    ProjectCreated => "project_created",
    ProjectUpdated => "project_updated",
    ProjectArchived => "project_archived",
    ProjectRestored => "project_restored",
    ProjectDeleted => "project_deleted",
    ProjectItemAdded => "project_item_added",
    ProjectItemRemoved => "project_item_removed",
    SkillCreated => "skill_created",
    SkillUpdated => "skill_updated",
    SkillActivated => "skill_activated",
    SkillArchived => "skill_archived",
    WatchdogAlert => "watchdog_alert",
    AuditRecorded => "audit_recorded",
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_event_kind_round_trips_its_wire_name() {
        for kind in EventKind::all() {
            assert_eq!(EventKind::from_wire(kind.as_str()), Some(*kind));
            let json = serde_json::to_string(kind).unwrap();
            assert_eq!(json, format!("\"{}\"", kind.as_str()));
        }
    }

    #[test]
    fn envelope_constructor_sets_schema_version() {
        let envelope = EventEnvelope::new(
            WorkspaceId::new(),
            1,
            EventKind::WorkspaceCreated,
            "ws",
            serde_json::json!({}),
        );
        assert_eq!(envelope.v, EVENT_SCHEMA_VERSION);
        assert_eq!(envelope.seq, 1);
    }
}
