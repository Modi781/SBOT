//! Watch rule evaluation through `submit_inbound`.

use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use tempfile::TempDir;

use sbot_domain::{
    ChannelKind, TaskId, TaskState, Watch, WatchAction, WatchCondition, WatchFeedback, WatchHit,
    WatchHitId, WatchId, WatchOutcome, WorkspaceId, now,
};
use sbot_engine::{Engine, EngineApi, EngineConfig, EngineDeps, InboundEvent};
use sbot_memory::{MemoryPort, MemoryService, MemorySettings, StoreMemoryRepository};
use sbot_model::{Capabilities, Gateway, MockProvider, ModelSpec, Role};
use sbot_policy::PolicyEngine;
use sbot_store::Store;
use sbot_tools::ToolRegistry;

fn test_spec() -> ModelSpec {
    ModelSpec {
        id: "test".to_owned(),
        display_name: "Test".to_owned(),
        context_window: 200_000,
        max_output_tokens: 8_192,
        enabled: true,
        capabilities: Capabilities {
            streaming: true,
            tool_calls: true,
            parallel_tool_calls: true,
            vision: false,
            reasoning: true,
            json_mode: true,
            embeddings: false,
        },
        pricing: None,
        reasoning: None,
    }
}

struct Harness {
    engine: Arc<Engine>,
    store: Arc<Store>,
    workspace: WorkspaceId,
    _dir: TempDir,
}

async fn build_harness(router: Arc<MockProvider>) -> Harness {
    let dir = TempDir::new().expect("tempdir");
    let store = Arc::new(Store::open_in_memory().expect("store"));

    let mut gateway = Gateway::empty();
    gateway.register_provider(router);
    gateway.register_model("router", test_spec());
    gateway.set_role_model(Role::Router, "router/test");
    gateway.register_provider(Arc::new(MockProvider::echo().with_id("worker")));
    gateway.register_model("worker", test_spec());
    let gateway = Arc::new(gateway);

    let memory: Arc<dyn MemoryPort> = Arc::new(MemoryService::new(
        Arc::new(StoreMemoryRepository::new(Arc::clone(&store))),
        MemorySettings::default(),
    ));

    let engine = Engine::new(
        EngineDeps {
            store: Arc::clone(&store),

            model_gateway: Arc::new(sbot_engine::ModelGatewayService::empty(store.clone())),
            gateway,
            tools: Arc::new(ToolRegistry::builtin()),
            policy: Arc::new(PolicyEngine::from_default_toml().expect("policy")),
            memory,
        },
        EngineConfig {
            workspace_root: dir.path().to_path_buf(),
            worker_model: Some("worker/test".to_owned()),
            inbound_batch_window: Duration::ZERO,
            bot_route_timeout: Duration::from_secs(2),
            ..Default::default()
        },
    );
    engine.start().await.expect("start");
    let workspace = store
        .list_workspaces()
        .await
        .expect("workspaces")
        .first()
        .expect("default workspace")
        .id;
    Harness {
        engine,
        store,
        workspace,
        _dir: dir,
    }
}

fn reply_ignore() -> Vec<sbot_model::CompletionEvent> {
    vec![
        sbot_model::CompletionEvent::TextDelta(
            r#"{"decision":"ignore","reason":"watch test"}"#.to_owned(),
        ),
        sbot_model::CompletionEvent::Done,
    ]
}

fn inbound(
    channel: ChannelKind,
    external_id: &str,
    thread: &str,
    actor: &str,
    text: &str,
) -> InboundEvent {
    InboundEvent {
        workspace_id: None,
        channel,
        external_id: external_id.to_owned(),
        thread_external_id: thread.to_owned(),
        actor: Some(actor.to_owned()),
        text: text.to_owned(),
        metadata: json!({}),
        trust: None,
    }
}

async fn wait_filtered(harness: &Harness, thread_external: &str) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let threads = harness
            .store
            .list_threads(harness.workspace)
            .await
            .expect("threads");
        if let Some(thread) = threads
            .iter()
            .find(|thread| thread.external_id == thread_external)
        {
            let triggers = harness
                .store
                .list_triggers(thread.id)
                .await
                .expect("triggers");
            if triggers
                .iter()
                .any(|trigger| trigger.disposition == sbot_domain::TriggerDisposition::Filtered)
            {
                return;
            }
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for a filtered trigger"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn create_watch(
    store: &Store,
    workspace: WorkspaceId,
    name: &str,
    action: WatchAction,
    condition: WatchCondition,
    cooldown_secs: u64,
) -> Watch {
    create_watch_with_cap(store, workspace, name, action, condition, cooldown_secs, 0).await
}

async fn create_watch_with_cap(
    store: &Store,
    workspace: WorkspaceId,
    name: &str,
    action: WatchAction,
    condition: WatchCondition,
    cooldown_secs: u64,
    max_hits_per_hour: u32,
) -> Watch {
    store
        .create_watch(Watch {
            id: WatchId::new(),
            workspace_id: workspace,
            name: name.to_owned(),
            enabled: true,
            condition,
            action,
            cooldown_secs,
            max_hits_per_hour,
            created_by: "local".to_owned(),
            created_at: now(),
            updated_at: now(),
        })
        .await
        .expect("create watch")
}

fn keyword_condition(keyword: &str) -> WatchCondition {
    WatchCondition {
        keywords_all: vec![keyword.to_owned()],
        ..Default::default()
    }
}

async fn wait_task_done(store: &Store, task_id: TaskId) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let task = store
            .get_task(task_id)
            .await
            .expect("get task")
            .expect("task exists");
        if task.state == TaskState::Done {
            return;
        }
        assert!(
            !task.state.is_terminal(),
            "task failed before completion: {:?}",
            task.state
        );
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for task {task_id}; state {:?}",
            task.state
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn watch_keyword_and_channel_match_creates_notification() {
    let router = Arc::new(MockProvider::scripted_with_id(
        "router",
        vec![reply_ignore()],
    ));
    let harness = build_harness(router.clone()).await;
    let watch = create_watch(
        &harness.store,
        harness.workspace,
        "Deploy alert",
        WatchAction::Notify,
        WatchCondition {
            channel_kinds: vec![ChannelKind::Cli],
            keywords_all: vec!["deploy".to_owned()],
            ..Default::default()
        },
        0,
    )
    .await;

    let outcome = harness
        .engine
        .submit_inbound(inbound(
            ChannelKind::Cli,
            "msg-watch-notify",
            "thread-watch-notify",
            "alice",
            "deploy failed in prod",
        ))
        .await
        .expect("inbound");
    // Notify is additive: the bot still owns the disposition.
    assert_eq!(outcome.disposition, "queued");
    wait_filtered(&harness, "thread-watch-notify").await;
    assert_eq!(router.requests().len(), 1);

    let notifications = harness
        .store
        .list_notifications(harness.workspace, false)
        .await
        .expect("notifications");
    assert_eq!(notifications.len(), 1);
    assert_eq!(notifications[0].title, "Watch: Deploy alert");
    assert_eq!(notifications[0].body, "deploy failed in prod");
    assert_eq!(notifications[0].why, "watch Deploy alert");
    assert_eq!(notifications[0].payload["watch_id"], json!(watch.id));
    assert_eq!(notifications[0].payload["channel"], "cli");

    let hits = harness
        .store
        .list_watch_hits(harness.workspace, Some(watch.id), 10)
        .await
        .expect("hits");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].outcome, WatchOutcome::Notified);
    assert_eq!(hits[0].payload["actor"], "alice");
    assert_eq!(hits[0].payload["channel"], "cli");
    assert!(hits[0].task_id.is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn watch_auto_task_bypasses_router_and_creates_task() {
    // No router script: calling the router would fail the test's expectation.
    let router = Arc::new(MockProvider::scripted_with_id("router", Vec::new()));
    let harness = build_harness(router.clone()).await;
    let watch = create_watch(
        &harness.store,
        harness.workspace,
        "Deploy task",
        WatchAction::AutoTask,
        keyword_condition("deploy"),
        0,
    )
    .await;

    let outcome = harness
        .engine
        .submit_inbound(inbound(
            ChannelKind::Cli,
            "msg-watch-task",
            "thread-watch-task",
            "alice",
            "deploy failed in prod",
        ))
        .await
        .expect("inbound");
    assert!(outcome.accepted);
    assert_eq!(outcome.disposition, "watch_task");
    let task_id = outcome.task_id.expect("task id");
    wait_task_done(&harness.store, task_id).await;
    assert_eq!(
        router.requests().len(),
        0,
        "auto_task must bypass router eval"
    );

    let task = harness
        .store
        .get_task(task_id)
        .await
        .expect("task")
        .expect("task exists");
    assert_eq!(task.title, "Deploy task: deploy failed in prod");
    assert_eq!(task.mandate.goal, "deploy failed in prod");

    let hits = harness
        .store
        .list_watch_hits(harness.workspace, Some(watch.id), 10)
        .await
        .expect("hits");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].outcome, WatchOutcome::TaskCreated);
    assert_eq!(hits[0].task_id, Some(task_id));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn watch_ignore_returns_ungated_outcome_without_task() {
    let router = Arc::new(MockProvider::scripted_with_id("router", Vec::new()));
    let harness = build_harness(router.clone()).await;
    let watch = create_watch(
        &harness.store,
        harness.workspace,
        "Drop chatter",
        WatchAction::Ignore,
        keyword_condition("noise"),
        0,
    )
    .await;

    let outcome = harness
        .engine
        .submit_inbound(inbound(
            ChannelKind::Cli,
            "msg-watch-ignore",
            "thread-watch-ignore",
            "alice",
            "noise from CI",
        ))
        .await
        .expect("inbound");
    assert!(!outcome.accepted);
    assert_eq!(outcome.disposition, "watch_ignored");
    assert!(outcome.task_id.is_none());
    assert_eq!(router.requests().len(), 0);

    assert!(
        harness
            .store
            .list_tasks(harness.workspace, None, 10)
            .await
            .expect("tasks")
            .is_empty()
    );
    assert!(
        harness
            .store
            .list_notifications(harness.workspace, false)
            .await
            .expect("notifications")
            .is_empty()
    );
    let hits = harness
        .store
        .list_watch_hits(harness.workspace, Some(watch.id), 10)
        .await
        .expect("hits");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].outcome, WatchOutcome::Ignored);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn watch_cooldown_suppresses_second_hit() {
    let router = Arc::new(MockProvider::scripted_with_id(
        "router",
        vec![reply_ignore(), reply_ignore()],
    ));
    let harness = build_harness(router.clone()).await;
    let watch = create_watch(
        &harness.store,
        harness.workspace,
        "Cooldown alert",
        WatchAction::Notify,
        keyword_condition("deploy"),
        3_600,
    )
    .await;

    harness
        .engine
        .submit_inbound(inbound(
            ChannelKind::Cli,
            "msg-cooldown-1",
            "thread-cooldown",
            "alice",
            "deploy failed",
        ))
        .await
        .expect("first inbound");
    harness
        .engine
        .submit_inbound(inbound(
            ChannelKind::Cli,
            "msg-cooldown-2",
            "thread-cooldown",
            "alice",
            "deploy failed again",
        ))
        .await
        .expect("second inbound");

    assert_eq!(
        harness
            .store
            .list_notifications(harness.workspace, false)
            .await
            .expect("notifications")
            .len(),
        1
    );
    let hits = harness
        .store
        .list_watch_hits(harness.workspace, Some(watch.id), 10)
        .await
        .expect("hits");
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].outcome, WatchOutcome::Suppressed);
    assert_eq!(hits[0].payload["reason"], "cooldown");
    assert_eq!(hits[1].outcome, WatchOutcome::Notified);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn watch_non_match_has_no_side_effects() {
    let router = Arc::new(MockProvider::scripted_with_id(
        "router",
        vec![reply_ignore()],
    ));
    let harness = build_harness(router.clone()).await;
    let watch = create_watch(
        &harness.store,
        harness.workspace,
        "Deploy only",
        WatchAction::Notify,
        keyword_condition("deploy"),
        0,
    )
    .await;

    let outcome = harness
        .engine
        .submit_inbound(inbound(
            ChannelKind::Cli,
            "msg-watch-miss",
            "thread-watch-miss",
            "alice",
            "hello there",
        ))
        .await
        .expect("inbound");
    assert_eq!(outcome.disposition, "queued");
    wait_filtered(&harness, "thread-watch-miss").await;
    assert!(
        harness
            .store
            .list_watch_hits(harness.workspace, Some(watch.id), 10)
            .await
            .expect("hits")
            .is_empty()
    );
    assert!(
        harness
            .store
            .list_notifications(harness.workspace, false)
            .await
            .expect("notifications")
            .is_empty()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn watch_actor_and_channel_filters_are_enforced() {
    let router = Arc::new(MockProvider::scripted_with_id(
        "router",
        vec![reply_ignore(), reply_ignore(), reply_ignore()],
    ));
    let harness = build_harness(router).await;
    let watch = create_watch(
        &harness.store,
        harness.workspace,
        "Alice email",
        WatchAction::Notify,
        WatchCondition {
            channel_kinds: vec![ChannelKind::Email],
            actors: vec!["alice".to_owned()],
            keywords_all: Vec::new(),
            keywords_any: Vec::new(),
            case_insensitive: true,
        },
        0,
    )
    .await;

    harness
        .engine
        .submit_inbound(inbound(
            ChannelKind::Cli,
            "msg-filter-cli",
            "thread-filter-cli",
            "alice",
            "deploy failed",
        ))
        .await
        .expect("cli inbound");
    harness
        .engine
        .submit_inbound(inbound(
            ChannelKind::Email,
            "msg-filter-email-bob",
            "thread-filter-email-bob",
            "bob",
            "deploy failed",
        ))
        .await
        .expect("email bob inbound");
    harness
        .engine
        .submit_inbound(inbound(
            ChannelKind::Email,
            "msg-filter-email-alice",
            "thread-filter-email-alice",
            "alice",
            "deploy failed",
        ))
        .await
        .expect("email alice inbound");

    let hits = harness
        .store
        .list_watch_hits(harness.workspace, Some(watch.id), 10)
        .await
        .expect("hits");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].outcome, WatchOutcome::Notified);
    assert_eq!(hits[0].payload["channel"], "email");
    assert_eq!(hits[0].payload["actor"], "alice");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn watch_auto_task_wins_and_records_other_matches_as_suppressed() {
    let router = Arc::new(MockProvider::scripted_with_id("router", Vec::new()));
    let harness = build_harness(router.clone()).await;
    let notify = create_watch(
        &harness.store,
        harness.workspace,
        "Notify rule",
        WatchAction::Notify,
        keyword_condition("deploy"),
        0,
    )
    .await;
    let ignore = create_watch(
        &harness.store,
        harness.workspace,
        "Ignore rule",
        WatchAction::Ignore,
        keyword_condition("deploy"),
        0,
    )
    .await;
    let auto = create_watch(
        &harness.store,
        harness.workspace,
        "Auto rule",
        WatchAction::AutoTask,
        keyword_condition("deploy"),
        0,
    )
    .await;

    let outcome = harness
        .engine
        .submit_inbound(inbound(
            ChannelKind::Cli,
            "msg-watch-priority",
            "thread-watch-priority",
            "alice",
            "deploy failed",
        ))
        .await
        .expect("inbound");
    assert_eq!(outcome.disposition, "watch_task");
    assert_eq!(router.requests().len(), 0);
    assert_eq!(
        harness
            .store
            .list_tasks(harness.workspace, None, 10)
            .await
            .expect("tasks")
            .len(),
        1,
        "only the AutoTask watch may create a task"
    );

    let hits = harness
        .store
        .list_watch_hits(harness.workspace, None, 10)
        .await
        .expect("hits");
    assert_eq!(hits.len(), 3, "every matching watch records a hit");
    let notify_hit = hits.iter().find(|hit| hit.watch_id == notify.id).unwrap();
    let ignore_hit = hits.iter().find(|hit| hit.watch_id == ignore.id).unwrap();
    let auto_hit = hits.iter().find(|hit| hit.watch_id == auto.id).unwrap();
    assert_eq!(notify_hit.outcome, WatchOutcome::Suppressed);
    assert_eq!(notify_hit.payload["reason"], "auto_task_priority");
    assert_eq!(ignore_hit.outcome, WatchOutcome::Suppressed);
    assert_eq!(ignore_hit.payload["reason"], "auto_task_priority");
    assert_eq!(auto_hit.outcome, WatchOutcome::TaskCreated);
    assert_eq!(auto_hit.task_id, outcome.task_id);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn watch_hourly_cap_suppresses_actionable_hits_and_recovers() {
    let router = Arc::new(MockProvider::scripted_with_id("router", Vec::new()));
    let harness = build_harness(router.clone()).await;
    let watch = create_watch_with_cap(
        &harness.store,
        harness.workspace,
        "Capped task",
        WatchAction::AutoTask,
        keyword_condition("deploy"),
        0,
        2,
    )
    .await;

    for index in 1..=4 {
        harness
            .engine
            .submit_inbound(inbound(
                ChannelKind::Cli,
                &format!("msg-cap-{index}"),
                "thread-cap",
                "alice",
                "deploy failed",
            ))
            .await
            .expect("inbound");
    }

    let hits = harness
        .store
        .list_watch_hits(harness.workspace, Some(watch.id), 10)
        .await
        .expect("hits");
    assert_eq!(hits.len(), 4, "every match is audited");
    let capped = hits
        .iter()
        .filter(|hit| {
            hit.outcome == WatchOutcome::Suppressed && hit.payload["reason"] == "hourly_cap"
        })
        .count();
    let created = hits
        .iter()
        .filter(|hit| hit.outcome == WatchOutcome::TaskCreated)
        .count();
    assert_eq!(capped, 2, "hits after the cap are suppressed");
    assert_eq!(created, 2, "only the first two matches act");
    assert!(
        hits.iter().all(|hit| hit.payload["max_hits_per_hour"] == 2),
        "each hit snapshots the configured cap"
    );
    assert_eq!(
        harness
            .store
            .list_tasks(harness.workspace, None, 10)
            .await
            .expect("tasks")
            .len(),
        2,
        "suppressed hits must not create tasks"
    );
    assert_eq!(router.requests().len(), 0, "auto_task bypasses routing");

    // A fresh watch with one actionable hit older than the rolling hour is
    // immediately usable again; recency, not the row count, drives the cap.
    let recovered = create_watch_with_cap(
        &harness.store,
        harness.workspace,
        "Recovered task",
        WatchAction::AutoTask,
        keyword_condition("deploy"),
        0,
        1,
    )
    .await;
    let old_hit = WatchHit {
        id: WatchHitId::new(),
        watch_id: recovered.id,
        workspace_id: harness.workspace,
        trigger_id: hits[0].trigger_id,
        matched_at: now() - chrono::Duration::hours(2),
        action: WatchAction::AutoTask,
        outcome: WatchOutcome::TaskCreated,
        task_id: None,
        feedback: Some(WatchFeedback::Useful),
        payload: json!({"reason": "old actionable hit"}),
    };
    let old_hit_id = old_hit.id;
    harness.store.record_watch_hit(old_hit).await.unwrap();

    harness
        .engine
        .submit_inbound(inbound(
            ChannelKind::Cli,
            "msg-cap-recovered",
            "thread-cap",
            "alice",
            "deploy failed",
        ))
        .await
        .expect("recovered inbound");
    let recovered_hits = harness
        .store
        .list_watch_hits(harness.workspace, Some(recovered.id), 10)
        .await
        .expect("recovered hits");
    assert_eq!(recovered_hits.len(), 2);
    assert_eq!(
        recovered_hits
            .iter()
            .filter(|hit| { hit.outcome == WatchOutcome::TaskCreated && hit.id != old_hit_id })
            .count(),
        1,
        "the old hit is outside the rolling hour, so this match acts"
    );
    assert_eq!(
        recovered_hits
            .iter()
            .find(|hit| hit.id == old_hit_id)
            .unwrap()
            .feedback,
        Some(WatchFeedback::Useful),
        "feedback survives the hit projection"
    );

    // Once the recovered watch has one actionable hit in the window, its
    // next match is suppressed with the hourly reason.
    harness
        .engine
        .submit_inbound(inbound(
            ChannelKind::Cli,
            "msg-cap-recovered-2",
            "thread-cap",
            "alice",
            "deploy failed",
        ))
        .await
        .expect("capped inbound");
    let recovered_hits = harness
        .store
        .list_watch_hits(harness.workspace, Some(recovered.id), 10)
        .await
        .expect("recovered hits");
    assert_eq!(recovered_hits.len(), 3);
    assert_eq!(
        recovered_hits
            .iter()
            .filter(|hit| {
                hit.outcome == WatchOutcome::Suppressed && hit.payload["reason"] == "hourly_cap"
            })
            .count(),
        1,
        "the second match inside the hour is capped"
    );
    assert_eq!(
        recovered_hits
            .iter()
            .filter(|hit| { hit.outcome == WatchOutcome::TaskCreated && hit.id != old_hit_id })
            .count(),
        1
    );
}
