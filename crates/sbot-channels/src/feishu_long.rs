//! Feishu long-connection (WebSocket) ingress.
//!
//! Feishu pushes events over the long connection when an app does not expose a
//! public callback URL. The transport is provided by [`feishu_ws`]; this module
//! keeps the acknowledgement path short and moves message handling to a worker:
//!
//! 1. [`FeishuLongConnection::run`] creates a bounded queue and spawns a worker
//!    that forwards [`SourceEvent`]s to an async callback sequentially.
//! 2. The `feishu_ws` handler verifies the optional verification token,
//!    normalizes the v2 event through [`FeishuAdapter::normalize_event`], drops
//!    bot/self messages, deduplicates by message id, and `try_send`s the event.
//! 3. The handler never waits: a full queue drops the event and bumps a counter,
//!    so the acknowledgement stays well below Feishu's 3 second limit.
//!
//! Counters never include payload bodies. Secrets are never logged or embedded
//! in errors.

use std::collections::{HashSet, VecDeque};
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;
use subtle::ConstantTimeEq;
use tokio::sync::mpsc;
use tokio::sync::mpsc::error::TrySendError;

use crate::feishu::{FeishuAdapter, FeishuConfig};
use crate::types::{ChannelError, ChannelHealth, SourceEvent};

/// Application id for the long connection.
pub const ENV_FEISHU_APP_ID: &str = "SBOT_FEISHU_APP_ID";
/// Application secret for the long connection.
pub const ENV_FEISHU_APP_SECRET: &str = "SBOT_FEISHU_APP_SECRET";
/// Optional event verification token.
pub const ENV_FEISHU_VERIFICATION_TOKEN: &str = "SBOT_FEISHU_VERIFICATION_TOKEN";
/// Comma-separated bot identities whose messages are ignored.
pub const ENV_FEISHU_SELF_IDS: &str = "SBOT_FEISHU_SELF_IDS";

/// Default bound on events waiting for the worker.
pub const DEFAULT_FEISHU_LONG_MAX_QUEUE: usize = 1_024;
/// Default bound on remembered message ids for deduplication.
pub const DEFAULT_FEISHU_LONG_DEDUP_CAPACITY: usize = 4_096;

/// How long queued events may drain after the connection stops.
const WORKER_DRAIN_TIMEOUT: Duration = Duration::from_secs(2);

/// Long-connection settings read from the environment.
#[derive(Clone)]
pub struct FeishuLongConnectionConfig {
    pub app_id: String,
    /// App secret. Never logged; redacted by `Debug`.
    pub app_secret: String,
    /// Optional event-subscription verification token.
    pub verification_token: Option<String>,
    /// Bot identities whose messages must be ignored.
    pub self_ids: Vec<String>,
    /// Bound on events waiting for the forwarding worker.
    pub max_queue: usize,
}

impl FeishuLongConnectionConfig {
    /// Read `SBOT_FEISHU_APP_ID`, `SBOT_FEISHU_APP_SECRET`,
    /// `SBOT_FEISHU_VERIFICATION_TOKEN` and `SBOT_FEISHU_SELF_IDS`.
    pub fn from_env() -> Result<Self, ChannelError> {
        Self::from_lookup(|key| std::env::var(key).ok())
    }

    /// [`FeishuLongConnectionConfig::from_env`] with injectable lookup.
    ///
    /// Errors name the environment variable, never its value.
    pub fn from_lookup<G>(mut lookup: G) -> Result<Self, ChannelError>
    where
        G: FnMut(&str) -> Option<String>,
    {
        let app_id = required_env(ENV_FEISHU_APP_ID, lookup(ENV_FEISHU_APP_ID))?;
        let app_secret = required_env(ENV_FEISHU_APP_SECRET, lookup(ENV_FEISHU_APP_SECRET))?;
        let verification_token = match lookup(ENV_FEISHU_VERIFICATION_TOKEN) {
            Some(token) => {
                let token = token.trim().to_owned();
                if token.is_empty() {
                    return Err(ChannelError::Config(format!(
                        "{ENV_FEISHU_VERIFICATION_TOKEN} must not be empty when set"
                    )));
                }
                Some(token)
            }
            None => None,
        };
        let self_ids = lookup(ENV_FEISHU_SELF_IDS)
            .map(|raw| {
                raw.split(',')
                    .map(str::trim)
                    .filter(|id| !id.is_empty())
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let config = Self {
            app_id,
            app_secret,
            verification_token,
            self_ids,
            max_queue: DEFAULT_FEISHU_LONG_MAX_QUEUE,
        };
        config.validate()?;
        Ok(config)
    }

    /// Set the queue bound.
    pub fn with_max_queue(mut self, max_queue: usize) -> Self {
        self.max_queue = max_queue;
        self
    }

    /// Reject missing credentials, an empty token and a zero queue bound.
    pub fn validate(&self) -> Result<(), ChannelError> {
        if self.app_id.trim().is_empty() {
            return Err(ChannelError::Config(
                "feishu long connection app_id must not be empty".to_owned(),
            ));
        }
        if self.app_secret.trim().is_empty() {
            return Err(ChannelError::Config(
                "feishu long connection app_secret must not be empty".to_owned(),
            ));
        }
        if self
            .verification_token
            .as_deref()
            .is_some_and(|token| token.trim().is_empty())
        {
            return Err(ChannelError::Config(
                "feishu long connection verification_token must not be empty when configured"
                    .to_owned(),
            ));
        }
        if self.max_queue == 0 {
            return Err(ChannelError::Config(
                "feishu long connection max_queue must be greater than zero".to_owned(),
            ));
        }
        Ok(())
    }

    /// Adapter settings matching this connection.
    pub fn adapter_config(&self) -> FeishuConfig {
        let mut config = FeishuConfig::new(self.app_id.clone(), self.app_secret.clone())
            .with_self_ids(self.self_ids.clone());
        config.verification_token = self.verification_token.clone();
        config
    }
}

impl fmt::Debug for FeishuLongConnectionConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FeishuLongConnectionConfig")
            .field("app_id", &self.app_id)
            .field("app_secret", &"<redacted>")
            .field(
                "verification_token",
                &self.verification_token.as_ref().map(|_| "<redacted>"),
            )
            .field("self_ids", &self.self_ids)
            .field("max_queue", &self.max_queue)
            .finish()
    }
}

fn required_env(key: &str, value: Option<String>) -> Result<String, ChannelError> {
    match value {
        Some(value) if !value.trim().is_empty() => Ok(value),
        Some(_) => Err(ChannelError::Config(format!(
            "{key} must not be empty when set"
        ))),
        None => Err(ChannelError::Config(format!("{key} is not set"))),
    }
}

/// Long-connection counters. They never contain message bodies.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FeishuLongConnectionStats {
    /// Payloads handed to the transport handler.
    pub received: u64,
    /// Events queued for the forwarding worker.
    pub forwarded: u64,
    /// Bot/self messages, unsupported events and token mismatches.
    pub filtered: u64,
    /// Repeated message ids dropped by the bounded dedup set.
    pub duplicate: u64,
    /// Events lost because the queue was full or closed.
    pub dropped: u64,
    /// Malformed or unparseable payloads.
    pub errors: u64,
}

/// Result of filtering one raw Feishu payload.
#[derive(Debug, Clone, PartialEq)]
pub enum HandleOutcome {
    /// Normalized and not yet seen; ready for the worker.
    Accepted { event: Box<SourceEvent> },
    /// Bot/self message or an unsupported event/message type.
    Filtered { category: &'static str },
    /// Configured verification token did not match.
    TokenMismatch,
    /// Message id was already accepted.
    Duplicate { message_id: String },
    /// Could not be queued; the event was dropped.
    Dropped { category: &'static str },
    /// Payload could not be parsed.
    Malformed { category: &'static str },
}

/// Bounded insertion-ordered set used to deduplicate message ids.
struct BoundedSeen {
    capacity: usize,
    set: HashSet<String>,
    order: VecDeque<String>,
}

impl BoundedSeen {
    fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            set: HashSet::new(),
            order: VecDeque::new(),
        }
    }

    /// Return `false` when `id` was already present.
    fn insert(&mut self, id: String) -> bool {
        if !self.set.insert(id.clone()) {
            return false;
        }
        self.order.push_back(id);
        while self.order.len() > self.capacity {
            if let Some(oldest) = self.order.pop_front() {
                self.set.remove(&oldest);
            }
        }
        true
    }
}

/// Pure v2 payload filter: token check, normalization, self/bot filtering and
/// bounded message-id deduplication.
///
/// `handle_payload` performs no I/O and never blocks.
pub struct FeishuPayloadFilter {
    adapter: Arc<FeishuAdapter>,
    verification_token: Option<String>,
    seen: BoundedSeen,
}

impl FeishuPayloadFilter {
    pub fn new(
        adapter: Arc<FeishuAdapter>,
        verification_token: Option<String>,
        dedup_capacity: usize,
    ) -> Self {
        Self {
            adapter,
            verification_token,
            seen: BoundedSeen::new(dedup_capacity),
        }
    }

    /// Verify, normalize, filter and deduplicate one payload.
    pub fn handle_payload(&mut self, payload: Value) -> HandleOutcome {
        if !self.verification_token_matches(&payload) {
            return HandleOutcome::TokenMismatch;
        }
        match self.adapter.normalize_event(&payload) {
            Ok(Some(event)) => {
                if !self.seen.insert(event.external_id.clone()) {
                    return HandleOutcome::Duplicate {
                        message_id: event.external_id,
                    };
                }
                HandleOutcome::Accepted {
                    event: Box::new(event),
                }
            }
            Ok(None) => HandleOutcome::Filtered {
                category: "self_or_bot",
            },
            Err(ChannelError::Authentication(_)) => HandleOutcome::TokenMismatch,
            Err(ChannelError::Ignored(_)) => HandleOutcome::Filtered {
                category: "ignored",
            },
            Err(ChannelError::Unsupported(_)) => HandleOutcome::Filtered {
                category: "unsupported",
            },
            Err(_) => HandleOutcome::Malformed {
                category: "invalid_payload",
            },
        }
    }

    fn verification_token_matches(&self, payload: &Value) -> bool {
        let Some(expected) = self.verification_token.as_deref() else {
            // The WebSocket already authenticated the app; a payload token is
            // informational when no token is configured locally.
            return true;
        };
        let actual = payload
            .pointer("/header/token")
            .and_then(Value::as_str)
            .or_else(|| payload.get("token").and_then(Value::as_str));
        match actual {
            Some(actual) => expected.as_bytes().ct_eq(actual.as_bytes()).unwrap_u8() == 1,
            None => false,
        }
    }
}

/// `feishu_ws` handler. `on_event` returns immediately; work is queued.
struct FeishuWsHandler {
    filter: Mutex<FeishuPayloadFilter>,
    stats: Arc<Mutex<FeishuLongConnectionStats>>,
    tx: mpsc::Sender<SourceEvent>,
}

impl FeishuWsHandler {
    fn process(&self, payload: Value) -> HandleOutcome {
        let outcome = {
            let mut filter = self
                .filter
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            filter.handle_payload(payload)
        };

        let mut stats = self
            .stats
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        stats.received = stats.received.saturating_add(1);
        match &outcome {
            HandleOutcome::Accepted { event } => match self.tx.try_send(event.as_ref().clone()) {
                Ok(()) => stats.forwarded = stats.forwarded.saturating_add(1),
                Err(TrySendError::Full(_)) => {
                    stats.dropped = stats.dropped.saturating_add(1);
                    drop(stats);
                    tracing::warn!(
                        category = "queue_full",
                        "feishu long connection dropped an event"
                    );
                    return HandleOutcome::Dropped {
                        category: "queue_full",
                    };
                }
                Err(TrySendError::Closed(_)) => {
                    stats.dropped = stats.dropped.saturating_add(1);
                    drop(stats);
                    tracing::warn!(
                        category = "queue_closed",
                        "feishu long connection dropped an event"
                    );
                    return HandleOutcome::Dropped {
                        category: "queue_closed",
                    };
                }
            },
            HandleOutcome::TokenMismatch | HandleOutcome::Filtered { .. } => {
                stats.filtered = stats.filtered.saturating_add(1);
                if matches!(outcome, HandleOutcome::TokenMismatch) {
                    tracing::warn!(
                        category = "token_mismatch",
                        "feishu long connection dropped an event"
                    );
                }
            }
            HandleOutcome::Duplicate { .. } => {
                stats.duplicate = stats.duplicate.saturating_add(1);
            }
            HandleOutcome::Malformed { .. } => {
                stats.errors = stats.errors.saturating_add(1);
            }
            HandleOutcome::Dropped { .. } => {
                stats.dropped = stats.dropped.saturating_add(1);
            }
        }
        outcome
    }
}

impl feishu_ws::Handler for FeishuWsHandler {
    fn on_event(&self, event: feishu_ws::Event) {
        // Returning here acknowledges the event. Keep it short: Feishu resends
        // when the acknowledgement takes more than 3 seconds.
        let _ = self.process(event.payload);
    }

    fn on_state(&self, state: feishu_ws::State) {
        let category = match state {
            feishu_ws::State::Connecting => "connecting",
            feishu_ws::State::Connected => "connected",
            feishu_ws::State::Disconnected(_) => "disconnected",
        };
        tracing::debug!(category, "feishu long connection state changed");
    }
}

/// Feishu long-connection subscriber.
///
/// The client reconnects according to Feishu's settings. [`Self::run`] returns
/// when the shutdown future resolves or the client errors permanently.
pub struct FeishuLongConnection {
    config: FeishuLongConnectionConfig,
    adapter: Arc<FeishuAdapter>,
    stats: Arc<Mutex<FeishuLongConnectionStats>>,
}

impl FeishuLongConnection {
    /// Validate the config and build the internal adapter.
    pub fn new(config: FeishuLongConnectionConfig) -> Result<Self, ChannelError> {
        config.validate()?;
        let adapter = FeishuAdapter::new(config.adapter_config())?;
        Self::with_adapter(config, adapter)
    }

    /// Use a caller-supplied adapter (for example one sharing the webhook setup).
    pub fn with_adapter(
        config: FeishuLongConnectionConfig,
        adapter: FeishuAdapter,
    ) -> Result<Self, ChannelError> {
        config.validate()?;
        Ok(Self {
            config,
            adapter: Arc::new(adapter),
            stats: Arc::new(Mutex::new(FeishuLongConnectionStats::default())),
        })
    }

    pub fn config(&self) -> &FeishuLongConnectionConfig {
        &self.config
    }

    /// Snapshot of the counters.
    pub fn stats(&self) -> FeishuLongConnectionStats {
        *self
            .stats
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Live counter handle, useful while [`Self::run`] owns the connection.
    pub fn stats_handle(&self) -> Arc<Mutex<FeishuLongConnectionStats>> {
        self.stats.clone()
    }

    /// Aggregate health with counters only, never payloads or secrets.
    pub fn health(&self) -> ChannelHealth {
        let stats = self.stats();
        ChannelHealth::healthy(format!(
            "feishu long connection: received={} forwarded={} filtered={} duplicate={} dropped={} errors={}",
            stats.received,
            stats.forwarded,
            stats.filtered,
            stats.duplicate,
            stats.dropped,
            stats.errors
        ))
    }

    /// Run until `shutdown` resolves or the client stops with an error.
    ///
    /// Accepted events are forwarded to `callback` sequentially by one worker.
    /// The transport handler only enqueues with `try_send`, so acknowledgements
    /// are not delayed by slow callbacks.
    pub async fn run<C, Fut, F>(self, mut callback: C, shutdown: F) -> Result<(), ChannelError>
    where
        C: FnMut(SourceEvent) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
        F: std::future::Future<Output = ()>,
    {
        let (tx, mut rx) = mpsc::channel::<SourceEvent>(self.config.max_queue);
        let mut worker = tokio::spawn(async move {
            while let Some(event) = rx.recv().await {
                callback(event).await;
            }
        });

        let handler = FeishuWsHandler {
            filter: Mutex::new(FeishuPayloadFilter::new(
                self.adapter.clone(),
                self.config.verification_token.clone(),
                DEFAULT_FEISHU_LONG_DEDUP_CAPACITY,
            )),
            stats: self.stats.clone(),
            tx,
        };

        let client = match feishu_ws::Client::new(feishu_ws::Config::new(
            self.config.app_id.clone(),
            self.config.app_secret.clone(),
        )) {
            Ok(client) => client,
            Err(error) => {
                worker.abort();
                let category = ws_error_category(&error);
                tracing::warn!(category, "feishu long connection setup failed");
                return Err(map_ws_error(&error));
            }
        };

        let result = client.run(&handler, shutdown).await;
        drop(handler);

        match tokio::time::timeout(WORKER_DRAIN_TIMEOUT, &mut worker).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) if error.is_cancelled() => {}
            Ok(Err(error)) => {
                tracing::warn!(%error, category = "worker_failed", "feishu long connection worker stopped");
            }
            Err(_) => {
                worker.abort();
                let _ = worker.await;
                tracing::warn!(
                    category = "worker_drain_timeout",
                    "feishu long connection worker aborted"
                );
            }
        }

        let stats = self.stats();
        match result {
            Ok(()) => {
                tracing::info!(
                    received = stats.received,
                    forwarded = stats.forwarded,
                    filtered = stats.filtered,
                    duplicate = stats.duplicate,
                    dropped = stats.dropped,
                    errors = stats.errors,
                    "feishu long connection stopped"
                );
                Ok(())
            }
            Err(error) => {
                let category = ws_error_category(&error);
                tracing::warn!(
                    category,
                    received = stats.received,
                    forwarded = stats.forwarded,
                    filtered = stats.filtered,
                    duplicate = stats.duplicate,
                    dropped = stats.dropped,
                    errors = stats.errors,
                    "feishu long connection stopped with error"
                );
                Err(map_ws_error(&error))
            }
        }
    }
}

fn ws_error_category(error: &feishu_ws::Error) -> &'static str {
    match error {
        feishu_ws::Error::Rejected { .. } => "rejected",
        feishu_ws::Error::Unavailable { .. } => "unavailable",
        feishu_ws::Error::Unreachable(_) => "unreachable",
        feishu_ws::Error::Http(_) => "http",
        feishu_ws::Error::WebSocket(_) => "websocket",
        feishu_ws::Error::Protocol(_) => "protocol",
        feishu_ws::Error::Tls(_) => "tls",
    }
}

/// Map transport errors to categories without echoing provider messages.
fn map_ws_error(error: &feishu_ws::Error) -> ChannelError {
    match error {
        feishu_ws::Error::Rejected { code, .. } => ChannelError::Authentication(format!(
            "feishu long connection was rejected (code {code})"
        )),
        feishu_ws::Error::Unavailable { code, .. } => ChannelError::Transport(format!(
            "feishu long connection is unavailable (code {code})"
        )),
        feishu_ws::Error::Unreachable(attempts) => ChannelError::Transport(format!(
            "feishu long connection unreachable after {attempts} attempts"
        )),
        feishu_ws::Error::Http(_) => {
            ChannelError::Transport("feishu long connection endpoint request failed".to_owned())
        }
        feishu_ws::Error::WebSocket(_) => {
            ChannelError::Transport("feishu long connection WebSocket failed".to_owned())
        }
        feishu_ws::Error::Protocol(_) => {
            ChannelError::Transport("feishu long connection protocol failed".to_owned())
        }
        feishu_ws::Error::Tls(_) => {
            ChannelError::Config("feishu long connection TLS setup failed".to_owned())
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use serde_json::json;

    use super::*;

    fn test_adapter(self_ids: &[&str]) -> Arc<FeishuAdapter> {
        let config = FeishuConfig::new("app_id", "secret")
            .with_self_ids(self_ids.iter().map(|id| (*id).to_owned()).collect());
        Arc::new(FeishuAdapter::new(config).unwrap())
    }

    fn payload(message_id: &str, sender_type: &str, open_id: &str, token: Option<&str>) -> Value {
        let content = serde_json::to_string(&json!({ "text": "hello" })).unwrap();
        let mut header = json!({
            "event_id": format!("evt_{message_id}"),
            "event_type": "im.message.receive_v1",
            "create_time": "1700000000000",
            "tenant_key": "tenant_1",
        });
        if let Some(token) = token {
            header["token"] = json!(token);
        }
        json!({
            "schema": "2.0",
            "header": header,
            "event": {
                "sender": {
                    "sender_id": { "open_id": open_id, "user_id": "user_1" },
                    "sender_type": sender_type,
                },
                "message": {
                    "message_id": message_id,
                    "chat_id": "oc_1",
                    "chat_type": "group",
                    "message_type": "text",
                    "content": content,
                    "create_time": "1700000000000",
                }
            }
        })
    }

    fn filter(self_ids: &[&str], token: Option<&str>) -> FeishuPayloadFilter {
        FeishuPayloadFilter::new(test_adapter(self_ids), token.map(str::to_owned), 64)
    }

    fn handler(capacity: usize) -> (FeishuWsHandler, mpsc::Receiver<SourceEvent>) {
        let (tx, rx) = mpsc::channel(capacity);
        (
            FeishuWsHandler {
                filter: Mutex::new(filter(&[], None)),
                stats: Arc::new(Mutex::new(FeishuLongConnectionStats::default())),
                tx,
            },
            rx,
        )
    }

    fn lookup(vars: HashMap<String, String>) -> impl FnMut(&str) -> Option<String> {
        move |key| vars.get(key).cloned()
    }

    #[test]
    fn env_config_parses_all_fields() {
        let vars = HashMap::from([
            (ENV_FEISHU_APP_ID.to_owned(), "cli_app".to_owned()),
            (ENV_FEISHU_APP_SECRET.to_owned(), "app-secret".to_owned()),
            (
                ENV_FEISHU_VERIFICATION_TOKEN.to_owned(),
                "verify-token".to_owned(),
            ),
            (
                ENV_FEISHU_SELF_IDS.to_owned(),
                "ou_1, ou_2 ,,ou_3".to_owned(),
            ),
        ]);
        let config = FeishuLongConnectionConfig::from_lookup(lookup(vars)).unwrap();
        assert_eq!(config.app_id, "cli_app");
        assert_eq!(config.app_secret, "app-secret");
        assert_eq!(config.verification_token.as_deref(), Some("verify-token"));
        assert_eq!(config.self_ids, ["ou_1", "ou_2", "ou_3"]);
        assert_eq!(config.max_queue, DEFAULT_FEISHU_LONG_MAX_QUEUE);
        assert!(config.validate().is_ok());
    }

    #[test]
    fn env_config_requires_credentials_and_does_not_echo_secrets() {
        let error = FeishuLongConnectionConfig::from_lookup(|_| None).unwrap_err();
        assert!(error.to_string().contains(ENV_FEISHU_APP_ID));

        let vars = HashMap::from([(
            ENV_FEISHU_APP_SECRET.to_owned(),
            "do-not-echo-this".to_owned(),
        )]);
        let error = FeishuLongConnectionConfig::from_lookup(lookup(vars)).unwrap_err();
        assert!(!error.to_string().contains("do-not-echo-this"));

        let vars = HashMap::from([
            (ENV_FEISHU_APP_ID.to_owned(), "cli_app".to_owned()),
            (ENV_FEISHU_APP_SECRET.to_owned(), "   ".to_owned()),
        ]);
        let error = FeishuLongConnectionConfig::from_lookup(lookup(vars)).unwrap_err();
        assert!(error.to_string().contains(ENV_FEISHU_APP_SECRET));

        let vars = HashMap::from([
            (ENV_FEISHU_APP_ID.to_owned(), "cli_app".to_owned()),
            (ENV_FEISHU_APP_SECRET.to_owned(), "secret".to_owned()),
            (ENV_FEISHU_VERIFICATION_TOKEN.to_owned(), "  ".to_owned()),
        ]);
        let error = FeishuLongConnectionConfig::from_lookup(lookup(vars)).unwrap_err();
        assert!(error.to_string().contains(ENV_FEISHU_VERIFICATION_TOKEN));
    }

    #[test]
    fn debug_redacts_secret_and_token() {
        let config = FeishuLongConnectionConfig::from_lookup(lookup(HashMap::from([
            (ENV_FEISHU_APP_ID.to_owned(), "cli_app".to_owned()),
            (ENV_FEISHU_APP_SECRET.to_owned(), "app-secret".to_owned()),
            (
                ENV_FEISHU_VERIFICATION_TOKEN.to_owned(),
                "verify-token".to_owned(),
            ),
        ])))
        .unwrap();
        let debug = format!("{config:?}");
        assert!(debug.contains("<redacted>"));
        assert!(!debug.contains("app-secret"));
        assert!(!debug.contains("verify-token"));
    }

    #[test]
    fn zero_queue_is_rejected() {
        let config = FeishuLongConnectionConfig::from_lookup(lookup(HashMap::from([
            (ENV_FEISHU_APP_ID.to_owned(), "cli_app".to_owned()),
            (ENV_FEISHU_APP_SECRET.to_owned(), "secret".to_owned()),
        ])))
        .unwrap()
        .with_max_queue(0);
        assert!(matches!(config.validate(), Err(ChannelError::Config(_))));
    }

    #[test]
    fn handle_payload_accepts_v2_text_message() {
        let mut filter = filter(&[], None);
        match filter.handle_payload(payload("om_1", "user", "ou_user", Some("vt"))) {
            HandleOutcome::Accepted { event } => {
                assert_eq!(event.external_id, "om_1");
                assert_eq!(event.thread_external_id, "oc_1");
                assert_eq!(event.actor.as_deref(), Some("ou_user"));
                assert_eq!(event.text, "hello");
                assert_eq!(event.metadata["event_type"], "im.message.receive_v1");
            }
            other => panic!("unexpected outcome: {other:?}"),
        }
    }

    #[test]
    fn handle_payload_filters_bot_self_and_unsupported_events() {
        let mut filter = filter(&["ou_self"], None);
        assert!(matches!(
            filter.handle_payload(payload("om_bot", "app", "ou_bot", None)),
            HandleOutcome::Filtered {
                category: "self_or_bot"
            }
        ));
        assert!(matches!(
            filter.handle_payload(payload("om_self", "user", "ou_self", None)),
            HandleOutcome::Filtered {
                category: "self_or_bot"
            }
        ));

        let mut other_event = payload("om_evt", "user", "ou_user", None);
        other_event["header"]["event_type"] = json!("im.chat.updated_v1");
        assert!(matches!(
            filter.handle_payload(other_event),
            HandleOutcome::Filtered {
                category: "unsupported"
            }
        ));
    }

    #[test]
    fn handle_payload_rejects_token_mismatch_and_missing_token() {
        let mut filter = filter(&[], Some("expected"));
        assert!(matches!(
            filter.handle_payload(payload("om_1", "user", "ou_user", Some("wrong"))),
            HandleOutcome::TokenMismatch
        ));
        assert!(matches!(
            filter.handle_payload(payload("om_2", "user", "ou_user", None)),
            HandleOutcome::TokenMismatch
        ));
        assert!(matches!(
            filter.handle_payload(payload("om_3", "user", "ou_user", Some("expected"))),
            HandleOutcome::Accepted { .. }
        ));
    }

    #[test]
    fn handle_payload_deduplicates_message_ids() {
        let mut filter = filter(&[], None);
        assert!(matches!(
            filter.handle_payload(payload("om_dup", "user", "ou_user", None)),
            HandleOutcome::Accepted { .. }
        ));
        match filter.handle_payload(payload("om_dup", "user", "ou_user", None)) {
            HandleOutcome::Duplicate { message_id } => assert_eq!(message_id, "om_dup"),
            other => panic!("unexpected outcome: {other:?}"),
        }
    }

    #[test]
    fn dedup_set_is_bounded_and_evicts_old_ids() {
        let mut filter = FeishuPayloadFilter::new(test_adapter(&[]), None, 2);
        for id in ["om_1", "om_2"] {
            assert!(matches!(
                filter.handle_payload(payload(id, "user", "ou_user", None)),
                HandleOutcome::Accepted { .. }
            ));
        }
        assert!(matches!(
            filter.handle_payload(payload("om_3", "user", "ou_user", None)),
            HandleOutcome::Accepted { .. }
        ));
        // om_1 was evicted by om_3, so it is accepted again.
        assert!(matches!(
            filter.handle_payload(payload("om_1", "user", "ou_user", None)),
            HandleOutcome::Accepted { .. }
        ));
    }

    #[test]
    fn handle_payload_rejects_malformed_and_non_text() {
        let mut filter = filter(&[], None);
        assert!(matches!(
            filter.handle_payload(json!({ "hello": "world" })),
            HandleOutcome::Malformed {
                category: "invalid_payload"
            }
        ));

        let mut image = payload("om_img", "user", "ou_user", None);
        image["event"]["message"]["message_type"] = json!("image");
        image["event"]["message"]["content"] =
            json!(serde_json::to_string(&json!({ "image_key": "img_1" })).unwrap());
        assert!(matches!(
            filter.handle_payload(image),
            HandleOutcome::Filtered {
                category: "unsupported"
            }
        ));

        let mut missing_id = payload("om_missing", "user", "ou_user", None);
        missing_id["event"]["message"]
            .as_object_mut()
            .unwrap()
            .remove("message_id");
        assert!(matches!(
            filter.handle_payload(missing_id),
            HandleOutcome::Malformed { .. }
        ));
    }

    #[test]
    fn full_queue_drops_without_blocking_or_panicking() {
        let (handler, mut rx) = handler(1);
        assert!(matches!(
            handler.process(payload("om_1", "user", "ou_user", None)),
            HandleOutcome::Accepted { .. }
        ));
        assert_eq!(rx.try_recv().unwrap().external_id, "om_1");

        assert!(matches!(
            handler.process(payload("om_2", "user", "ou_user", None)),
            HandleOutcome::Accepted { .. }
        ));
        // The queue is full; this call returns immediately instead of awaiting
        // capacity so the transport can acknowledge within Feishu's 3 seconds.
        let outcome = handler.process(payload("om_3", "user", "ou_user", None));
        assert!(matches!(
            outcome,
            HandleOutcome::Dropped {
                category: "queue_full"
            }
        ));

        let stats = handler.stats.lock().unwrap();
        assert_eq!(stats.received, 3);
        assert_eq!(stats.forwarded, 2);
        assert_eq!(stats.dropped, 1);
    }

    #[test]
    fn stats_count_every_outcome() {
        let (handler, _rx) = handler(1);
        assert!(matches!(
            handler.process(payload("om_1", "user", "ou_user", None)),
            HandleOutcome::Accepted { .. }
        ));
        assert!(matches!(
            handler.process(payload("om_1", "user", "ou_user", None)),
            HandleOutcome::Duplicate { .. }
        ));
        assert!(matches!(
            handler.process(payload("om_2", "user", "ou_user", None)),
            HandleOutcome::Dropped {
                category: "queue_full"
            }
        ));
        assert!(matches!(
            handler.process(payload("om_3", "app", "ou_bot", None)),
            HandleOutcome::Filtered { .. }
        ));
        assert!(matches!(
            handler.process(json!({})),
            HandleOutcome::Malformed { .. }
        ));

        let stats = *handler.stats.lock().unwrap();
        assert_eq!(
            stats,
            FeishuLongConnectionStats {
                received: 5,
                forwarded: 1,
                filtered: 1,
                duplicate: 1,
                dropped: 1,
                errors: 1,
            }
        );
    }

    #[test]
    fn token_mismatch_is_counted_as_filtered() {
        let (tx, _rx) = mpsc::channel(4);
        let stats = Arc::new(Mutex::new(FeishuLongConnectionStats::default()));
        let handler = FeishuWsHandler {
            filter: Mutex::new(filter(&[], Some("expected"))),
            stats: stats.clone(),
            tx,
        };
        assert!(matches!(
            handler.process(payload("om_1", "user", "ou_user", Some("wrong"))),
            HandleOutcome::TokenMismatch
        ));
        assert!(matches!(
            handler.process(payload("om_2", "user", "ou_user", None)),
            HandleOutcome::TokenMismatch
        ));

        let stats = *stats.lock().unwrap();
        assert_eq!(stats.received, 2);
        assert_eq!(stats.filtered, 2);
        assert_eq!(stats.forwarded, 0);
        assert_eq!(stats.errors, 0);
    }

    #[test]
    fn connection_health_reports_counters_without_secrets() {
        let config = FeishuLongConnectionConfig::from_lookup(lookup(HashMap::from([
            (ENV_FEISHU_APP_ID.to_owned(), "cli_app".to_owned()),
            (ENV_FEISHU_APP_SECRET.to_owned(), "app-secret".to_owned()),
        ])))
        .unwrap();
        let connection = FeishuLongConnection::new(config).unwrap();
        assert_eq!(connection.stats(), FeishuLongConnectionStats::default());
        let health = connection.health();
        assert!(health.ok);
        assert!(health.detail.contains("received=0"));
        assert!(!health.detail.contains("app-secret"));
    }
}
