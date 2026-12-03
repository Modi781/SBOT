//! Inbound channel webhook ingress.
//!
//! Two public endpoints accept provider callbacks without a control-plane
//! token: `/webhook/feishu` for Feishu v2 event subscriptions and
//! `/webhook/generic` for HMAC-SHA256 signed webhooks. Both endpoints are
//! opt-in: the configuration is read from the environment at startup and may
//! be overridden through [`crate::ServerState::set_webhook_config`].
//!
//! Request bodies, tokens and secrets are never logged. Response bodies only
//! carry stable error codes and short machine-readable messages.

use std::fmt;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};

use axum::Json;
use axum::body::to_bytes;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Map, Value, json};
use subtle::ConstantTimeEq;

use sbot_channels::{
    CardAction, CardActionKind, ChannelError, FeishuAdapter, FeishuConfig, SourceEvent,
    WebhookAdapter, WebhookConfig, card_action_response, parse_card_action,
};
use sbot_domain::{ApprovalDecision, ApprovalId, ChannelKind};
use sbot_engine::{EngineError, InboundEvent};
use sbot_protocol::rpc::app_codes;

use crate::server::{ServerState, request_ip};

/// Environment variable holding the Feishu event-subscription token.
pub const ENV_FEISHU_VERIFICATION_TOKEN: &str = "SBOT_FEISHU_VERIFICATION_TOKEN";
/// Environment variable holding the Feishu encrypt key (recorded only).
pub const ENV_FEISHU_ENCRYPT_KEY: &str = "SBOT_FEISHU_ENCRYPT_KEY";
/// Environment variable holding the generic webhook HMAC secret.
pub const ENV_WEBHOOK_HMAC_SECRET: &str = "SBOT_WEBHOOK_HMAC_SECRET";

/// Default inbound body cap (256 KiB).
pub const DEFAULT_MAX_BODY_BYTES: usize = 256 * 1024;
/// Per-source-IP request budget for the public webhook endpoints.
pub const WEBHOOK_RATE_LIMIT_PER_MINUTE: usize = 60;

/// Stable code for a request timestamp outside the replay window.
const CODE_STALE_REQUEST: i64 = 40302;
/// Stable code for a replayed webhook nonce.
const CODE_REPLAY_DETECTED: i64 = 42902;

/// Ingress-only webhook configuration.
///
/// Secrets are redacted by `Debug`. `enabled` is derived from the presence of
/// at least one ingress credential (Feishu verification token or generic HMAC
/// secret) unless a caller overrides it explicitly.
#[derive(Clone, PartialEq, Eq)]
pub struct WebhookIngressConfig {
    pub feishu_verification_token: Option<String>,
    /// Recorded for completeness. Encrypted callbacks are rejected as
    /// unsupported instead of being decrypted.
    pub feishu_encrypt_key: Option<String>,
    pub generic_hmac_secret: Option<String>,
    pub max_body_bytes: usize,
    pub enabled: bool,
}

impl WebhookIngressConfig {
    /// Read ingress configuration from the process environment.
    pub fn from_env() -> Self {
        let feishu_verification_token = env_value(ENV_FEISHU_VERIFICATION_TOKEN);
        let feishu_encrypt_key = env_value(ENV_FEISHU_ENCRYPT_KEY);
        let generic_hmac_secret = env_value(ENV_WEBHOOK_HMAC_SECRET);
        let enabled = feishu_verification_token.is_some() || generic_hmac_secret.is_some();
        Self {
            feishu_verification_token,
            feishu_encrypt_key,
            generic_hmac_secret,
            max_body_bytes: DEFAULT_MAX_BODY_BYTES,
            enabled,
        }
    }
}

impl Default for WebhookIngressConfig {
    fn default() -> Self {
        Self::from_env()
    }
}

impl fmt::Debug for WebhookIngressConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebhookIngressConfig")
            .field(
                "feishu_verification_token",
                &self
                    .feishu_verification_token
                    .as_ref()
                    .map(|_| "<redacted>"),
            )
            .field(
                "feishu_encrypt_key",
                &self.feishu_encrypt_key.as_ref().map(|_| "<redacted>"),
            )
            .field(
                "generic_hmac_secret",
                &self.generic_hmac_secret.as_ref().map(|_| "<redacted>"),
            )
            .field("max_body_bytes", &self.max_body_bytes)
            .field("enabled", &self.enabled)
            .finish()
    }
}

fn env_value(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

/// Cached adapter instances.
///
/// The generic webhook adapter owns the replay-nonce window, so it must
/// outlive a single HTTP request. Feishu normalization is stateless but its
/// HTTP client is expensive to rebuild on every callback.
#[derive(Default)]
pub(crate) struct WebhookAdapterCache {
    feishu: Mutex<Option<(String, Arc<FeishuAdapter>)>>,
    generic: Mutex<Option<(String, Arc<WebhookAdapter>)>>,
}

impl WebhookAdapterCache {
    pub(crate) fn feishu(&self, token: &str) -> Result<Arc<FeishuAdapter>, ChannelError> {
        let mut cache = self
            .feishu
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match cache.as_ref() {
            Some((cached, adapter)) if cached == token => return Ok(Arc::clone(adapter)),
            _ => {}
        }
        // Ingress never sends messages; the app credentials are placeholders
        // only required to construct the adapter.
        let config =
            FeishuConfig::new("sbot-feishu-ingress", "ingress-only").with_verification_token(token);
        let adapter = Arc::new(FeishuAdapter::new(config)?);
        *cache = Some((token.to_owned(), Arc::clone(&adapter)));
        Ok(adapter)
    }

    pub(crate) fn generic(&self, secret: &str) -> Result<Arc<WebhookAdapter>, ChannelError> {
        let mut cache = self
            .generic
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match cache.as_ref() {
            Some((cached, adapter)) if cached == secret => return Ok(Arc::clone(adapter)),
            _ => {}
        }
        let adapter = Arc::new(WebhookAdapter::new(WebhookConfig::new(secret))?);
        *cache = Some((secret.to_owned(), Arc::clone(&adapter)));
        Ok(adapter)
    }
}

/// `POST /webhook/feishu`.
pub(crate) async fn feishu_webhook(
    State(state): State<Arc<ServerState>>,
    request: Request,
) -> Response {
    if let Err(response) = check_rate(&state, &request) {
        return response;
    }

    let config = state.webhook_config();
    let Some(token) = config
        .feishu_verification_token
        .as_deref()
        .map(str::trim)
        .filter(|token| !token.is_empty())
    else {
        return disabled("feishu_webhook_disabled");
    };
    if !config.enabled {
        return disabled("feishu_webhook_disabled");
    }

    let (_, body) = match read_body(request, config.max_body_bytes).await {
        Ok(parts) => parts,
        Err(response) => return response,
    };
    let payload: Value = match serde_json::from_slice(&body) {
        Ok(payload) => payload,
        Err(_) => return bad_request("invalid_json"),
    };

    if payload.get("encrypt").is_some() {
        // The encrypt key is optional for plaintext callbacks. We deliberately
        // do not implement decryption; report it instead of mis-parsing.
        return bad_request("encrypted_callbacks_unsupported");
    }

    if payload.get("type").and_then(Value::as_str) == Some("url_verification") {
        let supplied = payload
            .get("token")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if !constant_time_eq(supplied, token) {
            return forbidden("invalid_token");
        }
        let Some(challenge) = payload.get("challenge").and_then(Value::as_str) else {
            return bad_request("missing_challenge");
        };
        return json_response(StatusCode::OK, json!({ "challenge": challenge }));
    }

    if is_feishu_card_action(&payload) {
        return handle_feishu_card_action(&state, &payload, token).await;
    }

    let adapter = match state.webhook_adapters.feishu(token) {
        Ok(adapter) => adapter,
        Err(_) => return internal_error("ingress_configuration_error"),
    };
    match adapter.normalize_event(&payload) {
        Ok(Some(event)) => submit_feishu(&state, event).await,
        // Bot, self-authored, non-text and otherwise uninteresting events are
        // acknowledged so Feishu does not retry them.
        Ok(None) => acknowledged(),
        Err(ChannelError::Ignored(_)) | Err(ChannelError::Unsupported(_)) => acknowledged(),
        Err(ChannelError::Authentication(_)) => forbidden("invalid_token"),
        Err(ChannelError::Parse(_)) | Err(ChannelError::Validation(_)) => {
            bad_request("invalid_event")
        }
        Err(_) => internal_error("ingress_configuration_error"),
    }
}

/// `POST /webhook/generic`.
pub(crate) async fn generic_webhook(
    State(state): State<Arc<ServerState>>,
    request: Request,
) -> Response {
    if let Err(response) = check_rate(&state, &request) {
        return response;
    }

    let config = state.webhook_config();
    let Some(secret) = config
        .generic_hmac_secret
        .as_deref()
        .map(str::trim)
        .filter(|secret| !secret.is_empty())
    else {
        return disabled("generic_webhook_disabled");
    };
    if !config.enabled {
        return disabled("generic_webhook_disabled");
    }

    let (headers, body) = match read_body(request, config.max_body_bytes).await {
        Ok(parts) => parts,
        Err(response) => return response,
    };

    let adapter = match state.webhook_adapters.generic(secret) {
        Ok(adapter) => adapter,
        Err(_) => return internal_error("ingress_configuration_error"),
    };
    let event = match adapter.verify_and_normalize(&headers, &body) {
        Ok(event) => event,
        Err(ChannelError::Signature(_)) | Err(ChannelError::Authentication(_)) => {
            return unauthorized("invalid_signature");
        }
        Err(ChannelError::Stale(_)) => {
            return json_response(
                StatusCode::FORBIDDEN,
                json!({ "code": CODE_STALE_REQUEST, "msg": "stale_request" }),
            );
        }
        Err(ChannelError::Replay(_)) => {
            return json_response(
                StatusCode::TOO_MANY_REQUESTS,
                json!({ "code": CODE_REPLAY_DETECTED, "msg": "replay_detected" }),
            );
        }
        Err(ChannelError::Parse(_)) | Err(ChannelError::Validation(_)) => {
            return bad_request("invalid_event");
        }
        Err(_) => return bad_request("invalid_event"),
    };

    let SourceEvent {
        external_id,
        thread_external_id,
        actor,
        text,
        metadata,
        ..
    } = event;
    let mut metadata = match metadata {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    metadata.insert("source".to_owned(), json!("webhook"));
    let inbound = InboundEvent {
        workspace_id: None,
        channel: ChannelKind::Webhook,
        external_id,
        thread_external_id,
        actor,
        text,
        metadata: Value::Object(metadata),
        trust: None,
    };

    match state.engine.submit_inbound(inbound).await {
        Ok(outcome) => json_response(
            StatusCode::OK,
            json!({ "ok": true, "ignored": !outcome.accepted }),
        ),
        Err(error) => {
            tracing::warn!(code = error.code(), "generic webhook inbound submit failed");
            internal_error("engine_unavailable")
        }
    }
}

/// Detect Feishu interactive-card callbacks.
///
/// Feishu v2 delivers `header.event_type = "card.action.trigger"`; older and
/// flattened fixtures put the `action` object at the top level or under
/// `event`. Message events never carry an `action` object.
fn is_feishu_card_action(payload: &Value) -> bool {
    let event_type = payload
        .pointer("/header/event_type")
        .or_else(|| payload.get("event_type"))
        .or_else(|| payload.get("type"))
        .and_then(Value::as_str);
    matches!(event_type, Some("card.action.trigger" | "card_action"))
        || payload.get("action").is_some_and(Value::is_object)
        || payload
            .pointer("/event/action")
            .is_some_and(Value::is_object)
}

/// Extract the verification token from a card callback envelope.
fn feishu_callback_token(payload: &Value) -> Option<&str> {
    payload
        .pointer("/header/token")
        .or_else(|| payload.pointer("/event/token"))
        .or_else(|| payload.get("token"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|token| !token.is_empty())
}

/// Handle a `card.action.trigger` callback for an approval card.
///
/// The verification token is checked before the payload is parsed; malformed
/// callbacks are rejected with 4xx. Business rejections (unknown approval, R3
/// without a local second code, already decided) return HTTP 200 with a toast
/// and an updated card. The callback never supplies or forwards a second code.
async fn handle_feishu_card_action(
    state: &ServerState,
    payload: &Value,
    configured_token: &str,
) -> Response {
    let supplied = feishu_callback_token(payload).unwrap_or_default();
    if !constant_time_eq(supplied, configured_token) {
        return forbidden("invalid_token");
    }

    let action = match parse_card_action(payload) {
        Ok(action) => action,
        Err(_) => return bad_request("invalid_card_action"),
    };
    let Ok(approval_id) = action.approval_id.parse::<ApprovalId>() else {
        return bad_request("invalid_card_action");
    };

    let approval = match state.store.get_approval(approval_id).await {
        Ok(Some(approval)) => approval,
        Ok(None) => {
            return card_business_response(card_failure_response(
                &action,
                "Unknown approval.",
                "error",
            ));
        }
        Err(_) => return internal_error("approval_unavailable"),
    };
    if approval.state.is_terminal() {
        return card_business_response(card_failure_response(
            &action,
            "This approval was already decided.",
            "warning",
        ));
    }
    if approval.risk.requires_second_confirmation() {
        return card_business_response(card_failure_response(
            &action,
            "This R3 approval requires local confirmation with a one-time code.",
            "warning",
        ));
    }

    let decision = match action.action {
        CardActionKind::Approve => ApprovalDecision::Approve,
        CardActionKind::Reject => ApprovalDecision::Reject {
            reason: Some("rejected via Feishu approval card".to_owned()),
        },
    };
    let decided_by = action
        .operator
        .clone()
        .or_else(|| Some("feishu".to_owned()));
    match state
        .engine
        .respond_approval(approval_id, decision, decided_by, None)
        .await
    {
        Ok(_) => json_response(StatusCode::OK, card_action_response(&action)),
        Err(EngineError::InvalidState(_)) => card_business_response(card_failure_response(
            &action,
            "This approval was already decided.",
            "warning",
        )),
        Err(EngineError::Validation(_)) => card_business_response(card_failure_response(
            &action,
            "This approval needs local confirmation before it can be decided.",
            "warning",
        )),
        Err(error) => {
            tracing::warn!(code = error.code(), "feishu card approval response failed");
            internal_error("engine_unavailable")
        }
    }
}

/// Card callback response for a handled business rejection.
fn card_business_response(body: Value) -> Response {
    json_response(StatusCode::OK, body)
}

/// Build a card callback response that explains why no decision was recorded.
fn card_failure_response(action: &CardAction, reason: &str, toast_type: &str) -> Value {
    let title = match action.action {
        CardActionKind::Approve => "Approval not approved",
        CardActionKind::Reject => "Approval not rejected",
    };
    let mut lines = vec![format!("**Approval ID:** {}", action.approval_id)];
    if let Some(task_id) = action.task_id.as_deref() {
        lines.push(format!("**Task:** {task_id}"));
    }
    lines.push(String::new());
    lines.push(reason.to_owned());
    json!({
        "toast": {
            "type": toast_type,
            "content": reason,
        },
        "card": {
            "type": "raw",
            "data": {
                "config": { "wide_screen_mode": true, "update_multi": true },
                "header": {
                    "template": "red",
                    "title": { "tag": "plain_text", "content": title },
                },
                "elements": [
                    {
                        "tag": "div",
                        "text": { "tag": "lark_md", "content": lines.join("\n") },
                    },
                    {
                        "tag": "note",
                        "elements": [
                            {
                                "tag": "plain_text",
                                "content": "No decision was recorded.",
                            },
                        ],
                    },
                ],
            },
        },
    })
}

async fn submit_feishu(state: &ServerState, event: SourceEvent) -> Response {
    let event_type = event
        .metadata
        .get("event_type")
        .and_then(Value::as_str)
        .unwrap_or("im.message.receive_v1")
        .to_owned();
    let message_id = event.external_id.clone();
    let inbound = InboundEvent {
        workspace_id: None,
        channel: ChannelKind::Feishu,
        external_id: event.external_id,
        thread_external_id: event.thread_external_id,
        actor: event.actor,
        text: event.text,
        metadata: json!({
            "source": "feishu",
            "event_type": event_type,
            "message_id": message_id,
        }),
        trust: None,
    };

    match state.engine.submit_inbound(inbound).await {
        Ok(outcome) if outcome.accepted => json_response(StatusCode::OK, json!({ "code": 0 })),
        Ok(_) => ignored(),
        Err(error) => {
            tracing::warn!(code = error.code(), "feishu webhook inbound submit failed");
            internal_error("engine_unavailable")
        }
    }
}

fn check_rate(state: &ServerState, request: &Request) -> Result<(), Response> {
    let key = webhook_rate_key(request_ip(request));
    if state.webhook_rate_limiter.check(&key) {
        Ok(())
    } else {
        Err(json_response(
            StatusCode::TOO_MANY_REQUESTS,
            json!({
                "code": app_codes::RATE_LIMITED,
                "msg": "rate_limited",
            }),
        ))
    }
}

fn webhook_rate_key(ip: Option<IpAddr>) -> String {
    match ip {
        Some(ip) => format!("ip:{ip}"),
        None => "ip:unknown".to_owned(),
    }
}

async fn read_body(
    request: Request,
    max_body_bytes: usize,
) -> Result<(HeaderMap, Vec<u8>), Response> {
    let headers = request.headers().clone();
    if !is_json_content_type(&headers) {
        return Err(json_response(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            json!({ "code": app_codes::BAD_PARAMS, "msg": "unsupported_media_type" }),
        ));
    }
    let limit = max_body_bytes.max(1);
    match to_bytes(request.into_body(), limit).await {
        Ok(body) => Ok((headers, body.to_vec())),
        Err(_) => Err(json_response(
            StatusCode::PAYLOAD_TOO_LARGE,
            json!({ "code": app_codes::BAD_PARAMS, "msg": "request_too_large" }),
        )),
    }
}

fn is_json_content_type(headers: &HeaderMap) -> bool {
    let Some(value) = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    let mime = value
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    mime == "application/json" || (mime.starts_with("application/") && mime.ends_with("+json"))
}

fn constant_time_eq(left: &str, right: &str) -> bool {
    left.as_bytes().ct_eq(right.as_bytes()).unwrap_u8() == 1
}

fn json_response(status: StatusCode, body: Value) -> Response {
    (status, Json(body)).into_response()
}

fn disabled(message: &str) -> Response {
    json_response(
        StatusCode::NOT_FOUND,
        json!({ "code": app_codes::NOT_FOUND, "msg": message }),
    )
}

fn bad_request(message: &str) -> Response {
    json_response(
        StatusCode::BAD_REQUEST,
        json!({ "code": app_codes::BAD_PARAMS, "msg": message }),
    )
}

fn unauthorized(message: &str) -> Response {
    json_response(
        StatusCode::UNAUTHORIZED,
        json!({ "code": app_codes::UNAUTHENTICATED, "msg": message }),
    )
}

fn forbidden(message: &str) -> Response {
    json_response(
        StatusCode::FORBIDDEN,
        json!({ "code": app_codes::POLICY_DENIED, "msg": message }),
    )
}

fn acknowledged() -> Response {
    json_response(StatusCode::OK, json!({ "code": 0 }))
}

fn ignored() -> Response {
    json_response(StatusCode::OK, json!({ "code": 0, "ignored": true }))
}

fn internal_error(message: &str) -> Response {
    json_response(
        StatusCode::INTERNAL_SERVER_ERROR,
        json!({ "code": app_codes::INTERNAL, "msg": message }),
    )
}
