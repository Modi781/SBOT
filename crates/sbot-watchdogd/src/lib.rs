//! External watchdog loop.
//!
//! Core keeps its in-process watchdog as the local fallback. When this
//! process runs, it calls `watchdog.tick` every interval, which records a
//! lease in Core; the in-process loop yields while that lease is fresh and
//! resumes automatically if the external process stops.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sbot_client::SbotClient;
use sbot_domain::WorkspaceId;
use sbot_protocol::params::{WatchdogStatusResult, WatchdogTickParams};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone)]
pub struct TickOutcome {
    pub last_tick_at: Option<DateTime<Utc>>,
    pub alert_count: usize,
    /// Recent alert payloads, oldest first; callers deduplicate by `at`.
    pub alerts: Vec<serde_json::Value>,
    /// Pid of the process Core recorded as lease holder.
    pub external_pid: Option<u32>,
}

/// Identity reported with every tick.
#[derive(Debug, Clone)]
pub struct TickReport {
    pub pid: u32,
    pub hostname: String,
    pub version: String,
    pub workspace_id: Option<WorkspaceId>,
}

/// A running Core, from the watchdog's point of view.
#[async_trait]
pub trait WatchdogBackend: Send + Sync {
    fn core(&self) -> &str;

    async fn tick(&self, report: &TickReport) -> Result<TickOutcome, String>;
}

/// RPC-backed backend.
pub struct SbotBackend {
    client: SbotClient,
    core: String,
}

impl SbotBackend {
    pub fn new(client: SbotClient) -> Self {
        let core = client.config().base_url.clone();
        Self { client, core }
    }
}

#[async_trait]
impl WatchdogBackend for SbotBackend {
    fn core(&self) -> &str {
        &self.core
    }

    async fn tick(&self, report: &TickReport) -> Result<TickOutcome, String> {
        let result: WatchdogStatusResult = self
            .client
            .watchdog_tick(WatchdogTickParams {
                workspace_id: report.workspace_id,
                pid: Some(report.pid),
                hostname: Some(report.hostname.clone()),
                version: Some(report.version.clone()),
            })
            .await
            .map_err(|error| error.to_string())?;
        Ok(outcome_from_result(result))
    }
}

fn outcome_from_result(result: WatchdogStatusResult) -> TickOutcome {
    TickOutcome {
        last_tick_at: result.last_tick_at,
        alert_count: result.alerts.len(),
        alerts: result.alerts,
        external_pid: result
            .external
            .as_ref()
            .and_then(|external| external.get("pid"))
            .and_then(serde_json::Value::as_u64)
            .map(|pid| pid as u32),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailureReport {
    pub consecutive_failures: u32,
    pub core: String,
    pub error: String,
}

#[derive(Debug, Clone)]
pub enum LoopEvent {
    Ticked(TickOutcome),
    Recovered { after_failures: u32 },
    Failed(FailureReport),
}

#[derive(Debug, Clone)]
pub struct LoopConfig {
    pub interval: Duration,
    pub failure_threshold: u32,
    pub report: TickReport,
}

/// Drive the loop until cancelled. Events are best-effort: a slow handler
/// never blocks or stalls the control loop itself.
pub async fn run_loop(
    backend: Arc<dyn WatchdogBackend>,
    config: LoopConfig,
    events: mpsc::Sender<LoopEvent>,
    cancel: CancellationToken,
) {
    let threshold = config.failure_threshold.max(1);
    let mut failures = 0u32;
    loop {
        if cancel.is_cancelled() {
            return;
        }
        match backend.tick(&config.report).await {
            Ok(outcome) => {
                if failures > 0 {
                    let _ = events.try_send(LoopEvent::Recovered {
                        after_failures: failures,
                    });
                    failures = 0;
                }
                let _ = events.try_send(LoopEvent::Ticked(outcome));
            }
            Err(error) => {
                failures = failures.saturating_add(1);
                if failures.is_multiple_of(threshold) {
                    let _ = events.try_send(LoopEvent::Failed(FailureReport {
                        consecutive_failures: failures,
                        core: backend.core().to_owned(),
                        error,
                    }));
                }
            }
        }
        tokio::select! {
            _ = cancel.cancelled() => return,
            _ = tokio::time::sleep(config.interval) => {}
        }
    }
}

/// Run exactly one tick, for `--once` and integration checks.
pub async fn tick_once(
    backend: &dyn WatchdogBackend,
    report: &TickReport,
) -> Result<TickOutcome, String> {
    backend.tick(report).await
}
