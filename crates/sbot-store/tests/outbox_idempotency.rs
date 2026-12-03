//! Property tests for outbox idempotency.
//!
//! Delivery retries may re-submit the same logical message many times. The
//! store must deduplicate on `(workspace_id, idempotency_key)` and return the
//! originally stored entry, regardless of the retry's payload or entry id.

use std::collections::HashMap;

use proptest::prelude::*;
use sbot_domain::{
    Channel, ChannelId, ChannelKind, OutboxEntry, OutboxId, OutboxState, Workspace, WorkspaceId,
};
use sbot_store::Store;
use serde_json::{Value, json};

fn now_ms() -> chrono::DateTime<chrono::Utc> {
    sbot_domain::from_epoch_millis(sbot_domain::epoch_millis(sbot_domain::now()))
}

fn workspace() -> Workspace {
    Workspace {
        id: WorkspaceId::new(),
        name: "Idempotency workspace".to_owned(),
        settings: json!({}),
        created_at: now_ms(),
    }
}

fn outbox(workspace_id: WorkspaceId, key: &str, id: OutboxId, payload: Value) -> OutboxEntry {
    OutboxEntry {
        id,
        workspace_id,
        channel_id: None,
        idempotency_key: key.to_owned(),
        payload,
        state: OutboxState::Pending,
        attempts: 0,
        next_attempt_at: None,
        created_at: now_ms(),
    }
}

fn idempotency_key() -> impl Strategy<Value = String> {
    prop::collection::vec(any::<char>(), 0..=48).prop_map(String::from_iter)
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 48,
        ..ProptestConfig::default()
    })]

    #[test]
    fn outbox_enqueue_is_idempotent_for_arbitrary_keys(
        keys in prop::collection::vec(idempotency_key(), 1..=12),
        payloads in prop::collection::vec(any::<i64>(), 1..=12),
    ) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        runtime.block_on(async move {
            let store = Store::open_in_memory().expect("store");
            let workspace = store.create_workspace(workspace()).await.expect("workspace");
            let mut first_by_key: HashMap<String, (OutboxId, Value)> = HashMap::new();

            for (key, n) in keys.into_iter().zip(payloads) {
                let first = outbox(
                    workspace.id,
                    &key,
                    OutboxId::new(),
                    json!({ "attempt": 1, "n": n }),
                );
                let first_id = first.id;
                let first_payload = first.payload.clone();
                let (entry, inserted) = store.enqueue_outbox(first).await.expect("first insert");

                if let Some((stored_id, stored_payload)) = first_by_key.get(&key) {
                    prop_assert!(!inserted, "duplicate key {key:?} reported inserted");
                    prop_assert_eq!(entry.id, *stored_id);
                    prop_assert_eq!(entry.payload, stored_payload.clone());
                } else {
                    prop_assert!(inserted, "first insert for {key:?} must be inserted");
                    prop_assert_eq!(entry.id, first_id);
                    prop_assert_eq!(entry.payload, first_payload.clone());
                    first_by_key.insert(key.clone(), (first_id, first_payload));
                }

                // A retry with a fresh id and a different payload must still
                // resolve to the originally stored entry.
                let retry = outbox(
                    workspace.id,
                    &key,
                    OutboxId::new(),
                    json!({ "attempt": 2, "n": n, "forged": true }),
                );
                let (retry_entry, retry_inserted) =
                    store.enqueue_outbox(retry).await.expect("retry insert");
                let (stored_id, stored_payload) = first_by_key
                    .get(&key)
                    .expect("key recorded on first insert")
                    .clone();
                prop_assert!(!retry_inserted);
                prop_assert_eq!(retry_entry.id, stored_id);
                prop_assert_eq!(retry_entry.payload, stored_payload);
            }

            let pending = store
                .list_pending_outbox(workspace.id, 100)
                .await
                .expect("pending outbox");
            prop_assert_eq!(pending.len(), first_by_key.len());
            Ok(())
        }).expect("property body");
    }
}

#[tokio::test]
async fn outbox_idempotency_is_scoped_to_workspace() {
    let store = Store::open_in_memory().expect("store");
    let first_workspace = store
        .create_workspace(workspace())
        .await
        .expect("workspace");
    let second_workspace = store
        .create_workspace(workspace())
        .await
        .expect("workspace");

    let first_id = OutboxId::new();
    let (entry, inserted) = store
        .enqueue_outbox(outbox(
            first_workspace.id,
            "shared-key",
            first_id,
            json!({"text": "first"}),
        ))
        .await
        .expect("first workspace");
    assert!(inserted);
    assert_eq!(entry.id, first_id);

    let second_id = OutboxId::new();
    let (entry, inserted) = store
        .enqueue_outbox(outbox(
            second_workspace.id,
            "shared-key",
            second_id,
            json!({"text": "second"}),
        ))
        .await
        .expect("second workspace");
    assert!(
        inserted,
        "the same key in another workspace is a new delivery"
    );
    assert_eq!(entry.id, second_id);

    let (entry, inserted) = store
        .enqueue_outbox(outbox(
            first_workspace.id,
            "shared-key",
            OutboxId::new(),
            json!({"text": "retry"}),
        ))
        .await
        .expect("retry");
    assert!(!inserted);
    assert_eq!(entry.id, first_id);
    assert_eq!(entry.payload, json!({"text": "first"}));
}

#[tokio::test]
async fn outbox_channel_is_part_of_the_stored_entry_not_the_key() {
    let store = Store::open_in_memory().expect("store");
    let workspace = store
        .create_workspace(workspace())
        .await
        .expect("workspace");
    let channel = store
        .ensure_channel(Channel {
            id: ChannelId::new(),
            workspace_id: workspace.id,
            kind: ChannelKind::Cli,
            config: json!({}),
            enabled: true,
            read_position: None,
            created_at: now_ms(),
        })
        .await
        .expect("channel");

    let mut first = outbox(
        workspace.id,
        "channel-key",
        OutboxId::new(),
        json!({"text": "hello"}),
    );
    first.channel_id = Some(channel.id);
    let (stored, inserted) = store.enqueue_outbox(first).await.expect("insert");
    assert!(inserted);
    assert_eq!(stored.channel_id, Some(channel.id));

    let mut retry = outbox(
        workspace.id,
        "channel-key",
        OutboxId::new(),
        json!({"text": "hello again"}),
    );
    retry.channel_id = None;
    let (stored, inserted) = store.enqueue_outbox(retry).await.expect("retry");
    assert!(!inserted);
    assert_eq!(stored.channel_id, Some(channel.id));
}
