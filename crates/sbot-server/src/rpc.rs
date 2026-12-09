//! JSON-RPC method dispatch for the SBOT control plane.
//!
//! The dispatcher is transport agnostic: both `POST /rpc` and WebSocket request
//! frames call [`dispatch`]. Capability and local-only policy is enforced here
//! before the store or engine is touched.

use std::collections::HashMap;
use std::io::Write as _;
use std::net::{IpAddr, SocketAddr};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use chrono::{Datelike, Days, NaiveTime, Utc};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use url::Url;

use crate::outbox::{OutboxPayload, enqueue_outbox};
use sbot_channels::OutboundMessage;
use sbot_domain::{
    ApprovalDecision, ApprovalDelegation, ApprovalId, ContextPack, ContextPackId, ContextPackState,
    ContextSource, ContextSourceKind, DelegationId, DelegationScope, DelegationState, Device,
    DeviceStatus, DomainError, EmailDraft, EmailDraftId, EmailDraftState, Feedback, FeedbackId,
    FeedbackKind, FeedbackState, MemberStatus, Memory, MemoryId, MemoryKind, MemoryScope,
    MemorySource, MemoryState, MemoryTier, Notification, NotificationCategory, NotificationId,
    NotificationState, Priority, Project, ProjectId, ProjectStatus, RiskLevel, Sensitivity,
    SkillId, Subscription, SubscriptionId, SubscriptionState, TaskId, Watch, WatchId, Workspace,
    WorkspaceId, WorkspaceMember,
};
use sbot_engine::{
    AttentionGate, BotView, CreateBotRequest, CreateTaskRequest, EngineError, TaskDetail,
    UpdateBotRequest, build_brief, group_inbox,
};
use sbot_memory::archive::{
    ArchiveError, ExportOptions, ImportMode, ImportOptions, MemoryArchiveService,
};
use sbot_memory::{Candidate, MemoryError, MemoryService, MemorySettings, StoreMemoryRepository};
use sbot_protocol::params::*;
use sbot_protocol::{
    INVALID_PARAMS, INVALID_REQUEST, JSONRPC_VERSION, METHOD_NOT_FOUND, Request, Response,
    RpcError, app_codes, methods,
};
use sbot_store::{OutboxCancelOutcome, StoreError};

use crate::auth::AuthContext;
use crate::pairing::PairingError;
use crate::server::{ServerState, auth_error};

/// Dispatch one JSON-RPC request. The response always carries the request id.
pub async fn dispatch(
    state: &ServerState,
    mut context: AuthContext,
    mut request: Request,
) -> Response {
    if request.jsonrpc != JSONRPC_VERSION {
        return Response::failure(
            request.id,
            RpcError::new(INVALID_REQUEST, "invalid_request"),
        );
    }

    // Paired clients refresh liveness and role on every authenticated RPC so
    // stale-controller takeover and demotion apply to live WebSocket sessions.
    state.authorizer.touch(&mut context);

    if let Err(error) = authorize_method(&context, &request.method) {
        return Response::failure(request.id, error);
    }

    // A capability token is bound to one workspace. Injecting the bound id here
    // keeps every method scoped without each handler having to remember it;
    // local callers carry no binding and stay unrestricted.
    if let Some(workspace_id) = context.workspace_id
        && let Err(error) = bind_request_workspace(&mut request, workspace_id)
    {
        return Response::failure(request.id, error);
    }

    // Id-bearing params (task.get, approval.respond, ...) must not reach a
    // resource owned by another workspace. Local callers carry no binding.
    if let Err(error) = enforce_id_scope(state, &context, &request).await {
        return Response::failure(request.id, error);
    }

    match handle(state, &context, &request).await {
        Ok(result) => Response::success(request.id, result),
        Err(error) => Response::failure(request.id, error),
    }
}

/// Point a request at the token's workspace, or deny a conflicting explicit
/// workspace. Non-object params are left untouched for the handler to reject.
fn bind_request_workspace(
    request: &mut Request,
    workspace_id: WorkspaceId,
) -> Result<(), RpcError> {
    if request.params.is_null() {
        request.params = json!({ "workspace_id": workspace_id });
        return Ok(());
    }
    let Value::Object(map) = &mut request.params else {
        return Ok(());
    };
    match map.get("workspace_id") {
        None | Some(Value::Null) => {
            map.insert("workspace_id".to_owned(), json!(workspace_id));
        }
        Some(Value::String(requested)) if requested != &workspace_id.to_string() => {
            return Err(
                RpcError::new(app_codes::POLICY_DENIED, "workspace_scope_denied").with_data(
                    json!({
                        "token_workspace": workspace_id,
                        "requested": requested,
                    }),
                ),
            );
        }
        Some(_) => {}
    }
    Ok(())
}

/// Read a string param and parse it as the expected domain id. Absent or
/// malformed values are ignored so the handler can reject them normally.
fn id_param<T: std::str::FromStr>(map: &serde_json::Map<String, Value>, key: &str) -> Option<T> {
    map.get(key)
        .and_then(Value::as_str)
        .and_then(|value| value.parse().ok())
}

/// Reject a resource that belongs to a workspace other than the token's.
fn ensure_workspace_scope(
    token_workspace: WorkspaceId,
    resource_workspace: WorkspaceId,
) -> Result<(), RpcError> {
    if token_workspace == resource_workspace {
        return Ok(());
    }
    Err(
        RpcError::new(app_codes::POLICY_DENIED, "workspace_scope_denied").with_data(json!({
            "token_workspace": token_workspace,
            "requested": resource_workspace,
        })),
    )
}

/// Deny id-bearing params that point at another workspace. Missing resources
/// fall through to the handler's own not_found path.
async fn enforce_id_scope(
    state: &ServerState,
    context: &AuthContext,
    request: &Request,
) -> Result<(), RpcError> {
    let Some(bound) = context.workspace_id else {
        return Ok(());
    };
    let Value::Object(map) = &request.params else {
        return Ok(());
    };

    if let Some(id) = id_param::<TaskId>(map, "task_id")
        && let Some(task) = state.store.get_task(id).await.map_err(store_error)?
    {
        ensure_workspace_scope(bound, task.workspace_id)?;
    }
    if let Some(id) = id_param::<ApprovalId>(map, "approval_id")
        && let Some(approval) = state.store.get_approval(id).await.map_err(store_error)?
    {
        ensure_workspace_scope(bound, approval.workspace_id)?;
    }
    if let Some(id) = id_param::<sbot_domain::MemoryId>(map, "memory_id")
        && let Some(memory) = state.store.get_memory(id).await.map_err(store_error)?
    {
        ensure_workspace_scope(bound, memory.workspace_id)?;
    }
    if let Some(id) = id_param::<sbot_domain::DeviceId>(map, "device_id")
        && let Some(device) = state.store.get_device(id).await.map_err(store_error)?
    {
        ensure_workspace_scope(bound, device.workspace_id)?;
    }
    if let Some(id) = id_param::<ContextPackId>(map, "context_pack_id")
        && let Some(pack) = state
            .store
            .get_context_pack(id)
            .await
            .map_err(store_error)?
    {
        ensure_workspace_scope(bound, pack.workspace_id)?;
    }
    if let Some(id) = id_param::<EmailDraftId>(map, "draft_id")
        && let Some(draft) = state.store.get_email_draft(id).await.map_err(store_error)?
    {
        ensure_workspace_scope(bound, draft.workspace_id)?;
    }
    if let Some(id) = id_param::<FeedbackId>(map, "feedback_id")
        && let Some(feedback) = state.store.get_feedback(id).await.map_err(store_error)?
    {
        ensure_workspace_scope(bound, feedback.workspace_id)?;
    }
    if let Some(id) = id_param::<SubscriptionId>(map, "subscription_id")
        && let Some(subscription) = state
            .store
            .get_subscription(id)
            .await
            .map_err(store_error)?
    {
        ensure_workspace_scope(bound, subscription.workspace_id)?;
    }
    if let Some(id) = id_param::<WatchId>(map, "watch_id")
        && let Some(watch) = state.store.get_watch(id).await.map_err(store_error)?
    {
        ensure_workspace_scope(bound, watch.workspace_id)?;
    }
    if let Some(id) = id_param::<ProjectId>(map, "project_id")
        && let Some(project) = state.store.get_project(id).await.map_err(store_error)?
    {
        ensure_workspace_scope(bound, project.workspace_id)?;
    }
    if let Some(id) = id_param::<sbot_domain::ThreadId>(map, "thread_id")
        && let Some(thread) = state.store.get_thread(id).await.map_err(store_error)?
    {
        ensure_workspace_scope(bound, thread.workspace_id)?;
    }
    if let Some(id) = id_param::<SkillId>(map, "skill_id")
        && let Some(skill) = state.store.get_skill(id).await.map_err(store_error)?
    {
        ensure_workspace_scope(bound, skill.workspace_id)?;
    }
    if let Some(id) = id_param::<sbot_domain::BotId>(map, "bot_id")
        && let Some(bot) = state.store.get_bot(id).await.map_err(store_error)?
    {
        ensure_workspace_scope(bound, bot.workspace_id)?;
    }
    Ok(())
}

fn authorize_method(context: &AuthContext, method: &str) -> Result<(), RpcError> {
    if let Some(capability) = required_capability(method) {
        require(context, capability)?;
    }
    if is_local_only(method) {
        local_only(context)?;
    }
    // Role is an additional gate: viewers may read but not mutate. The public
    // pairing-claim context is exempt because it has no role yet.
    if requires_controller(method) && !context.is_controller() && !context.is_public() {
        return Err(not_controller());
    }
    Ok(())
}

fn required_capability(method: &str) -> Option<&'static str> {
    match method {
        methods::WORKSPACE_LIST
        | methods::TASK_LIST
        | methods::TASK_GET
        | methods::TASK_TRACE
        | methods::APPROVAL_LIST
        | methods::MEMBER_LIST
        | methods::DELEGATION_LIST
        | methods::NOTIFICATION_LIST
        | methods::NOTIFICATION_ACK
        | methods::NOTIFICATION_SNOOZE
        | methods::INBOX_SUMMARY
        | methods::BRIEF_GET
        | methods::AUDIT_LIST
        | methods::AUDIT_VERIFY
        | methods::POLICY_PREVIEW
        | methods::CONTEXT_PACK_LIST
        | methods::CONTEXT_PACK_GET
        | methods::SYNC_SUBSCRIBE
        | methods::SYNC_SINCE
        | methods::SYNC_STATUS
        | methods::WATCHDOG_STATUS
        | methods::WATCHDOG_DIAGNOSE
        | methods::PRIVACY_STATUS
        | methods::HEALTH_STATUS
        | methods::HEALTH_TEST
        | methods::FEEDBACK_LIST
        | methods::SUBSCRIPTIONS_LIST
        | methods::THREADS_GET
        | methods::WATCHES_LIST
        | methods::WATCHES_TEST
        | methods::WATCHES_HITS
        | methods::PROJECTS_LIST
        | methods::PROJECTS_GET
        | methods::PROJECTS_TASKS
        | methods::PROJECTS_ITEMS
        | methods::PROJECTS_OVERVIEW
        | methods::SKILLS_LIST
        | methods::SKILLS_GET
        | methods::BOT_LIST
        | methods::BOT_GET
        | methods::BOT_BINDINGS_LIST
        | methods::BOT_THREADS
        | methods::THREADS_SUBSCRIBERS => Some("task.read"),
        methods::BOT_CREATE
        | methods::BOT_MESSAGE
        | methods::BOT_SET_DEFAULT
        | methods::BOT_UPDATE
        | methods::BOT_MARK_READ
        | methods::BOT_BIND
        | methods::BOT_UNBIND
        | methods::TASK_SUBSCRIBE
        | methods::TASK_UNSUBSCRIBE
        | methods::TASK_CREATE
        | methods::TASK_SEND
        | methods::TASK_PAUSE
        | methods::TASK_RESUME
        | methods::TASK_MIGRATE
        | methods::TASK_RETRY
        | methods::FEEDBACK_CREATE
        | methods::FEEDBACK_UPDATE
        | methods::FEEDBACK_PROCESS
        | methods::SUBSCRIPTIONS_CREATE
        | methods::SUBSCRIPTIONS_UPDATE
        | methods::SUBSCRIPTIONS_DELETE
        | methods::WATCHES_CREATE
        | methods::WATCHES_UPDATE
        | methods::WATCHES_DELETE
        | methods::WATCHES_HIT_FEEDBACK
        | methods::PROJECTS_CREATE
        | methods::PROJECTS_UPDATE
        | methods::PROJECTS_ARCHIVE
        | methods::PROJECTS_RESTORE
        | methods::PROJECTS_DELETE
        | methods::SKILLS_EXTRACT
        | methods::SKILLS_UPDATE
        | methods::SKILLS_ACTIVATE
        | methods::SKILLS_NEW_VERSION
        | methods::SKILLS_ARCHIVE
        | methods::SKILLS_REUSE
        | methods::EMAIL_DRAFT_CANCEL => Some("task.write"),
        methods::TASK_STOP | methods::TASK_STOP_ALL => Some("task.stop"),
        methods::APPROVAL_RESPOND | methods::APPROVAL_BATCH_RESPOND => Some("approval.respond"),
        methods::RECEIPT_GET | methods::COST_SUMMARY | methods::COST_BUDGET_GET => {
            Some("receipt.read")
        }
        methods::RECEIPT_UNDO => Some("receipt.undo"),
        methods::DEVICE_LIST | methods::DEVICE_EXECUTORS => Some("device.read"),
        methods::DEVICE_QUOTAS_SET | methods::DEVICE_ENROLL_TICKET => Some("device.write"),
        methods::WATCHDOG_TICK | methods::WATCHDOG_ASK => Some("task.write"),
        methods::WATCHDOG_RULES_PROPOSE
        | methods::WATCHDOG_RULES_APPLY
        | methods::MODEL_PROVIDER_SAVE
        | methods::MODEL_PROVIDER_DELETE
        | methods::MODEL_PROVIDER_SET_ENABLED
        | methods::MODEL_PROVIDER_REORDER
        | methods::MODEL_PROVIDER_TEST
        | methods::MODEL_CATALOG_FETCH
        | methods::MODEL_ROLE_SET => Some("settings.write"),
        methods::EMAIL_DRAFT_LIST => Some("task.read"),
        methods::MEMORY_LIST
        | methods::MEMORY_SEARCH
        | methods::MEMORY_VERSIONS
        | methods::MEMORY_CONFLICTS
        | methods::MEMORY_EPISODES => Some("memory.read"),
        methods::SETTINGS_GET | methods::MODEL_GATEWAY_GET => Some("settings.read"),
        methods::ONBOARDING_STATUS => Some("task.read"),
        methods::ONBOARDING_START | methods::ONBOARDING_COMPLETE => Some("task.write"),
        _ => None,
    }
}

fn requires_controller(method: &str) -> bool {
    matches!(
        method,
        methods::BOT_CREATE
            | methods::BOT_MESSAGE
            | methods::BOT_SET_DEFAULT
            | methods::BOT_UPDATE
            | methods::BOT_BIND
            | methods::BOT_UNBIND
            | methods::TASK_SUBSCRIBE
            | methods::TASK_UNSUBSCRIBE
            | methods::TASK_CREATE
            | methods::TASK_SEND
            | methods::TASK_STOP
            | methods::TASK_STOP_ALL
            | methods::TASK_PAUSE
            | methods::TASK_RESUME
            | methods::TASK_MIGRATE
            | methods::TASK_RETRY
            | methods::FEEDBACK_CREATE
            | methods::FEEDBACK_UPDATE
            | methods::FEEDBACK_PROCESS
            | methods::SUBSCRIPTIONS_CREATE
            | methods::SUBSCRIPTIONS_UPDATE
            | methods::SUBSCRIPTIONS_DELETE
            | methods::WATCHES_CREATE
            | methods::WATCHES_UPDATE
            | methods::WATCHES_DELETE
            | methods::WATCHES_HIT_FEEDBACK
            | methods::PROJECTS_CREATE
            | methods::PROJECTS_UPDATE
            | methods::PROJECTS_ARCHIVE
            | methods::PROJECTS_RESTORE
            | methods::PROJECTS_DELETE
            | methods::SKILLS_EXTRACT
            | methods::SKILLS_UPDATE
            | methods::SKILLS_ACTIVATE
            | methods::SKILLS_NEW_VERSION
            | methods::SKILLS_ARCHIVE
            | methods::SKILLS_REUSE
            | methods::APPROVAL_RESPOND
            | methods::APPROVAL_BATCH_RESPOND
            | methods::APPROVAL_SECOND_CODE
            | methods::RECEIPT_UNDO
            | methods::MEMORY_CREATE
            | methods::MEMORY_UPDATE
            | methods::MEMORY_DELETE
            | methods::MEMORY_PROMOTE
            | methods::MEMORY_ROLLBACK
            | methods::MEMORY_REVIEW
            | methods::MEMORY_IMPORT
            | methods::CONTEXT_PACK_CREATE
            | methods::CONTEXT_PACK_UPDATE
            | methods::CONTEXT_PACK_DELETE
            | methods::MEMBER_INVITE
            | methods::MEMBER_REVOKE
            | methods::DELEGATION_CREATE
            | methods::DELEGATION_REVOKE
            | methods::SETTINGS_UPDATE
            | methods::MODEL_PROVIDER_SAVE
            | methods::MODEL_PROVIDER_DELETE
            | methods::MODEL_PROVIDER_SET_ENABLED
            | methods::MODEL_PROVIDER_REORDER
            | methods::MODEL_PROVIDER_TEST
            | methods::MODEL_CATALOG_FETCH
            | methods::MODEL_ROLE_SET
            | methods::ONBOARDING_START
            | methods::ONBOARDING_COMPLETE
            | methods::PAIRING_CREATE
            | methods::PAIRING_CLAIM
            | methods::PAIRING_REVOKE
            | methods::DEVICE_REGISTER
            | methods::DEVICE_HEARTBEAT
            | methods::DEVICE_REVOKE
            | methods::DEVICE_ENROLL_TICKET
            | methods::DEVICE_QUOTAS_SET
            | methods::EMAIL_DRAFT_CREATE
            | methods::EMAIL_DRAFT_SUBMIT
            | methods::EMAIL_DRAFT_APPROVE
            | methods::EMAIL_DRAFT_REJECT
            | methods::EMAIL_DRAFT_CANCEL
            | methods::TASK_EXPORT
            | methods::TASK_PURGE
            | methods::WORKSPACE_EXPORT
            | methods::WORKSPACE_PURGE
            | methods::COST_BUDGET_SET
            | methods::COST_EXPORT
            | methods::DIAGNOSTICS_EXPORT
            | methods::AUDIT_EXPORT
            | methods::AUDIT_PRUNE
    )
}

fn is_local_only(method: &str) -> bool {
    matches!(
        method,
        methods::TASK_EXPORT
            | methods::TASK_PURGE
            | methods::BOT_DELETE
            | methods::WORKSPACE_EXPORT
            | methods::WORKSPACE_PURGE
            | methods::APPROVAL_SECOND_CODE
            | methods::MEMBER_INVITE
            | methods::MEMBER_REVOKE
            | methods::DELEGATION_CREATE
            | methods::DELEGATION_REVOKE
            | methods::DEVICE_REVOKE
            | methods::DEVICE_ENROLL_TICKET
            | methods::WATCHDOG_TICK
            | methods::WATCHDOG_RULES_PROPOSE
            | methods::WATCHDOG_RULES_APPLY
            | methods::MEMORY_CREATE
            | methods::MEMORY_UPDATE
            | methods::MEMORY_DELETE
            | methods::MEMORY_PROMOTE
            | methods::MEMORY_ROLLBACK
            | methods::MEMORY_REVIEW
            | methods::MEMORY_EXPORT
            | methods::MEMORY_IMPORT
            | methods::FEEDBACK_UPDATE
            | methods::FEEDBACK_PROCESS
            | methods::SUBSCRIPTIONS_UPDATE
            | methods::SUBSCRIPTIONS_DELETE
            | methods::WATCHES_CREATE
            | methods::WATCHES_UPDATE
            | methods::WATCHES_DELETE
            | methods::WATCHES_HIT_FEEDBACK
            | methods::PROJECTS_DELETE
            | methods::SKILLS_EXTRACT
            | methods::SKILLS_UPDATE
            | methods::SKILLS_ACTIVATE
            | methods::SKILLS_NEW_VERSION
            | methods::SKILLS_ARCHIVE
            | methods::CONTEXT_PACK_CREATE
            | methods::CONTEXT_PACK_UPDATE
            | methods::CONTEXT_PACK_DELETE
            | methods::COST_BUDGET_SET
            | methods::COST_EXPORT
            | methods::DIAGNOSTICS_EXPORT
            | methods::AUDIT_EXPORT
            | methods::AUDIT_PRUNE
            | methods::SETTINGS_UPDATE
            | methods::MODEL_PROVIDER_SAVE
            | methods::MODEL_PROVIDER_DELETE
            | methods::MODEL_PROVIDER_SET_ENABLED
            | methods::MODEL_PROVIDER_REORDER
            | methods::MODEL_PROVIDER_TEST
            | methods::MODEL_CATALOG_FETCH
            | methods::MODEL_ROLE_SET
            | methods::PAIRING_CREATE
            | methods::PAIRING_REVOKE
    )
}

fn not_controller() -> RpcError {
    RpcError::new(app_codes::NOT_CONTROLLER, "not_controller")
}

fn require(context: &AuthContext, capability: &str) -> Result<(), RpcError> {
    context.require(capability).map_err(auth_error)
}

fn local_only(context: &AuthContext) -> Result<(), RpcError> {
    context.require_local().map_err(auth_error)
}

/// Clamp a requested risk to the capability token's ceiling. Local contexts
/// carry no ceiling and are unrestricted. Expired tokens are rejected before
/// dispatch (re-pairing is required); the ceiling never refreshes silently.
fn enforce_risk_ceiling(context: &AuthContext, risk: RiskLevel) -> Result<(), RpcError> {
    if let Some(max) = context.max_risk
        && risk > max
    {
        return Err(
            RpcError::new(app_codes::POLICY_DENIED, "risk_ceiling_exceeded").with_data(json!({
                "requested": risk.as_str(),
                "max": max.as_str(),
            })),
        );
    }
    Ok(())
}

/// Apply the token ceiling to an approval decision and reject approvals from
/// another workspace. Rejections never raise risk and stay allowed otherwise;
/// approve/modify decisions are capped at the approval's risk.
async fn enforce_approval_risk(
    state: &ServerState,
    context: &AuthContext,
    approval_id: ApprovalId,
    decision: &ApprovalDecision,
) -> Result<(), RpcError> {
    let Some(approval) = state
        .store
        .get_approval(approval_id)
        .await
        .map_err(store_error)?
    else {
        return Ok(());
    };
    if let Some(bound) = context.workspace_id {
        ensure_workspace_scope(bound, approval.workspace_id)?;
    }
    if !matches!(
        decision,
        ApprovalDecision::Approve | ApprovalDecision::ModifyApprove { .. }
    ) {
        return Ok(());
    }
    enforce_risk_ceiling(context, approval.risk)
}

async fn handle(
    state: &ServerState,
    context: &AuthContext,
    request: &Request,
) -> Result<Value, RpcError> {
    match request.method.as_str() {
        methods::WORKSPACE_LIST => {
            let _: WorkspaceListParams = parse_params(request)?;
            let mut workspaces = state.store.list_workspaces().await.map_err(store_error)?;
            // A bound token only sees the workspace it can actually use.
            if let Some(bound) = context.workspace_id {
                workspaces.retain(|workspace| workspace.id == bound);
            }
            encode(WorkspaceListResult { workspaces })
        }
        methods::WORKSPACE_EXPORT => {
            let params: WorkspaceExportParams = parse_params(request)?;
            let workspace = state
                .store
                .get_workspace(params.workspace_id)
                .await
                .map_err(store_error)?
                .ok_or_else(|| RpcError::new(app_codes::NOT_FOUND, "not_found"))?;
            let path = validate_export_path(&params.path)?;
            let generated_at = Utc::now();
            let manifest = build_workspace_manifest(state, workspace, generated_at).await?;
            let bytes = serde_json::to_vec_pretty(&manifest)
                .map_err(|_| RpcError::new(app_codes::INTERNAL, "internal_error"))?;
            write_export_atomic(&path, &bytes).map_err(|error| {
                tracing::warn!(kind = ?error.kind(), "workspace export write failed");
                RpcError::new(app_codes::INTERNAL, "workspace_export_write_failed")
            })?;
            let path_text = path.to_string_lossy().into_owned();
            if let Err(error) = state
                .store
                .append_audit(
                    params.workspace_id,
                    "local",
                    "workspace_exported",
                    &path_text,
                    json!({"path": path_text, "bytes": bytes.len() as u64}),
                )
                .await
            {
                tracing::warn!(error = %error, "failed to record the workspace export audit entry");
            }
            encode(WorkspaceExportResult {
                path: path_text,
                bytes: bytes.len() as u64,
                generated_at,
                counts: manifest.counts,
            })
        }
        methods::WORKSPACE_PURGE => {
            let params: WorkspacePurgeParams = parse_params(request)?;
            let workspace = state
                .store
                .get_workspace(params.workspace_id)
                .await
                .map_err(store_error)?
                .ok_or_else(|| RpcError::new(app_codes::NOT_FOUND, "not_found"))?;
            // Exact, case-sensitive name match: an id alone is too easy to
            // copy from logs, and trimming would hide accidental whitespace.
            if params.confirm_name != workspace.name {
                return Err(RpcError::new(
                    app_codes::BAD_PARAMS,
                    "confirmation_mismatch",
                ));
            }
            let report = state
                .store
                .purge_workspace(params.workspace_id)
                .await
                .map_err(|error| match error {
                    StoreError::Conflict(_) => {
                        RpcError::new(app_codes::CONFLICT, "workspace_has_non_terminal_tasks")
                            .with_data(json!({"hint": "stop every task in the workspace first"}))
                    }
                    other => store_error(other),
                })?;

            // The purged workspace's own audit chain is gone. Record the
            // deletion in a surviving workspace: the fresh replacement when
            // the purge emptied the database, otherwise the oldest survivor.
            let audit_workspace = match report.new_default_workspace {
                Some(workspace_id) => Some(workspace_id),
                None => state
                    .store
                    .list_workspaces()
                    .await
                    .ok()
                    .and_then(|workspaces| workspaces.first().map(|workspace| workspace.id)),
            };
            match audit_workspace {
                Some(workspace_id) => {
                    if let Err(error) = state
                        .store
                        .append_audit(
                            workspace_id,
                            "local",
                            "workspace_purged",
                            &params.workspace_id.to_string(),
                            json!({
                                "tasks": report.tasks,
                                "runs": report.runs,
                                "approvals": report.approvals,
                                "artifacts": report.artifacts,
                                "receipts": report.receipts,
                                "memories": report.memories,
                                "context_packs": report.context_packs,
                                "channels": report.channels,
                                "devices": report.devices,
                                "events": report.events,
                                "audit_entries": report.audit_entries,
                            }),
                        )
                        .await
                    {
                        tracing::error!(error = %error, "failed to record the workspace purge audit entry");
                    }
                }
                None => {
                    tracing::warn!(
                        workspace_id = %params.workspace_id,
                        "workspace purge left no workspace for the audit entry"
                    );
                }
            }
            encode(WorkspacePurgeReport {
                workspace_id: report.workspace_id,
                name: report.name,
                tasks: report.tasks,
                runs: report.runs,
                approvals: report.approvals,
                artifacts: report.artifacts,
                receipts: report.receipts,
                memories: report.memories,
                context_packs: report.context_packs,
                channels: report.channels,
                devices: report.devices,
                events: report.events,
                audit_entries: report.audit_entries,
                new_default_workspace: report.new_default_workspace,
            })
        }
        methods::BOT_CREATE => {
            let params: BotCreateParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let bot = state
                .engine
                .create_bot(CreateBotRequest {
                    workspace_id: Some(workspace_id),
                    name: params.name,
                    instructions: params.instructions,
                    model: params.model,
                    worker_model: params.worker_model,
                })
                .await
                .map_err(engine_error)?;
            encode(BotCreateResult { bot })
        }
        methods::BOT_LIST => {
            let params: BotListParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let bots = state
                .engine
                .list_bots(Some(workspace_id))
                .await
                .map_err(engine_error)?;
            let conversations = state
                .engine
                .list_bot_conversations(Some(workspace_id))
                .await
                .map_err(engine_error)?;
            encode(BotListResult {
                bots,
                conversations,
            })
        }
        methods::BOT_UPDATE => {
            let params: BotUpdateParams = parse_params(request)?;
            let bot = state
                .store
                .get_bot(params.bot_id)
                .await
                .map_err(store_error)?
                .ok_or_else(|| RpcError::new(app_codes::NOT_FOUND, "bot_not_found"))?;
            if let Some(bound) = context.workspace_id {
                ensure_workspace_scope(bound, bot.workspace_id)?;
            }
            let bot = state
                .engine
                .update_bot(UpdateBotRequest {
                    bot_id: params.bot_id,
                    name: params.name,
                    instructions: params.instructions,
                    model: params.model,
                    worker_model: params.worker_model,
                    reasoning_effort: params.reasoning_effort,
                    approval_mode: params.approval_mode,
                })
                .await
                .map_err(engine_error)?;
            encode(BotUpdateResult { bot })
        }
        methods::BOT_MARK_READ => {
            let params: BotMarkReadParams = parse_params(request)?;
            let bot = state
                .store
                .get_bot(params.bot_id)
                .await
                .map_err(store_error)?
                .ok_or_else(|| RpcError::new(app_codes::NOT_FOUND, "bot_not_found"))?;
            if let Some(bound) = context.workspace_id {
                ensure_workspace_scope(bound, bot.workspace_id)?;
            }
            let read_state = state
                .engine
                .mark_bot_read(params.bot_id, params.message_id)
                .await
                .map_err(engine_error)?;
            encode(BotMarkReadResult {
                last_read_message_id: read_state.last_read_message_id,
                unread: read_state.unread,
            })
        }
        methods::BOT_DELETE => {
            let params: BotDeleteParams = parse_params(request)?;
            if !params.confirm {
                return Err(RpcError::new(
                    app_codes::BAD_PARAMS,
                    "confirmation_required",
                ));
            }
            let bot = state
                .store
                .get_bot(params.bot_id)
                .await
                .map_err(store_error)?
                .ok_or_else(|| RpcError::new(app_codes::NOT_FOUND, "bot_not_found"))?;
            if let Some(bound) = context.workspace_id {
                ensure_workspace_scope(bound, bot.workspace_id)?;
            }
            let deletion = state
                .engine
                .delete_bot(params.bot_id)
                .await
                .map_err(engine_error)?;
            encode(BotDeleteResult {
                bot_id: deletion.bot_id,
                promoted_default: deletion.promoted_default,
            })
        }
        methods::BOT_GET => {
            let params: BotIdParams = parse_params(request)?;
            let limit = params
                .limit
                .map(|limit| (limit as usize).clamp(1, sbot_store::BOT_MESSAGE_LIMIT_MAX));
            let view: BotView = state
                .engine
                .get_bot_page(params.bot_id, params.thread_id, params.before, limit)
                .await
                .map_err(engine_error)?;
            encode(BotGetResult {
                bot: view.bot,
                messages: view.messages,
                tasks: view.tasks,
                thinking: view.thinking,
                has_more: view.has_more,
                last_read_message_id: view.last_read_message_id,
                unread: view.unread,
            })
        }
        methods::BOT_MESSAGE => {
            let params: BotMessageParams = parse_params(request)?;
            let message = state
                .engine
                .send_bot_message(params.bot_id, params.content)
                .await
                .map_err(engine_error)?;
            encode(BotMessageResult { message })
        }
        methods::BOT_SET_DEFAULT => {
            let params: BotSetDefaultParams = parse_params(request)?;
            let bot = state
                .store
                .get_bot(params.bot_id)
                .await
                .map_err(store_error)?
                .ok_or_else(|| RpcError::new(app_codes::NOT_FOUND, "bot_not_found"))?;
            if let Some(bound) = context.workspace_id {
                ensure_workspace_scope(bound, bot.workspace_id)?;
            }
            let bot = state
                .engine
                .set_default_bot(params.bot_id)
                .await
                .map_err(engine_error)?;
            encode(BotCreateResult { bot })
        }
        methods::BOT_BIND => {
            let params: BotBindParams = parse_params(request)?;
            let bot = state
                .store
                .get_bot(params.bot_id)
                .await
                .map_err(store_error)?
                .ok_or_else(|| RpcError::new(app_codes::NOT_FOUND, "bot_not_found"))?;
            if let Some(bound) = context.workspace_id {
                ensure_workspace_scope(bound, bot.workspace_id)?;
            }
            let binding = state
                .engine
                .bind_bot(params.bot_id, params.channel_id, params.thread_id)
                .await
                .map_err(engine_error)?;
            encode(BotBindResult { binding })
        }
        methods::BOT_UNBIND => {
            let params: BotUnbindParams = parse_params(request)?;
            let bindings = state
                .engine
                .list_bot_bindings(context.workspace_id, None)
                .await
                .map_err(engine_error)?;
            if !bindings
                .iter()
                .any(|binding| binding.id == params.binding_id)
            {
                return Err(RpcError::new(app_codes::NOT_FOUND, "binding_not_found"));
            }
            let binding = state
                .engine
                .unbind_bot(params.binding_id)
                .await
                .map_err(engine_error)?;
            encode(BotBindResult { binding })
        }
        methods::BOT_BINDINGS_LIST => {
            let params: BotBindingsParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            if let Some(bound) = context.workspace_id {
                ensure_workspace_scope(bound, workspace_id)?;
            }
            let bindings = state
                .engine
                .list_bot_bindings(Some(workspace_id), params.bot_id)
                .await
                .map_err(engine_error)?;
            encode(BotBindingsResult { bindings })
        }
        methods::BOT_THREADS => {
            let params: BotThreadsParams = parse_params(request)?;
            let bot = state
                .store
                .get_bot(params.bot_id)
                .await
                .map_err(store_error)?
                .ok_or_else(|| RpcError::new(app_codes::NOT_FOUND, "bot_not_found"))?;
            if let Some(bound) = context.workspace_id {
                ensure_workspace_scope(bound, bot.workspace_id)?;
            }
            let threads = state
                .engine
                .list_bot_threads(params.bot_id)
                .await
                .map_err(engine_error)?;
            encode(BotThreadsResult { threads })
        }
        methods::TASK_SUBSCRIBE => {
            let params: TaskSubscribeParams = parse_params(request)?;
            let task = state
                .store
                .get_task(params.task_id)
                .await
                .map_err(store_error)?
                .ok_or_else(|| RpcError::new(app_codes::NOT_FOUND, "task_not_found"))?;
            if let Some(bound) = context.workspace_id {
                ensure_workspace_scope(bound, task.workspace_id)?;
            }
            let inserted = state
                .engine
                .subscribe_task(params.task_id, params.thread_id)
                .await
                .map_err(engine_error)?;
            encode(TaskSubscribeResult {
                task_id: params.task_id,
                thread_id: params.thread_id,
                inserted,
            })
        }
        methods::TASK_UNSUBSCRIBE => {
            let params: TaskSubscribeParams = parse_params(request)?;
            let task = state
                .store
                .get_task(params.task_id)
                .await
                .map_err(store_error)?
                .ok_or_else(|| RpcError::new(app_codes::NOT_FOUND, "task_not_found"))?;
            if let Some(bound) = context.workspace_id {
                ensure_workspace_scope(bound, task.workspace_id)?;
            }
            let removed = state
                .engine
                .unsubscribe_task(params.task_id, params.thread_id)
                .await
                .map_err(engine_error)?;
            encode(TaskUnsubscribeResult {
                task_id: params.task_id,
                thread_id: params.thread_id,
                removed,
            })
        }
        methods::THREADS_SUBSCRIBERS => {
            let params: ThreadSubscribersParams = parse_params(request)?;
            let thread = state
                .store
                .get_thread(params.thread_id)
                .await
                .map_err(store_error)?
                .ok_or_else(|| RpcError::new(app_codes::NOT_FOUND, "thread_not_found"))?;
            if let Some(bound) = context.workspace_id {
                ensure_workspace_scope(bound, thread.workspace_id)?;
            }
            let subscribers = state
                .engine
                .thread_subscribers(params.thread_id)
                .await
                .map_err(engine_error)?
                .into_iter()
                .map(|(task, kind)| ThreadSubscriberView {
                    task_id: task.id,
                    kind,
                    state: task.state,
                    title: task.title,
                    bot_id: task.bot_id,
                })
                .collect();
            encode(ThreadSubscribersResult { subscribers })
        }
        methods::TASK_CREATE => {
            let params: TaskCreateParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            // Project policy fills omitted values before the token ceiling is
            // checked, so a low-capability token cannot inherit a higher
            // project risk ceiling without being rejected.
            let project = match params.project_id {
                Some(project_id) => Some(
                    state
                        .store
                        .get_project(project_id)
                        .await
                        .map_err(store_error)?
                        .ok_or_else(|| RpcError::new(app_codes::NOT_FOUND, "project_not_found"))?,
                ),
                None => None,
            };
            if let Some(project) = &project
                && project.workspace_id != workspace_id
            {
                return Err(RpcError::new(app_codes::NOT_FOUND, "project_not_found"));
            }
            let risk = params
                .risk_ceiling
                .or_else(|| {
                    project
                        .as_ref()
                        .and_then(|project| project.policy.risk_ceiling)
                })
                .unwrap_or(state.engine.default_risk_ceiling());
            enforce_risk_ceiling(context, risk)?;
            let device = params
                .device
                .as_deref()
                .map(|value| value.parse::<sbot_domain::DeviceId>())
                .transpose()
                .map_err(|_| RpcError::new(app_codes::BAD_PARAMS, "invalid_device_id"))?;
            let created = state
                .engine
                .create_task(CreateTaskRequest {
                    scope: Vec::new(),
                    workspace_id: Some(workspace_id),
                    title: params.title,
                    input: params.input,
                    autonomy: params.autonomy,
                    risk_ceiling: params.risk_ceiling,
                    approval_mode: params.approval_mode,
                    idempotency_key: Some(
                        params
                            .idempotency_key
                            .unwrap_or_else(|| ulid::Ulid::new().to_string()),
                    ),
                    thread_id: None,
                    context_pack_id: params.context_pack_id,
                    project_id: params.project_id,
                    model: params.model,
                    device,
                    required_capabilities: params.required_capabilities,
                    memory_mode: params.memory_mode,
                    skill_id: None,
                    bot_id: None,
                })
                .await
                .map_err(engine_error)?;
            encode(TaskCreateResult {
                task: created.task,
                run: created.run,
            })
        }
        methods::TASK_SEND => {
            let params: TaskSendParams = parse_params(request)?;
            state
                .engine
                .send_task(params.task_id, params.message)
                .await
                .map_err(engine_error)?;
            Ok(json!({}))
        }
        methods::TASK_STOP => {
            let params: TaskIdParams = parse_params(request)?;
            let task = state
                .engine
                .stop_task(params.task_id)
                .await
                .map_err(engine_error)?;
            Ok(json!({ "task": task }))
        }
        methods::TASK_STOP_ALL => {
            let params: TaskStopAllParams = parse_params(request)?;
            let outcome = state
                .engine
                .stop_all_tasks(params.workspace_id)
                .await
                .map_err(engine_error)?;
            encode(TaskStopAllResult {
                stopped: outcome.stopped,
                failed: outcome
                    .failed
                    .into_iter()
                    .map(|failure| StopAllFailure {
                        task_id: failure.task_id,
                        error: failure.error,
                    })
                    .collect(),
            })
        }
        methods::TASK_PAUSE => {
            let params: TaskIdParams = parse_params(request)?;
            let task = state
                .engine
                .pause_task(params.task_id)
                .await
                .map_err(engine_error)?;
            Ok(json!({ "task": task }))
        }
        methods::TASK_RESUME => {
            let params: TaskIdParams = parse_params(request)?;
            let task = state
                .engine
                .resume_task(params.task_id)
                .await
                .map_err(engine_error)?;
            Ok(json!({ "task": task }))
        }
        methods::TASK_MIGRATE => {
            let params: TaskMigrateParams = parse_params(request)?;
            let task = state
                .engine
                .migrate_task(params.task_id, params.device_id)
                .await
                .map_err(engine_error)?;
            // The engine returns the task; the newest run is the migrated run
            // (or the task's existing run for the idempotent same-device path).
            let run = state
                .store
                .list_runs(task.id)
                .await
                .map_err(store_error)?
                .into_iter()
                .next_back()
                .ok_or_else(|| RpcError::new(app_codes::NOT_FOUND, "not_found"))?;
            encode(TaskCreateResult { task, run })
        }
        methods::TASK_RETRY => {
            let params: TaskIdParams = parse_params(request)?;
            let created = state
                .engine
                .retry_task(params.task_id)
                .await
                .map_err(engine_error)?;
            encode(TaskCreateResult {
                task: created.task,
                run: created.run,
            })
        }
        methods::TASK_LIST => {
            let params: TaskListParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let tasks = state
                .store
                .list_tasks(workspace_id, params.state, params.limit)
                .await
                .map_err(store_error)?;
            encode(TaskListResult { tasks })
        }
        methods::TASK_GET => {
            let params: TaskIdParams = parse_params(request)?;
            let detail = state
                .engine
                .task_detail(params.task_id)
                .await
                .map_err(engine_error)?;
            encode(TaskGetResult {
                task: detail.task,
                runs: detail.runs,
                artifacts: detail.artifacts,
                approvals: detail.approvals,
                receipt: detail.receipt,
                events: detail.events,
            })
        }
        methods::TASK_TRACE => {
            let params: TaskTraceParams = parse_params(request)?;
            let trace = state
                .engine
                .task_trace(params.task_id)
                .await
                .map_err(engine_error)?;
            let value = serde_json::to_value(trace)
                .map_err(|_| RpcError::new(app_codes::INTERNAL, "internal_error"))?;
            let result: TaskTraceResult = serde_json::from_value(value)
                .map_err(|_| RpcError::new(app_codes::INTERNAL, "internal_error"))?;
            encode(result)
        }
        methods::TASK_EXPORT => {
            let params: TaskExportParams = parse_params(request)?;
            let detail = state
                .engine
                .task_detail(params.task_id)
                .await
                .map_err(engine_error)?;
            let path = validate_export_path(&params.path)?;
            let generated_at = Utc::now();
            let format = params.format;
            let bytes = match format {
                TaskExportFormat::Markdown => render_task_markdown(&detail).into_bytes(),
                TaskExportFormat::Json => render_task_json(&detail, generated_at)?,
            };
            write_export_atomic(&path, &bytes).map_err(|error| {
                tracing::warn!(kind = ?error.kind(), "task export write failed");
                RpcError::new(app_codes::INTERNAL, "task_export_write_failed")
            })?;
            encode(TaskExportResult {
                path: path.to_string_lossy().into_owned(),
                bytes: bytes.len() as u64,
                format,
                generated_at,
            })
        }
        methods::TASK_PURGE => {
            let params: TaskPurgeParams = parse_params(request)?;
            if !params.confirm {
                return Err(RpcError::new(
                    app_codes::BAD_PARAMS,
                    "confirmation_required",
                ));
            }
            let task = state
                .store
                .get_task(params.task_id)
                .await
                .map_err(store_error)?
                .ok_or_else(|| RpcError::new(app_codes::NOT_FOUND, "not_found"))?;
            let workspace_id = task.workspace_id;
            let report =
                state
                    .store
                    .purge_task(params.task_id)
                    .await
                    .map_err(|error| match error {
                        StoreError::Conflict(_) => {
                            RpcError::new(app_codes::CONFLICT, "task_not_terminal")
                                .with_data(json!({"hint": "stop the task before purging"}))
                        }
                        other => store_error(other),
                    })?;
            let target = params.task_id.to_string();
            if let Err(error) = state
                .store
                .append_audit(
                    workspace_id,
                    "local",
                    "task_purged",
                    &target,
                    json!({
                        "task_id": report.task_id,
                        "runs": report.runs,
                        "approvals": report.approvals,
                        "artifacts": report.artifacts,
                        "receipts": report.receipts,
                        "events": report.events,
                        "notifications": report.notifications,
                    }),
                )
                .await
            {
                tracing::error!(error = %error, "failed to record the task purge audit entry");
            }
            encode(TaskPurgeReport {
                task_id: report.task_id,
                runs: report.runs,
                approvals: report.approvals,
                artifacts: report.artifacts,
                receipts: report.receipts,
                events: report.events,
                notifications: report.notifications,
            })
        }
        methods::APPROVAL_LIST => {
            let params: ApprovalListParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let mut approvals = state
                .store
                .list_approvals(workspace_id, params.state)
                .await
                .map_err(store_error)?;
            approvals.truncate(params.limit);
            encode(ApprovalListResult { approvals })
        }
        methods::APPROVAL_RESPOND => {
            let params: ApprovalRespondParams = parse_params(request)?;
            let ApprovalRespondParams {
                approval_id,
                decision,
                decided_by,
                second_code,
                delegation_id,
            } = params;
            enforce_approval_risk(state, context, approval_id, &decision).await?;
            let (delegation, decided_by) = resolve_approval_delegation(
                state,
                approval_id,
                delegation_id.as_deref(),
                decided_by,
            )
            .await?;
            let outcome = state
                .engine
                .respond_approval_delegated(
                    approval_id,
                    decision,
                    decided_by,
                    second_code,
                    delegation,
                )
                .await
                .map_err(engine_error)?;
            encode(ApprovalRespondResult {
                approval: outcome.approval,
                task: outcome.task,
            })
        }
        methods::APPROVAL_BATCH_RESPOND => {
            let params: ApprovalBatchRespondParams = parse_params(request)?;
            let mut results = Vec::new();
            let mut errors = Vec::new();
            for item in params.approvals {
                let ApprovalRespondParams {
                    approval_id,
                    decision,
                    decided_by,
                    second_code,
                    delegation_id,
                } = item;
                // R3 approvals require the local one-time second code and must
                // be confirmed individually; a batch must never approve them.
                match state.store.get_approval(approval_id).await {
                    Ok(Some(approval)) if approval.risk == RiskLevel::R3 => {
                        errors.push(format!(
                            "{}: high_risk_requires_individual_approval",
                            approval_id
                        ));
                        continue;
                    }
                    Ok(_) => {}
                    Err(error) => {
                        errors.push(format!("{}: {}", approval_id, store_error(error).message));
                        continue;
                    }
                }
                // A per-item ceiling violation must not abort the batch: record
                // it and keep responding to the remaining approvals.
                if let Err(error) =
                    enforce_approval_risk(state, context, approval_id, &decision).await
                {
                    errors.push(format!("{}: {}", approval_id, error.message));
                    continue;
                }
                let resolved = resolve_approval_delegation(
                    state,
                    approval_id,
                    delegation_id.as_deref(),
                    decided_by,
                )
                .await;
                match resolved {
                    Ok((delegation, decided_by)) => match state
                        .engine
                        .respond_approval_delegated(
                            approval_id,
                            decision,
                            decided_by,
                            second_code,
                            delegation,
                        )
                        .await
                    {
                        Ok(outcome) => results.push(ApprovalRespondResult {
                            approval: outcome.approval,
                            task: outcome.task,
                        }),
                        Err(error) => {
                            errors.push(format!("{}: {}", approval_id, engine_error(error).message))
                        }
                    },
                    Err(error) => errors.push(format!("{}: {}", approval_id, error.message)),
                }
            }
            encode(ApprovalBatchRespondResult { results, errors })
        }
        methods::APPROVAL_SECOND_CODE => {
            let params: ApprovalSecondCodeParams = parse_params(request)?;
            let second = state
                .engine
                .approval_second_code(params.approval_id)
                .await
                .map_err(engine_error)?;
            encode(ApprovalSecondCodeResult {
                code: second.code,
                expires_at: second.expires_at,
            })
        }
        methods::MEMBER_LIST => {
            let params: MemberListParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let members = state
                .store
                .list_members(workspace_id)
                .await
                .map_err(store_error)?;
            encode(MemberListResult { members })
        }
        methods::MEMBER_INVITE => {
            let params: MemberInviteParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let member = state
                .store
                .upsert_member(WorkspaceMember {
                    workspace_id,
                    user_id: params.user_id,
                    role: params.role,
                    status: MemberStatus::Active,
                    created_at: Utc::now(),
                })
                .await
                .map_err(store_error)?;
            encode(MemberInviteResult { member })
        }
        methods::MEMBER_REVOKE => {
            let params: MemberRevokeParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let member = state
                .store
                .set_member_status(workspace_id, &params.user_id, MemberStatus::Revoked)
                .await
                .map_err(store_error)?;
            encode(MemberRevokeResult { member })
        }
        methods::DELEGATION_LIST => {
            let params: DelegationListParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let delegations = state
                .store
                .list_delegations(workspace_id, params.include_inactive)
                .await
                .map_err(store_error)?;
            encode(DelegationListResult { delegations })
        }
        methods::DELEGATION_CREATE => {
            let params: DelegationCreateParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let delegation = state
                .store
                .create_delegation(ApprovalDelegation {
                    id: DelegationId::new(),
                    workspace_id,
                    from_user: params.from_user,
                    to_user: params.to_user,
                    scope: params.scope,
                    scope_ref: params.scope_ref,
                    state: DelegationState::Active,
                    expires_at: params.expires_at,
                    created_at: Utc::now(),
                })
                .await
                .map_err(store_error)?;
            encode(DelegationCreateResult { delegation })
        }
        methods::DELEGATION_REVOKE => {
            let params: DelegationRevokeParams = parse_params(request)?;
            let delegation = state
                .store
                .revoke_delegation(params.delegation_id)
                .await
                .map_err(store_error)?;
            encode(DelegationRevokeResult { delegation })
        }
        methods::RECEIPT_GET => {
            let params: ReceiptGetParams = parse_params(request)?;
            let receipt = state
                .store
                .get_receipt(params.task_id)
                .await
                .map_err(store_error)?;
            encode(ReceiptGetResult { receipt })
        }
        methods::RECEIPT_UNDO => {
            let params: ReceiptUndoParams = parse_params(request)?;
            let outcome = state
                .engine
                .undo_receipt(params.task_id, params.action_index)
                .await
                .map_err(engine_error)?;
            encode(ReceiptUndoResult {
                receipt: outcome.receipt,
                undone: outcome.undone,
                failures: outcome.failures,
            })
        }
        methods::NOTIFICATION_LIST => {
            let params: NotificationListParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let mut notifications = state
                .store
                .list_notifications(workspace_id, params.include_dismissed)
                .await
                .map_err(store_error)?;
            notifications.truncate(params.limit);
            encode(NotificationListResult { notifications })
        }
        methods::NOTIFICATION_ACK => {
            let params: NotificationAckParams = parse_params(request)?;
            state
                .store
                .update_notification_state(
                    params.notification_id,
                    sbot_domain::NotificationState::Read,
                )
                .await
                .map_err(store_error)?;
            Ok(json!({}))
        }
        methods::NOTIFICATION_SNOOZE => {
            let params: NotificationSnoozeParams = parse_params(request)?;
            state
                .store
                .snooze_notification(params.notification_id, params.until)
                .await
                .map_err(store_error)?;
            Ok(json!({}))
        }
        methods::INBOX_SUMMARY => {
            let params: InboxSummaryParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let notifications = state
                .store
                .list_notifications(workspace_id, false)
                .await
                .map_err(store_error)?;
            let groups = group_inbox(&notifications)
                .into_iter()
                .map(|group| InboxGroup {
                    category: group.category,
                    count: group.count,
                })
                .collect();
            let interruptions_today = state
                .store
                .count_interruptions_today(workspace_id, "local")
                .await
                .map_err(store_error)? as usize;
            let gate = AttentionGate::new(state.attention.clone());
            encode(InboxSummaryResult {
                groups,
                interruptions_today,
                interruption_budget: state.attention.budget_per_day,
                do_not_disturb: gate.in_dnd(Utc::now()),
            })
        }
        methods::BRIEF_GET => {
            let params: BriefParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let notifications = state
                .store
                .list_notifications(workspace_id, false)
                .await
                .map_err(store_error)?;
            let tasks = state
                .store
                .list_tasks(workspace_id, None, 200)
                .await
                .map_err(store_error)?;
            let mut cost_micros = 0u64;
            for task in tasks {
                if let Some(receipt) = state
                    .store
                    .get_receipt(task.id)
                    .await
                    .map_err(store_error)?
                {
                    cost_micros += receipt
                        .actions
                        .iter()
                        .map(|action| action.cost_micros)
                        .sum::<u64>();
                }
            }
            let brief = build_brief(&notifications, cost_micros, Utc::now());
            encode(BriefResult {
                generated_at: brief.generated_at,
                completed: brief.completed,
                pending_decisions: brief.pending_decisions,
                anomalies: brief.anomalies,
                cost_micros: brief.cost_micros,
                summary: brief.summary,
            })
        }
        methods::EMAIL_DRAFT_CREATE => {
            let params: EmailDraftCreateParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let to = params.to.trim().to_owned();
            let subject = params.subject.trim().to_owned();
            if !valid_email_header(&to) || !to.contains('@') {
                return Err(RpcError::new(app_codes::BAD_PARAMS, "invalid_email_to"));
            }
            if !valid_email_header(&subject) {
                return Err(RpcError::new(
                    app_codes::BAD_PARAMS,
                    "invalid_email_subject",
                ));
            }
            if params.body.trim().is_empty() || params.body.len() > 64 * 1024 {
                return Err(RpcError::new(app_codes::BAD_PARAMS, "invalid_email_body"));
            }
            if params.references.len() > 50
                || params
                    .references
                    .iter()
                    .any(|value| !valid_email_header(value))
            {
                return Err(RpcError::new(
                    app_codes::BAD_PARAMS,
                    "invalid_email_references",
                ));
            }
            if params
                .in_reply_to
                .as_deref()
                .is_some_and(|value| !valid_email_header(value))
            {
                return Err(RpcError::new(
                    app_codes::BAD_PARAMS,
                    "invalid_email_reply_to",
                ));
            }
            let now = Utc::now();
            let draft = state
                .store
                .create_email_draft(EmailDraft {
                    id: EmailDraftId::new(),
                    workspace_id,
                    to_address: to,
                    subject,
                    body: params.body,
                    in_reply_to: params.in_reply_to,
                    references: params.references,
                    state: EmailDraftState::Draft,
                    created_by: context.principal_id.clone(),
                    created_at: now,
                    updated_at: now,
                    approved_at: None,
                    rejected_at: None,
                    error: None,
                })
                .await
                .map_err(store_error)?;
            encode(EmailDraftResult { draft })
        }
        methods::EMAIL_DRAFT_LIST => {
            let params: EmailDraftListParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let drafts = state
                .store
                .list_email_drafts(workspace_id, params.state, params.limit.min(500))
                .await
                .map_err(store_error)?;
            encode(EmailDraftListResult { drafts })
        }
        methods::EMAIL_DRAFT_SUBMIT => {
            let params: EmailDraftIdParams = parse_params(request)?;
            let draft = state
                .store
                .transition_email_draft(
                    params.draft_id,
                    EmailDraftState::PendingApproval,
                    Utc::now(),
                    None,
                )
                .await
                .map_err(store_error)?;
            let notification = Notification {
                id: NotificationId::new(),
                workspace_id: draft.workspace_id,
                user_id: "local".to_owned(),
                category: NotificationCategory::NeedsDecision,
                priority: Priority::High,
                state: NotificationState::Queued,
                title: "Email draft awaiting approval".to_owned(),
                body: format!("{} → {}", draft.subject, draft.to_address),
                why: "email draft submitted for approval".to_owned(),
                payload: json!({
                    "draft_id": draft.id,
                    "to": draft.to_address,
                    "subject": draft.subject,
                }),
                created_at: Utc::now(),
                read_at: None,
                snoozed_until: None,
                batch_id: None,
            };
            let _ = state.store.create_notification(notification).await;
            encode(EmailDraftResult { draft })
        }
        methods::EMAIL_DRAFT_APPROVE => {
            let params: EmailDraftApproveParams = parse_params(request)?;
            let draft = state
                .store
                .get_email_draft(params.draft_id)
                .await
                .map_err(store_error)?
                .ok_or_else(|| RpcError::new(app_codes::NOT_FOUND, "draft_not_found"))?;
            if draft.state != EmailDraftState::PendingApproval {
                return Err(RpcError::new(
                    app_codes::BAD_PARAMS,
                    "draft_not_pending_approval",
                ));
            }
            let message = OutboundMessage::new(
                draft.workspace_id,
                draft.to_address.clone(),
                draft.body.clone(),
            )
            .with_metadata(json!({
                "to": draft.to_address,
                "subject": draft.subject,
                "in_reply_to": draft.in_reply_to,
                "references": draft.references,
            }));
            enqueue_outbox(
                &state.store,
                draft.workspace_id,
                format!("email-draft:{}", draft.id),
                OutboxPayload::new("email", message),
            )
            .await
            .map_err(store_error)?;
            let approved = state
                .store
                .transition_email_draft(draft.id, EmailDraftState::Approved, Utc::now(), None)
                .await
                .map_err(store_error)?;
            let queued = state
                .store
                .transition_email_draft(approved.id, EmailDraftState::Queued, Utc::now(), None)
                .await
                .map_err(store_error)?;
            let _ = state
                .store
                .append_audit(
                    queued.workspace_id,
                    params
                        .approved_by
                        .as_deref()
                        .unwrap_or(&context.principal_id),
                    "email_draft_approved",
                    &queued.id.to_string(),
                    json!({"draft_id": queued.id, "to": queued.to_address}),
                )
                .await;
            encode(EmailDraftResult { draft: queued })
        }
        methods::EMAIL_DRAFT_REJECT => {
            let params: EmailDraftRejectParams = parse_params(request)?;
            let rejected = state
                .store
                .transition_email_draft(
                    params.draft_id,
                    EmailDraftState::Rejected,
                    Utc::now(),
                    params.reason.clone(),
                )
                .await
                .map_err(store_error)?;
            let _ = state
                .store
                .append_audit(
                    rejected.workspace_id,
                    &context.principal_id,
                    "email_draft_rejected",
                    &rejected.id.to_string(),
                    json!({"draft_id": rejected.id, "reason": params.reason}),
                )
                .await;
            encode(EmailDraftResult { draft: rejected })
        }
        methods::EMAIL_DRAFT_CANCEL => {
            let params: EmailDraftCancelParams = parse_params(request)?;
            let draft = state
                .store
                .get_email_draft(params.draft_id)
                .await
                .map_err(store_error)?
                .ok_or_else(|| RpcError::new(app_codes::NOT_FOUND, "draft_not_found"))?;
            if let Some(bound) = context.workspace_id {
                ensure_workspace_scope(bound, draft.workspace_id)?;
            }
            let outbox_key = format!("email-draft:{}", draft.id);
            let (cancelled, outbox_outcome) = match draft.state {
                // Already cancelled: idempotent success.
                EmailDraftState::Rejected => (draft.clone(), "already_rejected"),
                EmailDraftState::Draft | EmailDraftState::PendingApproval => {
                    let cancelled = state
                        .store
                        .cancel_email_draft(draft.id, params.reason.as_deref())
                        .await
                        .map_err(store_error)?;
                    (cancelled, "not_queued")
                }
                EmailDraftState::Approved | EmailDraftState::Queued => {
                    match state
                        .store
                        .cancel_outbox_by_key(draft.workspace_id, &outbox_key)
                        .await
                        .map_err(store_error)?
                    {
                        OutboxCancelOutcome::Cancelled(_) => {
                            let cancelled = state
                                .store
                                .cancel_email_draft(draft.id, params.reason.as_deref())
                                .await
                                .map_err(store_error)?;
                            (cancelled, "cancelled")
                        }
                        // Nothing queued: an approved draft is still safe to
                        // cancel, but a queued draft implies the delivery may
                        // already have happened outside the outbox.
                        OutboxCancelOutcome::NotFound => {
                            if draft.state == EmailDraftState::Approved {
                                let cancelled = state
                                    .store
                                    .cancel_email_draft(draft.id, params.reason.as_deref())
                                    .await
                                    .map_err(store_error)?;
                                (cancelled, "not_found")
                            } else {
                                return Err(RpcError::new(app_codes::CONFLICT, "already_sent"));
                            }
                        }
                        OutboxCancelOutcome::AlreadySent => {
                            return Err(RpcError::new(app_codes::CONFLICT, "already_sent"));
                        }
                        OutboxCancelOutcome::InFlight => {
                            return Err(RpcError::new(app_codes::CONFLICT, "in_flight"));
                        }
                    }
                }
            };
            let _ = state
                .store
                .append_audit(
                    cancelled.workspace_id,
                    &context.principal_id,
                    "email_draft_cancelled",
                    &cancelled.id.to_string(),
                    json!({
                        "draft_id": cancelled.id,
                        "reason": params.reason,
                        "outbox_outcome": outbox_outcome,
                    }),
                )
                .await;
            encode(EmailDraftResult { draft: cancelled })
        }
        methods::FEEDBACK_CREATE => {
            let params: FeedbackCreateParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let mut task_id = params.task_id;

            // A run link is resolved first so feedback cannot reference a run
            // from another workspace, and an explicit task must agree with it.
            if let Some(run_id) = params.run_id {
                let run = state
                    .store
                    .get_run(run_id)
                    .await
                    .map_err(store_error)?
                    .ok_or_else(|| RpcError::new(app_codes::NOT_FOUND, "run_not_found"))?;
                let run_task = state
                    .store
                    .get_task(run.task_id)
                    .await
                    .map_err(store_error)?
                    .ok_or_else(|| RpcError::new(app_codes::NOT_FOUND, "task_not_found"))?;
                if run_task.workspace_id != workspace_id {
                    return Err(RpcError::new(app_codes::NOT_FOUND, "run_not_found"));
                }
                if let Some(given) = task_id
                    && given != run.task_id
                {
                    return Err(RpcError::new(app_codes::BAD_PARAMS, "run_task_mismatch"));
                }
                task_id = Some(run.task_id);
            }
            if let Some(id) = task_id {
                let task = state
                    .store
                    .get_task(id)
                    .await
                    .map_err(store_error)?
                    .ok_or_else(|| RpcError::new(app_codes::NOT_FOUND, "task_not_found"))?;
                if task.workspace_id != workspace_id {
                    return Err(RpcError::new(app_codes::NOT_FOUND, "task_not_found"));
                }
            }
            let comment = params
                .comment
                .map(|text| text.trim().to_owned())
                .filter(|text| !text.is_empty());
            if comment
                .as_deref()
                .is_some_and(|text| text.chars().count() > 8_000)
            {
                return Err(RpcError::new(app_codes::BAD_PARAMS, "comment_too_long"));
            }
            if !params.metadata.is_object() {
                return Err(RpcError::new(app_codes::BAD_PARAMS, "invalid_metadata"));
            }
            let feedback = Feedback {
                id: FeedbackId::new(),
                workspace_id,
                task_id,
                run_id: params.run_id,
                kind: params.kind,
                comment,
                created_by: context.principal_id.clone(),
                created_at: Utc::now(),
                state: if task_id.is_some() || params.run_id.is_some() {
                    FeedbackState::Linked
                } else {
                    FeedbackState::New
                },
                processed_at: None,
                metadata: params.metadata,
            };
            let feedback = state
                .store
                .create_feedback(feedback)
                .await
                .map_err(store_error)?;
            // Audit metadata only: the comment body may contain user content
            // and is deliberately excluded from the tamper-evident chain.
            if let Err(error) = state
                .store
                .append_audit(
                    workspace_id,
                    &context.principal_id,
                    "feedback_recorded",
                    &feedback.id.to_string(),
                    json!({
                        "feedback_id": feedback.id,
                        "kind": feedback.kind,
                        "task_id": feedback.task_id,
                    }),
                )
                .await
            {
                tracing::error!(error = %error, "failed to record the feedback audit entry");
            }
            encode(FeedbackResult { feedback })
        }
        methods::FEEDBACK_LIST => {
            let params: FeedbackListParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let feedback = state
                .store
                .list_feedback(workspace_id, params.task_id, params.limit)
                .await
                .map_err(store_error)?;
            encode(FeedbackListResult { feedback })
        }
        methods::FEEDBACK_UPDATE => {
            let params: FeedbackUpdateParams = parse_params(request)?;
            let processed_at = matches!(
                params.state,
                FeedbackState::Processed | FeedbackState::Dismissed
            )
            .then(Utc::now);
            let feedback = state
                .store
                .update_feedback_state(params.feedback_id, params.state, processed_at)
                .await
                .map_err(store_error)?;
            if let Some(bound) = context.workspace_id {
                ensure_workspace_scope(bound, feedback.workspace_id)?;
            }
            if let Err(error) = state
                .store
                .append_audit(
                    feedback.workspace_id,
                    &context.principal_id,
                    "feedback_updated",
                    &feedback.id.to_string(),
                    json!({
                        "feedback_id": feedback.id,
                        "kind": feedback.kind,
                        "task_id": feedback.task_id,
                        "state": feedback.state,
                    }),
                )
                .await
            {
                tracing::error!(error = %error, "failed to record the feedback audit entry");
            }
            encode(FeedbackResult { feedback })
        }
        methods::FEEDBACK_PROCESS => {
            let params: FeedbackProcessParams = parse_params(request)?;
            let feedback = state
                .store
                .get_feedback(params.feedback_id)
                .await
                .map_err(store_error)?
                .ok_or_else(|| RpcError::new(app_codes::NOT_FOUND, "not_found"))?;
            if let Some(bound) = context.workspace_id {
                ensure_workspace_scope(bound, feedback.workspace_id)?;
            }

            // Ratings are inert signals; only remember/forget/correction can
            // become a review candidate.
            if matches!(feedback.kind, FeedbackKind::Up | FeedbackKind::Down) {
                return Err(RpcError::new(
                    app_codes::BAD_PARAMS,
                    "feedback_not_actionable",
                ));
            }

            // Processing is idempotent: a repeat returns the candidate recorded
            // on the first pass instead of creating a second memory.
            if feedback.state == FeedbackState::Processed {
                let existing = feedback
                    .metadata
                    .get("candidate_memory_id")
                    .and_then(Value::as_str)
                    .and_then(|raw| raw.parse::<MemoryId>().ok());
                let candidate = match existing {
                    Some(id) => state.store.get_memory(id).await.map_err(store_error)?,
                    None => None,
                };
                return encode(FeedbackProcessResult {
                    feedback,
                    candidate,
                });
            }

            let (content, kind) = feedback_candidate_parts(&feedback)?;
            // Project tasks inherit their project partition; a missing or
            // cross-workspace task falls back to the workspace scope.
            let project_id = match feedback.task_id {
                Some(task_id) => state
                    .store
                    .get_task(task_id)
                    .await
                    .map_err(store_error)?
                    .filter(|task| task.workspace_id == feedback.workspace_id)
                    .and_then(|task| task.project_id),
                None => None,
            };
            let candidate = Candidate {
                title: feedback_candidate_title(&content),
                content,
                kind,
                scope: MemoryScope::Workspace,
                confidence: 0.7,
                source_ref: format!("feedback:{}", feedback.id),
                sensitivity: Sensitivity::Internal,
                tier: MemoryTier::Semantic,
            };
            // Candidates are never active: review/promotion is a separate
            // explicit user decision, so no hard rule changes silently.
            let memory = match project_id {
                Some(project_id) => candidate.into_project_memory(
                    feedback.workspace_id,
                    project_id,
                    MemoryState::Candidate,
                ),
                None => candidate.into_memory(feedback.workspace_id, MemoryState::Candidate),
            };
            let memory = memory_service(state)
                .remember(memory)
                .await
                .map_err(memory_error)?;
            let feedback = state
                .store
                .mark_feedback_processed(
                    feedback.id,
                    json!({
                        "candidate_memory_id": memory.id,
                        "processed_by": context.principal_id,
                    }),
                )
                .await
                .map_err(store_error)?;
            // Audit the provenance only: the comment body remains out of the
            // tamper-evident chain.
            if let Err(error) = state
                .store
                .append_audit(
                    feedback.workspace_id,
                    &context.principal_id,
                    "feedback_processed",
                    &feedback.id.to_string(),
                    json!({
                        "feedback_id": feedback.id,
                        "candidate_memory_id": memory.id,
                        "kind": feedback.kind,
                    }),
                )
                .await
            {
                tracing::error!(error = %error, "failed to record the feedback audit entry");
            }
            encode(FeedbackProcessResult {
                feedback,
                candidate: Some(memory),
            })
        }
        methods::SUBSCRIPTIONS_CREATE => {
            let params: SubscriptionCreateParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let target = params.target.trim();
            if target.is_empty() {
                return Err(RpcError::new(app_codes::BAD_PARAMS, "target_required"));
            }
            if target.chars().count() > 2_048 {
                return Err(RpcError::new(app_codes::BAD_PARAMS, "target_too_long"));
            }
            let label = params
                .label
                .map(|text| text.trim().to_owned())
                .filter(|text| !text.is_empty());
            if label
                .as_deref()
                .is_some_and(|text| text.chars().count() > 200)
            {
                return Err(RpcError::new(app_codes::BAD_PARAMS, "label_too_long"));
            }
            if let Some(thread_id) = params.thread_id {
                let thread = state
                    .store
                    .get_thread(thread_id)
                    .await
                    .map_err(store_error)?
                    .ok_or_else(|| RpcError::new(app_codes::NOT_FOUND, "thread_not_found"))?;
                if thread.workspace_id != workspace_id {
                    return Err(RpcError::new(app_codes::NOT_FOUND, "thread_not_found"));
                }
            }
            let now = Utc::now();
            let subscription = Subscription {
                id: SubscriptionId::new(),
                workspace_id,
                kind: params.kind,
                target: target.to_owned(),
                thread_id: params.thread_id,
                label,
                state: SubscriptionState::Active,
                created_by: context.principal_id.clone(),
                created_at: now,
                updated_at: now,
                last_activity_at: None,
            };
            let subscription = state
                .store
                .create_subscription(subscription)
                .await
                .map_err(store_error)?;
            // Audit metadata only: target keys are external identifiers, not
            // message bodies or credentials.
            if let Err(error) = state
                .store
                .append_audit(
                    workspace_id,
                    &context.principal_id,
                    "subscription_created",
                    &subscription.id.to_string(),
                    json!({
                        "subscription_id": subscription.id,
                        "kind": subscription.kind,
                        "target": subscription.target,
                        "thread_id": subscription.thread_id,
                    }),
                )
                .await
            {
                tracing::error!(error = %error, "failed to record the subscription audit entry");
            }
            encode(SubscriptionResult { subscription })
        }
        methods::SUBSCRIPTIONS_LIST => {
            let params: SubscriptionListParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let subscriptions = state
                .store
                .list_subscriptions(workspace_id, params.state, params.limit)
                .await
                .map_err(store_error)?;
            let mut views = Vec::with_capacity(subscriptions.len());
            for subscription in subscriptions {
                // Direct-pass is computed from the engine's live thread binding,
                // never stored on the subscription row.
                let task_id = match subscription.thread_id {
                    Some(thread_id) => state.engine.thread_active_task(thread_id).await,
                    None => None,
                };
                views.push(SubscriptionView {
                    subscription,
                    direct_pass: task_id.is_some(),
                    task_id,
                });
            }
            encode(SubscriptionListResult {
                subscriptions: views,
            })
        }
        methods::SUBSCRIPTIONS_UPDATE => {
            let params: SubscriptionUpdateParams = parse_params(request)?;
            let subscription = state
                .store
                .update_subscription_state(params.subscription_id, params.state)
                .await
                .map_err(store_error)?;
            if let Some(bound) = context.workspace_id {
                ensure_workspace_scope(bound, subscription.workspace_id)?;
            }
            if let Err(error) = state
                .store
                .append_audit(
                    subscription.workspace_id,
                    &context.principal_id,
                    "subscription_updated",
                    &subscription.id.to_string(),
                    json!({
                        "subscription_id": subscription.id,
                        "kind": subscription.kind,
                        "target": subscription.target,
                        "thread_id": subscription.thread_id,
                        "state": subscription.state,
                    }),
                )
                .await
            {
                tracing::error!(error = %error, "failed to record the subscription audit entry");
            }
            encode(SubscriptionResult { subscription })
        }
        methods::SUBSCRIPTIONS_DELETE => {
            let params: SubscriptionDeleteParams = parse_params(request)?;
            let subscription = state
                .store
                .delete_subscription(params.subscription_id)
                .await
                .map_err(store_error)?;
            if let Some(bound) = context.workspace_id {
                ensure_workspace_scope(bound, subscription.workspace_id)?;
            }
            if let Err(error) = state
                .store
                .append_audit(
                    subscription.workspace_id,
                    &context.principal_id,
                    "subscription_deleted",
                    &subscription.id.to_string(),
                    json!({
                        "subscription_id": subscription.id,
                        "kind": subscription.kind,
                        "target": subscription.target,
                        "thread_id": subscription.thread_id,
                    }),
                )
                .await
            {
                tracing::error!(error = %error, "failed to record the subscription audit entry");
            }
            encode(SubscriptionResult { subscription })
        }
        methods::THREADS_GET => {
            let params: ThreadGetParams = parse_params(request)?;
            let thread = state
                .store
                .get_thread(params.thread_id)
                .await
                .map_err(store_error)?
                .ok_or_else(|| RpcError::new(app_codes::NOT_FOUND, "thread_not_found"))?;
            if let Some(bound) = context.workspace_id {
                ensure_workspace_scope(bound, thread.workspace_id)?;
            }
            // The channel row is optional so a deleted channel cannot make the
            // thread unreadable; the thread itself already carries channel_id.
            let channel = state
                .store
                .get_channel(thread.channel_id)
                .await
                .map_err(store_error)?
                .filter(|channel| channel.workspace_id == thread.workspace_id)
                .map(|channel| ThreadChannelView {
                    id: channel.id,
                    kind: channel.kind,
                });

            // Last 50 triggers, kept in ascending receive order so the modal
            // reads like a conversation. Text is clipped server-side; the
            // `clipped` flag preserves the fact that more text was stored.
            let triggers = state
                .store
                .list_recent_triggers(thread.id, THREAD_TRIGGER_LIMIT)
                .await
                .map_err(store_error)?
                .into_iter()
                .map(|trigger| {
                    let (text, clipped) = clip_thread_trigger_text(&trigger.content.text);
                    ThreadTriggerView {
                        id: trigger.id,
                        external_id: trigger.external_id,
                        actor: trigger.actor,
                        received_at: trigger.received_at,
                        text,
                        clipped,
                    }
                })
                .collect();

            // A thread is owned by one workspace; filtering the task list is
            // defensive against a manually edited database.
            let tasks: Vec<sbot_domain::Task> = state
                .store
                .list_tasks_for_thread(thread.id, THREAD_TASK_LIMIT)
                .await
                .map_err(store_error)?
                .into_iter()
                .filter(|task| task.workspace_id == thread.workspace_id)
                .collect();
            let project = match tasks.iter().find_map(|task| task.project_id) {
                Some(project_id) => state
                    .store
                    .get_project(project_id)
                    .await
                    .map_err(store_error)?
                    .filter(|project| project.workspace_id == thread.workspace_id)
                    .map(|project| ThreadProjectView {
                        id: project.id,
                        name: project.name,
                    }),
                None => None,
            };
            let tasks = tasks
                .into_iter()
                .map(|task| ThreadTaskView {
                    id: task.id,
                    title: task.title,
                    state: task.state,
                    created_at: task.created_at,
                    ended_at: task.ended_at,
                })
                .collect();

            let subscriptions = state
                .store
                .list_subscriptions_for_thread(thread.id, THREAD_SUBSCRIPTION_LIMIT)
                .await
                .map_err(store_error)?;
            let direct_pass_task = state.engine.thread_active_task(thread.id).await;
            encode(ThreadGetResult {
                thread,
                channel,
                triggers,
                tasks,
                subscriptions,
                direct_pass_task,
                project,
                generated_at: Utc::now(),
            })
        }
        methods::WATCHES_CREATE => {
            let params: WatchCreateParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let now = Utc::now();
            let watch = Watch {
                id: WatchId::new(),
                workspace_id,
                name: params.name,
                enabled: params.enabled,
                condition: params.condition,
                action: params.action,
                cooldown_secs: params.cooldown_secs,
                max_hits_per_hour: params.max_hits_per_hour,
                created_by: context.principal_id.clone(),
                created_at: now,
                updated_at: now,
            };
            let watch = state.store.create_watch(watch).await.map_err(store_error)?;
            if let Err(error) = state
                .store
                .append_audit(
                    workspace_id,
                    &context.principal_id,
                    "watch_created",
                    &watch.id.to_string(),
                    json!({
                        "watch_id": watch.id,
                        "name": watch.name,
                        "action": watch.action,
                        "enabled": watch.enabled,
                        "cooldown_secs": watch.cooldown_secs,
                        "max_hits_per_hour": watch.max_hits_per_hour,
                    }),
                )
                .await
            {
                tracing::error!(error = %error, "failed to record the watch audit entry");
            }
            encode(WatchResult { watch })
        }
        methods::WATCHES_LIST => {
            let params: WatchListParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let watches = state
                .store
                .list_watches(workspace_id, params.enabled_only, params.limit)
                .await
                .map_err(store_error)?;
            encode(WatchListResult { watches })
        }
        methods::WATCHES_UPDATE => {
            let params: WatchUpdateParams = parse_params(request)?;
            let existing = state
                .store
                .get_watch(params.watch_id)
                .await
                .map_err(store_error)?
                .ok_or_else(|| RpcError::new(app_codes::NOT_FOUND, "watch_not_found"))?;
            if let Some(bound) = context.workspace_id {
                ensure_workspace_scope(bound, existing.workspace_id)?;
            }
            let updated = Watch {
                id: existing.id,
                workspace_id: existing.workspace_id,
                name: params.name.unwrap_or(existing.name),
                enabled: params.enabled.unwrap_or(existing.enabled),
                condition: params.condition.unwrap_or(existing.condition),
                action: params.action.unwrap_or(existing.action),
                cooldown_secs: params.cooldown_secs.unwrap_or(existing.cooldown_secs),
                max_hits_per_hour: params
                    .max_hits_per_hour
                    .unwrap_or(existing.max_hits_per_hour),
                created_by: existing.created_by,
                created_at: existing.created_at,
                updated_at: Utc::now(),
            };
            let watch = state
                .store
                .update_watch(updated)
                .await
                .map_err(store_error)?;
            if let Err(error) = state
                .store
                .append_audit(
                    watch.workspace_id,
                    &context.principal_id,
                    "watch_updated",
                    &watch.id.to_string(),
                    json!({
                        "watch_id": watch.id,
                        "name": watch.name,
                        "action": watch.action,
                        "enabled": watch.enabled,
                        "cooldown_secs": watch.cooldown_secs,
                        "max_hits_per_hour": watch.max_hits_per_hour,
                    }),
                )
                .await
            {
                tracing::error!(error = %error, "failed to record the watch audit entry");
            }
            encode(WatchResult { watch })
        }
        methods::WATCHES_DELETE => {
            let params: WatchDeleteParams = parse_params(request)?;
            let existing = state
                .store
                .get_watch(params.watch_id)
                .await
                .map_err(store_error)?
                .ok_or_else(|| RpcError::new(app_codes::NOT_FOUND, "watch_not_found"))?;
            if let Some(bound) = context.workspace_id {
                ensure_workspace_scope(bound, existing.workspace_id)?;
            }
            let watch = state
                .store
                .delete_watch(params.watch_id)
                .await
                .map_err(store_error)?;
            if let Err(error) = state
                .store
                .append_audit(
                    watch.workspace_id,
                    &context.principal_id,
                    "watch_deleted",
                    &watch.id.to_string(),
                    json!({
                        "watch_id": watch.id,
                        "name": watch.name,
                        "action": watch.action,
                    }),
                )
                .await
            {
                tracing::error!(error = %error, "failed to record the watch audit entry");
            }
            encode(WatchResult { watch })
        }
        methods::WATCHES_TEST => {
            let params: WatchTestParams = parse_params(request)?;
            let watch = state
                .store
                .get_watch(params.watch_id)
                .await
                .map_err(store_error)?
                .ok_or_else(|| RpcError::new(app_codes::NOT_FOUND, "watch_not_found"))?;
            if let Some(bound) = context.workspace_id {
                ensure_workspace_scope(bound, watch.workspace_id)?;
            }
            let evaluation = watch.condition.evaluate(
                params.channel_kind,
                params.actor.as_deref(),
                &params.text,
            );
            // `watches.test` is deliberately side-effect free: no hit, event or
            // notification is written, so operators can iterate on a rule.
            encode(WatchTestResult {
                matched: evaluation.matched,
                reason: evaluation.reason,
            })
        }
        methods::WATCHES_HITS => {
            let params: WatchHitsParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            if let Some(watch_id) = params.watch_id {
                let watch = state
                    .store
                    .get_watch(watch_id)
                    .await
                    .map_err(store_error)?
                    .ok_or_else(|| RpcError::new(app_codes::NOT_FOUND, "watch_not_found"))?;
                if watch.workspace_id != workspace_id {
                    return Err(RpcError::new(app_codes::NOT_FOUND, "watch_not_found"));
                }
            }
            let hits = state
                .store
                .list_watch_hits(workspace_id, params.watch_id, params.limit)
                .await
                .map_err(store_error)?;
            encode(WatchHitsResult { hits })
        }
        methods::WATCHES_HIT_FEEDBACK => {
            let params: WatchHitFeedbackParams = parse_params(request)?;
            let existing = state
                .store
                .get_watch_hit(params.hit_id)
                .await
                .map_err(store_error)?
                .ok_or_else(|| RpcError::new(app_codes::NOT_FOUND, "watch_hit_not_found"))?;
            if let Some(bound) = context.workspace_id {
                ensure_workspace_scope(bound, existing.workspace_id)?;
            }
            let hit = state
                .store
                .set_watch_hit_feedback(params.hit_id, params.feedback)
                .await
                .map_err(store_error)?;
            // Audit only ids and the verdict: hit payloads can quote trigger
            // text and must not be copied into the audit log.
            if let Err(error) = state
                .store
                .append_audit(
                    hit.workspace_id,
                    &context.principal_id,
                    "watch_hit_feedback",
                    &hit.id.to_string(),
                    json!({
                        "hit_id": hit.id,
                        "watch_id": hit.watch_id,
                        "feedback": hit.feedback,
                    }),
                )
                .await
            {
                tracing::error!(error = %error, "failed to record the watch hit feedback audit entry");
            }
            encode(WatchHitFeedbackResult { hit })
        }
        methods::PROJECTS_CREATE => {
            let params: ProjectCreateParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let name = params.name.trim();
            if name.is_empty() {
                return Err(RpcError::new(app_codes::BAD_PARAMS, "name_required"));
            }
            let now = Utc::now();
            let project = Project {
                id: ProjectId::new(),
                workspace_id,
                name: name.to_owned(),
                goal: params.goal,
                status: ProjectStatus::Active,
                policy: params.policy,
                members: params.members,
                created_by: context.principal_id.clone(),
                created_at: now,
                updated_at: now,
            };
            let project = state
                .store
                .create_project(project)
                .await
                .map_err(store_error)?;
            if let Err(error) = state
                .store
                .append_audit(
                    workspace_id,
                    &context.principal_id,
                    "project_created",
                    &project.id.to_string(),
                    json!({
                        "project_id": project.id,
                        "name": project.name,
                        "goal": project.goal,
                        "members": project.members,
                        "policy": project.policy,
                    }),
                )
                .await
            {
                tracing::error!(error = %error, "failed to record the project audit entry");
            }
            encode(ProjectResult { project })
        }
        methods::PROJECTS_LIST => {
            let params: ProjectListParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let projects = state
                .store
                .list_projects(workspace_id, params.status, params.limit)
                .await
                .map_err(store_error)?;
            encode(ProjectListResult { projects })
        }
        methods::PROJECTS_GET => {
            let params: ProjectIdParams = parse_params(request)?;
            let project = state
                .store
                .get_project(params.project_id)
                .await
                .map_err(store_error)?
                .ok_or_else(|| RpcError::new(app_codes::NOT_FOUND, "project_not_found"))?;
            if let Some(bound) = context.workspace_id {
                ensure_workspace_scope(bound, project.workspace_id)?;
            }
            let items = state
                .store
                .list_project_items(project.id, None)
                .await
                .map_err(store_error)?;
            encode(ProjectGetResult { project, items })
        }
        methods::PROJECTS_UPDATE => {
            let params: ProjectUpdateParams = parse_params(request)?;
            let project = state
                .store
                .update_project(
                    params.project_id,
                    params.name,
                    params.goal,
                    params.policy,
                    params.members,
                )
                .await
                .map_err(store_error)?;
            if let Some(bound) = context.workspace_id {
                ensure_workspace_scope(bound, project.workspace_id)?;
            }
            if let Err(error) = state
                .store
                .append_audit(
                    project.workspace_id,
                    &context.principal_id,
                    "project_updated",
                    &project.id.to_string(),
                    json!({
                        "project_id": project.id,
                        "name": project.name,
                        "goal": project.goal,
                        "members": project.members,
                        "policy": project.policy,
                    }),
                )
                .await
            {
                tracing::error!(error = %error, "failed to record the project audit entry");
            }
            encode(ProjectResult { project })
        }
        methods::PROJECTS_ARCHIVE | methods::PROJECTS_RESTORE => {
            let params: ProjectIdParams = parse_params(request)?;
            let status = if request.method == methods::PROJECTS_ARCHIVE {
                ProjectStatus::Archived
            } else {
                ProjectStatus::Active
            };
            let project = state
                .store
                .set_project_status(params.project_id, status)
                .await
                .map_err(store_error)?;
            if let Some(bound) = context.workspace_id {
                ensure_workspace_scope(bound, project.workspace_id)?;
            }
            let action = match status {
                ProjectStatus::Archived => "project_archived",
                ProjectStatus::Active => "project_restored",
            };
            if let Err(error) = state
                .store
                .append_audit(
                    project.workspace_id,
                    &context.principal_id,
                    action,
                    &project.id.to_string(),
                    json!({
                        "project_id": project.id,
                        "name": project.name,
                        "status": project.status,
                    }),
                )
                .await
            {
                tracing::error!(error = %error, "failed to record the project audit entry");
            }
            encode(ProjectResult { project })
        }
        methods::PROJECTS_DELETE => {
            let params: ProjectIdParams = parse_params(request)?;
            let project = state
                .store
                .delete_project(params.project_id)
                .await
                .map_err(store_error)?;
            if let Some(bound) = context.workspace_id {
                ensure_workspace_scope(bound, project.workspace_id)?;
            }
            if let Err(error) = state
                .store
                .append_audit(
                    project.workspace_id,
                    &context.principal_id,
                    "project_deleted",
                    &project.id.to_string(),
                    json!({
                        "project_id": project.id,
                        "name": project.name,
                        "status": project.status,
                    }),
                )
                .await
            {
                tracing::error!(error = %error, "failed to record the project audit entry");
            }
            encode(ProjectResult { project })
        }
        methods::SKILLS_EXTRACT => {
            let params: SkillExtractParams = parse_params(request)?;
            let skill = state
                .engine
                .extract_skill(params.task_id)
                .await
                .map_err(engine_error)?;
            if let Some(bound) = context.workspace_id {
                ensure_workspace_scope(bound, skill.workspace_id)?;
            }
            audit_skill(state, context, "skill_extracted", &skill).await;
            encode(SkillResult { skill })
        }
        methods::SKILLS_LIST => {
            let params: SkillListParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let skills = state
                .store
                .list_skills(workspace_id, params.state, params.limit)
                .await
                .map_err(store_error)?;
            encode(SkillListResult { skills })
        }
        methods::SKILLS_GET => {
            let params: SkillIdParams = parse_params(request)?;
            let skill = state
                .store
                .get_skill(params.skill_id)
                .await
                .map_err(store_error)?
                .ok_or_else(|| RpcError::new(app_codes::NOT_FOUND, "skill_not_found"))?;
            if let Some(bound) = context.workspace_id {
                ensure_workspace_scope(bound, skill.workspace_id)?;
            }
            encode(SkillResult { skill })
        }
        methods::SKILLS_UPDATE => {
            let params: SkillUpdateParams = parse_params(request)?;
            let skill = state
                .store
                .update_skill_content(
                    params.skill_id,
                    params.name,
                    params.description,
                    params.steps,
                    params.permissions,
                )
                .await
                .map_err(store_error)?;
            if let Some(bound) = context.workspace_id {
                ensure_workspace_scope(bound, skill.workspace_id)?;
            }
            audit_skill(state, context, "skill_updated", &skill).await;
            encode(SkillResult { skill })
        }
        methods::SKILLS_ACTIVATE => {
            let params: SkillIdParams = parse_params(request)?;
            let skill = state
                .store
                .activate_skill(params.skill_id)
                .await
                .map_err(store_error)?;
            if let Some(bound) = context.workspace_id {
                ensure_workspace_scope(bound, skill.workspace_id)?;
            }
            audit_skill(state, context, "skill_activated", &skill).await;
            encode(SkillResult { skill })
        }
        methods::SKILLS_NEW_VERSION => {
            let params: SkillIdParams = parse_params(request)?;
            let skill = state
                .store
                .new_skill_version(params.skill_id, &context.principal_id)
                .await
                .map_err(store_error)?;
            if let Some(bound) = context.workspace_id {
                ensure_workspace_scope(bound, skill.workspace_id)?;
            }
            audit_skill(state, context, "skill_version_created", &skill).await;
            encode(SkillResult { skill })
        }
        methods::SKILLS_ARCHIVE => {
            let params: SkillIdParams = parse_params(request)?;
            let skill = state
                .store
                .archive_skill(params.skill_id)
                .await
                .map_err(store_error)?;
            if let Some(bound) = context.workspace_id {
                ensure_workspace_scope(bound, skill.workspace_id)?;
            }
            audit_skill(state, context, "skill_archived", &skill).await;
            encode(SkillResult { skill })
        }
        methods::SKILLS_REUSE => {
            let mut params: SkillReuseParams = parse_params(request)?;
            params.input = params.input.trim().to_owned();
            if params.input.is_empty() {
                return Err(RpcError::new(app_codes::BAD_PARAMS, "input_required"));
            }
            let skill = state
                .store
                .get_skill(params.skill_id)
                .await
                .map_err(store_error)?
                .ok_or_else(|| RpcError::new(app_codes::NOT_FOUND, "skill_not_found"))?;
            if let Some(bound) = context.workspace_id {
                ensure_workspace_scope(bound, skill.workspace_id)?;
            }
            // Mirror `task.create`: project policy fills the omitted risk
            // ceiling before the capability token is checked. Reuse is normal
            // work, so a low-ceiling token cannot inherit a higher project
            // ceiling through the skill.
            let project = match params.project_id {
                Some(project_id) => Some(
                    state
                        .store
                        .get_project(project_id)
                        .await
                        .map_err(store_error)?
                        .ok_or_else(|| RpcError::new(app_codes::NOT_FOUND, "project_not_found"))?,
                ),
                None => None,
            };
            if let Some(project) = &project
                && project.workspace_id != skill.workspace_id
            {
                return Err(RpcError::new(app_codes::NOT_FOUND, "project_not_found"));
            }
            let risk = project
                .as_ref()
                .and_then(|project| project.policy.risk_ceiling)
                .unwrap_or(state.engine.default_risk_ceiling());
            enforce_risk_ceiling(context, risk)?;
            let created = state
                .engine
                .reuse_skill(
                    params.skill_id,
                    params.input,
                    params.project_id,
                    params.device,
                )
                .await
                .map_err(engine_error)?;
            if let Some(bound) = context.workspace_id {
                ensure_workspace_scope(bound, created.task.workspace_id)?;
            }
            if let Err(error) = state
                .store
                .append_audit(
                    created.task.workspace_id,
                    &context.principal_id,
                    "skill_reused",
                    &created.task.id.to_string(),
                    json!({
                        "skill_id": skill.id,
                        "skill_key": skill.skill_key,
                        "version": skill.version,
                        "task_id": created.task.id,
                    }),
                )
                .await
            {
                tracing::error!(error = %error, "failed to record the skill reuse audit entry");
            }
            encode(SkillReuseResult {
                task: created.task,
                run: created.run,
            })
        }
        methods::PROJECTS_TASKS => {
            let params: ProjectTasksParams = parse_params(request)?;
            let project = state
                .store
                .get_project(params.project_id)
                .await
                .map_err(store_error)?
                .ok_or_else(|| RpcError::new(app_codes::NOT_FOUND, "project_not_found"))?;
            if let Some(bound) = context.workspace_id {
                ensure_workspace_scope(bound, project.workspace_id)?;
            }
            let tasks = state
                .store
                .list_tasks_by_project(project.id, params.limit)
                .await
                .map_err(store_error)?;
            encode(ProjectTasksResult { tasks })
        }
        methods::PROJECTS_ITEMS => {
            let params: ProjectItemsParams = parse_params(request)?;
            let project = state
                .store
                .get_project(params.project_id)
                .await
                .map_err(store_error)?
                .ok_or_else(|| RpcError::new(app_codes::NOT_FOUND, "project_not_found"))?;
            if let Some(bound) = context.workspace_id {
                ensure_workspace_scope(bound, project.workspace_id)?;
            }
            let items = state
                .store
                .list_project_items(project.id, params.kind)
                .await
                .map_err(store_error)?;
            encode(ProjectItemsResult { items })
        }
        methods::PROJECTS_OVERVIEW => {
            let params: ProjectOverviewParams = parse_params(request)?;
            let project = state
                .store
                .get_project(params.project_id)
                .await
                .map_err(store_error)?
                .ok_or_else(|| RpcError::new(app_codes::NOT_FOUND, "project_not_found"))?;
            if let Some(bound) = context.workspace_id {
                ensure_workspace_scope(bound, project.workspace_id)?;
            }
            // Tasks are the primary overview content and are bounded to keep
            // one response cheap. Items and memories have defensive caps.
            let tasks = state
                .store
                .list_tasks_by_project(project.id, PROJECT_OVERVIEW_TASK_LIMIT)
                .await
                .map_err(store_error)?;
            let mut items = state
                .store
                .list_project_items(project.id, None)
                .await
                .map_err(store_error)?;
            items.truncate(PROJECT_OVERVIEW_ITEM_LIMIT);
            let mut items_by_kind = ProjectItemIds::default();
            for item in &items {
                items_by_kind.push(item.kind, item.item_id.clone());
            }
            let mut memories = state
                .store
                .list_project_memories(project.workspace_id, project.id, None)
                .await
                .map_err(store_error)?;
            memories.truncate(PROJECT_OVERVIEW_MEMORY_LIMIT);
            let counts = ProjectOverviewCounts {
                tasks: tasks.len(),
                items: items.len(),
                memories: memories.len(),
            };
            encode(ProjectOverviewResult {
                policy: project.policy.clone(),
                members: project.members.clone(),
                status: project.status,
                project,
                tasks,
                items,
                items_by_kind,
                memories,
                counts,
                generated_at: Utc::now(),
            })
        }
        methods::DEVICE_LIST => {
            let params: DeviceListParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let devices = state
                .store
                .list_devices(workspace_id)
                .await
                .map_err(store_error)?;
            let paired_clients = state
                .authorizer
                .pairing()
                .clients()
                .map_err(pairing_error)?
                .into_iter()
                .map(|client| PairedClient {
                    sid: client.sid,
                    name: client.name,
                    platform: client.platform,
                    created_at: client.created_at,
                    last_seen_at: Some(client.last_seen_at),
                    revoked: client.revoked,
                })
                .collect();
            // Quota counters are read-only; devices are few enough that one
            // count pair per device is cheaper than a denormalized table.
            let day_start = Utc::now().date_naive().and_time(NaiveTime::MIN).and_utc();
            let mut usage = Vec::with_capacity(devices.len());
            for device in &devices {
                usage.push(DeviceUsage {
                    device_id: device.id,
                    active_tasks: state
                        .store
                        .count_active_tasks_for_device(device.id)
                        .await
                        .map_err(store_error)?,
                    tasks_created_today: state
                        .store
                        .count_tasks_created_for_device_since(device.id, day_start)
                        .await
                        .map_err(store_error)?,
                });
            }
            encode(DeviceListResult {
                devices,
                paired_clients,
                usage,
            })
        }
        methods::DEVICE_REGISTER => {
            let params: DeviceRegisterParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let name = params.name.trim();
            let platform = params.platform.trim();
            if name.is_empty() || platform.is_empty() {
                return Err(RpcError::new(app_codes::BAD_PARAMS, "invalid_device"));
            }
            let capabilities: Vec<String> = params
                .capabilities
                .into_iter()
                .map(|capability| capability.trim().to_owned())
                .filter(|capability| !capability.is_empty())
                .collect();
            if capabilities.iter().any(|capability| capability.len() > 64) {
                return Err(RpcError::new(app_codes::BAD_PARAMS, "invalid_capability"));
            }
            sbot_domain::validate_device_quotas(
                params.max_concurrent_tasks,
                params.max_daily_tasks,
            )
            .map_err(|_| RpcError::new(app_codes::BAD_PARAMS, "invalid_device_quota"))?;
            let now = Utc::now();
            let device = state
                .store
                .register_device(Device {
                    id: sbot_domain::DeviceId::new(),
                    workspace_id,
                    name: name.to_owned(),
                    platform: platform.to_owned(),
                    public_key: params.public_key.unwrap_or_default(),
                    capabilities,
                    status: DeviceStatus::Online,
                    last_seen_at: Some(now),
                    max_concurrent_tasks: params.max_concurrent_tasks,
                    max_daily_tasks: params.max_daily_tasks,
                })
                .await
                .map_err(store_error)?;
            encode(DeviceResult {
                device,
                resumed_tasks: Vec::new(),
            })
        }
        methods::DEVICE_HEARTBEAT => {
            let params: DeviceHeartbeatParams = parse_params(request)?;
            let device = state
                .store
                .touch_device(
                    params.device_id,
                    DeviceStatus::Online,
                    Utc::now(),
                    params.capabilities,
                )
                .await
                .map_err(store_error)?;
            let resumed_tasks = state
                .engine
                .resume_device_tasks(params.device_id)
                .await
                .map_err(engine_error)?;
            encode(DeviceResult {
                device,
                resumed_tasks,
            })
        }
        methods::DEVICE_REVOKE => {
            let params: DeviceRevokeParams = parse_params(request)?;
            state
                .store
                .update_device_status(params.device_id, DeviceStatus::Revoked)
                .await
                .map_err(store_error)?;
            // Revoke every issued certificate first: the hub rebuilds its CRL
            // from these rows while dropping the live session below.
            state
                .store
                .revoke_device_certificates(params.device_id, chrono::Utc::now())
                .await
                .map_err(store_error)?;
            // Drop a live executor immediately; its pending remote calls fail
            // and the device hook blocks any running task.
            if let Some(executors) = state.executors.as_ref() {
                executors.revoke_device(params.device_id).await;
            }
            Ok(json!({}))
        }
        methods::DEVICE_ENROLL_TICKET => {
            let params: DeviceEnrollTicketParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let Some(executors) = state.executors.as_ref() else {
                return Err(RpcError::new(app_codes::CONFLICT, "executors_disabled"));
            };
            let ttl = std::time::Duration::from_secs(
                params.ttl_secs.unwrap_or(15 * 60).clamp(60, 60 * 60),
            );
            let ticket = executors.issue_enrollment(workspace_id, params.device_id, ttl);
            let ca_pem = executors.ca_pem().unwrap_or_default().to_owned();
            let ca_fingerprint = executors.ca_fingerprint().unwrap_or_default();
            // The token itself never enters the audit chain.
            let _ = state
                .store
                .append_audit(
                    workspace_id,
                    &context.principal_id,
                    "device_enroll_ticket_issued",
                    ticket
                        .device_id
                        .map(|id| id.to_string())
                        .unwrap_or_else(|| "device_enroll_ticket".to_owned())
                        .as_str(),
                    json!({
                        "workspace_id": workspace_id,
                        "device_id": ticket.device_id,
                        "expires_at": ticket.expires_at,
                    }),
                )
                .await;
            encode(DeviceEnrollTicketResult {
                token: ticket.token,
                workspace_id: ticket.workspace_id,
                device_id: ticket.device_id,
                expires_at: ticket.expires_at,
                ca_pem,
                ca_fingerprint,
            })
        }
        methods::DEVICE_EXECUTORS => {
            let mut sessions = state
                .executors
                .as_ref()
                .map(|executors| executors.sessions())
                .unwrap_or_default();
            if let Some(bound) = context.workspace_id {
                sessions.retain(|session| session.workspace_id() == bound);
            }
            encode(DeviceExecutorsResult {
                enabled: state.executors.is_some(),
                sessions: sessions
                    .into_iter()
                    .map(|session| ExecutorSessionView {
                        device_id: session.device_id(),
                        workspace_id: session.workspace_id(),
                        session_id: session.session_id().to_owned(),
                        connected_at: session.connected_at(),
                        capabilities: session.capabilities(),
                    })
                    .collect(),
            })
        }
        methods::DEVICE_QUOTAS_SET => {
            let params: DeviceQuotasSetParams = parse_params(request)?;
            sbot_domain::validate_device_quotas(
                params.max_concurrent_tasks,
                params.max_daily_tasks,
            )
            .map_err(|_| RpcError::new(app_codes::BAD_PARAMS, "invalid_device_quota"))?;
            let device = state
                .store
                .update_device_quotas(
                    params.device_id,
                    params.max_concurrent_tasks,
                    params.max_daily_tasks,
                )
                .await
                .map_err(store_error)?;
            if let Some(bound) = context.workspace_id {
                ensure_workspace_scope(bound, device.workspace_id)?;
            }
            if let Err(error) = state
                .store
                .append_audit(
                    device.workspace_id,
                    &context.principal_id,
                    "device_quotas_updated",
                    &device.id.as_str(),
                    json!({
                        "device_id": device.id,
                        "max_concurrent_tasks": device.max_concurrent_tasks,
                        "max_daily_tasks": device.max_daily_tasks,
                    }),
                )
                .await
            {
                tracing::warn!(error = %error, "failed to record the device quota audit entry");
            }
            encode(DeviceResult {
                device,
                resumed_tasks: Vec::new(),
            })
        }
        methods::MEMORY_LIST => {
            let params: MemoryListParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let mut memories = state
                .store
                .list_memories(workspace_id, params.state)
                .await
                .map_err(store_error)?;
            memories.truncate(params.limit);
            encode(MemoryListResult { memories })
        }
        methods::MEMORY_SEARCH => {
            let params: MemorySearchParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let mut memories = state
                .store
                .search_memories(workspace_id, &params.query, params.limit)
                .await
                .map_err(store_error)?;
            memories.truncate(params.limit);
            encode(MemorySearchResult { memories })
        }
        methods::MEMORY_EPISODES => {
            let params: MemoryEpisodesParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let service = sbot_memory::episodes::EpisodicMemory::new(Arc::clone(&state.store));
            if let Some(task_id) = params.task_id {
                let chain = service
                    .chain_with_depth(
                        task_id,
                        params
                            .depth
                            .unwrap_or(sbot_memory::episodes::DEFAULT_CHAIN_DEPTH),
                    )
                    .await
                    .map_err(store_error)?
                    .ok_or_else(|| RpcError::new(app_codes::NOT_FOUND, "task_not_found"))?;
                let episodes = episode_values(&[chain.task])?;
                let related = episode_values(&chain.related)?;
                encode(MemoryEpisodesResult {
                    episodes,
                    runs: chain.runs,
                    related,
                    nodes: value_array(&chain.nodes)?,
                    edges: value_array(&chain.edges)?,
                    truncated: chain.truncated,
                })
            } else {
                let hits = service
                    .search(
                        workspace_id,
                        &sbot_memory::episodes::EpisodeSearch {
                            query: params.query,
                            thread_id: params.thread_id,
                            task_id: None,
                            limit: params.limit,
                            include_terminal: None,
                        },
                    )
                    .await
                    .map_err(store_error)?;
                encode(MemoryEpisodesResult {
                    episodes: episode_values(&hits)?,
                    runs: Vec::new(),
                    related: Vec::new(),
                    nodes: Vec::new(),
                    edges: Vec::new(),
                    truncated: false,
                })
            }
        }
        methods::MEMORY_VERSIONS => {
            let params: MemoryVersionsParams = parse_params(request)?;
            if params.limit == 0 {
                return Err(RpcError::new(app_codes::BAD_PARAMS, "invalid_params"));
            }
            let versions = state
                .store
                .list_memory_versions(params.memory_id, params.limit.min(1_000))
                .await
                .map_err(store_error)?;
            encode(MemoryVersionsResult {
                versions: versions.into_iter().map(memory_version).collect(),
            })
        }
        methods::MEMORY_CONFLICTS => {
            let params: MemoryConflictsParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let memory = state
                .store
                .get_memory(params.memory_id)
                .await
                .map_err(store_error)?
                .ok_or_else(|| RpcError::new(app_codes::NOT_FOUND, "not_found"))?;
            if memory.workspace_id != workspace_id {
                return Err(RpcError::new(app_codes::NOT_FOUND, "not_found"));
            }
            let conflicts = memory_service(state)
                .conflicts_for(params.memory_id)
                .await
                .map_err(memory_error)?;
            encode(MemoryConflictsResult { conflicts })
        }
        methods::MEMORY_PROMOTE => {
            let params: MemoryPromoteParams = parse_params(request)?;
            let actor = memory_actor(params.actor)?;
            let outcome = memory_service(state)
                .promote_to_core(params.memory_id, &actor)
                .await
                .map_err(memory_error)?;
            encode(MemoryPromoteResult {
                memory: outcome.memory,
            })
        }
        methods::MEMORY_REVIEW => {
            let params: MemoryReviewParams = parse_params(request)?;
            let actor = memory_actor(params.actor)?;
            let outcome = memory_service(state)
                .review_candidate(params.memory_id, params.approve, &actor)
                .await
                .map_err(memory_error)?;
            encode(MemoryReviewResult {
                memory: outcome.memory,
            })
        }
        methods::MEMORY_ROLLBACK => {
            let params: MemoryRollbackParams = parse_params(request)?;
            if params.version < 1 {
                return Err(RpcError::new(app_codes::BAD_PARAMS, "invalid_params"));
            }
            let actor = memory_actor(params.actor)?;
            let reason = params
                .reason
                .map(|text| text.trim().to_owned())
                .filter(|text| !text.is_empty());
            let memory = memory_service(state)
                .rollback(params.memory_id, params.version, &actor, reason.as_deref())
                .await
                .map_err(memory_error)?;
            encode(MemoryRollbackResult { memory })
        }
        methods::MEMORY_CREATE => {
            let params: MemoryCreateParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let now = Utc::now();
            let memory = Memory {
                id: MemoryId::new(),
                workspace_id,
                project_id: None,
                scope: params.scope.unwrap_or(MemoryScope::Workspace),
                scope_id: workspace_id.to_string(),
                tier: params.tier.unwrap_or(MemoryTier::Semantic),
                kind: params.kind.unwrap_or(MemoryKind::Fact),
                title: params.title,
                content: params.content,
                source: MemorySource::User,
                source_ref: params.source_ref,
                confidence: 1.0,
                sensitivity: Sensitivity::Internal,
                state: MemoryState::Active,
                pinned: params.pinned,
                superseded_by: None,
                valid_from: Some(now),
                valid_to: None,
                created_at: now,
                updated_at: now,
            };
            let memory = state
                .store
                .insert_memory(memory)
                .await
                .map_err(store_error)?;
            encode(MemoryCreateResult { memory })
        }
        methods::MEMORY_UPDATE => {
            let params: MemoryUpdateParams = parse_params(request)?;
            let invalid_confidence = params.confidence.is_some_and(|confidence| {
                !confidence.is_finite() || !(0.0..=1.0).contains(&confidence)
            });
            if invalid_confidence {
                return Err(RpcError::new(INVALID_PARAMS, "invalid_params"));
            }
            let mut memory = state
                .store
                .get_memory(params.memory_id)
                .await
                .map_err(store_error)?
                .ok_or_else(|| RpcError::new(app_codes::NOT_FOUND, "not_found"))?;
            if let Some(title) = params.title {
                memory.title = title;
            }
            if let Some(content) = params.content {
                memory.content = content;
            }
            if let Some(state_value) = params.state {
                memory.state = state_value;
            }
            if let Some(pinned) = params.pinned {
                memory.pinned = pinned;
            }
            if let Some(confidence) = params.confidence {
                memory.confidence = confidence;
            }
            let memory = state
                .store
                .update_memory(memory)
                .await
                .map_err(store_error)?;
            encode(MemoryUpdateResult { memory })
        }
        methods::MEMORY_DELETE => {
            let params: MemoryDeleteParams = parse_params(request)?;
            if params.hard {
                state
                    .store
                    .delete_memory(params.memory_id)
                    .await
                    .map_err(store_error)?;
            } else {
                let mut memory = state
                    .store
                    .get_memory(params.memory_id)
                    .await
                    .map_err(store_error)?
                    .ok_or_else(|| RpcError::new(app_codes::NOT_FOUND, "not_found"))?;
                memory.state = MemoryState::Deleted;
                state
                    .store
                    .update_memory(memory)
                    .await
                    .map_err(store_error)?;
            }
            encode(MemoryDeleteResult { deleted: true })
        }
        methods::MEMORY_EXPORT => {
            let params: MemoryExportParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let service = MemoryArchiveService::new(state.store.clone());
            let summary = service
                .export(
                    workspace_id,
                    params.path.as_str(),
                    ExportOptions {
                        include_archived: params.include_archived,
                        include_secret: params.include_secret,
                    },
                )
                .await
                .map_err(archive_error)?;
            let manifest = serde_json::to_value(&summary.manifest)
                .map_err(|_| RpcError::new(app_codes::INTERNAL, "internal_error"))?;
            encode(MemoryExportResult {
                path: summary.path.to_string_lossy().into_owned(),
                memories: summary.memories,
                skipped_secret: summary.skipped_secret,
                manifest,
            })
        }
        methods::MEMORY_IMPORT => {
            let params: MemoryImportParams = parse_params(request)?;
            let mode = parse_import_mode(&params.mode)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let service = MemoryArchiveService::new(state.store.clone());
            let summary = service
                .import(
                    workspace_id,
                    params.path.as_str(),
                    ImportOptions {
                        mode,
                        include_secret: params.include_secret,
                        promote_imported: params.promote_imported,
                        confirm: params.confirm,
                    },
                )
                .await
                .map_err(archive_error)?;
            encode(MemoryImportResult {
                mode: import_mode_name(summary.mode).to_owned(),
                read: summary.read,
                inserted: summary.inserted,
                duplicates: summary.duplicates,
                quarantined: summary.quarantined,
                replaced: summary.replaced,
                errors: summary.errors,
            })
        }
        methods::DIAGNOSTICS_EXPORT => {
            let params: DiagnosticsExportParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let result = crate::diagnostics::export(state, workspace_id, &params.path).await?;
            encode(result)
        }
        methods::PRIVACY_STATUS => {
            let _: PrivacyStatusParams = parse_params(request)?;
            encode(crate::privacy::status())
        }
        methods::AUDIT_LIST => {
            let params: AuditListParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let entries = state
                .store
                .list_audit_between(
                    workspace_id,
                    params.since,
                    params.until,
                    params.action.as_deref(),
                    params.limit,
                )
                .await
                .map_err(store_error)?;
            encode(AuditListResult {
                entries: entries.into_iter().map(audit_entry_view).collect(),
            })
        }
        methods::AUDIT_VERIFY => {
            let params: AuditVerifyParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let ok = state
                .store
                .verify_audit_chain(workspace_id)
                .await
                .map_err(store_error)?;
            let anchor = state
                .store
                .audit_anchor(workspace_id)
                .await
                .map_err(store_error)?
                .map(audit_anchor_view);
            encode(AuditVerifyResult { ok, anchor })
        }
        methods::AUDIT_EXPORT => {
            let params: AuditExportParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let path = validate_export_path(&params.path)?;
            let jsonl = state
                .store
                .export_audit_jsonl(workspace_id)
                .await
                .map_err(store_error)?;
            let local_token = state.authorizer.local_token();
            if !local_token.is_empty() && jsonl.contains(local_token) {
                tracing::error!("audit export contained the local token; refusing to write");
                return Err(RpcError::new(
                    app_codes::INTERNAL,
                    "audit_export_redaction_failed",
                ));
            }
            let bytes = jsonl.as_bytes();
            write_export_atomic(&path, bytes).map_err(|error| {
                tracing::warn!(kind = ?error.kind(), "audit export write failed");
                RpcError::new(app_codes::INTERNAL, "audit_export_write_failed")
            })?;
            encode(AuditExportResult {
                path: path.to_string_lossy().into_owned(),
                bytes: bytes.len() as u64,
                entries: jsonl.lines().count() as u64,
                generated_at: Utc::now(),
            })
        }
        methods::AUDIT_PRUNE => {
            let params: AuditPruneParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let report = state
                .store
                .prune_audit_before(workspace_id, params.before)
                .await
                .map_err(store_error)?;
            let anchor = state
                .store
                .audit_anchor(workspace_id)
                .await
                .map_err(store_error)?
                .map(audit_anchor_view);
            encode(AuditPruneResult {
                entries_pruned: report.entries_pruned,
                head_hash: report.head_hash,
                anchor,
            })
        }
        methods::CONTEXT_PACK_CREATE => {
            let params: ContextPackCreateParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            validate_context_sources(&params.sources)?;
            if let Some(task_id) = params.task_id {
                verify_task_workspace(state, workspace_id, task_id).await?;
            }
            let pack = ContextPack {
                id: ContextPackId::new(),
                workspace_id,
                task_id: None,
                name: params.name,
                sources: params.sources,
                state: ContextPackState::Active,
                created_at: Utc::now(),
            };
            let mut pack = state
                .store
                .create_context_pack(pack)
                .await
                .map_err(store_error)?;
            if let Some(task_id) = params.task_id {
                pack = state
                    .store
                    .attach_context_pack_to_task(pack.id, task_id)
                    .await
                    .map_err(store_error)?;
            }
            encode(ContextPackCreateResult { context_pack: pack })
        }
        methods::CONTEXT_PACK_LIST => {
            let params: ContextPackListParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let context_packs = state
                .store
                .list_context_packs(workspace_id, None)
                .await
                .map_err(store_error)?;
            encode(ContextPackListResult { context_packs })
        }
        methods::CONTEXT_PACK_GET => {
            let params: ContextPackGetParams = parse_params(request)?;
            let workspace_id =
                resolve_workspace(state, params.workspace_id.or(context.workspace_id)).await?;
            let pack = fetch_context_pack(state, workspace_id, params.context_pack_id).await?;
            encode(ContextPackGetResult { context_pack: pack })
        }
        methods::CONTEXT_PACK_UPDATE => {
            let params: ContextPackUpdateParams = parse_params(request)?;
            let workspace_id =
                resolve_workspace(state, params.workspace_id.or(context.workspace_id)).await?;
            fetch_context_pack(state, workspace_id, params.context_pack_id).await?;
            validate_context_sources(&params.sources)?;
            let pack = state
                .store
                .update_context_pack_sources(params.context_pack_id, params.sources)
                .await
                .map_err(store_error)?;
            encode(ContextPackUpdateResult { context_pack: pack })
        }
        methods::CONTEXT_PACK_DELETE => {
            let params: ContextPackDeleteParams = parse_params(request)?;
            let workspace_id =
                resolve_workspace(state, params.workspace_id.or(context.workspace_id)).await?;
            fetch_context_pack(state, workspace_id, params.context_pack_id).await?;
            state
                .store
                .delete_context_pack(params.context_pack_id)
                .await
                .map_err(store_error)?;
            encode(ContextPackDeleteResult { deleted: true })
        }
        methods::POLICY_GET => {
            let _: PolicyGetParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, context.workspace_id).await?;
            let settings = state
                .store
                .get_settings(workspace_id)
                .await
                .map_err(store_error)?;
            let default = sbot_policy::PolicyConfig::default();
            let (version, policy) = match settings.get("policy") {
                Some(policy) => {
                    let version = policy
                        .get("version")
                        .and_then(Value::as_u64)
                        .unwrap_or(default.version);
                    (version, policy.clone())
                }
                None => (
                    default.version,
                    serde_json::to_value(&default)
                        .map_err(|_| RpcError::new(app_codes::INTERNAL, "internal_error"))?,
                ),
            };
            let overview = state.engine.policy_overview().await;
            encode(PolicyGetResult {
                version,
                policy,
                rules: overview
                    .rules
                    .into_iter()
                    .map(|rule| PolicyRuleView {
                        id: rule.id,
                        effect: rule.effect,
                        risk: rule.risk,
                        reason: rule.reason,
                        approvers: rule.approvers,
                        hits: rule.hits,
                    })
                    .collect(),
            })
        }
        methods::POLICY_PREVIEW => {
            let params: PolicyPreviewParams = parse_params(request)?;
            let preview = state
                .engine
                .policy_preview(sbot_engine::PolicyPreviewRequest {
                    tool: params.tool,
                    arguments: params.arguments,
                    risk: params.risk,
                    autonomy: params.autonomy,
                    workspace_risk_ceiling: params.workspace_risk_ceiling,
                })
                .await
                .map_err(engine_error)?;
            encode(PolicyPreviewResult {
                decision: preview.decision,
                rule_id: preview.rule_id,
                reason: preview.reason,
                ttl_secs: preview.ttl_secs,
            })
        }
        methods::COST_SUMMARY => {
            let params: CostSummaryParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            encode(cost_summary_for(state, context, workspace_id, Utc::now()).await?)
        }
        methods::COST_BUDGET_GET => {
            let params: CostBudgetGetParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let (budget, status) = cost_budget_snapshot(state, workspace_id, Utc::now()).await?;
            encode(CostBudgetGetResult { budget, status })
        }
        methods::COST_BUDGET_SET => {
            let params: CostBudgetSetParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            for value in [params.daily_micros, params.monthly_micros]
                .into_iter()
                .flatten()
            {
                if value == 0 {
                    return Err(RpcError::new(app_codes::BAD_PARAMS, "invalid_budget"));
                }
            }
            let alert_at_percent = params
                .alert_at_percent
                .unwrap_or(sbot_protocol::params::DEFAULT_COST_ALERT_PERCENT);
            if !(1..=100).contains(&alert_at_percent) {
                return Err(RpcError::new(
                    app_codes::BAD_PARAMS,
                    "invalid_alert_percent",
                ));
            }
            let budget = CostBudgetSettings {
                daily_micros: params.daily_micros,
                monthly_micros: params.monthly_micros,
                alert_at_percent,
            };
            let mut settings = state
                .store
                .get_settings(workspace_id)
                .await
                .map_err(store_error)?;
            let object = settings
                .as_object_mut()
                .ok_or_else(|| RpcError::new(app_codes::INTERNAL, "internal_error"))?;
            object.insert(
                "budget".to_owned(),
                serde_json::to_value(&budget)
                    .map_err(|_| RpcError::new(app_codes::INTERNAL, "internal_error"))?,
            );
            state
                .store
                .set_settings(workspace_id, settings)
                .await
                .map_err(store_error)?;
            if let Err(error) = state
                .store
                .append_audit(
                    workspace_id,
                    &context.principal_id,
                    "cost_budget_updated",
                    &workspace_id.to_string(),
                    json!({
                        "daily_micros": budget.daily_micros,
                        "monthly_micros": budget.monthly_micros,
                        "alert_at_percent": budget.alert_at_percent,
                    }),
                )
                .await
            {
                tracing::error!(error = %error, "failed to record the cost budget audit entry");
            }
            let (budget, status) = cost_budget_snapshot(state, workspace_id, Utc::now()).await?;
            encode(CostBudgetGetResult { budget, status })
        }
        methods::COST_EXPORT => {
            let params: CostExportParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let path = validate_export_path(&params.path)?;
            let generated_at = Utc::now();
            let summary = cost_summary_for(state, context, workspace_id, generated_at).await?;
            let bytes = match params.format {
                CostExportFormat::Csv => render_cost_csv(&summary).into_bytes(),
                CostExportFormat::Json => render_cost_json(&summary, generated_at)?,
            };
            write_export_atomic(&path, &bytes).map_err(|error| {
                tracing::warn!(kind = ?error.kind(), "cost export write failed");
                RpcError::new(app_codes::INTERNAL, "cost_export_write_failed")
            })?;
            let exported_path = path.to_string_lossy().into_owned();
            if let Err(error) = state
                .store
                .append_audit(
                    workspace_id,
                    &context.principal_id,
                    "cost_exported",
                    &exported_path,
                    json!({
                        "path": exported_path,
                        "bytes": bytes.len() as u64,
                        "format": params.format,
                    }),
                )
                .await
            {
                tracing::error!(error = %error, "failed to record the cost export audit entry");
            }
            encode(CostExportResult {
                path: exported_path,
                bytes: bytes.len() as u64,
                format: params.format,
                generated_at,
            })
        }
        methods::SETTINGS_GET => {
            let _: SettingsGetParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, context.workspace_id).await?;
            let settings = state
                .store
                .get_settings(workspace_id)
                .await
                .map_err(store_error)?;
            encode(SettingsGetResult { settings })
        }
        methods::SETTINGS_UPDATE => {
            let params: SettingsUpdateParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, context.workspace_id).await?;
            state
                .store
                .set_settings(workspace_id, params.settings)
                .await
                .map_err(store_error)?;
            Ok(json!({}))
        }
        methods::MODEL_GATEWAY_GET => {
            let _: ModelGatewayGetParams = parse_params(request)?;
            let view = state.engine.model_gateway_view().map_err(engine_error)?;
            encode(model_gateway_view(view))
        }
        methods::MODEL_PROVIDER_SAVE => {
            let params: ModelProviderSaveParams = parse_params(request)?;
            let provider_id = params.provider.id.clone();
            let input = model_provider_input(params)?;
            let view = state
                .engine
                .model_provider_save(input)
                .await
                .map_err(engine_error)?;
            audit_model_change(
                state,
                &context,
                "model.provider.saved",
                &provider_id,
                json!({ "providers": view.providers.len() }),
            )
            .await;
            encode(model_gateway_view(view))
        }
        methods::MODEL_PROVIDER_DELETE => {
            let params: ModelProviderDeleteParams = parse_params(request)?;
            let view = state
                .engine
                .model_provider_delete(&params.provider_id, params.force)
                .await
                .map_err(engine_error)?;
            audit_model_change(
                state,
                &context,
                "model.provider.deleted",
                &params.provider_id,
                json!({ "force": params.force }),
            )
            .await;
            encode(model_gateway_view(view))
        }
        methods::MODEL_PROVIDER_SET_ENABLED => {
            let params: ModelProviderSetEnabledParams = parse_params(request)?;
            let view = state
                .engine
                .model_provider_set_enabled(&params.provider_id, params.enabled, params.force)
                .await
                .map_err(engine_error)?;
            audit_model_change(
                state,
                &context,
                "model.provider.enabled",
                &params.provider_id,
                json!({ "enabled": params.enabled, "force": params.force }),
            )
            .await;
            encode(model_gateway_view(view))
        }
        methods::MODEL_PROVIDER_REORDER => {
            let params: ModelProviderReorderParams = parse_params(request)?;
            let view = state
                .engine
                .model_provider_reorder(params.provider_ids)
                .await
                .map_err(engine_error)?;
            audit_model_change(
                state,
                &context,
                "model.provider.reordered",
                "providers",
                json!({ "providers": view.providers.len() }),
            )
            .await;
            encode(model_gateway_view(view))
        }
        methods::MODEL_PROVIDER_TEST => {
            let params: ModelProviderTestParams = parse_params(request)?;
            let result = state
                .engine
                .model_provider_test(&params.provider_id, params.model_id.as_deref())
                .await
                .map_err(engine_error)?;
            encode(ModelProviderTestResult {
                ok: result.ok,
                provider_id: result.provider_id,
                model_id: result.model_id,
                latency_ms: result.latency_ms,
                category: result.category,
                detail: result.detail,
            })
        }
        methods::MODEL_CATALOG_FETCH => {
            let params: ModelCatalogFetchParams = parse_params(request)?;
            let models = state
                .engine
                .model_catalog_fetch(&params.provider_id)
                .await
                .map_err(engine_error)?;
            encode(ModelCatalogFetchResult {
                provider_id: params.provider_id,
                models: models
                    .into_iter()
                    .map(|model| ModelCatalogEntry {
                        id: model.id,
                        display_name: model.display_name,
                        reasoning: model.reasoning.map(reasoning_view),
                    })
                    .collect(),
            })
        }
        methods::MODEL_ROLE_SET => {
            let params: ModelRoleSetParams = parse_params(request)?;
            let view = state
                .engine
                .model_role_set(&params.role, params.model)
                .await
                .map_err(engine_error)?;
            audit_model_change(
                state,
                &context,
                "model.role.updated",
                &params.role,
                json!({}),
            )
            .await;
            encode(model_gateway_view(view))
        }
        methods::ONBOARDING_STATUS => {
            let params: OnboardingStatusParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let status = onboarding_status_for(state, workspace_id).await?;
            encode(OnboardingStatusResult { status })
        }
        methods::ONBOARDING_START => {
            let params: OnboardingStartParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let record = onboarding_start_record(state, workspace_id).await?;
            let status = onboarding_status_from(state, workspace_id, record).await?;
            encode(OnboardingStatusResult { status })
        }
        methods::ONBOARDING_COMPLETE => {
            let params: OnboardingCompleteParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let record = onboarding_complete_record(state, workspace_id).await?;
            let status = onboarding_status_from(state, workspace_id, record).await?;
            encode(OnboardingStatusResult { status })
        }
        methods::SYNC_SUBSCRIBE => {
            let params: SyncSubscribeParams = parse_params(request)?;
            let _ = params.last_seq;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let stats = state.store.stats(workspace_id).await.map_err(store_error)?;
            let latest_seq = state
                .store
                .latest_seq(workspace_id)
                .await
                .map_err(store_error)?;
            encode(SyncStatusResult {
                latest_seq,
                event_count: stats.events,
                workspace_id: Some(workspace_id),
            })
        }
        methods::SYNC_SINCE => {
            let params: SyncSinceParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let limit = params.limit.clamp(1, 1000);
            let events = state
                .store
                .events_since(workspace_id, params.last_seq, limit)
                .await
                .map_err(store_error)?;
            let latest_seq = state
                .store
                .latest_seq(workspace_id)
                .await
                .map_err(store_error)?;
            let last_returned = events
                .last()
                .map(|event| event.seq)
                .unwrap_or(params.last_seq);
            encode(SyncSinceResult {
                has_more: events.len() == limit && latest_seq > last_returned,
                events,
                latest_seq,
            })
        }
        methods::SYNC_STATUS => {
            let _: SyncStatusResultParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, context.workspace_id).await?;
            let stats = state.store.stats(workspace_id).await.map_err(store_error)?;
            let latest_seq = state
                .store
                .latest_seq(workspace_id)
                .await
                .map_err(store_error)?;
            encode(SyncStatusResult {
                latest_seq,
                event_count: stats.events,
                workspace_id: Some(workspace_id),
            })
        }
        methods::CONTROL_STATUS => {
            let _: ServerInfoParams = parse_params(request)?;
            let snapshot = state
                .authorizer
                .pairing()
                .control_snapshot()
                .map_err(pairing_error)?;
            encode(ControlStatusResult {
                role: context.role_label().to_owned(),
                controller: snapshot.controller,
                viewers: snapshot.viewers,
                stale: snapshot.stale,
            })
        }
        methods::CONTROL_TAKE_OVER => {
            let _: ServerInfoParams = parse_params(request)?;
            let pairing = state.authorizer.pairing();
            if context.local {
                let previous = pairing.take_over_local().map_err(pairing_error)?;
                tracing::info!(
                    previous = previous.as_ref().map(|info| info.client_id.as_str()),
                    "local client took control"
                );
                let aggregate = previous
                    .as_ref()
                    .map(|info| info.client_id.clone())
                    .unwrap_or_else(|| "local".to_owned());
                if let Ok(workspace_id) = resolve_workspace(state, None).await {
                    record_control_change(
                        state,
                        workspace_id,
                        &aggregate,
                        json!({"role": "local", "previous_controller": &previous}),
                    )
                    .await;
                }
                Ok(json!({
                    "role": "local",
                    "controller": Value::Null,
                    "previous_controller": previous,
                }))
            } else {
                let key = context.pairing_key.as_deref().ok_or_else(not_controller)?;
                let outcome = pairing.take_over(key).map_err(pairing_error)?;
                tracing::info!(
                    controller = %outcome.controller.client_id,
                    previous = outcome
                        .previous_controller
                        .as_ref()
                        .map(|info| info.client_id.as_str()),
                    "paired client took control"
                );
                if let Ok(workspace_id) = resolve_workspace(state, context.workspace_id).await {
                    record_control_change(
                        state,
                        workspace_id,
                        &outcome.controller.client_id,
                        json!({
                            "role": "controller",
                            "controller": &outcome.controller,
                            "previous_controller": &outcome.previous_controller,
                        }),
                    )
                    .await;
                }
                Ok(json!({
                    "role": "controller",
                    "controller": outcome.controller,
                    "previous_controller": outcome.previous_controller,
                }))
            }
        }
        methods::PAIRING_CREATE => {
            let params: PairingCreateParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            if state
                .store
                .get_workspace(workspace_id)
                .await
                .map_err(store_error)?
                .is_none()
            {
                return Err(RpcError::new(app_codes::NOT_FOUND, "not_found"));
            }
            let max_risk = params.max_risk.unwrap_or(RiskLevel::R2);
            let endpoint = params.endpoint.unwrap_or_else(|| {
                state
                    .public_endpoint
                    .clone()
                    .unwrap_or_else(|| default_endpoint(state.bind, state.tls))
            });
            let mode = params.connection_mode.unwrap_or_else(|| "quick".to_owned());
            let session = state
                .authorizer
                .pairing()
                .create_session(endpoint, mode, workspace_id, max_risk)
                .map_err(pairing_error)?;
            encode(PairingCreateResult {
                sid: session.sid,
                code: session.code,
                endpoint: session.endpoint,
                protocol_version: session.protocol_version,
                expires_at: session.expires_at,
                workspace_id: session.workspace_id,
                max_risk: session.max_risk,
            })
        }
        methods::PAIRING_CLAIM => {
            let params: PairingClaimParams = parse_params(request)?;
            let claimed = state
                .authorizer
                .pairing()
                .claim(
                    &params.sid,
                    &params.code,
                    params.device_name,
                    params.platform,
                )
                .map_err(pairing_error)?;
            encode(PairingClaimResult {
                token: claimed.token,
                workspace_id: claimed.workspace_id,
                max_risk: claimed.max_risk,
                expires_at: claimed.expires_at,
                capabilities: claimed.capabilities,
            })
        }
        methods::PAIRING_STATUS => {
            let params: PairingStatusParams = parse_params(request)?;
            let session = state
                .authorizer
                .pairing()
                .session(&params.sid)
                .map_err(pairing_error)?;
            encode(PairingStatusResult {
                sid: session.sid,
                claimed: session.claimed,
                expires_at: session.expires_at,
            })
        }
        methods::PAIRING_REVOKE => {
            let params: PairingRevokeParams = parse_params(request)?;
            state
                .authorizer
                .pairing()
                .revoke(&params.sid)
                .map_err(pairing_error)?;
            Ok(json!({}))
        }
        methods::WATCHDOG_STATUS => {
            let _: ServerInfoParams = parse_params(request)?;
            let snapshot = state.engine.watchdog_status().await.map_err(engine_error)?;
            encode(watchdog_result(snapshot)?)
        }
        methods::WATCHDOG_TICK => {
            let params: WatchdogTickParams = parse_params(request)?;
            let external = match (params.pid, params.hostname, params.version) {
                (Some(pid), Some(hostname), Some(version)) => {
                    Some(sbot_engine::ExternalWatchdogReport {
                        pid,
                        hostname,
                        version,
                    })
                }
                _ => None,
            };
            let snapshot = state
                .engine
                .watchdog_tick_now(external)
                .await
                .map_err(engine_error)?;
            encode(watchdog_result(snapshot)?)
        }
        methods::WATCHDOG_ASK => {
            let params: WatchdogAskParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let outcome = state
                .engine
                .ask_watchdog(workspace_id, params.message)
                .await
                .map_err(engine_error)?;
            encode(WatchdogAskResult {
                bot_id: outcome.bot_id,
                message: outcome.message,
            })
        }
        methods::WATCHDOG_RULES_PROPOSE => {
            let params: WatchdogRulesProposeParams = parse_params(request)?;
            let proposal = state
                .engine
                .propose_watchdog_rules(sbot_engine::WatchdogRulesPatch {
                    no_progress_secs: params.no_progress_secs,
                    prompt_secs: params.prompt_secs,
                    restart_secs: params.restart_secs,
                    terminate_secs: params.terminate_secs,
                    long_task_grace_secs: params.long_task_grace_secs,
                    loop_repeat_threshold: params.loop_repeat_threshold,
                    error_threshold: params.error_threshold,
                    backlog_threshold: params.backlog_threshold,
                    provider_error_threshold: params.provider_error_threshold,
                    long_task_tools: params.long_task_tools,
                })
                .await
                .map_err(engine_error)?;
            encode(WatchdogRulesProposalResult {
                proposal_id: proposal.proposal_id,
                expires_at: proposal.expires_at,
                current: serde_json::to_value(proposal.current)
                    .map_err(|_| RpcError::new(app_codes::INTERNAL, "internal_error"))?,
                proposed: serde_json::to_value(proposal.proposed)
                    .map_err(|_| RpcError::new(app_codes::INTERNAL, "internal_error"))?,
            })
        }
        methods::WATCHDOG_RULES_APPLY => {
            let params: WatchdogRulesApplyParams = parse_params(request)?;
            let config = state
                .engine
                .apply_watchdog_rules(params.proposal_id)
                .await
                .map_err(engine_error)?;
            encode(WatchdogRulesApplyResult {
                config: serde_json::to_value(config)
                    .map_err(|_| RpcError::new(app_codes::INTERNAL, "internal_error"))?,
            })
        }
        methods::WATCHDOG_DIAGNOSE => {
            let params: WatchdogDiagnoseParams = parse_params(request)?;
            let diagnosis = state
                .engine
                .diagnose_task(params.task_id)
                .await
                .map_err(engine_error)?;
            let value = serde_json::to_value(diagnosis)
                .map_err(|_| RpcError::new(app_codes::INTERNAL, "internal_error"))?;
            let result: WatchdogDiagnoseResult = serde_json::from_value(value)
                .map_err(|_| RpcError::new(app_codes::INTERNAL, "internal_error"))?;
            encode(result)
        }
        methods::SERVER_HEALTH => {
            let _: ServerInfoParams = parse_params(request)?;
            encode(ServerHealthResult {
                ok: true,
                version: env!("CARGO_PKG_VERSION").to_owned(),
                protocol_version: sbot_protocol::PROTOCOL_VERSION,
                uptime_secs: state.started_at.elapsed().as_secs(),
            })
        }
        methods::SERVER_INFO => {
            let _: ServerInfoParams = parse_params(request)?;
            let workspace_id = state
                .store
                .list_workspaces()
                .await
                .ok()
                .and_then(|workspaces| workspaces.first().map(|workspace| workspace.id));
            encode(ServerInfoResult {
                version: env!("CARGO_PKG_VERSION").to_owned(),
                protocol_version: sbot_protocol::PROTOCOL_VERSION,
                workspace_id,
                model: state.model_name.clone(),
                tls: state.tls,
                tunnel: state.public_endpoint.clone(),
                tunnel_mode: state.tunnel_mode.clone(),
                tunnel_demo_only: state.tunnel_demo_only,
            })
        }
        methods::HEALTH_STATUS => {
            let params: HealthStatusParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            encode(crate::health::status(state, workspace_id, context.role_label()).await)
        }
        methods::HEALTH_TEST => {
            let params: HealthTestParams = parse_params(request)?;
            let target = params.target.trim();
            // A model probe performs a real completion and may cost tokens.
            // Channel/device/tunnel/storage probes are read-only.
            if target == "model" {
                require(context, "task.write")?;
                if !context.is_controller() {
                    return Err(not_controller());
                }
            }
            let workspace_id = resolve_workspace(state, context.workspace_id).await?;
            match crate::health::probe(state, workspace_id, target).await {
                Ok(result) => encode(result),
                Err(crate::health::InvalidTarget) => {
                    Err(RpcError::new(app_codes::BAD_PARAMS, "invalid_target"))
                }
            }
        }
        _ => Err(RpcError::new(
            METHOD_NOT_FOUND,
            format!("method not found: {}", request.method),
        )),
    }
}

/// Accepts `{}` (or an absent params object) for methods without parameters.
#[derive(Debug, Default, serde::Deserialize)]
struct SyncStatusResultParams {}

#[derive(Debug, Default, serde::Deserialize)]
struct ServerInfoParams {}

#[derive(Debug, Default, serde::Deserialize)]
struct SyncSubscribeParams {
    #[serde(default)]
    workspace_id: Option<WorkspaceId>,
    #[serde(default)]
    last_seq: u64,
}

async fn verify_task_workspace(
    state: &ServerState,
    workspace_id: WorkspaceId,
    task_id: TaskId,
) -> Result<(), RpcError> {
    let task = state
        .store
        .get_task(task_id)
        .await
        .map_err(store_error)?
        .ok_or_else(|| RpcError::new(app_codes::NOT_FOUND, "not_found"))?;
    if task.workspace_id != workspace_id {
        return Err(RpcError::new(app_codes::BAD_PARAMS, "invalid_params"));
    }
    Ok(())
}

async fn fetch_context_pack(
    state: &ServerState,
    workspace_id: WorkspaceId,
    pack_id: ContextPackId,
) -> Result<ContextPack, RpcError> {
    let pack = state
        .store
        .get_context_pack(pack_id)
        .await
        .map_err(store_error)?
        .ok_or_else(|| RpcError::new(app_codes::NOT_FOUND, "not_found"))?;
    if pack.workspace_id != workspace_id {
        return Err(RpcError::new(app_codes::NOT_FOUND, "not_found"));
    }
    Ok(pack)
}

/// Reject absolute/traversal paths and non-HTTP(S) or credential-bearing URLs.
fn validate_context_sources(sources: &[ContextSource]) -> Result<(), RpcError> {
    for source in sources {
        match source.kind {
            ContextSourceKind::File | ContextSourceKind::Folder => {
                let uri = source.uri.trim();
                let path = Path::new(uri);
                let escapes = path.is_absolute()
                    || uri.contains('\\')
                    || path.components().any(|component| {
                        matches!(
                            component,
                            Component::ParentDir | Component::RootDir | Component::Prefix(_)
                        )
                    });
                if uri.is_empty() || escapes {
                    return Err(RpcError::new(app_codes::BAD_PARAMS, "invalid_source_uri")
                        .with_data(json!({
                            "reason": "file and folder sources must be workspace-relative",
                        })));
                }
            }
            ContextSourceKind::Url => {
                let url = Url::parse(source.uri.trim())
                    .map_err(|_| RpcError::new(app_codes::BAD_PARAMS, "invalid_source_uri"))?;
                if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
                    return Err(RpcError::new(app_codes::BAD_PARAMS, "invalid_source_uri")
                        .with_data(json!({"reason": "only http(s) URLs are allowed"})));
                }
                if !url.username().is_empty() || url.password().is_some() {
                    return Err(RpcError::new(app_codes::BAD_PARAMS, "invalid_source_uri")
                        .with_data(json!({"reason": "URL credentials are not allowed"})));
                }
            }
        }
    }
    Ok(())
}

/// Maximum characters of an event payload rendered into the markdown timeline.
const EVENT_SUMMARY_CHARS: usize = 500;

/// Escape only the characters that would break the generated markdown.
fn md_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '\\' => out.push_str("\\\\"),
            '|' => out.push_str("\\|"),
            '\n' | '\r' => out.push(' '),
            _ => out.push(character),
        }
    }
    out
}

/// Wire (snake_case) label for an enum, avoiding `Debug` spellings.
fn wire_label<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_else(|| "unknown".to_owned())
}

fn payload_summary(payload: &Value) -> String {
    let raw = serde_json::to_string(payload).unwrap_or_default();
    if raw.chars().count() <= EVENT_SUMMARY_CHARS {
        return raw;
    }
    let mut summary: String = raw.chars().take(EVENT_SUMMARY_CHARS - 3).collect();
    summary.push_str("...");
    summary
}

fn render_task_markdown(detail: &TaskDetail) -> String {
    let task = &detail.task;
    let mut out = String::new();
    out.push_str(&format!("# {}\n\n", md_escape(&task.title)));
    out.push_str("| Field | Value |\n| --- | --- |\n");
    let rows = [
        ("Task ID", task.id.to_string()),
        ("Workspace", task.workspace_id.to_string()),
        ("State", wire_label(&task.state)),
        ("Source", task.mandate.source.clone()),
        (
            "Thread",
            task.thread_id
                .map_or_else(|| "-".to_owned(), |thread| thread.to_string()),
        ),
        ("Created", task.created_at.to_rfc3339()),
        (
            "Ended",
            task.ended_at
                .map_or_else(|| "-".to_owned(), |ended| ended.to_rfc3339()),
        ),
        ("Policy version", task.policy_version.to_string()),
        ("Autonomy", task.mandate.autonomy.to_string()),
        ("Risk ceiling", task.mandate.risk_ceiling.to_string()),
    ];
    for (field, value) in rows {
        out.push_str(&format!("| {field} | {} |\n", md_escape(&value)));
    }

    out.push_str("\n## Mandate\n\n");
    out.push_str(&format!("Goal: {}\n\n", md_escape(&task.mandate.goal)));
    if !task.mandate.scope.is_empty() {
        out.push_str(&format!(
            "Scope: {}\n\n",
            md_escape(&task.mandate.scope.join(", "))
        ));
    }
    out.push_str(&format!(
        "Created by: {}\n\n",
        md_escape(&task.mandate.created_by)
    ));
    if let Some(notes) = &task.mandate.notes {
        out.push_str(&format!("Notes: {}\n\n", md_escape(notes)));
    }

    out.push_str("## Report\n\n");
    let report = detail.runs.iter().rev().find_map(|run| run.report.as_ref());
    if let Some(report) = report {
        out.push_str(&format!("{}\n\n", md_escape(&report.summary)));
        out.push_str(&format!("- Cost: {} micros\n", report.cost_micros));
        out.push_str(&format!("- Duration: {} ms\n", report.duration_ms));
        if !report.citations.is_empty() {
            out.push_str(&format!(
                "- Citations: {}\n",
                md_escape(&report.citations.join(", "))
            ));
        }
        if !report.artifacts.is_empty() {
            let ids: Vec<String> = report.artifacts.iter().map(ToString::to_string).collect();
            out.push_str(&format!("- Artifacts: {}\n", ids.join(", ")));
        }
    } else {
        out.push_str("No final report.\n");
    }

    out.push_str("\n## Runs\n\n");
    out.push_str("| Run | State | Model | Started | Ended |\n| --- | --- | --- | --- | --- |\n");
    for run in &detail.runs {
        out.push_str(&format!(
            "| {} | {} | {} | {} | {} |\n",
            run.id,
            wire_label(&run.state),
            md_escape(run.model.as_deref().unwrap_or("-")),
            run.started_at.to_rfc3339(),
            run.ended_at
                .map_or_else(|| "-".to_owned(), |ended| ended.to_rfc3339()),
        ));
    }

    out.push_str("\n## Approvals\n\n");
    if detail.approvals.is_empty() {
        out.push_str("No approvals.\n");
    } else {
        out.push_str(
            "| Risk | State | Decided by | Tool | Summary | Requested | Expires |\n\
             | --- | --- | --- | --- | --- | --- | --- |\n",
        );
        for approval in &detail.approvals {
            out.push_str(&format!(
                "| {} | {} | {} | {} | {} | {} | {} |\n",
                approval.risk,
                wire_label(&approval.state),
                md_escape(approval.decided_by.as_deref().unwrap_or("-")),
                md_escape(&approval.action.tool),
                md_escape(&approval.action.summary),
                approval.requested_at.to_rfc3339(),
                approval.expires_at.to_rfc3339(),
            ));
        }
    }

    out.push_str("\n## Receipt\n\n");
    match &detail.receipt {
        Some(receipt) => {
            out.push_str(&format!("State: {}\n\n", wire_label(&receipt.state)));
            if receipt.actions.is_empty() {
                out.push_str("No receipt actions.\n");
            } else {
                out.push_str(
                    "| Tool | Summary | Affected | Cost (micros) | Duration (ms) | Reversible |\n\
                     | --- | --- | --- | --- | --- | --- |\n",
                );
                for action in &receipt.actions {
                    out.push_str(&format!(
                        "| {} | {} | {} | {} | {} | {} |\n",
                        md_escape(&action.tool),
                        md_escape(&action.summary),
                        md_escape(action.affected.as_deref().unwrap_or("-")),
                        action.cost_micros,
                        action.duration_ms,
                        action.reversible,
                    ));
                }
            }
        }
        None => out.push_str("No receipt.\n"),
    }

    out.push_str("\n## Artifacts\n\n");
    if detail.artifacts.is_empty() {
        out.push_str("No artifacts.\n");
    } else {
        for artifact in &detail.artifacts {
            out.push_str(&format!(
                "- {}: {} ({})\n",
                md_escape(&artifact.kind),
                md_escape(&artifact.uri),
                artifact.created_at.to_rfc3339(),
            ));
        }
    }

    out.push_str("\n## Timeline\n\n");
    for event in &detail.events {
        out.push_str(&format!(
            "- {} seq={} {} {}\n",
            event.ts.to_rfc3339(),
            event.seq,
            wire_label(&event.kind),
            md_escape(&payload_summary(&event.payload)),
        ));
    }
    out
}

fn render_task_json(
    detail: &TaskDetail,
    generated_at: chrono::DateTime<Utc>,
) -> Result<Vec<u8>, RpcError> {
    let document = json!({
        "generated_at": generated_at,
        "task": &detail.task,
        "runs": &detail.runs,
        "artifacts": &detail.artifacts,
        "approvals": &detail.approvals,
        "receipt": &detail.receipt,
        "events": &detail.events,
    });
    serde_json::to_vec_pretty(&document)
        .map_err(|_| RpcError::new(app_codes::INTERNAL, "internal_error"))
}

/// Upper bound for tasks listed in one workspace manifest. Runs, artifacts and
/// receipts are exported for exactly those tasks.
const WORKSPACE_EXPORT_TASK_LIMIT: usize = 5_000;

/// Documented limitation embedded in every manifest.
const WORKSPACE_EXPORT_NOTE: &str = "Portable inspection and partial-migration artifact. Raw events, audit entries, channel configuration/secrets and memory vectors are intentionally excluded. For a complete restorable snapshot use `sbotd --backup-to` and `sbotd --restore-from`.";

/// Bounds for one `projects.overview` response.
const PROJECT_OVERVIEW_TASK_LIMIT: usize = 200;
const PROJECT_OVERVIEW_ITEM_LIMIT: usize = 1_000;
const PROJECT_OVERVIEW_MEMORY_LIMIT: usize = 200;

/// Bounds for one `threads.get` response.
const THREAD_TRIGGER_LIMIT: usize = 50;
const THREAD_TRIGGER_TEXT_MAX: usize = 500;
const THREAD_TASK_LIMIT: usize = 100;
const THREAD_SUBSCRIPTION_LIMIT: usize = 500;

/// Clip untrusted trigger text at a UTF-8 boundary and report whether the
/// stored text was longer. The web console renders the excerpt as text.
fn clip_thread_trigger_text(text: &str) -> (String, bool) {
    if text.chars().count() <= THREAD_TRIGGER_TEXT_MAX {
        return (text.to_owned(), false);
    }
    (text.chars().take(THREAD_TRIGGER_TEXT_MAX).collect(), true)
}

/// Assemble the portable manifest for `workspace.export`.
///
/// Tasks are capped at [`WORKSPACE_EXPORT_TASK_LIMIT`]; child rows are exported
/// for those tasks only. Channel `config` is never read into the manifest.
async fn build_workspace_manifest(
    state: &ServerState,
    workspace: Workspace,
    exported_at: chrono::DateTime<Utc>,
) -> Result<WorkspaceExportManifest, RpcError> {
    let workspace_id = workspace.id;
    let tasks = state
        .store
        .list_tasks(workspace_id, None, WORKSPACE_EXPORT_TASK_LIMIT)
        .await
        .map_err(store_error)?;

    let mut runs = Vec::new();
    let mut artifacts = Vec::new();
    let mut receipts = Vec::new();
    for task in &tasks {
        runs.extend(state.store.list_runs(task.id).await.map_err(store_error)?);
        artifacts.extend(
            state
                .store
                .list_artifacts(task.id)
                .await
                .map_err(store_error)?,
        );
        if let Some(receipt) = state
            .store
            .get_receipt(task.id)
            .await
            .map_err(store_error)?
        {
            receipts.push(receipt);
        }
    }

    let approvals = state
        .store
        .list_approvals(workspace_id, None)
        .await
        .map_err(store_error)?;
    let memories = state
        .store
        .list_memories(workspace_id, None)
        .await
        .map_err(store_error)?;
    let context_packs = state
        .store
        .list_context_packs(workspace_id, None)
        .await
        .map_err(store_error)?;
    let channels: Vec<WorkspaceExportChannel> = state
        .store
        .list_channels(workspace_id)
        .await
        .map_err(store_error)?
        .into_iter()
        .map(|channel| WorkspaceExportChannel {
            id: channel.id,
            kind: channel.kind,
            enabled: channel.enabled,
            read_position: channel.read_position,
            created_at: channel.created_at,
        })
        .collect();
    let threads = state
        .store
        .list_threads(workspace_id)
        .await
        .map_err(store_error)?;
    let mut triggers = Vec::new();
    for thread in &threads {
        triggers.extend(
            state
                .store
                .list_triggers(thread.id)
                .await
                .map_err(store_error)?,
        );
    }

    let counts = WorkspaceExportCounts {
        tasks: tasks.len() as u64,
        runs: runs.len() as u64,
        approvals: approvals.len() as u64,
        artifacts: artifacts.len() as u64,
        receipts: receipts.len() as u64,
        memories: memories.len() as u64,
        context_packs: context_packs.len() as u64,
        channels: channels.len() as u64,
        threads: threads.len() as u64,
        triggers: triggers.len() as u64,
    };

    Ok(WorkspaceExportManifest {
        format_version: 1,
        exported_at,
        settings: workspace.settings.clone(),
        workspace,
        channels,
        tasks,
        runs,
        approvals,
        artifacts,
        receipts,
        memories,
        context_packs,
        threads,
        triggers,
        counts,
        migration_note: WORKSPACE_EXPORT_NOTE.to_owned(),
    })
}

/// Build the cost summary shared by `cost.summary` and `cost.export`.
///
/// Model/tool totals keep the historical bounded scan over the newest 500
/// tasks; receipt-based dimensions, budget usage and by-workspace totals come
/// from workspace-scoped SQL aggregation.
async fn cost_summary_for(
    state: &ServerState,
    context: &AuthContext,
    workspace_id: WorkspaceId,
    now: chrono::DateTime<Utc>,
) -> Result<CostSummaryResult, RpcError> {
    let tasks = state
        .store
        .list_tasks(workspace_id, None, 500)
        .await
        .map_err(store_error)?;
    let task_count = tasks.len();
    let mut by_tool: HashMap<String, CostBucket> = HashMap::new();
    let mut by_model: HashMap<String, CostBucket> = HashMap::new();
    let mut receipt_total = 0u64;
    let mut report_total = 0u64;

    for task in &tasks {
        for run in state.store.list_runs(task.id).await.map_err(store_error)? {
            let model = run.model.unwrap_or_else(|| "unknown".to_owned());
            let bucket = by_model.entry(model.clone()).or_insert(CostBucket {
                name: model,
                micros: 0,
                calls: 0,
            });
            bucket.calls += 1;
            if let Some(report) = run.report {
                bucket.micros += report.cost_micros;
                report_total += report.cost_micros;
            }
        }
        if let Some(receipt) = state
            .store
            .get_receipt(task.id)
            .await
            .map_err(store_error)?
        {
            for action in receipt.actions {
                receipt_total += action.cost_micros;
                let bucket = by_tool.entry(action.tool.clone()).or_insert(CostBucket {
                    name: action.tool,
                    micros: 0,
                    calls: 0,
                });
                bucket.micros += action.cost_micros;
                bucket.calls += 1;
            }
        }
    }

    let today = state
        .store
        .cost_totals(workspace_id, utc_day_start(now))
        .await
        .map_err(store_error)?;
    let month = state
        .store
        .cost_totals(workspace_id, utc_month_start(now))
        .await
        .map_err(store_error)?;
    let settings = state
        .store
        .get_settings(workspace_id)
        .await
        .map_err(store_error)?;
    let budget_settings = budget_from_settings(&settings);
    let budget = cost_budget_status(&budget_settings, today.micros, month.micros);

    let by_task = state
        .store
        .cost_by_task(workspace_id, 20)
        .await
        .map_err(store_error)?
        .into_iter()
        .map(|bucket| CostBucket {
            name: bucket.name,
            micros: bucket.micros,
            calls: bucket.calls,
        })
        .collect();

    let mut workspaces = state.store.list_workspaces().await.map_err(store_error)?;
    if let Some(bound) = context.workspace_id {
        workspaces.retain(|workspace| workspace.id == bound);
    }
    let mut by_workspace = Vec::with_capacity(workspaces.len());
    for workspace in &workspaces {
        let totals = state
            .store
            .cost_totals(workspace.id, chrono::DateTime::<Utc>::UNIX_EPOCH)
            .await
            .map_err(store_error)?;
        by_workspace.push(CostBucket {
            name: workspace.name.clone(),
            micros: totals.micros,
            calls: totals.calls,
        });
    }
    by_workspace.sort_by(|left, right| {
        right
            .micros
            .cmp(&left.micros)
            .then_with(|| left.name.cmp(&right.name))
    });

    Ok(CostSummaryResult {
        total_micros: receipt_total.max(report_total),
        tasks: task_count,
        by_tool: sorted_buckets(by_tool),
        by_model: sorted_buckets(by_model),
        by_task,
        by_workspace,
        by_day: cost_window_days(state, workspace_id, now).await?,
        budget,
    })
}

/// Contiguous UTC days for the last 30 days, filling missing days with zero.
async fn cost_window_days(
    state: &ServerState,
    workspace_id: WorkspaceId,
    now: chrono::DateTime<Utc>,
) -> Result<Vec<CostDay>, RpcError> {
    let today = now.date_naive();
    let start = today.checked_sub_days(Days::new(29)).unwrap_or(today);
    let rows = state
        .store
        .cost_by_day(workspace_id, start.and_time(NaiveTime::MIN).and_utc())
        .await
        .map_err(store_error)?;
    let mut totals: HashMap<String, (u64, u64)> = rows
        .into_iter()
        .map(|row| (row.date, (row.micros, row.calls)))
        .collect();
    let mut days = Vec::with_capacity(30);
    let mut date = start;
    for _ in 0..30 {
        let key = date.format("%Y-%m-%d").to_string();
        let (micros, calls) = totals.remove(&key).unwrap_or((0, 0));
        days.push(CostDay {
            date: key,
            micros,
            calls,
        });
        if let Some(next) = date.succ_opt() {
            date = next;
        }
    }
    Ok(days)
}

async fn cost_budget_snapshot(
    state: &ServerState,
    workspace_id: WorkspaceId,
    now: chrono::DateTime<Utc>,
) -> Result<(CostBudgetSettings, CostBudgetStatus), RpcError> {
    let settings = state
        .store
        .get_settings(workspace_id)
        .await
        .map_err(store_error)?;
    let budget = budget_from_settings(&settings);
    let today = state
        .store
        .cost_totals(workspace_id, utc_day_start(now))
        .await
        .map_err(store_error)?;
    let month = state
        .store
        .cost_totals(workspace_id, utc_month_start(now))
        .await
        .map_err(store_error)?;
    let status = cost_budget_status(&budget, today.micros, month.micros);
    Ok((budget, status))
}

/// Parse the `budget` settings key, falling back to defaults on malformed data.
fn budget_from_settings(settings: &Value) -> CostBudgetSettings {
    let mut budget: CostBudgetSettings = settings
        .get("budget")
        .and_then(|value| serde_json::from_value(value.clone()).ok())
        .unwrap_or_default();
    if !(1..=100).contains(&budget.alert_at_percent) {
        budget.alert_at_percent = sbot_protocol::params::DEFAULT_COST_ALERT_PERCENT;
    }
    budget
}

fn cost_budget_status(
    budget: &CostBudgetSettings,
    today_micros: u64,
    month_micros: u64,
) -> CostBudgetStatus {
    let today_percent = budget
        .daily_micros
        .filter(|limit| *limit > 0)
        .map(|limit| percent_of(today_micros, limit));
    let month_percent = budget
        .monthly_micros
        .filter(|limit| *limit > 0)
        .map(|limit| percent_of(month_micros, limit));
    let threshold = f64::from(budget.alert_at_percent);
    let alert = today_percent.is_some_and(|percent| percent >= threshold)
        || month_percent.is_some_and(|percent| percent >= threshold);
    CostBudgetStatus {
        daily_micros: budget.daily_micros,
        monthly_micros: budget.monthly_micros,
        alert_at_percent: budget.alert_at_percent,
        today_micros,
        month_micros,
        today_percent,
        month_percent,
        alert,
    }
}

fn percent_of(value: u64, limit: u64) -> f64 {
    (value as f64 / limit as f64) * 100.0
}

fn utc_day_start(now: chrono::DateTime<Utc>) -> chrono::DateTime<Utc> {
    now.date_naive().and_time(NaiveTime::MIN).and_utc()
}

fn utc_month_start(now: chrono::DateTime<Utc>) -> chrono::DateTime<Utc> {
    let today = now.date_naive();
    today
        .with_day(1)
        .unwrap_or(today)
        .and_time(NaiveTime::MIN)
        .and_utc()
}

fn render_cost_json(
    summary: &CostSummaryResult,
    generated_at: chrono::DateTime<Utc>,
) -> Result<Vec<u8>, RpcError> {
    let mut document = serde_json::to_value(summary)
        .map_err(|_| RpcError::new(app_codes::INTERNAL, "internal_error"))?;
    if let Value::Object(map) = &mut document {
        map.insert("generated_at".to_owned(), json!(generated_at));
    }
    serde_json::to_vec_pretty(&document)
        .map_err(|_| RpcError::new(app_codes::INTERNAL, "internal_error"))
}

/// Flat, stable `dimension,name,micros,calls` table.
///
/// Summary and budget rows use the same four columns. For budget rows the
/// numeric value lives in `micros` (percent rows are percentages and the alert
/// row is 0/1); unset limits leave the cell empty.
fn render_cost_csv(summary: &CostSummaryResult) -> String {
    let mut out = String::new();
    out.push_str("dimension,name,micros,calls\n");
    push_cost_csv_row(
        &mut out,
        "summary",
        "total_micros",
        &summary.total_micros.to_string(),
        "0",
    );
    push_cost_csv_row(
        &mut out,
        "summary",
        "tasks",
        &summary.tasks.to_string(),
        "0",
    );
    for bucket in &summary.by_task {
        push_cost_bucket(&mut out, "task", bucket);
    }
    for bucket in &summary.by_model {
        push_cost_bucket(&mut out, "model", bucket);
    }
    for bucket in &summary.by_tool {
        push_cost_bucket(&mut out, "tool", bucket);
    }
    for bucket in &summary.by_workspace {
        push_cost_bucket(&mut out, "workspace", bucket);
    }
    for day in &summary.by_day {
        push_cost_csv_row(
            &mut out,
            "day",
            &day.date,
            &day.micros.to_string(),
            &day.calls.to_string(),
        );
    }
    let budget = &summary.budget;
    push_cost_budget_micros(&mut out, "daily_micros", budget.daily_micros);
    push_cost_budget_micros(&mut out, "monthly_micros", budget.monthly_micros);
    push_cost_csv_row(
        &mut out,
        "budget",
        "alert_at_percent",
        &budget.alert_at_percent.to_string(),
        "0",
    );
    push_cost_csv_row(
        &mut out,
        "budget",
        "today_micros",
        &budget.today_micros.to_string(),
        "0",
    );
    push_cost_csv_row(
        &mut out,
        "budget",
        "month_micros",
        &budget.month_micros.to_string(),
        "0",
    );
    push_cost_budget_percent(&mut out, "today_percent", budget.today_percent);
    push_cost_budget_percent(&mut out, "month_percent", budget.month_percent);
    push_cost_csv_row(
        &mut out,
        "budget",
        "alert",
        if budget.alert { "1" } else { "0" },
        "0",
    );
    out
}

fn push_cost_bucket(out: &mut String, dimension: &str, bucket: &CostBucket) {
    push_cost_csv_row(
        out,
        dimension,
        &bucket.name,
        &bucket.micros.to_string(),
        &bucket.calls.to_string(),
    );
}

fn push_cost_budget_micros(out: &mut String, name: &str, value: Option<u64>) {
    push_cost_csv_row(
        out,
        "budget",
        name,
        &value.map(|value| value.to_string()).unwrap_or_default(),
        "0",
    );
}

fn push_cost_budget_percent(out: &mut String, name: &str, value: Option<f64>) {
    push_cost_csv_row(
        out,
        "budget",
        name,
        &value.map(|value| format!("{value:.2}")).unwrap_or_default(),
        "0",
    );
}

fn push_cost_csv_row(out: &mut String, dimension: &str, name: &str, micros: &str, calls: &str) {
    out.push_str(&csv_cell(dimension));
    out.push(',');
    out.push_str(&csv_cell(name));
    out.push(',');
    out.push_str(micros);
    out.push(',');
    out.push_str(calls);
    out.push('\n');
}

/// Quote CSV cells and neutralize spreadsheet formula prefixes.
fn csv_cell(value: &str) -> String {
    let guarded = value
        .chars()
        .next()
        .is_some_and(|ch| matches!(ch, '=' | '+' | '-' | '@' | '\t' | '\r'));
    let cell = if guarded {
        format!("'{value}")
    } else {
        value.to_owned()
    };
    if cell.chars().any(|ch| matches!(ch, ',' | '"' | '\n' | '\r')) {
        format!("\"{}\"", cell.replace('"', "\"\""))
    } else {
        cell
    }
}

fn invalid_export_path() -> RpcError {
    RpcError::new(app_codes::BAD_PARAMS, "invalid_path")
}

/// The export target's parent must already exist and the target itself must
/// not be a directory.
fn validate_export_path(raw: &str) -> Result<PathBuf, RpcError> {
    if raw.trim().is_empty() {
        return Err(invalid_export_path());
    }
    let path = PathBuf::from(raw);
    if path.file_name().is_none() || path.is_dir() {
        return Err(invalid_export_path());
    }
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    match std::fs::metadata(parent) {
        Ok(metadata) if metadata.is_dir() => Ok(path),
        _ => Err(invalid_export_path()),
    }
}

/// Write through a sibling temporary file created with mode 0600 on Unix, then
/// rename so readers never observe a partial export.
fn write_export_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let temporary = parent.join(format!(".sbot-export-{}.tmp", ulid::Ulid::new()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let result = (|| {
        let mut file = options.open(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temporary, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

fn parse_params<T: DeserializeOwned>(request: &Request) -> Result<T, RpcError> {
    let params = if request.params.is_null() {
        Value::Object(serde_json::Map::new())
    } else {
        request.params.clone()
    };
    serde_json::from_value(params).map_err(|error| {
        RpcError::new(INVALID_PARAMS, "invalid_params")
            .with_data(json!({ "reason": error.to_string() }))
    })
}

async fn resolve_workspace(
    state: &ServerState,
    workspace_id: Option<WorkspaceId>,
) -> Result<WorkspaceId, RpcError> {
    if let Some(workspace_id) = workspace_id {
        return Ok(workspace_id);
    }
    state
        .store
        .get_or_create_default_workspace()
        .await
        .map(|workspace| workspace.id)
        .map_err(store_error)
}

/// Durable first-run progress stored under the workspace settings key
/// `onboarding`. Timestamps are written once; later starts/completions keep the
/// first values so elapsed time stays measurable.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct OnboardingRecord {
    #[serde(default)]
    started_at: Option<chrono::DateTime<Utc>>,
    #[serde(default)]
    completed_at: Option<chrono::DateTime<Utc>>,
    #[serde(default)]
    completed: bool,
}

async fn load_onboarding(
    state: &ServerState,
    workspace_id: WorkspaceId,
) -> Result<OnboardingRecord, RpcError> {
    let raw = state
        .store
        .get_setting(workspace_id, "onboarding")
        .await
        .map_err(store_error)?;
    Ok(raw
        .and_then(|value| serde_json::from_value(value).ok())
        .unwrap_or_default())
}

async fn save_onboarding(
    state: &ServerState,
    workspace_id: WorkspaceId,
    record: &OnboardingRecord,
) -> Result<(), RpcError> {
    let value = serde_json::to_value(record)
        .map_err(|_| RpcError::new(app_codes::INTERNAL, "internal_error"))?;
    state
        .store
        .set_setting(workspace_id, "onboarding", value)
        .await
        .map_err(store_error)
}

async fn onboarding_status_for(
    state: &ServerState,
    workspace_id: WorkspaceId,
) -> Result<OnboardingStatus, RpcError> {
    let record = load_onboarding(state, workspace_id).await?;
    onboarding_status_from(state, workspace_id, record).await
}

async fn onboarding_status_from(
    state: &ServerState,
    workspace_id: WorkspaceId,
    record: OnboardingRecord,
) -> Result<OnboardingStatus, RpcError> {
    let workspace = state
        .store
        .get_workspace(workspace_id)
        .await
        .map_err(store_error)?
        .ok_or_else(|| RpcError::new(app_codes::NOT_FOUND, "not_found"))?;
    let channel_count = state
        .store
        .list_channels(workspace_id)
        .await
        .map_err(store_error)?
        .len();
    let paired_count = state
        .authorizer
        .pairing()
        .clients()
        .map_err(pairing_error)?
        .iter()
        .filter(|client| !client.revoked)
        .count();
    // Before completion this is live elapsed time; afterwards it freezes at
    // the completion duration so the ≤10 minute acceptance stays measurable
    // when the status is viewed later.
    let elapsed_secs = record.started_at.map(|started_at| {
        record
            .completed_at
            .unwrap_or_else(Utc::now)
            .signed_duration_since(started_at)
            .num_seconds()
            .max(0) as u64
    });

    let mut steps = Vec::with_capacity(5);
    steps.push(OnboardingStep {
        id: "workspace".to_owned(),
        title: "Workspace".to_owned(),
        status: "done".to_owned(),
        detail: format!("Workspace {} ({}) is ready.", workspace.name, workspace.id),
        action: String::new(),
        degraded: false,
    });
    steps.push(model_step(state.model_name.as_deref()));
    steps.push(channel_step(channel_count));
    steps.push(remote_step(paired_count, &state.public_endpoint, state.tls));
    steps.push(complete_step(record.completed));

    Ok(OnboardingStatus {
        completed: record.completed,
        started_at: record.started_at,
        completed_at: record.completed_at,
        elapsed_secs,
        steps,
    })
}

fn model_step(model_name: Option<&str>) -> OnboardingStep {
    let model = model_name.map(str::trim).filter(|model| !model.is_empty());
    match model {
        None => OnboardingStep {
            id: "model".to_owned(),
            title: "Model".to_owned(),
            status: "pending".to_owned(),
            detail: "No model is configured.".to_owned(),
            action: "Set `SBOT_MODEL` / `--model` / config model, or start `sbotd --mock` for offline use."
                .to_owned(),
            degraded: true,
        },
        Some(model) if model.to_ascii_lowercase().contains("mock") => OnboardingStep {
            id: "model".to_owned(),
            title: "Model".to_owned(),
            status: "done".to_owned(),
            detail: "Offline mock model".to_owned(),
            action: String::new(),
            degraded: true,
        },
        Some(model) => OnboardingStep {
            id: "model".to_owned(),
            title: "Model".to_owned(),
            status: "done".to_owned(),
            detail: model.to_owned(),
            action: String::new(),
            degraded: false,
        },
    }
}

fn channel_step(channel_count: usize) -> OnboardingStep {
    if channel_count > 0 {
        OnboardingStep {
            id: "channel".to_owned(),
            title: "Channel".to_owned(),
            status: "done".to_owned(),
            detail: if channel_count == 1 {
                "1 channel is connected.".to_owned()
            } else {
                format!("{channel_count} channels are connected.")
            },
            action: String::new(),
            degraded: false,
        }
    } else {
        OnboardingStep {
            id: "channel".to_owned(),
            title: "Channel".to_owned(),
            status: "optional".to_owned(),
            detail: "CLI works without a channel.".to_owned(),
            action: "Connect Feishu or email in Settings to receive inbound work.".to_owned(),
            degraded: true,
        }
    }
}

fn remote_step(paired_count: usize, public_endpoint: &Option<String>, tls: bool) -> OnboardingStep {
    let no_public_domain = public_endpoint.is_none() && !tls;
    let mut step = if paired_count > 0 {
        OnboardingStep {
            id: "remote".to_owned(),
            title: "Remote access".to_owned(),
            status: "done".to_owned(),
            detail: if paired_count == 1 {
                "1 paired client is connected.".to_owned()
            } else {
                format!("{paired_count} paired clients are connected.")
            },
            action: String::new(),
            degraded: false,
        }
    } else {
        OnboardingStep {
            id: "remote".to_owned(),
            title: "Remote access".to_owned(),
            status: "optional".to_owned(),
            detail: "No paired devices yet.".to_owned(),
            action: "Pair a phone from Devices, or keep using local/loopback control.".to_owned(),
            degraded: true,
        }
    };
    if no_public_domain {
        step.detail.push_str(
            " No public endpoint/domain is configured; local mode and Quick Tunnel demo remain available.",
        );
        step.degraded = true;
    }
    step
}

fn complete_step(completed: bool) -> OnboardingStep {
    if completed {
        OnboardingStep {
            id: "complete".to_owned(),
            title: "Finish setup".to_owned(),
            status: "done".to_owned(),
            detail: "Setup complete.".to_owned(),
            action: String::new(),
            degraded: false,
        }
    } else {
        OnboardingStep {
            id: "complete".to_owned(),
            title: "Finish setup".to_owned(),
            status: "optional".to_owned(),
            detail: "Setup is not finished yet.".to_owned(),
            action: "Finish setup after the required steps are ready.".to_owned(),
            degraded: true,
        }
    }
}

async fn onboarding_start_record(
    state: &ServerState,
    workspace_id: WorkspaceId,
) -> Result<OnboardingRecord, RpcError> {
    let mut record = load_onboarding(state, workspace_id).await?;
    if record.started_at.is_none() {
        record.started_at = Some(Utc::now());
        save_onboarding(state, workspace_id, &record).await?;
    }
    Ok(record)
}

async fn onboarding_complete_record(
    state: &ServerState,
    workspace_id: WorkspaceId,
) -> Result<OnboardingRecord, RpcError> {
    let mut record = load_onboarding(state, workspace_id).await?;
    let status = onboarding_status_from(state, workspace_id, record.clone()).await?;
    if status
        .steps
        .iter()
        .any(|step| step.id == "model" && step.status == "pending")
    {
        return Err(
            RpcError::new(app_codes::BAD_PARAMS, "model_not_configured").with_data(json!({
                "action": "Set `SBOT_MODEL` / `--model` / config model, or start `sbotd --mock` for offline use.",
            })),
        );
    }

    let now = Utc::now();
    if record.started_at.is_none() {
        record.started_at = Some(now);
    }
    record.completed = true;
    if record.completed_at.is_none() {
        record.completed_at = Some(now);
    }
    save_onboarding(state, workspace_id, &record).await?;
    Ok(record)
}

/// Record a control change on the event log so connected clients and
/// `sync.since` observers see it. Best effort: the takeover already happened
/// in memory, so a store failure is logged instead of failing the RPC.
async fn record_control_change(
    state: &ServerState,
    workspace_id: WorkspaceId,
    aggregate_id: &str,
    payload: Value,
) {
    if let Err(error) = state
        .store
        .append_event(
            workspace_id,
            sbot_domain::EventKind::DeviceStatusChanged,
            aggregate_id,
            payload,
        )
        .await
    {
        tracing::warn!(%error, "failed to record controller change event");
    }
}

fn encode<T: serde::Serialize>(value: T) -> Result<Value, RpcError> {
    serde_json::to_value(value).map_err(|_| RpcError::new(app_codes::INTERNAL, "internal_error"))
}

/// Map an engine watchdog snapshot onto the protocol result.
fn watchdog_result(
    snapshot: sbot_engine::WatchdogSnapshot,
) -> Result<WatchdogStatusResult, RpcError> {
    Ok(WatchdogStatusResult {
        running: snapshot.running,
        last_tick_at: snapshot.last_tick_at,
        active_runs: snapshot.active_runs,
        alerts: snapshot.alerts,
        config: serde_json::to_value(snapshot.config)
            .map_err(|_| RpcError::new(app_codes::INTERNAL, "internal_error"))?,
        external: snapshot
            .external
            .map(serde_json::to_value)
            .transpose()
            .map_err(|_| RpcError::new(app_codes::INTERNAL, "internal_error"))?,
    })
}

/// Append one skill lifecycle audit entry.
///
/// The detail names the skill, its lineage/version and the declared tool names
/// only; step arguments never enter the audit chain.
async fn audit_skill(
    state: &ServerState,
    context: &AuthContext,
    action: &str,
    skill: &sbot_domain::Skill,
) {
    if let Err(error) = state
        .store
        .append_audit(
            skill.workspace_id,
            &context.principal_id,
            action,
            &skill.id.to_string(),
            json!({
                "skill_id": skill.id,
                "skill_key": skill.skill_key,
                "name": skill.name,
                "version": skill.version,
                "state": skill.state.as_str(),
                "tools": skill.permissions.tools,
                "source_task_id": skill.source_task_id,
            }),
        )
        .await
    {
        tracing::error!(error = %error, "failed to record the skill audit entry");
    }
}

fn audit_entry_view(entry: sbot_store::AuditEntry) -> AuditEntryView {
    AuditEntryView {
        id: entry.id,
        workspace_id: entry.workspace_id,
        ts: entry.ts,
        actor: entry.actor,
        action: entry.action,
        target: entry.target,
        detail: sbot_store::redact_audit_detail(&entry.detail),
        prev_hash: entry.prev_hash,
        hash: entry.hash,
    }
}

fn audit_anchor_view(anchor: sbot_store::AuditAnchor) -> AuditAnchorView {
    AuditAnchorView {
        workspace_id: anchor.workspace_id,
        pruned_through_ts: anchor.pruned_through_ts,
        head_hash: anchor.head_hash,
        entries_pruned: anchor.entries_pruned,
        created_at: anchor.created_at,
    }
}

fn sorted_buckets(buckets: HashMap<String, CostBucket>) -> Vec<CostBucket> {
    let mut buckets: Vec<CostBucket> = buckets.into_values().collect();
    buckets.sort_by(|left, right| {
        right
            .micros
            .cmp(&left.micros)
            .then_with(|| left.name.cmp(&right.name))
    });
    buckets
}

fn default_endpoint(bind: SocketAddr, tls: bool) -> String {
    let port = bind.port();
    let scheme = if tls { "https" } else { "http" };
    let host = match bind.ip() {
        IpAddr::V4(ip) if ip.is_unspecified() => "127.0.0.1".to_owned(),
        IpAddr::V6(ip) if ip.is_unspecified() => "[::1]".to_owned(),
        IpAddr::V4(ip) => ip.to_string(),
        IpAddr::V6(ip) => format!("[{ip}]"),
    };
    format!("{scheme}://{host}:{port}")
}

/// Reject empty, overlong or header-injecting email header values.
fn episode_values(episodes: &[sbot_memory::episodes::Episode]) -> Result<Vec<Value>, RpcError> {
    value_array(episodes)
}

/// Serialize a slice of records into a JSON array for `Value`-typed result
/// fields.
fn value_array<T: serde::Serialize>(values: &[T]) -> Result<Vec<Value>, RpcError> {
    Ok(serde_json::to_value(values)
        .map_err(|_| RpcError::new(app_codes::INTERNAL, "internal_error"))?
        .as_array()
        .cloned()
        .unwrap_or_default())
}

fn valid_email_header(value: &str) -> bool {
    let value = value.trim();
    !value.is_empty() && value.len() <= 900 && !value.contains(['\r', '\n'])
}

fn engine_error(error: EngineError) -> RpcError {
    let message = match &error {
        EngineError::Validation(_) | EngineError::Invalid(_) => "invalid_params",
        EngineError::PolicyDenied(_) => "policy_denied",
        EngineError::NotFound(_) => "not_found",
        EngineError::InvalidState(_) => "invalid_transition",
        EngineError::Store(_) | EngineError::Model(_) | EngineError::Internal(_) => {
            "internal_error"
        }
    };
    RpcError::new(error.code(), message)
}

fn model_protocol(value: &str) -> Result<sbot_model::Protocol, RpcError> {
    match value.trim().to_ascii_lowercase().as_str() {
        "openai_chat" | "openai-chat" | "chat" | "chat-completions" => {
            Ok(sbot_model::Protocol::OpenAiChat)
        }
        "openai_responses" | "openai-responses" | "responses" => {
            Ok(sbot_model::Protocol::OpenAiResponses)
        }
        "anthropic" | "anthropic-messages" => Ok(sbot_model::Protocol::Anthropic),
        "gemini" | "google" => Ok(sbot_model::Protocol::Gemini),
        _ => Err(RpcError::new(app_codes::BAD_PARAMS, "unsupported_protocol")),
    }
}

fn model_auth(value: &str) -> Result<sbot_model::AuthKind, RpcError> {
    match value.trim().to_ascii_lowercase().as_str() {
        "" | "bearer" => Ok(sbot_model::AuthKind::Bearer),
        "x_api_key" | "x-api-key" | "api_key" => Ok(sbot_model::AuthKind::XApiKey),
        "none" | "no_auth" => Ok(sbot_model::AuthKind::None),
        _ => Err(RpcError::new(app_codes::BAD_PARAMS, "unsupported_auth")),
    }
}

fn model_provider_input(
    params: ModelProviderSaveParams,
) -> Result<sbot_engine::ModelProviderInput, RpcError> {
    let provider = params.provider;
    Ok(sbot_engine::ModelProviderInput {
        id: provider.id,
        display_name: provider.display_name,
        template_id: provider.template_id,
        protocol: model_protocol(&provider.protocol)?,
        base_url: provider.base_url,
        auth: model_auth(&provider.auth)?,
        api_key_env: provider.api_key_env,
        enabled: provider.enabled,
        timeout_secs: provider.timeout_secs.unwrap_or(120),
        headers: provider.headers,
        session_header: provider.session_header,
        user_agent: provider.user_agent,
        models: provider
            .models
            .into_iter()
            .map(model_spec)
            .collect::<Vec<_>>(),
        api_key: params.api_key,
        clear_api_key: params.clear_api_key,
    })
}

fn reasoning_spec(view: ReasoningSpecView) -> sbot_model::ReasoningSpec {
    sbot_model::ReasoningSpec {
        levels: view.levels,
        default_level: view.default_level,
        supports_toggle: view.supports_toggle,
        source: sbot_model::ReasoningSource::from_wire(&view.source)
            .unwrap_or_default(),
    }
}

fn reasoning_view(spec: sbot_model::ReasoningSpec) -> ReasoningSpecView {
    ReasoningSpecView {
        levels: spec.levels,
        default_level: spec.default_level,
        supports_toggle: spec.supports_toggle,
        source: spec.source.as_str().to_owned(),
    }
}

fn model_spec(view: ModelSpecView) -> sbot_model::ModelSpec {
    sbot_model::ModelSpec {
        id: view.id,
        display_name: view.display_name,
        enabled: view.enabled,
        context_window: view.context_window,
        max_output_tokens: view.max_output_tokens,
        capabilities: sbot_model::Capabilities {
            streaming: view.capabilities.streaming,
            tool_calls: view.capabilities.tool_calls,
            parallel_tool_calls: view.capabilities.parallel_tool_calls,
            vision: view.capabilities.vision,
            reasoning: view.capabilities.reasoning,
            json_mode: view.capabilities.json_mode,
            embeddings: view.capabilities.embeddings,
        },
        pricing: view.pricing.map(|pricing| sbot_model::Pricing {
            input_per_mtok: pricing.input_per_mtok,
            output_per_mtok: pricing.output_per_mtok,
            cached_input_per_mtok: pricing.cached_input_per_mtok,
            reasoning_per_mtok: pricing.reasoning_per_mtok,
        }),
        reasoning: view.reasoning.map(reasoning_spec),
    }
}

fn model_gateway_view(view: sbot_engine::ModelGatewayView) -> ModelGatewayGetResult {
    ModelGatewayGetResult {
        providers: view
            .providers
            .into_iter()
            .map(|provider| ModelProviderView {
                id: provider.id,
                display_name: provider.display_name,
                template_id: provider.template_id,
                protocol: provider.protocol,
                base_url: provider.base_url,
                auth: provider.auth,
                enabled: provider.enabled,
                has_key: provider.has_key,
                key_source: provider.key_source,
                api_key_env: provider.api_key_env,
                timeout_secs: provider.timeout_secs,
                session_header: provider.session_header,
                user_agent: provider.user_agent,
                models: provider
                    .models
                    .into_iter()
                    .map(|model| ModelSpecView {
                        id: model.id,
                        display_name: model.display_name,
                        enabled: model.enabled,
                        context_window: model.context_window,
                        max_output_tokens: model.max_output_tokens,
                        capabilities: ModelCapabilitiesView {
                            streaming: model.capabilities.streaming,
                            tool_calls: model.capabilities.tool_calls,
                            parallel_tool_calls: model.capabilities.parallel_tool_calls,
                            vision: model.capabilities.vision,
                            reasoning: model.capabilities.reasoning,
                            json_mode: model.capabilities.json_mode,
                            embeddings: model.capabilities.embeddings,
                        },
                        pricing: model.pricing.map(|pricing| ModelPricingView {
                            input_per_mtok: pricing.input_per_mtok,
                            output_per_mtok: pricing.output_per_mtok,
                            cached_input_per_mtok: pricing.cached_input_per_mtok,
                            reasoning_per_mtok: pricing.reasoning_per_mtok,
                        }),
                        reasoning: model.reasoning.map(reasoning_view),
                    })
                    .collect(),
            })
            .collect(),
        roles: view.roles,
        default_model: view.default_model,
        source: view.source,
        policy: ModelGatewayPolicyView {
            max_attempts: view.policy.max_attempts,
            base_backoff_ms: view.policy.base_backoff_ms,
            max_backoff_ms: view.policy.max_backoff_ms,
            per_provider_concurrency: view.policy.per_provider_concurrency,
        },
    }
}

async fn audit_model_change(
    state: &ServerState,
    context: &AuthContext,
    action: &str,
    target: &str,
    detail: Value,
) {
    let Ok(workspace_id) = resolve_workspace(state, context.workspace_id).await else {
        return;
    };
    if let Err(error) = state
        .store
        .append_audit(workspace_id, &context.principal_id, action, target, detail)
        .await
    {
        tracing::warn!(error = %error, action, "failed to record model gateway audit entry");
    }
}

/// Map one actionable feedback record onto memory candidate content and kind.
///
/// Ratings are rejected as not actionable. Remember/correction require a
/// non-empty comment capped at 2000 characters; forget is phrased as a negative
/// constraint so it reads as an instruction when surfaced.
fn feedback_candidate_parts(feedback: &Feedback) -> Result<(String, MemoryKind), RpcError> {
    let comment = feedback.comment.as_deref().unwrap_or("").trim();
    if matches!(feedback.kind, FeedbackKind::Up | FeedbackKind::Down) {
        return Err(RpcError::new(
            app_codes::BAD_PARAMS,
            "feedback_not_actionable",
        ));
    }
    if comment.is_empty() {
        return Err(RpcError::new(app_codes::BAD_PARAMS, "comment_required"));
    }
    if comment.chars().count() > 2_000 {
        return Err(RpcError::new(app_codes::BAD_PARAMS, "comment_too_long"));
    }
    Ok(match feedback.kind {
        FeedbackKind::Remember => (comment.to_owned(), infer_feedback_memory_kind(comment)),
        FeedbackKind::Forget => (format!("Do not repeat: {comment}"), MemoryKind::Constraint),
        FeedbackKind::Correction => {
            let inferred = infer_feedback_memory_kind(comment);
            let kind = if inferred == MemoryKind::Preference {
                MemoryKind::Preference
            } else {
                MemoryKind::Fact
            };
            (comment.to_owned(), kind)
        }
        FeedbackKind::Up | FeedbackKind::Down => unreachable!("ratings rejected above"),
    })
}

/// Deterministic kind inference from the feedback comment wording.
fn infer_feedback_memory_kind(comment: &str) -> MemoryKind {
    let lower = comment.to_lowercase();
    if lower.contains("prefer") || comment.contains("喜欢") || comment.contains("偏好") {
        MemoryKind::Preference
    } else if lower.contains("never")
        || lower.contains("always")
        || comment.contains("不要")
        || comment.contains("必须")
    {
        MemoryKind::Constraint
    } else {
        MemoryKind::Fact
    }
}

/// Candidate titles are a short clip of the comment; content keeps the full
/// text (already trimmed and length-checked).
fn feedback_candidate_title(content: &str) -> String {
    content
        .chars()
        .take(80)
        .collect::<String>()
        .trim()
        .to_owned()
}

fn memory_service(state: &ServerState) -> MemoryService<StoreMemoryRepository> {
    MemoryService::new(
        Arc::new(StoreMemoryRepository::new(state.store.clone())),
        MemorySettings::default(),
    )
}

/// Actor recorded in memory version history. Local mutation methods default to
/// `local`; an explicitly supplied actor must be non-empty.
fn memory_actor(actor: Option<String>) -> Result<String, RpcError> {
    match actor {
        None => Ok("local".to_owned()),
        Some(actor) if !actor.trim().is_empty() => Ok(actor.trim().to_owned()),
        Some(_) => Err(RpcError::new(app_codes::BAD_PARAMS, "invalid_params")),
    }
}

fn memory_version(version: sbot_store::MemoryVersion) -> MemoryVersion {
    MemoryVersion {
        id: version.id,
        version: version.version,
        title: version.title,
        content: version.content,
        tier: version.tier,
        kind: version.kind,
        state: version.state,
        confidence: version.confidence,
        pinned: version.pinned,
        source_ref: version.source_ref,
        edited_by: version.edited_by,
        reason: version.reason,
        created_at: version.created_at,
    }
}

/// Review/promote/rollback failures never contain memory bodies.
fn memory_error(error: MemoryError) -> RpcError {
    match &error {
        MemoryError::NotFound(_) => RpcError::new(app_codes::NOT_FOUND, "not_found"),
        MemoryError::Validation(_) => RpcError::new(app_codes::BAD_PARAMS, "invalid_params"),
        MemoryError::Unavailable(_) => {
            tracing::error!(error = %error, "memory operation failed");
            RpcError::new(app_codes::INTERNAL, "internal_error")
        }
    }
}

/// Validate an optional approval delegation before the engine sees a decision.
///
/// Returns `(delegation_id, to_user)` plus the effective `decided_by` (the
/// delegate when the caller omitted it). Every mismatch is a policy denial with
/// no delegation body in the error message.
async fn resolve_approval_delegation(
    state: &ServerState,
    approval_id: ApprovalId,
    delegation_id: Option<&str>,
    decided_by: Option<String>,
) -> Result<(Option<(String, String)>, Option<String>), RpcError> {
    let Some(raw) = delegation_id else {
        return Ok((None, decided_by));
    };
    let denied = || RpcError::new(app_codes::POLICY_DENIED, "delegation_denied");
    let delegation_id: DelegationId = raw.parse().map_err(|_| denied())?;
    let approval = state
        .store
        .get_approval(approval_id)
        .await
        .map_err(store_error)?
        .ok_or_else(|| RpcError::new(app_codes::NOT_FOUND, "not_found"))?;
    let delegation = state
        .store
        .get_delegation(delegation_id)
        .await
        .map_err(store_error)?
        .ok_or_else(denied)?;

    let expired = delegation
        .expires_at
        .is_some_and(|expires_at| expires_at <= Utc::now());
    if delegation.workspace_id != approval.workspace_id
        || delegation.state != DelegationState::Active
        || expired
    {
        return Err(denied());
    }
    if let Some(by) = decided_by.as_deref()
        && by != delegation.to_user
    {
        return Err(denied());
    }

    let approval_ref = approval.id.to_string();
    let scope_ok = match delegation.scope {
        DelegationScope::Approval => {
            delegation.scope_ref.is_none()
                || delegation.scope_ref.as_deref() == Some(approval_ref.as_str())
        }
        DelegationScope::Rule => {
            delegation.scope_ref.is_some() && delegation.scope_ref == approval.policy_rule_id
        }
        // Approvals carry no channel; channel delegations cannot authorize one.
        DelegationScope::Channel => false,
    };
    if !scope_ok {
        return Err(denied());
    }

    let to_user = delegation.to_user.clone();
    let decided_by = decided_by.or_else(|| Some(to_user.clone()));
    Ok((Some((delegation.id.to_string(), to_user)), decided_by))
}

fn store_error(error: StoreError) -> RpcError {
    match error {
        StoreError::NotFound { .. } => RpcError::new(app_codes::NOT_FOUND, "not_found"),
        StoreError::InvalidTransition { .. } => {
            RpcError::new(app_codes::INVALID_TRANSITION, "invalid_transition")
        }
        StoreError::Conflict(_) => RpcError::new(app_codes::CONFLICT, "conflict"),
        StoreError::Validation(_) => RpcError::new(app_codes::BAD_PARAMS, "invalid_params"),
        StoreError::Domain(error) => domain_error(error),
        other => {
            tracing::error!(error = %other, "store operation failed");
            RpcError::new(app_codes::INTERNAL, "internal_error")
        }
    }
}

fn parse_import_mode(raw: &str) -> Result<ImportMode, RpcError> {
    match raw {
        "" | "dry_run" => Ok(ImportMode::DryRun),
        "merge" => Ok(ImportMode::Merge),
        "replace_scope" => Ok(ImportMode::ReplaceScope),
        _ => Err(RpcError::new(app_codes::BAD_PARAMS, "invalid_import_mode")),
    }
}

fn import_mode_name(mode: ImportMode) -> &'static str {
    match mode {
        ImportMode::DryRun => "dry_run",
        ImportMode::Merge => "merge",
        ImportMode::ReplaceScope => "replace_scope",
    }
}

/// Archive failures never contain memory bodies. Validation, checksum and
/// schema problems map to `40001`; IO and store failures map to `50001`.
fn archive_error(error: ArchiveError) -> RpcError {
    match error {
        ArchiveError::Io(error) => {
            tracing::warn!(error = %error, "memory archive io error");
            RpcError::new(app_codes::INTERNAL, "archive_io_error")
        }
        ArchiveError::Json(_) | ArchiveError::Invalid(_) | ArchiveError::MissingFile(_) => {
            RpcError::new(app_codes::BAD_PARAMS, "invalid_archive")
        }
        ArchiveError::UnsupportedVersion { .. } => {
            RpcError::new(app_codes::BAD_PARAMS, "unsupported_archive_version")
        }
        ArchiveError::ChecksumMismatch { .. } => {
            RpcError::new(app_codes::BAD_PARAMS, "archive_checksum_mismatch")
        }
        ArchiveError::ConfirmationRequired => {
            RpcError::new(app_codes::BAD_PARAMS, "confirmation_required")
        }
        ArchiveError::ConfirmationMismatch => {
            RpcError::new(app_codes::BAD_PARAMS, "confirmation_mismatch")
        }
        ArchiveError::Store(error) => {
            tracing::error!(error = %error, "memory archive store error");
            RpcError::new(app_codes::INTERNAL, "internal_error")
        }
    }
}

fn domain_error(error: DomainError) -> RpcError {
    let code = i64::from(error.code());
    let message = match &error {
        DomainError::InvalidId { .. }
        | DomainError::Validation(_)
        | DomainError::Serialization(_) => "invalid_params",
        DomainError::InvalidTransition { .. } => "invalid_transition",
        DomainError::NotFound { .. } => "not_found",
        DomainError::Conflict(_) => "conflict",
        DomainError::PolicyDenied(_) => "policy_denied",
    };
    RpcError::new(code, message)
}

#[derive(Debug, serde::Serialize)]
struct ControlStatusResult {
    role: String,
    controller: Option<crate::pairing::ControllerInfo>,
    viewers: usize,
    stale: bool,
}

fn pairing_error(error: PairingError) -> RpcError {
    match error {
        PairingError::NotFound => RpcError::new(app_codes::NOT_FOUND, "not_found"),
        PairingError::Expired => RpcError::new(app_codes::INVALID_TRANSITION, "pairing_expired"),
        PairingError::CodeMismatch => RpcError::new(app_codes::UNAUTHENTICATED, "invalid_code"),
        PairingError::AlreadyClaimed => {
            RpcError::new(app_codes::INVALID_TRANSITION, "already_claimed")
        }
        PairingError::InvalidToken => RpcError::new(app_codes::UNAUTHENTICATED, "invalid_token"),
        PairingError::ReauthRequired => RpcError::new(app_codes::TOKEN_EXPIRED, "reauth_required"),
        PairingError::Revoked => RpcError::new(app_codes::INVALID_TRANSITION, "pairing_revoked"),
        PairingError::TooManyAttempts => RpcError::new(app_codes::RATE_LIMITED, "rate_limited"),
        PairingError::NotController => not_controller(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use sbot_domain::{
        ActionRequest, Approval, ApprovalId, ApprovalState, Artifact, ArtifactId, AutonomyLevel,
        Channel, ChannelKind, EventEnvelope, Mandate, Project, ProjectItemKind, ProjectPolicy,
        ProjectStatus, Receipt, ReceiptAction, ReceiptId, RiskLevel, Run as DomainRun, RunId,
        RunState, Task, TaskReport, TaskState, UndoState, Workspace,
    };
    use sbot_engine::{Engine, EngineConfig, EngineDeps};
    use sbot_memory::MemoryPort;
    use sbot_protocol::RequestId;
    use tempfile::TempDir;

    struct NoopEngine;

    #[async_trait]
    impl sbot_engine::EngineApi for NoopEngine {
        async fn create_task(
            &self,
            _request: sbot_engine::CreateTaskRequest,
        ) -> Result<sbot_engine::CreatedTask, sbot_engine::EngineError> {
            unimplemented!("memory RPC tests never create tasks")
        }

        async fn send_task(
            &self,
            _task_id: sbot_domain::TaskId,
            _message: String,
        ) -> Result<(), sbot_engine::EngineError> {
            unimplemented!("memory RPC tests never send tasks")
        }

        async fn stop_task(
            &self,
            _task_id: sbot_domain::TaskId,
        ) -> Result<sbot_domain::Task, sbot_engine::EngineError> {
            unimplemented!("memory RPC tests never stop tasks")
        }

        async fn pause_task(
            &self,
            _task_id: sbot_domain::TaskId,
        ) -> Result<sbot_domain::Task, sbot_engine::EngineError> {
            unimplemented!("memory RPC tests never pause tasks")
        }

        async fn resume_task(
            &self,
            _task_id: sbot_domain::TaskId,
        ) -> Result<sbot_domain::Task, sbot_engine::EngineError> {
            unimplemented!("memory RPC tests never resume tasks")
        }

        async fn submit_inbound(
            &self,
            _event: sbot_engine::InboundEvent,
        ) -> Result<sbot_engine::InboundOutcome, sbot_engine::EngineError> {
            unimplemented!("memory RPC tests never submit inbound events")
        }

        async fn respond_approval(
            &self,
            _approval_id: sbot_domain::ApprovalId,
            _decision: sbot_domain::ApprovalDecision,
            _decided_by: Option<String>,
            _second_code: Option<String>,
        ) -> Result<sbot_engine::ApprovalOutcome, sbot_engine::EngineError> {
            unimplemented!("memory RPC tests never respond to approvals")
        }

        async fn undo_receipt(
            &self,
            _task_id: sbot_domain::TaskId,
            _action_index: Option<usize>,
        ) -> Result<sbot_engine::UndoOutcome, sbot_engine::EngineError> {
            unimplemented!("memory RPC tests never undo receipts")
        }

        async fn approval_second_code(
            &self,
            _approval_id: sbot_domain::ApprovalId,
        ) -> Result<sbot_engine::SecondCode, sbot_engine::EngineError> {
            unimplemented!("memory RPC tests never request second codes")
        }

        async fn task_detail(
            &self,
            _task_id: sbot_domain::TaskId,
        ) -> Result<sbot_engine::TaskDetail, sbot_engine::EngineError> {
            unimplemented!("memory RPC tests never read task details")
        }

        async fn watchdog_status(
            &self,
        ) -> Result<sbot_engine::WatchdogSnapshot, sbot_engine::EngineError> {
            unimplemented!("memory RPC tests never read watchdog status")
        }

        fn subscribe(&self) -> tokio::sync::broadcast::Receiver<EventEnvelope> {
            let (sender, receiver) = tokio::sync::broadcast::channel(1);
            drop(sender);
            receiver
        }
    }

    async fn test_state() -> Arc<ServerState> {
        let store = Arc::new(sbot_store::Store::open_in_memory().unwrap());
        store.get_or_create_default_workspace().await.unwrap();
        let config =
            crate::server::ServerConfig::new("127.0.0.1:8787".parse().unwrap(), "test-token");
        Arc::new(ServerState::from_config(
            store,
            Arc::new(NoopEngine),
            &config,
        ))
    }

    /// Real engine over an in-memory store, used by retry/export tests.
    async fn engine_state() -> (Arc<ServerState>, Arc<sbot_store::Store>, TempDir) {
        let dir = TempDir::new().expect("tempdir");
        let store = Arc::new(sbot_store::Store::open_in_memory().expect("store"));
        store
            .get_or_create_default_workspace()
            .await
            .expect("workspace");
        let memory: Arc<dyn MemoryPort> = Arc::new(MemoryService::new(
            Arc::new(StoreMemoryRepository::new(Arc::clone(&store))),
            MemorySettings::default(),
        ));
        let engine = Engine::new(
            EngineDeps {
                store: Arc::clone(&store),

                model_gateway: Arc::new(sbot_engine::ModelGatewayService::empty(store.clone())),
                gateway: Arc::new(sbot_model::Gateway::empty()),
                tools: Arc::new(sbot_tools::ToolRegistry::builtin()),
                policy: Arc::new(sbot_policy::PolicyEngine::from_default_toml().expect("policy")),
                memory,
            },
            EngineConfig {
                workspace_root: dir.path().to_path_buf(),
                ..Default::default()
            },
        );
        let config =
            crate::server::ServerConfig::new("127.0.0.1:8787".parse().unwrap(), "test-token");
        let state = Arc::new(ServerState::from_config(
            Arc::clone(&store),
            engine,
            &config,
        ));
        (state, store, dir)
    }

    async fn seed_task(
        store: &sbot_store::Store,
        workspace: WorkspaceId,
        state: TaskState,
        title: &str,
    ) -> TaskId {
        let created_at = Utc::now();
        let task = Task {
            id: TaskId::new(),
            workspace_id: workspace,
            thread_id: None,
            title: title.to_owned(),
            state,
            mandate: Mandate::for_task("Seed goal", "tester"),
            policy_version: 1,
            device_id: None,
            project_id: None,
            skill_id: None,
            bot_id: None,
            memory_mode: Default::default(),
            created_at,
            ended_at: Some(created_at),
        };
        let task_id = task.id;
        let run = DomainRun {
            id: RunId::new(),
            task_id,
            state: sbot_domain::RunState::Completed,
            model: Some("mock/test".to_owned()),
            started_at: created_at,
            ended_at: Some(created_at),
            report: Some(TaskReport {
                summary: "Final report body".to_owned(),
                artifacts: Vec::new(),
                cost_micros: 123,
                duration_ms: 45,
                citations: Vec::new(),
            }),
        };
        store
            .create_task_with_run(task, run)
            .await
            .expect("task with run");
        let receipt = Receipt {
            id: ReceiptId::new(),
            workspace_id: workspace,
            task_id,
            actions: vec![ReceiptAction {
                tool: "fs.write".to_owned(),
                summary: "wrote notes.txt".to_owned(),
                arguments_digest: "digest".to_owned(),
                affected: Some("notes.txt".to_owned()),
                preview: None,
                result: Some("ok".to_owned()),
                cost_micros: 7,
                duration_ms: 9,
                reversible: true,
                compensated: false,
                at: created_at,
            }],
            state: UndoState::Available,
            undo_expires_at: None,
            undone_at: None,
            created_at,
        };
        store.upsert_receipt(receipt).await.expect("receipt");
        task_id
    }

    /// Seed a project and one done task attributed to it.
    async fn seed_project_task(
        store: &sbot_store::Store,
        workspace: WorkspaceId,
        title: &str,
    ) -> (ProjectId, TaskId) {
        let created_at = Utc::now();
        let project = Project {
            id: ProjectId::new(),
            workspace_id: workspace,
            name: format!("Project {title}"),
            goal: Some("Seed project goal".to_owned()),
            status: ProjectStatus::Active,
            policy: ProjectPolicy::default(),
            members: vec!["tester".to_owned()],
            created_by: "tester".to_owned(),
            created_at,
            updated_at: created_at,
        };
        let project_id = project.id;
        store.create_project(project).await.expect("project");
        let task = Task {
            id: TaskId::new(),
            workspace_id: workspace,
            thread_id: None,
            title: title.to_owned(),
            state: TaskState::Done,
            mandate: Mandate::for_task("Seed project goal", "tester"),
            policy_version: 1,
            device_id: None,
            project_id: Some(project_id),
            skill_id: None,
            bot_id: None,
            memory_mode: Default::default(),
            created_at,
            ended_at: Some(created_at),
        };
        let task_id = task.id;
        let run = DomainRun {
            id: RunId::new(),
            task_id,
            state: RunState::Completed,
            model: Some("mock/test".to_owned()),
            started_at: created_at,
            ended_at: Some(created_at),
            report: None,
        };
        store
            .create_task_with_run(task, run)
            .await
            .expect("project task with run");
        (project_id, task_id)
    }

    fn memory_fixture(
        workspace_id: WorkspaceId,
        state: MemoryState,
        source_ref: Option<&str>,
    ) -> Memory {
        let now = Utc::now();
        Memory {
            id: MemoryId::new(),
            workspace_id,
            project_id: None,
            scope: MemoryScope::Workspace,
            scope_id: workspace_id.to_string(),
            tier: MemoryTier::Semantic,
            kind: MemoryKind::Fact,
            title: "Timestamp style".to_owned(),
            content: "Always render UTC timestamps".to_owned(),
            source: MemorySource::Native,
            source_ref: source_ref.map(str::to_owned),
            confidence: 0.8,
            sensitivity: Sensitivity::Internal,
            state,
            pinned: false,
            superseded_by: None,
            valid_from: Some(now),
            valid_to: None,
            created_at: now,
            updated_at: now,
        }
    }

    async fn call(
        state: &ServerState,
        context: &AuthContext,
        method: &str,
        params: Value,
    ) -> Response {
        dispatch(
            state,
            context.clone(),
            Request::new(RequestId::string("test"), method, params),
        )
        .await
    }

    fn remote_read_context() -> AuthContext {
        AuthContext {
            principal_id: "phone".to_owned(),
            local: false,
            sid: Some("sid_test".to_owned()),
            capabilities: vec!["memory.read".to_owned()],
            expires_at: None,
            role: crate::pairing::ClientRole::Viewer,
            workspace_id: None,
            max_risk: None,
            pairing_key: None,
        }
    }

    #[tokio::test]
    async fn review_promote_versions_and_rollback_use_the_store() {
        let state = test_state().await;
        let workspace = state.store.get_or_create_default_workspace().await.unwrap();
        let candidate = memory_fixture(workspace.id, MemoryState::Candidate, Some("conv_1"));
        let memory_id = candidate.id;
        state.store.insert_memory(candidate).await.unwrap();
        let local = AuthContext::local();

        let reviewed = call(
            &state,
            &local,
            methods::MEMORY_REVIEW,
            json!({"memory_id": memory_id, "approve": true}),
        )
        .await;
        assert!(reviewed.error.is_none(), "{:?}", reviewed.error);
        let reviewed = reviewed.result.unwrap();
        assert_eq!(reviewed["memory"]["state"], "active");

        let promoted = call(
            &state,
            &local,
            methods::MEMORY_PROMOTE,
            json!({"memory_id": memory_id, "actor": "alice"}),
        )
        .await;
        assert!(promoted.error.is_none(), "{:?}", promoted.error);
        let promoted = promoted.result.unwrap();
        assert_eq!(promoted["memory"]["tier"], "core");
        assert_eq!(promoted["memory"]["state"], "active");
        assert_eq!(promoted["memory"]["pinned"], true);

        let versions = call(
            &state,
            &local,
            methods::MEMORY_VERSIONS,
            json!({"memory_id": memory_id}),
        )
        .await;
        assert!(versions.error.is_none(), "{:?}", versions.error);
        let versions = versions.result.unwrap();
        let list = versions["versions"].as_array().unwrap();
        assert_eq!(list.len(), 3);
        assert_eq!(list[0]["version"], 3);
        assert_eq!(list[0]["edited_by"], "alice");
        assert_eq!(list[0]["reason"], "promoted to core");
        assert_eq!(list[2]["state"], "candidate");
        // Version payloads carry metadata only; no unexpected fields leak.
        assert!(list[0].get("workspace_id").is_none());

        let rolled_back = call(
            &state,
            &local,
            methods::MEMORY_ROLLBACK,
            json!({"memory_id": memory_id, "version": 1, "reason": "undo"}),
        )
        .await;
        assert!(rolled_back.error.is_none(), "{:?}", rolled_back.error);
        let rolled_back = rolled_back.result.unwrap();
        assert_eq!(rolled_back["memory"]["state"], "candidate");
        assert_eq!(rolled_back["memory"]["tier"], "semantic");

        let versions = call(
            &state,
            &local,
            methods::MEMORY_VERSIONS,
            json!({"memory_id": memory_id}),
        )
        .await;
        let versions = versions.result.unwrap();
        assert_eq!(versions["versions"].as_array().unwrap().len(), 4);
    }

    #[tokio::test]
    async fn versions_allow_remote_read_but_mutations_are_local_only() {
        let state = test_state().await;
        let workspace = state.store.get_or_create_default_workspace().await.unwrap();
        let memory = memory_fixture(workspace.id, MemoryState::Active, Some("conv_1"));
        let memory_id = memory.id;
        state.store.insert_memory(memory).await.unwrap();
        let remote = remote_read_context();

        let versions = call(
            &state,
            &remote,
            methods::MEMORY_VERSIONS,
            json!({"memory_id": memory_id}),
        )
        .await;
        assert!(versions.error.is_none(), "{:?}", versions.error);
        let versions = versions.result.unwrap();
        assert_eq!(versions["versions"].as_array().unwrap().len(), 1);

        for (method, params) in [
            (methods::MEMORY_PROMOTE, json!({"memory_id": memory_id})),
            (
                methods::MEMORY_ROLLBACK,
                json!({"memory_id": memory_id, "version": 1}),
            ),
            (
                methods::MEMORY_REVIEW,
                json!({"memory_id": memory_id, "approve": true}),
            ),
        ] {
            let response = call(&state, &remote, method, params).await;
            let error = response.error.unwrap();
            assert_eq!(error.code, app_codes::POLICY_DENIED);
            assert_eq!(error.message, "local_only");
        }
    }

    #[tokio::test]
    async fn promote_validates_provenance_and_unknown_memories() {
        let state = test_state().await;
        let workspace = state.store.get_or_create_default_workspace().await.unwrap();
        let local = AuthContext::local();

        let unprovenanced = memory_fixture(workspace.id, MemoryState::Active, None);
        let unprovenanced_id = unprovenanced.id;
        state.store.insert_memory(unprovenanced).await.unwrap();
        let response = call(
            &state,
            &local,
            methods::MEMORY_PROMOTE,
            json!({"memory_id": unprovenanced_id}),
        )
        .await;
        let error = response.error.unwrap();
        assert_eq!(error.code, app_codes::BAD_PARAMS);
        assert_eq!(error.message, "invalid_params");
        assert!(error.data.is_none());

        let missing = MemoryId::new();
        let response = call(
            &state,
            &local,
            methods::MEMORY_PROMOTE,
            json!({"memory_id": missing}),
        )
        .await;
        assert_eq!(response.error.unwrap().code, app_codes::NOT_FOUND);

        let response = call(
            &state,
            &local,
            methods::MEMORY_VERSIONS,
            json!({"memory_id": missing}),
        )
        .await;
        assert_eq!(response.error.unwrap().code, app_codes::NOT_FOUND);

        // Version zero is rejected before touching the store.
        let active = memory_fixture(workspace.id, MemoryState::Active, Some("conv_1"));
        let active_id = active.id;
        state.store.insert_memory(active).await.unwrap();
        let response = call(
            &state,
            &local,
            methods::MEMORY_ROLLBACK,
            json!({"memory_id": active_id, "version": 0}),
        )
        .await;
        assert_eq!(response.error.unwrap().code, app_codes::BAD_PARAMS);
    }

    fn remote_task_context() -> AuthContext {
        AuthContext {
            principal_id: "phone".to_owned(),
            local: false,
            sid: Some("sid_task".to_owned()),
            capabilities: vec!["task.read".to_owned(), "task.write".to_owned()],
            expires_at: None,
            role: crate::pairing::ClientRole::Controller,
            workspace_id: None,
            max_risk: None,
            pairing_key: None,
        }
    }

    #[tokio::test]
    async fn feedback_capture_is_controller_only_and_audits_without_comment() {
        let state = test_state().await;
        let workspace = state
            .store
            .get_or_create_default_workspace()
            .await
            .unwrap()
            .id;
        let task_id = seed_task(&state.store, workspace, TaskState::Done, "Feedback me").await;
        let local = AuthContext::local();

        let response = call(
            &state,
            &local,
            methods::FEEDBACK_CREATE,
            json!({
                "task_id": task_id,
                "kind": "correction",
                "comment": "Use the staging bucket",
                "metadata": {"surface": "web"}
            }),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let result = response.result.unwrap();
        assert_eq!(result["feedback"]["kind"], "correction");
        assert_eq!(result["feedback"]["state"], "linked");
        assert_eq!(result["feedback"]["created_by"], "local");
        let feedback_id = result["feedback"]["id"].as_str().unwrap().to_owned();

        // Viewers may read but never submit or update feedback.
        let viewer = AuthContext {
            capabilities: vec!["task.read".to_owned()],
            ..remote_read_context()
        };
        let response = call(
            &state,
            &viewer,
            methods::FEEDBACK_LIST,
            json!({"task_id": task_id}),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        assert_eq!(response.result.unwrap()["feedback"][0]["id"], feedback_id);

        let response = call(
            &state,
            &viewer,
            methods::FEEDBACK_CREATE,
            json!({"task_id": task_id, "kind": "up"}),
        )
        .await;
        let error = response.error.unwrap();
        assert_eq!(error.code, app_codes::POLICY_DENIED);
        assert_eq!(error.message, "capability_denied");

        let response = call(
            &state,
            &remote_task_context(),
            methods::FEEDBACK_UPDATE,
            json!({"feedback_id": feedback_id, "state": "processed"}),
        )
        .await;
        let error = response.error.unwrap();
        assert_eq!(error.code, app_codes::POLICY_DENIED);
        assert_eq!(error.message, "local_only");

        let response = call(
            &state,
            &local,
            methods::FEEDBACK_UPDATE,
            json!({"feedback_id": feedback_id, "state": "dismissed"}),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        assert_eq!(response.result.unwrap()["feedback"]["state"], "dismissed");

        // Audit entries name the record and kind but never the comment body.
        let entries = state.store.list_audit(workspace, 20).await.unwrap();
        let recorded = entries
            .iter()
            .find(|entry| entry.action == "feedback_recorded")
            .expect("feedback_recorded audit");
        assert_eq!(recorded.detail["kind"], "correction");
        assert!(!recorded.detail.to_string().contains("staging"));
        assert!(
            entries
                .iter()
                .any(|entry| entry.action == "feedback_updated")
        );
    }

    #[tokio::test]
    async fn feedback_process_creates_review_candidate_idempotently_and_audits_without_comment() {
        let state = test_state().await;
        let workspace = state
            .store
            .get_or_create_default_workspace()
            .await
            .unwrap()
            .id;
        let task_id = seed_task(&state.store, workspace, TaskState::Done, "Remember style").await;
        let local = AuthContext::local();

        let response = call(
            &state,
            &local,
            methods::FEEDBACK_CREATE,
            json!({
                "task_id": task_id,
                "kind": "remember",
                "comment": "Prefer concise commit messages",
                "metadata": {"surface": "web"}
            }),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let feedback_id = response.result.unwrap()["feedback"]["id"]
            .as_str()
            .unwrap()
            .to_owned();

        let response = call(
            &state,
            &local,
            methods::FEEDBACK_PROCESS,
            json!({"feedback_id": feedback_id}),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let result = response.result.unwrap();
        let candidate = result["candidate"].clone();
        let candidate_id = candidate["id"].as_str().unwrap().to_owned();
        assert_eq!(candidate["state"], "candidate");
        assert_eq!(candidate["scope"], "workspace");
        assert_eq!(candidate["scope_id"], workspace.to_string());
        assert!(candidate["project_id"].is_null());
        assert_eq!(candidate["kind"], "preference");
        assert_eq!(candidate["source"], "native");
        assert_eq!(candidate["source_ref"], format!("feedback:{feedback_id}"));
        assert_eq!(candidate["tier"], "semantic");
        assert_eq!(candidate["sensitivity"], "internal");
        assert_eq!(candidate["content"], "Prefer concise commit messages");
        let confidence = candidate["confidence"].as_f64().unwrap();
        assert!((confidence - 0.7).abs() < 1e-6, "{confidence}");
        assert_eq!(result["feedback"]["state"], "processed");
        assert_eq!(
            result["feedback"]["metadata"]["candidate_memory_id"],
            candidate_id
        );
        assert_eq!(result["feedback"]["metadata"]["processed_by"], "local");
        // Existing metadata keys survive the processing merge.
        assert_eq!(result["feedback"]["metadata"]["surface"], "web");

        // The candidate is persisted as a Candidate row, never Active.
        let stored = state
            .store
            .get_memory(candidate_id.parse().unwrap())
            .await
            .unwrap()
            .expect("candidate memory");
        assert_eq!(stored.state, MemoryState::Candidate);
        assert_eq!(stored.workspace_id, workspace);

        // A repeat returns the same candidate and does not create a second row.
        let response = call(
            &state,
            &local,
            methods::FEEDBACK_PROCESS,
            json!({"feedback_id": feedback_id}),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let repeated = response.result.unwrap();
        assert_eq!(repeated["candidate"]["id"], candidate_id);
        assert_eq!(
            repeated["feedback"]["metadata"]["candidate_memory_id"],
            candidate_id
        );
        let candidates = state
            .store
            .list_memories(workspace, Some(MemoryState::Candidate))
            .await
            .unwrap();
        assert_eq!(candidates.len(), 1);

        // Audit names the record and candidate but never the comment body.
        let entries = state.store.list_audit(workspace, 50).await.unwrap();
        let processed = entries
            .iter()
            .find(|entry| entry.action == "feedback_processed")
            .expect("feedback_processed audit");
        assert_eq!(processed.detail["feedback_id"], feedback_id);
        assert_eq!(processed.detail["candidate_memory_id"], candidate_id);
        assert_eq!(processed.detail["kind"], "remember");
        assert!(!processed.detail.to_string().contains("concise"));
        assert!(!processed.detail.to_string().contains("commit"));
    }

    #[tokio::test]
    async fn feedback_process_inherits_project_scope_from_task() {
        let state = test_state().await;
        let workspace = state
            .store
            .get_or_create_default_workspace()
            .await
            .unwrap()
            .id;
        let (project_id, task_id) =
            seed_project_task(&state.store, workspace, "Project memory").await;
        let local = AuthContext::local();

        let response = call(
            &state,
            &local,
            methods::FEEDBACK_CREATE,
            json!({
                "task_id": task_id,
                "kind": "remember",
                "comment": "Always use UTC timestamps"
            }),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let feedback_id = response.result.unwrap()["feedback"]["id"]
            .as_str()
            .unwrap()
            .to_owned();

        let response = call(
            &state,
            &local,
            methods::FEEDBACK_PROCESS,
            json!({"feedback_id": feedback_id}),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let result = response.result.unwrap();
        assert_eq!(result["candidate"]["scope"], "project");
        assert_eq!(result["candidate"]["scope_id"], project_id.to_string());
        assert_eq!(result["candidate"]["project_id"], project_id.to_string());
        assert_eq!(result["candidate"]["kind"], "constraint");
        assert_eq!(result["feedback"]["state"], "processed");

        // The project partition owns the candidate; workspace recall excludes it.
        let project_candidates = state
            .store
            .list_project_memories(workspace, project_id, Some(&[MemoryState::Candidate]))
            .await
            .unwrap();
        assert_eq!(project_candidates.len(), 1);
    }

    #[tokio::test]
    async fn feedback_process_maps_kinds_and_rejects_non_actionable_feedback() {
        let state = test_state().await;
        let workspace = state
            .store
            .get_or_create_default_workspace()
            .await
            .unwrap()
            .id;
        let task_id = seed_task(&state.store, workspace, TaskState::Done, "Feedback kinds").await;
        let local = AuthContext::local();

        let create = |kind: &'static str, comment: Option<String>| {
            let state = Arc::clone(&state);
            async move {
                let mut params = json!({"task_id": task_id, "kind": kind});
                if let Some(comment) = comment {
                    params["comment"] = json!(comment);
                }
                let response = call(
                    &state,
                    &AuthContext::local(),
                    methods::FEEDBACK_CREATE,
                    params,
                )
                .await;
                assert!(response.error.is_none(), "{:?}", response.error);
                response.result.unwrap()["feedback"]["id"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            }
        };

        // Forget becomes an explicit negative constraint.
        let forget_id = create("forget", Some("ask before deleting files".to_owned())).await;
        let response = call(
            &state,
            &local,
            methods::FEEDBACK_PROCESS,
            json!({"feedback_id": forget_id}),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let forget = response.result.unwrap();
        assert_eq!(forget["candidate"]["kind"], "constraint");
        assert_eq!(
            forget["candidate"]["content"],
            "Do not repeat: ask before deleting files"
        );

        // Correction stays factual unless preference wording is detected.
        let correction_id = create("correction", Some("Use the staging bucket".to_owned())).await;
        let response = call(
            &state,
            &local,
            methods::FEEDBACK_PROCESS,
            json!({"feedback_id": correction_id}),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let correction = response.result.unwrap();
        assert_eq!(correction["candidate"]["kind"], "fact");
        assert_eq!(correction["candidate"]["content"], "Use the staging bucket");

        let preferred_id = create("correction", Some("I prefer staging buckets".to_owned())).await;
        let response = call(
            &state,
            &local,
            methods::FEEDBACK_PROCESS,
            json!({"feedback_id": preferred_id}),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        assert_eq!(response.result.unwrap()["candidate"]["kind"], "preference");

        // Remember requires a comment and caps it at 2000 characters.
        let empty_id = create("remember", None).await;
        let response = call(
            &state,
            &local,
            methods::FEEDBACK_PROCESS,
            json!({"feedback_id": empty_id}),
        )
        .await;
        let error = response.error.unwrap();
        assert_eq!(error.code, app_codes::BAD_PARAMS);
        assert_eq!(error.message, "comment_required");

        let long_comment = "x".repeat(2_001);
        let long_id = create("remember", Some(long_comment.clone())).await;
        let response = call(
            &state,
            &local,
            methods::FEEDBACK_PROCESS,
            json!({"feedback_id": long_id}),
        )
        .await;
        let error = response.error.unwrap();
        assert_eq!(error.code, app_codes::BAD_PARAMS);
        assert_eq!(error.message, "comment_too_long");

        // Ratings never become candidates.
        for kind in ["up", "down"] {
            let rating_id = create(kind, None).await;
            let response = call(
                &state,
                &local,
                methods::FEEDBACK_PROCESS,
                json!({"feedback_id": rating_id}),
            )
            .await;
            let error = response.error.unwrap();
            assert_eq!(error.code, app_codes::BAD_PARAMS);
            assert_eq!(error.message, "feedback_not_actionable");
            let stored = state
                .store
                .get_feedback(rating_id.parse().unwrap())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(stored.state, FeedbackState::Linked);
        }

        // Processing is local-only and controller-only.
        let response = call(
            &state,
            &remote_task_context(),
            methods::FEEDBACK_PROCESS,
            json!({"feedback_id": correction_id}),
        )
        .await;
        let error = response.error.unwrap();
        assert_eq!(error.code, app_codes::POLICY_DENIED);
        assert_eq!(error.message, "local_only");

        let viewer = AuthContext {
            capabilities: vec!["task.read".to_owned()],
            ..remote_read_context()
        };
        let response = call(
            &state,
            &viewer,
            methods::FEEDBACK_PROCESS,
            json!({"feedback_id": correction_id}),
        )
        .await;
        let error = response.error.unwrap();
        assert_eq!(error.code, app_codes::POLICY_DENIED);
        assert_eq!(error.message, "capability_denied");
    }

    #[tokio::test]
    async fn projects_crud_archive_restore_delete_auth_and_audit() {
        let state = test_state().await;
        let workspace = state
            .store
            .get_or_create_default_workspace()
            .await
            .unwrap()
            .id;
        let local = AuthContext::local();

        let response = call(
            &state,
            &local,
            methods::PROJECTS_CREATE,
            json!({
                "name": " Release 2.0 ",
                "goal": "ship projects",
                "policy": {"autonomy": "L3", "risk_ceiling": "R1", "memory_scope": "project"},
                "members": ["alice", "alice", "bob"]
            }),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let result = response.result.unwrap();
        assert_eq!(result["project"]["name"], "Release 2.0");
        assert_eq!(result["project"]["status"], "active");
        assert_eq!(result["project"]["created_by"], "local");
        assert_eq!(result["project"]["policy"]["autonomy"], "L3");
        assert_eq!(result["project"]["members"], json!(["alice", "bob"]));
        let project_id = result["project"]["id"].as_str().unwrap().to_owned();

        // Names are unique per workspace.
        let response = call(
            &state,
            &local,
            methods::PROJECTS_CREATE,
            json!({"name": "Release 2.0"}),
        )
        .await;
        assert_eq!(response.error.unwrap().code, app_codes::CONFLICT);
        let response = call(
            &state,
            &local,
            methods::PROJECTS_CREATE,
            json!({"name": "   "}),
        )
        .await;
        assert_eq!(response.error.unwrap().code, app_codes::BAD_PARAMS);

        // Viewers may read but never create or mutate.
        let viewer = AuthContext {
            capabilities: vec!["task.read".to_owned()],
            ..remote_read_context()
        };
        let response = call(&state, &viewer, methods::PROJECTS_LIST, json!({})).await;
        assert!(response.error.is_none(), "{:?}", response.error);
        assert_eq!(response.result.unwrap()["projects"][0]["id"], project_id);
        let response = call(
            &state,
            &viewer,
            methods::PROJECTS_GET,
            json!({"project_id": project_id}),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let response = call(
            &state,
            &viewer,
            methods::PROJECTS_CREATE,
            json!({"name": "Viewer project"}),
        )
        .await;
        assert_eq!(response.error.unwrap().code, app_codes::POLICY_DENIED);

        // Remote controllers may mutate projects (no local-only gate).
        let controller = remote_task_context();
        let response = call(
            &state,
            &controller,
            methods::PROJECTS_UPDATE,
            json!({
                "project_id": project_id,
                "name": "Release 2.1",
                "goal": "",
                "members": ["carol"]
            }),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let updated = response.result.unwrap();
        assert_eq!(updated["project"]["name"], "Release 2.1");
        assert!(updated["project"].get("goal").is_none());
        assert_eq!(updated["project"]["members"], json!(["carol"]));

        for (method, expected) in [
            (methods::PROJECTS_ARCHIVE, "archived"),
            (methods::PROJECTS_RESTORE, "active"),
        ] {
            let response = call(
                &state,
                &controller,
                method,
                json!({"project_id": project_id}),
            )
            .await;
            assert!(response.error.is_none(), "{:?}", response.error);
            assert_eq!(response.result.unwrap()["project"]["status"], expected);
        }
        let response = call(
            &state,
            &local,
            methods::PROJECTS_TASKS,
            json!({"project_id": project_id}),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        assert_eq!(response.result.unwrap()["tasks"], json!([]));
        let response = call(
            &state,
            &local,
            methods::PROJECTS_ITEMS,
            json!({"project_id": project_id}),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        assert_eq!(response.result.unwrap()["items"], json!([]));

        // Deletion is destructive and stays local-only even for a controller.
        let response = call(
            &state,
            &controller,
            methods::PROJECTS_DELETE,
            json!({"project_id": project_id}),
        )
        .await;
        let error = response.error.unwrap();
        assert_eq!(error.code, app_codes::POLICY_DENIED);
        assert_eq!(error.message, "local_only");

        let response = call(
            &state,
            &local,
            methods::PROJECTS_DELETE,
            json!({"project_id": project_id}),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        assert_eq!(response.result.unwrap()["project"]["id"], project_id);
        let response = call(
            &state,
            &local,
            methods::PROJECTS_GET,
            json!({"project_id": project_id}),
        )
        .await;
        assert_eq!(response.error.unwrap().code, app_codes::NOT_FOUND);

        let entries = state.store.list_audit(workspace, 50).await.unwrap();
        for action in [
            "project_created",
            "project_updated",
            "project_archived",
            "project_restored",
            "project_deleted",
        ] {
            assert!(
                entries.iter().any(|entry| entry.action == action),
                "missing audit entry {action}"
            );
        }
    }

    #[tokio::test]
    async fn project_overview_aggregates_and_enforces_workspace_scope() {
        let state = test_state().await;
        let workspace = state.store.get_or_create_default_workspace().await.unwrap();
        let now = Utc::now();
        let project = state
            .store
            .create_project(Project {
                id: ProjectId::new(),
                workspace_id: workspace.id,
                name: "Overview".to_owned(),
                goal: Some("aggregate the project".to_owned()),
                status: ProjectStatus::Active,
                policy: ProjectPolicy {
                    autonomy: Some(AutonomyLevel::L2),
                    risk_ceiling: Some(RiskLevel::R1),
                    memory_scope: Some("project".to_owned()),
                },
                members: vec!["alice".to_owned()],
                created_by: "local".to_owned(),
                created_at: now,
                updated_at: now,
            })
            .await
            .unwrap();
        let channel = state
            .store
            .ensure_channel(Channel {
                id: sbot_domain::ChannelId::new(),
                workspace_id: workspace.id,
                kind: ChannelKind::Cli,
                config: json!({}),
                enabled: true,
                read_position: None,
                created_at: now,
            })
            .await
            .unwrap();
        let thread = state
            .store
            .get_or_create_thread(channel.id, "overview-thread", Some("Overview thread"))
            .await
            .unwrap();
        let task = Task {
            id: TaskId::new(),
            workspace_id: workspace.id,
            thread_id: Some(thread.id),
            title: "Overview task".to_owned(),
            state: TaskState::Done,
            mandate: Mandate::for_task("overview", "tester"),
            policy_version: 1,
            device_id: None,
            project_id: Some(project.id),
            skill_id: None,
            bot_id: None,
            memory_mode: Default::default(),
            created_at: now,
            ended_at: Some(now),
        };
        let task_id = task.id;
        let run = DomainRun {
            id: RunId::new(),
            task_id,
            state: RunState::Completed,
            model: None,
            started_at: now,
            ended_at: Some(now),
            report: None,
        };
        let run_id = run.id;
        state.store.create_task_with_run(task, run).await.unwrap();

        let pack = state
            .store
            .create_context_pack(ContextPack {
                id: ContextPackId::new(),
                workspace_id: workspace.id,
                task_id: None,
                name: Some("Overview pack".to_owned()),
                sources: Vec::new(),
                state: ContextPackState::Active,
                created_at: now,
            })
            .await
            .unwrap();
        state
            .store
            .add_project_item_if_project(
                project.id,
                workspace.id,
                ProjectItemKind::ContextPack,
                pack.id.as_str(),
            )
            .await
            .unwrap();
        let artifact = state
            .store
            .create_artifact(Artifact {
                id: ArtifactId::new(),
                task_id,
                kind: "undo".to_owned(),
                uri: "backup.txt".to_owned(),
                metadata: json!({}),
                created_at: now,
            })
            .await
            .unwrap();
        state
            .store
            .add_project_item_if_project(
                project.id,
                workspace.id,
                ProjectItemKind::Artifact,
                artifact.id.as_str(),
            )
            .await
            .unwrap();
        let approval = state
            .store
            .create_approval(Approval {
                id: ApprovalId::new(),
                workspace_id: workspace.id,
                task_id,
                run_id,
                action: ActionRequest {
                    tool: "fs.write".to_owned(),
                    arguments: json!({"path": "notes.txt"}),
                    summary: "write notes".to_owned(),
                    impact: "local write".to_owned(),
                    preview: None,
                    reversible: true,
                    compensator: Some("fs.restore".to_owned()),
                    idempotency_key: format!("overview-{run_id}"),
                },
                risk: RiskLevel::R2,
                policy_rule_id: None,
                state: ApprovalState::Pending,
                requested_at: now,
                expires_at: now + chrono::Duration::minutes(5),
                decided_at: None,
                decided_by: None,
                delegation_id: None,
                decision: None,
                second_confirmed: false,
            })
            .await
            .unwrap();
        state
            .store
            .add_project_item_if_project(
                project.id,
                workspace.id,
                ProjectItemKind::Decision,
                approval.id.as_str(),
            )
            .await
            .unwrap();
        let memory = Memory {
            id: MemoryId::new(),
            workspace_id: workspace.id,
            project_id: Some(project.id),
            scope: MemoryScope::Project,
            scope_id: project.id.to_string(),
            tier: MemoryTier::Semantic,
            kind: MemoryKind::Fact,
            title: "Overview fact".to_owned(),
            content: "The overview fact is visible.".to_owned(),
            source: MemorySource::User,
            source_ref: Some("test".to_owned()),
            confidence: 0.9,
            sensitivity: Sensitivity::Internal,
            state: MemoryState::Active,
            pinned: false,
            superseded_by: None,
            valid_from: Some(now),
            valid_to: None,
            created_at: now,
            updated_at: now,
        };
        state.store.insert_memory(memory.clone()).await.unwrap();

        let local = AuthContext::local();
        let response = call(
            &state,
            &local,
            methods::PROJECTS_OVERVIEW,
            json!({"project_id": project.id}),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let result = response.result.unwrap();
        assert_eq!(result["project"]["id"], project.id.to_string());
        assert_eq!(result["policy"]["autonomy"], "L2");
        assert_eq!(result["status"], "active");
        assert_eq!(result["members"], json!(["alice"]));
        assert_eq!(result["tasks"][0]["id"], task_id.to_string());
        assert_eq!(
            result["items_by_kind"]["task"],
            json!([task_id.to_string()])
        );
        assert_eq!(
            result["items_by_kind"]["thread"],
            json!([thread.id.to_string()])
        );
        assert_eq!(
            result["items_by_kind"]["context_pack"],
            json!([pack.id.to_string()])
        );
        assert_eq!(
            result["items_by_kind"]["artifact"],
            json!([artifact.id.to_string()])
        );
        assert_eq!(
            result["items_by_kind"]["decision"],
            json!([approval.id.to_string()])
        );
        assert_eq!(result["memories"][0]["id"], memory.id.to_string());
        assert_eq!(result["memories"][0]["content"], memory.content);
        assert_eq!(result["counts"]["tasks"], 1);
        assert_eq!(result["counts"]["items"], 5);
        assert_eq!(result["counts"]["memories"], 1);
        assert!(result["generated_at"].as_str().is_some());

        // A read-only viewer with task.read may inspect the overview.
        let viewer = AuthContext {
            capabilities: vec!["task.read".to_owned()],
            ..remote_read_context()
        };
        let response = call(
            &state,
            &viewer,
            methods::PROJECTS_OVERVIEW,
            json!({"project_id": project.id}),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);

        // A token bound to another workspace is denied.
        let other = state
            .store
            .create_workspace(Workspace {
                id: WorkspaceId::new(),
                name: "Other".to_owned(),
                settings: json!({}),
                created_at: now,
            })
            .await
            .unwrap();
        let bound = AuthContext {
            workspace_id: Some(other.id),
            ..viewer
        };
        let response = call(
            &state,
            &bound,
            methods::PROJECTS_OVERVIEW,
            json!({"project_id": project.id}),
        )
        .await;
        assert_eq!(response.error.unwrap().code, app_codes::POLICY_DENIED);
    }

    #[tokio::test]
    async fn subscriptions_crud_auth_and_audit() {
        let state = test_state().await;
        let workspace = state
            .store
            .get_or_create_default_workspace()
            .await
            .unwrap()
            .id;
        let local = AuthContext::local();

        let response = call(
            &state,
            &local,
            methods::SUBSCRIPTIONS_CREATE,
            json!({
                "kind": "email_thread",
                "target": "mail/thread-1",
                "label": "Release watch"
            }),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let result = response.result.unwrap();
        assert_eq!(result["subscription"]["kind"], "email_thread");
        assert_eq!(result["subscription"]["state"], "active");
        assert_eq!(result["subscription"]["created_by"], "local");
        let subscription_id = result["subscription"]["id"].as_str().unwrap().to_owned();

        // The unique target is scoped to (workspace, kind, target).
        let response = call(
            &state,
            &local,
            methods::SUBSCRIPTIONS_CREATE,
            json!({"kind": "email_thread", "target": "mail/thread-1"}),
        )
        .await;
        assert_eq!(response.error.unwrap().code, app_codes::CONFLICT);

        // An unknown thread is rejected before any row is written.
        let response = call(
            &state,
            &local,
            methods::SUBSCRIPTIONS_CREATE,
            json!({
                "kind": "thread",
                "target": "thread/missing",
                "thread_id": sbot_domain::ThreadId::new(),
            }),
        )
        .await;
        assert_eq!(response.error.unwrap().code, app_codes::NOT_FOUND);

        // Viewers may read but never create or mutate.
        let viewer = AuthContext {
            capabilities: vec!["task.read".to_owned()],
            ..remote_read_context()
        };
        let response = call(&state, &viewer, methods::SUBSCRIPTIONS_LIST, json!({})).await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let result = response.result.unwrap();
        assert_eq!(result["subscriptions"][0]["id"], subscription_id);
        assert_eq!(result["subscriptions"][0]["direct_pass"], false);
        assert!(result["subscriptions"][0].get("task_id").is_none());

        let response = call(
            &state,
            &viewer,
            methods::SUBSCRIPTIONS_CREATE,
            json!({"kind": "pr", "target": "acme/repo#1"}),
        )
        .await;
        assert_eq!(response.error.unwrap().code, app_codes::POLICY_DENIED);

        // A remote controller may create, but state changes stay local-only.
        let controller = remote_task_context();
        let response = call(
            &state,
            &controller,
            methods::SUBSCRIPTIONS_CREATE,
            json!({"workspace_id": workspace, "kind": "pr", "target": "acme/repo#2"}),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let remote_id = response.result.unwrap()["subscription"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let response = call(
            &state,
            &controller,
            methods::SUBSCRIPTIONS_UPDATE,
            json!({"subscription_id": remote_id, "state": "muted"}),
        )
        .await;
        let error = response.error.unwrap();
        assert_eq!(error.code, app_codes::POLICY_DENIED);
        assert_eq!(error.message, "local_only");

        // Local updates, filtering and deletion.
        let response = call(
            &state,
            &local,
            methods::SUBSCRIPTIONS_UPDATE,
            json!({"subscription_id": subscription_id, "state": "muted"}),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        assert_eq!(response.result.unwrap()["subscription"]["state"], "muted");
        let response = call(
            &state,
            &local,
            methods::SUBSCRIPTIONS_LIST,
            json!({"state": "muted"}),
        )
        .await;
        let result = response.result.unwrap();
        assert_eq!(result["subscriptions"].as_array().unwrap().len(), 1);
        assert_eq!(result["subscriptions"][0]["id"], subscription_id);

        let response = call(
            &state,
            &local,
            methods::SUBSCRIPTIONS_DELETE,
            json!({"subscription_id": remote_id}),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        assert!(
            state
                .store
                .get_subscription(remote_id.parse().unwrap())
                .await
                .unwrap()
                .is_none()
        );

        let entries = state.store.list_audit(workspace, 50).await.unwrap();
        for action in [
            "subscription_created",
            "subscription_updated",
            "subscription_deleted",
        ] {
            assert!(
                entries.iter().any(|entry| entry.action == action),
                "missing {action} audit entry"
            );
        }
        let created = entries
            .iter()
            .find(|entry| entry.action == "subscription_created")
            .unwrap();
        assert_eq!(created.detail["kind"], "email_thread");
        assert_eq!(created.detail["target"], "mail/thread-1");
    }

    #[tokio::test]
    async fn threads_get_aggregates_scopes_and_read_auth() {
        let state = test_state().await;
        let workspace = state
            .store
            .get_or_create_default_workspace()
            .await
            .unwrap()
            .id;
        let channel = state
            .store
            .ensure_channel(Channel {
                id: sbot_domain::ChannelId::new(),
                workspace_id: workspace,
                kind: ChannelKind::Cli,
                config: json!({}),
                enabled: true,
                read_position: None,
                created_at: Utc::now(),
            })
            .await
            .unwrap();
        let thread = state
            .store
            .get_or_create_thread(channel.id, "thread-1", Some("Release thread"))
            .await
            .unwrap();
        let other_thread = state
            .store
            .get_or_create_thread(channel.id, "thread-2", None)
            .await
            .unwrap();

        // 51 triggers prove the "last 50" bound and ascending order. The
        // oldest is dropped; the first retained message carries long text.
        let base = Utc::now() - chrono::Duration::seconds(60);
        for index in 0..51 {
            let text = if index == 1 {
                "x".repeat(600)
            } else {
                format!("comment {index}")
            };
            state
                .store
                .insert_trigger(sbot_domain::Trigger {
                    id: sbot_domain::TriggerId::new(),
                    workspace_id: workspace,
                    channel_id: channel.id,
                    thread_id: thread.id,
                    external_id: Some(format!("comment-{index}")),
                    actor: Some("alice".to_owned()),
                    content: sbot_domain::TriggerContent::text(text),
                    disposition: sbot_domain::TriggerDisposition::Accepted,
                    received_at: base + chrono::Duration::seconds(index),
                })
                .await
                .unwrap();
        }

        let project = state
            .store
            .create_project(Project {
                id: ProjectId::new(),
                workspace_id: workspace,
                name: "Release 2.0".to_owned(),
                goal: None,
                status: ProjectStatus::Active,
                policy: ProjectPolicy::default(),
                members: Vec::new(),
                created_by: "local".to_owned(),
                created_at: Utc::now(),
                updated_at: Utc::now(),
            })
            .await
            .unwrap();
        let created_at = Utc::now();
        let task = Task {
            id: TaskId::new(),
            workspace_id: workspace,
            thread_id: Some(thread.id),
            title: "Ship release".to_owned(),
            state: TaskState::Done,
            mandate: Mandate::for_task("ship release", "tester"),
            policy_version: 1,
            device_id: None,
            project_id: Some(project.id),
            skill_id: None,
            bot_id: None,
            memory_mode: Default::default(),
            created_at,
            ended_at: Some(created_at),
        };
        let task_id = task.id;
        state
            .store
            .create_task_with_run(
                task,
                DomainRun {
                    id: RunId::new(),
                    task_id,
                    state: RunState::Completed,
                    model: Some("mock/test".to_owned()),
                    started_at: created_at,
                    ended_at: Some(created_at),
                    report: None,
                },
            )
            .await
            .unwrap();
        let unrelated = Task {
            id: TaskId::new(),
            workspace_id: workspace,
            thread_id: Some(other_thread.id),
            title: "Other thread".to_owned(),
            state: TaskState::Done,
            mandate: Mandate::for_task("other", "tester"),
            policy_version: 1,
            device_id: None,
            project_id: None,
            skill_id: None,
            bot_id: None,
            memory_mode: Default::default(),
            created_at,
            ended_at: Some(created_at),
        };
        let unrelated_id = unrelated.id;
        state
            .store
            .create_task_with_run(
                unrelated,
                DomainRun {
                    id: RunId::new(),
                    task_id: unrelated_id,
                    state: RunState::Completed,
                    model: Some("mock/test".to_owned()),
                    started_at: created_at,
                    ended_at: Some(created_at),
                    report: None,
                },
            )
            .await
            .unwrap();
        let subscription = state
            .store
            .create_subscription(sbot_domain::Subscription {
                id: SubscriptionId::new(),
                workspace_id: workspace,
                kind: sbot_domain::SubscriptionKind::Thread,
                target: "thread/external-1".to_owned(),
                thread_id: Some(thread.id),
                label: Some("Release watch".to_owned()),
                state: SubscriptionState::Active,
                created_by: "local".to_owned(),
                created_at,
                updated_at: created_at,
                last_activity_at: None,
            })
            .await
            .unwrap();
        let missing = sbot_domain::ThreadId::new();

        let local = AuthContext::local();
        let response = call(
            &state,
            &local,
            methods::THREADS_GET,
            json!({"thread_id": thread.id}),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let result = response.result.unwrap();
        assert_eq!(result["thread"]["id"], thread.id.to_string());
        assert_eq!(result["thread"]["external_id"], "thread-1");
        assert_eq!(result["channel"]["id"], channel.id.to_string());
        assert_eq!(result["channel"]["kind"], "cli");

        let triggers = result["triggers"].as_array().unwrap();
        assert_eq!(triggers.len(), 50);
        assert_eq!(triggers[0]["external_id"], "comment-1");
        assert_eq!(triggers[0]["actor"], "alice");
        assert_eq!(triggers[0]["clipped"], true);
        assert_eq!(triggers[0]["text"].as_str().unwrap().chars().count(), 500);
        assert_eq!(triggers[49]["external_id"], "comment-50");
        assert_eq!(triggers[49]["clipped"], false);

        let tasks = result["tasks"].as_array().unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0]["id"], task_id.to_string());
        assert_eq!(tasks[0]["state"], "done");
        assert_eq!(
            result["subscriptions"][0]["id"],
            subscription.id.to_string()
        );
        assert_eq!(result["project"]["id"], project.id.to_string());
        assert_eq!(result["project"]["name"], "Release 2.0");
        assert!(result.get("direct_pass_task").is_none());
        assert!(result["generated_at"].as_str().is_some());

        // Unknown threads return a stable not_found error.
        let response = call(
            &state,
            &local,
            methods::THREADS_GET,
            json!({"thread_id": missing}),
        )
        .await;
        assert_eq!(response.error.unwrap().code, app_codes::NOT_FOUND);

        // task.read is sufficient for remote viewers.
        let viewer = AuthContext {
            capabilities: vec!["task.read".to_owned()],
            ..remote_read_context()
        };
        let response = call(
            &state,
            &viewer,
            methods::THREADS_GET,
            json!({"thread_id": thread.id}),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);

        // A token bound to another workspace cannot read this thread.
        let other = state
            .store
            .create_workspace(Workspace {
                id: WorkspaceId::new(),
                name: "Other".to_owned(),
                settings: json!({}),
                created_at: Utc::now(),
            })
            .await
            .unwrap();
        let bound = AuthContext {
            workspace_id: Some(other.id),
            ..viewer
        };
        let response = call(
            &state,
            &bound,
            methods::THREADS_GET,
            json!({"thread_id": thread.id}),
        )
        .await;
        assert_eq!(response.error.unwrap().code, app_codes::POLICY_DENIED);
    }

    #[tokio::test]
    async fn watches_crud_test_hits_auth_and_audit() {
        let state = test_state().await;
        let workspace = state
            .store
            .get_or_create_default_workspace()
            .await
            .unwrap()
            .id;
        let local = AuthContext::local();

        let response = call(
            &state,
            &local,
            methods::WATCHES_CREATE,
            json!({
                "name": "Deploy failures",
                "condition": {
                    "channel_kinds": ["cli"],
                    "keywords_all": ["deploy"],
                    "keywords_any": ["failed", "error"]
                },
                "action": "notify",
                "cooldown_secs": 60,
                "max_hits_per_hour": 7
            }),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let result = response.result.unwrap();
        assert_eq!(result["watch"]["name"], "Deploy failures");
        assert_eq!(result["watch"]["action"], "notify");
        assert_eq!(result["watch"]["enabled"], true);
        assert_eq!(result["watch"]["created_by"], "local");
        assert_eq!(result["watch"]["cooldown_secs"], 60);
        assert_eq!(result["watch"]["max_hits_per_hour"], 7);
        let watch_id = result["watch"]["id"].as_str().unwrap().to_owned();

        // Empty filter entries are rejected before insert.
        let response = call(
            &state,
            &local,
            methods::WATCHES_CREATE,
            json!({
                "name": "Invalid",
                "condition": {"keywords_all": ["  "]},
                "action": "notify"
            }),
        )
        .await;
        assert_eq!(response.error.unwrap().code, app_codes::BAD_PARAMS);

        // Viewers may list, test and read hits but not mutate.
        let viewer = AuthContext {
            capabilities: vec!["task.read".to_owned()],
            ..remote_read_context()
        };
        let response = call(&state, &viewer, methods::WATCHES_LIST, json!({})).await;
        assert!(response.error.is_none(), "{:?}", response.error);
        assert_eq!(response.result.unwrap()["watches"][0]["id"], watch_id);

        let response = call(
            &state,
            &viewer,
            methods::WATCHES_TEST,
            json!({
                "watch_id": watch_id,
                "text": "deploy FAILED on prod",
                "channel_kind": "cli"
            }),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let result = response.result.unwrap();
        assert_eq!(result["matched"], true);
        assert_eq!(result["reason"], "condition matched");

        let response = call(
            &state,
            &viewer,
            methods::WATCHES_TEST,
            json!({
                "watch_id": watch_id,
                "text": "rollback finished",
                "channel_kind": "cli"
            }),
        )
        .await;
        assert_eq!(response.result.unwrap()["matched"], false);

        let response = call(
            &state,
            &viewer,
            methods::WATCHES_HITS,
            json!({"watch_id": watch_id}),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        assert!(
            response.result.unwrap()["hits"]
                .as_array()
                .unwrap()
                .is_empty(),
            "watches.test must not record hits"
        );

        let response = call(
            &state,
            &viewer,
            methods::WATCHES_CREATE,
            json!({
                "name": "Viewer rule",
                "condition": {},
                "action": "notify"
            }),
        )
        .await;
        assert_eq!(response.error.unwrap().code, app_codes::POLICY_DENIED);

        // A remote controller still cannot create watch rules: they automate
        // actions and stay local-operator only.
        let controller = remote_task_context();
        let response = call(
            &state,
            &controller,
            methods::WATCHES_CREATE,
            json!({
                "workspace_id": workspace,
                "name": "Remote rule",
                "condition": {},
                "action": "ignore"
            }),
        )
        .await;
        let error = response.error.unwrap();
        assert_eq!(error.code, app_codes::POLICY_DENIED);
        assert_eq!(error.message, "local_only");

        let response = call(
            &state,
            &local,
            methods::WATCHES_UPDATE,
            json!({
                "watch_id": watch_id,
                "enabled": false,
                "action": "auto_task",
                "max_hits_per_hour": 3
            }),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let result = response.result.unwrap();
        assert_eq!(result["watch"]["enabled"], false);
        assert_eq!(result["watch"]["action"], "auto_task");
        assert_eq!(result["watch"]["max_hits_per_hour"], 3);

        // Feedback needs a persisted trigger and hit; scope checks and audit
        // stay on ids only so trigger text never reaches the audit log.
        let channel = state
            .store
            .ensure_channel(Channel {
                id: sbot_domain::ChannelId::new(),
                workspace_id: workspace,
                kind: ChannelKind::Cli,
                config: json!({}),
                enabled: true,
                read_position: None,
                created_at: Utc::now(),
            })
            .await
            .unwrap();
        let thread = state
            .store
            .get_or_create_thread(channel.id, "watch-feedback-thread", None)
            .await
            .unwrap();
        let trigger = sbot_domain::Trigger {
            id: sbot_domain::TriggerId::new(),
            workspace_id: workspace,
            channel_id: channel.id,
            thread_id: thread.id,
            external_id: Some("watch-feedback-msg".to_owned()),
            actor: Some("alice".to_owned()),
            content: sbot_domain::TriggerContent::text("deploy failed on prod"),
            disposition: sbot_domain::TriggerDisposition::Accepted,
            received_at: Utc::now(),
        };
        state.store.insert_trigger(trigger.clone()).await.unwrap();
        let hit = state
            .store
            .record_watch_hit(sbot_domain::WatchHit {
                id: sbot_domain::WatchHitId::new(),
                watch_id: watch_id.parse().unwrap(),
                workspace_id: workspace,
                trigger_id: trigger.id,
                matched_at: Utc::now(),
                action: sbot_domain::WatchAction::Notify,
                outcome: sbot_domain::WatchOutcome::Notified,
                task_id: None,
                feedback: None,
                payload: json!({"reason": "test"}),
            })
            .await
            .unwrap();

        let response = call(
            &state,
            &viewer,
            methods::WATCHES_HIT_FEEDBACK,
            json!({"hit_id": hit.id, "feedback": "useful"}),
        )
        .await;
        assert_eq!(response.error.unwrap().code, app_codes::POLICY_DENIED);

        let response = call(
            &state,
            &local,
            methods::WATCHES_HIT_FEEDBACK,
            json!({"hit_id": hit.id, "feedback": "false_positive"}),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let result = response.result.unwrap();
        assert_eq!(result["hit"]["id"], json!(hit.id));
        assert_eq!(result["hit"]["feedback"], "false_positive");

        let response = call(
            &state,
            &local,
            methods::WATCHES_HIT_FEEDBACK,
            json!({"hit_id": hit.id, "feedback": "maybe"}),
        )
        .await;
        assert_eq!(response.error.unwrap().code, INVALID_PARAMS);

        let response = call(
            &state,
            &viewer,
            methods::WATCHES_HITS,
            json!({"watch_id": watch_id}),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let hits = response.result.unwrap();
        assert_eq!(hits["hits"][0]["feedback"], "false_positive");
        assert_eq!(hits["hits"][0]["id"], json!(hit.id));

        let entries = state.store.list_audit(workspace, 50).await.unwrap();
        let feedback_entry = entries
            .iter()
            .find(|entry| entry.action == "watch_hit_feedback")
            .expect("missing watch_hit_feedback audit entry");
        assert_eq!(feedback_entry.detail["hit_id"], json!(hit.id));
        assert_eq!(feedback_entry.detail["watch_id"], json!(watch_id));
        assert_eq!(feedback_entry.detail["feedback"], "false_positive");
        assert!(
            feedback_entry.detail.get("text").is_none()
                && feedback_entry.detail.get("trigger_text").is_none()
                && feedback_entry.detail.get("trigger_id").is_none(),
            "feedback audit must not copy trigger identifiers or text: {:?}",
            feedback_entry.detail
        );

        let response = call(
            &state,
            &local,
            methods::WATCHES_DELETE,
            json!({"watch_id": watch_id}),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        assert!(
            state
                .store
                .get_watch(watch_id.parse().unwrap())
                .await
                .unwrap()
                .is_none()
        );

        let entries = state.store.list_audit(workspace, 50).await.unwrap();
        for action in ["watch_created", "watch_updated", "watch_deleted"] {
            assert!(
                entries.iter().any(|entry| entry.action == action),
                "missing {action} audit entry"
            );
        }
        let created = entries
            .iter()
            .find(|entry| entry.action == "watch_created")
            .unwrap();
        assert_eq!(created.detail["name"], "Deploy failures");
        assert_eq!(created.detail["action"], "notify");
    }

    #[tokio::test]
    async fn task_export_renders_markdown_and_json_without_config_secrets() {
        let (state, store, dir) = engine_state().await;
        let workspace = store.get_or_create_default_workspace().await.unwrap().id;
        let task_id = seed_task(&store, workspace, TaskState::Done, "Export me & | you").await;

        let markdown_path = dir.path().join("task.md");
        let response = call(
            &state,
            &AuthContext::local(),
            methods::TASK_EXPORT,
            json!({"task_id": task_id, "path": markdown_path}),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let result = response.result.unwrap();
        assert_eq!(result["format"], "markdown");
        let content = std::fs::read_to_string(&markdown_path).expect("markdown export");
        assert!(content.contains("# Export me & \\| you"));
        assert!(content.contains("done"));
        assert!(content.contains("Final report body"));
        assert!(content.contains("fs.write"));
        assert!(content.contains("notes.txt"));
        assert!(
            !content.contains("test-token"),
            "never export config secrets"
        );
        assert_eq!(content.len() as u64, result["bytes"].as_u64().unwrap());
        assert!(result["generated_at"].as_str().is_some());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&markdown_path)
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }

        let json_path = dir.path().join("task.json");
        let response = call(
            &state,
            &AuthContext::local(),
            methods::TASK_EXPORT,
            json!({"task_id": task_id, "path": json_path, "format": "json"}),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let result = response.result.unwrap();
        assert_eq!(result["format"], "json");
        let document: Value =
            serde_json::from_str(&std::fs::read_to_string(&json_path).unwrap()).unwrap();
        assert_eq!(document["task"]["title"], "Export me & | you");
        assert_eq!(document["task"]["state"], "done");
        assert_eq!(document["receipt"]["actions"][0]["tool"], "fs.write");
        assert_eq!(document["receipt"]["actions"][0]["affected"], "notes.txt");
        assert!(document["generated_at"].as_str().is_some());
        assert!(!document.to_string().contains("test-token"));
    }

    #[tokio::test]
    async fn task_export_is_local_only_and_validates_the_destination() {
        let (state, store, dir) = engine_state().await;
        let workspace = store.get_or_create_default_workspace().await.unwrap().id;
        let task_id = seed_task(&store, workspace, TaskState::Done, "Remote guard").await;
        let remote_path = dir.path().join("remote.md");

        let response = call(
            &state,
            &remote_task_context(),
            methods::TASK_EXPORT,
            json!({"task_id": task_id, "path": remote_path}),
        )
        .await;
        let error = response.error.expect("remote export is denied");
        assert_eq!(error.code, app_codes::POLICY_DENIED);
        assert_eq!(error.message, "local_only");
        assert!(!remote_path.exists());

        for path in [
            String::new(),
            ".".to_owned(),
            "/definitely/not/a/real/parent/task.md".to_owned(),
        ] {
            let response = call(
                &state,
                &AuthContext::local(),
                methods::TASK_EXPORT,
                json!({"task_id": task_id, "path": path}),
            )
            .await;
            let error = response.error.expect("invalid path is rejected");
            assert_eq!(error.code, app_codes::BAD_PARAMS);
            assert_eq!(error.message, "invalid_path");
        }
    }

    fn remote_cost_read_context() -> AuthContext {
        AuthContext {
            principal_id: "phone".to_owned(),
            local: false,
            sid: Some("sid_cost".to_owned()),
            capabilities: vec!["receipt.read".to_owned()],
            expires_at: None,
            role: crate::pairing::ClientRole::Viewer,
            workspace_id: None,
            max_risk: None,
            pairing_key: None,
        }
    }

    #[tokio::test]
    async fn cost_summary_includes_task_workspace_day_and_budget_dimensions() {
        let state = test_state().await;
        let workspace = state.store.get_or_create_default_workspace().await.unwrap();
        seed_task(&state.store, workspace.id, TaskState::Done, "First task").await;
        seed_task(&state.store, workspace.id, TaskState::Done, "Second task").await;

        let response = call(
            &state,
            &AuthContext::local(),
            methods::COST_BUDGET_SET,
            json!({
                "daily_micros": 10,
                "monthly_micros": 1_000_000,
                "alert_at_percent": 80,
            }),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let saved = response.result.unwrap();
        assert_eq!(saved["budget"]["daily_micros"], 10);
        assert_eq!(saved["budget"]["alert_at_percent"], 80);
        assert_eq!(saved["status"]["today_micros"], 14);
        assert_eq!(saved["status"]["alert"], true);

        let response = call(
            &state,
            &AuthContext::local(),
            methods::COST_SUMMARY,
            json!({"workspace_id": workspace.id}),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let summary = response.result.unwrap();
        assert_eq!(summary["tasks"], 2);
        // Two run reports of 123 micros outweigh two receipts of 7.
        assert_eq!(summary["total_micros"], 246);
        assert_eq!(summary["by_tool"].as_array().unwrap().len(), 1);
        assert_eq!(summary["by_tool"][0]["name"], "fs.write");
        assert_eq!(summary["by_tool"][0]["micros"], 14);
        assert_eq!(summary["by_tool"][0]["calls"], 2);
        assert_eq!(summary["by_model"][0]["calls"], 2);

        let by_task = summary["by_task"].as_array().unwrap();
        assert_eq!(by_task.len(), 2);
        assert!(
            by_task
                .iter()
                .any(|bucket| bucket["name"] == "First task" && bucket["micros"] == 7)
        );
        let by_workspace = summary["by_workspace"].as_array().unwrap();
        assert_eq!(by_workspace.len(), 1);
        assert_eq!(by_workspace[0]["name"], workspace.name);
        assert_eq!(by_workspace[0]["micros"], 14);
        assert_eq!(by_workspace[0]["calls"], 2);

        let by_day = summary["by_day"].as_array().unwrap();
        assert_eq!(by_day.len(), 30);
        let today = Utc::now().date_naive().format("%Y-%m-%d").to_string();
        let last = by_day.last().unwrap();
        assert_eq!(last["date"], today);
        assert_eq!(last["micros"], 14);
        assert_eq!(last["calls"], 2);
        assert!(
            by_day[..by_day.len() - 1]
                .iter()
                .all(|day| day["micros"] == 0)
        );

        let budget = &summary["budget"];
        assert_eq!(budget["daily_micros"], 10);
        assert_eq!(budget["monthly_micros"], 1_000_000);
        assert_eq!(budget["today_micros"], 14);
        assert_eq!(budget["month_micros"], 14);
        assert_eq!(budget["today_percent"], 140.0);
        assert_eq!(budget["month_percent"], 0.0014);
        assert_eq!(budget["alert"], true);

        // A remote viewer with receipt.read may read the summary and budget but
        // never sees other workspaces or the local-only mutation surface.
        let response = call(
            &state,
            &remote_cost_read_context(),
            methods::COST_BUDGET_GET,
            json!({"workspace_id": workspace.id}),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let read = response.result.unwrap();
        assert_eq!(read["budget"]["daily_micros"], 10);
        assert_eq!(read["status"]["alert"], true);
    }

    #[tokio::test]
    async fn cost_budget_set_validates_round_trips_and_audits() {
        let state = test_state().await;
        let workspace = state.store.get_or_create_default_workspace().await.unwrap();

        for (params, message) in [
            (json!({"daily_micros": 0}), "invalid_budget"),
            (json!({"monthly_micros": 0}), "invalid_budget"),
            (json!({"alert_at_percent": 0}), "invalid_alert_percent"),
            (json!({"alert_at_percent": 101}), "invalid_alert_percent"),
        ] {
            let response = call(
                &state,
                &AuthContext::local(),
                methods::COST_BUDGET_SET,
                params,
            )
            .await;
            let error = response.error.expect("invalid budget is rejected");
            assert_eq!(error.code, app_codes::BAD_PARAMS);
            assert_eq!(error.message, message);
        }
        // Validation failures must not change the stored settings.
        assert_eq!(
            state.store.get_settings(workspace.id).await.unwrap(),
            json!({})
        );

        let response = call(
            &state,
            &AuthContext::local(),
            methods::COST_BUDGET_SET,
            json!({
                "daily_micros": 2_000_000,
                "monthly_micros": 30_000_000,
                "alert_at_percent": 75,
            }),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let result = response.result.unwrap();
        assert_eq!(result["budget"]["daily_micros"], 2_000_000);
        assert_eq!(result["budget"]["monthly_micros"], 30_000_000);
        assert_eq!(result["budget"]["alert_at_percent"], 75);
        assert_eq!(result["status"]["today_percent"], 0.0);
        assert_eq!(result["status"]["alert"], false);

        let settings = state.store.get_settings(workspace.id).await.unwrap();
        assert_eq!(
            settings["budget"],
            json!({
                "daily_micros": 2_000_000,
                "monthly_micros": 30_000_000,
                "alert_at_percent": 75,
            })
        );
        assert!(
            !settings.to_string().contains("test-token"),
            "settings never contain the local token"
        );

        let response = call(
            &state,
            &AuthContext::local(),
            methods::COST_BUDGET_GET,
            json!({"workspace_id": workspace.id}),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let read = response.result.unwrap();
        assert_eq!(read["budget"], result["budget"]);

        let audit = state.store.list_audit(workspace.id, 20).await.unwrap();
        let entry = audit
            .iter()
            .find(|entry| entry.action == "cost_budget_updated")
            .expect("budget audit entry");
        assert_eq!(entry.detail["daily_micros"], 2_000_000);
        assert_eq!(entry.detail["alert_at_percent"], 75);
        assert_eq!(entry.actor, "local");

        // Omitted values clear the limits and fall back to the default alert.
        let response = call(
            &state,
            &AuthContext::local(),
            methods::COST_BUDGET_SET,
            json!({}),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let cleared = response.result.unwrap();
        assert!(cleared["budget"]["daily_micros"].is_null());
        assert!(cleared["budget"]["monthly_micros"].is_null());
        assert_eq!(cleared["budget"]["alert_at_percent"], 80);
        assert_eq!(cleared["status"]["today_percent"], Value::Null);
        assert_eq!(cleared["status"]["alert"], false);

        let remote = call(
            &state,
            &remote_task_context(),
            methods::COST_BUDGET_SET,
            json!({"daily_micros": 10}),
        )
        .await;
        let error = remote.error.expect("remote budget set is denied");
        assert_eq!(error.code, app_codes::POLICY_DENIED);
        assert_eq!(error.message, "local_only");
    }

    #[tokio::test]
    async fn cost_export_writes_csv_and_json_and_stays_local() {
        let (state, store, dir) = engine_state().await;
        let workspace = store.get_or_create_default_workspace().await.unwrap().id;
        seed_task(
            &store,
            workspace,
            TaskState::Done,
            "Export, \"quoted\" cost",
        )
        .await;
        seed_task(&store, workspace, TaskState::Done, "=formula task").await;
        let response = call(
            &state,
            &AuthContext::local(),
            methods::COST_BUDGET_SET,
            json!({"daily_micros": 100, "alert_at_percent": 90}),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);

        let csv_path = dir.path().join("cost.csv");
        let response = call(
            &state,
            &AuthContext::local(),
            methods::COST_EXPORT,
            json!({"path": csv_path, "format": "csv"}),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let result = response.result.unwrap();
        assert_eq!(result["format"], "csv");
        let content = std::fs::read_to_string(&csv_path).expect("csv export");
        assert_eq!(content.len() as u64, result["bytes"].as_u64().unwrap());
        assert!(result["generated_at"].as_str().is_some());
        assert!(content.starts_with("dimension,name,micros,calls\n"));
        assert!(content.contains("summary,total_micros,246,0\n"));
        assert!(content.contains("task,\"Export, \"\"quoted\"\" cost\",7,1\n"));
        assert!(content.contains("task,'=formula task,7,1\n"));
        assert!(content.contains("budget,daily_micros,100,0\n"));
        assert!(content.contains("budget,alert_at_percent,90,0\n"));
        assert!(!content.contains("test-token"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&csv_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let json_path = dir.path().join("cost.json");
        let response = call(
            &state,
            &AuthContext::local(),
            methods::COST_EXPORT,
            json!({"path": json_path, "format": "json"}),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let document: Value =
            serde_json::from_str(&std::fs::read_to_string(&json_path).unwrap()).unwrap();
        assert!(document["generated_at"].as_str().is_some());
        assert_eq!(document["tasks"], 2);
        assert_eq!(document["by_day"].as_array().unwrap().len(), 30);
        assert_eq!(document["budget"]["daily_micros"], 100);
        assert!(
            document["by_task"]
                .as_array()
                .unwrap()
                .iter()
                .any(|bucket| bucket["name"] == "Export, \"quoted\" cost")
        );
        assert!(!document.to_string().contains("test-token"));

        let audit = store.list_audit(workspace, 20).await.unwrap();
        let entry = audit
            .iter()
            .find(|entry| entry.action == "cost_exported")
            .expect("export audit entry");
        assert_eq!(entry.detail["bytes"], result["bytes"]);
        assert!(entry.detail["path"].as_str().is_some());

        let remote_path = dir.path().join("remote.csv");
        let response = call(
            &state,
            &remote_task_context(),
            methods::COST_EXPORT,
            json!({"path": remote_path}),
        )
        .await;
        let error = response.error.expect("remote export is denied");
        assert_eq!(error.code, app_codes::POLICY_DENIED);
        assert_eq!(error.message, "local_only");
        assert!(!remote_path.exists());

        for path in [
            String::new(),
            ".".to_owned(),
            "/definitely/not/a/real/parent/cost.csv".to_owned(),
        ] {
            let response = call(
                &state,
                &AuthContext::local(),
                methods::COST_EXPORT,
                json!({"path": path}),
            )
            .await;
            let error = response.error.expect("invalid path is rejected");
            assert_eq!(error.code, app_codes::BAD_PARAMS);
            assert_eq!(error.message, "invalid_path");
            assert!(!format!("{error:?}").contains("test-token"));
        }
    }

    #[tokio::test]
    async fn privacy_status_is_task_readable_and_reports_local_first_defaults() {
        let state = test_state().await;
        let response = call(
            &state,
            &remote_task_context(),
            methods::PRIVACY_STATUS,
            json!({}),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let status = response.result.unwrap();
        assert_eq!(status["local_first"], true);
        assert_eq!(status["telemetry"], "disabled");
        assert_eq!(status["telemetry_opt_in_required"], true);
        assert_eq!(status["diagnostics_redacted"], true);
        assert_eq!(status["diagnostics_confirmation"], true);
        assert!(status["data_retention_days"].as_u64().is_some());
        assert!(
            status["model_data_policy"]
                .as_str()
                .unwrap()
                .contains("no background file uploads")
        );
        let exports = status["export_targets"].as_array().unwrap();
        assert!(exports.iter().any(|item| item == "task.export"));
        assert!(exports.iter().any(|item| item == "sbotd --backup-to"));
        let deletes = status["delete_targets"].as_array().unwrap();
        assert!(deletes.iter().any(|item| item == "task.purge"));
        assert!(deletes.iter().any(|item| item == "audit.prune"));
    }

    #[tokio::test]
    async fn task_purge_requires_confirmation_is_local_only_and_audits() {
        let (state, store, _dir) = engine_state().await;
        let workspace = store.get_or_create_default_workspace().await.unwrap().id;
        let task_id = seed_task(&store, workspace, TaskState::Done, "Purge me").await;
        store
            .create_notification(Notification {
                id: NotificationId::new(),
                workspace_id: workspace,
                user_id: "alice".to_owned(),
                category: NotificationCategory::NeedsInput,
                priority: Priority::Normal,
                state: NotificationState::Queued,
                title: "Purge me".to_owned(),
                body: "body".to_owned(),
                why: "why".to_owned(),
                payload: json!({"task_id": task_id}),
                created_at: Utc::now(),
                read_at: None,
                snoozed_until: None,
                batch_id: None,
            })
            .await
            .unwrap();

        let response = call(
            &state,
            &AuthContext::local(),
            methods::TASK_PURGE,
            json!({"task_id": task_id}),
        )
        .await;
        let error = response.error.expect("confirmation is required");
        assert_eq!(error.code, app_codes::BAD_PARAMS);
        assert_eq!(error.message, "confirmation_required");
        assert!(store.get_task(task_id).await.unwrap().is_some());

        let response = call(
            &state,
            &remote_task_context(),
            methods::TASK_PURGE,
            json!({"task_id": task_id, "confirm": true}),
        )
        .await;
        let error = response.error.expect("remote purge is denied");
        assert_eq!(error.code, app_codes::POLICY_DENIED);
        assert_eq!(error.message, "local_only");

        let response = call(
            &state,
            &AuthContext::local(),
            methods::TASK_PURGE,
            json!({"task_id": task_id, "confirm": true}),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let report = response.result.unwrap();
        assert_eq!(report["task_id"], task_id.to_string());
        assert_eq!(report["runs"], 1);
        assert_eq!(report["receipts"], 1);
        assert_eq!(report["notifications"], 1);
        assert!(store.get_task(task_id).await.unwrap().is_none());

        let audit = store.list_audit(workspace, 10).await.unwrap();
        let purge = audit
            .iter()
            .find(|entry| entry.action == "task_purged")
            .expect("purge audit entry");
        assert_eq!(purge.target, task_id.to_string());
        assert!(purge.detail.get("runs").is_some());
        assert!(purge.detail.get("title").is_none());

        let running = seed_task(&store, workspace, TaskState::Running, "Still running").await;
        let response = call(
            &state,
            &AuthContext::local(),
            methods::TASK_PURGE,
            json!({"task_id": running, "confirm": true}),
        )
        .await;
        let error = response.error.expect("running tasks cannot be purged");
        assert_eq!(error.code, app_codes::CONFLICT);
        assert_eq!(error.message, "task_not_terminal");
        assert!(store.get_task(running).await.unwrap().is_some());

        let response = call(
            &state,
            &AuthContext::local(),
            methods::TASK_PURGE,
            json!({"task_id": TaskId::new(), "confirm": true}),
        )
        .await;
        assert_eq!(response.error.unwrap().code, app_codes::NOT_FOUND);
    }

    #[tokio::test]
    async fn workspace_export_writes_a_portable_manifest_without_secrets_and_audits() {
        let (state, store, dir) = engine_state().await;
        let workspace = store.get_or_create_default_workspace().await.unwrap();
        let task_id = seed_task(&store, workspace.id, TaskState::Done, "Export workspace").await;
        store
            .ensure_channel(Channel {
                id: sbot_domain::ChannelId::new(),
                workspace_id: workspace.id,
                kind: ChannelKind::Webhook,
                config: json!({"secret": "super-secret-value"}),
                enabled: true,
                read_position: Some("42".to_owned()),
                created_at: Utc::now(),
            })
            .await
            .unwrap();
        store
            .insert_memory(memory_fixture(workspace.id, MemoryState::Active, None))
            .await
            .unwrap();

        let path = dir.path().join("workspace-export.json");
        let response = call(
            &state,
            &remote_read_context(),
            methods::WORKSPACE_EXPORT,
            json!({"workspace_id": workspace.id, "path": path}),
        )
        .await;
        let error = response.error.expect("workspace export is local-only");
        assert_eq!(error.code, app_codes::POLICY_DENIED);
        assert_eq!(error.message, "local_only");

        let response = call(
            &state,
            &AuthContext::local(),
            methods::WORKSPACE_EXPORT,
            json!({"workspace_id": workspace.id, "path": path}),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let result = response.result.unwrap();
        assert_eq!(result["path"], path.to_string_lossy().as_ref());
        assert_eq!(result["counts"]["tasks"], 1);
        assert_eq!(result["counts"]["runs"], 1);
        assert_eq!(result["counts"]["receipts"], 1);
        assert_eq!(result["counts"]["channels"], 1);
        assert_eq!(result["counts"]["memories"], 1);
        assert!(result["bytes"].as_u64().unwrap() > 0);

        let content = std::fs::read_to_string(&path).expect("manifest");
        assert!(!content.contains("super-secret-value"));
        assert!(!content.contains("test-token"));
        let manifest: Value = serde_json::from_str(&content).unwrap();
        assert_eq!(manifest["format_version"], 1);
        assert_eq!(manifest["workspace"]["id"], workspace.id.to_string());
        assert_eq!(manifest["settings"], manifest["workspace"]["settings"]);
        assert_eq!(manifest["tasks"].as_array().unwrap().len(), 1);
        assert_eq!(manifest["tasks"][0]["id"], task_id.to_string());
        assert_eq!(manifest["runs"].as_array().unwrap().len(), 1);
        assert_eq!(manifest["channels"].as_array().unwrap().len(), 1);
        assert!(manifest["channels"][0].get("config").is_none());
        assert_eq!(manifest["channels"][0]["read_position"], "42");
        assert_eq!(manifest["memories"].as_array().unwrap().len(), 1);
        assert!(manifest.get("events").is_none());
        assert!(manifest.get("audit_log").is_none());
        assert!(
            manifest["migration_note"]
                .as_str()
                .unwrap()
                .contains("--backup-to")
        );

        let audit = store.list_audit(workspace.id, 20).await.unwrap();
        let exported = audit
            .iter()
            .find(|entry| entry.action == "workspace_exported")
            .expect("export audit entry");
        assert_eq!(exported.target, path.to_string_lossy());
        assert_eq!(exported.detail["bytes"], result["bytes"]);

        let missing_parent = dir.path().join("missing").join("workspace.json");
        let response = call(
            &state,
            &AuthContext::local(),
            methods::WORKSPACE_EXPORT,
            json!({"workspace_id": workspace.id, "path": missing_parent}),
        )
        .await;
        let error = response.error.expect("parent must exist");
        assert_eq!(error.code, app_codes::BAD_PARAMS);
        assert_eq!(error.message, "invalid_path");
    }

    #[tokio::test]
    async fn workspace_purge_requires_the_exact_name_is_local_only_and_audits_survivors() {
        let (state, store, _dir) = engine_state().await;
        let survivor = store.get_or_create_default_workspace().await.unwrap();
        let target = store
            .create_workspace(Workspace {
                id: WorkspaceId::new(),
                name: "Delete me".to_owned(),
                settings: json!({"model": "test"}),
                created_at: Utc::now(),
            })
            .await
            .unwrap();
        let done = seed_task(&store, target.id, TaskState::Done, "Done task").await;

        let running = seed_task(&store, target.id, TaskState::Running, "Running task").await;

        let response = call(
            &state,
            &AuthContext::local(),
            methods::WORKSPACE_PURGE,
            json!({"workspace_id": target.id, "confirm_name": "delete me"}),
        )
        .await;
        let error = response.error.expect("case-sensitive name match");
        assert_eq!(error.code, app_codes::BAD_PARAMS);
        assert_eq!(error.message, "confirmation_mismatch");

        let response = call(
            &state,
            &remote_task_context(),
            methods::WORKSPACE_PURGE,
            json!({"workspace_id": target.id, "confirm_name": target.name}),
        )
        .await;
        let error = response.error.expect("remote purge is denied");
        assert_eq!(error.code, app_codes::POLICY_DENIED);
        assert_eq!(error.message, "local_only");

        let response = call(
            &state,
            &AuthContext::local(),
            methods::WORKSPACE_PURGE,
            json!({"workspace_id": target.id, "confirm_name": target.name}),
        )
        .await;
        let error = response.error.expect("non-terminal tasks block the purge");
        assert_eq!(error.code, app_codes::CONFLICT);
        assert_eq!(error.message, "workspace_has_non_terminal_tasks");
        assert!(store.get_workspace(target.id).await.unwrap().is_some());

        store
            .update_task_state(running, TaskState::Done, Some("finished"))
            .await
            .unwrap();
        let response = call(
            &state,
            &AuthContext::local(),
            methods::WORKSPACE_PURGE,
            json!({"workspace_id": target.id, "confirm_name": target.name}),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let report = response.result.unwrap();
        assert_eq!(report["workspace_id"], target.id.to_string());
        assert_eq!(report["name"], "Delete me");
        assert_eq!(report["tasks"], 2);
        assert!(report["runs"].as_u64().unwrap() >= 2);
        assert!(report["new_default_workspace"].is_null());
        assert!(store.get_workspace(target.id).await.unwrap().is_none());
        assert!(store.get_task(done).await.unwrap().is_none());

        let audit = store.list_audit(survivor.id, 20).await.unwrap();
        let purged = audit
            .iter()
            .find(|entry| entry.action == "workspace_purged")
            .expect("purge audit entry survives in another workspace");
        assert_eq!(purged.target, target.id.to_string());
        assert_eq!(purged.detail["tasks"], 2);
        assert!(purged.detail.get("name").is_none());
        assert!(purged.detail.get("settings").is_none());
    }

    #[tokio::test]
    async fn workspace_purge_recreates_the_last_workspace() {
        let (state, store, _dir) = engine_state().await;
        let only = store.get_or_create_default_workspace().await.unwrap();
        seed_task(&store, only.id, TaskState::Done, "Only task").await;

        let response = call(
            &state,
            &AuthContext::local(),
            methods::WORKSPACE_PURGE,
            json!({"workspace_id": only.id, "confirm_name": only.name}),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let report = response.result.unwrap();
        let fresh = report["new_default_workspace"]
            .as_str()
            .expect("replacement workspace")
            .to_owned();
        assert_ne!(fresh, only.id.to_string());

        let workspaces = store.list_workspaces().await.unwrap();
        assert_eq!(workspaces.len(), 1);
        assert_eq!(workspaces[0].id.to_string(), fresh);
        assert_eq!(workspaces[0].name, "Default");
        assert!(store.get_workspace(only.id).await.unwrap().is_none());

        let audit = store.list_audit(workspaces[0].id, 20).await.unwrap();
        let purged = audit
            .iter()
            .find(|entry| entry.action == "workspace_purged")
            .expect("purge audit entry");
        assert_eq!(purged.target, only.id.to_string());
        let events = store.events_since(workspaces[0].id, 0, 10).await.unwrap();
        assert_eq!(events[0].kind, sbot_domain::EventKind::WorkspaceCreated);
    }

    #[tokio::test]
    async fn model_gateway_rpc_saves_hot_reloads_and_never_echoes_keys() {
        let (state, store, _dir) = engine_state().await;
        let save = json!({
            "provider": {
                "id": "local",
                "display_name": "Local",
                "protocol": "openai_chat",
                "base_url": "https://local.test/v1",
                "auth": "bearer",
                "enabled": true,
                "timeout_secs": 30,
                "session_header": "x-conversation-id",
                "user_agent": "agent/1.0",
                "models": [{
                    "id": "chat",
                    "display_name": "Chat",
                    "enabled": true,
                    "context_window": 32_000,
                    "max_output_tokens": 4_000,
                    "capabilities": {
                        "streaming": true,
                        "tool_calls": true,
                        "reasoning": true,
                        "json_mode": true
                    },
                    "reasoning": {
                        "levels": ["low", "high", "max"],
                        "default_level": "high",
                        "supports_toggle": true,
                        "source": "manual"
                    }
                }]
            },
            "api_key": "sk-rpc-secret"
        });

        let response = call(
            &state,
            &AuthContext::local(),
            methods::MODEL_PROVIDER_SAVE,
            save,
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let result = response.result.unwrap();
        let rendered = result.to_string();
        assert!(
            !rendered.contains("sk-rpc-secret"),
            "key leaked: {rendered}"
        );
        assert_eq!(result["providers"][0]["id"], "local");
        assert_eq!(result["providers"][0]["has_key"], true);
        assert_eq!(result["providers"][0]["key_source"], "local");
        assert_eq!(
            result["providers"][0]["session_header"],
            "x-conversation-id"
        );
        assert_eq!(result["providers"][0]["user_agent"], "agent/1.0");
        assert_eq!(
            result["providers"][0]["models"][0]["reasoning"]["levels"],
            json!(["low", "high", "max"])
        );
        assert_eq!(
            result["providers"][0]["models"][0]["reasoning"]["default_level"],
            "high"
        );
        assert_eq!(
            result["providers"][0]["models"][0]["reasoning"]["source"],
            "manual"
        );

        let response = call(
            &state,
            &AuthContext::local(),
            methods::MODEL_ROLE_SET,
            json!({"role": "worker", "model": "local/chat"}),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        assert_eq!(response.result.unwrap()["roles"]["worker"], "local/chat");

        let persisted = store
            .get_app_setting("model.gateway")
            .await
            .expect("read setting")
            .expect("setting");
        assert_eq!(persisted["credentials"]["local"], "sk-rpc-secret");
        assert_eq!(
            persisted["config"]["providers"][0]["session_header"],
            "x-conversation-id"
        );
        assert_eq!(
            persisted["config"]["providers"][0]["user_agent"],
            "agent/1.0"
        );
        assert_eq!(
            persisted["config"]["providers"][0]["models"][0]["reasoning"]["levels"],
            json!(["low", "high", "max"])
        );
        assert_eq!(
            persisted["config"]["providers"][0]["models"][0]["reasoning"]["source"],
            "manual"
        );
        assert!(
            persisted["config"]["providers"][0].get("api_key").is_none(),
            "the provider entry must stay key-free"
        );

        let response = call(
            &state,
            &AuthContext::local(),
            methods::MODEL_PROVIDER_DELETE,
            json!({"provider_id": "local"}),
        )
        .await;
        let error = response.error.expect("in-use provider needs force");
        assert_eq!(error.code, 40902, "{error:?}");

        let response = call(
            &state,
            &AuthContext::local(),
            methods::MODEL_PROVIDER_DELETE,
            json!({"provider_id": "local", "force": true}),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        assert!(
            response.result.unwrap()["providers"]
                .as_array()
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn model_gateway_mutations_are_local_only() {
        let (state, _store, _dir) = engine_state().await;
        let remote = AuthContext {
            principal_id: "remote-admin".to_owned(),
            local: false,
            sid: Some("sid_model".to_owned()),
            capabilities: vec!["settings.write".to_owned()],
            expires_at: None,
            role: crate::pairing::ClientRole::Controller,
            workspace_id: None,
            max_risk: None,
            pairing_key: None,
        };
        let response = call(
            &state,
            &remote,
            methods::MODEL_PROVIDER_SAVE,
            json!({
                "provider": {
                    "id": "local",
                    "protocol": "openai_chat",
                    "base_url": "https://local.test/v1",
                    "enabled": false,
                    "models": []
                }
            }),
        )
        .await;
        let error = response
            .error
            .expect("remote model mutation must be denied");
        assert_eq!(error.code, app_codes::POLICY_DENIED);
        assert_eq!(error.message, "local_only");
    }

    #[tokio::test]
    async fn audit_list_and_verify_are_readable_but_export_and_prune_are_local_only() {
        let (state, store, dir) = engine_state().await;
        let workspace = store.get_or_create_default_workspace().await.unwrap().id;
        let first = store
            .append_audit(
                workspace,
                "local",
                "settings.update",
                "workspace",
                json!({"api_key": "sk-live-secret", "note": "kept"}),
            )
            .await
            .unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        let second = store
            .append_audit(workspace, "system", "memory.delete", "memory", json!({}))
            .await
            .unwrap();

        let listed = call(
            &state,
            &remote_task_context(),
            methods::AUDIT_LIST,
            json!({"limit": 10}),
        )
        .await;
        assert!(listed.error.is_none(), "{:?}", listed.error);
        let listed = listed.result.unwrap();
        let entries = listed["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0]["id"], first.id);
        assert_eq!(entries[1]["id"], second.id);
        assert_eq!(entries[0]["detail"]["api_key"], "[redacted]");
        assert_eq!(entries[0]["detail"]["note"], "kept");
        assert_eq!(entries[0]["hash"].as_str().unwrap().len(), 64);

        let filtered = call(
            &state,
            &remote_task_context(),
            methods::AUDIT_LIST,
            json!({"action": "MEMORY", "limit": 10}),
        )
        .await;
        let filtered = filtered.result.unwrap();
        assert_eq!(filtered["entries"].as_array().unwrap().len(), 1);
        assert_eq!(filtered["entries"][0]["id"], second.id);

        let verified = call(
            &state,
            &remote_task_context(),
            methods::AUDIT_VERIFY,
            json!({}),
        )
        .await;
        assert!(verified.error.is_none(), "{:?}", verified.error);
        let verified = verified.result.unwrap();
        assert_eq!(verified["ok"], true);
        assert!(verified["anchor"].is_null());

        let export_path = dir.path().join("audit.jsonl");
        let denied = call(
            &state,
            &remote_task_context(),
            methods::AUDIT_EXPORT,
            json!({"path": export_path}),
        )
        .await;
        let error = denied.error.expect("remote export is denied");
        assert_eq!(error.code, app_codes::POLICY_DENIED);
        assert_eq!(error.message, "local_only");
        assert!(!export_path.exists());

        let denied = call(
            &state,
            &remote_task_context(),
            methods::AUDIT_PRUNE,
            json!({"before": second.ts}),
        )
        .await;
        let error = denied.error.expect("remote prune is denied");
        assert_eq!(error.code, app_codes::POLICY_DENIED);
        assert_eq!(error.message, "local_only");
        assert_eq!(store.list_audit(workspace, 10).await.unwrap().len(), 2);

        let exported = call(
            &state,
            &AuthContext::local(),
            methods::AUDIT_EXPORT,
            json!({"path": export_path}),
        )
        .await;
        assert!(exported.error.is_none(), "{:?}", exported.error);
        let exported = exported.result.unwrap();
        assert_eq!(exported["entries"], 2);
        assert!(exported["bytes"].as_u64().unwrap() > 0);
        let document = std::fs::read_to_string(&export_path).unwrap();
        assert_eq!(document.lines().count(), 2);
        assert!(document.contains("[redacted]"));
        assert!(!document.contains("sk-live-secret"));

        let bad = call(
            &state,
            &AuthContext::local(),
            methods::AUDIT_PRUNE,
            json!({"before": "not-a-timestamp"}),
        )
        .await;
        let error = bad.error.expect("invalid timestamp is rejected");
        assert_eq!(error.code, INVALID_PARAMS);
        assert_eq!(error.message, "invalid_params");

        let pruned = call(
            &state,
            &AuthContext::local(),
            methods::AUDIT_PRUNE,
            json!({"before": second.ts}),
        )
        .await;
        assert!(pruned.error.is_none(), "{:?}", pruned.error);
        let pruned = pruned.result.unwrap();
        assert_eq!(pruned["entries_pruned"], 1);
        assert_eq!(pruned["head_hash"], first.hash);
        assert_eq!(pruned["anchor"]["entries_pruned"], 1);
        assert_eq!(pruned["anchor"]["head_hash"], first.hash);

        let listed = call(
            &state,
            &remote_task_context(),
            methods::AUDIT_LIST,
            json!({}),
        )
        .await;
        let listed = listed.result.unwrap();
        let entries = listed["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0]["id"], second.id);
        assert_eq!(entries[0]["prev_hash"], first.hash);

        let verified = call(
            &state,
            &remote_task_context(),
            methods::AUDIT_VERIFY,
            json!({}),
        )
        .await;
        let verified = verified.result.unwrap();
        assert_eq!(verified["ok"], true);
        assert_eq!(verified["anchor"]["head_hash"], first.hash);
        assert_eq!(verified["anchor"]["entries_pruned"], 1);

        // Exports never contain the local token.
        assert!(!document.contains("test-token"));
    }

    #[tokio::test]
    async fn task_migrate_requires_task_write_and_returns_the_new_run() {
        let (state, store, _dir) = engine_state().await;
        let workspace = store.get_or_create_default_workspace().await.unwrap().id;
        let device = Device {
            id: sbot_domain::DeviceId::new(),
            workspace_id: workspace,
            name: "target".to_owned(),
            platform: "linux".to_owned(),
            public_key: String::new(),
            capabilities: vec!["shell".to_owned()],
            status: DeviceStatus::Online,
            last_seen_at: Some(Utc::now()),
            max_concurrent_tasks: 1,
            max_daily_tasks: 0,
        };
        store
            .register_device(device.clone())
            .await
            .expect("register device");
        let task_id = seed_task(&store, workspace, TaskState::Blocked, "Move me").await;

        let response = call(
            &state,
            &remote_task_context(),
            methods::TASK_MIGRATE,
            json!({"task_id": task_id, "device_id": device.id}),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let result = response.result.unwrap();
        assert_eq!(result["task"]["id"], task_id.to_string());
        assert_eq!(result["task"]["device_id"], device.id.to_string());
        assert_eq!(result["task"]["state"], "running");
        assert_eq!(result["run"]["task_id"], task_id.to_string());
        let runs = store.list_runs(task_id).await.expect("runs");
        assert_eq!(runs.len(), 2, "migration appends a run");
        assert_eq!(result["run"]["id"], runs[1].id.to_string());

        let denied = call(
            &state,
            &remote_read_context(),
            methods::TASK_MIGRATE,
            json!({"task_id": task_id, "device_id": device.id}),
        )
        .await;
        let error = denied.error.expect("task.write is required");
        assert_eq!(error.code, app_codes::POLICY_DENIED);

        let missing = call(
            &state,
            &remote_task_context(),
            methods::TASK_MIGRATE,
            json!({"task_id": task_id, "device_id": sbot_domain::DeviceId::new()}),
        )
        .await;
        let error = missing.error.expect("unknown target device");
        assert_eq!(error.code, app_codes::NOT_FOUND);
    }

    #[tokio::test]
    async fn task_retry_allows_remote_task_write_and_maps_invalid_states() {
        let (state, store, _dir) = engine_state().await;
        let workspace = store.get_or_create_default_workspace().await.unwrap().id;
        let cancelled = seed_task(&store, workspace, TaskState::Cancelled, "Old task").await;

        let response = call(
            &state,
            &remote_task_context(),
            methods::TASK_RETRY,
            json!({"task_id": cancelled}),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let result = response.result.unwrap();
        let new_id = result["task"]["id"].as_str().expect("new task id");
        assert_ne!(new_id, cancelled.to_string());
        assert_eq!(result["task"]["title"], "Retry: Old task");
        assert_eq!(result["task"]["mandate"]["goal"], "Seed goal");
        assert_eq!(result["run"]["task_id"], new_id);

        let done = seed_task(&store, workspace, TaskState::Done, "Already done").await;
        let response = call(
            &state,
            &AuthContext::local(),
            methods::TASK_RETRY,
            json!({"task_id": done}),
        )
        .await;
        let error = response.error.expect("done tasks cannot be retried");
        assert_eq!(error.code, app_codes::INVALID_TRANSITION);
        assert_eq!(error.message, "invalid_transition");
    }

    #[tokio::test]
    async fn task_stop_all_stops_only_the_target_workspace_and_requires_task_stop() {
        let (state, store, _dir) = engine_state().await;
        let workspace = store.get_or_create_default_workspace().await.unwrap().id;
        let running_a = seed_task(&store, workspace, TaskState::Running, "Running A").await;
        let running_b = seed_task(&store, workspace, TaskState::Running, "Running B").await;
        let done = seed_task(&store, workspace, TaskState::Done, "Already done").await;

        // `task.write` alone is not enough; stop-all mirrors `task.stop`.
        let response = call(
            &state,
            &remote_task_context(),
            methods::TASK_STOP_ALL,
            json!({}),
        )
        .await;
        let error = response.error.expect("task.write must not allow stop-all");
        assert_eq!(error.code, app_codes::POLICY_DENIED);

        let remote_stop = AuthContext {
            principal_id: "phone".to_owned(),
            local: false,
            sid: Some("sid_stop".to_owned()),
            capabilities: vec!["task.read".to_owned(), "task.stop".to_owned()],
            expires_at: None,
            role: crate::pairing::ClientRole::Controller,
            workspace_id: None,
            max_risk: None,
            pairing_key: None,
        };
        let response = call(&state, &remote_stop, methods::TASK_STOP_ALL, json!({})).await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let result = response.result.unwrap();
        let mut stopped: Vec<String> = result["stopped"]
            .as_array()
            .unwrap()
            .iter()
            .map(|value| value.as_str().unwrap().to_owned())
            .collect();
        stopped.sort();
        let mut expected = vec![running_a.to_string(), running_b.to_string()];
        expected.sort();
        assert_eq!(stopped, expected);
        assert!(result["failed"].as_array().unwrap().is_empty());

        let done_task = store.get_task(done).await.unwrap().unwrap();
        assert_eq!(done_task.state, TaskState::Done);
        for task_id in [running_a, running_b] {
            let task = store.get_task(task_id).await.unwrap().unwrap();
            assert_eq!(task.state, TaskState::Cancelled);
        }

        // Idempotent: no non-terminal tasks remain.
        let response = call(&state, &remote_stop, methods::TASK_STOP_ALL, json!({})).await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let result = response.result.unwrap();
        assert!(result["stopped"].as_array().unwrap().is_empty());
        assert!(result["failed"].as_array().unwrap().is_empty());
    }

    async fn seed_pending_approval(
        store: &sbot_store::Store,
        workspace: WorkspaceId,
        risk: RiskLevel,
        policy_rule_id: Option<&str>,
    ) -> ApprovalId {
        let created_at = Utc::now();
        let task = Task {
            id: TaskId::new(),
            workspace_id: workspace,
            thread_id: None,
            title: "Delegated approval".to_owned(),
            state: TaskState::WaitingApproval,
            mandate: Mandate::for_task("approve the action", "tester"),
            policy_version: 1,
            device_id: None,
            project_id: None,
            skill_id: None,
            bot_id: None,
            memory_mode: Default::default(),
            created_at,
            ended_at: None,
        };
        let task_id = task.id;
        let run = DomainRun {
            id: RunId::new(),
            task_id,
            state: RunState::WaitingApproval,
            model: None,
            started_at: created_at,
            ended_at: None,
            report: None,
        };
        let run_id = run.id;
        store
            .create_task_with_run(task, run)
            .await
            .expect("task with waiting run");
        let approval = Approval {
            id: ApprovalId::new(),
            workspace_id: workspace,
            task_id,
            run_id,
            action: ActionRequest {
                tool: "email.send".to_owned(),
                arguments: json!({"to": "team@example.com"}),
                summary: "send email".to_owned(),
                impact: "external email".to_owned(),
                preview: None,
                reversible: false,
                compensator: None,
                idempotency_key: ulid::Ulid::new().to_string(),
            },
            risk,
            policy_rule_id: policy_rule_id.map(str::to_owned),
            state: ApprovalState::Pending,
            requested_at: created_at,
            expires_at: created_at + chrono::Duration::minutes(30),
            decided_at: None,
            decided_by: None,
            delegation_id: None,
            decision: None,
            second_confirmed: false,
        };
        let approval_id = approval.id;
        store
            .create_approval(approval)
            .await
            .expect("pending approval");
        approval_id
    }

    #[tokio::test]
    async fn batch_approval_rejects_r3_and_keeps_it_pending() {
        let (state, store, _dir) = engine_state().await;
        let workspace = store.get_or_create_default_workspace().await.unwrap().id;
        let first = seed_pending_approval(&store, workspace, RiskLevel::R2, None).await;
        let second = seed_pending_approval(&store, workspace, RiskLevel::R2, None).await;
        let high = seed_pending_approval(&store, workspace, RiskLevel::R3, None).await;
        let local = AuthContext::local();

        let response = call(
            &state,
            &local,
            methods::APPROVAL_BATCH_RESPOND,
            json!({
                "approvals": [
                    {"approval_id": first, "decision": {"kind": "approve"}},
                    {"approval_id": high, "decision": {"kind": "approve"}},
                    {"approval_id": second, "decision": {"kind": "approve"}},
                ]
            }),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let result = response.result.unwrap();

        let mut approved: Vec<String> = result["results"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["approval"]["id"].as_str().unwrap().to_owned())
            .collect();
        approved.sort();
        let mut expected = vec![first.to_string(), second.to_string()];
        expected.sort();
        assert_eq!(approved, expected);

        let errors = result["errors"].as_array().unwrap();
        assert_eq!(errors.len(), 1);
        let error = errors[0].as_str().unwrap();
        assert!(error.starts_with(&high.to_string()), "{error}");
        assert!(
            error.ends_with("high_risk_requires_individual_approval"),
            "{error}"
        );

        // R3 stays pending: it needs the one-time second code individually.
        assert_eq!(
            store.get_approval(high).await.unwrap().unwrap().state,
            ApprovalState::Pending
        );
        assert_eq!(
            store.get_approval(first).await.unwrap().unwrap().state,
            ApprovalState::Approved
        );
        assert_eq!(
            store.get_approval(second).await.unwrap().unwrap().state,
            ApprovalState::Approved
        );
    }

    #[tokio::test]
    async fn member_and_delegation_crud_are_local_only() {
        let state = test_state().await;
        let local = AuthContext::local();
        let remote = remote_task_context();

        let invited = call(
            &state,
            &local,
            methods::MEMBER_INVITE,
            json!({"user_id": "alice", "role": "approver"}),
        )
        .await;
        assert!(invited.error.is_none(), "{:?}", invited.error);
        let invited = invited.result.unwrap();
        assert_eq!(invited["member"]["role"], "approver");
        assert_eq!(invited["member"]["status"], "active");

        let invalid_role = call(
            &state,
            &local,
            methods::MEMBER_INVITE,
            json!({"user_id": "bob", "role": "admin"}),
        )
        .await;
        assert_eq!(invalid_role.error.unwrap().code, INVALID_PARAMS);

        let members = call(&state, &local, methods::MEMBER_LIST, json!({})).await;
        let members = members.result.unwrap();
        assert_eq!(members["members"].as_array().unwrap().len(), 1);

        let created = call(
            &state,
            &local,
            methods::DELEGATION_CREATE,
            json!({"from_user": "owner", "to_user": "alice", "scope": "approval"}),
        )
        .await;
        assert!(created.error.is_none(), "{:?}", created.error);
        let created = created.result.unwrap();
        assert_eq!(created["delegation"]["state"], "active");
        let delegation_id = created["delegation"]["id"].as_str().unwrap().to_owned();

        let self_delegation = call(
            &state,
            &local,
            methods::DELEGATION_CREATE,
            json!({"from_user": "alice", "to_user": "alice", "scope": "approval"}),
        )
        .await;
        assert_eq!(self_delegation.error.unwrap().code, app_codes::BAD_PARAMS);

        let listed = call(&state, &local, methods::DELEGATION_LIST, json!({})).await;
        assert_eq!(
            listed.result.unwrap()["delegations"]
                .as_array()
                .unwrap()
                .len(),
            1
        );

        let revoked = call(
            &state,
            &local,
            methods::DELEGATION_REVOKE,
            json!({"delegation_id": delegation_id}),
        )
        .await;
        assert_eq!(revoked.result.unwrap()["delegation"]["state"], "revoked");

        let active = call(&state, &local, methods::DELEGATION_LIST, json!({})).await;
        assert!(
            active.result.unwrap()["delegations"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        let all = call(
            &state,
            &local,
            methods::DELEGATION_LIST,
            json!({"include_inactive": true}),
        )
        .await;
        assert_eq!(
            all.result.unwrap()["delegations"].as_array().unwrap().len(),
            1
        );

        let member_revoked = call(
            &state,
            &local,
            methods::MEMBER_REVOKE,
            json!({"user_id": "alice"}),
        )
        .await;
        assert_eq!(
            member_revoked.result.unwrap()["member"]["status"],
            "revoked"
        );

        // Remote clients may read members/delegations but never mutate them.
        for method in [methods::MEMBER_LIST, methods::DELEGATION_LIST] {
            let response = call(&state, &remote, method, json!({})).await;
            assert!(response.error.is_none(), "{method}: {:?}", response.error);
        }
        for (method, params) in [
            (
                methods::MEMBER_INVITE,
                json!({"user_id": "carol", "role": "member"}),
            ),
            (methods::MEMBER_REVOKE, json!({"user_id": "alice"})),
            (
                methods::DELEGATION_CREATE,
                json!({"from_user": "owner", "to_user": "alice", "scope": "approval"}),
            ),
            (
                methods::DELEGATION_REVOKE,
                json!({"delegation_id": delegation_id}),
            ),
        ] {
            let response = call(&state, &remote, method, params).await;
            let error = response.error.expect("remote mutation is denied");
            assert_eq!(error.code, app_codes::POLICY_DENIED, "{method}");
            assert_eq!(error.message, "local_only", "{method}");
        }
    }

    #[tokio::test]
    async fn delegated_approval_requires_a_matching_active_delegation() {
        let (state, store, _dir) = engine_state().await;
        let workspace = store.get_or_create_default_workspace().await.unwrap().id;
        let approval_id = seed_pending_approval(
            &store,
            workspace,
            RiskLevel::R2,
            Some("email-send-needs-approval"),
        )
        .await;
        let local = AuthContext::local();

        let create = |params: Value| async {
            let response = call(&state, &local, methods::DELEGATION_CREATE, params).await;
            assert!(response.error.is_none(), "{:?}", response.error);
            response.result.unwrap()["delegation"]["id"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let global_id = create(json!({
            "from_user": "owner",
            "to_user": "alice",
            "scope": "approval",
        }))
        .await;

        // Wrong delegate.
        let denied = call(
            &state,
            &local,
            methods::APPROVAL_RESPOND,
            json!({
                "approval_id": approval_id,
                "decision": {"kind": "approve"},
                "decided_by": "bob",
                "delegation_id": global_id,
            }),
        )
        .await;
        let error = denied.error.expect("wrong delegate is denied");
        assert_eq!(error.code, app_codes::POLICY_DENIED);
        assert_eq!(error.message, "delegation_denied");
        assert_eq!(
            store
                .get_approval(approval_id)
                .await
                .unwrap()
                .unwrap()
                .state,
            ApprovalState::Pending
        );

        // Wrong scope (rule delegation for another rule).
        let wrong_rule_id = create(json!({
            "from_user": "owner",
            "to_user": "alice",
            "scope": "rule",
            "scope_ref": "other-rule",
        }))
        .await;
        let denied = call(
            &state,
            &local,
            methods::APPROVAL_RESPOND,
            json!({
                "approval_id": approval_id,
                "decision": {"kind": "approve"},
                "delegation_id": wrong_rule_id,
            }),
        )
        .await;
        assert_eq!(denied.error.unwrap().code, app_codes::POLICY_DENIED);

        // Revoked delegation.
        let revocable_id = create(json!({
            "from_user": "owner",
            "to_user": "alice",
            "scope": "approval",
            "scope_ref": approval_id.to_string(),
        }))
        .await;
        let revoked = call(
            &state,
            &local,
            methods::DELEGATION_REVOKE,
            json!({"delegation_id": revocable_id}),
        )
        .await;
        assert!(revoked.error.is_none(), "{:?}", revoked.error);
        let denied = call(
            &state,
            &local,
            methods::APPROVAL_RESPOND,
            json!({
                "approval_id": approval_id,
                "decision": {"kind": "approve"},
                "delegation_id": revocable_id,
            }),
        )
        .await;
        assert_eq!(denied.error.unwrap().code, app_codes::POLICY_DENIED);

        // Expired delegation.
        let expiring_at = (Utc::now() + chrono::Duration::milliseconds(500)).to_rfc3339();
        let expiring_id = create(json!({
            "from_user": "owner",
            "to_user": "alice",
            "scope": "approval",
            "expires_at": expiring_at,
        }))
        .await;
        tokio::time::sleep(std::time::Duration::from_millis(700)).await;
        let denied = call(
            &state,
            &local,
            methods::APPROVAL_RESPOND,
            json!({
                "approval_id": approval_id,
                "decision": {"kind": "approve"},
                "delegation_id": expiring_id,
            }),
        )
        .await;
        assert_eq!(denied.error.unwrap().code, app_codes::POLICY_DENIED);
        assert_eq!(
            store
                .get_approval(approval_id)
                .await
                .unwrap()
                .unwrap()
                .state,
            ApprovalState::Pending
        );

        // Happy path: an approval-scoped delegation with the delegate inferred.
        let response = call(
            &state,
            &local,
            methods::APPROVAL_RESPOND,
            json!({
                "approval_id": approval_id,
                "decision": {"kind": "approve"},
                "delegation_id": revocable_id,
            }),
        )
        .await;
        // Revoked delegation is still rejected even for the happy path.
        assert_eq!(response.error.unwrap().code, app_codes::POLICY_DENIED);

        let exact_id = create(json!({
            "from_user": "owner",
            "to_user": "alice",
            "scope": "approval",
            "scope_ref": approval_id.to_string(),
        }))
        .await;
        let response = call(
            &state,
            &local,
            methods::APPROVAL_RESPOND,
            json!({
                "approval_id": approval_id,
                "decision": {"kind": "approve"},
                "delegation_id": exact_id,
            }),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let result = response.result.unwrap();
        assert_eq!(result["approval"]["state"], "approved");
        assert_eq!(result["approval"]["decided_by"], "alice");
        assert_eq!(result["approval"]["delegation_id"], exact_id);
        assert_eq!(result["task"]["state"], "running");
        let stored = store.get_approval(approval_id).await.unwrap().unwrap();
        assert_eq!(stored.delegation_id.as_deref(), Some(exact_id.as_str()));
        assert_eq!(stored.decided_by.as_deref(), Some("alice"));

        // A rule-scoped delegation authorizes approvals for that policy rule.
        let rule_approval = seed_pending_approval(
            &store,
            workspace,
            RiskLevel::R2,
            Some("email-send-needs-approval"),
        )
        .await;
        let rule_delegation = create(json!({
            "from_user": "owner",
            "to_user": "alice",
            "scope": "rule",
            "scope_ref": "email-send-needs-approval",
        }))
        .await;
        let response = call(
            &state,
            &local,
            methods::APPROVAL_RESPOND,
            json!({
                "approval_id": rule_approval,
                "decision": {"kind": "approve"},
                "delegation_id": rule_delegation,
            }),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        assert_eq!(response.result.unwrap()["approval"]["state"], "approved");

        // A global approval delegation authorizes any approval.
        let global_approval =
            seed_pending_approval(&store, workspace, RiskLevel::R2, Some("another-rule")).await;
        let response = call(
            &state,
            &local,
            methods::APPROVAL_RESPOND,
            json!({
                "approval_id": global_approval,
                "decision": {"kind": "approve"},
                "decided_by": "alice",
                "delegation_id": global_id,
            }),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let result = response.result.unwrap();
        assert_eq!(result["approval"]["state"], "approved");
        assert_eq!(result["approval"]["delegation_id"], global_id);

        // Channel delegations cannot authorize an approval in M1.
        let channel_approval = seed_pending_approval(
            &store,
            workspace,
            RiskLevel::R2,
            Some("email-send-needs-approval"),
        )
        .await;
        let channel_delegation = create(json!({
            "from_user": "owner",
            "to_user": "alice",
            "scope": "channel",
            "scope_ref": "ch_01J8Z9V6R6A0M2N4P6Q8S0T2V0",
        }))
        .await;
        let response = call(
            &state,
            &local,
            methods::APPROVAL_RESPOND,
            json!({
                "approval_id": channel_approval,
                "decision": {"kind": "approve"},
                "delegation_id": channel_delegation,
            }),
        )
        .await;
        assert_eq!(response.error.unwrap().code, app_codes::POLICY_DENIED);
        assert_eq!(
            store
                .get_approval(channel_approval)
                .await
                .unwrap()
                .unwrap()
                .state,
            ApprovalState::Pending
        );

        // Delegation never bypasses the R3 second confirmation requirement.
        let r3_id = seed_pending_approval(
            &store,
            workspace,
            RiskLevel::R3,
            Some("email-send-needs-approval"),
        )
        .await;
        let r3_delegation = create(json!({
            "from_user": "owner",
            "to_user": "alice",
            "scope": "approval",
            "scope_ref": r3_id.to_string(),
        }))
        .await;
        let response = call(
            &state,
            &local,
            methods::APPROVAL_RESPOND,
            json!({
                "approval_id": r3_id,
                "decision": {"kind": "approve"},
                "delegation_id": r3_delegation,
            }),
        )
        .await;
        let error = response.error.expect("R3 still needs a second code");
        assert_eq!(error.code, app_codes::BAD_PARAMS);
        assert_eq!(
            store.get_approval(r3_id).await.unwrap().unwrap().state,
            ApprovalState::Pending
        );
    }

    struct NoopExecutorDirectory;

    #[async_trait]
    impl sbot_executor::ExecutorDirectory for NoopExecutorDirectory {
        async fn authenticate(
            &self,
            _hello: &sbot_protocol::executor::ExecutorHello,
            _fingerprint: Option<&str>,
        ) -> Result<(), String> {
            Err("no executors in this test".to_owned())
        }

        async fn enroll(
            &self,
            _request: &sbot_protocol::executor::ExecutorEnroll,
            _fingerprint: &str,
        ) -> Result<(), String> {
            Ok(())
        }

        async fn heartbeat(&self, _device_id: sbot_domain::DeviceId, _capabilities: &[String]) {}

        async fn offline(&self, _device_id: sbot_domain::DeviceId) {}
    }

    async fn state_with_executors() -> (Arc<ServerState>, TempDir) {
        let dir = TempDir::new().expect("pki dir");
        let store = Arc::new(sbot_store::Store::open_in_memory().unwrap());
        store.get_or_create_default_workspace().await.unwrap();
        let authority = Arc::new(
            sbot_executor::ExecutorAuthority::load_or_create(dir.path()).expect("authority"),
        );
        let hub = Arc::new(
            sbot_executor::ExecutorHub::new(Arc::new(NoopExecutorDirectory))
                .with_authority(authority),
        );
        let mut config =
            crate::server::ServerConfig::new("127.0.0.1:8787".parse().unwrap(), "test-token");
        config.executors = Some(hub);
        let state = Arc::new(ServerState::from_config(
            store,
            Arc::new(NoopEngine),
            &config,
        ));
        (state, dir)
    }

    async fn test_state_with_model(model: Option<&str>) -> Arc<ServerState> {
        let store = Arc::new(sbot_store::Store::open_in_memory().unwrap());
        store.get_or_create_default_workspace().await.unwrap();
        let mut config =
            crate::server::ServerConfig::new("127.0.0.1:8787".parse().unwrap(), "test-token");
        config.model_name = model.map(str::to_owned);
        Arc::new(ServerState::from_config(
            store,
            Arc::new(NoopEngine),
            &config,
        ))
    }

    fn onboarding_status(response: Response) -> OnboardingStatus {
        assert!(response.error.is_none(), "{:?}", response.error);
        let result: OnboardingStatusResult =
            serde_json::from_value(response.result.expect("result")).expect("onboarding result");
        result.status
    }

    fn step<'a>(status: &'a OnboardingStatus, id: &str) -> &'a OnboardingStep {
        status
            .steps
            .iter()
            .find(|step| step.id == id)
            .unwrap_or_else(|| panic!("missing step {id}"))
    }

    #[tokio::test]
    async fn onboarding_status_reports_actionable_degraded_paths() {
        let state = test_state().await;
        let local = AuthContext::local();
        let status =
            onboarding_status(call(&state, &local, methods::ONBOARDING_STATUS, json!({})).await);

        assert!(!status.completed);
        assert!(status.started_at.is_none());
        assert!(status.completed_at.is_none());
        assert!(status.elapsed_secs.is_none());

        let workspace = step(&status, "workspace");
        assert_eq!(workspace.status, "done");
        assert!(!workspace.degraded);
        assert!(workspace.detail.contains("Default"));
        assert!(workspace.action.is_empty());

        let model = step(&status, "model");
        assert_eq!(model.status, "pending");
        assert!(model.degraded);
        assert!(model.action.contains("SBOT_MODEL"));
        assert!(model.action.contains("--mock"));

        let channel = step(&status, "channel");
        assert_eq!(channel.status, "optional");
        assert!(channel.degraded);
        assert!(!channel.action.is_empty());

        let remote = step(&status, "remote");
        assert_eq!(remote.status, "optional");
        assert!(remote.degraded);
        assert!(remote.detail.contains("No public endpoint/domain"));
        assert!(!remote.action.is_empty());

        let complete = step(&status, "complete");
        assert_eq!(complete.status, "optional");
        assert!(complete.degraded);
        assert!(complete.action.contains("Finish setup"));
    }

    #[tokio::test]
    async fn onboarding_start_and_complete_are_idempotent_and_measured() {
        // Without a configured model the completion gate is actionable.
        let pending = test_state().await;
        let local = AuthContext::local();
        let error = call(&pending, &local, methods::ONBOARDING_COMPLETE, json!({}))
            .await
            .error
            .expect("model is required to complete");
        assert_eq!(error.code, app_codes::BAD_PARAMS);
        assert_eq!(error.message, "model_not_configured");
        assert!(
            error
                .data
                .and_then(|data| data["action"].as_str().map(str::to_owned))
                .is_some_and(|action| action.contains("--mock"))
        );

        // The offline mock model satisfies the required model step.
        let state = test_state_with_model(Some("mock/echo")).await;
        let started =
            onboarding_status(call(&state, &local, methods::ONBOARDING_START, json!({})).await);
        assert!(!started.completed);
        assert!(started.started_at.is_some());
        assert!(started.elapsed_secs.is_some());
        assert_eq!(step(&started, "model").status, "done");
        assert!(step(&started, "model").degraded);
        assert_eq!(step(&started, "model").detail, "Offline mock model");

        // Starting again is idempotent and keeps the original timestamp.
        let restarted =
            onboarding_status(call(&state, &local, methods::ONBOARDING_START, json!({})).await);
        assert_eq!(restarted.started_at, started.started_at);

        let completed =
            onboarding_status(call(&state, &local, methods::ONBOARDING_COMPLETE, json!({})).await);
        assert!(completed.completed);
        assert!(completed.completed_at.is_some());
        assert!(completed.elapsed_secs.is_some());
        assert_eq!(step(&completed, "complete").status, "done");

        // Re-completing keeps the first completion timestamp.
        let recompleted =
            onboarding_status(call(&state, &local, methods::ONBOARDING_COMPLETE, json!({})).await);
        assert!(recompleted.completed);
        assert_eq!(recompleted.completed_at, completed.completed_at);
    }

    #[tokio::test]
    async fn skills_extract_review_activate_archive_and_scope() {
        let (state, store, _dir) = engine_state().await;
        let workspace = state
            .store
            .get_or_create_default_workspace()
            .await
            .expect("workspace")
            .id;
        let task_id = seed_task(&store, workspace, TaskState::Done, "Publish release notes").await;
        let run = store
            .list_runs(task_id)
            .await
            .expect("runs")
            .into_iter()
            .last()
            .expect("run");
        for (call_id, tool, arguments) in [
            (
                "call_shell",
                "shell.exec",
                json!({"command": "cargo test", "api_key": "sk-secret-token"}),
            ),
            (
                "call_write",
                "fs.write",
                json!({"path": "notes.md", "content": "release notes"}),
            ),
        ] {
            store
                .append_event(
                    workspace,
                    sbot_domain::EventKind::ToolCallStarted,
                    call_id,
                    json!({
                        "task_id": task_id,
                        "run_id": run.id,
                        "call_id": call_id,
                        "tool": tool,
                        "arguments": arguments,
                    }),
                )
                .await
                .expect("tool event");
        }

        let local = AuthContext::local();
        let response = call(
            &state,
            &local,
            methods::SKILLS_EXTRACT,
            json!({"task_id": task_id}),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let result = response.result.expect("result");
        let skill = result["skill"].clone();
        let skill_id = skill["id"].as_str().expect("skill id").to_owned();
        let skill_key = skill["skill_key"].as_str().expect("skill key").to_owned();
        assert_eq!(skill["state"], "draft");
        assert_eq!(skill["version"], 1);
        assert_eq!(skill["steps"][0]["approved"], Value::Null);
        assert!(
            !skill["steps"][0]["arguments"]
                .to_string()
                .contains("sk-secret-token"),
            "extracted arguments must be redacted"
        );

        // Extraction is idempotent through the RPC surface too.
        let again = call(
            &state,
            &local,
            methods::SKILLS_EXTRACT,
            json!({"task_id": task_id}),
        )
        .await;
        assert!(again.error.is_none(), "{:?}", again.error);
        assert_eq!(again.result.unwrap()["skill"]["id"], skill_id.as_str());

        // A read-only viewer may list and get, but not extract or mutate.
        let viewer = AuthContext {
            capabilities: vec!["task.read".to_owned()],
            ..remote_read_context()
        };
        let response = call(&state, &viewer, methods::SKILLS_LIST, json!({})).await;
        assert!(response.error.is_none(), "{:?}", response.error);
        assert_eq!(
            response.result.unwrap()["skills"][0]["id"],
            skill_id.as_str()
        );
        let response = call(
            &state,
            &viewer,
            methods::SKILLS_GET,
            json!({"skill_id": skill_id}),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);

        let denied = call(
            &state,
            &viewer,
            methods::SKILLS_EXTRACT,
            json!({"task_id": task_id}),
        )
        .await;
        let error = denied.error.expect("viewer extraction denied");
        assert_eq!(error.code, app_codes::POLICY_DENIED);
        assert_eq!(error.message, "capability_denied");

        // A remote controller still fails the local-only gate.
        let remote_controller = remote_task_context();
        let denied = call(
            &state,
            &remote_controller,
            methods::SKILLS_EXTRACT,
            json!({"task_id": task_id}),
        )
        .await;
        let error = denied.error.expect("remote extraction denied");
        assert_eq!(error.code, app_codes::POLICY_DENIED);
        assert_eq!(error.message, "local_only");

        // Drafts are editable; active versions are not.
        let response = call(
            &state,
            &local,
            methods::SKILLS_UPDATE,
            json!({
                "skill_id": skill_id,
                "name": "Reviewed release",
                "description": "Reviewed release steps",
            }),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        assert_eq!(
            response.result.unwrap()["skill"]["name"],
            "Reviewed release"
        );

        let response = call(
            &state,
            &local,
            methods::SKILLS_ACTIVATE,
            json!({"skill_id": skill_id}),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        assert_eq!(response.result.unwrap()["skill"]["state"], "active");

        let response = call(
            &state,
            &local,
            methods::SKILLS_UPDATE,
            json!({"skill_id": skill_id, "name": "Too late"}),
        )
        .await;
        let error = response.error.expect("active edit rejected");
        assert_eq!(error.code, app_codes::BAD_PARAMS);

        // Revising an active version always goes through a new draft.
        let response = call(
            &state,
            &local,
            methods::SKILLS_NEW_VERSION,
            json!({"skill_id": skill_id}),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let version = response.result.expect("version result");
        let version_two = version["skill"]["id"]
            .as_str()
            .expect("version id")
            .to_owned();
        assert_eq!(version["skill"]["version"], 2);
        assert_eq!(version["skill"]["state"], "draft");
        assert_eq!(version["skill"]["skill_key"], skill_key.as_str());
        assert_ne!(version_two, skill_id);

        // The fork is local-only and controller-only.
        let denied = call(
            &state,
            &remote_controller,
            methods::SKILLS_NEW_VERSION,
            json!({"skill_id": skill_id}),
        )
        .await;
        let error = denied.error.expect("remote new-version denied");
        assert_eq!(error.code, app_codes::POLICY_DENIED);
        assert_eq!(error.message, "local_only");
        let denied = call(
            &state,
            &viewer,
            methods::SKILLS_NEW_VERSION,
            json!({"skill_id": skill_id}),
        )
        .await;
        let error = denied.error.expect("viewer new-version denied");
        assert_eq!(error.code, app_codes::POLICY_DENIED);
        assert_eq!(error.message, "capability_denied");

        let response = call(
            &state,
            &local,
            methods::SKILLS_UPDATE,
            json!({"skill_id": version_two, "name": "Release v2"}),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let response = call(
            &state,
            &local,
            methods::SKILLS_ACTIVATE,
            json!({"skill_id": version_two}),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        assert_eq!(response.result.unwrap()["skill"]["state"], "active");

        let v1 = store
            .get_skill(skill_id.parse().expect("skill id"))
            .await
            .expect("v1 lookup")
            .expect("v1 exists");
        assert_eq!(v1.state, sbot_domain::SkillState::Archived);
        let skills = store
            .list_skills(workspace, None, 10)
            .await
            .expect("skills");
        assert_eq!(skills.len(), 2);
        assert!(
            skills
                .iter()
                .any(|skill| skill.state == sbot_domain::SkillState::Archived)
        );
        assert!(
            skills
                .iter()
                .any(|skill| skill.state == sbot_domain::SkillState::Active)
        );

        let response = call(
            &state,
            &local,
            methods::SKILLS_ARCHIVE,
            json!({"skill_id": version_two}),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        assert_eq!(response.result.unwrap()["skill"]["state"], "archived");

        // Audit records lifecycle actions without step arguments.
        let audit = store.list_audit(workspace, 100).await.expect("audit");
        for action in [
            "skill_extracted",
            "skill_updated",
            "skill_activated",
            "skill_version_created",
            "skill_archived",
        ] {
            assert!(
                audit.iter().any(|entry| entry.action == action),
                "missing audit action {action}"
            );
        }
        let extracted = audit
            .iter()
            .find(|entry| entry.action == "skill_extracted")
            .expect("extracted audit");
        assert_eq!(extracted.detail["name"], "Publish release notes");
        assert_eq!(extracted.detail["tools"][0], "shell.exec");
        assert!(
            !extracted.detail.to_string().contains("cargo test"),
            "audit detail must not embed step arguments"
        );
    }

    #[tokio::test]
    async fn skills_reuse_creates_guided_task_scopes_and_audits() {
        let (state, store, _dir) = engine_state().await;
        let workspace = state
            .store
            .get_or_create_default_workspace()
            .await
            .expect("workspace")
            .id;
        let task_id = seed_task(&store, workspace, TaskState::Done, "Publish release notes").await;
        let run = store
            .list_runs(task_id)
            .await
            .expect("runs")
            .into_iter()
            .last()
            .expect("run");
        for (call_id, tool, arguments) in [
            (
                "call_shell",
                "shell.exec",
                json!({"command": "cargo test", "api_key": "sk-secret-token"}),
            ),
            (
                "call_write",
                "fs.write",
                json!({"path": "notes.md", "content": "release notes"}),
            ),
        ] {
            store
                .append_event(
                    workspace,
                    sbot_domain::EventKind::ToolCallStarted,
                    call_id,
                    json!({
                        "task_id": task_id,
                        "run_id": run.id,
                        "call_id": call_id,
                        "tool": tool,
                        "arguments": arguments,
                    }),
                )
                .await
                .expect("tool event");
        }

        let local = AuthContext::local();
        let extracted = call(
            &state,
            &local,
            methods::SKILLS_EXTRACT,
            json!({"task_id": task_id}),
        )
        .await;
        assert!(extracted.error.is_none(), "{:?}", extracted.error);
        let skill_id = extracted.result.unwrap()["skill"]["id"]
            .as_str()
            .expect("skill id")
            .to_owned();
        let activated = call(
            &state,
            &local,
            methods::SKILLS_ACTIVATE,
            json!({"skill_id": skill_id}),
        )
        .await;
        assert!(activated.error.is_none(), "{:?}", activated.error);

        // Empty input is rejected before any task is created.
        let empty = call(
            &state,
            &local,
            methods::SKILLS_REUSE,
            json!({"skill_id": skill_id, "input": "   "}),
        )
        .await;
        let error = empty.error.expect("empty input denied");
        assert_eq!(error.code, app_codes::BAD_PARAMS);
        assert_eq!(error.message, "input_required");

        // A read-only viewer cannot reuse even with task.read.
        let viewer = AuthContext {
            capabilities: vec!["task.read".to_owned()],
            ..remote_read_context()
        };
        let denied = call(
            &state,
            &viewer,
            methods::SKILLS_REUSE,
            json!({"skill_id": skill_id, "input": "ship it"}),
        )
        .await;
        let error = denied.error.expect("viewer reuse denied");
        assert_eq!(error.code, app_codes::POLICY_DENIED);
        assert_eq!(error.message, "capability_denied");

        // A remote controller may create guided work (reuse is not local-only).
        let remote_controller = remote_task_context();
        let remote = call(
            &state,
            &remote_controller,
            methods::SKILLS_REUSE,
            json!({"skill_id": skill_id, "input": "run from the phone"}),
        )
        .await;
        assert!(remote.error.is_none(), "{:?}", remote.error);

        let reused = call(
            &state,
            &local,
            methods::SKILLS_REUSE,
            json!({"skill_id": skill_id, "input": "  ship the release  "}),
        )
        .await;
        assert!(reused.error.is_none(), "{:?}", reused.error);
        let result = reused.result.expect("reuse result");
        assert_eq!(result["task"]["skill_id"], skill_id.as_str());
        assert_eq!(result["task"]["title"], "Skill: Publish release notes");
        assert_eq!(result["run"]["task_id"], result["task"]["id"]);
        let guided_task_id = result["task"]["id"].as_str().expect("task id").to_owned();
        let goal = result["task"]["mandate"]["goal"]
            .as_str()
            .expect("task goal");
        assert!(
            goal.contains(r#"Use the reviewed skill "Publish release notes" (v1) as a guide."#),
            "goal missing skill header: {goal}"
        );
        assert!(goal.contains("1. shell.exec — tool shell.exec"), "{goal}");
        assert!(goal.contains("2. fs.write — tool fs.write"), "{goal}");
        assert!(goal.contains("Task: ship the release"), "{goal}");
        assert!(
            goal.contains(
                "Follow policy and approvals; if a step is unavailable or fails, adapt or report \
                 the failure so the task can be retried."
            ),
            "goal missing failure fallback: {goal}"
        );
        assert!(
            !goal.contains("cargo test") && !goal.contains("sk-secret-token"),
            "goal must not embed step arguments: {goal}"
        );

        let tasks = store
            .list_tasks_by_skill(skill_id.parse().expect("skill id"), 10)
            .await
            .expect("tasks by skill");
        assert!(
            tasks
                .iter()
                .any(|task| task.id.to_string() == guided_task_id),
            "task lineage index must find the guided task"
        );

        let audit = store.list_audit(workspace, 100).await.expect("audit");
        let reused_audit = audit
            .iter()
            .find(|entry| {
                entry.action == "skill_reused"
                    && entry.detail["task_id"].as_str() == Some(guided_task_id.as_str())
            })
            .expect("skill_reused audit");
        assert_eq!(reused_audit.detail["skill_id"], skill_id.as_str());
        assert_eq!(reused_audit.detail["version"], 1);
        assert!(
            reused_audit.detail["task_id"]
                .as_str()
                .is_some_and(|id| id == guided_task_id.as_str()),
            "audit must name the guided task"
        );
        assert!(
            !reused_audit.detail.to_string().contains("ship the release"),
            "audit detail must not embed the task input"
        );

        // Archiving the active version rejects further reuse.
        let archived = call(
            &state,
            &local,
            methods::SKILLS_ARCHIVE,
            json!({"skill_id": skill_id}),
        )
        .await;
        assert!(archived.error.is_none(), "{:?}", archived.error);
        let archived_reuse = call(
            &state,
            &local,
            methods::SKILLS_REUSE,
            json!({"skill_id": skill_id, "input": "ship it again"}),
        )
        .await;
        let error = archived_reuse.error.expect("archived reuse denied");
        assert_eq!(error.code, app_codes::BAD_PARAMS);
        assert_eq!(error.message, "invalid_params");

        // A token bound to another workspace never reaches the skill.
        let other = store
            .create_workspace(Workspace {
                id: WorkspaceId::new(),
                name: "Other workspace".to_owned(),
                settings: json!({}),
                created_at: Utc::now(),
            })
            .await
            .expect("other workspace");
        let scoped = AuthContext {
            workspace_id: Some(other.id),
            ..remote_task_context()
        };
        let denied = call(
            &state,
            &scoped,
            methods::SKILLS_REUSE,
            json!({"skill_id": skill_id, "input": "cross workspace"}),
        )
        .await;
        let error = denied.error.expect("cross-workspace reuse denied");
        assert_eq!(error.code, app_codes::POLICY_DENIED);
        assert_eq!(error.message, "workspace_scope_denied");
    }
    #[tokio::test]
    async fn device_enroll_ticket_returns_the_ca_and_is_audited() {
        let (state, _dir) = state_with_executors().await;
        let workspace = state.store.get_or_create_default_workspace().await.unwrap();
        let response = call(
            &state,
            &AuthContext::local(),
            methods::DEVICE_ENROLL_TICKET,
            json!({ "workspace_id": workspace.id, "ttl_secs": 120 }),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let result: DeviceEnrollTicketResult =
            serde_json::from_value(response.result.expect("result")).expect("ticket result");
        assert!(!result.token.is_empty());
        assert_eq!(result.workspace_id, workspace.id);
        assert!(result.ca_pem.contains("BEGIN CERTIFICATE"));
        assert!(!result.ca_fingerprint.is_empty());
        assert_eq!(
            result.ca_fingerprint,
            state
                .executors
                .as_ref()
                .expect("executors")
                .ca_fingerprint()
                .expect("ca fingerprint")
        );
        let audit = state
            .store
            .list_audit(workspace.id, 20)
            .await
            .expect("audit");
        let entry = audit
            .iter()
            .find(|entry| entry.action == "device_enroll_ticket_issued")
            .expect("audit entry");
        // The one-time token must never be persisted in the audit chain.
        assert!(!entry.detail.to_string().contains(&result.token));

        // Without a listener, the RPC reports a configuration conflict.
        let plain = test_state().await;
        let response = call(
            &plain,
            &AuthContext::local(),
            methods::DEVICE_ENROLL_TICKET,
            json!({ "workspace_id": workspace.id }),
        )
        .await;
        assert_eq!(response.error.expect("error").code, app_codes::CONFLICT);
    }
    #[tokio::test]
    async fn watchdog_rules_are_proposed_then_applied() {
        let (state, _store, _dir) = engine_state().await;
        let response = call(
            &state,
            &AuthContext::local(),
            methods::WATCHDOG_RULES_PROPOSE,
            json!({
                "no_progress_secs": 30,
                "restart_secs": 300,
                "terminate_secs": 600
            }),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let proposal: WatchdogRulesProposalResult =
            serde_json::from_value(response.result.expect("result")).expect("proposal");
        assert_eq!(proposal.proposed["no_progress_secs"], 30);
        assert_eq!(proposal.proposed["terminate_secs"], 600);
        // Proposing leaves the live rule set untouched.
        assert_ne!(proposal.current["no_progress_secs"], 30);

        let denied = call(
            &state,
            &remote_read_context(),
            methods::WATCHDOG_RULES_APPLY,
            json!({ "proposal_id": proposal.proposal_id }),
        )
        .await;
        assert!(
            denied.error.is_some(),
            "remote callers must not apply rules"
        );

        let response = call(
            &state,
            &AuthContext::local(),
            methods::WATCHDOG_RULES_APPLY,
            json!({ "proposal_id": proposal.proposal_id }),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let applied: WatchdogRulesApplyResult =
            serde_json::from_value(response.result.expect("result")).expect("applied");
        assert_eq!(applied.config["no_progress_secs"], 30);
        assert_eq!(applied.config["terminate_secs"], 600);

        let replay = call(
            &state,
            &AuthContext::local(),
            methods::WATCHDOG_RULES_APPLY,
            json!({ "proposal_id": proposal.proposal_id }),
        )
        .await;
        assert!(replay.error.is_some(), "proposals are single use");

        let status = state.engine.watchdog_status().await.expect("status");
        assert_eq!(status.config.no_progress_secs, 30);
    }

    #[tokio::test]
    async fn watchdog_tick_records_the_external_lease() {
        let (state, _store, _dir) = engine_state().await;
        let response = call(
            &state,
            &AuthContext::local(),
            methods::WATCHDOG_TICK,
            json!({ "pid": 4242, "hostname": "watchdogd", "version": "1.2.3" }),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let result: WatchdogStatusResult =
            serde_json::from_value(response.result.expect("result")).expect("tick result");
        assert!(result.last_tick_at.is_some());
        let external = result.external.expect("external lease");
        assert_eq!(external["pid"], 4242);
        assert_eq!(external["hostname"], "watchdogd");

        // Driving the control loop is local-only.
        let response = call(
            &state,
            &remote_read_context(),
            methods::WATCHDOG_TICK,
            json!({ "pid": 1, "hostname": "phone", "version": "1" }),
        )
        .await;
        assert!(response.error.is_some(), "remote callers must not tick");
    }
}
