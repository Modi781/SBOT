//! Task-completion replies delivered through the outbox.
//!
//! The dispatcher subscribes to committed engine events. When a task bound to
//! a Feishu or email thread reaches a terminal state (or a terminal run reports
//! a result), it queues one [`OutboundMessage`] through the outbox. Feishu
//! replies target the newest inbound trigger message id so the answer lands in
//! the original thread; email replies carry reply metadata and the full report.
//!
//! Delivery is idempotent: the outbox idempotency key is
//! `task:<task_id>:run:<run_id>:<terminal_state>`, and both `task_reported`
//! and `task_state_changed` normalize to the same terminal state. Repeated
//! events therefore never enqueue a duplicate row. CLI and unknown channels
//! are skipped.
//!
//! Logs contain ids and adapter names only, never report bodies.

use std::str::FromStr;
use std::sync::Arc;

use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use thiserror::Error;
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

use sbot_channels::OutboundMessage;
use sbot_domain::{
    Channel, ChannelKind, EventEnvelope, EventKind, OutboxEntry, Run, RunId, Task, TaskId,
    TaskState, Thread, Trigger,
};
use sbot_engine::EngineApi;
use sbot_server::{OutboxPayload, enqueue_outbox};
use sbot_store::{Store, StoreError};

/// Alias matching the engine event contract consumed here.
pub type EngineEvent = EventEnvelope;

/// Maximum number of words in one Feishu reply.
pub const FEISHU_REPLY_MAX_WORDS: usize = 100;

/// Failures while resolving an event or queueing its reply.
#[derive(Debug, Error)]
pub enum ReplyError {
    #[error("store error: {0}")]
    Store(#[from] StoreError),
    #[error("invalid event payload: {0}")]
    InvalidEvent(String),
}

/// Resolved task/run pair and the normalized terminal state used in the key.
struct ReplyTarget {
    task: Task,
    run: Run,
    terminal_state: &'static str,
}

/// Terminal event selected from the envelope.
enum TerminalEvent {
    Task(TaskId, TaskState),
    Report(TaskId, RunId),
}

/// Queues task-completion replies for Feishu and email threads.
pub struct ReplyDispatcher {
    store: Arc<Store>,
}

impl ReplyDispatcher {
    pub fn new(store: Arc<Store>) -> Self {
        Self { store }
    }

    /// Handle one committed engine event.
    ///
    /// Returns `Some(entry)` when a reply is queued (or was already queued
    /// under the same idempotency key) and `None` for unrelated events and
    /// channels. Store and payload failures surface as [`ReplyError`] so the
    /// caller can log them without crashing the daemon.
    pub async fn handle_event(
        &self,
        event: &EngineEvent,
    ) -> Result<Option<OutboxEntry>, ReplyError> {
        let Some(terminal) = classify_event(event)? else {
            return Ok(None);
        };
        let Some(target) = self.resolve_target(terminal).await? else {
            return Ok(None);
        };
        let Some(thread_id) = target.task.thread_id else {
            return Ok(None);
        };
        let Some(thread) = self.store.get_thread(thread_id).await? else {
            return Ok(None);
        };
        let Some(channel) = self.store.get_channel(thread.channel_id).await? else {
            return Ok(None);
        };
        let adapter = match channel.kind {
            ChannelKind::Feishu => "feishu",
            ChannelKind::Email => "email",
            _ => return Ok(None),
        };
        let latest_trigger = self.latest_inbound_trigger(thread_id).await?;
        let Some((idempotency_key, message)) =
            build_reply(&target, &thread, &channel, latest_trigger.as_ref())
        else {
            return Ok(None);
        };

        let (entry, inserted) = enqueue_outbox(
            &self.store,
            target.task.workspace_id,
            idempotency_key,
            OutboxPayload::new(adapter, message),
        )
        .await?;
        if inserted {
            tracing::info!(
                task_id = %target.task.id,
                run_id = %target.run.id,
                adapter,
                "task completion reply queued"
            );
        } else {
            tracing::debug!(
                task_id = %target.task.id,
                run_id = %target.run.id,
                adapter,
                "task completion reply already queued"
            );
        }
        Ok(Some(entry))
    }

    async fn resolve_target(
        &self,
        terminal: TerminalEvent,
    ) -> Result<Option<ReplyTarget>, ReplyError> {
        match terminal {
            TerminalEvent::Task(task_id, state) => {
                let Some(task) = self.store.get_task(task_id).await? else {
                    return Ok(None);
                };
                let runs = self.store.list_runs(task_id).await?;
                let Some(run) = runs.into_iter().next_back() else {
                    return Ok(None);
                };
                Ok(Some(ReplyTarget {
                    task,
                    run,
                    terminal_state: task_state_key(state),
                }))
            }
            TerminalEvent::Report(task_id, run_id) => {
                let Some(task) = self.store.get_task(task_id).await? else {
                    return Ok(None);
                };
                let Some(run) = self.store.get_run(run_id).await? else {
                    return Ok(None);
                };
                let terminal_state = if task.state.is_terminal() {
                    Some(task_state_key(task.state))
                } else if run.state.is_terminal() {
                    Some(run_state_key(run.state))
                } else {
                    // The report event precedes the terminal state writes;
                    // the later task_state_changed event will queue the reply.
                    None
                };
                let Some(terminal_state) = terminal_state else {
                    return Ok(None);
                };
                Ok(Some(ReplyTarget {
                    task,
                    run,
                    terminal_state,
                }))
            }
        }
    }

    async fn latest_inbound_trigger(
        &self,
        thread_id: sbot_domain::ThreadId,
    ) -> Result<Option<Trigger>, ReplyError> {
        let triggers = self.store.list_triggers(thread_id).await?;
        Ok(triggers.into_iter().rev().find(|trigger| {
            trigger
                .external_id
                .as_deref()
                .is_some_and(|id| !id.trim().is_empty())
        }))
    }
}

/// Spawn the dispatcher. It owns its cancellation token and exits on cancel or
/// when the engine broadcast closes. Failures are logged, never propagated.
pub fn spawn_reply_dispatcher(
    store: Arc<Store>,
    engine: Arc<dyn EngineApi>,
    cancel: CancellationToken,
) -> tokio::task::JoinHandle<()> {
    let dispatcher = ReplyDispatcher::new(store);
    let mut events = engine.subscribe();
    tokio::spawn(async move {
        loop {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => break,
                received = events.recv() => match received {
                    Ok(event) => {
                        if let Err(error) = dispatcher.handle_event(&event).await {
                            tracing::warn!(
                                error = %error,
                                event = %event.id,
                                "task completion reply failed"
                            );
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(missed)) => {
                        tracing::warn!(
                            missed,
                            "task reply dispatcher lagged; some events were skipped"
                        );
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        }
        tracing::debug!("task reply dispatcher stopped");
    })
}

fn classify_event(event: &EngineEvent) -> Result<Option<TerminalEvent>, ReplyError> {
    match event.kind {
        EventKind::TaskStateChanged => {
            let task_id = parse_id(&event.payload, "task_id")?;
            let state: TaskState = deserialize_field(&event.payload, "to")?;
            if !state.is_terminal() {
                return Ok(None);
            }
            Ok(Some(TerminalEvent::Task(task_id, state)))
        }
        EventKind::TaskReported => {
            let task_id = parse_id(&event.payload, "task_id")?;
            let run_id = parse_id(&event.payload, "run_id")?;
            Ok(Some(TerminalEvent::Report(task_id, run_id)))
        }
        _ => Ok(None),
    }
}

fn parse_id<T>(payload: &Value, field: &str) -> Result<T, ReplyError>
where
    T: FromStr,
{
    let raw = payload
        .get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| ReplyError::InvalidEvent(format!("missing {field}")))?;
    raw.parse::<T>()
        .map_err(|_| ReplyError::InvalidEvent(format!("invalid {field}: {raw}")))
}

fn deserialize_field<T>(payload: &Value, field: &str) -> Result<T, ReplyError>
where
    T: DeserializeOwned,
{
    let value = payload
        .get(field)
        .cloned()
        .ok_or_else(|| ReplyError::InvalidEvent(format!("missing {field}")))?;
    serde_json::from_value(value)
        .map_err(|error| ReplyError::InvalidEvent(format!("invalid {field}: {error}")))
}

fn task_state_key(state: TaskState) -> &'static str {
    match state {
        TaskState::Done => "done",
        TaskState::Failed => "failed",
        TaskState::Cancelled => "cancelled",
        TaskState::Rejected => "rejected",
        _ => "terminal",
    }
}

fn run_state_key(state: sbot_domain::RunState) -> &'static str {
    match state {
        sbot_domain::RunState::Completed => "done",
        sbot_domain::RunState::Failed => "failed",
        sbot_domain::RunState::Cancelled => "cancelled",
        _ => "terminal",
    }
}

/// Build the outbox key and message for one terminal target.
fn build_reply(
    target: &ReplyTarget,
    thread: &Thread,
    channel: &Channel,
    latest_trigger: Option<&Trigger>,
) -> Option<(String, OutboundMessage)> {
    let summary = target
        .run
        .report
        .as_ref()
        .map(|report| report.summary.trim())
        .unwrap_or_default();
    let reply_to = latest_trigger.and_then(|trigger| {
        trigger
            .external_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
    });

    let mut metadata = Map::new();
    metadata.insert("source".to_owned(), json!("task_reply"));
    metadata.insert("task_id".to_owned(), json!(target.task.id));
    metadata.insert("run_id".to_owned(), json!(target.run.id));
    metadata.insert("state".to_owned(), json!(target.terminal_state));
    if let Some(reply_to) = reply_to {
        metadata.insert("reply_to_message_id".to_owned(), json!(reply_to));
    }

    let text = match channel.kind {
        ChannelKind::Feishu => feishu_reply_text(&target.task, target.terminal_state, summary),
        ChannelKind::Email => {
            metadata.insert(
                "subject".to_owned(),
                json!(email_reply_subject(thread, &target.task)),
            );
            if let Some(actor) = latest_trigger
                .and_then(|trigger| trigger.actor.as_deref())
                .map(str::trim)
                .filter(|actor| actor.contains('@'))
            {
                metadata.insert("to".to_owned(), json!(actor));
            }
            email_reply_text(&target.task, target.terminal_state, summary)
        }
        _ => return None,
    };

    let message = OutboundMessage::new(target.task.workspace_id, thread.external_id.clone(), text)
        .with_metadata(Value::Object(metadata));
    let key = format!(
        "task:{}:run:{}:{}",
        target.task.id, target.run.id, target.terminal_state
    );
    Some((key, message))
}

fn feishu_reply_text(task: &Task, state: &str, summary: &str) -> String {
    let header = format!("Task \"{}\": {}.", task.title.trim(), state);
    let combined = if summary.is_empty() {
        header
    } else {
        format!("{header}\n{summary}")
    };
    truncate_words(&combined, FEISHU_REPLY_MAX_WORDS)
}

fn email_reply_text(task: &Task, state: &str, summary: &str) -> String {
    if summary.is_empty() {
        format!(
            "Task: {}\nState: {}\n\nNo report was provided.",
            task.title, state
        )
    } else {
        format!("Task: {}\nState: {}\n\n{summary}", task.title, state)
    }
}

fn email_reply_subject(thread: &Thread, task: &Task) -> String {
    let base = thread
        .title
        .as_deref()
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .or_else(|| {
            let title = task.title.trim();
            (!title.is_empty()).then_some(title)
        })
        .unwrap_or(thread.external_id.as_str());
    if base.to_ascii_lowercase().starts_with("re:") {
        base.to_owned()
    } else {
        format!("Re: {base}")
    }
}

/// Keep at most `max_words` whitespace-separated words.
fn truncate_words(text: &str, max_words: usize) -> String {
    text.split_whitespace()
        .take(max_words)
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    use chrono::Utc;
    use sbot_domain::{
        Mandate, RunState, TaskReport, TriggerContent, TriggerDisposition, WorkspaceId,
    };

    struct Fixture {
        store: Arc<Store>,
        workspace_id: WorkspaceId,
        task_id: TaskId,
        run_id: RunId,
        trigger_id: String,
    }

    async fn fixture(kind: ChannelKind, with_trigger: bool) -> Fixture {
        let store = Arc::new(Store::open_in_memory().expect("in-memory store"));
        let workspace = store
            .get_or_create_default_workspace()
            .await
            .expect("workspace");
        let channel = store
            .ensure_channel(Channel {
                id: sbot_domain::ChannelId::new(),
                workspace_id: workspace.id,
                kind: kind.clone(),
                config: json!({}),
                enabled: true,
                read_position: None,
                created_at: Utc::now(),
            })
            .await
            .expect("channel");
        let external_thread = match kind {
            ChannelKind::Email => "thread@example.com",
            _ => "oc_chat_1",
        };
        let thread = store
            .get_or_create_thread(channel.id, external_thread, Some("Q3 budget"))
            .await
            .expect("thread");
        let now = Utc::now();
        let task = Task {
            id: TaskId::new(),
            workspace_id: workspace.id,
            thread_id: Some(thread.id),
            title: "Summarize the budget".to_owned(),
            state: TaskState::Proposed,
            mandate: Mandate::for_task("summarize the budget", "user"),
            policy_version: 1,
            created_at: now,
            ended_at: None,
        };
        let run = Run {
            id: RunId::new(),
            task_id: task.id,
            state: RunState::Starting,
            model: None,
            started_at: now,
            ended_at: None,
            report: None,
        };
        let (task, run) = store
            .create_task_with_run(task, run)
            .await
            .expect("task and run");
        store
            .update_task_state(task.id, TaskState::Running, Some("started"))
            .await
            .expect("running task");
        store
            .update_run_state(run.id, RunState::Running, Some("started"))
            .await
            .expect("running run");

        let trigger_id = if with_trigger {
            let external_id = match kind {
                ChannelKind::Email => "<inbound@example.com>",
                _ => "om_inbound_1",
            };
            let trigger = Trigger {
                id: sbot_domain::TriggerId::new(),
                workspace_id: workspace.id,
                channel_id: channel.id,
                thread_id: thread.id,
                external_id: Some(external_id.to_owned()),
                actor: Some(match kind {
                    ChannelKind::Email => "user@example.com".to_owned(),
                    _ => "ou_user".to_owned(),
                }),
                content: TriggerContent::text("please summarize"),
                disposition: TriggerDisposition::Accepted,
                received_at: now,
            };
            store.insert_trigger(trigger).await.expect("trigger");
            external_id.to_owned()
        } else {
            String::new()
        };

        Fixture {
            store,
            workspace_id: workspace.id,
            task_id: task.id,
            run_id: run.id,
            trigger_id,
        }
    }

    async fn finish_done(fixture: &Fixture, summary: &str) {
        let report = TaskReport {
            summary: summary.to_owned(),
            artifacts: Vec::new(),
            cost_micros: 10,
            duration_ms: 500,
            citations: Vec::new(),
        };
        fixture
            .store
            .set_run_report(fixture.run_id, report)
            .await
            .expect("report");
        fixture
            .store
            .update_run_state(fixture.run_id, RunState::Completed, Some("done"))
            .await
            .expect("completed run");
        fixture
            .store
            .update_task_state(fixture.task_id, TaskState::Done, Some("done"))
            .await
            .expect("done task");
    }

    fn report_event(fixture: &Fixture) -> EngineEvent {
        EventEnvelope::new(
            fixture.workspace_id,
            10,
            EventKind::TaskReported,
            fixture.run_id.as_str(),
            json!({
                "run_id": fixture.run_id,
                "task_id": fixture.task_id,
                "report": { "summary": "done" },
            }),
        )
    }

    fn done_event(fixture: &Fixture) -> EngineEvent {
        EventEnvelope::new(
            fixture.workspace_id,
            11,
            EventKind::TaskStateChanged,
            fixture.task_id.as_str(),
            json!({
                "task_id": fixture.task_id,
                "from": "running",
                "to": "done",
                "reason": "completed",
            }),
        )
    }

    #[tokio::test]
    async fn feishu_reply_targets_the_original_message_and_enqueues_once() {
        let fixture = fixture(ChannelKind::Feishu, true).await;
        finish_done(&fixture, "The budget is balanced.").await;
        let dispatcher = ReplyDispatcher::new(Arc::clone(&fixture.store));

        let entry = dispatcher
            .handle_event(&report_event(&fixture))
            .await
            .expect("report event")
            .expect("reply queued");
        assert!(entry.idempotency_key.contains(&fixture.task_id.to_string()));

        let queued = fixture
            .store
            .list_pending_outbox(fixture.workspace_id, 10)
            .await
            .expect("pending outbox");
        assert_eq!(queued.len(), 1);
        assert_eq!(queued[0].payload["adapter"], json!("feishu"));
        assert_eq!(
            queued[0].payload["message"]["metadata"]["reply_to_message_id"],
            json!(fixture.trigger_id)
        );
        assert_eq!(
            queued[0].payload["message"]["thread_external_id"],
            json!("oc_chat_1")
        );
        let text = queued[0].payload["message"]["text"]
            .as_str()
            .expect("reply text");
        assert!(text.split_whitespace().count() <= FEISHU_REPLY_MAX_WORDS);
        assert!(text.contains("The budget is balanced."));

        // The paired terminal event and a repeated report event must not
        // enqueue another row.
        dispatcher
            .handle_event(&done_event(&fixture))
            .await
            .expect("done event");
        dispatcher
            .handle_event(&report_event(&fixture))
            .await
            .expect("repeated report event");
        let queued = fixture
            .store
            .list_pending_outbox(fixture.workspace_id, 10)
            .await
            .expect("pending outbox");
        assert_eq!(queued.len(), 1);
    }

    #[tokio::test]
    async fn feishu_reply_is_bounded_to_100_words() {
        let fixture = fixture(ChannelKind::Feishu, true).await;
        let long_summary = (1..=150)
            .map(|index| format!("word{index}"))
            .collect::<Vec<_>>()
            .join(" ");
        finish_done(&fixture, &long_summary).await;
        let dispatcher = ReplyDispatcher::new(Arc::clone(&fixture.store));

        dispatcher
            .handle_event(&done_event(&fixture))
            .await
            .expect("event")
            .expect("reply queued");

        let queued = fixture
            .store
            .list_pending_outbox(fixture.workspace_id, 10)
            .await
            .expect("pending outbox");
        let text = queued[0].payload["message"]["text"]
            .as_str()
            .expect("reply text");
        assert!(text.split_whitespace().count() <= FEISHU_REPLY_MAX_WORDS);
        assert!(text.contains("word1 "));
        assert!(!text.contains("word150"));
    }

    #[tokio::test]
    async fn cli_channel_is_skipped() {
        let fixture = fixture(ChannelKind::Cli, true).await;
        finish_done(&fixture, "done").await;
        let dispatcher = ReplyDispatcher::new(Arc::clone(&fixture.store));

        assert!(
            dispatcher
                .handle_event(&done_event(&fixture))
                .await
                .expect("event")
                .is_none()
        );
        assert!(
            fixture
                .store
                .list_pending_outbox(fixture.workspace_id, 10)
                .await
                .expect("pending outbox")
                .is_empty()
        );
    }

    #[tokio::test]
    async fn email_reply_includes_subject_and_full_report() {
        let fixture = fixture(ChannelKind::Email, true).await;
        let long_summary = (1..=150)
            .map(|index| format!("word{index}"))
            .collect::<Vec<_>>()
            .join(" ");
        finish_done(&fixture, &long_summary).await;
        let dispatcher = ReplyDispatcher::new(Arc::clone(&fixture.store));

        dispatcher
            .handle_event(&done_event(&fixture))
            .await
            .expect("event")
            .expect("reply queued");

        let queued = fixture
            .store
            .list_pending_outbox(fixture.workspace_id, 10)
            .await
            .expect("pending outbox");
        assert_eq!(queued.len(), 1);
        assert_eq!(queued[0].payload["adapter"], json!("email"));
        assert_eq!(
            queued[0].payload["message"]["metadata"]["subject"],
            json!("Re: Q3 budget")
        );
        assert_eq!(
            queued[0].payload["message"]["metadata"]["reply_to_message_id"],
            json!(fixture.trigger_id)
        );
        let text = queued[0].payload["message"]["text"]
            .as_str()
            .expect("reply text");
        assert!(
            text.contains(&long_summary),
            "email report must not truncate"
        );
    }

    #[tokio::test]
    async fn non_terminal_events_are_skipped() {
        let fixture = fixture(ChannelKind::Feishu, true).await;
        let dispatcher = ReplyDispatcher::new(Arc::clone(&fixture.store));
        let event = EventEnvelope::new(
            fixture.workspace_id,
            3,
            EventKind::TaskStateChanged,
            fixture.task_id.as_str(),
            json!({
                "task_id": fixture.task_id,
                "from": "running",
                "to": "waiting_approval",
            }),
        );

        assert!(
            dispatcher
                .handle_event(&event)
                .await
                .expect("event")
                .is_none()
        );
        assert!(
            fixture
                .store
                .list_pending_outbox(fixture.workspace_id, 10)
                .await
                .expect("pending outbox")
                .is_empty()
        );
    }
}
