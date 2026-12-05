//! `sbot-watchdogd`: independent control loop for Core.
//!
//! Core keeps its in-process watchdog as a fallback; when this process is
//! alive it leases the loop through `watchdog.tick`. If Core becomes
//! unreachable the daemon can post an external alert and optionally run a
//! service-manager restart command.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use clap::Parser;
use sbot_client::{ClientConfig, SbotClient};
use sbot_watchdogd::{
    FailureReport, LoopConfig, LoopEvent, SbotBackend, TickReport, run_loop, tick_once,
};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Parser)]
#[command(
    name = "sbot-watchdogd",
    version,
    about = "Independent SBOT watchdog control loop"
)]
struct Args {
    /// Core base URL, e.g. `http://127.0.0.1:8787`.
    #[arg(long, env = "SBOT_URL", default_value = "http://127.0.0.1:8787")]
    url: String,
    /// Local token; defaults to `SBOT_TOKEN` or `<data_dir>/local.token`.
    #[arg(long)]
    token: Option<String>,
    #[arg(long)]
    token_file: Option<PathBuf>,
    #[arg(long, default_value_t = 60)]
    interval_secs: u64,
    /// Consecutive failures before an alert/restart attempt.
    #[arg(long, default_value_t = 3)]
    restart_after: u32,
    /// Optional shell command run when Core is unreachable (service manager).
    #[arg(long)]
    restart_command: Option<String>,
    /// Minimum seconds between restart attempts.
    #[arg(long, default_value_t = 300)]
    restart_cooldown_secs: u64,
    /// Maximum restart attempts; `0` means unlimited.
    #[arg(long, default_value_t = 5)]
    max_restarts: u32,
    /// Optional webhook that receives Core-down alerts as JSON.
    #[arg(long)]
    webhook_url: Option<String>,
    /// Run exactly one tick and exit (exit code 1 when Core is unreachable).
    #[arg(long)]
    once: bool,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    init_tracing();
    let token = resolve_token(&args);
    let mut config = ClientConfig::new(args.url.clone()).context("invalid --url")?;
    config.token = token;
    let client = SbotClient::new(config).context("building core client")?;
    let backend = Arc::new(SbotBackend::new(client));
    let report = TickReport {
        pid: std::process::id(),
        hostname: hostname(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        workspace_id: None,
    };

    if args.once {
        return match tick_once(backend.as_ref(), &report).await {
            Ok(outcome) => {
                println!(
                    "{}",
                    serde_json::json!({
                        "core": args.url,
                        "last_tick_at": outcome.last_tick_at,
                        "alerts": outcome.alert_count,
                        "external_pid": outcome.external_pid,
                    })
                );
                Ok(())
            }
            Err(error) => {
                eprintln!("watchdog tick failed for {}: {error}", args.url);
                std::process::exit(1);
            }
        };
    }

    let interval = Duration::from_secs(args.interval_secs.clamp(1, 3600));
    let cancel = CancellationToken::new();
    let shutdown = cancel.clone();
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            tracing::info!("shutdown requested");
            shutdown.cancel();
        }
    });

    let (events, mut received) = tokio::sync::mpsc::channel(32);
    let loop_backend = backend.clone();
    let loop_report = report.clone();
    let loop_cancel = cancel.clone();
    let runner = tokio::spawn(async move {
        run_loop(
            loop_backend,
            LoopConfig {
                interval,
                failure_threshold: args.restart_after.max(1),
                report: loop_report,
            },
            events,
            loop_cancel,
        )
        .await;
    });

    let webhook = args
        .webhook_url
        .clone()
        .map(|url| (url, reqwest::Client::new()));
    let mut seen_alerts: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut restarts = 0u32;
    let mut last_restart: Option<Instant> = None;
    while let Some(event) = received.recv().await {
        match event {
            LoopEvent::Ticked(outcome) => {
                tracing::debug!(
                    alerts = outcome.alert_count,
                    last_tick_at = ?outcome.last_tick_at,
                    external_pid = ?outcome.external_pid,
                    "watchdog tick"
                );
                // Forward task alerts without the attention gate. Core keeps
                // the last 50 alerts, so dedupe by the alert timestamp.
                if let Some((url, client)) = &webhook {
                    if seen_alerts.len() > 512 {
                        seen_alerts.clear();
                    }
                    for alert in &outcome.alerts {
                        let key = alert_key(alert);
                        if seen_alerts.insert(key) {
                            post_watchdog_alert(client, url, alert).await;
                        }
                    }
                }
            }
            LoopEvent::Recovered { after_failures } => {
                tracing::info!(after_failures, "core connection recovered");
            }
            LoopEvent::Failed(report) => {
                tracing::error!(
                    consecutive_failures = report.consecutive_failures,
                    core = %report.core,
                    error = %report.error,
                    "core unreachable"
                );
                if let Some((url, client)) = &webhook {
                    post_alert(client, url, &report, &args).await;
                }
                if let Some(command) = &args.restart_command {
                    let unlimited = args.max_restarts == 0;
                    let allowed = unlimited || restarts < args.max_restarts;
                    let cooled = last_restart.is_none_or(|at| {
                        at.elapsed() >= Duration::from_secs(args.restart_cooldown_secs)
                    });
                    if allowed && cooled {
                        restarts += 1;
                        last_restart = Some(Instant::now());
                        tracing::warn!(command, attempt = restarts, "restarting core");
                        match run_command(command).await {
                            Ok(status) => tracing::warn!(%status, "restart command finished"),
                            Err(error) => tracing::error!(error = %error, "restart command failed"),
                        }
                    } else if !allowed {
                        tracing::error!(
                            max_restarts = args.max_restarts,
                            "restart budget exhausted; core still unreachable"
                        );
                    }
                }
            }
        }
    }
    let _ = runner.await;
    Ok(())
}

fn init_tracing() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("sbot_watchdogd=info,warn"));
    let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();
}

fn resolve_token(args: &Args) -> Option<String> {
    if let Some(token) = &args.token {
        return Some(token.clone());
    }
    if let Ok(token) = std::env::var("SBOT_TOKEN")
        && !token.trim().is_empty()
    {
        return Some(token);
    }
    let path = args.token_file.clone().unwrap_or_else(|| {
        let data_dir = std::env::var_os("SBOT_DATA_DIR")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME")
                    .or_else(|| std::env::var_os("USERPROFILE"))
                    .map(|home| PathBuf::from(home).join(".sbot"))
            })
            .unwrap_or_else(|| PathBuf::from(".sbot"));
        data_dir.join("local.token")
    });
    std::fs::read_to_string(path)
        .ok()
        .map(|token| token.trim().to_owned())
        .filter(|token| !token.is_empty())
}

fn hostname() -> String {
    std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .unwrap_or_else(|_| "unknown".to_owned())
}

fn alert_key(alert: &serde_json::Value) -> String {
    format!(
        "{}:{}:{}:{}",
        alert
            .get("task_id")
            .and_then(serde_json::Value::as_str)
            .unwrap_or(""),
        alert
            .get("run_id")
            .and_then(serde_json::Value::as_str)
            .unwrap_or(""),
        alert
            .get("action")
            .map(serde_json::Value::to_string)
            .unwrap_or_default(),
        alert
            .get("at")
            .and_then(serde_json::Value::as_str)
            .unwrap_or(""),
    )
}

async fn post_watchdog_alert(client: &reqwest::Client, url: &str, alert: &serde_json::Value) {
    let body = serde_json::json!({
        "source": "sbot-watchdogd",
        "event": "watchdog_alert",
        "alert": alert,
        "hostname": hostname(),
        "pid": std::process::id(),
    });
    let result = client
        .post(url)
        .timeout(Duration::from_secs(10))
        .json(&body)
        .send()
        .await;
    match result {
        Ok(response) if response.status().is_success() => {
            tracing::info!(status = %response.status(), "watchdog alert delivered");
        }
        Ok(response) => {
            tracing::warn!(status = %response.status(), "watchdog alert rejected");
        }
        Err(error) => tracing::warn!(error = %error, "watchdog alert failed"),
    }
}

async fn post_alert(client: &reqwest::Client, url: &str, report: &FailureReport, args: &Args) {
    let body = serde_json::json!({
        "source": "sbot-watchdogd",
        "event": "core_unreachable",
        "core": report.core,
        "consecutive_failures": report.consecutive_failures,
        "error": report.error,
        "hostname": hostname(),
        "pid": std::process::id(),
        "version": env!("CARGO_PKG_VERSION"),
        "restart_configured": args.restart_command.is_some(),
    });
    let result = client
        .post(url)
        .timeout(Duration::from_secs(10))
        .json(&body)
        .send()
        .await;
    match result {
        Ok(response) if response.status().is_success() => {
            tracing::info!(status = %response.status(), "core-down alert delivered");
        }
        Ok(response) => {
            tracing::warn!(status = %response.status(), "core-down alert rejected");
        }
        Err(error) => tracing::warn!(error = %error, "core-down alert failed"),
    }
}

async fn run_command(command: &str) -> Result<String> {
    #[cfg(windows)]
    let mut child = tokio::process::Command::new("cmd")
        .args(["/C", command])
        .spawn()
        .context("spawning restart command")?;
    #[cfg(not(windows))]
    let mut child = tokio::process::Command::new("sh")
        .args(["-c", command])
        .spawn()
        .context("spawning restart command")?;
    let status = tokio::time::timeout(Duration::from_secs(60), child.wait())
        .await
        .context("restart command timed out")??;
    Ok(status.to_string())
}
