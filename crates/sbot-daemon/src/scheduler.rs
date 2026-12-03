//! Background schedulers that turn workspace-local timers and calendar
//! reminders into inbound `Timer`-channel events.
//!
//! Both loops are deliberately cheap: they poll small local files and exit
//! promptly when the daemon's cancellation token fires. Timers are polled every
//! 5 seconds; calendar reminders every 60 seconds. Delivery is at-least-once,
//! but the engine deduplicates by `external_id` (`timer:<id>` and
//! `calendar:<uid>:<occurrence>`), and fired ids are persisted before the next
//! tick.
//!
//! Logs contain ids and counts only, never prompts or event text.

use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use chrono::Utc;
use serde_json::json;
use tokio_util::sync::CancellationToken;

use sbot_domain::ChannelKind;
use sbot_engine::{Engine, EngineApi, InboundEvent};
use sbot_tools::{
    DEFAULT_CALENDAR_PATH, TIMER_FILE, TimerStore, due_calendar_reminders, due_timers,
    read_calendar_file, resolve_workspace_path,
};

/// Timer poll interval.
const TIMER_INTERVAL: Duration = Duration::from_secs(5);
/// Calendar reminder poll interval.
const CALENDAR_INTERVAL: Duration = Duration::from_secs(60);
/// How far back a calendar reminder is considered due.
const CALENDAR_WINDOW: Duration = Duration::from_secs(60);
/// Workspace-relative fired-reminder state.
const CALENDAR_FIRED_FILE: &str = ".sbot/calendar-fired.json";
/// Bound on remembered calendar reminder ids.
const MAX_FIRED_REMINDERS: usize = 20_000;

static FIRED_TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// Spawn the timer scheduler. Returns a handle owned by the caller; cancelling
/// `cancel` stops the loop.
pub fn spawn_timer_scheduler(
    engine: Arc<Engine>,
    workspace_root: PathBuf,
    cancel: CancellationToken,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let store = match resolve_workspace_path(&workspace_root, TIMER_FILE) {
            Ok(path) => TimerStore::new(path.absolute),
            Err(err) => {
                tracing::warn!(error = %err, "timer scheduler disabled: invalid workspace path");
                return;
            }
        };
        let mut ticker = tokio::time::interval(TIMER_INTERVAL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => break,
                _ = ticker.tick() => {}
            }
            fire_due_timers(&engine, &store).await;
        }
        tracing::debug!("timer scheduler stopped");
    })
}

/// Spawn the calendar reminder scheduler. Returns a handle owned by the caller;
/// cancelling `cancel` stops the loop.
pub fn spawn_calendar_reminders(
    engine: Arc<Engine>,
    workspace_root: PathBuf,
    cancel: CancellationToken,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(CALENDAR_INTERVAL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => break,
                _ = ticker.tick() => {}
            }
            fire_calendar_reminders(&engine, &workspace_root).await;
        }
        tracing::debug!("calendar reminder scheduler stopped");
    })
}

async fn fire_due_timers(engine: &Engine, store: &TimerStore) {
    let timers = match store.load().await {
        Ok(timers) => timers,
        Err(err) => {
            tracing::warn!(error = %err, "timer scheduler: failed to load timers");
            return;
        }
    };
    let due = due_timers(&timers, Utc::now());
    if due.is_empty() {
        return;
    }

    let mut fired = Vec::new();
    for timer in &due {
        let event = InboundEvent {
            workspace_id: None,
            channel: ChannelKind::Timer,
            external_id: format!("timer:{}", timer.id),
            thread_external_id: "timers".to_owned(),
            actor: Some("scheduler".to_owned()),
            text: timer.prompt.clone(),
            metadata: json!({
                "timer_id": timer.id,
                "title": timer.title,
                "due_at": timer.due_at.to_rfc3339(),
            }),
            trust: Some(sbot_engine::SourceTrust::User),
        };
        match engine.submit_inbound(event).await {
            Ok(outcome) => {
                tracing::debug!(
                    timer_id = %timer.id,
                    disposition = %outcome.disposition,
                    "timer submitted"
                );
                fired.push(timer.id.clone());
            }
            Err(err) => {
                // Leave the timer pending; the next tick retries.
                tracing::warn!(
                    timer_id = %timer.id,
                    error = %err,
                    "timer submission failed; will retry"
                );
            }
        }
    }

    if fired.is_empty() {
        return;
    }
    match store.mark_fired(&fired).await {
        Ok(count) => tracing::info!(
            count,
            ids = %fired.join(","),
            "fired due timers"
        ),
        Err(err) => tracing::warn!(
            count = fired.len(),
            error = %err,
            "failed to mark timers fired; they may be submitted again"
        ),
    }
}

async fn fire_calendar_reminders(engine: &Engine, workspace_root: &Path) {
    let calendar_path = match resolve_workspace_path(workspace_root, DEFAULT_CALENDAR_PATH) {
        Ok(path) => path.absolute,
        Err(err) => {
            tracing::warn!(error = %err, "calendar scheduler: invalid workspace path");
            return;
        }
    };
    let events = match read_calendar_file(&calendar_path).await {
        Ok(events) => events,
        Err(err) => {
            tracing::warn!(error = %err, "calendar scheduler: failed to read calendar");
            return;
        }
    };
    if events.is_empty() {
        return;
    }
    let already_fired = match load_fired(workspace_root).await {
        Ok(fired) => fired,
        Err(err) => {
            tracing::warn!(error = %err, "calendar scheduler: failed to load fired state");
            return;
        }
    };
    let due = due_calendar_reminders(&events, &already_fired, Utc::now(), CALENDAR_WINDOW);
    if due.is_empty() {
        return;
    }

    let mut fired_now = Vec::new();
    for reminder in &due {
        let event = InboundEvent {
            workspace_id: None,
            channel: ChannelKind::Timer,
            external_id: reminder.external_id.clone(),
            thread_external_id: "calendar".to_owned(),
            actor: Some("scheduler".to_owned()),
            text: reminder.prompt.clone(),
            metadata: json!({
                "uid": reminder.uid,
                "summary": reminder.summary,
                "start": reminder.start.to_rfc3339(),
                "reminder_at": reminder.reminder_at.to_rfc3339(),
                "occurrence": reminder.occurrence,
            }),
            trust: Some(sbot_engine::SourceTrust::User),
        };
        match engine.submit_inbound(event).await {
            Ok(outcome) => {
                tracing::debug!(
                    external_id = %reminder.external_id,
                    disposition = %outcome.disposition,
                    "calendar reminder submitted"
                );
                fired_now.push(reminder.external_id.clone());
            }
            Err(err) => {
                tracing::warn!(
                    uid = %reminder.uid,
                    error = %err,
                    "calendar reminder submission failed; will retry"
                );
            }
        }
    }

    if fired_now.is_empty() {
        return;
    }
    let mut next = already_fired;
    next.extend(fired_now.iter().cloned());
    match save_fired(workspace_root, &next).await {
        Ok(()) => tracing::info!(
            count = fired_now.len(),
            ids = %fired_now.join(","),
            "calendar reminders fired"
        ),
        Err(err) => tracing::warn!(
            count = fired_now.len(),
            error = %err,
            "failed to persist fired calendar reminders; they may be submitted again"
        ),
    }
}

async fn load_fired(root: &Path) -> Result<HashSet<String>, sbot_tools::ToolError> {
    let ws = resolve_workspace_path(root, CALENDAR_FIRED_FILE)?;
    match tokio::fs::read(&ws.absolute).await {
        Ok(bytes) => match serde_json::from_slice::<Vec<String>>(&bytes) {
            Ok(ids) => Ok(ids.into_iter().collect()),
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    path = %ws.relative,
                    "calendar fired state is corrupt; starting empty"
                );
                Ok(HashSet::new())
            }
        },
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(HashSet::new()),
        Err(err) => Err(sbot_tools::ToolError::io(ws.relative, err)),
    }
}

async fn save_fired(root: &Path, fired: &HashSet<String>) -> Result<(), sbot_tools::ToolError> {
    let ws = resolve_workspace_path(root, CALENDAR_FIRED_FILE)?;
    let mut ids: Vec<&String> = fired.iter().collect();
    ids.sort();
    if ids.len() > MAX_FIRED_REMINDERS {
        ids.drain(..ids.len() - MAX_FIRED_REMINDERS);
    }
    let encoded = serde_json::to_vec(&ids)
        .map_err(|err| sbot_tools::ToolError::Internal(format!("serialize fired ids: {err}")))?;
    write_atomic(&ws.absolute, &encoded)
        .await
        .map_err(|err| sbot_tools::ToolError::io(ws.relative, err))
}

async fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path.parent().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "fired-state path has no parent directory",
        )
    })?;
    tokio::fs::create_dir_all(parent).await?;

    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "calendar-fired.json".to_owned());
    let sequence = FIRED_TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let temp = parent.join(format!(
        ".{file_name}.sbot-tmp-{}-{sequence}",
        std::process::id()
    ));

    tokio::fs::write(&temp, bytes).await?;
    match tokio::fs::rename(&temp, path).await {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
            // Windows does not replace an existing destination on rename.
            tokio::fs::remove_file(path).await?;
            let result = tokio::fs::rename(&temp, path).await;
            if result.is_err() {
                let _ = tokio::fs::remove_file(&temp).await;
            }
            result
        }
        Err(err) => {
            let _ = tokio::fs::remove_file(&temp).await;
            Err(err)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn fired_state_roundtrips_and_ignores_missing_file() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load_fired(dir.path()).await.unwrap().is_empty());

        let mut fired = HashSet::new();
        fired.insert("calendar:a:1".to_owned());
        fired.insert("calendar:b:2".to_owned());
        save_fired(dir.path(), &fired).await.unwrap();

        let loaded = load_fired(dir.path()).await.unwrap();
        assert_eq!(loaded, fired);
        assert!(dir.path().join(CALENDAR_FIRED_FILE).is_file());
        let leftovers: Vec<String> = std::fs::read_dir(dir.path().join(".sbot"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".sbot-tmp-"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "temp files left behind: {leftovers:?}"
        );
    }

    #[tokio::test]
    async fn corrupt_fired_state_is_treated_as_empty() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".sbot")).unwrap();
        std::fs::write(dir.path().join(CALENDAR_FIRED_FILE), "{not json").unwrap();
        assert!(load_fired(dir.path()).await.unwrap().is_empty());
    }
}
