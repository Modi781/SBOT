//! Control-loop behavior without a live Core.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use chrono::Utc;
use sbot_watchdogd::{
    LoopConfig, LoopEvent, TickOutcome, TickReport, WatchdogBackend, run_loop, tick_once,
};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

struct FakeBackend {
    calls: AtomicU32,
    fail_first: u32,
    core: String,
}

#[async_trait]
impl WatchdogBackend for FakeBackend {
    fn core(&self) -> &str {
        &self.core
    }

    async fn tick(&self, _report: &TickReport) -> Result<TickOutcome, String> {
        let call = self.calls.fetch_add(1, Ordering::SeqCst);
        if call < self.fail_first {
            return Err("connection refused".to_owned());
        }
        Ok(TickOutcome {
            last_tick_at: Some(Utc::now()),
            alert_count: 1,
            alerts: vec![serde_json::json!({
                "task_id": "task_test",
                "run_id": "run_test",
                "action": "Notify",
                "reason": "no progress",
                "at": "2026-12-05T00:00:00Z"
            })],
            external_pid: Some(42),
        })
    }
}

fn report() -> TickReport {
    TickReport {
        pid: 7,
        hostname: "test-host".to_owned(),
        version: "test".to_owned(),
        workspace_id: None,
    }
}

#[tokio::test]
async fn loop_reports_threshold_failures_then_recovery() {
    let backend = Arc::new(FakeBackend {
        calls: AtomicU32::new(0),
        fail_first: 3,
        core: "http://core.test".to_owned(),
    });
    let (events, mut received) = mpsc::channel(16);
    let cancel = CancellationToken::new();
    let runner = tokio::spawn(run_loop(
        backend,
        LoopConfig {
            interval: Duration::from_millis(20),
            failure_threshold: 2,
            report: report(),
        },
        events,
        cancel.clone(),
    ));

    let first = tokio::time::timeout(Duration::from_secs(2), received.recv())
        .await
        .expect("first event")
        .expect("channel");
    match first {
        LoopEvent::Failed(failure) => {
            assert_eq!(failure.consecutive_failures, 2);
            assert_eq!(failure.core, "http://core.test");
            assert_eq!(failure.error, "connection refused");
        }
        other => panic!("expected threshold failure, got {other:?}"),
    }

    let second = tokio::time::timeout(Duration::from_secs(2), received.recv())
        .await
        .expect("second event")
        .expect("channel");
    match second {
        LoopEvent::Recovered { after_failures } => assert_eq!(after_failures, 3),
        other => panic!("expected recovery, got {other:?}"),
    }

    let third = tokio::time::timeout(Duration::from_secs(2), received.recv())
        .await
        .expect("third event")
        .expect("channel");
    match third {
        LoopEvent::Ticked(outcome) => {
            assert_eq!(outcome.alert_count, 1);
            assert_eq!(outcome.alerts.len(), 1);
            assert_eq!(outcome.external_pid, Some(42));
        }
        other => panic!("expected tick, got {other:?}"),
    }

    cancel.cancel();
    let _ = runner.await;
}

#[tokio::test]
async fn tick_once_returns_the_backend_outcome() {
    let backend = FakeBackend {
        calls: AtomicU32::new(0),
        fail_first: 0,
        core: "http://core.test".to_owned(),
    };
    let outcome = tick_once(&backend, &report()).await.expect("tick");
    assert_eq!(outcome.alert_count, 1);
    assert_eq!(outcome.external_pid, Some(42));
    assert_eq!(backend.calls.load(Ordering::SeqCst), 1);
}
