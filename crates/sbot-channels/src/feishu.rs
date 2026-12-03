//! Feishu (Lark) channel adapter.
//!
//! Ingress parses Feishu v2 event callback payloads
//! (`header.event_type = im.message.receive_v1`) into [`SourceEvent`] values.
//! Bot and self-authored messages are ignored. When a verification token is
//! configured it must match `header.token` (or the legacy top-level `token`).
//!
//! Egress exchanges `app_id`/`app_secret` for a tenant access token and posts a
//! text message through `/open-apis/im/v1/messages`. When the outbound
//! metadata carries `reply_to_message_id` (or its alias `parent_message_id`)
//! the adapter instead replies through
//! `/open-apis/im/v1/messages/{message_id}/reply` with `reply_in_thread`, so
//! the answer lands in the original thread. Both requests share the configured
//! timeout. Secrets are never logged or embedded in errors.
//!
//! Approval-card primitives are pure JSON helpers: [`approval_card`] renders an
//! interactive card with approve/reject buttons, [`parse_card_action`] decodes
//! `card.action.trigger` callbacks, and [`card_action_response`] builds the
//! toast plus updated card that the server returns to Feishu.
//!
//! The long-connection/WebSocket subscriber lives in [`crate::feishu_long`];
//! callers feed payloads from their transport into
//! [`FeishuAdapter::normalize_event`].

use std::fmt;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use reqwest::Client;
use sbot_domain::{ApprovalId, ChannelKind};
use serde_json::{Map, Value, json};
use subtle::ConstantTimeEq;

use crate::helpers::is_self_message;
use crate::types::{
    ChannelAdapter, ChannelError, ChannelHealth, OutboundMessage, SendReceipt, SourceEvent,
};

pub const DEFAULT_FEISHU_BASE_URL: &str = "https://open.feishu.cn";
pub const DEFAULT_FEISHU_TIMEOUT: Duration = Duration::from_secs(10);

/// Feishu adapter configuration.
#[derive(Clone)]
pub struct FeishuConfig {
    pub app_id: String,
    /// App secret. Never logged; redacted by `Debug`.
    pub app_secret: String,
    /// Optional event-subscription verification token.
    pub verification_token: Option<String>,
    /// API base URL, overridable for tests or Feishu-compatible gateways.
    pub base_url: String,
    /// Bot identities whose messages must be ignored.
    pub self_ids: Vec<String>,
    pub timeout: Duration,
}

impl FeishuConfig {
    pub fn new(app_id: impl Into<String>, app_secret: impl Into<String>) -> Self {
        Self {
            app_id: app_id.into(),
            app_secret: app_secret.into(),
            verification_token: None,
            base_url: DEFAULT_FEISHU_BASE_URL.to_owned(),
            self_ids: Vec::new(),
            timeout: DEFAULT_FEISHU_TIMEOUT,
        }
    }

    pub fn with_verification_token(mut self, token: impl Into<String>) -> Self {
        self.verification_token = Some(token.into());
        self
    }

    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into();
        self
    }

    pub fn with_self_ids(mut self, self_ids: Vec<String>) -> Self {
        self.self_ids = self_ids;
        self
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }
}

impl fmt::Debug for FeishuConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FeishuConfig")
            .field("app_id", &self.app_id)
            .field("app_secret", &"<redacted>")
            .field(
                "verification_token",
                &self.verification_token.as_ref().map(|_| "<redacted>"),
            )
            .field("base_url", &self.base_url)
            .field("self_ids", &self.self_ids)
            .field("timeout", &self.timeout)
            .finish()
    }
}

/// Metadata keys that request a threaded reply to an existing message.
const REPLY_METADATA_KEYS: [&str; 2] = ["reply_to_message_id", "parent_message_id"];

/// A pure description of a Feishu text-message HTTP request.
///
/// Builders return this value so URL, query and body construction can be
/// tested without performing I/O.
#[derive(Debug, Clone, PartialEq)]
pub struct FeishuTextRequest {
    pub url: String,
    pub query: Vec<(String, String)>,
    pub body: Value,
}

fn text_content(text: &str) -> Result<String, ChannelError> {
    serde_json::to_string(&json!({ "text": text })).map_err(|error| {
        ChannelError::Parse(format!("failed to encode feishu message content: {error}"))
    })
}

fn validate_reply_message_id(message_id: &str) -> Result<&str, ChannelError> {
    let message_id = message_id.trim();
    if message_id.is_empty() {
        return Err(ChannelError::Validation(
            "feishu reply message id must not be empty".to_owned(),
        ));
    }
    if message_id
        .chars()
        .any(|ch| ch.is_whitespace() || ch.is_control() || matches!(ch, '/' | '?' | '#'))
    {
        return Err(ChannelError::Validation(
            "feishu reply message id contains invalid characters".to_owned(),
        ));
    }
    Ok(message_id)
}

/// Extract an explicit reply target from outbound metadata.
///
/// Accepts `reply_to_message_id` first and `parent_message_id` as an alias.
/// Non-object metadata and absent keys mean "send to the chat"; present but
/// malformed ids are rejected instead of silently falling back.
fn reply_target_from_metadata(metadata: &Value) -> Result<Option<&str>, ChannelError> {
    let Some(object) = metadata.as_object() else {
        return Ok(None);
    };
    for key in REPLY_METADATA_KEYS {
        match object.get(key) {
            None | Some(Value::Null) => {}
            Some(Value::String(value)) => {
                let value = value.trim();
                if value.is_empty() {
                    return Err(ChannelError::Validation(format!(
                        "feishu {key} must not be empty"
                    )));
                }
                return Ok(Some(value));
            }
            Some(_) => {
                return Err(ChannelError::Validation(format!(
                    "feishu {key} must be a string"
                )));
            }
        }
    }
    Ok(None)
}

/// Build a request that sends a new text message to a chat.
pub fn build_chat_text_request(
    base_url: &str,
    chat_id: &str,
    text: &str,
) -> Result<FeishuTextRequest, ChannelError> {
    let chat_id = chat_id.trim();
    if chat_id.is_empty() {
        return Err(ChannelError::Validation(
            "feishu chat id must not be empty".to_owned(),
        ));
    }
    Ok(FeishuTextRequest {
        url: format!(
            "{}/open-apis/im/v1/messages",
            base_url.trim_end_matches('/')
        ),
        query: vec![("receive_id_type".to_owned(), "chat_id".to_owned())],
        body: json!({
            "receive_id": chat_id,
            "msg_type": "text",
            "content": text_content(text)?,
        }),
    })
}

/// Build a request that replies inside the thread of `message_id`.
pub fn build_reply_text_request(
    base_url: &str,
    message_id: &str,
    text: &str,
) -> Result<FeishuTextRequest, ChannelError> {
    let message_id = validate_reply_message_id(message_id)?;
    Ok(FeishuTextRequest {
        url: format!(
            "{}/open-apis/im/v1/messages/{message_id}/reply",
            base_url.trim_end_matches('/')
        ),
        query: Vec::new(),
        body: json!({
            "msg_type": "text",
            "content": text_content(text)?,
            "reply_in_thread": true,
        }),
    })
}

/// Build the request for an outbound message, honoring a threaded reply target
/// in metadata and falling back to a plain chat send.
pub fn build_message_request(
    base_url: &str,
    message: &OutboundMessage,
) -> Result<FeishuTextRequest, ChannelError> {
    match reply_target_from_metadata(&message.metadata)? {
        Some(message_id) => build_reply_text_request(base_url, message_id, &message.text),
        None => build_chat_text_request(base_url, &message.thread_external_id, &message.text),
    }
}

/// Input for [`approval_card`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalCardRequest {
    pub title: String,
    pub risk_level: String,
    pub summary: String,
    pub approval_id: String,
    pub task_id: Option<String>,
}

impl ApprovalCardRequest {
    /// Start a card for `approval_id`, with neutral defaults for the rest.
    pub fn new(approval_id: impl Into<String>) -> Self {
        Self {
            title: "Approval required".to_owned(),
            risk_level: "unspecified".to_owned(),
            summary: String::new(),
            approval_id: approval_id.into(),
            task_id: None,
        }
    }

    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = title.into();
        self
    }

    pub fn with_risk_level(mut self, risk_level: impl Into<String>) -> Self {
        self.risk_level = risk_level.into();
        self
    }

    pub fn with_summary(mut self, summary: impl Into<String>) -> Self {
        self.summary = summary.into();
        self
    }

    pub fn with_task_id(mut self, task_id: impl Into<String>) -> Self {
        self.task_id = Some(task_id.into());
        self
    }

    /// Render the interactive card JSON for this request.
    pub fn build(&self) -> Value {
        approval_card(self)
    }
}

/// Builder alias matching the channel configuration naming used by callers.
pub type FeishuCardConfig = ApprovalCardRequest;

fn risk_header_template(risk_level: &str) -> &'static str {
    match risk_level.trim().to_ascii_uppercase().as_str() {
        "R0" | "R1" => "blue",
        "R2" => "orange",
        "R3" => "red",
        _ => "grey",
    }
}

fn approval_button(
    label: &str,
    button_type: &str,
    sbot_action: &str,
    request: &ApprovalCardRequest,
) -> Value {
    let mut value = Map::new();
    value.insert("sbot_action".to_owned(), json!(sbot_action));
    value.insert("approval_id".to_owned(), json!(request.approval_id));
    if let Some(task_id) = request
        .task_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        value.insert("task_id".to_owned(), json!(task_id));
    }
    json!({
        "tag": "button",
        "text": { "tag": "plain_text", "content": label },
        "type": button_type,
        "value": Value::Object(value),
    })
}

/// Render an interactive approval card with approve/reject buttons.
///
/// The card is pure JSON: it names the risk level, shows the approval (and
/// optional task) id, and every button carries an
/// `{"sbot_action": ..., "approval_id": ...}` value object.
pub fn approval_card(request: &ApprovalCardRequest) -> Value {
    let mut details = vec![
        format!("**Approval ID:** {}", request.approval_id),
        format!("**Risk:** {}", request.risk_level),
    ];
    if let Some(task_id) = request
        .task_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        details.push(format!("**Task:** {task_id}"));
    }
    let summary = request.summary.trim();
    details.push(String::new());
    details.push(if summary.is_empty() {
        "No summary provided.".to_owned()
    } else {
        summary.to_owned()
    });

    json!({
        "config": { "wide_screen_mode": true, "update_multi": true },
        "header": {
            "template": risk_header_template(&request.risk_level),
            "title": { "tag": "plain_text", "content": request.title },
        },
        "elements": [
            {
                "tag": "div",
                "text": { "tag": "lark_md", "content": details.join("\n") },
            },
            {
                "tag": "action",
                "actions": [
                    approval_button("Approve", "primary", "approve", request),
                    approval_button("Reject", "danger", "reject", request),
                ],
            },
        ],
    })
}

/// Decision carried by an approval-card button press.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardActionKind {
    Approve,
    Reject,
}

impl CardActionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Approve => "approve",
            Self::Reject => "reject",
        }
    }

    pub fn from_wire(value: &str) -> Option<Self> {
        match value {
            "approve" => Some(Self::Approve),
            "reject" => Some(Self::Reject),
            _ => None,
        }
    }
}

/// Parsed `card.action.trigger` callback for an approval card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardAction {
    pub action: CardActionKind,
    pub approval_id: String,
    pub task_id: Option<String>,
    pub operator: Option<String>,
    pub message_id: Option<String>,
    pub token: Option<String>,
}

fn card_operator(payload: &Value) -> Option<String> {
    payload
        .pointer("/event/operator")
        .or_else(|| payload.get("operator"))
        .and_then(feishu_actor)
        .or_else(|| feishu_actor(payload))
}

/// Parse a Feishu `card.action.trigger` callback.
///
/// Both the v2 envelope (`event.action.value`, `event.operator`,
/// `event.context.open_message_id`, `header.token`) and the flattened
/// `{action, operator, open_message_id, token}` shape are accepted. Missing or
/// unknown actions, empty approval ids and ids that are not valid
/// [`ApprovalId`] values are rejected.
pub fn parse_card_action(payload: &Value) -> Result<CardAction, ChannelError> {
    if !payload.is_object() {
        return Err(ChannelError::Parse(
            "feishu card action payload must be an object".to_owned(),
        ));
    }
    let value = payload
        .pointer("/event/action")
        .or_else(|| payload.get("action"))
        .and_then(|action| action.get("value"))
        .and_then(Value::as_object)
        .ok_or_else(|| ChannelError::Parse("missing feishu card action.value object".to_owned()))?;

    let raw_action = value
        .get("sbot_action")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|action| !action.is_empty())
        .ok_or_else(|| {
            ChannelError::Validation("feishu card action is missing sbot_action".to_owned())
        })?;
    let action = CardActionKind::from_wire(raw_action).ok_or_else(|| {
        ChannelError::Unsupported(format!("unsupported feishu card action: {raw_action}"))
    })?;

    let approval_id = value
        .get("approval_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| {
            ChannelError::Validation("feishu card action is missing approval_id".to_owned())
        })?;
    approval_id.parse::<ApprovalId>().map_err(|_| {
        ChannelError::Validation(format!(
            "feishu card action has invalid approval_id: {approval_id}"
        ))
    })?;

    let task_id = value
        .get("task_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_owned);
    let message_id = payload
        .pointer("/event/context/open_message_id")
        .or_else(|| payload.pointer("/event/open_message_id"))
        .or_else(|| payload.get("open_message_id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_owned);
    let token = payload
        .pointer("/event/token")
        .or_else(|| payload.pointer("/header/token"))
        .or_else(|| payload.get("token"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .map(str::to_owned);

    Ok(CardAction {
        action,
        approval_id: approval_id.to_owned(),
        task_id,
        operator: card_operator(payload),
        message_id,
        token,
    })
}

/// Build the response body for a card action: a toast plus the updated card
/// showing the recorded decision.
pub fn card_action_response(action: &CardAction) -> Value {
    let (decision, toast_type, header_template) = match action.action {
        CardActionKind::Approve => ("approved", "success", "green"),
        CardActionKind::Reject => ("rejected", "warning", "red"),
    };
    let mut lines = vec![format!("**Approval ID:** {}", action.approval_id)];
    if let Some(task_id) = action.task_id.as_deref() {
        lines.push(format!("**Task:** {task_id}"));
    }
    if let Some(operator) = action.operator.as_deref() {
        lines.push(format!("**Decided by:** {operator}"));
    }
    json!({
        "toast": {
            "type": toast_type,
            "content": format!("Approval {decision}"),
        },
        "card": {
            "type": "raw",
            "data": {
                "config": { "wide_screen_mode": true, "update_multi": true },
                "header": {
                    "template": header_template,
                    "title": {
                        "tag": "plain_text",
                        "content": format!("Approval {decision}"),
                    },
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
                                "content": "Decision recorded by SBOT.",
                            },
                        ],
                    },
                ],
            },
        },
    })
}

/// Feishu v2 event normalization and outbound text adapter.
pub struct FeishuAdapter {
    config: FeishuConfig,
    client: Client,
}

impl FeishuAdapter {
    pub fn new(config: FeishuConfig) -> Result<Self, ChannelError> {
        if config.app_id.trim().is_empty() {
            return Err(ChannelError::Config(
                "feishu app_id must not be empty".to_owned(),
            ));
        }
        if config.app_secret.trim().is_empty() {
            return Err(ChannelError::Config(
                "feishu app_secret must not be empty".to_owned(),
            ));
        }
        if config.base_url.trim().is_empty() {
            return Err(ChannelError::Config(
                "feishu base_url must not be empty".to_owned(),
            ));
        }
        if config.timeout.is_zero() {
            return Err(ChannelError::Config(
                "feishu timeout must be greater than zero".to_owned(),
            ));
        }
        if config
            .verification_token
            .as_deref()
            .is_some_and(|token| token.trim().is_empty())
        {
            return Err(ChannelError::Config(
                "feishu verification_token must not be empty when configured".to_owned(),
            ));
        }
        let client = Client::builder()
            .timeout(config.timeout)
            .build()
            .map_err(|error| {
                ChannelError::Config(format!("failed to build feishu HTTP client: {error}"))
            })?;
        Ok(Self { config, client })
    }

    fn base_url(&self) -> &str {
        self.config.base_url.trim_end_matches('/')
    }

    /// Normalize a v2 event callback.
    ///
    /// Returns `Ok(None)` for bot/self messages that must be silently dropped.
    pub fn normalize_event(&self, payload: &Value) -> Result<Option<SourceEvent>, ChannelError> {
        self.verify_verification_token(payload)?;

        let header = payload
            .get("header")
            .and_then(Value::as_object)
            .ok_or_else(|| ChannelError::Parse("missing feishu header".to_owned()))?;

        let schema = payload
            .get("schema")
            .and_then(Value::as_str)
            .or_else(|| header.get("schema").and_then(Value::as_str));
        if let Some(schema) = schema.filter(|schema| *schema != "2.0") {
            return Err(ChannelError::Unsupported(format!(
                "unsupported feishu schema: {schema}"
            )));
        }

        let event_type = header
            .get("event_type")
            .and_then(Value::as_str)
            .ok_or_else(|| ChannelError::Parse("missing feishu header.event_type".to_owned()))?;
        if event_type != "im.message.receive_v1" {
            return Err(ChannelError::Unsupported(format!(
                "unsupported feishu event_type: {event_type}"
            )));
        }

        let event = payload
            .get("event")
            .ok_or_else(|| ChannelError::Parse("missing feishu event".to_owned()))?;
        let sender = event.get("sender");
        let sender_type = sender
            .and_then(|sender| sender.get("sender_type"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        let actor = sender
            .and_then(|sender| sender.get("sender_id"))
            .and_then(feishu_actor);

        if sender_type.eq_ignore_ascii_case("app")
            || sender_type.eq_ignore_ascii_case("bot")
            || is_self_message(actor.as_deref(), &self.config.self_ids)
        {
            return Ok(None);
        }

        let message = event
            .get("message")
            .ok_or_else(|| ChannelError::Parse("missing feishu event.message".to_owned()))?;
        let message_id = message
            .get("message_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                ChannelError::Parse("missing feishu event.message.message_id".to_owned())
            })?;
        let chat_id = message
            .get("chat_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                ChannelError::Parse("missing feishu event.message.chat_id".to_owned())
            })?;
        let message_type = message
            .get("message_type")
            .and_then(Value::as_str)
            .unwrap_or("text");

        let content = message.get("content").ok_or_else(|| {
            ChannelError::Parse("missing feishu event.message.content".to_owned())
        })?;
        let text = feishu_message_text(content, message_type)?;

        let received_at = header
            .get("create_time")
            .and_then(epoch_millis)
            .or_else(|| message.get("create_time").and_then(epoch_millis))
            .unwrap_or_else(Utc::now);

        let mut metadata = Map::new();
        metadata.insert("event_type".to_owned(), json!(event_type));
        metadata.insert("message_type".to_owned(), json!(message_type));
        if !sender_type.is_empty() {
            metadata.insert("sender_type".to_owned(), json!(sender_type));
        }
        for (key, value) in [
            ("event_id", header.get("event_id")),
            ("tenant_key", header.get("tenant_key")),
            ("chat_type", message.get("chat_type")),
            ("thread_id", message.get("thread_id")),
            ("root_id", message.get("root_id")),
            ("parent_id", message.get("parent_id")),
        ] {
            if let Some(value) = value.and_then(Value::as_str) {
                metadata.insert(key.to_owned(), json!(value));
            }
        }
        if let Some(schema) = schema {
            metadata.insert("schema".to_owned(), json!(schema));
        }

        let event = SourceEvent {
            external_id: message_id.to_owned(),
            thread_external_id: chat_id.to_owned(),
            actor,
            text,
            attachments: Vec::new(),
            metadata: Value::Object(metadata),
            received_at,
        };
        event.validate()?;
        Ok(Some(event))
    }

    /// Strict variant of [`FeishuAdapter::normalize_event`].
    ///
    /// Bot/self messages produce [`ChannelError::Ignored`].
    pub fn parse_event(&self, payload: &Value) -> Result<SourceEvent, ChannelError> {
        self.normalize_event(payload)?
            .ok_or_else(|| ChannelError::Ignored("feishu bot or self-authored message".to_owned()))
    }

    fn verify_verification_token(&self, payload: &Value) -> Result<(), ChannelError> {
        let Some(expected) = self.config.verification_token.as_deref() else {
            return Ok(());
        };
        let actual = payload
            .pointer("/header/token")
            .and_then(Value::as_str)
            .or_else(|| payload.get("token").and_then(Value::as_str))
            .ok_or_else(|| {
                ChannelError::Authentication(
                    "feishu verification token is missing from the callback".to_owned(),
                )
            })?;
        if expected.as_bytes().ct_eq(actual.as_bytes()).unwrap_u8() == 1 {
            Ok(())
        } else {
            Err(ChannelError::Authentication(
                "feishu verification token mismatch".to_owned(),
            ))
        }
    }

    async fn tenant_access_token(&self) -> Result<String, ChannelError> {
        let url = format!(
            "{}/open-apis/auth/v3/tenant_access_token/internal",
            self.base_url()
        );
        let response = self
            .client
            .post(url)
            .json(&json!({
                "app_id": self.config.app_id,
                "app_secret": self.config.app_secret,
            }))
            .send()
            .await
            .map_err(|error| map_transport_error("feishu token request", error))?;
        let status = response.status();
        let body = response
            .text()
            .await
            .map_err(|error| map_transport_error("feishu token response", error))?;

        if !status.is_success() {
            if status.as_u16() == 401 || status.as_u16() == 403 {
                return Err(ChannelError::Authentication(format!(
                    "feishu rejected app credentials (HTTP {})",
                    status.as_u16()
                )));
            }
            return Err(ChannelError::Provider {
                status: status.as_u16(),
                detail: truncate(&body, 300),
            });
        }

        let parsed: Value = serde_json::from_str(&body).map_err(|error| {
            ChannelError::Parse(format!("invalid feishu token response JSON: {error}"))
        })?;
        let code = parsed.get("code").and_then(Value::as_i64).unwrap_or(-1);
        if code != 0 {
            return Err(ChannelError::Authentication(format!(
                "feishu tenant access token exchange failed (code {code})"
            )));
        }
        parsed
            .get("tenant_access_token")
            .and_then(Value::as_str)
            .filter(|token| !token.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| {
                ChannelError::Authentication(
                    "feishu token response did not contain tenant_access_token".to_owned(),
                )
            })
    }

    async fn post_text_request(
        &self,
        request: FeishuTextRequest,
    ) -> Result<SendReceipt, ChannelError> {
        let token = self.tenant_access_token().await?;
        let response = self
            .client
            .post(&request.url)
            .query(&request.query)
            .bearer_auth(token)
            .json(&request.body)
            .send()
            .await
            .map_err(|error| map_transport_error("feishu message request", error))?;
        let status = response.status();
        let raw = response
            .text()
            .await
            .map_err(|error| map_transport_error("feishu message response", error))?;

        if !status.is_success() {
            return Err(ChannelError::Provider {
                status: status.as_u16(),
                detail: truncate(&raw, 300),
            });
        }

        let parsed: Value = serde_json::from_str(&raw).map_err(|error| {
            ChannelError::Parse(format!("invalid feishu message response JSON: {error}"))
        })?;
        let code = parsed.get("code").and_then(Value::as_i64).unwrap_or(-1);
        if code != 0 {
            let detail = parsed
                .get("msg")
                .and_then(Value::as_str)
                .map(|msg| truncate(msg, 200))
                .unwrap_or_else(|| "unknown provider error".to_owned());
            return Err(ChannelError::Provider {
                status: status.as_u16(),
                detail: format!("feishu code {code}: {detail}"),
            });
        }

        let external_id = parsed
            .pointer("/data/message_id")
            .and_then(Value::as_str)
            .map(str::to_owned);
        Ok(SendReceipt::delivered(
            external_id,
            "feishu accepted the message",
        ))
    }
}

#[async_trait]
impl ChannelAdapter for FeishuAdapter {
    fn kind(&self) -> ChannelKind {
        ChannelKind::Feishu
    }

    fn name(&self) -> &str {
        "feishu"
    }

    async fn send(&self, message: OutboundMessage) -> Result<SendReceipt, ChannelError> {
        message.validate()?;
        let request = build_message_request(self.base_url(), &message)?;
        self.post_text_request(request).await
    }

    async fn health(&self) -> ChannelHealth {
        ChannelHealth::healthy("feishu credentials configured; network not probed")
    }
}

fn feishu_actor(sender_id: &Value) -> Option<String> {
    for key in ["open_id", "user_id", "union_id"] {
        if let Some(value) = sender_id
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            return Some(value.to_owned());
        }
    }
    sender_id
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn feishu_message_text(content: &Value, message_type: &str) -> Result<String, ChannelError> {
    let parsed = match content {
        Value::String(raw) => serde_json::from_str::<Value>(raw).map_err(|error| {
            ChannelError::Parse(format!("invalid feishu message content JSON: {error}"))
        })?,
        value @ Value::Object(_) => value.clone(),
        _ => {
            return Err(ChannelError::Parse(
                "feishu message content must be a JSON string or object".to_owned(),
            ));
        }
    };
    parsed
        .get("text")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| {
            ChannelError::Unsupported(format!(
                "unsupported feishu message content (message_type={message_type})"
            ))
        })
}

fn epoch_millis(value: &Value) -> Option<DateTime<Utc>> {
    value
        .as_i64()
        .or_else(|| value.as_str().and_then(|raw| raw.parse::<i64>().ok()))
        .and_then(DateTime::from_timestamp_millis)
}

fn map_transport_error(context: &str, error: reqwest::Error) -> ChannelError {
    if error.is_timeout() {
        ChannelError::Transport(format!("{context} timed out"))
    } else if error.is_connect() {
        ChannelError::Transport(format!("{context} failed to connect"))
    } else {
        ChannelError::Transport(format!("{context} failed: {error}"))
    }
}

fn truncate(value: &str, max_chars: usize) -> String {
    let mut chars = value.chars();
    let truncated: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{truncated}...")
    } else {
        truncated
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::ChannelError;
    use sbot_domain::{ApprovalId, WorkspaceId};

    fn adapter(config: FeishuConfig) -> FeishuAdapter {
        FeishuAdapter::new(config).unwrap()
    }

    fn event_payload(sender_type: &str, open_id: &str, event_type: &str, token: &str) -> Value {
        let content = serde_json::to_string(&json!({ "text": "hello @_user_1" })).unwrap();
        json!({
            "schema": "2.0",
            "header": {
                "event_id": "evt_1",
                "event_type": event_type,
                "create_time": "1700000000000",
                "token": token,
                "tenant_key": "tenant_1",
            },
            "event": {
                "sender": {
                    "sender_id": { "open_id": open_id, "user_id": "user_1" },
                    "sender_type": sender_type,
                },
                "message": {
                    "message_id": "om_1",
                    "chat_id": "oc_1",
                    "chat_type": "group",
                    "message_type": "text",
                    "content": content,
                    "create_time": "1700000000000",
                }
            }
        })
    }

    #[test]
    fn normalizes_v2_message_event() {
        let adapter = adapter(FeishuConfig::new("app_id", "secret"));
        let event = adapter
            .normalize_event(&event_payload(
                "user",
                "ou_user",
                "im.message.receive_v1",
                "vt",
            ))
            .unwrap()
            .unwrap();
        assert_eq!(event.external_id, "om_1");
        assert_eq!(event.thread_external_id, "oc_1");
        assert_eq!(event.actor.as_deref(), Some("ou_user"));
        assert_eq!(event.text, "hello @_user_1");
        assert_eq!(event.received_at.timestamp_millis(), 1_700_000_000_000);
        assert_eq!(event.metadata["event_type"], "im.message.receive_v1");
        assert_eq!(event.metadata["chat_type"], "group");
        assert_eq!(event.metadata["tenant_key"], "tenant_1");
        assert_eq!(event.metadata["schema"], "2.0");
    }

    #[test]
    fn ignores_app_and_self_messages() {
        let adapter = adapter(
            FeishuConfig::new("app_id", "secret").with_self_ids(vec!["ou_self".to_owned()]),
        );
        assert!(
            adapter
                .normalize_event(&event_payload(
                    "app",
                    "ou_bot",
                    "im.message.receive_v1",
                    "vt"
                ))
                .unwrap()
                .is_none()
        );
        assert!(
            adapter
                .normalize_event(&event_payload(
                    "user",
                    "ou_self",
                    "im.message.receive_v1",
                    "vt"
                ))
                .unwrap()
                .is_none()
        );
        assert!(
            adapter
                .normalize_event(&event_payload(
                    "user",
                    "ou_other",
                    "im.message.receive_v1",
                    "vt"
                ))
                .unwrap()
                .is_some()
        );
        assert!(matches!(
            adapter.parse_event(&event_payload(
                "user",
                "ou_self",
                "im.message.receive_v1",
                "vt"
            )),
            Err(ChannelError::Ignored(_))
        ));
    }

    #[test]
    fn verification_token_must_match_when_configured() {
        let adapter =
            adapter(FeishuConfig::new("app_id", "secret").with_verification_token("expected"));
        assert!(matches!(
            adapter.normalize_event(&event_payload(
                "user",
                "ou_user",
                "im.message.receive_v1",
                "actual"
            )),
            Err(ChannelError::Authentication(_))
        ));
        assert!(
            adapter
                .normalize_event(&event_payload(
                    "user",
                    "ou_user",
                    "im.message.receive_v1",
                    "expected"
                ))
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn rejects_unsupported_schema_and_event_types() {
        let adapter = adapter(FeishuConfig::new("app_id", "secret"));
        let mut payload = event_payload("user", "ou_user", "im.message.receive_v1", "vt");
        payload["schema"] = json!("1.0");
        assert!(matches!(
            adapter.normalize_event(&payload),
            Err(ChannelError::Unsupported(_))
        ));

        let other = event_payload("user", "ou_user", "im.chat.updated_v1", "vt");
        assert!(matches!(
            adapter.normalize_event(&other),
            Err(ChannelError::Unsupported(_))
        ));
    }

    #[test]
    fn rejects_non_text_content_and_missing_message_id() {
        let adapter = adapter(FeishuConfig::new("app_id", "secret"));
        let mut payload = event_payload("user", "ou_user", "im.message.receive_v1", "vt");
        payload["event"]["message"]["message_type"] = json!("image");
        payload["event"]["message"]["content"] = json!("{\"image_key\":\"img_1\"}");
        assert!(matches!(
            adapter.normalize_event(&payload),
            Err(ChannelError::Unsupported(_))
        ));

        let mut missing = event_payload("user", "ou_user", "im.message.receive_v1", "vt");
        missing["event"]["message"]
            .as_object_mut()
            .unwrap()
            .remove("message_id");
        assert!(matches!(
            adapter.normalize_event(&missing),
            Err(ChannelError::Parse(_))
        ));
    }

    #[tokio::test]
    async fn send_validation_happens_before_network() {
        let adapter = adapter(FeishuConfig::new("app_id", "secret"));
        let blank = OutboundMessage::new(WorkspaceId::new(), "oc_1", "   ");
        assert!(matches!(
            adapter.send(blank).await,
            Err(ChannelError::Validation(_))
        ));
        assert_eq!(adapter.kind(), ChannelKind::Feishu);
        assert_eq!(adapter.name(), "feishu");
        assert!(adapter.health().await.ok);
    }

    #[test]
    fn reply_request_targets_message_with_threaded_content() {
        let text = "quoted \"value\"\nnext \\ line";
        let request = build_reply_text_request("https://open.feishu.cn/", " om_123 ", text)
            .expect("reply request");
        assert_eq!(
            request.url,
            "https://open.feishu.cn/open-apis/im/v1/messages/om_123/reply"
        );
        assert!(request.query.is_empty());
        assert_eq!(request.body["msg_type"], "text");
        assert_eq!(request.body["reply_in_thread"], true);
        assert!(request.body.get("receive_id").is_none());
        let content = request.body["content"].as_str().expect("content string");
        assert!(content.contains("\\\""), "JSON content must escape quotes");
        assert!(content.contains("\\n"), "JSON content must escape newlines");
        assert_eq!(
            serde_json::from_str::<Value>(content).expect("content is JSON"),
            json!({ "text": text })
        );
    }

    #[test]
    fn metadata_reply_alias_is_supported() {
        let message = OutboundMessage::new(WorkspaceId::new(), "oc_1", "hello")
            .with_metadata(json!({ "parent_message_id": "om_parent" }));
        let request =
            build_message_request("https://open.feishu.cn", &message).expect("reply request");
        assert_eq!(
            request.url,
            "https://open.feishu.cn/open-apis/im/v1/messages/om_parent/reply"
        );
        assert_eq!(request.body["reply_in_thread"], true);
    }

    #[test]
    fn chat_request_used_without_reply_metadata() {
        let message = OutboundMessage::new(WorkspaceId::new(), "oc_chat", "hello")
            .with_metadata(json!({ "chat_type": "group" }));
        let request =
            build_message_request("https://open.feishu.cn/", &message).expect("chat request");
        assert_eq!(
            request.url,
            "https://open.feishu.cn/open-apis/im/v1/messages"
        );
        assert_eq!(
            request.query,
            vec![("receive_id_type".to_owned(), "chat_id".to_owned())]
        );
        assert_eq!(request.body["receive_id"], "oc_chat");
        assert_eq!(request.body["msg_type"], "text");
        assert!(request.body.get("reply_in_thread").is_none());
    }

    #[test]
    fn malformed_reply_metadata_is_rejected_without_panic() {
        for metadata in [json!(["not", "an", "object"]), json!(null), json!("oops")] {
            let message =
                OutboundMessage::new(WorkspaceId::new(), "oc_1", "hello").with_metadata(metadata);
            assert!(build_message_request("https://open.feishu.cn", &message).is_ok());
        }

        for metadata in [
            json!({ "reply_to_message_id": "" }),
            json!({ "reply_to_message_id": "   " }),
            json!({ "reply_to_message_id": 42 }),
            json!({ "parent_message_id": false }),
        ] {
            let message =
                OutboundMessage::new(WorkspaceId::new(), "oc_1", "hello").with_metadata(metadata);
            assert!(matches!(
                build_message_request("https://open.feishu.cn", &message),
                Err(ChannelError::Validation(_))
            ));
        }

        assert!(matches!(
            build_chat_text_request("https://open.feishu.cn", "  ", "hello"),
            Err(ChannelError::Validation(_))
        ));
    }

    #[tokio::test]
    async fn send_rejects_malformed_reply_metadata_before_network() {
        let adapter = adapter(FeishuConfig::new("app_id", "secret"));
        let message = OutboundMessage::new(WorkspaceId::new(), "oc_1", "hello")
            .with_metadata(json!({ "reply_to_message_id": "" }));
        assert!(matches!(
            adapter.send(message).await,
            Err(ChannelError::Validation(_))
        ));
    }

    #[test]
    fn approval_card_contains_actions_and_risk() {
        let approval_id = ApprovalId::new().as_str();
        let request = FeishuCardConfig::new(approval_id.clone())
            .with_title("Deploy to production")
            .with_risk_level("R3")
            .with_summary("Run the deployment tool")
            .with_task_id("task_01ARZ3NDEKTSV4RRFFQ69G5FAV");
        let card = approval_card(&request);

        let serialized = card.to_string();
        assert!(serialized.contains(&approval_id));
        assert!(serialized.contains("R3"));
        assert_eq!(card["header"]["template"], "red");
        assert_eq!(card["header"]["title"]["content"], "Deploy to production");

        let actions = card["elements"]
            .as_array()
            .expect("card elements")
            .iter()
            .find(|element| element["tag"] == "action")
            .expect("action element")["actions"]
            .as_array()
            .expect("button list");
        assert_eq!(actions.len(), 2);
        assert_eq!(actions[0]["value"]["sbot_action"], "approve");
        assert_eq!(actions[0]["value"]["approval_id"], approval_id);
        assert_eq!(
            actions[0]["value"]["task_id"],
            "task_01ARZ3NDEKTSV4RRFFQ69G5FAV"
        );
        assert_eq!(actions[1]["value"]["sbot_action"], "reject");
        assert_eq!(actions[1]["value"]["approval_id"], approval_id);

        assert_eq!(request.build(), card);
    }

    #[test]
    fn parses_nested_card_action_callback() {
        let approval_id = ApprovalId::new().as_str();
        let payload = json!({
            "schema": "2.0",
            "header": { "token": "vt", "event_type": "card.action.trigger" },
            "event": {
                "operator": { "open_id": "ou_operator", "user_id": "user_1" },
                "token": "callback-token",
                "action": {
                    "tag": "button",
                    "value": {
                        "sbot_action": "approve",
                        "approval_id": approval_id,
                        "task_id": "task_1",
                    },
                },
                "context": { "open_message_id": "om_card", "open_chat_id": "oc_1" },
            },
        });

        let action = parse_card_action(&payload).expect("parsed card action");
        assert_eq!(action.action, CardActionKind::Approve);
        assert_eq!(action.approval_id, approval_id);
        assert_eq!(action.task_id.as_deref(), Some("task_1"));
        assert_eq!(action.operator.as_deref(), Some("ou_operator"));
        assert_eq!(action.message_id.as_deref(), Some("om_card"));
        assert_eq!(action.token.as_deref(), Some("callback-token"));
    }

    #[test]
    fn parses_flattened_card_action_callback() {
        let approval_id = ApprovalId::new().as_str();
        let payload = json!({
            "action": {
                "value": { "sbot_action": "reject", "approval_id": approval_id },
            },
            "operator": { "open_id": "ou_flat" },
            "open_message_id": "om_flat",
            "token": "flat-token",
        });

        let action = parse_card_action(&payload).expect("parsed card action");
        assert_eq!(action.action, CardActionKind::Reject);
        assert_eq!(action.approval_id, approval_id);
        assert!(action.task_id.is_none());
        assert_eq!(action.operator.as_deref(), Some("ou_flat"));
        assert_eq!(action.message_id.as_deref(), Some("om_flat"));
        assert_eq!(action.token.as_deref(), Some("flat-token"));
    }

    #[test]
    fn rejects_invalid_card_actions() {
        let approval_id = ApprovalId::new().as_str();
        assert!(matches!(
            parse_card_action(&json!(42)),
            Err(ChannelError::Parse(_))
        ));
        assert!(matches!(
            parse_card_action(&json!({})),
            Err(ChannelError::Parse(_))
        ));
        assert!(matches!(
            parse_card_action(&json!({ "action": { "value": {} } })),
            Err(ChannelError::Validation(_))
        ));
        assert!(matches!(
            parse_card_action(&json!({
                "action": { "value": { "sbot_action": "maybe", "approval_id": approval_id } },
            })),
            Err(ChannelError::Unsupported(_))
        ));
        assert!(matches!(
            parse_card_action(&json!({
                "action": { "value": { "sbot_action": "approve", "approval_id": "" } },
            })),
            Err(ChannelError::Validation(_))
        ));
        assert!(matches!(
            parse_card_action(&json!({
                "action": { "value": { "sbot_action": "approve", "approval_id": "not-a-ulid" } },
            })),
            Err(ChannelError::Validation(_))
        ));
    }

    #[test]
    fn card_action_response_reports_decision() {
        let approval_id = ApprovalId::new().as_str();
        let action = CardAction {
            action: CardActionKind::Approve,
            approval_id: approval_id.clone(),
            task_id: Some("task_1".to_owned()),
            operator: Some("ou_user".to_owned()),
            message_id: Some("om_1".to_owned()),
            token: None,
        };

        let response = card_action_response(&action);
        assert_eq!(response["toast"]["type"], "success");
        assert!(
            response["toast"]["content"]
                .as_str()
                .expect("toast content")
                .contains("approved")
        );
        assert_eq!(response["card"]["data"]["header"]["template"], "green");
        let rendered = response.to_string();
        assert!(rendered.contains(&approval_id));
        assert!(rendered.contains("ou_user"));
    }
}
