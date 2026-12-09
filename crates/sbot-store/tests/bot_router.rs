//! Bot routing persistence: default selection, bindings and the inbound queue.

use sbot_domain::{
    Bot, BotBinding, BotBindingId, BotId, BotKind, BotMessage, BotMessageId, BotMessageRole,
    Channel, ChannelId, ChannelKind, Mandate, Run, RunId, RunState, Task, TaskId, TaskState,
    Trigger, TriggerContent, TriggerDisposition, TriggerId, WorkspaceId, now,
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
        worker_model: None,
        reasoning_effort: None,
        approval_mode: sbot_domain::ApprovalMode::default(),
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

fn task(workspace_id: WorkspaceId, bot_id: BotId) -> Task {
    Task {
        id: TaskId::new(),
        workspace_id,
        thread_id: None,
        title: "Bot-owned work".to_owned(),
        state: TaskState::Proposed,
        mandate: Mandate::for_task("do the work", "user"),
        policy_version: 1,
        device_id: None,
        project_id: None,
        skill_id: None,
        bot_id: Some(bot_id),
        memory_mode: Default::default(),
        created_at: now(),
        ended_at: None,
    }
}

fn run(task_id: TaskId) -> Run {
    Run {
        id: RunId::new(),
        task_id,
        state: RunState::Starting,
        model: Some("test-model".to_owned()),
        started_at: now(),
        ended_at: None,
        report: None,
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

#[tokio::test]
async fn bot_threads_summarise_the_newest_message_per_thread() {
    let (store, workspace, channel_id) = setup().await;
    let bot = store
        .create_bot(bot(workspace, "Atlas"))
        .await
        .expect("bot");
    let thread_a = store
        .get_or_create_thread(channel_id, "thread-a", None)
        .await
        .expect("thread a");
    let thread_b = store
        .get_or_create_thread(channel_id, "thread-b", None)
        .await
        .expect("thread b");
    let base = now();
    for (thread, role, content, offset) in [
        (thread_a.id, BotMessageRole::Event, "first event", 0),
        (thread_a.id, BotMessageRole::Assistant, "latest reply", 20),
        (thread_b.id, BotMessageRole::User, "other thread", 10),
    ] {
        store
            .insert_bot_message(BotMessage {
                id: BotMessageId::new(),
                bot_id: bot.id,
                workspace_id: workspace,
                role,
                content: content.to_owned(),
                task_id: None,
                task_state: None,
                thread_id: Some(thread),
                channel_id: Some(channel_id),
                trigger_id: None,
                dedupe_key: None,
                metadata: serde_json::json!({}),
                created_at: base + chrono::Duration::milliseconds(offset),
            })
            .await
            .expect("message");
    }
    // Chat messages without a thread never create a switcher entry.
    store
        .insert_bot_message(BotMessage {
            id: BotMessageId::new(),
            bot_id: bot.id,
            workspace_id: workspace,
            role: BotMessageRole::User,
            content: "main chat".to_owned(),
            task_id: None,
            task_state: None,
            thread_id: None,
            channel_id: None,
            trigger_id: None,
            dedupe_key: None,
            metadata: serde_json::json!({}),
            created_at: base + chrono::Duration::milliseconds(30),
        })
        .await
        .expect("chat message");

    let threads = store.list_bot_threads(bot.id, 10).await.expect("threads");
    assert_eq!(threads.len(), 2);
    assert_eq!(threads[0].thread_id, thread_a.id);
    assert_eq!(threads[0].message_count, 2);
    assert_eq!(threads[0].last_role, BotMessageRole::Assistant);
    assert_eq!(threads[0].preview, "latest reply");
    assert_eq!(threads[0].channel_id, Some(channel_id));
    assert_eq!(threads[1].thread_id, thread_b.id);
    assert_eq!(threads[1].message_count, 1);
    assert_eq!(threads[1].last_role, BotMessageRole::User);

    let limited = store.list_bot_threads(bot.id, 1).await.expect("limited");
    assert_eq!(limited.len(), 1);
    assert_eq!(limited[0].thread_id, thread_a.id);
}

#[tokio::test]
async fn deleting_a_bot_promotes_the_next_default_and_detaches_tasks() {
    let (store, workspace, channel_id) = setup().await;
    let first = store
        .create_bot(bot(workspace, "Atlas"))
        .await
        .expect("first");
    let second = store
        .create_bot(bot(workspace, "Borealis"))
        .await
        .expect("second");
    assert!(first.is_default);
    store
        .create_bot_binding(binding(workspace, first.id, Some(channel_id), None))
        .await
        .expect("binding");
    store
        .insert_bot_message(BotMessage {
            id: BotMessageId::new(),
            bot_id: first.id,
            workspace_id: workspace,
            role: BotMessageRole::User,
            content: "hello".to_owned(),
            task_id: None,
            task_state: None,
            thread_id: None,
            channel_id: None,
            trigger_id: None,
            dedupe_key: None,
            metadata: serde_json::json!({}),
            created_at: now(),
        })
        .await
        .expect("message");
    let task = task(workspace, first.id);
    store
        .create_task_with_run(task.clone(), run(task.id))
        .await
        .expect("task");
    assert!(
        store
            .has_active_bot_tasks(first.id)
            .await
            .expect("active tasks")
    );

    let deleted = store
        .delete_bot(first.id)
        .await
        .expect("delete first")
        .expect("row");
    assert_eq!(deleted.bot.id, first.id);
    assert_eq!(deleted.promoted_default, Some(second.id));
    assert!(
        !store
            .has_active_bot_tasks(first.id)
            .await
            .expect("active tasks")
    );
    let detached = store.get_task(task.id).await.expect("task").expect("row");
    assert_eq!(detached.bot_id, None);
    assert!(store.get_bot(first.id).await.expect("get").is_none());
    assert!(
        store
            .list_bot_bindings(workspace, None)
            .await
            .expect("bindings")
            .is_empty()
    );
    assert!(
        store
            .list_bot_messages(first.id, 10)
            .await
            .expect("messages")
            .is_empty()
    );
    let bots = store.list_bots(workspace).await.expect("bots");
    assert_eq!(bots.len(), 1);
    assert_eq!(bots[0].id, second.id);
    assert!(bots[0].is_default);

    let deleted = store
        .delete_bot(second.id)
        .await
        .expect("delete second")
        .expect("row");
    assert_eq!(deleted.promoted_default, None);
    assert!(store.list_bots(workspace).await.expect("bots").is_empty());
}

#[tokio::test]
async fn transcript_pages_and_read_marks_follow_the_newest_message() {
    use sbot_domain::{ApprovalMode, ReasoningEffort};

    let (store, workspace, _) = setup().await;
    let bot = store
        .create_bot(bot(workspace, "Pager"))
        .await
        .expect("bot");
    let base = sbot_domain::epoch_millis(now());
    let mut ids = Vec::new();
    for index in 0..5 {
        let message = store
            .insert_bot_message(BotMessage {
                id: BotMessageId::new(),
                bot_id: bot.id,
                workspace_id: workspace,
                role: if index == 4 {
                    BotMessageRole::User
                } else {
                    BotMessageRole::Assistant
                },
                content: format!("message {index}"),
                task_id: None,
                task_state: None,
                thread_id: None,
                channel_id: None,
                trigger_id: None,
                dedupe_key: None,
                metadata: serde_json::json!({}),
                created_at: sbot_domain::from_epoch_millis(base + index * 10),
            })
            .await
            .expect("message");
        ids.push(message.id);
    }

    let (latest, has_more) = store
        .list_bot_messages_page(bot.id, None, None, 2)
        .await
        .expect("latest page");
    assert!(has_more);
    assert_eq!(
        latest.iter().map(|message| message.id).collect::<Vec<_>>(),
        vec![ids[3], ids[4]]
    );

    let (older, has_more) = store
        .list_bot_messages_page(bot.id, None, Some(ids[3]), 2)
        .await
        .expect("older page");
    assert!(has_more);
    assert_eq!(
        older.iter().map(|message| message.id).collect::<Vec<_>>(),
        vec![ids[1], ids[2]]
    );

    let (oldest, has_more) = store
        .list_bot_messages_page(bot.id, None, Some(ids[1]), 2)
        .await
        .expect("oldest page");
    assert!(!has_more);
    assert_eq!(
        oldest.iter().map(|message| message.id).collect::<Vec<_>>(),
        vec![ids[0]]
    );

    // The user's own message never counts as unread.
    assert_eq!(store.bot_unread_count(bot.id).await.expect("unread"), 4);
    let conversations = store
        .list_bot_conversations(workspace)
        .await
        .expect("conversations");
    assert_eq!(conversations.len(), 1);
    assert_eq!(conversations[0].unread, 4);
    assert_eq!(conversations[0].preview, "message 4");

    // Marking the third message read covers the first three.
    assert_eq!(
        store
            .mark_bot_read(bot.id, Some(ids[2]))
            .await
            .expect("mark"),
        1
    );
    assert_eq!(
        store.bot_read_mark(bot.id).await.expect("mark"),
        Some(ids[2])
    );
    // A stale mark never moves the watermark backwards.
    assert_eq!(
        store
            .mark_bot_read(bot.id, Some(ids[0]))
            .await
            .expect("mark"),
        1
    );
    // Marking the whole transcript clears the badge.
    assert_eq!(store.mark_bot_read(bot.id, None).await.expect("mark"), 0);

    let updated = store
        .update_bot(Bot {
            reasoning_effort: Some(ReasoningEffort::High),
            approval_mode: ApprovalMode::FullAccess,
            model: Some("provider/model".to_owned()),
            ..store.get_bot(bot.id).await.expect("get").expect("row")
        })
        .await
        .expect("update");
    assert_eq!(updated.reasoning_effort, Some(ReasoningEffort::High));
    assert_eq!(updated.approval_mode, ApprovalMode::FullAccess);
    assert_eq!(updated.model.as_deref(), Some("provider/model"));
}

#[tokio::test]
async fn worker_model_round_trips_and_clears() {
    let (store, workspace, _) = setup().await;
    let mut row = bot(workspace, "Worker Model");
    row.model = Some("provider/router".to_owned());
    row.worker_model = Some("provider/worker".to_owned());
    let created = store.create_bot(row).await.expect("bot");
    assert_eq!(created.worker_model.as_deref(), Some("provider/worker"));

    let current = store.get_bot(created.id).await.expect("get").expect("row");
    let updated = store
        .update_bot(Bot {
            worker_model: None,
            ..current
        })
        .await
        .expect("update");
    assert!(updated.worker_model.is_none());
}
