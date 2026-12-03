//! Watchdog control loop.
//!
//! This crate is deliberately storage-free: the engine feeds observations on a
//! timer and applies the resulting actions (notify/prompt/restart/terminate).
//! Staged escalation and anti-false-kill grace periods are testable without a
//! database or a live model.

use std::collections::{HashMap, HashSet, VecDeque};

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

use sbot_domain::{RunId, RunState, TaskId};

#[derive(Debug, Clone)]
pub struct WatchdogConfig {
    /// Time without any event/tool result before the first alert.
    pub no_progress_after: Duration,
    /// Extra time after the first alert before prompting the run.
    pub prompt_after: Duration,
    /// Extra time after the prompt before terminating the run.
    pub terminate_after: Duration,
    /// Number of identical tool signatures that counts as a loop.
    pub loop_repeat_threshold: usize,
    /// Tools that legitimately run for a long time.
    pub long_task_tools: HashSet<String>,
    /// How long a long-task tool may run without a completion.
    pub long_task_grace: Duration,
    /// Consecutive model errors before alerting.
    pub error_threshold: u32,
}

impl Default for WatchdogConfig {
    fn default() -> Self {
        Self {
            no_progress_after: Duration::minutes(5),
            prompt_after: Duration::minutes(1),
            terminate_after: Duration::minutes(4),
            loop_repeat_threshold: 5,
            long_task_tools: ["shell.exec", "http.request", "browser.navigate"]
                .into_iter()
                .map(str::to_owned)
                .collect(),
            long_task_grace: Duration::minutes(15),
            error_threshold: 3,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WatchdogAction {
    Notify,
    PromptRun,
    RestartRun,
    TerminateRun,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WatchdogAlert {
    pub run_id: RunId,
    pub task_id: TaskId,
    pub action: WatchdogAction,
    pub reason: String,
    pub at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct RunObservation {
    pub run_id: RunId,
    pub task_id: TaskId,
    pub state: RunState,
    pub started_at: DateTime<Utc>,
    pub last_event_at: DateTime<Utc>,
    pub last_tool_signature: Option<String>,
    pub last_tool_started_at: Option<DateTime<Utc>>,
    pub model_errors: u32,
}

#[derive(Debug, Default)]
struct RunWatch {
    notified_at: Option<DateTime<Utc>>,
    prompted_at: Option<DateTime<Utc>>,
    terminated: bool,
    signature_window: VecDeque<String>,
    alerted_loop: bool,
    alerted_errors: bool,
}

/// Stateful watchdog. Call `observe` for every active run on each tick.
#[derive(Debug)]
pub struct Watchdog {
    config: WatchdogConfig,
    runs: HashMap<RunId, RunWatch>,
}

impl Watchdog {
    pub fn new(config: WatchdogConfig) -> Self {
        Self {
            config,
            runs: HashMap::new(),
        }
    }

    pub fn config(&self) -> &WatchdogConfig {
        &self.config
    }

    /// Forget finished runs so the watcher does not leak state.
    pub fn forget(&mut self, run_id: &RunId) {
        self.runs.remove(run_id);
    }

    pub fn active_runs(&self) -> usize {
        self.runs.len()
    }

    pub fn observe(&mut self, obs: &RunObservation, now: DateTime<Utc>) -> Vec<WatchdogAlert> {
        if obs.state.is_terminal() {
            self.forget(&obs.run_id);
            return Vec::new();
        }
        if matches!(
            obs.state,
            RunState::WaitingApproval | RunState::WaitingInput
        ) {
            // Waiting for a human is not a stuck run.
            self.runs.entry(obs.run_id).or_default();
            return Vec::new();
        }

        let config = &self.config;
        let watch = self.runs.entry(obs.run_id).or_default();

        let mut alerts = Vec::new();

        // Repeated identical tool calls indicate a loop.
        if let Some(signature) = &obs.last_tool_signature {
            watch.signature_window.push_back(signature.clone());
            if watch.signature_window.len() > config.loop_repeat_threshold {
                watch.signature_window.pop_front();
            }
            let repeated = watch
                .signature_window
                .iter()
                .filter(|s| *s == signature)
                .count();
            if repeated >= config.loop_repeat_threshold && !watch.alerted_loop {
                watch.alerted_loop = true;
                alerts.push(WatchdogAlert {
                    run_id: obs.run_id,
                    task_id: obs.task_id,
                    action: WatchdogAction::PromptRun,
                    reason: format!(
                        "repeated identical tool call {signature} {repeated} times; possible loop"
                    ),
                    at: now,
                });
            }
        }

        if obs.model_errors >= config.error_threshold && !watch.alerted_errors {
            watch.alerted_errors = true;
            alerts.push(WatchdogAlert {
                run_id: obs.run_id,
                task_id: obs.task_id,
                action: WatchdogAction::Notify,
                reason: format!(
                    "{} consecutive model errors; check provider availability",
                    obs.model_errors
                ),
                at: now,
            });
        }

        // Long-running tools get a grace period instead of a false kill.
        let long_task_running = obs
            .last_tool_signature
            .as_ref()
            .is_some_and(|sig| config.long_task_tools.contains(sig))
            && obs
                .last_tool_started_at
                .is_some_and(|started| now - started < config.long_task_grace);

        if !long_task_running {
            let idle = now - obs.last_event_at;
            if idle >= config.no_progress_after + config.terminate_after && !watch.terminated {
                watch.terminated = true;
                alerts.push(WatchdogAlert {
                    run_id: obs.run_id,
                    task_id: obs.task_id,
                    action: WatchdogAction::TerminateRun,
                    reason: format!("no progress for {}s; terminating run", idle.num_seconds()),
                    at: now,
                });
            } else if idle >= config.no_progress_after
                && watch.prompted_at.is_none()
                && watch
                    .notified_at
                    .is_some_and(|notified| now - notified >= config.prompt_after)
            {
                watch.prompted_at = Some(now);
                alerts.push(WatchdogAlert {
                    run_id: obs.run_id,
                    task_id: obs.task_id,
                    action: WatchdogAction::PromptRun,
                    reason: format!(
                        "no progress for {}s after notification; prompting run",
                        idle.num_seconds()
                    ),
                    at: now,
                });
            } else if idle >= config.no_progress_after && watch.notified_at.is_none() {
                watch.notified_at = Some(now);
                alerts.push(WatchdogAlert {
                    run_id: obs.run_id,
                    task_id: obs.task_id,
                    action: WatchdogAction::Notify,
                    reason: format!("no progress for {}s", idle.num_seconds()),
                    at: now,
                });
            }
        }

        alerts
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obs(state: RunState, now: DateTime<Utc>) -> RunObservation {
        RunObservation {
            run_id: RunId::new(),
            task_id: TaskId::new(),
            state,
            started_at: now - Duration::minutes(30),
            last_event_at: now - Duration::minutes(30),
            last_tool_signature: None,
            last_tool_started_at: None,
            model_errors: 0,
        }
    }

    #[test]
    fn healthy_progress_never_alerts() {
        let mut watchdog = Watchdog::new(WatchdogConfig::default());
        let now = Utc::now();
        let mut run = obs(RunState::Running, now);
        run.last_event_at = now;
        assert!(watchdog.observe(&run, now).is_empty());
    }

    #[test]
    fn no_progress_escalates_notify_prompt_terminate() {
        let config = WatchdogConfig {
            no_progress_after: Duration::minutes(5),
            prompt_after: Duration::minutes(1),
            terminate_after: Duration::minutes(4),
            ..Default::default()
        };
        let mut watchdog = Watchdog::new(config);
        let start = Utc::now();
        let mut run = obs(RunState::Running, start);
        run.last_event_at = start;

        assert!(watchdog.observe(&run, start).is_empty());
        let alerts = watchdog.observe(&run, start + Duration::minutes(6));
        assert_eq!(alerts[0].action, WatchdogAction::Notify);

        let alerts = watchdog.observe(&run, start + Duration::minutes(7));
        assert_eq!(alerts[0].action, WatchdogAction::PromptRun);

        let alerts = watchdog.observe(&run, start + Duration::minutes(8));
        assert!(alerts.is_empty());

        let alerts = watchdog.observe(&run, start + Duration::minutes(10));
        assert_eq!(alerts[0].action, WatchdogAction::TerminateRun);
        assert!(
            watchdog
                .observe(&run, start + Duration::minutes(11))
                .is_empty()
        );
    }

    #[test]
    fn long_tool_grace_period_prevents_false_kill() {
        let mut watchdog = Watchdog::new(WatchdogConfig::default());
        let start = Utc::now();
        let mut run = obs(RunState::Running, start);
        run.last_event_at = start;
        run.last_tool_signature = Some("shell.exec".into());
        run.last_tool_started_at = Some(start);
        assert!(
            watchdog
                .observe(&run, start + Duration::minutes(10))
                .is_empty()
        );
    }

    #[test]
    fn repeated_tool_calls_trigger_loop_prompt_once() {
        let mut watchdog = Watchdog::new(WatchdogConfig::default());
        let now = Utc::now();
        let mut run = obs(RunState::Running, now);
        run.last_event_at = now;
        run.last_tool_signature = Some("fs.read".into());
        for _ in 0..4 {
            let alerts = watchdog.observe(&run, now);
            assert!(alerts.is_empty());
        }
        let alerts = watchdog.observe(&run, now);
        assert_eq!(alerts[0].action, WatchdogAction::PromptRun);
        assert!(watchdog.observe(&run, now).is_empty());
        assert!(watchdog.observe(&run, now).is_empty());
    }

    #[test]
    fn waiting_for_human_is_not_stuck() {
        let mut watchdog = Watchdog::new(WatchdogConfig::default());
        let start = Utc::now();
        let run = obs(RunState::WaitingApproval, start);
        assert!(
            watchdog
                .observe(&run, start + Duration::hours(2))
                .is_empty()
        );
    }

    #[test]
    fn terminal_runs_are_forgotten() {
        let mut watchdog = Watchdog::new(WatchdogConfig::default());
        let now = Utc::now();
        let run = obs(RunState::Completed, now);
        watchdog.observe(&run, now);
        assert_eq!(watchdog.active_runs(), 0);
    }
}
