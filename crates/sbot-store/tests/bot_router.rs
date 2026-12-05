//! Bot routing persistence: default selection, bindings and the inbound queue.

use sbot_domain::{
    Bot, BotBinding, BotBindingId, BotId, BotKind, Channel, ChannelId, ChannelKind, Trigger,
    TriggerContent, TriggerDisposition, TriggerId, WorkspaceId, now,
};
use sbot_store::{InboundJobState, Store, StoreError};

async fn setup() -> (Store, WorkspaceId, ChannelId) {
    let store = Store::open_in_memory().expect("store");
    let workspace = store
        .get_or_create_default_workspace()
        .await
        .expect("workspace");
    let channel = store
        .ensure_channel(Channel {
            id: ChannelId::new(),
            workspace_id: workspace.id,
            kind: ChannelKind::Cli,
            config: serde_json::json!({}),
            enabled: true,
            read_position: None,
            created_at: now(),
        })
        .await
        .expect("channel");
    (store, workspace.id, channel.id)
}

fn bot(workspace_id: WorkspaceId, name: &str) -> Bot {
    Bot {
        id: BotId::new(),
        workspace_id,
        name: name.to_owned(),
        instructions: String::new(),
        model: None,
        is_default: false,
        kind: BotKind::User,
        created_at: now(),
        updated_at: now(),
    }
}

fn binding(
    workspace_id: WorkspaceId,
    bot_id: BotId,
    channel_id: Option<ChannelId>,
    thread_id: Option<sbot_domain::ThreadId>,
) -> BotBinding {
    BotBinding {
        id: BotBindingId::new(),
        workspace_id,
        bot_id,
        channel_id,
        thread_id,
        created_at: now(),
    }
}

fn trigger(
    workspace_id: WorkspaceId,
    channel_id: ChannelId,
    thread_id: sbot_domain::ThreadId,
    external_id: &str,
) -> Trigger {
    Trigger {
        id: TriggerId::new(),
        workspace_id,
        channel_id,
        thread_id,
        external_id: Some(external_id.to_owned()),
        actor: Some("alice".to_owned()),
        content: TriggerContent::text("hello"),
        disposition: TriggerDisposition::Pending,
        received_at: now(),
    }
}

#[tokio::test]
async fn first_bot_defaults_and_bindings_resolve_thread_then_channel() {
    let (store, workspace, channel_id) = setup().await;
    let first = store
        .create_bot(bot(workspace, "Atlas"))
        .await
        .expect("first bot");
    let second = store
        .create_bot(bot(workspace, "Borealis"))
        .await
        .expect("second bot");
    assert!(first.is_default);
    assert!(!second.is_default);

    let thread_a = store
        .get_or_create_thread(channel_id, "thread-a", None)
        .await
        .expect("thread a");
    let thread_b = store
        .get_or_create_thread(channel_id, "thread-b", None)
        .await
        .expect("thread b");

    store
        .create_bot_binding(binding(workspace, second.id, Some(channel_id), None))
        .await
        .expect("channel binding");
    store
        .create_bot_binding(binding(workspace, first.id, None, Some(thread_a.id)))
        .await
        .expect("thread binding");

    assert_eq!(
        store
            .resolve_bot_binding(workspace, channel_id, thread_a.id)
            .await
            .expect("resolve thread"),
        Some(first.id)
    );
    assert_eq!(
        store
            .resolve_bot_binding(workspace, channel_id, thread_b.id)
            .await
            .expect("resolve channel"),
        Some(second.id)
    );

    let updated = store
        .set_default_bot(workspace, second.id)
        .await
        .expect("set default");
    assert!(updated.is_default);
    assert_eq!(
        store
            .get_default_bot(workspace)
            .await
            .expect("default")
            .expect("bot")
            .id,
        second.id
    );

    let invalid = store
        .create_bot_binding(binding(
            workspace,
            first.id,
            Some(channel_id),
            Some(thread_a.id),
        ))
        .await;
    assert!(matches!(invalid, Err(StoreError::Validation(_))));
}

#[tokio::test]
async fn inbound_jobs_claim_retry_and_settle() {
    let (store, workspace, channel_id) = setup().await;
    let bot = store
        .create_bot(bot(workspace, "Atlas"))
        .await
        .expect("bot");
    let thread = store
        .get_or_create_thread(channel_id, "queue-thread", None)
        .await
        .expect("thread");
    let trigger = trigger(workspace, channel_id, thread.id, "msg-queue");
    let (trigger, inserted) = store.insert_trigger(trigger).await.expect("insert trigger");
    assert!(inserted);
    store
        .enqueue_inbound_job(workspace, bot.id, trigger.id, now())
        .await
        .expect("enqueue");

    assert_eq!(
        store.pending_inbound_count(bot.id).await.expect("pending"),
        1
    );
    let jobs = store
        .claim_inbound_jobs(bot.id, 10, now())
        .await
        .expect("claim");
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].trigger_id, trigger.id);
    assert_eq!(
        store.pending_inbound_count(bot.id).await.expect("pending"),
        0
    );

    let state = store
        .retry_inbound_job(&jobs[0].id, "model down", now())
        .await
        .expect("retry");
    assert_eq!(state, InboundJobState::Pending);
    let jobs = store
        .claim_inbound_jobs(bot.id, 10, now())
        .await
        .expect("reclaim");
    assert_eq!(jobs.len(), 1);
    store
        .settle_inbound_job(&jobs[0].id, InboundJobState::Done, None)
        .await
        .expect("settle");
    assert_eq!(
        store.pending_inbound_count(bot.id).await.expect("pending"),
        0
    );

    let accepted = store
        .update_trigger_disposition(trigger.id, TriggerDisposition::Accepted)
        .await
        .expect("accept trigger");
    assert_eq!(accepted.disposition, TriggerDisposition::Accepted);
    let invalid = store
        .update_trigger_disposition(trigger.id, TriggerDisposition::Filtered)
        .await;
    assert!(matches!(invalid, Err(StoreError::InvalidTransition { .. })));
}

#[tokio::test]
async fn stale_claims_are_requeued() {
    let (store, workspace, channel_id) = setup().await;
    let bot = store
        .create_bot(bot(workspace, "Atlas"))
        .await
        .expect("bot");
    let thread = store
        .get_or_create_thread(channel_id, "stale-thread", None)
        .await
        .expect("thread");
    let (trigger, _) = store
        .insert_trigger(trigger(workspace, channel_id, thread.id, "msg-stale"))
        .await
        .expect("trigger");
    store
        .enqueue_inbound_job(workspace, bot.id, trigger.id, now())
        .await
        .expect("enqueue");
    let jobs = store
        .claim_inbound_jobs(bot.id, 10, now())
        .await
        .expect("claim");
    assert_eq!(jobs.len(), 1);

    let requeued = store
        .requeue_stale_inbound_jobs(now() + chrono::Duration::seconds(1), now())
        .await
        .expect("requeue");
    assert_eq!(requeued, 1);
    let jobs = store
        .claim_inbound_jobs(bot.id, 10, now())
        .await
        .expect("reclaim");
    assert_eq!(jobs.len(), 1);
}
