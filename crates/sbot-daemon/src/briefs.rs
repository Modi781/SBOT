//! Scheduled daily and weekly briefs.
//!
//! A brief is a compact summary of completed work, pending decisions,
//! anomalies and recent cost. It is persisted to the inbox as a notification
//! and, when configured, delivered to enabled Feishu and email channels through
//! the outbox.
//!
//! Scheduling is local-time based. [`is_due`] decides once per local day (or on
//! one configured weekday for weekly briefs). The last run timestamp is stored
//! in a small `0600` JSON file so a daemon restart does not duplicate a brief,
//! and both the notification and outbox inserts are idempotent by date.
//!
//! Logs contain counts and adapter names only, never notification text.

use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Datelike, Local, Timelike, Utc, Weekday};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thiserror::Error;
use tokio_util::sync::CancellationToken;

use sbot_channels::OutboundMessage;
use sbot_domain::{
    Channel, ChannelKind, Notification, NotificationCategory, NotificationId, NotificationState,
    Priority, WorkspaceId,
};
use sbot_engine::{Brief, build_brief};
use sbot_server::{OutboxPayload, enqueue_outbox};
use sbot_store::{Store, StoreError};

/// Enables scheduled briefs. Defaults to enabled; `0`, `false`, `no` or `off`
/// disables the scheduler entirely.
pub const ENV_BRIEF_ENABLED: &str = "SBOT_BRIEF_ENABLED";
/// Local hour (0-23) at which a brief becomes due.
pub const ENV_BRIEF_HOUR: &str = "SBOT_BRIEF_HOUR";
/// Local minute (0-59) at which a brief becomes due.
pub const ENV_BRIEF_MINUTE: &str = "SBOT_BRIEF_MINUTE";
/// `1` for a weekly brief, `0` for a daily brief.
pub const ENV_BRIEF_WEEKLY: &str = "SBOT_BRIEF_WEEKLY";
/// Local weekday for weekly briefs (`Mon`/`Monday`, `Tue`, ...).
pub const ENV_BRIEF_WEEKDAY: &str = "SBOT_BRIEF_WEEKDAY";

/// Default brief hour.
pub const DEFAULT_BRIEF_HOUR: u32 = 9;
/// Default brief minute.
pub const DEFAULT_BRIEF_MINUTE: u32 = 0;
/// Default weekly brief weekday.
pub const DEFAULT_BRIEF_WEEKDAY: Weekday = Weekday::Mon;
/// Scheduler poll interval.
pub const BRIEF_POLL_INTERVAL: Duration = Duration::from_secs(60);
/// Cost is summed over at most this many recent tasks, matching metrics.
pub const BRIEF_COST_TASK_LIMIT: usize = 500;
/// Maximum length of an outbound IM brief, in words.
pub const BRIEF_MAX_WORDS: usize = 100;
/// State file name inside the daemon data directory.
pub const BRIEF_STATE_FILE: &str = "brief_last.json";

const BRIEF_KIND: &str = "brief";

/// Local-time schedule for daily or weekly briefs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BriefSchedule {
    /// Local hour, `0..=23`.
    pub hour: u32,
    /// Local minute, `0..=59`.
    pub minute: u32,
    /// When true, deliver only on `weekday`.
    pub weekly: bool,
    /// Local weekday for weekly briefs.
    pub weekday: Weekday,
}

impl Default for BriefSchedule {
    fn default() -> Self {
        Self {
            hour: DEFAULT_BRIEF_HOUR,
            minute: DEFAULT_BRIEF_MINUTE,
            weekly: false,
            weekday: DEFAULT_BRIEF_WEEKDAY,
        }
    }
}

impl BriefSchedule {
    /// Build a schedule and validate the configured time.
    pub fn new(hour: u32, minute: u32, weekly: bool, weekday: Weekday) -> Result<Self, BriefError> {
        let schedule = Self {
            hour,
            minute,
            weekly,
            weekday,
        };
        schedule.validate()?;
        Ok(schedule)
    }

    /// Reject out-of-range hours and minutes.
    pub fn validate(&self) -> Result<(), BriefError> {
        if self.hour >= 24 {
            return Err(BriefError::Schedule(format!(
                "{} must be 0-23, got {}",
                ENV_BRIEF_HOUR, self.hour
            )));
        }
        if self.minute >= 60 {
            return Err(BriefError::Schedule(format!(
                "{} must be 0-59, got {}",
                ENV_BRIEF_MINUTE, self.minute
            )));
        }
        Ok(())
    }

    /// Read the schedule from the environment, falling back to defaults.
    pub fn from_env() -> Result<Self, BriefError> {
        let hour = env_u32(ENV_BRIEF_HOUR, DEFAULT_BRIEF_HOUR)?;
        let minute = env_u32(ENV_BRIEF_MINUTE, DEFAULT_BRIEF_MINUTE)?;
        let weekly = env_bool(ENV_BRIEF_WEEKLY, false)?;
        let weekday = match std::env::var(ENV_BRIEF_WEEKDAY) {
            Ok(value) if !value.trim().is_empty() => parse_weekday(value.trim())?,
            _ => DEFAULT_BRIEF_WEEKDAY,
        };
        Self::new(hour, minute, weekly, weekday)
    }

    /// Like [`BriefSchedule::from_env`], but returns `None` when
    /// [`ENV_BRIEF_ENABLED`] disables scheduling.
    pub fn from_env_optional() -> Result<Option<Self>, BriefError> {
        if !env_bool(ENV_BRIEF_ENABLED, true)? {
            return Ok(None);
        }
        Self::from_env().map(Some)
    }
}

/// Errors from schedule parsing, state persistence and brief delivery.
#[derive(Debug, Error)]
pub enum BriefError {
    #[error("invalid brief schedule: {0}")]
    Schedule(String),
    #[error("store error: {0}")]
    Store(#[from] StoreError),
    #[error("brief state file {path}: {source}")]
    StateIo {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("invalid brief state file {path}: {message}")]
    StateFormat { path: PathBuf, message: String },
}

/// Outcome of one delivery attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BriefDelivery {
    /// Whether a new inbox notification was stored.
    pub notification_created: bool,
    /// Number of new outbox rows queued for enabled channels.
    pub outbox_queued: usize,
}

/// Whether a brief is due at `now`.
///
/// A brief is due once per local day at or after the configured local time,
/// and, for weekly briefs, only on the configured weekday. A last run from an
/// earlier local day does not block today's brief; a run on the same local day
/// always does.
pub fn is_due(
    last_run_at: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
    schedule: &BriefSchedule,
) -> bool {
    let local_now = now.with_timezone(&Local);
    if let Some(last_run_at) = last_run_at {
        let last_local = last_run_at.with_timezone(&Local);
        if last_local.date_naive() >= local_now.date_naive() {
            return false;
        }
    }
    if schedule.weekly && local_now.weekday() != schedule.weekday {
        return false;
    }
    (local_now.hour(), local_now.minute()) >= (schedule.hour, schedule.minute)
}

/// Concise outbound IM text for a brief.
pub fn brief_message(brief: &Brief) -> String {
    let text = format!(
        "Brief: {} completed, {} waiting for you, {} anomalies. Cost: {} micros. \
         Open the console inbox to act.",
        brief.completed, brief.pending_decisions, brief.anomalies, brief.cost_micros
    );
    truncate_words(&text, BRIEF_MAX_WORDS)
}

/// Build a brief from undismissed notifications and bounded receipt cost.
pub async fn build_daily_brief(
    store: &Store,
    workspace_id: WorkspaceId,
    now: DateTime<Utc>,
) -> Result<Brief, StoreError> {
    let notifications = store.list_notifications(workspace_id, false).await?;
    let tasks = store
        .list_tasks(workspace_id, None, BRIEF_COST_TASK_LIMIT)
        .await?;
    let mut cost_micros = 0u64;
    for task in tasks {
        if let Some(receipt) = store.get_receipt(task.id).await? {
            for action in &receipt.actions {
                cost_micros = cost_micros.saturating_add(action.cost_micros);
            }
        }
    }
    Ok(build_brief(&notifications, cost_micros, now))
}

/// Store a daily brief in the inbox and queue it for enabled channels.
pub async fn deliver_brief(
    store: &Store,
    workspace_id: WorkspaceId,
    brief: &Brief,
    now: DateTime<Utc>,
) -> Result<BriefDelivery, StoreError> {
    deliver_brief_with_kind(store, workspace_id, brief, now, false).await
}

/// Like [`deliver_brief`], with an explicit daily/weekly title.
pub async fn deliver_brief_with_kind(
    store: &Store,
    workspace_id: WorkspaceId,
    brief: &Brief,
    now: DateTime<Utc>,
    weekly: bool,
) -> Result<BriefDelivery, StoreError> {
    let date = brief_date(now);
    let title = if weekly {
        "Weekly brief"
    } else {
        "Daily brief"
    };
    let payload = json!({
        "kind": BRIEF_KIND,
        "brief_date": date,
        "weekly": weekly,
        "completed": brief.completed,
        "pending_decisions": brief.pending_decisions,
        "anomalies": brief.anomalies,
        "cost_micros": brief.cost_micros,
    });

    let notification_created = if has_brief_for_date(store, workspace_id, &date).await? {
        false
    } else {
        store
            .create_notification(Notification {
                id: NotificationId::new(),
                workspace_id,
                user_id: "local".to_owned(),
                category: NotificationCategory::NeedsDecision,
                priority: Priority::Normal,
                state: NotificationState::Queued,
                title: title.to_owned(),
                body: brief.summary.clone(),
                why: "scheduled brief".to_owned(),
                payload,
                created_at: now,
                read_at: None,
                snoozed_until: None,
                batch_id: None,
            })
            .await?;
        true
    };

    let text = brief_message(brief);
    let mut outbox_queued = 0;
    for channel in store.list_channels(workspace_id).await? {
        if !channel.enabled {
            continue;
        }
        let adapter = match channel.kind {
            ChannelKind::Feishu => "feishu",
            ChannelKind::Email => "email",
            _ => continue,
        };
        let Some(address) = channel_address(&channel) else {
            tracing::debug!(
                channel_id = %channel.id,
                adapter,
                "brief delivery skipped: channel has no address"
            );
            continue;
        };
        let mut message = OutboundMessage::new(workspace_id, address, text.clone());
        if adapter == "email" {
            message = message.with_metadata(json!({
                "subject": format!("SBOT {title} {date}"),
            }));
        }
        let (_, inserted) = enqueue_outbox(
            store,
            workspace_id,
            format!("brief:{date}:{adapter}"),
            OutboxPayload::new(adapter, message),
        )
        .await?;
        if inserted {
            outbox_queued += 1;
        }
    }

    Ok(BriefDelivery {
        notification_created,
        outbox_queued,
    })
}

/// Spawn the scheduled-brief loop.
///
/// The first tick runs immediately, then every [`BRIEF_POLL_INTERVAL`]. Each
/// tick reads `state_path` before deciding whether a brief is due, then writes
/// the run timestamp atomically. Failures are logged and retried on the next
/// tick; they never propagate to the daemon.
pub fn spawn_brief_scheduler(
    store: Arc<Store>,
    state_path: PathBuf,
    schedule: BriefSchedule,
    cancel: CancellationToken,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(BRIEF_POLL_INTERVAL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => break,
                _ = ticker.tick() => {}
            }
            if let Err(error) = run_brief_tick(&store, &state_path, &schedule, Utc::now()).await {
                tracing::warn!(error = %error, "scheduled brief failed; will retry");
            }
        }
        tracing::debug!("brief scheduler stopped");
    })
}

async fn run_brief_tick(
    store: &Store,
    state_path: &Path,
    schedule: &BriefSchedule,
    now: DateTime<Utc>,
) -> Result<Option<BriefDelivery>, BriefError> {
    let last_run_at = match read_last_run(state_path) {
        Ok(value) => value,
        Err(error) => {
            tracing::warn!(error = %error, "brief scheduler: ignoring unreadable state");
            None
        }
    };
    if !is_due(last_run_at, now, schedule) {
        return Ok(None);
    }

    let workspace = store.get_or_create_default_workspace().await?;
    let brief = build_daily_brief(store, workspace.id, now).await?;
    let delivery =
        deliver_brief_with_kind(store, workspace.id, &brief, now, schedule.weekly).await?;
    tracing::info!(
        completed = brief.completed,
        pending_decisions = brief.pending_decisions,
        anomalies = brief.anomalies,
        cost_micros = brief.cost_micros,
        notification_created = delivery.notification_created,
        outbox_queued = delivery.outbox_queued,
        weekly = schedule.weekly,
        "scheduled brief delivered"
    );
    if let Err(error) = write_last_run(state_path, now) {
        // Delivery is date-idempotent, so retrying after a failed write cannot
        // duplicate notifications or outbox rows.
        tracing::warn!(error = %error, "brief scheduler: failed to persist last run");
    }
    Ok(Some(delivery))
}

async fn has_brief_for_date(
    store: &Store,
    workspace_id: WorkspaceId,
    date: &str,
) -> Result<bool, StoreError> {
    let notifications = store.list_notifications(workspace_id, true).await?;
    Ok(notifications.iter().any(|notification| {
        notification.payload.get("kind").and_then(Value::as_str) == Some(BRIEF_KIND)
            && notification
                .payload
                .get("brief_date")
                .and_then(Value::as_str)
                == Some(date)
    }))
}

fn channel_address(channel: &Channel) -> Option<String> {
    let keys: &[&str] = match channel.kind {
        ChannelKind::Feishu => &[
            "chat_id",
            "chat",
            "chat_external_id",
            "receive_id",
            "thread_external_id",
        ],
        ChannelKind::Email => &["to", "address", "email"],
        _ => return None,
    };
    keys.iter().find_map(|key| {
        channel
            .config
            .get(*key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    })
}

fn brief_date(now: DateTime<Utc>) -> String {
    now.with_timezone(&Local).format("%Y-%m-%d").to_string()
}

fn truncate_words(text: &str, max_words: usize) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.len() <= max_words {
        return text.to_owned();
    }
    words
        .into_iter()
        .take(max_words)
        .collect::<Vec<_>>()
        .join(" ")
}

#[derive(Debug, Serialize, Deserialize)]
struct BriefState {
    last_run_at: DateTime<Utc>,
}

fn read_last_run(path: &Path) -> Result<Option<DateTime<Utc>>, BriefError> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(BriefError::StateIo {
                path: path.to_path_buf(),
                source,
            });
        }
    };
    let state: BriefState =
        serde_json::from_slice(&bytes).map_err(|error| BriefError::StateFormat {
            path: path.to_path_buf(),
            message: error.to_string(),
        })?;
    Ok(Some(state.last_run_at))
}

fn write_last_run(path: &Path, now: DateTime<Utc>) -> Result<(), BriefError> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        std::fs::create_dir_all(parent).map_err(|source| BriefError::StateIo {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    let temporary = path.with_extension("json.tmp");
    let bytes = serde_json::to_vec(&BriefState { last_run_at: now }).map_err(|error| {
        BriefError::StateFormat {
            path: path.to_path_buf(),
            message: error.to_string(),
        }
    })?;

    let mut file = open_private(&temporary).map_err(|source| BriefError::StateIo {
        path: temporary.clone(),
        source,
    })?;
    file.write_all(&bytes)
        .and_then(|()| file.sync_all())
        .map_err(|source| BriefError::StateIo {
            path: temporary.clone(),
            source,
        })?;
    drop(file);
    std::fs::rename(&temporary, path).map_err(|source| BriefError::StateIo {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(())
}

fn open_private(path: &Path) -> io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let file = options.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(file)
}

fn env_u32(name: &str, default: u32) -> Result<u32, BriefError> {
    match std::env::var(name) {
        Ok(value) if !value.trim().is_empty() => {
            let value = value.trim();
            value.parse::<u32>().map_err(|_| {
                BriefError::Schedule(format!("{name} must be a number, got '{value}'"))
            })
        }
        _ => Ok(default),
    }
}

fn env_bool(name: &str, default: bool) -> Result<bool, BriefError> {
    match std::env::var(name) {
        Ok(value) if !value.trim().is_empty() => match value.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" | "on" => Ok(true),
            "0" | "false" | "no" | "off" => Ok(false),
            other => Err(BriefError::Schedule(format!(
                "{name} must be 0 or 1, got '{other}'"
            ))),
        },
        _ => Ok(default),
    }
}

fn parse_weekday(value: &str) -> Result<Weekday, BriefError> {
    let weekday = match value.to_ascii_lowercase().as_str() {
        "mon" | "monday" => Weekday::Mon,
        "tue" | "tues" | "tuesday" => Weekday::Tue,
        "wed" | "wednesday" => Weekday::Wed,
        "thu" | "thur" | "thurs" | "thursday" => Weekday::Thu,
        "fri" | "friday" => Weekday::Fri,
        "sat" | "saturday" => Weekday::Sat,
        "sun" | "sunday" => Weekday::Sun,
        _ => {
            return Err(BriefError::Schedule(format!(
                "{ENV_BRIEF_WEEKDAY} must be a weekday name, got '{value}'"
            )));
        }
    };
    Ok(weekday)
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::ffi::OsString;
    use std::sync::{Mutex, MutexGuard};

    use chrono::TimeZone as _;
    use sbot_domain::{
        ChannelId, Mandate, Receipt, ReceiptAction, ReceiptId, Run, RunId, RunState, Task, TaskId,
        TaskState, UndoState,
    };

    static ENV_LOCK: Mutex<()> = Mutex::new(());
    const ENV_VARS: [&str; 5] = [
        ENV_BRIEF_ENABLED,
        ENV_BRIEF_HOUR,
        ENV_BRIEF_MINUTE,
        ENV_BRIEF_WEEKLY,
        ENV_BRIEF_WEEKDAY,
    ];

    struct EnvSandbox {
        _lock: MutexGuard<'static, ()>,
        saved: Vec<(&'static str, Option<OsString>)>,
    }

    impl EnvSandbox {
        fn new() -> Self {
            let lock = ENV_LOCK.lock().unwrap_or_else(|error| error.into_inner());
            let saved = ENV_VARS
                .iter()
                .map(|name| (*name, std::env::var_os(name)))
                .collect();
            for name in ENV_VARS {
                // Safety: ENV_LOCK serializes every environment mutation in
                // this test module.
                unsafe { std::env::remove_var(name) };
            }
            Self { _lock: lock, saved }
        }

        fn set(&self, name: &'static str, value: &str) {
            // Safety: see `EnvSandbox::new`.
            unsafe { std::env::set_var(name, value) };
        }
    }

    impl Drop for EnvSandbox {
        fn drop(&mut self) {
            for (name, value) in &self.saved {
                match value {
                    // Safety: see `EnvSandbox::new`.
                    Some(value) => unsafe { std::env::set_var(name, value) },
                    None => unsafe { std::env::remove_var(name) },
                }
            }
        }
    }

    fn local_dt(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> DateTime<Utc> {
        Local
            .with_ymd_and_hms(year, month, day, hour, minute, 0)
            .single()
            .expect("valid local time")
            .with_timezone(&Utc)
    }

    fn schedule_at(hour: u32, minute: u32) -> BriefSchedule {
        BriefSchedule {
            hour,
            minute,
            weekly: false,
            weekday: Weekday::Mon,
        }
    }

    fn sample_brief(now: DateTime<Utc>) -> Brief {
        Brief {
            generated_at: now,
            completed: 2,
            pending_decisions: 3,
            anomalies: 1,
            cost_micros: 12_345,
            summary: "2 completed, 3 waiting for you, 1 anomalies".to_owned(),
        }
    }

    struct Fixture {
        store: Arc<Store>,
        workspace_id: WorkspaceId,
    }

    async fn fixture() -> Fixture {
        let store = Arc::new(Store::open_in_memory().expect("in-memory store"));
        let workspace = store
            .get_or_create_default_workspace()
            .await
            .expect("default workspace");
        Fixture {
            store,
            workspace_id: workspace.id,
        }
    }

    async fn add_channel(
        fixture: &Fixture,
        kind: ChannelKind,
        config: Value,
        enabled: bool,
    ) -> Channel {
        fixture
            .store
            .ensure_channel(Channel {
                id: ChannelId::new(),
                workspace_id: fixture.workspace_id,
                kind,
                config,
                enabled,
                read_position: None,
                created_at: Utc::now(),
            })
            .await
            .expect("channel")
    }

    async fn sample_notification(
        fixture: &Fixture,
        category: NotificationCategory,
        state: NotificationState,
        now: DateTime<Utc>,
    ) -> Notification {
        fixture
            .store
            .create_notification(Notification {
                id: NotificationId::new(),
                workspace_id: fixture.workspace_id,
                user_id: "local".to_owned(),
                category,
                priority: Priority::Normal,
                state,
                title: "fixture".to_owned(),
                body: "fixture body".to_owned(),
                why: "fixture".to_owned(),
                payload: json!({}),
                created_at: now,
                read_at: None,
                snoozed_until: None,
                batch_id: None,
            })
            .await
            .expect("notification")
    }

    async fn task_with_cost(fixture: &Fixture, cost_micros: u64, now: DateTime<Utc>) {
        let task = Task {
            id: TaskId::new(),
            workspace_id: fixture.workspace_id,
            thread_id: None,
            title: "fixture task".to_owned(),
            state: TaskState::Proposed,
            mandate: Mandate::for_task("fixture", "user"),
            policy_version: 1,
            device_id: None,
            project_id: None,
            skill_id: None,
            bot_id: None,
            memory_mode: Default::default(),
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
        let (task, _) = fixture
            .store
            .create_task_with_run(task, run)
            .await
            .expect("task and run");
        fixture
            .store
            .upsert_receipt(Receipt {
                id: ReceiptId::new(),
                workspace_id: fixture.workspace_id,
                task_id: task.id,
                actions: vec![ReceiptAction {
                    tool: "fixture".to_owned(),
                    summary: "fixture".to_owned(),
                    arguments_digest: "digest".to_owned(),
                    affected: None,
                    preview: None,
                    result: None,
                    cost_micros,
                    duration_ms: 1,
                    reversible: false,
                    compensated: false,
                    at: now,
                }],
                state: UndoState::NotReversible,
                undo_expires_at: None,
                undone_at: None,
                created_at: now,
            })
            .await
            .expect("receipt");
    }

    #[test]
    fn schedule_defaults_and_env_parsing() {
        let sandbox = EnvSandbox::new();
        assert_eq!(BriefSchedule::from_env().unwrap(), BriefSchedule::default());
        assert_eq!(
            BriefSchedule::from_env_optional().unwrap(),
            Some(BriefSchedule::default())
        );

        sandbox.set(ENV_BRIEF_HOUR, "7");
        sandbox.set(ENV_BRIEF_MINUTE, "30");
        sandbox.set(ENV_BRIEF_WEEKLY, "1");
        sandbox.set(ENV_BRIEF_WEEKDAY, "Friday");
        assert_eq!(
            BriefSchedule::from_env().unwrap(),
            BriefSchedule {
                hour: 7,
                minute: 30,
                weekly: true,
                weekday: Weekday::Fri,
            }
        );
    }

    #[test]
    fn env_disabled_returns_no_schedule() {
        let sandbox = EnvSandbox::new();
        sandbox.set(ENV_BRIEF_ENABLED, "0");
        assert_eq!(BriefSchedule::from_env_optional().unwrap(), None);

        sandbox.set(ENV_BRIEF_ENABLED, "false");
        assert_eq!(BriefSchedule::from_env_optional().unwrap(), None);

        sandbox.set(ENV_BRIEF_ENABLED, "1");
        assert!(BriefSchedule::from_env_optional().unwrap().is_some());
    }

    #[test]
    fn invalid_env_is_rejected() {
        let sandbox = EnvSandbox::new();
        sandbox.set(ENV_BRIEF_HOUR, "24");
        assert!(matches!(
            BriefSchedule::from_env(),
            Err(BriefError::Schedule(_))
        ));

        sandbox.set(ENV_BRIEF_HOUR, "9");
        sandbox.set(ENV_BRIEF_MINUTE, "60");
        assert!(matches!(
            BriefSchedule::from_env(),
            Err(BriefError::Schedule(_))
        ));

        sandbox.set(ENV_BRIEF_MINUTE, "0");
        sandbox.set(ENV_BRIEF_WEEKLY, "maybe");
        assert!(matches!(
            BriefSchedule::from_env(),
            Err(BriefError::Schedule(_))
        ));

        sandbox.set(ENV_BRIEF_WEEKLY, "0");
        sandbox.set(ENV_BRIEF_WEEKDAY, "Funday");
        assert!(matches!(
            BriefSchedule::from_env(),
            Err(BriefError::Schedule(_))
        ));

        sandbox.set(ENV_BRIEF_WEEKDAY, "Mon");
        sandbox.set(ENV_BRIEF_ENABLED, "sometimes");
        assert!(matches!(
            BriefSchedule::from_env_optional(),
            Err(BriefError::Schedule(_))
        ));
    }

    #[test]
    fn daily_schedule_is_due_once_after_the_configured_time() {
        let now = local_dt(2026, 6, 15, 8, 59);
        assert!(!is_due(None, now, &schedule_at(9, 0)));

        let at_time = local_dt(2026, 6, 15, 9, 0);
        assert!(is_due(None, at_time, &schedule_at(9, 0)));

        let after_time = local_dt(2026, 6, 15, 9, 1);
        assert!(is_due(None, after_time, &schedule_at(9, 0)));

        // Already ran today: no second brief, even later in the day.
        assert!(!is_due(Some(at_time), after_time, &schedule_at(9, 0)));

        // Earlier local day: due again at or after the configured time.
        let yesterday = local_dt(2026, 6, 14, 9, 0);
        assert!(is_due(Some(yesterday), at_time, &schedule_at(9, 0)));
        assert!(!is_due(
            Some(yesterday),
            local_dt(2026, 6, 15, 8, 0),
            &schedule_at(9, 0)
        ));
    }

    #[test]
    fn weekly_schedule_only_fires_on_the_configured_weekday() {
        let schedule = BriefSchedule {
            weekly: true,
            weekday: Weekday::Mon,
            ..schedule_at(10, 0)
        };
        // 2026-06-15 is a Monday, 2026-06-16 a Tuesday.
        assert!(is_due(None, local_dt(2026, 6, 15, 10, 0), &schedule));
        assert!(!is_due(None, local_dt(2026, 6, 16, 10, 0), &schedule));
        // Last week's run does not block this Monday.
        assert!(is_due(
            Some(local_dt(2026, 6, 8, 10, 0)),
            local_dt(2026, 6, 15, 10, 0),
            &schedule
        ));
        // This Monday's run blocks a second one.
        assert!(!is_due(
            Some(local_dt(2026, 6, 15, 10, 0)),
            local_dt(2026, 6, 15, 11, 0),
            &schedule
        ));
    }

    #[test]
    fn brief_message_is_short_and_contains_the_essentials() {
        let now = Utc::now();
        let text = brief_message(&sample_brief(now));
        assert!(text.split_whitespace().count() <= BRIEF_MAX_WORDS);
        assert!(text.contains("2 completed"));
        assert!(text.contains("3 waiting for you"));
        assert!(text.contains("1 anomalies"));
        assert!(text.contains("Cost: 12345 micros."));
        assert!(text.contains("Open the console inbox to act."));
        assert!(text.ends_with("Open the console inbox to act."));
    }

    #[tokio::test]
    async fn build_daily_brief_counts_undismissed_and_receipt_cost() {
        let fixture = fixture().await;
        let now = local_dt(2026, 6, 15, 9, 0);
        sample_notification(
            &fixture,
            NotificationCategory::Completed,
            NotificationState::Queued,
            now,
        )
        .await;
        sample_notification(
            &fixture,
            NotificationCategory::NeedsDecision,
            NotificationState::Queued,
            now,
        )
        .await;
        sample_notification(
            &fixture,
            NotificationCategory::Anomaly,
            NotificationState::Queued,
            now,
        )
        .await;
        // Dismissed items are excluded from the brief.
        sample_notification(
            &fixture,
            NotificationCategory::Anomaly,
            NotificationState::Dismissed,
            now,
        )
        .await;
        sample_notification(
            &fixture,
            NotificationCategory::Completed,
            NotificationState::Dismissed,
            now,
        )
        .await;

        task_with_cost(&fixture, 100, now).await;
        task_with_cost(&fixture, 250, now).await;

        let brief = build_daily_brief(&fixture.store, fixture.workspace_id, now)
            .await
            .expect("brief");
        assert_eq!(brief.completed, 1);
        assert_eq!(brief.pending_decisions, 1);
        assert_eq!(brief.anomalies, 1);
        assert_eq!(brief.cost_micros, 350);
        assert_eq!(brief.generated_at, now);
    }

    #[tokio::test]
    async fn deliver_brief_stores_notification_and_queues_feishu_and_email() {
        let fixture = fixture().await;
        let now = local_dt(2026, 6, 15, 9, 0);
        add_channel(
            &fixture,
            ChannelKind::Feishu,
            json!({"chat_id": "oc_brief"}),
            true,
        )
        .await;
        add_channel(
            &fixture,
            ChannelKind::Email,
            json!({"to": "brief@example.com"}),
            true,
        )
        .await;
        let brief = sample_brief(now);

        let delivery = deliver_brief(&fixture.store, fixture.workspace_id, &brief, now)
            .await
            .expect("delivery");
        assert_eq!(
            delivery,
            BriefDelivery {
                notification_created: true,
                outbox_queued: 2,
            }
        );

        let notifications = fixture
            .store
            .list_notifications(fixture.workspace_id, true)
            .await
            .expect("notifications");
        assert_eq!(notifications.len(), 1);
        let notification = &notifications[0];
        assert_eq!(notification.title, "Daily brief");
        assert_eq!(notification.body, brief.summary);
        assert_eq!(notification.why, "scheduled brief");
        assert_eq!(notification.category, NotificationCategory::NeedsDecision);
        assert_eq!(notification.priority, Priority::Normal);
        assert_eq!(notification.state, NotificationState::Queued);
        assert_eq!(notification.user_id, "local");
        let date = now.with_timezone(&Local).format("%Y-%m-%d").to_string();
        assert_eq!(notification.payload["kind"], json!("brief"));
        assert_eq!(notification.payload["brief_date"], json!(date));
        assert_eq!(notification.payload["completed"], json!(2));
        assert_eq!(notification.payload["pending_decisions"], json!(3));
        assert_eq!(notification.payload["anomalies"], json!(1));
        assert_eq!(notification.payload["cost_micros"], json!(12_345));

        let queued = fixture
            .store
            .list_pending_outbox(fixture.workspace_id, 10)
            .await
            .expect("outbox");
        assert_eq!(queued.len(), 2);
        let by_adapter = |adapter: &str| {
            queued
                .iter()
                .find(|entry| entry.payload["adapter"] == json!(adapter))
                .expect("adapter row")
        };
        let feishu = by_adapter("feishu");
        assert_eq!(feishu.idempotency_key, format!("brief:{date}:feishu"));
        assert_eq!(
            feishu.payload["message"]["thread_external_id"],
            json!("oc_brief")
        );
        let email = by_adapter("email");
        assert_eq!(email.idempotency_key, format!("brief:{date}:email"));
        assert_eq!(
            email.payload["message"]["thread_external_id"],
            json!("brief@example.com")
        );
        assert_eq!(
            email.payload["message"]["metadata"]["subject"],
            json!(format!("SBOT Daily brief {date}"))
        );
        let text = email.payload["message"]["text"]
            .as_str()
            .expect("outbound text");
        assert!(text.contains("Open the console inbox to act."));
        assert!(text.split_whitespace().count() <= BRIEF_MAX_WORDS);

        // Repeating the same date is a no-op for both the inbox and outbox.
        let repeat = deliver_brief(&fixture.store, fixture.workspace_id, &brief, now)
            .await
            .expect("repeat delivery");
        assert_eq!(
            repeat,
            BriefDelivery {
                notification_created: false,
                outbox_queued: 0,
            }
        );
        assert_eq!(
            fixture
                .store
                .list_notifications(fixture.workspace_id, true)
                .await
                .expect("notifications")
                .len(),
            1
        );
        assert_eq!(
            fixture
                .store
                .list_pending_outbox(fixture.workspace_id, 10)
                .await
                .expect("outbox")
                .len(),
            2
        );
    }

    #[tokio::test]
    async fn weekly_delivery_uses_the_weekly_title() {
        let fixture = fixture().await;
        let now = local_dt(2026, 6, 15, 9, 0);
        let brief = sample_brief(now);
        deliver_brief_with_kind(&fixture.store, fixture.workspace_id, &brief, now, true)
            .await
            .expect("weekly delivery");
        let notifications = fixture
            .store
            .list_notifications(fixture.workspace_id, true)
            .await
            .expect("notifications");
        assert_eq!(notifications.len(), 1);
        assert_eq!(notifications[0].title, "Weekly brief");
        assert_eq!(notifications[0].payload["weekly"], json!(true));
    }

    #[tokio::test]
    async fn channels_without_addresses_are_skipped() {
        let fixture = fixture().await;
        let now = local_dt(2026, 6, 15, 9, 0);
        add_channel(&fixture, ChannelKind::Feishu, json!({}), true).await;
        add_channel(&fixture, ChannelKind::Email, json!({"to": "  "}), true).await;
        let brief = sample_brief(now);

        let delivery = deliver_brief(&fixture.store, fixture.workspace_id, &brief, now)
            .await
            .expect("delivery");
        assert_eq!(
            delivery,
            BriefDelivery {
                notification_created: true,
                outbox_queued: 0,
            }
        );
        assert!(
            fixture
                .store
                .list_pending_outbox(fixture.workspace_id, 10)
                .await
                .expect("outbox")
                .is_empty()
        );
    }

    #[tokio::test]
    async fn no_channels_still_creates_the_notification() {
        let fixture = fixture().await;
        let now = local_dt(2026, 6, 15, 9, 0);
        let delivery = deliver_brief(
            &fixture.store,
            fixture.workspace_id,
            &sample_brief(now),
            now,
        )
        .await
        .expect("delivery");
        assert!(delivery.notification_created);
        assert_eq!(delivery.outbox_queued, 0);
        assert_eq!(
            fixture
                .store
                .list_notifications(fixture.workspace_id, true)
                .await
                .expect("notifications")
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn tick_persists_state_and_does_not_duplicate_on_restart() {
        let fixture = fixture().await;
        let directory = tempfile::tempdir().expect("tempdir");
        let state_path = directory.path().join(BRIEF_STATE_FILE);
        let schedule = schedule_at(9, 0);
        let now = local_dt(2026, 6, 15, 9, 0);

        let first = run_brief_tick(&fixture.store, &state_path, &schedule, now)
            .await
            .expect("tick");
        assert_eq!(
            first,
            Some(BriefDelivery {
                notification_created: true,
                outbox_queued: 0,
            })
        );
        assert_eq!(read_last_run(&state_path).unwrap(), Some(now));

        // Simulates a restart: the persisted timestamp keeps the same local
        // day from producing a duplicate brief.
        let repeated = run_brief_tick(&fixture.store, &state_path, &schedule, now)
            .await
            .expect("tick");
        assert_eq!(repeated, None);
        assert_eq!(
            fixture
                .store
                .list_notifications(fixture.workspace_id, true)
                .await
                .expect("notifications")
                .len(),
            1
        );

        let tomorrow = local_dt(2026, 6, 16, 9, 0);
        let next = run_brief_tick(&fixture.store, &state_path, &schedule, tomorrow)
            .await
            .expect("tick");
        assert!(next.is_some());
        assert_eq!(
            fixture
                .store
                .list_notifications(fixture.workspace_id, true)
                .await
                .expect("notifications")
                .len(),
            2
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn state_file_is_private() {
        use std::os::unix::fs::PermissionsExt as _;

        let fixture = fixture().await;
        let directory = tempfile::tempdir().expect("tempdir");
        let state_path = directory.path().join(BRIEF_STATE_FILE);
        run_brief_tick(
            &fixture.store,
            &state_path,
            &schedule_at(9, 0),
            local_dt(2026, 6, 15, 9, 0),
        )
        .await
        .expect("tick");

        let mode = std::fs::metadata(&state_path)
            .expect("state metadata")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn malformed_state_is_treated_as_no_prior_run() {
        let directory = tempfile::tempdir().expect("tempdir");
        let state_path = directory.path().join(BRIEF_STATE_FILE);
        std::fs::write(&state_path, b"not json").expect("write");
        assert!(read_last_run(&state_path).is_err());
        // `run_brief_tick` logs and falls back to `None`; date idempotency
        // protects against duplicates in that case.
    }
}
