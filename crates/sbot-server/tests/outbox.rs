//! Integration tests for the outbox worker against a real SQLite store.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use chrono::Utc;
use serde_json::json;

use sbot_channels::{
    ChannelAdapter, ChannelError, ChannelHealth, ChannelRegistry, OutboundMessage, SendReceipt,
};
use sbot_domain::{
    ChannelKind, EventKind, NotificationCategory, OutboxEntry, OutboxId, OutboxState, Priority,
    WorkspaceId,
};
use sbot_server::{
    OutboxDrainStats, OutboxPayload, OutboxWorker, OutboxWorkerConfig, enqueue_outbox,
};
use sbot_store::Store;

struct FakeAdapter {
    name: String,
    sends: AtomicUsize,
    fail: AtomicBool,
    delivered: AtomicBool,
    messages: Mutex<Vec<OutboundMessage>>,
}

impl FakeAdapter {
    fn new(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            sends: AtomicUsize::new(0),
            fail: AtomicBool::new(false),
            delivered: AtomicBool::new(true),
            messages: Mutex::new(Vec::new()),
        }
    }

    fn failing(name: &str) -> Self {
        Self {
            fail: AtomicBool::new(true),
            ..Self::new(name)
        }
    }

    fn undelivered(name: &str) -> Self {
        Self {
            delivered: AtomicBool::new(false),
            ..Self::new(name)
        }
    }

    fn sends(&self) -> usize {
        self.sends.load(Ordering::SeqCst)
    }

    fn messages(&self) -> Vec<OutboundMessage> {
        self.messages
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

#[async_trait]
impl ChannelAdapter for FakeAdapter {
    fn kind(&self) -> ChannelKind {
        ChannelKind::Cli
    }

    fn name(&self) -> &str {
        &self.name
    }

    async fn send(&self, message: OutboundMessage) -> Result<SendReceipt, ChannelError> {
        self.sends.fetch_add(1, Ordering::SeqCst);
        if self.fail.load(Ordering::SeqCst) {
            return Err(ChannelError::Transport(
                "simulated transport failure".to_owned(),
            ));
        }
        if !self.delivered.load(Ordering::SeqCst) {
            return Ok(SendReceipt {
                external_id: None,
                delivered: false,
                detail: "provider rejected the message".to_owned(),
            });
        }
        self.messages
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(message);
        Ok(SendReceipt::delivered(Some("ext-1".to_owned()), "ok"))
    }

    async fn health(&self) -> ChannelHealth {
        ChannelHealth::healthy("fake")
    }
}

struct Fixture {
    _dir: tempfile::TempDir,
    store: Arc<Store>,
    workspace_id: WorkspaceId,
}

async fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("sbot.db")).unwrap();
    let workspace = store.get_or_create_default_workspace().await.unwrap();
    Fixture {
        _dir: dir,
        store: Arc::new(store),
        workspace_id: workspace.id,
    }
}

fn config() -> OutboxWorkerConfig {
    OutboxWorkerConfig {
        poll_interval: Duration::from_millis(10),
        batch_limit: 50,
        max_attempts: 3,
        base_backoff: Duration::ZERO,
        max_backoff: Duration::ZERO,
        max_per_second_per_adapter: 0,
        jitter_cap: Duration::ZERO,
    }
}

async fn enqueue(
    store: &Store,
    workspace_id: WorkspaceId,
    key: &str,
    adapter: &str,
    text: &str,
) -> OutboxEntry {
    let (entry, inserted) = enqueue_outbox(
        store,
        workspace_id,
        key,
        OutboxPayload::new(
            adapter,
            OutboundMessage::new(workspace_id, "thread-1", text),
        ),
    )
    .await
    .unwrap();
    assert!(inserted);
    entry
}

#[tokio::test]
async fn worker_delivers_pending_message_once() {
    let fixture = fixture().await;
    let adapter = Arc::new(FakeAdapter::new("fake"));
    let registry = ChannelRegistry::new();
    registry.register(adapter.clone()).unwrap();
    let entry = enqueue(
        &fixture.store,
        fixture.workspace_id,
        "delivery-1",
        "fake",
        "hello",
    )
    .await;

    let worker = OutboxWorker::new(fixture.store.clone(), registry, config());
    let stats = worker.drain_once(Utc::now()).await;
    assert_eq!(
        stats,
        OutboxDrainStats {
            scanned: 1,
            claimed: 1,
            sent: 1,
            ..OutboxDrainStats::default()
        }
    );
    assert_eq!(adapter.sends(), 1);
    assert_eq!(adapter.messages()[0].text, "hello");
    assert!(
        fixture
            .store
            .list_pending_outbox(fixture.workspace_id, 10)
            .await
            .unwrap()
            .is_empty()
    );

    let events = fixture
        .store
        .events_since(fixture.workspace_id, 0, 100)
        .await
        .unwrap();
    let sent = events
        .iter()
        .find(|event| event.kind == EventKind::OutboxSent)
        .expect("sent event");
    assert_eq!(sent.aggregate_id, entry.id.as_str());

    // A second drain scans nothing and never re-sends.
    let again = worker.drain_once(Utc::now()).await;
    assert_eq!(again.scanned, 0);
    assert_eq!(adapter.sends(), 1);
}

#[tokio::test]
async fn failures_retry_with_backoff_until_dead_letter() {
    let fixture = fixture().await;
    let adapter = Arc::new(FakeAdapter::failing("fake"));
    let registry = ChannelRegistry::new();
    registry.register(adapter.clone()).unwrap();
    let entry = enqueue(
        &fixture.store,
        fixture.workspace_id,
        "retry-1",
        "fake",
        "retry me",
    )
    .await;

    let worker = OutboxWorker::new(fixture.store.clone(), registry, config());
    let first = worker.drain_once(Utc::now()).await;
    assert_eq!(first.retried, 1);
    assert_eq!(first.dead_lettered, 0);
    assert_eq!(adapter.sends(), 1);

    let events = fixture
        .store
        .events_since(fixture.workspace_id, 0, 100)
        .await
        .unwrap();
    let retry = events
        .iter()
        .rev()
        .find(|event| event.kind == EventKind::OutboxQueued)
        .expect("retry event");
    assert_eq!(retry.aggregate_id, entry.id.as_str());
    assert_eq!(retry.payload["transition"], "retry");
    assert!(
        retry.payload["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("simulated transport failure"))
    );

    // Zero backoff in this config makes the row ready again immediately.
    let second = worker.drain_once(Utc::now()).await;
    assert_eq!(second.retried, 1);
    let third = worker.drain_once(Utc::now()).await;
    assert_eq!(third.dead_lettered, 1);
    assert_eq!(third.retried, 0);
    assert_eq!(adapter.sends(), 3);

    let events = fixture
        .store
        .events_since(fixture.workspace_id, 0, 100)
        .await
        .unwrap();
    let dead = events
        .iter()
        .find(|event| event.kind == EventKind::OutboxDeadLettered)
        .expect("dead-letter event");
    assert_eq!(dead.aggregate_id, entry.id.as_str());
    assert_eq!(dead.payload["transition"], "dead_lettered");
}

#[tokio::test]
async fn dead_letter_creates_anomaly_notification_without_message_body() {
    let fixture = fixture().await;
    let adapter = Arc::new(FakeAdapter::failing("fake"));
    let registry = ChannelRegistry::new();
    registry.register(adapter.clone()).unwrap();
    let entry = enqueue(
        &fixture.store,
        fixture.workspace_id,
        "dead-1",
        "fake",
        "secret body text",
    )
    .await;

    let config = OutboxWorkerConfig {
        max_attempts: 1,
        ..config()
    };
    let worker = OutboxWorker::new(fixture.store.clone(), registry, config);
    let stats = worker.drain_once(Utc::now()).await;
    assert_eq!(stats.dead_lettered, 1);
    assert_eq!(stats.retried, 0);

    let events = fixture
        .store
        .events_since(fixture.workspace_id, 0, 100)
        .await
        .unwrap();
    assert!(
        events
            .iter()
            .any(|event| event.kind == EventKind::OutboxDeadLettered
                && event.aggregate_id == entry.id.as_str())
    );

    let notifications = fixture
        .store
        .list_notifications(fixture.workspace_id, false)
        .await
        .unwrap();
    let notification = notifications
        .iter()
        .find(|notification| notification.payload["outbox_id"] == entry.id.as_str())
        .expect("dead-letter notification");
    assert_eq!(notification.category, NotificationCategory::Anomaly);
    assert_eq!(notification.priority, Priority::High);
    assert_eq!(notification.payload["adapter"], "fake");
    assert_eq!(notification.payload["attempts"], 1);
    assert!(
        notification.payload["error"]
            .as_str()
            .is_some_and(|error| error.contains("simulated transport failure"))
    );
    assert!(!notification.body.contains("secret body text"));
    assert!(!notification.title.contains("secret body text"));
    assert!(
        fixture
            .store
            .list_pending_outbox(fixture.workspace_id, 10)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn undelivered_receipt_counts_as_failure() {
    let fixture = fixture().await;
    let adapter = Arc::new(FakeAdapter::undelivered("fake"));
    let registry = ChannelRegistry::new();
    registry.register(adapter.clone()).unwrap();
    enqueue(
        &fixture.store,
        fixture.workspace_id,
        "undelivered-1",
        "fake",
        "hello",
    )
    .await;

    let worker = OutboxWorker::new(fixture.store.clone(), registry, config());
    let stats = worker.drain_once(Utc::now()).await;
    assert_eq!(stats.retried, 1);
    assert_eq!(stats.sent, 0);
    assert!(adapter.messages().is_empty());
}

#[tokio::test]
async fn duplicate_enqueue_deduplicates_and_sends_once() {
    let fixture = fixture().await;
    let adapter = Arc::new(FakeAdapter::new("fake"));
    let registry = ChannelRegistry::new();
    registry.register(adapter.clone()).unwrap();

    let first = enqueue(
        &fixture.store,
        fixture.workspace_id,
        "same-key",
        "fake",
        "only once",
    )
    .await;
    let payload = OutboxPayload::new(
        "fake",
        OutboundMessage::new(fixture.workspace_id, "thread-1", "only once"),
    );
    let (duplicate, inserted) =
        enqueue_outbox(&fixture.store, fixture.workspace_id, "same-key", payload)
            .await
            .unwrap();
    assert!(!inserted);
    assert_eq!(duplicate.id, first.id);

    let events = fixture
        .store
        .events_since(fixture.workspace_id, 0, 100)
        .await
        .unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|event| event.kind == EventKind::OutboxQueued)
            .count(),
        1
    );

    let worker = OutboxWorker::new(fixture.store.clone(), registry, config());
    let stats = worker.drain_once(Utc::now()).await;
    assert_eq!(stats.sent, 1);
    assert_eq!(adapter.sends(), 1);
}

#[tokio::test]
async fn per_adapter_token_bucket_defers_excess_rows() {
    let fixture = fixture().await;
    let adapter = Arc::new(FakeAdapter::new("fake"));
    let registry = ChannelRegistry::new();
    registry.register(adapter.clone()).unwrap();
    enqueue(
        &fixture.store,
        fixture.workspace_id,
        "rate-1",
        "fake",
        "first",
    )
    .await;
    enqueue(
        &fixture.store,
        fixture.workspace_id,
        "rate-2",
        "fake",
        "second",
    )
    .await;

    let config = OutboxWorkerConfig {
        max_per_second_per_adapter: 1,
        ..config()
    };
    let worker = OutboxWorker::new(fixture.store.clone(), registry, config);
    let stats = worker.drain_once(Utc::now()).await;
    assert_eq!(stats.scanned, 2);
    assert_eq!(stats.claimed, 1);
    assert_eq!(stats.sent, 1);
    assert_eq!(stats.rate_limited, 1);
    assert_eq!(adapter.sends(), 1);
    assert_eq!(
        fixture
            .store
            .list_pending_outbox(fixture.workspace_id, 10)
            .await
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn malformed_payload_is_dead_lettered() {
    let fixture = fixture().await;
    let registry = ChannelRegistry::new();
    let entry = OutboxEntry {
        id: OutboxId::new(),
        workspace_id: fixture.workspace_id,
        channel_id: None,
        idempotency_key: "malformed-1".to_owned(),
        payload: json!({"not": "the contract"}),
        state: OutboxState::Pending,
        attempts: 0,
        next_attempt_at: None,
        created_at: Utc::now(),
    };
    fixture.store.enqueue_outbox(entry).await.unwrap();

    let config = OutboxWorkerConfig {
        max_attempts: 1,
        ..config()
    };
    let worker = OutboxWorker::new(fixture.store.clone(), registry, config);
    let stats = worker.drain_once(Utc::now()).await;
    assert_eq!(stats.malformed, 1);
    assert_eq!(stats.dead_lettered, 1);
    assert_eq!(stats.sent, 0);

    let events = fixture
        .store
        .events_since(fixture.workspace_id, 0, 100)
        .await
        .unwrap();
    assert!(
        events
            .iter()
            .any(|event| event.kind == EventKind::OutboxDeadLettered)
    );
}

#[tokio::test]
async fn unknown_adapter_is_retried_then_dead_lettered() {
    let fixture = fixture().await;
    let registry = ChannelRegistry::new();
    let entry = enqueue(
        &fixture.store,
        fixture.workspace_id,
        "unknown-1",
        "missing",
        "hello",
    )
    .await;

    let config = OutboxWorkerConfig {
        max_attempts: 2,
        ..config()
    };
    let worker = OutboxWorker::new(fixture.store.clone(), registry, config);
    let first = worker.drain_once(Utc::now()).await;
    assert_eq!(first.retried, 1);
    let second = worker.drain_once(Utc::now()).await;
    assert_eq!(second.dead_lettered, 1);

    let notifications = fixture
        .store
        .list_notifications(fixture.workspace_id, false)
        .await
        .unwrap();
    let notification = notifications
        .iter()
        .find(|notification| notification.payload["outbox_id"] == entry.id.as_str())
        .expect("dead-letter notification");
    assert_eq!(notification.payload["adapter"], "missing");
    assert!(
        notification.payload["error"]
            .as_str()
            .is_some_and(|error| error.contains("unknown adapter"))
    );
}

#[tokio::test]
async fn requeued_inflight_rows_are_delivered() {
    let fixture = fixture().await;
    let adapter = Arc::new(FakeAdapter::new("fake"));
    let registry = ChannelRegistry::new();
    registry.register(adapter.clone()).unwrap();
    let entry = enqueue(
        &fixture.store,
        fixture.workspace_id,
        "requeue-1",
        "fake",
        "hello",
    )
    .await;
    assert!(fixture.store.claim_outbox(entry.id).await.unwrap());

    assert_eq!(fixture.store.requeue_inflight_outbox().await.unwrap(), 1);

    let worker = OutboxWorker::new(fixture.store.clone(), registry, config());
    let stats = worker.drain_once(Utc::now()).await;
    assert_eq!(stats.scanned, 1);
    assert_eq!(stats.sent, 1);
    assert_eq!(adapter.messages().len(), 1);
}
