//! JSON-RPC method names and server push method mapping.

pub const WORKSPACE_LIST: &str = "workspace.list";
/// Local-only: write a portable JSON manifest of one workspace.
pub const WORKSPACE_EXPORT: &str = "workspace.export";
/// Local-only: permanently delete one workspace and all of its data.
pub const WORKSPACE_PURGE: &str = "workspace.purge";

/// Create a user-facing main agent that dispatches worker tasks.
pub const BOT_CREATE: &str = "bot.create";
pub const BOT_LIST: &str = "bot.list";
/// Local-only: permanently delete one user bot and its transcript.
pub const BOT_DELETE: &str = "bot.delete";
/// Read one page of a bot conversation with its workers and read state.
pub const BOT_GET: &str = "bot.get";
/// Patch a bot's model, reasoning effort and approval preset.
pub const BOT_UPDATE: &str = "bot.update";
/// Advance the durable read mark of one bot conversation.
pub const BOT_MARK_READ: &str = "bot.mark_read";
/// Append a user message and start one planning turn.
pub const BOT_MESSAGE: &str = "bot.message";
/// Make one bot the workspace fallback for unbound inbound events.
pub const BOT_SET_DEFAULT: &str = "bot.set_default";
/// List channel/thread bindings, optionally for one bot.
pub const BOT_BINDINGS_LIST: &str = "bot.bindings.list";
/// List the thread slices present in one bot transcript, newest first.
pub const BOT_THREADS: &str = "bot.threads";
/// Bind one channel or thread to a bot.
pub const BOT_BIND: &str = "bot.bind";
/// Remove one channel/thread binding.
pub const BOT_UNBIND: &str = "bot.unbind";

pub const TASK_CREATE: &str = "task.create";
pub const TASK_SEND: &str = "task.send";
pub const TASK_STOP: &str = "task.stop";
/// Subscribe an existing worker to an additional thread.
pub const TASK_SUBSCRIBE: &str = "task.subscribe";
/// Remove a worker from one thread.
pub const TASK_UNSUBSCRIBE: &str = "task.unsubscribe";
/// Stop every non-terminal task in a workspace (controller/local only).
pub const TASK_STOP_ALL: &str = "task.stop_all";
pub const TASK_PAUSE: &str = "task.pause";
pub const TASK_RESUME: &str = "task.resume";
/// Move a non-running task to another online device in the same workspace.
pub const TASK_MIGRATE: &str = "task.migrate";
pub const TASK_LIST: &str = "task.list";
pub const TASK_GET: &str = "task.get";
/// Explain what a task did from its durable event trace.
pub const TASK_TRACE: &str = "task.trace";
/// Create a fresh task/run from a failed, cancelled, rejected or blocked task.
pub const TASK_RETRY: &str = "task.retry";
/// Local-only: render a task's record to a file (markdown or JSON).
pub const TASK_EXPORT: &str = "task.export";
/// Local-only: permanently delete a terminal task and its owned rows/events.
pub const TASK_PURGE: &str = "task.purge";

pub const APPROVAL_LIST: &str = "approval.list";
pub const APPROVAL_RESPOND: &str = "approval.respond";
/// Local-only: reveal the one-time R3 confirmation code to the controlling
/// desktop/CLI. Never exposed to paired remote clients.
pub const APPROVAL_SECOND_CODE: &str = "approval.second_code";

pub const RECEIPT_GET: &str = "receipt.get";
pub const RECEIPT_UNDO: &str = "receipt.undo";

pub const NOTIFICATION_LIST: &str = "notification.list";
pub const NOTIFICATION_ACK: &str = "notification.ack";
pub const NOTIFICATION_SNOOZE: &str = "notification.snooze";
pub const INBOX_SUMMARY: &str = "inbox.summary";
pub const DEVICE_LIST: &str = "device.list";
pub const DEVICE_REGISTER: &str = "device.register";
pub const DEVICE_HEARTBEAT: &str = "device.heartbeat";
pub const DEVICE_REVOKE: &str = "device.revoke";
pub const DEVICE_ENROLL_TICKET: &str = "device.enroll_ticket";
pub const DEVICE_EXECUTORS: &str = "device.executors";
pub const DEVICE_QUOTAS_SET: &str = "device.quotas.set";

pub const MEMORY_LIST: &str = "memory.list";
pub const MEMORY_SEARCH: &str = "memory.search";
/// Chronological episodic-memory events for an entity and time range.
pub const MEMORY_TIMELINE: &str = "memory.timeline";
/// Resolve an entity by id, alias or exact name.
pub const MEMORY_ENTITY: &str = "memory.entity";
/// Local-only: project existing triggers and sent email drafts into events.
pub const MEMORY_BACKFILL: &str = "memory.backfill";
/// Search task history or return a one-hop episode chain.
pub const MEMORY_EPISODES: &str = "memory.episodes";
pub const MEMORY_UPDATE: &str = "memory.update";
pub const MEMORY_DELETE: &str = "memory.delete";
pub const MEMORY_CREATE: &str = "memory.create";
/// List a memory's immutable version history (`memory.read`).
pub const MEMORY_VERSIONS: &str = "memory.versions";
/// Significant incoming conflicts for one memory (`memory.read`).
pub const MEMORY_CONFLICTS: &str = "memory.conflicts";
/// Local-only: explicit user-confirmed promotion to core memory.
pub const MEMORY_PROMOTE: &str = "memory.promote";
/// Local-only: restore a historical snapshot as a new version.
pub const MEMORY_ROLLBACK: &str = "memory.rollback";
/// Local-only: approve or reject a candidate memory.
pub const MEMORY_REVIEW: &str = "memory.review";
/// Local-only: export workspace memories to a `.sbotmem` archive.
pub const MEMORY_EXPORT: &str = "memory.export";
/// Local-only: import a `.sbotmem` archive into a workspace.
pub const MEMORY_IMPORT: &str = "memory.import";

pub const CONTEXT_PACK_CREATE: &str = "context_pack.create";
pub const CONTEXT_PACK_LIST: &str = "context_pack.list";
pub const CONTEXT_PACK_GET: &str = "context_pack.get";
pub const CONTEXT_PACK_UPDATE: &str = "context_pack.update";
pub const CONTEXT_PACK_DELETE: &str = "context_pack.delete";

pub const POLICY_GET: &str = "policy.get";
/// Evaluate a synthetic policy context (no execution).
pub const POLICY_PREVIEW: &str = "policy.preview";
pub const SETTINGS_GET: &str = "settings.get";
pub const SETTINGS_UPDATE: &str = "settings.update";

/// Read the global model gateway document and its runtime view.
pub const MODEL_GATEWAY_GET: &str = "model.gateway.get";
/// Create or update one provider (and its model catalog).
pub const MODEL_PROVIDER_SAVE: &str = "model.provider.save";
/// Local-only: delete one provider, optionally clearing role references.
pub const MODEL_PROVIDER_DELETE: &str = "model.provider.delete";
/// Enable or disable one provider, optionally clearing role references.
pub const MODEL_PROVIDER_SET_ENABLED: &str = "model.provider.set_enabled";
/// Replace the provider display order.
pub const MODEL_PROVIDER_REORDER: &str = "model.provider.reorder";
/// Probe one provider model with a minimal completion.
pub const MODEL_PROVIDER_TEST: &str = "model.provider.test";
/// Fetch the provider's `/models` listing without persisting it.
pub const MODEL_CATALOG_FETCH: &str = "model.catalog.fetch";
/// Bind a gateway role (or `default`) to a model reference.
pub const MODEL_ROLE_SET: &str = "model.role.set";

pub const SYNC_SUBSCRIBE: &str = "sync.subscribe";
pub const SYNC_SINCE: &str = "sync.since";
pub const SYNC_STATUS: &str = "sync.status";

pub const PAIRING_CREATE: &str = "pairing.create";
pub const PAIRING_CLAIM: &str = "pairing.claim";
pub const PAIRING_STATUS: &str = "pairing.status";
pub const PAIRING_REVOKE: &str = "pairing.revoke";

pub const SERVER_HEALTH: &str = "server.health";
pub const SERVER_INFO: &str = "server.info";
/// Aggregated control-plane health center snapshot.
pub const HEALTH_STATUS: &str = "health.status";
/// Bounded connectivity/configuration probe for one health target.
pub const HEALTH_TEST: &str = "health.test";
/// List retained audit entries with optional time/action filters.
pub const AUDIT_LIST: &str = "audit.list";
/// Local-only: write the redacted audit chain as JSON Lines.
pub const AUDIT_EXPORT: &str = "audit.export";
/// Verify the retained audit chain against its retention anchor.
pub const AUDIT_VERIFY: &str = "audit.verify";
/// Local-only: prune audit entries older than a timestamp and anchor the chain.
pub const AUDIT_PRUNE: &str = "audit.prune";

pub const PROTOCOL_VERSION: u32 = 1;
pub const EVENT_PUSH: &str = "event";
pub const HEARTBEAT: &str = "heartbeat";

/// Map an event kind to the documented push method.
pub fn push_method(kind: sbot_domain::EventKind) -> &'static str {
    use sbot_domain::EventKind::*;
    match kind {
        BotCreated | BotMessageCreated | BotUpdated | BotDeleted => "bot.updated",
        TaskCreated | TaskStateChanged | TaskReported => "task.updated",
        RunStarted | RunStateChanged | RunDelta => "run.delta",
        ToolCallStarted | ToolCallFinished => "run.tool_call",
        ApprovalRequested => "approval.requested",
        ApprovalDecided => "approval.decided",
        ArtifactCreated => "artifact.created",
        ReceiptCreated | ReceiptUpdated => "receipt.updated",
        NotificationCreated | NotificationUpdated => "notification.updated",
        WatchHit => "watch.triggered",
        WatchdogAlert => "watchdog.alert",
        _ => EVENT_PUSH,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sbot_domain::EventKind;

    #[test]
    fn push_methods_match_documented_names() {
        assert_eq!(
            push_method(EventKind::ApprovalRequested),
            "approval.requested"
        );
        assert_eq!(push_method(EventKind::TaskStateChanged), "task.updated");
        assert_eq!(push_method(EventKind::WatchHit), "watch.triggered");
        assert_eq!(push_method(EventKind::WorkspaceCreated), EVENT_PUSH);
    }
}
