//! Email channel adapter (SMTP egress, MVP).
//!
//! Outbound mail is delivered through `lettre` using a rustls TLS relay. The
//! configuration is read from `SBOT_SMTP_*` environment variables or built
//! explicitly. Passwords are redacted from `Debug` output.
//!
//! Inbound email is normalized from a simple JSON webhook fixture via
//! [`parse_email_event`]. IMAP IDLE/polling is deliberately deferred: this
//! adapter does not fetch mailboxes, and reads must be performed by the
//! daemon's future IMAP source before calling the parser.

use std::env;
use std::fmt;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use lettre::message::Mailbox;
use lettre::transport::smtp::authentication::Credentials;
use lettre::{Message, SmtpTransport, Transport};
use sbot_domain::{Attachment, ChannelKind};
use serde_json::{Map, Value, json};

use crate::types::{
    ChannelAdapter, ChannelError, ChannelHealth, OutboundMessage, SendReceipt, SourceEvent,
};

pub const ENV_SMTP_HOST: &str = "SBOT_SMTP_HOST";
pub const ENV_SMTP_PORT: &str = "SBOT_SMTP_PORT";
pub const ENV_SMTP_USERNAME: &str = "SBOT_SMTP_USERNAME";
pub const ENV_SMTP_PASSWORD: &str = "SBOT_SMTP_PASSWORD";
pub const ENV_SMTP_FROM: &str = "SBOT_SMTP_FROM";
pub const DEFAULT_SMTP_PORT: u16 = 587;
pub const DEFAULT_SMTP_TIMEOUT: Duration = Duration::from_secs(30);

/// SMTP egress settings.
#[derive(Clone)]
pub struct EmailConfig {
    pub smtp_host: String,
    pub smtp_port: u16,
    pub username: String,
    /// SMTP password. Never logged; redacted by `Debug`.
    pub password: String,
    /// Envelope sender, for example `SBOT <sbot@example.com>`.
    pub from: String,
    pub timeout: Duration,
}

impl EmailConfig {
    pub fn new(
        smtp_host: impl Into<String>,
        smtp_port: u16,
        username: impl Into<String>,
        password: impl Into<String>,
        from: impl Into<String>,
    ) -> Self {
        Self {
            smtp_host: smtp_host.into(),
            smtp_port,
            username: username.into(),
            password: password.into(),
            from: from.into(),
            timeout: DEFAULT_SMTP_TIMEOUT,
        }
    }

    /// Read `SBOT_SMTP_HOST`, `SBOT_SMTP_PORT` (default 587),
    /// `SBOT_SMTP_USERNAME`, `SBOT_SMTP_PASSWORD` and `SBOT_SMTP_FROM`.
    pub fn from_env() -> Result<Self, ChannelError> {
        let smtp_host = required_env(ENV_SMTP_HOST)?;
        let smtp_port = match env::var(ENV_SMTP_PORT) {
            Ok(raw) => raw.trim().parse::<u16>().map_err(|_| {
                ChannelError::Config(format!("{ENV_SMTP_PORT} must be a valid port"))
            })?,
            Err(env::VarError::NotPresent) => DEFAULT_SMTP_PORT,
            Err(env::VarError::NotUnicode(_)) => {
                return Err(ChannelError::Config(format!(
                    "{ENV_SMTP_PORT} is not valid Unicode"
                )));
            }
        };
        Ok(Self {
            smtp_host,
            smtp_port,
            username: required_env(ENV_SMTP_USERNAME)?,
            password: required_env(ENV_SMTP_PASSWORD)?,
            from: required_env(ENV_SMTP_FROM)?,
            timeout: DEFAULT_SMTP_TIMEOUT,
        })
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }
}

impl fmt::Debug for EmailConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EmailConfig")
            .field("smtp_host", &self.smtp_host)
            .field("smtp_port", &self.smtp_port)
            .field("username", &self.username)
            .field("password", &"<redacted>")
            .field("from", &self.from)
            .field("timeout", &self.timeout)
            .finish()
    }
}

fn required_env(name: &str) -> Result<String, ChannelError> {
    let value = env::var(name).map_err(|_| ChannelError::Config(format!("{name} is not set")))?;
    if value.trim().is_empty() {
        return Err(ChannelError::Config(format!("{name} must not be empty")));
    }
    Ok(value)
}

/// SMTP adapter with plain-text email delivery.
pub struct EmailAdapter {
    config: EmailConfig,
    from: Mailbox,
    name: String,
}

impl EmailAdapter {
    pub fn new(config: EmailConfig) -> Result<Self, ChannelError> {
        if config.smtp_host.trim().is_empty() {
            return Err(ChannelError::Config(
                "SMTP host must not be empty".to_owned(),
            ));
        }
        if config.smtp_port == 0 {
            return Err(ChannelError::Config(
                "SMTP port must be greater than zero".to_owned(),
            ));
        }
        if config.username.trim().is_empty() {
            return Err(ChannelError::Config(
                "SMTP username must not be empty".to_owned(),
            ));
        }
        if config.from.trim().is_empty() {
            return Err(ChannelError::Config(
                "SMTP from address must not be empty".to_owned(),
            ));
        }
        if config.timeout.is_zero() {
            return Err(ChannelError::Config(
                "SMTP timeout must be greater than zero".to_owned(),
            ));
        }
        let from = config
            .from
            .parse::<Mailbox>()
            .map_err(|error| ChannelError::Config(format!("invalid SMTP from address: {error}")))?;
        Ok(Self {
            config,
            from,
            name: "email".to_owned(),
        })
    }

    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    /// Recipient: `metadata.to`, falling back to the thread external id.
    fn recipient<'a>(&self, message: &'a OutboundMessage) -> &'a str {
        message
            .metadata
            .get("to")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or(message.thread_external_id.as_str())
    }

    /// Subject: `metadata.subject`, falling back to the thread id.
    fn subject(&self, message: &OutboundMessage) -> String {
        message
            .metadata
            .get("subject")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("SBOT thread {}", message.thread_external_id))
    }
}

#[async_trait]
impl ChannelAdapter for EmailAdapter {
    fn kind(&self) -> ChannelKind {
        ChannelKind::Email
    }

    fn name(&self) -> &str {
        &self.name
    }

    async fn send(&self, message: OutboundMessage) -> Result<SendReceipt, ChannelError> {
        message.validate()?;
        let recipient = self
            .recipient(&message)
            .parse::<Mailbox>()
            .map_err(|error| {
                ChannelError::Validation(format!(
                    "invalid email recipient '{}': {error}",
                    self.recipient(&message)
                ))
            })?;
        let email = Message::builder()
            .from(self.from.clone())
            .to(recipient)
            .subject(self.subject(&message))
            .body(message.text.clone())
            .map_err(|error| ChannelError::Validation(format!("failed to build email: {error}")))?;

        let config = self.config.clone();
        let host = config.smtp_host.clone();
        let port = config.smtp_port;
        tokio::task::spawn_blocking(move || {
            let transport = SmtpTransport::relay(&config.smtp_host)
                .map_err(|error| {
                    ChannelError::Config(format!("failed to configure SMTP relay: {error}"))
                })?
                .port(config.smtp_port)
                .credentials(Credentials::new(config.username, config.password))
                .timeout(Some(config.timeout))
                .build();
            transport
                .send(&email)
                .map_err(|error| ChannelError::Transport(format!("SMTP delivery failed: {error}")))
        })
        .await
        .map_err(|error| ChannelError::Transport(format!("SMTP worker failed: {error}")))??;

        Ok(SendReceipt::delivered(
            None,
            format!("sent via SMTP {host}:{port}"),
        ))
    }

    async fn health(&self) -> ChannelHealth {
        ChannelHealth::healthy(format!(
            "SMTP relay {}:{} configured; connection not probed",
            self.config.smtp_host, self.config.smtp_port
        ))
    }
}

/// Normalize a simple JSON email webhook fixture.
///
/// Expected fields: `message_id`, `from`, `subject`, `text`; optional
/// `thread_external_id`, `in_reply_to`, `attachments`, `metadata`,
/// `received_at`. When no explicit thread id is present the subject is used,
/// then `in_reply_to`, then the message id.
///
/// IMAP polling is deferred; this helper only validates and maps an
/// already-fetched payload.
pub fn parse_email_event(payload: &Value) -> Result<SourceEvent, ChannelError> {
    if !payload.is_object() {
        return Err(ChannelError::Parse(
            "email event payload must be a JSON object".to_owned(),
        ));
    }

    let message_id = first_string(payload, &["message_id", "id"])
        .ok_or_else(|| ChannelError::Parse("missing email message_id".to_owned()))?
        .to_owned();
    let text = first_string(payload, &["text", "body"])
        .ok_or_else(|| ChannelError::Parse("missing email text".to_owned()))?
        .to_owned();
    let subject = payload
        .get("subject")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default()
        .to_owned();
    let from = payload.get("from").and_then(email_address);
    let in_reply_to = first_string(payload, &["in_reply_to"]).map(str::to_owned);

    let thread_external_id = first_string(payload, &["thread_external_id"])
        .or(in_reply_to.as_deref())
        .or_else(|| (!subject.is_empty()).then_some(subject.as_str()))
        .unwrap_or(message_id.as_str())
        .to_owned();

    let received_at = payload
        .get("received_at")
        .and_then(parse_received_at)
        .unwrap_or_else(Utc::now);
    let attachments = parse_attachments(payload.get("attachments"))?;

    let mut metadata = payload
        .get("metadata")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_else(Map::new);
    if !subject.is_empty() {
        metadata.insert("subject".to_owned(), json!(subject));
    }
    if let Some(from) = &from {
        metadata.insert("from".to_owned(), json!(from));
    }
    if let Some(in_reply_to) = &in_reply_to {
        metadata.insert("in_reply_to".to_owned(), json!(in_reply_to));
    }
    if let Some(headers) = payload.get("headers") {
        metadata.insert("headers".to_owned(), headers.clone());
    }

    let event = SourceEvent {
        external_id: message_id,
        thread_external_id,
        actor: from,
        text,
        attachments,
        metadata: Value::Object(metadata),
        received_at,
    };
    event.validate()?;
    Ok(event)
}

fn first_string<'a>(payload: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|key| payload.get(*key).and_then(Value::as_str))
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn email_address(value: &Value) -> Option<String> {
    if let Some(raw) = value.as_str().map(str::trim).filter(|raw| !raw.is_empty()) {
        return Some(raw.to_owned());
    }
    ["email", "address", "value"]
        .iter()
        .find_map(|key| {
            value
                .get(*key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|raw| !raw.is_empty())
        })
        .map(str::to_owned)
}

fn parse_attachments(value: Option<&Value>) -> Result<Vec<Attachment>, ChannelError> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let items = value
        .as_array()
        .ok_or_else(|| ChannelError::Parse("email attachments must be an array".to_owned()))?;
    items
        .iter()
        .map(|item| {
            if let Some(raw) = item.as_str().map(str::trim).filter(|raw| !raw.is_empty()) {
                return Ok(Attachment {
                    name: raw.to_owned(),
                    uri: raw.to_owned(),
                    mime: None,
                });
            }
            let uri = item
                .get("uri")
                .or_else(|| item.get("url"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|raw| !raw.is_empty())
                .ok_or_else(|| {
                    ChannelError::Parse("email attachment is missing uri/url".to_owned())
                })?;
            let name = item
                .get("name")
                .or_else(|| item.get("filename"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|raw| !raw.is_empty())
                .unwrap_or(uri);
            let mime = item
                .get("mime")
                .or_else(|| item.get("content_type"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            Ok(Attachment {
                name: name.to_owned(),
                uri: uri.to_owned(),
                mime,
            })
        })
        .collect()
}

fn parse_received_at(value: &Value) -> Option<DateTime<Utc>> {
    let rfc3339 = value
        .as_str()
        .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok());
    if let Some(parsed) = rfc3339 {
        return Some(parsed.with_timezone(&Utc));
    }
    value
        .as_i64()
        .or_else(|| value.as_str().and_then(|raw| raw.parse::<i64>().ok()))
        .and_then(DateTime::from_timestamp_millis)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sbot_domain::WorkspaceId;

    fn fixture() -> Value {
        json!({
            "message_id": "<abc@example.com>",
            "from": "Alice <alice@example.com>",
            "subject": "Re: Q3 budget",
            "text": "Thanks, looks good.",
            "received_at": "2026-12-03T10:00:00Z",
            "attachments": [
                {"name": "budget.csv", "uri": "https://example.com/budget.csv", "mime": "text/csv"}
            ]
        })
    }

    #[test]
    fn normalizes_simple_email_event() {
        let event = parse_email_event(&fixture()).unwrap();
        assert_eq!(event.external_id, "<abc@example.com>");
        assert_eq!(event.thread_external_id, "Re: Q3 budget");
        assert_eq!(event.actor.as_deref(), Some("Alice <alice@example.com>"));
        assert_eq!(event.text, "Thanks, looks good.");
        assert_eq!(event.received_at.to_rfc3339(), "2026-12-03T10:00:00+00:00");
        assert_eq!(event.metadata["subject"], "Re: Q3 budget");
        assert_eq!(event.attachments.len(), 1);
        assert_eq!(event.attachments[0].name, "budget.csv");
        assert_eq!(event.attachments[0].mime.as_deref(), Some("text/csv"));
    }

    #[test]
    fn prefers_explicit_thread_then_in_reply_to() {
        let mut payload = fixture();
        payload["thread_external_id"] = json!("thread-42");
        payload["in_reply_to"] = json!("<parent@example.com>");
        assert_eq!(
            parse_email_event(&payload).unwrap().thread_external_id,
            "thread-42"
        );

        payload
            .as_object_mut()
            .unwrap()
            .remove("thread_external_id");
        assert_eq!(
            parse_email_event(&payload).unwrap().thread_external_id,
            "<parent@example.com>"
        );
    }

    #[test]
    fn rejects_missing_required_fields_and_bad_attachments() {
        let mut payload = fixture();
        payload.as_object_mut().unwrap().remove("text");
        assert!(matches!(
            parse_email_event(&payload),
            Err(ChannelError::Parse(_))
        ));

        let mut payload = fixture();
        payload["attachments"] = json!("not-an-array");
        assert!(matches!(
            parse_email_event(&payload),
            Err(ChannelError::Parse(_))
        ));

        assert!(matches!(
            parse_email_event(&json!([])),
            Err(ChannelError::Parse(_))
        ));
    }

    #[test]
    fn debug_redacts_password() {
        let config = EmailConfig::new(
            "smtp.example.com",
            587,
            "sbot",
            "super-secret-password",
            "SBOT <sbot@example.com>",
        );
        let debug = format!("{config:?}");
        assert!(!debug.contains("super-secret-password"));
        assert!(debug.contains("<redacted>"));
    }

    #[test]
    fn rejects_invalid_from_address_at_construction() {
        let config = EmailConfig::new("smtp.example.com", 587, "sbot", "pw", "not an address");
        assert!(matches!(
            EmailAdapter::new(config),
            Err(ChannelError::Config(_))
        ));
    }

    #[tokio::test]
    async fn send_validates_recipient_before_network() {
        let config = EmailConfig::new(
            "smtp.example.com",
            587,
            "sbot",
            "pw",
            "SBOT <sbot@example.com>",
        );
        let adapter = EmailAdapter::new(config).unwrap();
        let message = OutboundMessage::new(WorkspaceId::new(), "not-an-email", "hello");
        assert!(matches!(
            adapter.send(message).await,
            Err(ChannelError::Validation(_))
        ));
        assert_eq!(adapter.kind(), ChannelKind::Email);
        assert_eq!(adapter.name(), "email");
        assert!(adapter.health().await.ok);
    }
}
