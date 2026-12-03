//! Email channel adapter (SMTP egress, MVP).
//!
//! Outbound mail is delivered through `lettre` using a rustls TLS relay. The
//! configuration is read from `SBOT_SMTP_*` environment variables or built
//! explicitly. Passwords are redacted from `Debug` output.
//!
//! Messages are built by the pure [`EmailAdapter::build_message`] method, which
//! adds `In-Reply-To` and `References` headers from `OutboundMessage.metadata`
//! after rejecting CR/LF header injection. [`EmailAdapter::build_reply`] drafts
//! a threaded reply to a [`SourceEvent`] and [`EmailAdapter::render_draft`]
//! renders an [`EmailDraft`] without contacting SMTP, so drafts can be stored
//! and approved before sending.
//!
//! Inbound email is normalized from a simple JSON webhook fixture via
//! [`parse_email_event`]. IMAP polling lives in [`crate::imap`].

use std::env;
use std::fmt;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use lettre::message::Mailbox;
use lettre::message::header::{InReplyTo, References};
use lettre::transport::smtp::authentication::Credentials;
use lettre::{Message, SmtpTransport, Transport};
use sbot_domain::{Attachment, ChannelKind};
use serde::{Deserialize, Serialize};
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
/// Maximum accepted length of one email header value, in bytes (RFC 5322 line
/// limit minus a little room for the field name).
pub const MAX_HEADER_VALUE_LEN: usize = 998;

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

/// Reject empty, oversized or control-character-bearing header values.
///
/// This is the guard against header injection: a value containing CR, LF or
/// any other control character never reaches `lettre`.
fn validate_header_value(name: &str, value: &str) -> Result<(), ChannelError> {
    if value.trim().is_empty() {
        return Err(ChannelError::Validation(format!(
            "{name} must not be empty"
        )));
    }
    if value.len() > MAX_HEADER_VALUE_LEN {
        return Err(ChannelError::Validation(format!(
            "{name} exceeds {MAX_HEADER_VALUE_LEN} bytes"
        )));
    }
    if let Some(control) = value.chars().find(|ch| ch.is_control()) {
        return Err(ChannelError::Validation(format!(
            "{name} contains a forbidden control character (U+{:04X})",
            u32::from(control)
        )));
    }
    Ok(())
}

fn parse_mailbox(field: &str, raw: &str) -> Result<Mailbox, ChannelError> {
    validate_header_value(field, raw)?;
    raw.parse::<Mailbox>().map_err(|error| {
        ChannelError::Validation(format!("invalid email {field} '{}': {error}", raw.trim()))
    })
}

/// Read an optional string from adapter metadata, rejecting other JSON types.
fn metadata_string<'a>(metadata: &'a Value, key: &str) -> Result<Option<&'a str>, ChannelError> {
    match metadata.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(raw)) => Ok(Some(raw.trim())),
        Some(_) => Err(ChannelError::Validation(format!(
            "email metadata.{key} must be a string"
        ))),
    }
}

/// Parse `metadata.references` as a string or an array of strings.
///
/// The returned values are trimmed, validated and keep their chain order.
fn references_from_metadata(metadata: &Value) -> Result<Vec<String>, ChannelError> {
    let Some(value) = metadata.get("references") else {
        return Ok(Vec::new());
    };
    match value {
        Value::Null => Ok(Vec::new()),
        Value::String(raw) => {
            let raw = raw.trim();
            validate_header_value("email metadata.references", raw)?;
            Ok(vec![raw.to_owned()])
        }
        Value::Array(items) => {
            let mut references = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                let Some(raw) = item.as_str() else {
                    return Err(ChannelError::Validation(format!(
                        "email metadata.references[{index}] must be a string"
                    )));
                };
                let raw = raw.trim();
                validate_header_value(&format!("email metadata.references[{index}]"), raw)?;
                references.push(raw.to_owned());
            }
            Ok(references)
        }
        Value::Object(_) | Value::Bool(_) | Value::Number(_) => Err(ChannelError::Validation(
            "email metadata.references must be a string or an array of strings".to_owned(),
        )),
    }
}

fn add_reply_prefix(subject: &str) -> String {
    if subject.trim().to_ascii_lowercase().starts_with("re:") {
        subject.trim().to_owned()
    } else {
        format!("Re: {}", subject.trim())
    }
}

/// A reply that has been drafted but not sent.
///
/// Drafts are plain data so they can be persisted, shown for approval and
/// rendered later with [`EmailAdapter::render_draft`] without touching SMTP.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmailDraft {
    pub to: String,
    pub subject: String,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_reply_to: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<String>,
}

impl EmailDraft {
    pub fn new(to: impl Into<String>, subject: impl Into<String>, body: impl Into<String>) -> Self {
        Self {
            to: to.into(),
            subject: subject.into(),
            body: body.into(),
            in_reply_to: None,
            references: Vec::new(),
        }
    }

    /// Validate everything that will become a header or the body.
    pub fn validate(&self) -> Result<(), ChannelError> {
        parse_mailbox("draft recipient", &self.to)?;
        validate_header_value("draft subject", &self.subject)?;
        crate::helpers::validate_text("draft body", &self.body)?;
        if let Some(in_reply_to) = &self.in_reply_to {
            validate_header_value("draft in_reply_to", in_reply_to)?;
        }
        for (index, reference) in self.references.iter().enumerate() {
            validate_header_value(&format!("draft references[{index}]"), reference)?;
        }
        if !self.references.is_empty() {
            validate_header_value("draft references", &self.references.join(" "))?;
        }
        Ok(())
    }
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

    /// `metadata.in_reply_to`, when present and valid.
    fn in_reply_to(&self, message: &OutboundMessage) -> Result<Option<String>, ChannelError> {
        match metadata_string(&message.metadata, "in_reply_to")? {
            Some(value) => {
                validate_header_value("email metadata.in_reply_to", value)?;
                Ok(Some(value.to_owned()))
            }
            None => Ok(None),
        }
    }

    /// `metadata.references`, accepting one string or an array of strings.
    fn references(&self, message: &OutboundMessage) -> Result<Vec<String>, ChannelError> {
        references_from_metadata(&message.metadata)
    }

    /// Build the `lettre` message without any network access.
    ///
    /// Reply threading is driven by `metadata.in_reply_to` and
    /// `metadata.references`; both are validated against header injection.
    pub fn build_message(&self, message: &OutboundMessage) -> Result<Message, ChannelError> {
        message.validate()?;
        let recipient = self.recipient(message).to_owned();
        let subject = self.subject(message);
        let in_reply_to = self.in_reply_to(message)?;
        let references = self.references(message)?;
        self.assemble_message(
            &recipient,
            &subject,
            &message.text,
            in_reply_to.as_deref(),
            &references,
        )
    }

    /// Render a stored draft into a `lettre` message without sending it.
    pub fn render_draft(&self, draft: &EmailDraft) -> Result<Message, ChannelError> {
        draft.validate()?;
        self.assemble_message(
            &draft.to,
            &draft.subject,
            &draft.body,
            draft.in_reply_to.as_deref(),
            &draft.references,
        )
    }

    /// Draft a threaded reply to an inbound email event.
    ///
    /// The recipient comes from `metadata.from` (falling back to
    /// [`SourceEvent::actor`]), the subject gets a `Re:` prefix when missing,
    /// `in_reply_to` is the original message id and `references` extends the
    /// original chain with that id. Malformed or missing metadata returns a
    /// [`ChannelError::Validation`] instead of panicking.
    pub fn build_reply(
        &self,
        original: &SourceEvent,
        body: &str,
    ) -> Result<EmailDraft, ChannelError> {
        crate::helpers::validate_text("reply body", body)?;

        let to = metadata_string(&original.metadata, "from")?
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
            .or_else(|| {
                original
                    .actor
                    .as_deref()
                    .map(str::trim)
                    .filter(|actor| !actor.is_empty())
                    .map(str::to_owned)
            })
            .ok_or_else(|| {
                ChannelError::Validation(
                    "cannot build reply: original event has no email sender".to_owned(),
                )
            })?;
        parse_mailbox("reply recipient", &to)?;

        let message_id = metadata_string(&original.metadata, "message_id")?
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
            .or_else(|| {
                let external_id = original.external_id.trim();
                (!external_id.is_empty()).then(|| external_id.to_owned())
            })
            .ok_or_else(|| {
                ChannelError::Validation(
                    "cannot build reply: original event has no message id".to_owned(),
                )
            })?;
        validate_header_value("reply in_reply_to", &message_id)?;

        let subject = metadata_string(&original.metadata, "subject")?
            .filter(|value| !value.is_empty())
            .map(add_reply_prefix)
            .or_else(|| {
                let thread = original.thread_external_id.trim();
                (!thread.is_empty()).then(|| add_reply_prefix(&format!("SBOT thread {thread}")))
            })
            .ok_or_else(|| {
                ChannelError::Validation(
                    "cannot build reply: original event has no subject or thread id".to_owned(),
                )
            })?;
        validate_header_value("reply subject", &subject)?;

        let mut references = references_from_metadata(&original.metadata)?;
        if references.last().map(String::as_str) != Some(message_id.as_str()) {
            references.push(message_id.clone());
        }
        validate_header_value("reply references", &references.join(" "))?;

        Ok(EmailDraft {
            to,
            subject,
            body: body.to_owned(),
            in_reply_to: Some(message_id),
            references,
        })
    }

    fn assemble_message(
        &self,
        to: &str,
        subject: &str,
        body: &str,
        in_reply_to: Option<&str>,
        references: &[String],
    ) -> Result<Message, ChannelError> {
        let recipient = parse_mailbox("recipient", to)?;
        validate_header_value("subject", subject)?;
        crate::helpers::validate_text("email body", body)?;

        let mut builder = Message::builder()
            .from(self.from.clone())
            .to(recipient)
            .subject(subject.to_owned());
        if let Some(in_reply_to) = in_reply_to {
            validate_header_value("In-Reply-To", in_reply_to)?;
            builder = builder.header(InReplyTo::from(in_reply_to.to_owned()));
        }
        if !references.is_empty() {
            let joined = references.join(" ");
            validate_header_value("References", &joined)?;
            builder = builder.header(References::from(joined));
        }
        builder
            .body(body.to_owned())
            .map_err(|error| ChannelError::Validation(format!("failed to build email: {error}")))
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
        let email = self.build_message(&message)?;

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
    metadata.insert("message_id".to_owned(), json!(message_id));
    if !subject.is_empty() {
        metadata.insert("subject".to_owned(), json!(subject));
    }
    if let Some(from) = &from {
        metadata.insert("from".to_owned(), json!(from));
    }
    if let Some(in_reply_to) = &in_reply_to {
        metadata.insert("in_reply_to".to_owned(), json!(in_reply_to));
    }
    if let Some(references) = payload.get("references") {
        metadata.insert("references".to_owned(), references.clone());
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

    fn adapter() -> EmailAdapter {
        EmailAdapter::new(EmailConfig::new(
            "smtp.example.com",
            587,
            "sbot",
            "pw",
            "SBOT <sbot@example.com>",
        ))
        .unwrap()
    }

    fn outbound(metadata: Value) -> OutboundMessage {
        OutboundMessage::new(WorkspaceId::new(), "thread-1", "reply body").with_metadata(metadata)
    }

    #[test]
    fn build_message_sets_reply_headers_from_reference_array() {
        let email = adapter()
            .build_message(&outbound(json!({
                "to": "Alice <alice@example.com>",
                "subject": "Re: Q3 budget",
                "in_reply_to": "<msg-1@example.com>",
                "references": ["<root@example.com>", "<msg-1@example.com>"]
            })))
            .unwrap();
        assert_eq!(
            email.headers().get_raw("In-Reply-To"),
            Some("<msg-1@example.com>")
        );
        assert_eq!(
            email.headers().get_raw("References"),
            Some("<root@example.com> <msg-1@example.com>")
        );
        assert_eq!(email.headers().get_raw("Subject"), Some("Re: Q3 budget"));
    }

    #[test]
    fn build_message_accepts_reference_string_alias() {
        let email = adapter()
            .build_message(&outbound(json!({
                "to": "alice@example.com",
                "references": " <root@example.com>  <msg-1@example.com> "
            })))
            .unwrap();
        assert_eq!(
            email.headers().get_raw("References"),
            Some("<root@example.com>  <msg-1@example.com>")
        );
        assert_eq!(email.headers().get_raw("In-Reply-To"), None);

        let without_references = adapter()
            .build_message(&outbound(json!({"to": "alice@example.com"})))
            .unwrap();
        assert_eq!(without_references.headers().get_raw("References"), None);
    }

    #[test]
    fn build_message_rejects_header_injection_and_bad_types() {
        let cases = [
            json!({"to": "alice@example.com", "in_reply_to": "<a>\r\nBcc: evil@example.com"}),
            json!({"to": "alice@example.com", "in_reply_to": "<a>\nBcc: evil@example.com"}),
            json!({"to": "alice@example.com", "references": ["<a>", "<b>\r\nBcc: evil@example.com"]}),
            json!({"to": "alice@example.com", "references": "<a>\r\nBcc: evil@example.com"}),
            json!({"to": "alice@example.com", "in_reply_to": 42}),
            json!({"to": "alice@example.com", "references": [1, 2]}),
            json!({"to": "alice@example.com", "references": {"id": "<a>"}}),
            json!({"to": "alice@example.com", "in_reply_to": "   "}),
            json!({"to": "alice@example.com", "subject": "hi\r\nBcc: evil@example.com"}),
        ];
        for metadata in cases {
            let error = adapter()
                .build_message(&outbound(metadata.clone()))
                .unwrap_err();
            assert!(
                matches!(error, ChannelError::Validation(_)),
                "expected validation error for {metadata}, got {error:?}"
            );
        }
    }

    #[test]
    fn build_message_rejects_oversized_references() {
        let metadata = json!({
            "to": "alice@example.com",
            "references": vec!["<a@example.com>"; 100],
        });
        assert!(matches!(
            adapter().build_message(&outbound(metadata)),
            Err(ChannelError::Validation(_))
        ));
    }

    #[tokio::test]
    async fn send_rejects_reply_header_injection_before_network() {
        let message = outbound(json!({
            "to": "alice@example.com",
            "in_reply_to": "<a>\r\nBcc: evil@example.com",
        }));
        assert!(matches!(
            adapter().send(message).await,
            Err(ChannelError::Validation(_))
        ));
    }

    #[test]
    fn render_draft_builds_threaded_message_without_smtp() {
        let draft = EmailDraft {
            to: "Alice <alice@example.com>".to_owned(),
            subject: "Re: Q3 budget".to_owned(),
            body: "Sounds good.".to_owned(),
            in_reply_to: Some("<msg-2@example.com>".to_owned()),
            references: vec![
                "<root@example.com>".to_owned(),
                "<msg-2@example.com>".to_owned(),
            ],
        };
        let email = adapter().render_draft(&draft).unwrap();
        assert_eq!(
            email.headers().get_raw("In-Reply-To"),
            Some("<msg-2@example.com>")
        );
        assert_eq!(
            email.headers().get_raw("References"),
            Some("<root@example.com> <msg-2@example.com>")
        );
        assert_eq!(email.headers().get_raw("Subject"), Some("Re: Q3 budget"));

        let wire = serde_json::to_string(&draft).unwrap();
        let restored: EmailDraft = serde_json::from_str(&wire).unwrap();
        assert_eq!(restored, draft);
    }

    #[test]
    fn render_draft_rejects_injection_and_empty_body() {
        let mut draft = EmailDraft::new("alice@example.com", "Re: x", "body");
        draft.in_reply_to = Some("<a>\r\nBcc: evil@example.com".to_owned());
        assert!(matches!(
            adapter().render_draft(&draft),
            Err(ChannelError::Validation(_))
        ));

        let mut draft = EmailDraft::new("alice@example.com", "Re: x", "  ");
        draft.references = vec!["<ok@example.com>".to_owned()];
        assert!(matches!(
            adapter().render_draft(&draft),
            Err(ChannelError::Validation(_))
        ));

        let draft = EmailDraft::new("not-an-email", "Re: x", "body");
        assert!(matches!(
            adapter().render_draft(&draft),
            Err(ChannelError::Validation(_))
        ));
    }

    fn inbound_event() -> SourceEvent {
        let mut event = SourceEvent::new("msg-2@example.com", "root@example.com", "Thanks");
        event.actor = Some("alice@example.com".to_owned());
        event.metadata = json!({
            "from": "Alice <alice@example.com>",
            "subject": "Q3 budget",
            "message_id": "msg-2@example.com",
            "in_reply_to": "msg-1@example.com",
            "references": ["root@example.com", "msg-1@example.com"],
        });
        event
    }

    #[test]
    fn build_reply_uses_inbound_metadata_and_reference_chain() {
        let draft = adapter()
            .build_reply(&inbound_event(), "Sounds good.")
            .unwrap();
        assert_eq!(draft.to, "Alice <alice@example.com>");
        assert_eq!(draft.subject, "Re: Q3 budget");
        assert_eq!(draft.body, "Sounds good.");
        assert_eq!(draft.in_reply_to.as_deref(), Some("msg-2@example.com"));
        assert_eq!(
            draft.references,
            vec![
                "root@example.com".to_owned(),
                "msg-1@example.com".to_owned(),
                "msg-2@example.com".to_owned()
            ]
        );

        let email = adapter().render_draft(&draft).unwrap();
        assert_eq!(
            email.headers().get_raw("References"),
            Some("root@example.com msg-1@example.com msg-2@example.com")
        );
    }

    #[test]
    fn build_reply_keeps_existing_prefix_and_falls_back_to_event_ids() {
        let mut event = SourceEvent::new("msg-9@example.com", "thread-9", "hi");
        event.actor = Some("alice@example.com".to_owned());
        event.metadata = json!({"subject": "RE: existing"});
        let draft = adapter().build_reply(&event, "body").unwrap();
        assert_eq!(draft.subject, "RE: existing");
        assert_eq!(draft.to, "alice@example.com");
        assert_eq!(draft.in_reply_to.as_deref(), Some("msg-9@example.com"));

        event.metadata = json!({});
        let draft = adapter().build_reply(&event, "body").unwrap();
        assert_eq!(draft.subject, "Re: SBOT thread thread-9");
    }

    #[test]
    fn build_reply_handles_missing_and_invalid_metadata() {
        let event = SourceEvent::new("msg-1@example.com", "thread-1", "hi");
        assert!(matches!(
            adapter().build_reply(&event, "body"),
            Err(ChannelError::Validation(_))
        ));

        let mut event = SourceEvent::new("msg-1@example.com", "thread-1", "hi");
        event.actor = Some("alice@example.com".to_owned());
        event.metadata = json!({"message_id": "<x>\r\nBcc: evil@example.com"});
        assert!(matches!(
            adapter().build_reply(&event, "body"),
            Err(ChannelError::Validation(_))
        ));

        let mut event = SourceEvent::new("msg-1@example.com", "thread-1", "hi");
        event.actor = Some("alice@example.com".to_owned());
        event.metadata = json!({"message_id": 42});
        assert!(matches!(
            adapter().build_reply(&event, "body"),
            Err(ChannelError::Validation(_))
        ));

        assert!(matches!(
            adapter().build_reply(&inbound_event(), "   "),
            Err(ChannelError::Validation(_))
        ));
    }

    #[test]
    fn parse_email_event_exposes_message_id_and_references_metadata() {
        let mut payload = fixture();
        payload["references"] = json!(["<root@example.com>"]);
        let event = parse_email_event(&payload).unwrap();
        assert_eq!(event.metadata["message_id"], "<abc@example.com>");
        assert_eq!(event.metadata["references"], json!(["<root@example.com>"]));
        let draft = adapter().build_reply(&event, "thanks").unwrap();
        assert_eq!(draft.in_reply_to.as_deref(), Some("<abc@example.com>"));
        assert_eq!(
            draft.references,
            vec![
                "<root@example.com>".to_owned(),
                "<abc@example.com>".to_owned()
            ]
        );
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
