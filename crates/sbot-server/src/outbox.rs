//! Outbox delivery worker.
//!
//! Messages are queued in the same transaction as the domain change that
//! produced them ([`enqueue_outbox`]) and delivered after commit by
//! [`OutboxWorker`]. Delivery is at-least-once: a claim atomically moves a row
//! from `pending` to `sending`, a crash leaves it in `sending`, and
//! [`Store::requeue_inflight_outbox`] recovers it on the next startup.
//!
//! The payload contract is `{"adapter": "<name>", "message": <OutboundMessage>}`.
//! Failed deliveries retry with capped exponential backoff plus deterministic
//! jitter, then move to the terminal `dead_lettered` state with an anomaly
//! notification. Logs contain ids, adapter names and error text only, never the
//! message body.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

use sbot_channels::{ChannelRegistry, OutboundMessage};
use sbot_domain::{
    Notification, NotificationCategory, NotificationId, NotificationState, OutboxEntry, OutboxId,
    OutboxState, Priority, WorkspaceId,
};
use sbot_store::{Store, StoreError};

/// Default outbox poll interval.
pub const DEFAULT_POLL_INTERVAL: Duration = Duration::from_millis(500);
/// Default number of pending rows listed per workspace and drain.
pub const DEFAULT_BATCH_LIMIT: usize = 50;
/// Default number of failed attempts before a row is dead-lettered.
pub const DEFAULT_MAX_ATTEMPTS: u32 = 5;
/// Default exponential backoff base.
pub const DEFAULT_BASE_BACKOFF: Duration = Duration::from_secs(1);
/// Default exponential backoff ceiling.
pub const DEFAULT_MAX_BACKOFF: Duration = Duration::from_secs(300);
/// Default per-adapter send rate; `0` disables rate limiting.
pub const DEFAULT_MAX_PER_SECOND_PER_ADAPTER: u32 = 5;
/// Default deterministic jitter window added to every retry delay.
pub const DEFAULT_JITTER_CAP: Duration = Duration::from_millis(250);

/// Serialized outbox payload contract.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutboxPayload {
    /// Registry name of the adapter that must deliver the message.
    pub adapter: String,
    pub message: OutboundMessage,
}

impl OutboxPayload {
    pub fn new(adapter: impl Into<String>, message: OutboundMessage) -> Self {
        Self {
            adapter: adapter.into(),
            message,
        }
    }

    /// Encode the payload as the JSON value stored in `OutboxEntry::payload`.
    pub fn to_value(&self) -> Result<Value, StoreError> {
        serde_json::to_value(self).map_err(|error| {
            StoreError::Corrupt(format!("failed to encode outbox payload: {error}"))
        })
    }

    /// Decode a stored payload. Malformed payloads surface as errors so the
    /// worker can retry and eventually dead-letter them.
    pub fn from_value(value: &Value) -> Result<Self, StoreError> {
        serde_json::from_value(value.clone()).map_err(|error| {
            StoreError::Corrupt(format!("invalid outbox payload contract: {error}"))
        })
    }
}

/// Build and enqueue an outbox row for `payload`.
///
/// The row is inserted by [`Store::enqueue_outbox`] in a single transaction
/// with its `outbox_queued` event. Duplicate `(workspace_id, idempotency_key)`
/// pairs return the stored entry with `inserted = false` and emit no event.
pub async fn enqueue_outbox(
    store: &Store,
    workspace_id: WorkspaceId,
    idempotency_key: impl Into<String>,
    payload: OutboxPayload,
) -> Result<(OutboxEntry, bool), StoreError> {
    let entry = OutboxEntry {
        id: OutboxId::new(),
        workspace_id,
        channel_id: None,
        idempotency_key: idempotency_key.into(),
        payload: payload.to_value()?,
        state: OutboxState::Pending,
        attempts: 0,
        next_attempt_at: None,
        created_at: sbot_domain::now(),
    };
    store.enqueue_outbox(entry).await
}

/// Outbox worker tuning knobs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboxWorkerConfig {
    /// Delay between drains in [`OutboxWorker::run`].
    pub poll_interval: Duration,
    /// Maximum pending rows listed per workspace and drain.
    pub batch_limit: usize,
    /// Failed attempts (including the first) before dead-lettering.
    pub max_attempts: u32,
    /// First retry delay; doubles on every failure.
    pub base_backoff: Duration,
    /// Ceiling for the exponential part of the retry delay.
    pub max_backoff: Duration,
    /// Token-bucket refill rate per adapter; `0` disables rate limiting.
    pub max_per_second_per_adapter: u32,
    /// Upper bound of the deterministic, per-entry retry jitter.
    pub jitter_cap: Duration,
}

impl Default for OutboxWorkerConfig {
    fn default() -> Self {
        Self {
            poll_interval: DEFAULT_POLL_INTERVAL,
            batch_limit: DEFAULT_BATCH_LIMIT,
            max_attempts: DEFAULT_MAX_ATTEMPTS,
            base_backoff: DEFAULT_BASE_BACKOFF,
            max_backoff: DEFAULT_MAX_BACKOFF,
            max_per_second_per_adapter: DEFAULT_MAX_PER_SECOND_PER_ADAPTER,
            jitter_cap: DEFAULT_JITTER_CAP,
        }
    }
}

/// Counters for one [`OutboxWorker::drain_once`] pass.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutboxDrainStats {
    /// Rows listed as pending and examined.
    pub scanned: usize,
    /// Rows successfully claimed for delivery.
    pub claimed: usize,
    /// Rows delivered and marked sent.
    pub sent: usize,
    /// Rows rescheduled for another attempt.
    pub retried: usize,
    /// Rows moved to the terminal dead-letter state.
    pub dead_lettered: usize,
    /// Rows skipped because their adapter bucket was empty; still pending.
    pub rate_limited: usize,
    /// Rows whose stored payload did not match the contract.
    pub malformed: usize,
}

/// Token bucket state for a single adapter.
struct TokenBucket {
    tokens: f64,
    last_refill: Instant,
}

impl TokenBucket {
    fn new(rate: u32) -> Self {
        Self {
            tokens: f64::from(rate.max(1)),
            last_refill: Instant::now(),
        }
    }

    fn try_acquire(&mut self, rate: u32, at: Instant) -> bool {
        if rate == 0 {
            return true;
        }
        let capacity = f64::from(rate.max(1));
        let elapsed = at.saturating_duration_since(self.last_refill).as_secs_f64();
        self.tokens = (self.tokens + elapsed * f64::from(rate)).min(capacity);
        self.last_refill = at;
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

/// Polls the outbox and delivers pending messages through channel adapters.
pub struct OutboxWorker {
    store: Arc<Store>,
    registry: ChannelRegistry,
    config: OutboxWorkerConfig,
    buckets: Mutex<HashMap<String, TokenBucket>>,
}

impl OutboxWorker {
    pub fn new(store: Arc<Store>, registry: ChannelRegistry, config: OutboxWorkerConfig) -> Self {
        Self {
            store,
            registry,
            config,
            buckets: Mutex::new(HashMap::new()),
        }
    }

    pub fn config(&self) -> &OutboxWorkerConfig {
        &self.config
    }

    /// Drain one batch of pending rows from every workspace.
    ///
    /// Never sleeps and never returns an error: store and adapter failures are
    /// logged and reflected in the returned counters. Rate-limited rows stay
    /// pending for a later pass.
    pub async fn drain_once(&self, now: DateTime<Utc>) -> OutboxDrainStats {
        let mut stats = OutboxDrainStats::default();
        let workspaces = match self.store.list_workspaces().await {
            Ok(workspaces) => workspaces,
            Err(error) => {
                tracing::error!(error = %error, "outbox drain could not list workspaces");
                return stats;
            }
        };
        for workspace in workspaces {
            let entries = match self
                .store
                .list_pending_outbox(workspace.id, self.config.batch_limit)
                .await
            {
                Ok(entries) => entries,
                Err(error) => {
                    tracing::warn!(
                        workspace_id = %workspace.id,
                        error = %error,
                        "outbox drain could not list pending entries"
                    );
                    continue;
                }
            };
            for entry in entries {
                stats.scanned += 1;
                self.process_entry(entry, now, &mut stats).await;
            }
        }
        stats
    }

    /// Poll until `cancel` fires. Cancellation is checked before each drain.
    pub async fn run(&self, cancel: CancellationToken) {
        let period = self.config.poll_interval.max(Duration::from_millis(1));
        let mut ticker = tokio::time::interval(period);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => break,
                _ = ticker.tick() => {}
            }
            let stats = self.drain_once(sbot_domain::now()).await;
            if stats.scanned > 0 {
                tracing::debug!(
                    scanned = stats.scanned,
                    claimed = stats.claimed,
                    sent = stats.sent,
                    retried = stats.retried,
                    dead_lettered = stats.dead_lettered,
                    rate_limited = stats.rate_limited,
                    malformed = stats.malformed,
                    "outbox drain complete"
                );
            }
        }
        tracing::debug!("outbox worker stopped");
    }

    async fn process_entry(
        &self,
        entry: OutboxEntry,
        now: DateTime<Utc>,
        stats: &mut OutboxDrainStats,
    ) {
        let payload = match OutboxPayload::from_value(&entry.payload) {
            Ok(payload) => payload,
            Err(error) => {
                stats.malformed += 1;
                if !self.claim(&entry, stats).await {
                    return;
                }
                self.record_failure(&entry, "unknown", now, &error.to_string(), stats)
                    .await;
                return;
            }
        };
        let adapter = match self.registry.get(&payload.adapter) {
            Some(adapter) => adapter,
            None => {
                if !self.claim(&entry, stats).await {
                    return;
                }
                let error = format!("unknown adapter '{}'", payload.adapter);
                self.record_failure(&entry, &payload.adapter, now, &error, stats)
                    .await;
                return;
            }
        };
        if !self.allow(&payload.adapter) {
            stats.rate_limited += 1;
            return;
        }
        if !self.claim(&entry, stats).await {
            return;
        }
        match adapter.send(payload.message).await {
            Ok(receipt) if receipt.delivered => match self.store.mark_outbox_sent(entry.id).await {
                Ok(_) => stats.sent += 1,
                Err(error) => {
                    tracing::error!(
                        outbox_id = %entry.id,
                        error = %error,
                        "outbox delivery succeeded but the sent state could not be recorded"
                    );
                }
            },
            Ok(receipt) => {
                let error = format!("adapter reported undelivered: {}", receipt.detail);
                self.record_failure(&entry, &payload.adapter, now, &error, stats)
                    .await;
            }
            Err(error) => {
                self.record_failure(&entry, &payload.adapter, now, &error.to_string(), stats)
                    .await;
            }
        }
    }

    async fn claim(&self, entry: &OutboxEntry, stats: &mut OutboxDrainStats) -> bool {
        match self.store.claim_outbox(entry.id).await {
            Ok(true) => {
                stats.claimed += 1;
                true
            }
            Ok(false) => false,
            Err(error) => {
                tracing::warn!(
                    outbox_id = %entry.id,
                    error = %error,
                    "outbox claim failed"
                );
                false
            }
        }
    }

    async fn record_failure(
        &self,
        entry: &OutboxEntry,
        adapter: &str,
        now: DateTime<Utc>,
        error: &str,
        stats: &mut OutboxDrainStats,
    ) {
        let attempts = entry.attempts.saturating_add(1);
        if attempts >= self.config.max_attempts {
            match self.store.mark_outbox_dead_lettered(entry.id, error).await {
                Ok(dead) => {
                    stats.dead_lettered += 1;
                    tracing::error!(
                        outbox_id = %dead.id,
                        adapter = %adapter,
                        attempts = dead.attempts,
                        error = %error,
                        "outbox entry dead-lettered"
                    );
                    self.notify_dead_letter(&dead, adapter, error).await;
                }
                Err(store_error) => {
                    tracing::error!(
                        outbox_id = %entry.id,
                        error = %store_error,
                        "failed to record outbox dead-letter"
                    );
                }
            }
            return;
        }
        let next_attempt_at = now + self.retry_delay(entry.id, attempts);
        match self
            .store
            .mark_outbox_retry(entry.id, next_attempt_at, error)
            .await
        {
            Ok(_) => stats.retried += 1,
            Err(store_error) => {
                tracing::error!(
                    outbox_id = %entry.id,
                    error = %store_error,
                    "failed to reschedule outbox entry"
                );
            }
        }
    }

    fn retry_delay(&self, id: OutboxId, attempts: u32) -> chrono::Duration {
        let exponent = attempts.saturating_sub(1).min(32);
        let factor = 1_u128 << exponent;
        let base_ms = self.config.base_backoff.as_millis();
        let max_ms = self.config.max_backoff.as_millis();
        let exp_ms = base_ms.saturating_mul(factor).min(max_ms);
        let total_ms = exp_ms.saturating_add(deterministic_jitter(id, self.config.jitter_cap));
        let millis = total_ms.min(i64::MAX as u128) as i64;
        chrono::Duration::milliseconds(millis)
    }

    fn allow(&self, adapter: &str) -> bool {
        let rate = self.config.max_per_second_per_adapter;
        if rate == 0 {
            return true;
        }
        let at = Instant::now();
        let mut buckets = self
            .buckets
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        buckets
            .entry(adapter.to_owned())
            .or_insert_with(|| TokenBucket::new(rate))
            .try_acquire(rate, at)
    }

    async fn notify_dead_letter(&self, entry: &OutboxEntry, adapter: &str, error: &str) {
        let notification = Notification {
            id: NotificationId::new(),
            workspace_id: entry.workspace_id,
            user_id: "local".to_owned(),
            category: NotificationCategory::Anomaly,
            priority: Priority::High,
            state: NotificationState::Queued,
            title: format!("Outbox delivery to '{adapter}' dead-lettered"),
            body: format!(
                "Message {} could not be delivered to adapter '{adapter}' after {} attempts.",
                entry.id, entry.attempts
            ),
            why: "Repeated delivery failures moved the message to the dead-letter state; \
                  review the adapter configuration and requeue when fixed."
                .to_owned(),
            payload: json!({
                "outbox_id": entry.id.as_str(),
                "adapter": adapter,
                "attempts": entry.attempts,
                "error": error,
            }),
            created_at: sbot_domain::now(),
            read_at: None,
            snoozed_until: None,
            batch_id: None,
        };
        if let Err(store_error) = self.store.create_notification(notification).await {
            tracing::warn!(
                outbox_id = %entry.id,
                error = %store_error,
                "failed to create outbox dead-letter notification"
            );
        }
    }
}

/// Deterministic jitter in `[0, jitter_cap]` derived from the entry id.
fn deterministic_jitter(id: OutboxId, jitter_cap: Duration) -> u128 {
    let cap_ms = jitter_cap.as_millis();
    if cap_ms == 0 {
        return 0;
    }
    let digest = Sha256::digest(id.as_str().as_bytes());
    let mut bytes = [0_u8; 8];
    bytes.copy_from_slice(&digest[..8]);
    u128::from(u64::from_be_bytes(bytes)) % cap_ms.saturating_add(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_store() -> (Arc<Store>, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("sbot.db")).unwrap();
        (Arc::new(store), dir)
    }

    #[test]
    fn payload_contract_round_trips() {
        let workspace_id = WorkspaceId::new();
        let payload = OutboxPayload::new(
            "cli",
            OutboundMessage::new(workspace_id, "thread-1", "hello"),
        );
        let value = payload.to_value().unwrap();
        assert_eq!(value["adapter"], "cli");
        assert_eq!(value["message"]["thread_external_id"], "thread-1");
        assert_eq!(OutboxPayload::from_value(&value).unwrap(), payload);
        assert!(OutboxPayload::from_value(&json!({"adapter": "cli"})).is_err());
    }

    #[test]
    fn defaults_match_the_worker_contract() {
        let config = OutboxWorkerConfig::default();
        assert_eq!(config.poll_interval, Duration::from_millis(500));
        assert_eq!(config.batch_limit, 50);
        assert_eq!(config.max_attempts, 5);
        assert_eq!(config.base_backoff, Duration::from_secs(1));
        assert_eq!(config.max_backoff, Duration::from_secs(300));
        assert_eq!(config.max_per_second_per_adapter, 5);
        assert_eq!(config.jitter_cap, Duration::from_millis(250));
    }

    #[test]
    fn jitter_is_deterministic_and_bounded() {
        let id = OutboxId::new();
        let first = deterministic_jitter(id, Duration::from_millis(250));
        let second = deterministic_jitter(id, Duration::from_millis(250));
        assert_eq!(first, second);
        assert!(first <= 250);
        assert_eq!(deterministic_jitter(id, Duration::ZERO), 0);
    }

    #[test]
    fn retry_delay_grows_exponentially_and_is_capped() {
        let (store, _dir) = temp_store();
        let config = OutboxWorkerConfig {
            base_backoff: Duration::from_millis(100),
            max_backoff: Duration::from_millis(500),
            jitter_cap: Duration::ZERO,
            ..OutboxWorkerConfig::default()
        };
        let worker = OutboxWorker::new(store, ChannelRegistry::new(), config);
        let id = OutboxId::new();
        assert_eq!(
            worker.retry_delay(id, 1),
            chrono::Duration::milliseconds(100)
        );
        assert_eq!(
            worker.retry_delay(id, 2),
            chrono::Duration::milliseconds(200)
        );
        assert_eq!(
            worker.retry_delay(id, 3),
            chrono::Duration::milliseconds(400)
        );
        assert_eq!(
            worker.retry_delay(id, 4),
            chrono::Duration::milliseconds(500)
        );
    }

    #[test]
    fn token_bucket_limits_sends_and_refills() {
        let at = Instant::now();
        let mut bucket = TokenBucket::new(1);
        assert!(bucket.try_acquire(1, at));
        assert!(!bucket.try_acquire(1, at));
        assert!(bucket.try_acquire(1, at + Duration::from_secs(1)));
        assert!(bucket.try_acquire(0, at));
    }
}
