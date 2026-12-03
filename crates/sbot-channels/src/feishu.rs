//! Feishu (Lark) channel adapter.
//!
//! Ingress parses Feishu v2 event callback payloads
//! (`header.event_type = im.message.receive_v1`) into [`SourceEvent`] values.
//! Bot and self-authored messages are ignored. When a verification token is
//! configured it must match `header.token` (or the legacy top-level `token`).
//!
//! Egress exchanges `app_id`/`app_secret` for a tenant access token and posts a
//! text message through `/open-apis/im/v1/messages`. Both requests share the
//! configured timeout. Secrets are never logged or embedded in errors.
//!
//! The long-connection/WebSocket subscriber is not implemented here; callers
//! feed payloads from their transport into [`FeishuAdapter::normalize_event`].

use std::fmt;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use reqwest::Client;
use sbot_domain::ChannelKind;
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

    async fn send_text(&self, receive_id: &str, text: &str) -> Result<SendReceipt, ChannelError> {
        let token = self.tenant_access_token().await?;
        let url = format!("{}/open-apis/im/v1/messages", self.base_url());
        let content = serde_json::to_string(&json!({ "text": text })).map_err(|error| {
            ChannelError::Parse(format!("failed to encode feishu message content: {error}"))
        })?;
        let body = json!({
            "receive_id": receive_id,
            "msg_type": "text",
            "content": content,
        });

        let response = self
            .client
            .post(url)
            .query(&[("receive_id_type", "chat_id")])
            .bearer_auth(token)
            .json(&body)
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
        self.send_text(&message.thread_external_id, &message.text)
            .await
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
    use sbot_domain::WorkspaceId;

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
}
