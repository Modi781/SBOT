//! JSON-RPC method names and server push method mapping.

pub const WORKSPACE_LIST: &str = "workspace.list";
pub const WORKSPACE_GET: &str = "workspace.get";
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
pub const APPROVAL_BATCH_RESPOND: &str = "approval.batch_respond";
/// Local-only: reveal the one-time R3 confirmation code to the controlling
/// desktop/CLI. Never exposed to paired remote clients.
pub const APPROVAL_SECOND_CODE: &str = "approval.second_code";

pub const MEMBER_LIST: &str = "member.list";
/// Local-only: add or update a minimal M1 workspace member.
pub const MEMBER_INVITE: &str = "member.invite";
/// Local-only: revoke a workspace member.
pub const MEMBER_REVOKE: &str = "member.revoke";

pub const DELEGATION_LIST: &str = "delegation.list";
/// Local-only: delegate approval decisions to another user.
pub const DELEGATION_CREATE: &str = "delegation.create";
/// Local-only: revoke an approval delegation.
pub const DELEGATION_REVOKE: &str = "delegation.revoke";

pub const RECEIPT_GET: &str = "receipt.get";
pub const RECEIPT_UNDO: &str = "receipt.undo";

pub const NOTIFICATION_LIST: &str = "notification.list";
pub const NOTIFICATION_ACK: &str = "notification.ack";
pub const NOTIFICATION_SNOOZE: &str = "notification.snooze";
pub const INBOX_SUMMARY: &str = "inbox.summary";
pub const BRIEF_GET: &str = "brief.get";

pub const DEVICE_LIST: &str = "device.list";
pub const DEVICE_REGISTER: &str = "device.register";
pub const DEVICE_HEARTBEAT: &str = "device.heartbeat";
pub const DEVICE_REVOKE: &str = "device.revoke";
pub const DEVICE_ENROLL_TICKET: &str = "device.enroll_ticket";
pub const DEVICE_EXECUTORS: &str = "device.executors";
pub const DEVICE_QUOTAS_SET: &str = "device.quotas.set";

pub const EMAIL_DRAFT_CREATE: &str = "email.draft.create";
pub const EMAIL_DRAFT_LIST: &str = "email.draft.list";
pub const EMAIL_DRAFT_SUBMIT: &str = "email.draft.submit";
pub const EMAIL_DRAFT_APPROVE: &str = "email.draft.approve";
pub const EMAIL_DRAFT_REJECT: &str = "email.draft.reject";
/// Cancel a draft in any non-terminal state, including a queued delivery.
pub const EMAIL_DRAFT_CANCEL: &str = "email.draft.cancel";

/// Capture user feedback (rating, correction, remember/forget).
pub const FEEDBACK_CREATE: &str = "feedback.create";
/// List captured feedback, optionally for one task.
pub const FEEDBACK_LIST: &str = "feedback.list";
/// Local-only: mark feedback processed or dismissed.
pub const FEEDBACK_UPDATE: &str = "feedback.update";
/// Local-only: turn actionable feedback into a candidate Memory for review.
pub const FEEDBACK_PROCESS: &str = "feedback.process";

/// Follow an external thread, PR, mail thread or group topic.
pub const SUBSCRIPTIONS_CREATE: &str = "subscriptions.create";
/// List subscriptions with their computed direct-pass task.
pub const SUBSCRIPTIONS_LIST: &str = "subscriptions.list";
/// Local-only: mute, unmute or archive a subscription.
pub const SUBSCRIPTIONS_UPDATE: &str = "subscriptions.update";
/// Local-only: permanently delete a subscription.
pub const SUBSCRIPTIONS_DELETE: &str = "subscriptions.delete";

/// Read one thread aggregate: channel, triggers, tasks, subscriptions,
/// direct-pass task and project attribution.
pub const THREADS_GET: &str = "threads.get";
/// List active worker subscribers of one thread.
pub const THREADS_SUBSCRIBERS: &str = "threads.subscribers";

/// Create a deterministic watch rule (local controller only).
pub const WATCHES_CREATE: &str = "watches.create";
/// List watch rules.
pub const WATCHES_LIST: &str = "watches.list";
/// Local-only: replace selected fields of a watch rule.
pub const WATCHES_UPDATE: &str = "watches.update";
/// Local-only: delete a watch rule and its hits.
pub const WATCHES_DELETE: &str = "watches.delete";
/// Evaluate a watch against synthetic text without side effects.
pub const WATCHES_TEST: &str = "watches.test";
/// List recorded watch evaluations, newest first.
pub const WATCHES_HITS: &str = "watches.hits";
/// Local-only: rate one recorded hit as useful or a false positive.
pub const WATCHES_HIT_FEEDBACK: &str = "watches.hit_feedback";

/// Create a project aggregate (controller only).
pub const PROJECTS_CREATE: &str = "projects.create";
/// List projects in a workspace, optionally filtered by status.
pub const PROJECTS_LIST: &str = "projects.list";
/// Read one project plus its attribution rows.
pub const PROJECTS_GET: &str = "projects.get";
/// Replace selected project fields (controller only).
pub const PROJECTS_UPDATE: &str = "projects.update";
/// Archive an active project; new tasks are then rejected (controller only).
pub const PROJECTS_ARCHIVE: &str = "projects.archive";
/// Restore an archived project (controller only).
pub const PROJECTS_RESTORE: &str = "projects.restore";
/// Local-only: permanently delete a project; tasks keep history, items cascade.
pub const PROJECTS_DELETE: &str = "projects.delete";
/// List tasks attributed to a project.
pub const PROJECTS_TASKS: &str = "projects.tasks";
/// List a project's attribution rows, optionally filtered by kind.
pub const PROJECTS_ITEMS: &str = "projects.items";
/// One project overview: aggregate, tasks, attributed items, memories, counts.
pub const PROJECTS_OVERVIEW: &str = "projects.overview";

/// Extract a reviewable skill draft from a Done task (controller, local).
pub const SKILLS_EXTRACT: &str = "skills.extract";
/// List skill versions in a workspace, optionally filtered by state.
pub const SKILLS_LIST: &str = "skills.list";
/// Read one skill version.
pub const SKILLS_GET: &str = "skills.get";
/// Replace draft skill content (controller, local).
pub const SKILLS_UPDATE: &str = "skills.update";
/// Activate a draft, archiving the prior active version (controller, local).
pub const SKILLS_ACTIVATE: &str = "skills.activate";
/// Fork the next draft version of a skill lineage (controller, local).
pub const SKILLS_NEW_VERSION: &str = "skills.new_version";
/// Archive a draft or active skill version (controller, local).
pub const SKILLS_ARCHIVE: &str = "skills.archive";
/// Create a guided task from an active reviewed skill (controller).
///
/// Prompt-guided reuse only: the skill steps enter the task goal as text and
/// normal policy/approvals still apply. This is not a deterministic replay.
pub const SKILLS_REUSE: &str = "skills.reuse";

pub const MEMORY_LIST: &str = "memory.list";
pub const MEMORY_SEARCH: &str = "memory.search";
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
pub const COST_SUMMARY: &str = "cost.summary";
/// Read the workspace cost budget and its current usage.
pub const COST_BUDGET_GET: &str = "cost.budget.get";
/// Local-only: replace the workspace cost budget.
pub const COST_BUDGET_SET: &str = "cost.budget.set";
/// Local-only: write the cost summary to a local CSV or JSON file.
pub const COST_EXPORT: &str = "cost.export";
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

/// Read the first-run onboarding checklist (workspace scoped).
pub const ONBOARDING_STATUS: &str = "onboarding.status";
/// Record the first-run start timestamp once (idempotent).
pub const ONBOARDING_START: &str = "onboarding.start";
/// Mark first-run onboarding complete once the required steps are ready.
pub const ONBOARDING_COMPLETE: &str = "onboarding.complete";

pub const SYNC_SUBSCRIBE: &str = "sync.subscribe";
pub const SYNC_SINCE: &str = "sync.since";
pub const SYNC_STATUS: &str = "sync.status";

/// Read the single-controller state for a workspace.
pub const CONTROL_STATUS: &str = "control.status";
/// Take control when local, or when the current controller is stale.
pub const CONTROL_TAKE_OVER: &str = "control.take_over";

pub const PAIRING_CREATE: &str = "pairing.create";
pub const PAIRING_CLAIM: &str = "pairing.claim";
pub const PAIRING_STATUS: &str = "pairing.status";
pub const PAIRING_REVOKE: &str = "pairing.revoke";

pub const WATCHDOG_STATUS: &str = "watchdog.status";
pub const WATCHDOG_TICK: &str = "watchdog.tick";
pub const WATCHDOG_ASK: &str = "watchdog.ask";
pub const WATCHDOG_RULES_PROPOSE: &str = "watchdog.rules.propose";
pub const WATCHDOG_RULES_APPLY: &str = "watchdog.rules.apply";
/// Explain why a task is stuck, failed, waiting or done.
pub const WATCHDOG_DIAGNOSE: &str = "watchdog.diagnose";
pub const SERVER_HEALTH: &str = "server.health";
pub const SERVER_INFO: &str = "server.info";
/// Aggregated control-plane health center snapshot.
pub const HEALTH_STATUS: &str = "health.status";
/// Bounded connectivity/configuration probe for one health target.
pub const HEALTH_TEST: &str = "health.test";
/// Local-only: write a redacted diagnostics bundle JSON file.
pub const DIAGNOSTICS_EXPORT: &str = "diagnostics.export";
/// Read the local-first privacy/compliance posture.
pub const PRIVACY_STATUS: &str = "privacy.status";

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
