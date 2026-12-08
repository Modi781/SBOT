use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Instant;

use anyhow::{Context, Result};
use clap::Parser;
use opentelemetry::trace::TracerProvider as _;
use opentelemetry_sdk::trace::TracerProvider;
use tracing_subscriber::layer::SubscriberExt as _;
use tracing_subscriber::registry::Registry;
use tracing_subscriber::util::SubscriberInitExt as _;
use tracing_subscriber::{EnvFilter, Layer};

use sbot_channels::ChannelError;
use sbot_channels::imap::{EmailPoller, ImapConfig, ImapMailbox, MailboxSource};
use sbot_daemon::cli::Args;
use sbot_domain::{AutonomyLevel, ChannelKind, RiskLevel};
use sbot_engine::attention::AttentionConfig;
use sbot_engine::{Engine, EngineApi, EngineConfig, EngineDeps, InboundEvent};
use sbot_memory::{MemoryPort, MemorySettings, StoreMemoryRepository, StoreMemoryService};
use sbot_policy::PolicyEngine;
use sbot_server::{
    NamedTunnelConfig, OutboxWorkerConfig, Server, ServerConfig, TlsSettings, TunnelManager,
    TunnelTokenStore,
};
use sbot_store::Store;
use sbot_tools::ToolRegistry;
use sbot_watchdog::WatchdogConfig;
use tokio_util::sync::CancellationToken;

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    // `--config` also covers `SBOT_CONFIG`, which is the daemon TOML path.
    // Only when neither was given do we look at the conventional install
    // locations; an explicit path never falls back to discovery.
    let config_path = match &args.config {
        Some(path) => Some(path.clone()),
        None => sbot_daemon::config::discover_config_path(),
    };
    let mut config = match &config_path {
        Some(path) => sbot_daemon::DaemonConfig::load(path)
            .with_context(|| format!("loading config {}", path.display()))?,
        None => {
            let mut config = sbot_daemon::DaemonConfig::default();
            config.apply_env();
            config.normalize();
            config
        }
    };
    apply_overrides(&mut config, &args);
    // Kept alive for the process lifetime so batched OTLP spans flush on exit.
    let _telemetry =
        sbot_daemon::telemetry::TelemetryGuard::new(init_tracing(&config, args.verbose));
    match &config_path {
        Some(path) => tracing::info!(config = %path.display(), "daemon config loaded"),
        None => tracing::info!("using built-in daemon config defaults"),
    }

    // Cleanup, backup, restore and Named Tunnel lifecycle commands are
    // one-shot: they run before any engine/server construction and exit
    // without starting the daemon.
    if args.has_one_shot_action() {
        sbot_daemon::run_cli(&args, &config)
            .await
            .context("maintenance command failed")?;
        return Ok(());
    }

    let local_token = config
        .ensure_data_dir()
        .context("preparing data directory and local token")?;

    // Reclaim old spills, undo backups and logs once at startup, then once a
    // day while the daemon runs. Cleanup is best-effort: it never blocks
    // startup on an I/O error and SBOT_CLEANUP_DAYS=0 disables it entirely.
    let cleanup_days = sbot_daemon::cleanup::cleanup_days_from_env();
    let _cleanup_scheduler = if cleanup_days == 0 {
        tracing::info!("scheduled cleanup disabled by SBOT_CLEANUP_DAYS=0");
        None
    } else {
        let summary = sbot_daemon::cleanup::cleanup(
            &config.data_dir,
            &config.workspace_root,
            &sbot_daemon::CleanupPolicy::from_days(cleanup_days, false),
        );
        log_cleanup(&summary);
        Some(spawn_cleanup_scheduler(
            config.data_dir.clone(),
            config.workspace_root.clone(),
            cleanup_days,
        ))
    };

    let store = Arc::new(
        Store::open(config.database_path())
            .with_context(|| format!("opening {}", config.database_path().display()))?,
    );

    let model = if args.mock {
        sbot_daemon::mock_bootstrap()
    } else {
        sbot_daemon::build_gateway_with_store(&config.model, &store)
            .await
            .context("building model gateway")?
    };
    // Mock mode still exposes the persisted gateway document to the UI; the
    // alternative is an empty record that a save would write over the real
    // configuration.
    let (gateway_record, gateway_source) = if args.mock {
        let record = sbot_daemon::load_gateway_record(&store).await;
        let source = if record.config.providers.is_empty() {
            "mock".to_owned()
        } else {
            "stored".to_owned()
        };
        (record, source)
    } else {
        (model.record.clone(), model.source.to_string())
    };
    tracing::info!(
        model = %model.model,
        source = %model.source,
        offline_mock = model.mock,
        "model gateway ready"
    );

    // Remote executors are opt-in. The hub is built before the tool registry
    // so device-bound tasks can dispatch through the shared registry; engine
    // hooks are attached after the engine starts.
    let executor_pki = config
        .executor
        .pki_dir
        .clone()
        .unwrap_or_else(|| config.data_dir.join("executor"));
    let executors = if config.executor.enabled {
        let hub = sbot_daemon::build_hub(store.clone(), &executor_pki)
            .await
            .context("building executor hub")?;
        tracing::info!(
            bind = %config.executor.bind,
            pki = %executor_pki.display(),
            "remote executor enabled"
        );
        Some(hub)
    } else {
        None
    };

    let mut tools = ToolRegistry::builtin();
    if let Some(hub) = &executors {
        tools.set_remote(hub.clone());
    }
    let tools = Arc::new(tools);
    let policy =
        Arc::new(PolicyEngine::from_default_toml().context("loading embedded default policy")?);
    let memory: Arc<dyn MemoryPort> = Arc::new(StoreMemoryService::new(
        Arc::new(StoreMemoryRepository::new(store.clone())),
        MemorySettings::default(),
    ));

    let attention = AttentionConfig {
        budget_per_day: config.attention.interruption_budget_per_day,
        dnd_start: config.attention.dnd_start.clone(),
        dnd_end: config.attention.dnd_end.clone(),
        utc_offset_minutes: chrono::Local::now().offset().local_minus_utc() / 60,
        snooze_hours: config.attention.snooze_hours.clone(),
    };

    let engine_config = EngineConfig {
        workspace_root: config.workspace_root.clone(),
        concurrency: config.engine.concurrency,
        max_steps: config.engine.max_steps,
        run_timeout: std::time::Duration::from_secs(config.engine.run_timeout_secs),
        approval_ttl_r2: std::time::Duration::from_secs(config.engine.approval_ttl_r2_secs),
        approval_ttl_r3: std::time::Duration::from_secs(config.engine.approval_ttl_r3_secs),
        worker_model: if model.mock {
            None
        } else {
            Some(model.model.clone())
        },
        // The main agent plans on the same configured model as workers. A bot
        // can still override this per bot.
        bot_model: if model.mock {
            None
        } else {
            Some(model.model.clone())
        },
        memory_extraction_model: std::env::var("SBOT_MEMORY_EXTRACTION_MODEL")
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty()),
        diagnosis_model: std::env::var("SBOT_DIAGNOSIS_MODEL")
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty()),
        autonomy: AutonomyLevel::L2,
        risk_ceiling: RiskLevel::R2,
        memory_budget_tokens: 6_000,
        context_budget_chars: sbot_engine::budget::DEFAULT_CONTEXT_BUDGET_CHARS,
        undo_window: std::time::Duration::from_secs(24 * 60 * 60),
        attention: attention.clone(),
        watchdog: WatchdogConfig::default(),
        max_tokens_per_task: config.engine.max_tokens_per_task,
        max_cost_micros_per_task: config.engine.max_cost_micros_per_task,
        max_tool_calls_per_task: config.engine.max_tool_calls_per_task,
        inbound_batch_window: std::time::Duration::from_millis(1_500),
        inbound_batch_max: 20,
        bot_route_timeout: std::time::Duration::from_secs(8),
        bot_route_max_tokens: 512,
        speculative_concurrency: 1,
        speculative_risk_ceiling: RiskLevel::R1,
        speculative_delivery_threshold: 0.6,
    };
    let model_gateway = Arc::new(sbot_engine::ModelGatewayService::new(
        store.clone(),
        gateway_record,
        gateway_source,
    ));
    let engine = Engine::new(
        EngineDeps {
            store: store.clone(),
            gateway: model.gateway.clone(),
            model_gateway,
            tools,
            policy,
            memory,
        },
        engine_config,
    );
    engine.start().await.context("starting engine")?;

    let executor_cancel = CancellationToken::new();
    if let Some(hub) = &executors {
        sbot_daemon::wire_engine_hooks(hub, engine.clone());
        let bind: SocketAddr =
            config.executor.bind.parse().with_context(|| {
                format!("invalid executor bind address {}", config.executor.bind)
            })?;
        let hub = hub.clone();
        let cancel = executor_cancel.clone();
        tokio::spawn(async move {
            if let Err(error) = sbot_executor::serve_executor_listener(hub, bind, cancel).await {
                tracing::error!(error = %error, "executor listener stopped");
            }
        });
    }
    // Kept for the process lifetime (including the disabled case); dropping
    // the guard cancels a running executor listener.
    let _executor_shutdown = executor_cancel.drop_guard();

    // Timer and calendar-reminder schedulers are cheap local pollers. Their
    // cancellation token is dropped (cancelled) when main exits.
    let scheduler_cancel = CancellationToken::new();
    let _timer_scheduler = sbot_daemon::spawn_timer_scheduler(
        engine.clone(),
        config.workspace_root.clone(),
        scheduler_cancel.clone(),
    );
    let _calendar_scheduler = sbot_daemon::spawn_calendar_reminders(
        engine.clone(),
        config.workspace_root.clone(),
        scheduler_cancel.clone(),
    );
    let _scheduler_shutdown = scheduler_cancel.drop_guard();

    // Scheduled daily/weekly briefs are enabled by default and disabled with
    // SBOT_BRIEF_ENABLED=0. The last-run file lives in the data directory so a
    // restart cannot duplicate the same day's brief; invalid configuration or
    // delivery failures are logged and never abort the daemon.
    let brief_cancel = CancellationToken::new();
    let brief_schedule = match sbot_daemon::BriefSchedule::from_env_optional() {
        Ok(Some(schedule)) => Some(schedule),
        Ok(None) => {
            tracing::info!("scheduled briefs disabled by SBOT_BRIEF_ENABLED");
            None
        }
        Err(error) => {
            tracing::warn!(error = %error, "scheduled briefs disabled: invalid configuration");
            None
        }
    };
    let _brief_scheduler = brief_schedule.map(|schedule| {
        sbot_daemon::spawn_brief_scheduler(
            store.clone(),
            config.data_dir.join(sbot_daemon::BRIEF_STATE_FILE),
            schedule,
            brief_cancel.clone(),
        )
    });
    let _brief_shutdown = _brief_scheduler.as_ref().map(|_| brief_cancel.drop_guard());

    // Outbox delivery runs after commit; rows left in `sending` by a previous
    // crash are requeued before the first drain. The drop guard cancels the
    // worker when main exits.
    let outbox_cancel = CancellationToken::new();
    let _outbox_worker = sbot_daemon::spawn_outbox_worker(
        store.clone(),
        OutboxWorkerConfig::default(),
        outbox_cancel.clone(),
    );
    let _outbox_shutdown = outbox_cancel.drop_guard();

    // Task-completion replies to Feishu/email threads flow through the outbox.
    // The dispatcher only logs failures and stops with its own cancellation
    // token when main exits.
    let replies_cancel = CancellationToken::new();
    let _reply_dispatcher =
        sbot_daemon::spawn_reply_dispatcher(store.clone(), engine.clone(), replies_cancel.clone());
    let _replies_shutdown = replies_cancel.drop_guard();

    // Feishu long-connection ingress is opt-in via SBOT_FEISHU_APP_ID/SECRET.
    // The drop guard cancels the task when main exits.
    let feishu_cancel = CancellationToken::new();
    let _feishu_long =
        sbot_daemon::spawn_feishu_long_connection(engine.clone(), feishu_cancel.clone());
    let _feishu_shutdown = feishu_cancel.drop_guard();

    let bind: SocketAddr = config
        .bind
        .parse()
        .with_context(|| format!("invalid bind address {}", config.bind))?;
    let tls = if config.tls.enabled || args.tls {
        Some(TlsSettings {
            cert_path: config.tls.cert_path.clone(),
            key_path: config.tls.key_path.clone(),
            self_signed: config.tls.self_signed,
        })
    } else {
        None
    };

    let mut server_config = ServerConfig {
        bind,
        local_token,
        allow_loopback_without_token: false,
        workspace_root: config.workspace_root.clone(),
        data_dir: Some(config.data_dir.clone()),
        database_path: Some(config.database_path()),
        mobile_web_dir: Some(
            config
                .mobile_web_dir
                .clone()
                .unwrap_or_else(|| config.data_dir.join("mobile-web")),
        ),
        model_name: Some(model.model.clone()),
        tls,
        executors: executors.clone(),
        public_endpoint: None,
        tunnel_mode: None,
        tunnel_demo_only: false,
        attention,
        started_at: Instant::now(),
    };

    // Keep the manager alive for the process lifetime so the child tunnel is
    // not dropped while the daemon runs.
    let tunnel_mode = if args.tunnel && config.tunnel.mode.eq_ignore_ascii_case("off") {
        "quick".to_owned()
    } else {
        config.tunnel.mode.clone()
    };
    let mut tunnel = None;
    if tunnel_mode.eq_ignore_ascii_case("quick") {
        let manager = match &config.tunnel.cloudflared_path {
            Some(path) => TunnelManager::with_cloudflared_path(bind.port(), path),
            None => TunnelManager::new(bind.port()),
        };
        match manager.start_quick().await {
            Ok(status) => {
                server_config.public_endpoint = status.url.clone();
                tracing::info!(
                    url = status.url.as_deref().unwrap_or("<pending>"),
                    "Quick Tunnel started"
                );
            }
            Err(err) => {
                tracing::warn!(error = %err, "Quick Tunnel unavailable; continuing locally");
            }
        }
        tunnel = Some(manager);
    } else if tunnel_mode.eq_ignore_ascii_case("named") {
        match config.tunnel.hostname.clone() {
            Some(hostname) => {
                let manager = match &config.tunnel.cloudflared_path {
                    Some(path) => TunnelManager::with_cloudflared_path(bind.port(), path),
                    None => TunnelManager::new(bind.port()),
                };
                let token_file = config.tunnel.token_file_path(&config.data_dir);
                let store = TunnelTokenStore::new(
                    config.tunnel.token_env.clone(),
                    token_file.clone(),
                    config.tunnel.use_keychain,
                );
                // Resolve once to report the source and give an actionable hint;
                // start_named resolves again when launching cloudflared.
                let resolved = store.resolve();
                let mut start = false;
                match &resolved {
                    Ok(Some(found)) => {
                        start = true;
                        tracing::info!(
                            hostname = %hostname,
                            source = %found.source,
                            token_file = %token_file
                                .as_deref()
                                .map(|path| path.display().to_string())
                                .unwrap_or_else(|| "<none>".to_owned()),
                            "Named Tunnel token resolved"
                        );
                    }
                    Ok(None) => {
                        tracing::error!(
                            hostname = %hostname,
                            token_env = %config.tunnel.token_env,
                            token_file = %token_file
                                .as_deref()
                                .map(|path| path.display().to_string())
                                .unwrap_or_else(|| "<none>".to_owned()),
                            "Named Tunnel token not found; set the environment variable, store it \
                             with `sbotd --tunnel-setup --hostname <host>`, or write it to the \
                             token file. Staying local."
                        );
                    }
                    Err(error) => {
                        tracing::error!(
                            hostname = %hostname,
                            error = %error,
                            "Named Tunnel token is unusable; staying local"
                        );
                    }
                }
                if start {
                    let mut named = NamedTunnelConfig::new(hostname)
                        .with_token_env(config.tunnel.token_env.clone())
                        .with_keychain(config.tunnel.use_keychain);
                    if let Some(path) = &token_file {
                        named = named.with_token_file(path);
                    }
                    match manager.start_named(named).await {
                        Ok(status) => {
                            server_config.public_endpoint = status.url.clone();
                            tracing::info!(
                                url = status.url.as_deref().unwrap_or("<pending>"),
                                hostname = %status.hostname,
                                "Named Tunnel started"
                            );
                        }
                        Err(err) => {
                            tracing::warn!(
                                error = %err,
                                "Named Tunnel unavailable; continuing locally"
                            );
                        }
                    }
                }
                tunnel = Some(manager);
            }
            None => {
                tracing::warn!("tunnel.mode=named requires tunnel.hostname; staying local");
            }
        }
    }
    let _tunnel = tunnel;

    // The selected mode is advertised through `server.info` so the console can
    // label demo-only Quick Tunnels even when `cloudflared` failed to start.
    server_config.tunnel_mode = Some(tunnel_mode.clone());
    server_config.tunnel_demo_only = tunnel_mode.eq_ignore_ascii_case("quick");

    let scheme = if server_config.tls.is_some() {
        "https"
    } else {
        "http"
    };
    tracing::info!(
        url = %format!("{scheme}://{bind}"),
        token_file = %config.local_token_path().display(),
        workspace = %config.workspace_root.display(),
        "sbotd ready"
    );
    tracing::info!("open the console or run `sbot run \"...\"` from another shell");

    // Inbound email is opt-in: nothing starts unless SBOT_IMAP_HOST is set.
    let email_cancel = CancellationToken::new();
    let _email_ingress = spawn_email_ingress(engine.clone(), email_cancel.clone());
    // Dropped when main exits (including on a server error), cancelling the
    // poller's run loop.
    let _email_shutdown = email_cancel.drop_guard();

    let server = Server::from_config(store, engine, server_config);
    #[cfg(unix)]
    if !args.no_unix_socket {
        let socket_path = args
            .unix_socket
            .clone()
            .unwrap_or_else(|| config.data_dir.join("sbotd.sock"));
        let unix_cancel = CancellationToken::new();
        let serve_cancel = unix_cancel.clone();
        let state = server.state().clone();
        tokio::spawn(async move {
            if let Err(error) = sbot_server::unix::serve(socket_path, state, serve_cancel).await {
                tracing::warn!(error = %error, "unix rpc listener stopped");
            }
        });
        // The listener task ends with the process; a stale socket file is
        // removed by the next `serve` call.
        drop(unix_cancel);
    }
    #[cfg(not(unix))]
    if !args.no_unix_socket {
        tracing::warn!(
            "unix socket transport is not supported on this platform; using HTTP/WebSocket only"
        );
    }
    server.run().await.context("server stopped")
}

/// Start IMAP polling when `SBOT_IMAP_HOST` is configured.
///
/// Returns `None` when email ingress is not requested or its environment is
/// invalid. Logs only connection metadata, never message bodies or secrets.
fn spawn_email_ingress(
    engine: Arc<Engine>,
    cancel: CancellationToken,
) -> Option<tokio::task::JoinHandle<()>> {
    if std::env::var_os(sbot_channels::imap::ENV_IMAP_HOST).is_none() {
        tracing::debug!("IMAP ingress disabled: SBOT_IMAP_HOST is not set");
        return None;
    }
    let config = match ImapConfig::from_env() {
        Ok(config) => config,
        Err(error) => {
            tracing::warn!(error = %error, "IMAP ingress disabled: invalid configuration");
            return None;
        }
    };
    let mailbox = match ImapMailbox::new(config.clone()) {
        Ok(mailbox) => mailbox,
        Err(error) => {
            tracing::warn!(error = %error, "IMAP ingress disabled: invalid mailbox settings");
            return None;
        }
    };
    let source: Arc<dyn MailboxSource> = Arc::new(mailbox);
    let poller = match EmailPoller::new(config.clone(), source) {
        Ok(poller) => poller,
        Err(error) => {
            tracing::warn!(error = %error, "IMAP ingress disabled: invalid poller settings");
            return None;
        }
    };
    tracing::info!(
        host = %config.host,
        port = config.port,
        mailbox = %config.mailbox,
        tls = config.use_tls,
        poll_interval_secs = config.poll_interval.as_secs(),
        "IMAP email ingress starting"
    );
    Some(tokio::spawn(async move {
        let result = poller
            .run(cancel, move |event| {
                let engine = engine.clone();
                async move {
                    let inbound = InboundEvent {
                        workspace_id: None,
                        channel: ChannelKind::Email,
                        external_id: event.external_id,
                        thread_external_id: event.thread_external_id,
                        actor: event.actor,
                        text: event.text,
                        metadata: event.metadata,
                        trust: None,
                    };
                    engine
                        .submit_inbound(inbound)
                        .await
                        .map(|_| ())
                        .map_err(|error| {
                            ChannelError::Validation(format!(
                                "engine rejected inbound email: {error}"
                            ))
                        })
                }
            })
            .await;
        if let Err(error) = result {
            tracing::error!(error = %error, "IMAP email ingress stopped");
        }
    }))
}

/// Log one cleanup summary. Counts are sufficient for normal operation; only
/// failure reasons (already reduced to file names) are emitted on warnings.
fn log_cleanup(summary: &sbot_daemon::CleanupSummary) {
    if summary.errors.is_empty() {
        tracing::info!(
            scanned = summary.scanned,
            removed = summary.removed,
            freed_bytes = summary.freed_bytes,
            skipped = summary.skipped,
            dry_run = summary.dry_run,
            "cleanup pass finished"
        );
    } else {
        tracing::warn!(
            scanned = summary.scanned,
            removed = summary.removed,
            freed_bytes = summary.freed_bytes,
            skipped = summary.skipped,
            dry_run = summary.dry_run,
            errors = ?summary.errors,
            "cleanup pass finished with errors"
        );
    }
}

/// Repeat the startup cleanup once a day without blocking the runtime.
fn spawn_cleanup_scheduler(
    data_dir: std::path::PathBuf,
    workspace_root: std::path::PathBuf,
    cleanup_days: u64,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(sbot_daemon::cleanup::CLEANUP_INTERVAL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        // The startup pass already ran; wait one full interval before the
        // first scheduled pass.
        ticker.tick().await;
        loop {
            ticker.tick().await;
            let data_dir = data_dir.clone();
            let workspace_root = workspace_root.clone();
            let result = tokio::task::spawn_blocking(move || {
                sbot_daemon::cleanup::cleanup(
                    &data_dir,
                    &workspace_root,
                    &sbot_daemon::CleanupPolicy::from_days(cleanup_days, false),
                )
            })
            .await;
            match result {
                Ok(summary) => log_cleanup(&summary),
                Err(error) => tracing::warn!(error = %error, "scheduled cleanup task failed"),
            }
        }
    })
}

fn apply_overrides(config: &mut sbot_daemon::DaemonConfig, args: &Args) {
    if let Some(bind) = &args.bind {
        config.bind = bind.clone();
    }
    if let Some(data_dir) = &args.data_dir {
        config.data_dir = data_dir.clone();
    }
    if let Some(root) = &args.workspace_root {
        config.workspace_root = root.clone();
    }
    if let Some(path) = &args.mobile_web_dir {
        config.mobile_web_dir = Some(path.clone());
    }
    if let Some(model) = &args.model {
        config.model.default_model = model.clone();
    }
    if args.mock {
        config.model.default_model = "mock/echo".to_owned();
        config.model.mock_if_missing = true;
    }
    if args.tls {
        config.tls.enabled = true;
    }
    config.normalize();
}

fn init_tracing(config: &sbot_daemon::DaemonConfig, verbose: bool) -> Option<TracerProvider> {
    let level = if verbose {
        "debug".to_owned()
    } else {
        config.log.level.clone()
    };
    let filter = EnvFilter::try_from_default_env()
        .or_else(|_| EnvFilter::try_new(&level))
        .unwrap_or_else(|_| EnvFilter::new("info"));

    let provider = sbot_daemon::telemetry::otlp_provider();
    let otel_layer = provider.as_ref().map(|provider| {
        let tracer = provider.tracer(sbot_daemon::telemetry::TRACER_NAME);
        tracing_opentelemetry::layer().with_tracer(tracer)
    });

    tracing_subscriber::registry()
        .with(fmt_layer(config))
        .with(filter)
        .with(otel_layer)
        .init();

    // `otlp_provider` builds before the subscriber exists, so repeat the
    // opt-in check now that a warning can actually be emitted.
    if provider.is_none()
        && sbot_daemon::telemetry::otlp_endpoint_configured(
            std::env::var(sbot_daemon::telemetry::OTLP_ENDPOINT_ENV)
                .ok()
                .as_deref(),
            std::env::var(sbot_daemon::telemetry::OTLP_TRACES_ENDPOINT_ENV)
                .ok()
                .as_deref(),
        )
    {
        tracing::warn!("OTLP trace export requested but unavailable; using local logs only");
    }
    provider
}

/// Local human/JSON log layer. An optional OTLP layer is added alongside it,
/// so exporter availability never changes the console format or redaction.
fn fmt_layer(config: &sbot_daemon::DaemonConfig) -> Box<dyn Layer<Registry> + Send + Sync> {
    if config.log.json {
        if config.log.redact {
            tracing_subscriber::fmt::layer()
                .with_target(true)
                .with_writer(sbot_daemon::logging::RedactingMakeWriter)
                .json()
                .boxed()
        } else {
            tracing_subscriber::fmt::layer()
                .with_target(true)
                .json()
                .boxed()
        }
    } else if config.log.redact {
        tracing_subscriber::fmt::layer()
            .with_target(true)
            .with_writer(sbot_daemon::logging::RedactingMakeWriter)
            .boxed()
    } else {
        tracing_subscriber::fmt::layer().with_target(true).boxed()
    }
}
