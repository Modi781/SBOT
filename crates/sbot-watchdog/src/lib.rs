//! Watchdog control loop.
//!
//! This crate is deliberately storage-free: the engine feeds observations on a
//! timer and applies the resulting actions (notify/prompt/restart/terminate).
//! Staged escalation and anti-false-kill grace periods are testable without a
//! database or a live model.
//!
//! The action ladder for a run that stops making progress is:
//!
//! 1. `Notify` after [`WatchdogConfig::no_progress_after`].
//! 2. `PromptRun` after [`WatchdogConfig::prompt_after`].
//! 3. `RestartRun` after [`WatchdogConfig::restart_after`].
//! 4. `TerminateRun` after [`WatchdogConfig::terminate_after`].
//!
//! Steps 3 and 4 are suppressed while a whitelisted long-task tool is still
//! inside [`WatchdogConfig::long_task_grace`]; a slow-but-legitimate tool must
//! never be killed by the no-progress timer. Infrastructure anomalies (queue
//! backlog, provider errors, low disk, high memory) only ever produce
//! `Notify`; they never stop a run by themselves.

use std::collections::{HashMap, HashSet, VecDeque};

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

use sbot_domain::{RunId, RunState, TaskId};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct WatchdogConfig {
    /// Time without any event/tool result before the first alert.
    pub no_progress_after: Duration,
    /// Extra time after the first notification before prompting the run.
    pub prompt_after: Duration,
    /// Extra time after the prompt before restarting the run.
    pub restart_after: Duration,
    /// Extra time after the prompt before terminating the run.
    ///
    /// Must be greater than `restart_after` for the restart action to get a
    /// full observation window.
    pub terminate_after: Duration,
    /// Number of identical tool signatures that counts as a loop.
    pub loop_repeat_threshold: usize,
    /// Tools that legitimately run for a long time.
    pub long_task_tools: HashSet<String>,
    /// How long a long-task tool may run without a completion.
    pub long_task_grace: Duration,
    /// Consecutive model errors before alerting the run.
    pub error_threshold: u32,
    /// Controls-map length at or above which the queue is considered backed up.
    pub backlog_threshold: usize,
    /// Consecutive provider errors before raising an infrastructure anomaly.
    pub provider_error_threshold: u32,
}

impl Default for WatchdogConfig {
    fn default() -> Self {
        Self {
            no_progress_after: Duration::minutes(5),
            prompt_after: Duration::minutes(1),
            restart_after: Duration::minutes(3),
            terminate_after: Duration::minutes(4),
            loop_repeat_threshold: 5,
            long_task_tools: ["shell.exec", "pty.exec", "http.request", "browser.navigate"]
                .into_iter()
                .map(str::to_owned)
                .collect(),
            long_task_grace: Duration::minutes(15),
            error_threshold: 3,
            backlog_threshold: 64,
            provider_error_threshold: 5,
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

/// One point-in-time observation of a run, produced by the engine.
#[derive(Debug, Clone)]
pub struct RunObservation {
    pub run_id: RunId,
    pub task_id: TaskId,
    pub state: RunState,
    pub started_at: DateTime<Utc>,
    pub last_event_at: DateTime<Utc>,
    pub last_tool_signature: Option<String>,
    /// Set while a tool is executing; cleared when the tool returns.
    pub last_tool_started_at: Option<DateTime<Utc>>,
    /// Consecutive model errors since the last successful model response.
    pub model_errors: u32,
    /// Consecutive provider/model errors (same counter as `model_errors`).
    pub provider_error_streak: u32,
    /// The currently executing tool is on the long-task whitelist (or declared
    /// a long ETA).
    pub long_task: bool,
    /// Size of the engine's control map (active + queued runs).
    pub queued_tasks: usize,
    /// Host disk is critically low.
    pub disk_low: bool,
    /// Host memory pressure is critical.
    pub memory_high: bool,
}

#[derive(Debug, Default)]
struct RunWatch {
    notified_at: Option<DateTime<Utc>>,
    prompted_at: Option<DateTime<Utc>>,
    restarted_at: Option<DateTime<Utc>>,
    terminated: bool,
    signature_window: VecDeque<String>,
    alerted_loop: bool,
    alerted_errors: bool,
    alerted_provider: bool,
}

/// Stateful watchdog. Call `observe` for every active run on each tick.
#[derive(Debug)]
pub struct Watchdog {
    config: WatchdogConfig,
    runs: HashMap<RunId, RunWatch>,
    /// Infrastructure alarms are process-wide; alert once per episode.
    backlog_alerted: bool,
    disk_alerted: bool,
    memory_alerted: bool,
}

impl Watchdog {
    pub fn new(config: WatchdogConfig) -> Self {
        Self {
            config,
            runs: HashMap::new(),
            backlog_alerted: false,
            disk_alerted: false,
            memory_alerted: false,
        }
    }

    pub fn config(&self) -> &WatchdogConfig {
        &self.config
    }

    /// Replace the rule set. Pending escalations keep their timestamps; the
    /// new thresholds apply from the next observation.
    pub fn update_config(&mut self, config: WatchdogConfig) {
        self.config = config;
    }

    /// Forget finished runs so the watcher does not leak state.
    pub fn forget(&mut self, run_id: &RunId) {
        self.runs.remove(run_id);
    }

    pub fn active_runs(&self) -> usize {
        self.runs.len()
    }

    pub fn observe(&mut self, obs: &RunObservation, now: DateTime<Utc>) -> Vec<WatchdogAlert> {
        let mut alerts = Vec::new();
        self.observe_infrastructure(obs, now, &mut alerts);

        if obs.state.is_terminal() {
            self.forget(&obs.run_id);
            return alerts;
        }
        if matches!(
            obs.state,
            RunState::WaitingApproval | RunState::WaitingInput
        ) {
            // Waiting for a human is not a stuck run.
            self.runs.entry(obs.run_id).or_default();
            return alerts;
        }

        let config = &self.config;
        let watch = self.runs.entry(obs.run_id).or_default();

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

        if obs.provider_error_streak >= config.provider_error_threshold && !watch.alerted_provider {
            watch.alerted_provider = true;
            alerts.push(WatchdogAlert {
                run_id: obs.run_id,
                task_id: obs.task_id,
                action: WatchdogAction::Notify,
                reason: format!(
                    "provider error streak {}; repeated provider failures",
                    obs.provider_error_streak
                ),
                at: now,
            });
        }

        // Long-running tools get a grace period instead of a false kill. While
        // the tool is inside its grace window we never restart or terminate,
        // and the generic no-progress ladder is suppressed entirely.
        let long_tool = obs.long_task
            || obs
                .last_tool_signature
                .as_ref()
                .is_some_and(|sig| config.long_task_tools.contains(sig));
        let long_task_running = long_tool
            && obs
                .last_tool_started_at
                .is_some_and(|started| now - started < config.long_task_grace);

        if !long_task_running {
            let idle = now - obs.last_event_at;
            let prompt_deadline = config.no_progress_after + config.prompt_after;
            let restart_deadline = prompt_deadline + config.restart_after;
            let terminate_deadline = prompt_deadline + config.terminate_after;

            // Terminate is checked first so a tick that jumps straight past
            // the restart window still ends in the highest escalation.
            if idle >= terminate_deadline && !watch.terminated {
                watch.terminated = true;
                alerts.push(WatchdogAlert {
                    run_id: obs.run_id,
                    task_id: obs.task_id,
                    action: WatchdogAction::TerminateRun,
                    reason: format!("no progress for {}s; terminating run", idle.num_seconds()),
                    at: now,
                });
            } else if idle >= restart_deadline && watch.restarted_at.is_none() && !watch.terminated
            {
                watch.restarted_at = Some(now);
                alerts.push(WatchdogAlert {
                    run_id: obs.run_id,
                    task_id: obs.task_id,
                    action: WatchdogAction::RestartRun,
                    reason: format!(
                        "no progress for {}s after prompt; restarting run",
                        idle.num_seconds()
                    ),
                    at: now,
                });
            } else if idle >= prompt_deadline
                && watch.prompted_at.is_none()
                && watch.notified_at.is_some()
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

    /// Process-wide infrastructure alarms. Each episode alerts once; the flag
    /// resets when the signal returns below its threshold.
    fn observe_infrastructure(
        &mut self,
        obs: &RunObservation,
        now: DateTime<Utc>,
        alerts: &mut Vec<WatchdogAlert>,
    ) {
        if obs.queued_tasks >= self.config.backlog_threshold && !self.backlog_alerted {
            self.backlog_alerted = true;
            alerts.push(WatchdogAlert {
                run_id: obs.run_id,
                task_id: obs.task_id,
                action: WatchdogAction::Notify,
                reason: format!(
                    "queue backlog: {} tasks queued (threshold {})",
                    obs.queued_tasks, self.config.backlog_threshold
                ),
                at: now,
            });
        } else if obs.queued_tasks < self.config.backlog_threshold {
            self.backlog_alerted = false;
        }

        if obs.disk_low && !self.disk_alerted {
            self.disk_alerted = true;
            alerts.push(WatchdogAlert {
                run_id: obs.run_id,
                task_id: obs.task_id,
                action: WatchdogAction::Notify,
                reason: "disk space critically low".to_owned(),
                at: now,
            });
        } else if !obs.disk_low {
            self.disk_alerted = false;
        }

        if obs.memory_high && !self.memory_alerted {
            self.memory_alerted = true;
            alerts.push(WatchdogAlert {
                run_id: obs.run_id,
                task_id: obs.task_id,
                action: WatchdogAction::Notify,
                reason: "memory pressure critically high".to_owned(),
                at: now,
            });
        } else if !obs.memory_high {
            self.memory_alerted = false;
        }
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
            provider_error_streak: 0,
            long_task: false,
            queued_tasks: 0,
            disk_low: false,
            memory_high: false,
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
    fn no_progress_escalates_notify_prompt_restart_terminate() {
        let config = WatchdogConfig {
            no_progress_after: Duration::minutes(5),
            prompt_after: Duration::minutes(1),
            restart_after: Duration::minutes(3),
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

        assert!(
            watchdog
                .observe(&run, start + Duration::minutes(8))
                .is_empty()
        );

        let alerts = watchdog.observe(&run, start + Duration::minutes(9));
        assert_eq!(alerts[0].action, WatchdogAction::RestartRun);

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
        run.long_task = true;
        // Long past every escalation deadline, but still inside the grace
        // window: the whitelisted tool must not be restarted or terminated.
        assert!(
            watchdog
                .observe(&run, start + Duration::minutes(10))
                .is_empty()
        );
    }

    #[test]
    fn long_task_grace_expiry_allows_restart() {
        let config = WatchdogConfig {
            long_task_grace: Duration::minutes(2),
            restart_after: Duration::minutes(1),
            terminate_after: Duration::minutes(10),
            ..Default::default()
        };
        let mut watchdog = Watchdog::new(config);
        let start = Utc::now();
        let mut run = obs(RunState::Running, start);
        run.last_event_at = start;
        run.last_tool_signature = Some("shell.exec".into());
        run.last_tool_started_at = Some(start);
        run.long_task = true;
        assert!(
            watchdog
                .observe(&run, start + Duration::minutes(1))
                .is_empty()
        );
        // Past the grace window the normal ladder resumes.
        let alerts = watchdog.observe(&run, start + Duration::minutes(8));
        assert!(
            alerts
                .iter()
                .any(|alert| alert.action == WatchdogAction::RestartRun)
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
    fn queue_backlog_alerts_once_per_episode() {
        let mut watchdog = Watchdog::new(WatchdogConfig {
            backlog_threshold: 2,
            ..Default::default()
        });
        let now = Utc::now();
        let mut run = obs(RunState::Running, now);
        run.last_event_at = now;
        run.queued_tasks = 2;
        let alerts = watchdog.observe(&run, now);
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].action, WatchdogAction::Notify);
        assert!(alerts[0].reason.contains("queue backlog"));
        assert!(watchdog.observe(&run, now).is_empty());

        // Backlog clears, then returns: a new episode alerts again.
        run.queued_tasks = 1;
        assert!(watchdog.observe(&run, now).is_empty());
        run.queued_tasks = 2;
        assert_eq!(watchdog.observe(&run, now).len(), 1);
    }

    #[test]
    fn provider_error_streak_alerts_once() {
        let mut watchdog = Watchdog::new(WatchdogConfig {
            provider_error_threshold: 5,
            ..Default::default()
        });
        let now = Utc::now();
        let mut run = obs(RunState::Running, now);
        run.last_event_at = now;
        run.provider_error_streak = 4;
        assert!(watchdog.observe(&run, now).is_empty());
        run.provider_error_streak = 5;
        let alerts = watchdog.observe(&run, now);
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].action, WatchdogAction::Notify);
        assert!(alerts[0].reason.contains("provider error streak"));
        assert!(watchdog.observe(&run, now).is_empty());
    }

    #[test]
    fn disk_and_memory_alarms_are_notifications_only() {
        let mut watchdog = Watchdog::new(WatchdogConfig::default());
        let now = Utc::now();
        let mut run = obs(RunState::Running, now);
        run.last_event_at = now;
        run.disk_low = true;
        run.memory_high = true;
        let alerts = watchdog.observe(&run, now);
        assert_eq!(alerts.len(), 2);
        assert!(
            alerts
                .iter()
                .all(|alert| alert.action == WatchdogAction::Notify)
        );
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
