//! JSON-RPC method dispatch for the SBOT control plane.
//!
//! The dispatcher is transport agnostic: both `POST /rpc` and WebSocket request
//! frames call [`dispatch`]. Capability and local-only policy is enforced here
//! before the store or engine is touched.

use std::io::Write as _;
use std::net::{IpAddr, SocketAddr};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use chrono::{NaiveTime, Utc};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use url::Url;

use sbot_domain::{
    ApprovalDecision, ApprovalId, ContextPack, ContextPackId, ContextPackState, ContextSource,
    ContextSourceKind, Device, DeviceStatus, DomainError, Memory, MemoryId, MemoryKind,
    MemoryScope, MemorySource, MemoryState, MemoryTier, RiskLevel, Sensitivity, TaskId, Workspace,
    WorkspaceId,
};
use sbot_engine::{
    AttentionGate, BotView, CreateBotRequest, CreateTaskRequest, EngineError, TaskDetail,
    UpdateBotRequest, group_inbox,
};
use sbot_memory::archive::{
    ArchiveError, ExportOptions, ImportMode, ImportOptions, MemoryArchiveService,
};
use sbot_memory::{MemoryError, MemoryService, MemorySettings, StoreMemoryRepository};
use sbot_protocol::params::*;
use sbot_protocol::{
    INVALID_PARAMS, INVALID_REQUEST, JSONRPC_VERSION, METHOD_NOT_FOUND, Request, Response,
    RpcError, app_codes, methods,
};
use sbot_store::StoreError;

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
    if let Some(id) = id_param::<sbot_domain::ThreadId>(map, "thread_id")
        && let Some(thread) = state.store.get_thread(id).await.map_err(store_error)?
    {
        ensure_workspace_scope(bound, thread.workspace_id)?;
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
        | methods::NOTIFICATION_LIST
        | methods::NOTIFICATION_ACK
        | methods::NOTIFICATION_SNOOZE
        | methods::INBOX_SUMMARY
        | methods::AUDIT_LIST
        | methods::AUDIT_VERIFY
        | methods::POLICY_PREVIEW
        | methods::CONTEXT_PACK_LIST
        | methods::CONTEXT_PACK_GET
        | methods::SYNC_SUBSCRIBE
        | methods::SYNC_SINCE
        | methods::SYNC_STATUS
        | methods::HEALTH_STATUS
        | methods::HEALTH_TEST
        | methods::BOT_LIST
        | methods::BOT_GET
        | methods::BOT_BINDINGS_LIST
        | methods::BOT_THREADS => Some("task.read"),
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
        | methods::TASK_RETRY => Some("task.write"),
        methods::TASK_STOP | methods::TASK_STOP_ALL => Some("task.stop"),
        methods::APPROVAL_RESPOND => Some("approval.respond"),
        methods::RECEIPT_GET => Some("receipt.read"),
        methods::RECEIPT_UNDO => Some("receipt.undo"),
        methods::DEVICE_LIST | methods::DEVICE_EXECUTORS => Some("device.read"),
        methods::DEVICE_QUOTAS_SET | methods::DEVICE_ENROLL_TICKET => Some("device.write"),
        methods::MODEL_PROVIDER_SAVE
        | methods::MODEL_PROVIDER_DELETE
        | methods::MODEL_PROVIDER_SET_ENABLED
        | methods::MODEL_PROVIDER_REORDER
        | methods::MODEL_PROVIDER_TEST
        | methods::MODEL_CATALOG_FETCH
        | methods::MODEL_ROLE_SET => Some("settings.write"),
        methods::MEMORY_LIST
        | methods::MEMORY_SEARCH
        | methods::MEMORY_TIMELINE
        | methods::MEMORY_ENTITY
        | methods::MEMORY_VERSIONS
        | methods::MEMORY_CONFLICTS
        | methods::MEMORY_EPISODES => Some("memory.read"),
        methods::SETTINGS_GET | methods::MODEL_GATEWAY_GET => Some("settings.read"),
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
            | methods::APPROVAL_RESPOND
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
            | methods::SETTINGS_UPDATE
            | methods::MODEL_PROVIDER_SAVE
            | methods::MODEL_PROVIDER_DELETE
            | methods::MODEL_PROVIDER_SET_ENABLED
            | methods::MODEL_PROVIDER_REORDER
            | methods::MODEL_PROVIDER_TEST
            | methods::MODEL_CATALOG_FETCH
            | methods::MODEL_ROLE_SET
            | methods::PAIRING_CREATE
            | methods::PAIRING_CLAIM
            | methods::PAIRING_REVOKE
            | methods::DEVICE_REGISTER
            | methods::DEVICE_HEARTBEAT
            | methods::DEVICE_REVOKE
            | methods::DEVICE_ENROLL_TICKET
            | methods::DEVICE_QUOTAS_SET
            | methods::TASK_EXPORT
            | methods::TASK_PURGE
            | methods::WORKSPACE_EXPORT
            | methods::WORKSPACE_PURGE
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
            | methods::DEVICE_REVOKE
            | methods::DEVICE_ENROLL_TICKET
            | methods::MEMORY_CREATE
            | methods::MEMORY_UPDATE
            | methods::MEMORY_DELETE
            | methods::MEMORY_PROMOTE
            | methods::MEMORY_ROLLBACK
            | methods::MEMORY_REVIEW
            | methods::MEMORY_EXPORT
            | methods::MEMORY_IMPORT
            | methods::MEMORY_BACKFILL
            | methods::CONTEXT_PACK_CREATE
            | methods::CONTEXT_PACK_UPDATE
            | methods::CONTEXT_PACK_DELETE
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
            } = params;
            enforce_approval_risk(state, context, approval_id, &decision).await?;
            let outcome = state
                .engine
                .respond_approval(approval_id, decision, decided_by, second_code)
                .await
                .map_err(engine_error)?;
            encode(ApprovalRespondResult {
                approval: outcome.approval,
                task: outcome.task,
            })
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
        methods::MEMORY_TIMELINE => {
            let params: MemoryTimelineParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let entity = resolve_memory_entity(
                state,
                workspace_id,
                params.entity_id,
                params.entity.as_deref(),
            )
            .await?;
            // An explicit entity that cannot be resolved must not silently
            // fall back to the whole workspace timeline.
            let entity_requested = params.entity_id.is_some()
                || params
                    .entity
                    .as_deref()
                    .is_some_and(|value| !value.trim().is_empty());
            if entity.is_none() && entity_requested {
                return Err(RpcError::new(app_codes::NOT_FOUND, "entity_not_found"));
            }
            let events = state
                .store
                .list_memory_events(
                    workspace_id,
                    entity.as_ref().map(|entity| entity.id),
                    params.kind,
                    params.from,
                    params.to,
                    params.limit.min(200),
                )
                .await
                .map_err(store_error)?;
            encode(MemoryTimelineResult { events, entity })
        }
        methods::MEMORY_ENTITY => {
            let params: MemoryEntityParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let entity = resolve_memory_entity(state, workspace_id, None, Some(&params.query))
                .await?
                .ok_or_else(|| RpcError::new(app_codes::NOT_FOUND, "not_found"))?;
            let aliases = state
                .store
                .list_entity_aliases(entity.id)
                .await
                .map_err(store_error)?;
            encode(MemoryEntityResult { entity, aliases })
        }
        methods::MEMORY_BACKFILL => {
            let params: MemoryBackfillParams = parse_params(request)?;
            let workspace_id = resolve_workspace(state, params.workspace_id).await?;
            let report = state
                .store
                .backfill_memory_events(workspace_id, params.limit)
                .await
                .map_err(store_error)?;
            encode(MemoryBackfillResult {
                triggers_scanned: report.triggers_scanned,
                drafts_scanned: report.drafts_scanned,
                events_inserted: report.events_inserted,
                entities_created: report.entities_created,
                skipped: report.skipped,
            })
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

fn encode<T: serde::Serialize>(value: T) -> Result<Value, RpcError> {
    serde_json::to_value(value).map_err(|_| RpcError::new(app_codes::INTERNAL, "internal_error"))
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

fn memory_service(state: &ServerState) -> MemoryService<StoreMemoryRepository> {
    MemoryService::new(
        Arc::new(StoreMemoryRepository::new(state.store.clone())),
        MemorySettings::default(),
    )
}

/// Resolve an entity by explicit id, alias or exact name inside one workspace.
///
/// An id that belongs to another workspace is treated as not found so callers
/// cannot probe existence across tenants.
async fn resolve_memory_entity(
    state: &ServerState,
    workspace_id: WorkspaceId,
    entity_id: Option<sbot_domain::EntityId>,
    query: Option<&str>,
) -> Result<Option<sbot_domain::Entity>, RpcError> {
    if let Some(entity_id) = entity_id {
        let entity = state
            .store
            .get_entity(entity_id)
            .await
            .map_err(store_error)?;
        return Ok(entity.filter(|entity| entity.workspace_id == workspace_id));
    }
    let Some(query) = query.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    state
        .store
        .resolve_entity(workspace_id, query)
        .await
        .map_err(store_error)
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
        Channel, ChannelKind, EventEnvelope, Mandate, Notification, NotificationCategory,
        NotificationId, NotificationState, Priority, Receipt, ReceiptAction, ReceiptId,
        Run as DomainRun, RunId, Task, TaskReport, TaskState, UndoState, Workspace,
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
    async fn memory_timeline_resolves_alias_and_returns_events() {
        let state = test_state().await;
        let workspace = state.store.get_or_create_default_workspace().await.unwrap();
        let entity = sbot_domain::Entity {
            id: sbot_domain::EntityId::new(),
            workspace_id: workspace.id,
            kind: sbot_domain::EntityKind::Person,
            name: "Alice".to_owned(),
            canonical_ref: None,
            created_at: sbot_domain::now(),
            updated_at: sbot_domain::now(),
        };
        state.store.insert_entity(entity.clone()).await.unwrap();
        state
            .store
            .add_entity_alias(sbot_domain::EntityAlias {
                workspace_id: workspace.id,
                entity_id: entity.id,
                kind: sbot_domain::EntityAliasKind::Email,
                value: "alice@example.com".to_owned(),
                created_at: sbot_domain::now(),
            })
            .await
            .unwrap();
        let (event, _) = state
            .store
            .insert_memory_event(sbot_domain::MemoryEvent {
                id: sbot_domain::MemoryEventId::new(),
                workspace_id: workspace.id,
                kind: sbot_domain::MemoryEventKind::EmailSent,
                occurred_at: sbot_domain::now(),
                observed_at: sbot_domain::now(),
                direction: Some(sbot_domain::MemoryEventDirection::Outbound),
                channel: Some("email".to_owned()),
                thread_ref: None,
                summary: "Sent the contract".to_owned(),
                excerpt: Some("Sent the contract".to_owned()),
                detail_ref: "email_draft:emd_test".to_owned(),
                sensitivity: sbot_domain::Sensitivity::Internal,
                dedupe_key: "email_draft:emd_test".to_owned(),
                created_at: sbot_domain::now(),
            })
            .await
            .unwrap();
        state
            .store
            .link_memory_event_entity(event.id, entity.id, "to")
            .await
            .unwrap();

        let local = AuthContext::local();
        let timeline = call(
            &state,
            &local,
            methods::MEMORY_TIMELINE,
            json!({"entity": "alice@example.com", "limit": 10}),
        )
        .await;
        assert!(timeline.error.is_none(), "{:?}", timeline.error);
        let timeline = timeline.result.unwrap();
        assert_eq!(timeline["events"].as_array().unwrap().len(), 1);
        assert_eq!(timeline["entity"]["name"], "Alice");

        let resolved = call(
            &state,
            &local,
            methods::MEMORY_ENTITY,
            json!({"query": "alice@example.com"}),
        )
        .await;
        assert!(resolved.error.is_none(), "{:?}", resolved.error);
        assert_eq!(
            resolved.result.unwrap()["aliases"]
                .as_array()
                .unwrap()
                .len(),
            1
        );

        let missing = call(
            &state,
            &local,
            methods::MEMORY_TIMELINE,
            json!({"entity": "nobody@example.com"}),
        )
        .await;
        assert!(missing.error.is_some());

        let remote = remote_read_context();
        let forbidden = call(&state, &remote, methods::MEMORY_BACKFILL, json!({})).await;
        assert!(forbidden.error.is_some());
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
}
