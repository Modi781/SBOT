//! Inbound email over IMAP polling.
//!
//! A [`MailboxSource`] abstracts over the IMAP transport so the polling,
//! filtering, threading and deduplication logic can be tested without a
//! network. [`ImapMailbox`] is the production source: it connects on demand,
//! `EXAMINE`s the configured mailbox, searches `UNSEEN` messages, fetches
//! `RFC822` bodies and marks handled UIDs `\Seen` with
//! `UID STORE +FLAGS (\Seen)`. TLS uses rustls with the Mozilla root
//! store; a plain TCP connection is available for local test servers via
//! `use_tls = false`.
//!
//! Each operation is bounded by `request_timeout` and retried once with a
//! fresh connection after an IO failure. The poller never logs message bodies
//! or credentials: it logs counts, UIDs and error summaries only.
//!
//! Inbound rules are applied by the pure [`ImapConfig::accept_message`]
//! decision: self messages, denied senders (which override the allowlist),
//! non-allowlisted senders, subject allow/deny substrings and empty bodies are
//! rejected with a [`RejectReason`]. [`ImapConfig::evaluate_message`] also
//! classifies unparseable payloads.
//!
//! Malformed or filtered messages are skipped and logged by UID; their UIDs
//! are still marked seen so a poison message cannot pin the poller into
//! fetching it forever. With `read_only` (or `mark_seen = false`) the poller
//! never writes `\Seen` or any other flag back to the mailbox.

use std::collections::{HashSet, VecDeque};
use std::env;
use std::fmt;
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Context, Poll};
use std::time::Duration;

use async_imap::Session;
use async_imap::types::Uid;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use futures_util::TryStreamExt;
use mail_parser::{Message, MessageParser, PartKind};
use sbot_domain::Attachment;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio_util::sync::CancellationToken;

use crate::types::{ChannelError, ChannelHealth, SourceEvent};

pub const ENV_IMAP_HOST: &str = "SBOT_IMAP_HOST";
pub const ENV_IMAP_PORT: &str = "SBOT_IMAP_PORT";
pub const ENV_IMAP_USERNAME: &str = "SBOT_IMAP_USERNAME";
pub const ENV_IMAP_PASSWORD: &str = "SBOT_IMAP_PASSWORD";
pub const ENV_IMAP_MAILBOX: &str = "SBOT_IMAP_MAILBOX";
pub const ENV_IMAP_POLL_INTERVAL_SECS: &str = "SBOT_IMAP_POLL_INTERVAL_SECS";
pub const ENV_IMAP_ALLOWED_SENDERS: &str = "SBOT_IMAP_ALLOWED_SENDERS";
pub const ENV_IMAP_DENIED_SENDERS: &str = "SBOT_IMAP_DENIED_SENDERS";
pub const ENV_IMAP_SELF_ADDRESSES: &str = "SBOT_IMAP_SELF_ADDRESSES";
pub const ENV_IMAP_SUBJECT_ALLOW: &str = "SBOT_IMAP_SUBJECT_ALLOW";
pub const ENV_IMAP_SUBJECT_DENY: &str = "SBOT_IMAP_SUBJECT_DENY";
pub const ENV_IMAP_MARK_SEEN: &str = "SBOT_IMAP_MARK_SEEN";
pub const ENV_IMAP_READ_ONLY: &str = "SBOT_IMAP_READ_ONLY";

pub const DEFAULT_IMAP_PORT: u16 = 993;
pub const DEFAULT_IMAP_MAILBOX: &str = "INBOX";
pub const DEFAULT_IMAP_POLL_INTERVAL: Duration = Duration::from_secs(30);
pub const DEFAULT_IMAP_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
pub const DEFAULT_IMAP_MAX_MESSAGES_PER_POLL: usize = 50;
/// Bound on the in-process deduplication sets.
pub const MAX_SEEN_ENTRIES: usize = 10_000;

/// Why an inbound message was rejected by the IMAP rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RejectReason {
    /// The RFC 822 payload could not be parsed into a valid event.
    ParseFailure,
    /// The sender matches `self_addresses`.
    SelfSender,
    /// The sender matches `denied_senders`.
    DeniedSender,
    /// `allowed_senders` is non-empty and the sender is not in it.
    SenderNotAllowed,
    /// `subject_allow_contains` is non-empty and nothing matched.
    SubjectNotAllowed,
    /// The subject matched `subject_deny_contains`.
    SubjectDenied,
    /// The message has no non-empty text body.
    EmptyBody,
}

impl RejectReason {
    /// Stable short label for logs and tests.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::ParseFailure => "parse_failure",
            Self::SelfSender => "self_sender",
            Self::DeniedSender => "denied_sender",
            Self::SenderNotAllowed => "sender_not_allowed",
            Self::SubjectNotAllowed => "subject_not_allowed",
            Self::SubjectDenied => "subject_denied",
            Self::EmptyBody => "empty_body",
        }
    }
}

impl fmt::Display for RejectReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Result of applying the inbound filters to one message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InboundDecision {
    Accept,
    Reject(RejectReason),
}

impl InboundDecision {
    pub fn is_accept(&self) -> bool {
        matches!(self, Self::Accept)
    }

    pub fn reason(&self) -> Option<RejectReason> {
        match self {
            Self::Accept => None,
            Self::Reject(reason) => Some(*reason),
        }
    }
}

/// IMAP ingress settings.
#[derive(Clone)]
pub struct ImapConfig {
    pub host: String,
    pub port: u16,
    pub username: String,
    /// IMAP password. Never logged; redacted by `Debug`.
    pub password: String,
    pub mailbox: String,
    pub use_tls: bool,
    pub poll_interval: Duration,
    pub request_timeout: Duration,
    pub max_messages_per_poll: usize,
    /// Addresses belonging to the bot. Matching is case-insensitive and
    /// accepts either a bare address or `Name <address>`.
    pub self_addresses: Vec<String>,
    /// Permitted senders; empty means every sender is allowed.
    pub allowed_senders: Vec<String>,
    /// Rejected senders. Takes precedence over `allowed_senders`.
    pub denied_senders: Vec<String>,
    /// Case-insensitive subject substrings; when non-empty at least one must
    /// be present in the subject.
    pub subject_allow_contains: Vec<String>,
    /// Case-insensitive subject substrings that reject a message.
    pub subject_deny_contains: Vec<String>,
    /// Never write flags back to the mailbox. Implies `mark_seen = false`.
    pub read_only: bool,
    pub mark_seen: bool,
}

impl ImapConfig {
    /// Build a configuration with the documented defaults.
    pub fn new(
        host: impl Into<String>,
        username: impl Into<String>,
        password: impl Into<String>,
    ) -> Self {
        Self {
            host: host.into(),
            port: DEFAULT_IMAP_PORT,
            username: username.into(),
            password: password.into(),
            mailbox: DEFAULT_IMAP_MAILBOX.to_owned(),
            use_tls: true,
            poll_interval: DEFAULT_IMAP_POLL_INTERVAL,
            request_timeout: DEFAULT_IMAP_REQUEST_TIMEOUT,
            max_messages_per_poll: DEFAULT_IMAP_MAX_MESSAGES_PER_POLL,
            self_addresses: Vec::new(),
            allowed_senders: Vec::new(),
            denied_senders: Vec::new(),
            subject_allow_contains: Vec::new(),
            subject_deny_contains: Vec::new(),
            read_only: false,
            mark_seen: true,
        }
    }

    /// Read the `SBOT_IMAP_*` environment variables.
    ///
    /// `SBOT_IMAP_HOST`, `SBOT_IMAP_USERNAME` and `SBOT_IMAP_PASSWORD` are
    /// required. Errors name the offending variable and never include secret
    /// values.
    pub fn from_env() -> Result<Self, ChannelError> {
        let host = required_env(ENV_IMAP_HOST)?;
        let username = required_env(ENV_IMAP_USERNAME)?;
        let password = required_env(ENV_IMAP_PASSWORD)?;
        let port = optional_parse(ENV_IMAP_PORT, DEFAULT_IMAP_PORT)?;
        let mailbox =
            optional_env(ENV_IMAP_MAILBOX).unwrap_or_else(|| DEFAULT_IMAP_MAILBOX.to_owned());
        let poll_secs: u64 = optional_parse(
            ENV_IMAP_POLL_INTERVAL_SECS,
            DEFAULT_IMAP_POLL_INTERVAL.as_secs(),
        )?;
        let mark_seen = match optional_env(ENV_IMAP_MARK_SEEN) {
            None => true,
            Some(raw) => parse_bool(ENV_IMAP_MARK_SEEN, &raw)?,
        };
        let read_only = match optional_env(ENV_IMAP_READ_ONLY) {
            None => false,
            Some(raw) => parse_bool(ENV_IMAP_READ_ONLY, &raw)?,
        };
        Ok(Self {
            host,
            port,
            username,
            password,
            mailbox,
            use_tls: true,
            poll_interval: Duration::from_secs(poll_secs),
            request_timeout: DEFAULT_IMAP_REQUEST_TIMEOUT,
            max_messages_per_poll: DEFAULT_IMAP_MAX_MESSAGES_PER_POLL,
            self_addresses: optional_list(ENV_IMAP_SELF_ADDRESSES),
            allowed_senders: optional_list(ENV_IMAP_ALLOWED_SENDERS),
            denied_senders: optional_list(ENV_IMAP_DENIED_SENDERS),
            subject_allow_contains: optional_list(ENV_IMAP_SUBJECT_ALLOW),
            subject_deny_contains: optional_list(ENV_IMAP_SUBJECT_DENY),
            read_only,
            mark_seen,
        })
    }

    /// Whether the poller may write `\Seen` flags back to the mailbox.
    ///
    /// Read-only mode always wins, even when `mark_seen` is true.
    pub fn effective_mark_seen(&self) -> bool {
        self.mark_seen && !self.read_only
    }

    /// Pure inbound filter decision for one parsed message.
    ///
    /// `from_address` accepts a bare address or `Name <address>`. Checks run
    /// in this order: self, denied, allowlist, subject allowlist, subject
    /// denylist, empty body. The first failing check determines the reason.
    pub fn accept_message(
        &self,
        from_address: Option<&str>,
        subject: &str,
        text: &str,
    ) -> InboundDecision {
        if from_address.is_some_and(|address| address_matches(address, &self.self_addresses)) {
            return InboundDecision::Reject(RejectReason::SelfSender);
        }
        if from_address.is_some_and(|address| address_matches(address, &self.denied_senders)) {
            return InboundDecision::Reject(RejectReason::DeniedSender);
        }
        if !self.allowed_senders.is_empty()
            && !from_address.is_some_and(|address| address_matches(address, &self.allowed_senders))
        {
            return InboundDecision::Reject(RejectReason::SenderNotAllowed);
        }
        if !self.subject_allow_contains.is_empty()
            && !contains_any(subject, &self.subject_allow_contains)
        {
            return InboundDecision::Reject(RejectReason::SubjectNotAllowed);
        }
        if contains_any(subject, &self.subject_deny_contains) {
            return InboundDecision::Reject(RejectReason::SubjectDenied);
        }
        if text.trim().is_empty() {
            return InboundDecision::Reject(RejectReason::EmptyBody);
        }
        InboundDecision::Accept
    }

    /// Parse one raw RFC 822 message and apply [`Self::accept_message`],
    /// including the parse-failure case. Pure; no I/O.
    pub fn evaluate_message(&self, raw: &RawMessage) -> InboundDecision {
        match parse_message(raw) {
            Ok(message) => self.decision_for(&message),
            Err(reason) => InboundDecision::Reject(reason),
        }
    }

    fn decision_for(&self, message: &Message<'_>) -> InboundDecision {
        let from_address = sender_address(message);
        self.accept_message(
            from_address.as_deref(),
            message.subject().unwrap_or_default().trim(),
            &message_text(message),
        )
    }

    /// Reject unusable settings before any connection attempt.
    pub fn validate(&self) -> Result<(), ChannelError> {
        if self.host.trim().is_empty() {
            return Err(ChannelError::Config(
                "IMAP host must not be empty".to_owned(),
            ));
        }
        if self.port == 0 {
            return Err(ChannelError::Config(
                "IMAP port must be greater than zero".to_owned(),
            ));
        }
        if self.username.trim().is_empty() {
            return Err(ChannelError::Config(
                "IMAP username must not be empty".to_owned(),
            ));
        }
        if self.password.is_empty() {
            return Err(ChannelError::Config(
                "IMAP password must not be empty".to_owned(),
            ));
        }
        if self.mailbox.trim().is_empty() {
            return Err(ChannelError::Config(
                "IMAP mailbox must not be empty".to_owned(),
            ));
        }
        if self.poll_interval.is_zero() {
            return Err(ChannelError::Config(
                "IMAP poll interval must be greater than zero".to_owned(),
            ));
        }
        if self.request_timeout.is_zero() {
            return Err(ChannelError::Config(
                "IMAP request timeout must be greater than zero".to_owned(),
            ));
        }
        if self.max_messages_per_poll == 0 {
            return Err(ChannelError::Config(
                "IMAP max_messages_per_poll must be greater than zero".to_owned(),
            ));
        }
        Ok(())
    }
}

impl fmt::Debug for ImapConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ImapConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("username", &self.username)
            .field("password", &"<redacted>")
            .field("mailbox", &self.mailbox)
            .field("use_tls", &self.use_tls)
            .field("poll_interval", &self.poll_interval)
            .field("request_timeout", &self.request_timeout)
            .field("max_messages_per_poll", &self.max_messages_per_poll)
            .field("self_addresses", &self.self_addresses)
            .field("allowed_senders", &self.allowed_senders)
            .field("denied_senders", &self.denied_senders)
            .field("subject_allow_contains", &self.subject_allow_contains)
            .field("subject_deny_contains", &self.subject_deny_contains)
            .field("read_only", &self.read_only)
            .field("mark_seen", &self.mark_seen)
            .field("effective_mark_seen", &self.effective_mark_seen())
            .finish()
    }
}

fn required_env(name: &str) -> Result<String, ChannelError> {
    optional_env(name).ok_or_else(|| ChannelError::Config(format!("{name} is not set")))
}

fn optional_env(name: &str) -> Option<String> {
    match env::var(name) {
        Ok(value) if !value.trim().is_empty() => Some(value),
        _ => None,
    }
}

fn optional_parse<T>(name: &str, default: T) -> Result<T, ChannelError>
where
    T: std::str::FromStr,
{
    match env::var(name) {
        Ok(raw) => raw
            .trim()
            .parse::<T>()
            .map_err(|_| ChannelError::Config(format!("{name} is not valid"))),
        Err(env::VarError::NotPresent) => Ok(default),
        Err(env::VarError::NotUnicode(_)) => {
            Err(ChannelError::Config(format!("{name} is not valid Unicode")))
        }
    }
}

fn optional_list(name: &str) -> Vec<String> {
    optional_env(name)
        .map(|raw| {
            raw.split(',')
                .map(str::trim)
                .filter(|item| !item.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn parse_bool(name: &str, raw: &str) -> Result<bool, ChannelError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Ok(true),
        "false" | "0" | "no" | "off" => Ok(false),
        _ => Err(ChannelError::Config(format!(
            "{name} must be true or false"
        ))),
    }
}

/// A message fetched from a mailbox, still in RFC 822 wire form.
#[derive(Clone)]
pub struct RawMessage {
    /// IMAP UID, stable within one UIDVALIDITY window.
    pub uid: String,
    pub raw: Vec<u8>,
}

impl fmt::Debug for RawMessage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RawMessage")
            .field("uid", &self.uid)
            .field("raw_len", &self.raw.len())
            .finish()
    }
}

/// Minimal mailbox transport used by [`EmailPoller`].
#[async_trait]
pub trait MailboxSource: Send + Sync {
    /// Return at most `limit` unseen messages.
    async fn fetch_unseen(&self, limit: usize) -> Result<Vec<RawMessage>, ChannelError>;
    /// Mark the given UIDs `\Seen`.
    async fn mark_seen(&self, ids: &[String]) -> Result<(), ChannelError>;
}

/// Production [`MailboxSource`] backed by IMAP over TCP or rustls.
#[derive(Clone)]
pub struct ImapMailbox {
    config: ImapConfig,
}

impl ImapMailbox {
    pub fn new(config: ImapConfig) -> Result<Self, ChannelError> {
        config.validate()?;
        Ok(Self { config })
    }

    /// The only configuration exposed for logging is non-secret metadata.
    pub fn mailbox_name(&self) -> &str {
        &self.config.mailbox
    }

    async fn connect(&self) -> Result<Session<MailStream>, ChannelError> {
        let tcp = TcpStream::connect((self.config.host.as_str(), self.config.port))
            .await
            .map_err(|error| {
                ChannelError::Transport(format!(
                    "IMAP connect to {}:{} failed: {error}",
                    self.config.host, self.config.port
                ))
            })?;
        let stream = if self.config.use_tls {
            MailStream::Tls(Box::new(self.tls_connect(tcp).await?))
        } else {
            MailStream::Plain(tcp)
        };

        let client = async_imap::Client::new(stream);
        let mut session = client
            .login(&self.config.username, &self.config.password)
            .await
            .map_err(|(error, _)| {
                ChannelError::Authentication(format!("IMAP login failed: {error}"))
            })?;
        session
            .examine(&self.config.mailbox)
            .await
            .map_err(|error| imap_error("EXAMINE mailbox", error))?;
        Ok(session)
    }

    async fn tls_connect(
        &self,
        tcp: TcpStream,
    ) -> Result<tokio_rustls::client::TlsStream<TcpStream>, ChannelError> {
        let roots = rustls::RootCertStore {
            roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
        };
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let tls_config = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|error| {
                ChannelError::Config(format!("failed to configure IMAP TLS: {error}"))
            })?
            .with_root_certificates(roots)
            .with_no_client_auth();
        let connector = tokio_rustls::TlsConnector::from(Arc::new(tls_config));
        let server_name = rustls::pki_types::ServerName::try_from(self.config.host.clone())
            .map_err(|_| {
                ChannelError::Config("IMAP host is not a valid TLS server name".to_owned())
            })?;
        connector
            .connect(server_name, tcp)
            .await
            .map_err(|error| ChannelError::Transport(format!("IMAP TLS handshake failed: {error}")))
    }

    async fn with_timeout<T>(
        &self,
        operation: &'static str,
        future: impl Future<Output = Result<T, ChannelError>>,
    ) -> Result<T, ChannelError> {
        match tokio::time::timeout(self.config.request_timeout, future).await {
            Ok(result) => result,
            Err(_) => Err(ChannelError::Transport(format!(
                "IMAP {operation} timed out after {:?}",
                self.config.request_timeout
            ))),
        }
    }

    async fn fetch_once(&self, limit: usize) -> Result<Vec<RawMessage>, ChannelError> {
        self.with_timeout("fetch", async {
            let mut session = self.connect().await?;
            let mut uids: Vec<Uid> = session
                .uid_search("UNSEEN")
                .await
                .map_err(|error| imap_error("UID SEARCH UNSEEN", error))?
                .into_iter()
                .collect();
            uids.sort_unstable();
            uids.truncate(limit);
            if uids.is_empty() {
                let _ = session.logout().await;
                return Ok(Vec::new());
            }

            let set = uids
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(",");
            let mut messages = Vec::new();
            {
                let fetches = session
                    .uid_fetch(&set, "RFC822")
                    .await
                    .map_err(|error| imap_error("UID FETCH", error))?;
                let mut stream = fetches;
                while let Some(fetch) = stream
                    .try_next()
                    .await
                    .map_err(|error| imap_error("UID FETCH response", error))?
                {
                    if let (Some(uid), Some(body)) = (fetch.uid, fetch.body()) {
                        messages.push(RawMessage {
                            uid: uid.to_string(),
                            raw: body.to_vec(),
                        });
                    }
                }
            }
            let _ = session.logout().await;
            Ok(messages)
        })
        .await
    }

    async fn mark_seen_once(&self, set: &str) -> Result<(), ChannelError> {
        let set = set.to_owned();
        self.with_timeout("mark seen", async move {
            let mut session = self.connect().await?;
            {
                let updates = session
                    .uid_store(&set, "+FLAGS (\\Seen)")
                    .await
                    .map_err(|error| imap_error("UID STORE \\Seen", error))?;
                let _: Vec<_> = updates
                    .try_collect()
                    .await
                    .map_err(|error| imap_error("UID STORE response", error))?;
            }
            let _ = session.logout().await;
            Ok(())
        })
        .await
    }
}

#[async_trait]
impl MailboxSource for ImapMailbox {
    async fn fetch_unseen(&self, limit: usize) -> Result<Vec<RawMessage>, ChannelError> {
        if limit == 0 {
            return Err(ChannelError::Validation(
                "IMAP fetch limit must be greater than zero".to_owned(),
            ));
        }
        match self.fetch_once(limit).await {
            Err(error) if is_retryable(&error) => {
                tracing::warn!(error = %error, "IMAP fetch failed; reconnecting once");
                self.fetch_once(limit).await
            }
            result => result,
        }
    }

    async fn mark_seen(&self, ids: &[String]) -> Result<(), ChannelError> {
        if self.config.read_only {
            return Ok(());
        }
        if ids.is_empty() {
            return Ok(());
        }
        let mut uids = Vec::with_capacity(ids.len());
        for id in ids {
            let uid = id.trim();
            if uid.is_empty() {
                continue;
            }
            if !uid.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(ChannelError::Validation(
                    "IMAP UIDs must be decimal numbers".to_owned(),
                ));
            }
            uids.push(uid);
        }
        if uids.is_empty() {
            return Ok(());
        }
        uids.sort_unstable();
        uids.dedup();
        let set = uids.join(",");
        match self.mark_seen_once(&set).await {
            Err(error) if is_retryable(&error) => {
                tracing::warn!(error = %error, "IMAP mark-seen failed; reconnecting once");
                self.mark_seen_once(&set).await
            }
            result => result,
        }
    }
}

fn is_retryable(error: &ChannelError) -> bool {
    matches!(error, ChannelError::Transport(_))
}

fn imap_error(operation: &str, error: async_imap::error::Error) -> ChannelError {
    match error {
        async_imap::error::Error::Io(_) | async_imap::error::Error::ConnectionLost => {
            ChannelError::Transport(format!("IMAP {operation} failed: {error}"))
        }
        async_imap::error::Error::Parse(_) | async_imap::error::Error::Validate(_) => {
            ChannelError::Parse(format!("IMAP {operation} failed: {error}"))
        }
        _ => ChannelError::Transport(format!("IMAP {operation} failed: {error}")),
    }
}

/// A socket that is either plain TCP or TLS, as required by `async-imap`.
enum MailStream {
    Plain(TcpStream),
    Tls(Box<tokio_rustls::client::TlsStream<TcpStream>>),
}

impl fmt::Debug for MailStream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Plain(_) => f.write_str("MailStream::Plain"),
            Self::Tls(_) => f.write_str("MailStream::Tls"),
        }
    }
}

impl AsyncRead for MailStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        match &mut *self {
            Self::Plain(stream) => Pin::new(stream).poll_read(cx, buf),
            Self::Tls(stream) => Pin::new(stream.as_mut()).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for MailStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        match &mut *self {
            Self::Plain(stream) => Pin::new(stream).poll_write(cx, buf),
            Self::Tls(stream) => Pin::new(stream.as_mut()).poll_write(cx, buf),
        }
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match &mut *self {
            Self::Plain(stream) => Pin::new(stream).poll_flush(cx),
            Self::Tls(stream) => Pin::new(stream.as_mut()).poll_flush(cx),
        }
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match &mut *self {
            Self::Plain(stream) => Pin::new(stream).poll_shutdown(cx),
            Self::Tls(stream) => Pin::new(stream.as_mut()).poll_shutdown(cx),
        }
    }
}

/// Bounded least-recently-inserted set used for UID and message dedupe.
#[derive(Debug, Default)]
struct SeenSet {
    members: HashSet<String>,
    order: VecDeque<String>,
}

impl SeenSet {
    /// Returns `true` when the value was not present before.
    fn insert(&mut self, value: impl Into<String>) -> bool {
        let value = value.into();
        if self.members.contains(&value) {
            return false;
        }
        self.members.insert(value.clone());
        self.order.push_back(value);
        while self.order.len() > MAX_SEEN_ENTRIES {
            if let Some(oldest) = self.order.pop_front() {
                self.members.remove(&oldest);
            }
        }
        true
    }
}

#[derive(Debug, Default)]
struct HealthState {
    last_error: Option<String>,
    last_poll: Option<DateTime<Utc>>,
    last_fetched: usize,
    last_emitted: usize,
    polls: u64,
}

/// Polls an IMAP mailbox and converts unseen mail into [`SourceEvent`]s.
pub struct EmailPoller {
    config: ImapConfig,
    source: Arc<dyn MailboxSource>,
    seen_external: SeenSet,
    seen_uids: SeenSet,
    health: Mutex<HealthState>,
}

impl EmailPoller {
    pub fn new(config: ImapConfig, source: Arc<dyn MailboxSource>) -> Result<Self, ChannelError> {
        config.validate()?;
        Ok(Self {
            config,
            source,
            seen_external: SeenSet::default(),
            seen_uids: SeenSet::default(),
            health: Mutex::new(HealthState::default()),
        })
    }

    pub fn config(&self) -> &ImapConfig {
        &self.config
    }

    fn health_state(&self) -> MutexGuard<'_, HealthState> {
        self.health
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Fetch unseen mail and return the events that passed filtering.
    ///
    /// Unparseable or empty messages are skipped; a failure to mark messages
    /// seen is recorded in [`EmailPoller::health`] but does not discard the
    /// events already parsed.
    pub async fn poll_once(&mut self) -> Result<Vec<SourceEvent>, ChannelError> {
        let fetched = match self
            .source
            .fetch_unseen(self.config.max_messages_per_poll)
            .await
        {
            Ok(fetched) => fetched,
            Err(error) => {
                let mut health = self.health_state();
                health.last_poll = Some(Utc::now());
                health.last_error = Some(error.to_string());
                health.last_fetched = 0;
                health.last_emitted = 0;
                return Err(error);
            }
        };

        let mut events = Vec::new();
        let mut uids = Vec::with_capacity(fetched.len());
        for raw in &fetched {
            let uid = raw.uid.trim();
            if uid.is_empty() {
                tracing::warn!("IMAP source returned a message without a UID; skipping");
                continue;
            }
            uids.push(uid.to_owned());
            if !self.seen_uids.insert(uid.to_owned()) {
                tracing::debug!(uid = %uid, "IMAP duplicate UID skipped");
                continue;
            }
            let event = match parse_raw_message(raw, &self.config) {
                Ok(event) => event,
                Err(reason) => {
                    tracing::warn!(
                        uid = %uid,
                        reason = reason.as_str(),
                        "IMAP message skipped"
                    );
                    continue;
                }
            };
            if !self.seen_external.insert(event.external_id.clone()) {
                tracing::debug!(
                    uid = %uid,
                    external_id = %event.external_id,
                    "IMAP duplicate message skipped"
                );
                continue;
            }
            events.push(event);
        }

        uids.sort_unstable();
        uids.dedup();
        let mark_error = if self.config.effective_mark_seen() && !uids.is_empty() {
            match self.source.mark_seen(&uids).await {
                Ok(()) => None,
                Err(error) => {
                    tracing::warn!(
                        count = uids.len(),
                        error = %error,
                        "IMAP failed to mark fetched messages seen"
                    );
                    Some(error)
                }
            }
        } else {
            None
        };

        let mut health = self.health_state();
        health.polls += 1;
        health.last_poll = Some(Utc::now());
        health.last_fetched = fetched.len();
        health.last_emitted = events.len();
        health.last_error = mark_error.as_ref().map(ToString::to_string);
        drop(health);
        Ok(events)
    }

    /// Poll forever, delivering each event sequentially to `on_event`.
    ///
    /// Returns `Ok(())` when `cancel` fires and `Err` on a fatal
    /// configuration error. Transient transport errors are logged and retried
    /// after `poll_interval`; callback errors are logged and do not stop the
    /// loop.
    pub async fn run<F, Fut>(
        mut self,
        cancel: CancellationToken,
        mut on_event: F,
    ) -> Result<(), ChannelError>
    where
        F: FnMut(SourceEvent) -> Fut,
        Fut: Future<Output = Result<(), ChannelError>>,
    {
        loop {
            if cancel.is_cancelled() {
                return Ok(());
            }
            match self.poll_once().await {
                Ok(events) => {
                    tracing::info!(count = events.len(), "IMAP poll completed");
                    for event in events {
                        if cancel.is_cancelled() {
                            return Ok(());
                        }
                        if let Err(error) = on_event(event).await {
                            tracing::warn!(error = %error, "IMAP event callback failed");
                        }
                    }
                }
                Err(error) if matches!(error, ChannelError::Config(_)) => return Err(error),
                Err(error) => {
                    tracing::warn!(error = %error, "IMAP poll failed; will retry");
                }
            }
            tokio::select! {
                _ = cancel.cancelled() => return Ok(()),
                _ = tokio::time::sleep(self.config.poll_interval) => {}
            }
        }
    }

    /// Last poll summary. Never includes message bodies or credentials.
    pub fn health(&self) -> ChannelHealth {
        let health = self.health_state();
        let target = format!(
            "IMAP {}:{} mailbox {}",
            self.config.host, self.config.port, self.config.mailbox
        );
        match &health.last_error {
            Some(error) => ChannelHealth::unhealthy(format!("{target}: last poll failed: {error}")),
            None => {
                let last_poll = health
                    .last_poll
                    .map(|at| at.to_rfc3339())
                    .unwrap_or_else(|| "never".to_owned());
                ChannelHealth::healthy(format!(
                    "{target}: {} poll(s), {} fetched/{} emitted last poll, last poll {last_poll}",
                    health.polls, health.last_fetched, health.last_emitted
                ))
            }
        }
    }
}

fn parse_message(raw: &RawMessage) -> Result<Message<'_>, RejectReason> {
    MessageParser::new()
        .parse(raw.raw.as_slice())
        .ok_or(RejectReason::ParseFailure)
}

/// Convert one RFC 822 message into an event.
///
/// Returns the [`RejectReason`] when the message is filtered or malformed;
/// the caller logs the reason and continues.
fn parse_raw_message(raw: &RawMessage, config: &ImapConfig) -> Result<SourceEvent, RejectReason> {
    let message = parse_message(raw)?;
    let decision = config.decision_for(&message);
    if let InboundDecision::Reject(reason) = decision {
        tracing::debug!(uid = %raw.uid, reason = reason.as_str(), "IMAP message filtered");
        return Err(reason);
    }

    let from_address = sender_address(&message);
    let from_display = sender_display(&message);
    let subject = message.subject().unwrap_or_default().trim().to_owned();
    let text = message_text(&message);

    let message_id = message.message_id().map(str::to_owned);
    let in_reply_to = message
        .in_reply_to()
        .and_then(|list| list.first().map(str::to_owned));
    let references: Vec<String> = message
        .references()
        .map(|list| list.iter().map(str::to_owned).collect())
        .unwrap_or_default();
    let thread_external_id = references
        .first()
        .cloned()
        .or_else(|| in_reply_to.clone())
        .or_else(|| message_id.clone())
        .unwrap_or_else(|| stable_subject_thread(&subject, from_display.as_deref().unwrap_or("")));
    let external_id = message_id
        .clone()
        .unwrap_or_else(|| format!("imap:{}", raw.uid));

    let received_at = message
        .date()
        .and_then(|date| DateTime::parse_from_rfc3339(&date.to_rfc3339()).ok())
        .map(|date| date.with_timezone(&Utc))
        .unwrap_or_else(Utc::now);
    let to = mailbox_addresses(&message);

    let mut metadata = Map::new();
    metadata.insert("source".to_owned(), json!("imap"));
    if let Some(message_id) = &message_id {
        metadata.insert("message_id".to_owned(), json!(message_id));
    }
    metadata.insert("subject".to_owned(), json!(subject));
    metadata.insert("from".to_owned(), json!(from_display.unwrap_or_default()));
    metadata.insert("to".to_owned(), json!(to));
    metadata.insert("date".to_owned(), json!(received_at.to_rfc3339()));
    metadata.insert("uid".to_owned(), json!(raw.uid));
    metadata.insert(
        "in_reply_to".to_owned(),
        json!(in_reply_to.unwrap_or_default()),
    );
    metadata.insert("references".to_owned(), json!(references));

    let attachments = message
        .attachments()
        .enumerate()
        .map(|(index, part)| {
            let name = part
                .attachment_name()
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("attachment-{index}"));
            let mime = part.content_type().map(|content_type| {
                content_type.subtype().map_or_else(
                    || content_type.ctype().to_owned(),
                    |subtype| format!("{}/{}", content_type.ctype(), subtype),
                )
            });
            Attachment {
                uri: format!("imap:{}/attachment/{index}", raw.uid),
                name,
                mime,
            }
        })
        .collect();

    let event = SourceEvent {
        external_id,
        thread_external_id,
        actor: from_address,
        text,
        attachments,
        metadata: Value::Object(metadata),
        received_at,
    };
    event.validate().map_err(|_| RejectReason::ParseFailure)?;
    Ok(event)
}

fn sender_address(message: &Message<'_>) -> Option<String> {
    message
        .from()
        .and_then(|list| list.first())
        .and_then(|mailbox| mailbox.address())
        .map(str::to_owned)
}

fn sender_display(message: &Message<'_>) -> Option<String> {
    message.from().and_then(|list| list.first()).map(|mailbox| {
        match (mailbox.name(), mailbox.address()) {
            (Some(name), Some(address)) => format!("{name} <{address}>"),
            (Some(name), None) => name.to_owned(),
            (None, Some(address)) => address.to_owned(),
            (None, None) => String::new(),
        }
    })
}

fn mailbox_addresses(message: &Message<'_>) -> String {
    let mut addresses = Vec::new();
    if let Some(to) = message.to() {
        for mailbox in to.mailboxes() {
            if let Some(address) = mailbox.address() {
                addresses.push(address.to_owned());
            }
        }
    }
    addresses.join(", ")
}

fn normalize_address(value: &str) -> String {
    let value = value.trim();
    let lower = value.to_ascii_lowercase();
    if let (Some(start), Some(end)) = (lower.find('<'), lower.rfind('>'))
        && end > start
    {
        return lower[start + 1..end].trim().to_owned();
    }
    lower
}

fn address_matches(address: &str, candidates: &[String]) -> bool {
    let address = normalize_address(address);
    !address.is_empty()
        && candidates
            .iter()
            .any(|candidate| normalize_address(candidate) == address)
}

/// Case-insensitive substring match; empty needles never match.
fn contains_any(haystack: &str, needles: &[String]) -> bool {
    if needles.is_empty() {
        return false;
    }
    let haystack = haystack.to_lowercase();
    needles.iter().any(|needle| {
        let needle = needle.trim();
        !needle.is_empty() && haystack.contains(&needle.to_lowercase())
    })
}

fn stable_subject_thread(subject: &str, from: &str) -> String {
    let digest = Sha256::digest(format!("{subject}\n{from}").as_bytes());
    let hash = hex::encode(digest);
    format!("subject-{}", &hash[..16])
}

/// Prefer `text/plain`; fall back to HTML with tags and entities removed.
fn message_text(message: &Message<'_>) -> String {
    let mut text = String::new();
    for part in message
        .text_body()
        .filter(|part| matches!(part.kind(), PartKind::Text))
    {
        if let Some(value) = part.text() {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(value.trim_end());
        }
    }
    if !text.trim().is_empty() {
        return text.trim().to_owned();
    }

    let mut html = String::new();
    for part in message
        .html_body()
        .filter(|part| matches!(part.kind(), PartKind::Html))
    {
        if let Some(value) = part.text() {
            if !html.is_empty() {
                html.push('\n');
            }
            html.push_str(&value);
        }
    }
    strip_html(&html)
}

/// Small tag stripper for HTML-only mail; not a full HTML parser.
fn strip_html(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find('<') {
        output.push_str(&rest[..start]);
        let after = &rest[start..];
        let lower = after.to_ascii_lowercase();
        if lower.starts_with("<script") || lower.starts_with("<style") {
            let closing = if lower.starts_with("<script") {
                "</script"
            } else {
                "</style"
            };
            if let Some(close) = lower.find(closing)
                && let Some(end) = lower[close..].find('>')
            {
                rest = &rest[start + close + end + 1..];
                continue;
            }
            break;
        }
        if let Some(end) = after.find('>') {
            output.push(' ');
            rest = &after[end + 1..];
        } else {
            break;
        }
    }
    output.push_str(rest);
    let decoded = output
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'");
    collapse_whitespace(&decoded)
}

fn collapse_whitespace(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut pending_space = false;
    for ch in input.chars() {
        if ch.is_whitespace() {
            pending_space = !output.is_empty();
        } else {
            if pending_space {
                output.push(' ');
                pending_space = false;
            }
            output.push(ch);
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_debug_redacts_password() {
        let config = ImapConfig::new("imap.example.com", "bot@example.com", "super-secret");
        let debug = format!("{config:?}");
        assert!(!debug.contains("super-secret"));
        assert!(debug.contains("<redacted>"));
    }

    #[test]
    fn config_defaults_match_plan() {
        let config = ImapConfig::new("imap.example.com", "bot@example.com", "pw");
        assert_eq!(config.port, 993);
        assert_eq!(config.mailbox, "INBOX");
        assert!(config.use_tls);
        assert_eq!(config.poll_interval, Duration::from_secs(30));
        assert_eq!(config.request_timeout, Duration::from_secs(30));
        assert_eq!(config.max_messages_per_poll, 50);
        assert!(config.mark_seen);
        assert!(config.denied_senders.is_empty());
        assert!(config.subject_allow_contains.is_empty());
        assert!(config.subject_deny_contains.is_empty());
        assert!(!config.read_only);
        assert!(config.effective_mark_seen());
    }

    #[test]
    fn read_only_forces_no_mark_seen_and_is_explicit_in_debug() {
        let mut config = ImapConfig::new("imap.example.com", "bot@example.com", "pw");
        assert!(config.mark_seen);
        config.read_only = true;
        assert!(!config.effective_mark_seen());
        let debug = format!("{config:?}");
        assert!(debug.contains("read_only: true"));
        assert!(debug.contains("effective_mark_seen: false"));
    }

    #[test]
    fn accept_message_applies_rules_in_documented_order() {
        let mut config = ImapConfig::new("imap.example.com", "bot@example.com", "pw");
        assert_eq!(
            config.accept_message(Some("alice@example.com"), "hello", "body"),
            InboundDecision::Accept
        );
        assert_eq!(
            config.accept_message(Some("alice@example.com"), "hello", "   "),
            InboundDecision::Reject(RejectReason::EmptyBody)
        );

        config.self_addresses = vec!["bot@example.com".to_owned()];
        assert_eq!(
            config.accept_message(Some("Bot <BOT@example.com>"), "hello", "body"),
            InboundDecision::Reject(RejectReason::SelfSender)
        );

        config.denied_senders = vec!["eve@example.com".to_owned()];
        config.allowed_senders = vec!["eve@example.com".to_owned()];
        assert_eq!(
            config.accept_message(Some("eve@example.com"), "hello", "body"),
            InboundDecision::Reject(RejectReason::DeniedSender)
        );

        config.allowed_senders = vec!["alice@example.com".to_owned()];
        assert_eq!(
            config.accept_message(Some("bob@example.com"), "hello", "body"),
            InboundDecision::Reject(RejectReason::SenderNotAllowed)
        );
        assert_eq!(
            config.accept_message(None, "hello", "body"),
            InboundDecision::Reject(RejectReason::SenderNotAllowed)
        );

        config.subject_allow_contains = vec!["budget".to_owned(), "Invoice".to_owned()];
        assert_eq!(
            config.accept_message(Some("alice@example.com"), "Q3 BUDGET review", "body"),
            InboundDecision::Accept
        );
        assert_eq!(
            config.accept_message(Some("alice@example.com"), "lunch", "body"),
            InboundDecision::Reject(RejectReason::SubjectNotAllowed)
        );

        config.subject_deny_contains = vec!["spam".to_owned()];
        assert_eq!(
            config.accept_message(Some("alice@example.com"), "budget spam", "body"),
            InboundDecision::Reject(RejectReason::SubjectDenied)
        );
    }

    #[test]
    fn evaluate_message_reports_parse_failure_and_filter_reasons() {
        let config = ImapConfig::new("imap.example.com", "bot@example.com", "pw");
        let empty = RawMessage {
            uid: "1".to_owned(),
            raw: Vec::new(),
        };
        assert_eq!(
            config.evaluate_message(&empty),
            InboundDecision::Reject(RejectReason::ParseFailure)
        );

        let message = RawMessage {
            uid: "2".to_owned(),
            raw: b"From: Alice <alice@example.com>\r\nSubject: hi\r\n\r\nbody\r\n".to_vec(),
        };
        assert_eq!(config.evaluate_message(&message), InboundDecision::Accept);
    }

    #[test]
    fn subject_substring_matching_is_case_insensitive_and_ignores_empty_needles() {
        assert!(contains_any("Quarterly BUDGET", &["budget".to_owned()]));
        assert!(!contains_any("Quarterly budget", &["invoice".to_owned()]));
        assert!(!contains_any("anything", &["".to_owned(), "  ".to_owned()]));
        assert!(!contains_any("anything", &[]));
    }

    #[test]
    fn validates_bad_settings() {
        let mut config = ImapConfig::new("imap.example.com", "bot@example.com", "pw");
        config.port = 0;
        assert!(matches!(config.validate(), Err(ChannelError::Config(_))));
        config.port = 993;
        config.max_messages_per_poll = 0;
        assert!(matches!(config.validate(), Err(ChannelError::Config(_))));
        config.max_messages_per_poll = 1;
        config.poll_interval = Duration::ZERO;
        assert!(matches!(config.validate(), Err(ChannelError::Config(_))));
    }

    #[test]
    fn seen_set_is_bounded_and_deduplicates() {
        let mut seen = SeenSet::default();
        assert!(seen.insert("a"));
        assert!(!seen.insert("a"));
        for index in 0..MAX_SEEN_ENTRIES {
            seen.insert(format!("{index}"));
        }
        assert!(seen.members.len() <= MAX_SEEN_ENTRIES);
        assert!(seen.order.len() <= MAX_SEEN_ENTRIES);
    }

    #[test]
    fn html_strip_removes_tags_scripts_and_entities() {
        let text = strip_html(
            "<html><style>p{}</style><body><p>Hello <b>world</b> &amp; \
             friends&nbsp;!</p><script>ignore()</script></body></html>",
        );
        assert_eq!(text, "Hello world & friends !");
    }

    #[test]
    fn address_matching_is_case_insensitive_and_accepts_display_names() {
        let candidates = vec!["Bot <Bot@Example.com>".to_owned()];
        assert!(address_matches("bot@example.com", &candidates));
        assert!(!address_matches("other@example.com", &candidates));
    }
}
