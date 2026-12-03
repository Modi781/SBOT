//! Outbox delivery wiring: channel registry construction and worker startup.
//!
//! The CLI adapter is always registered. Feishu and email egress adapters are
//! registered only when their existing environment constructors succeed, so a
//! daemon without credentials stays fully functional for local delivery.
//!
//! The worker recovers rows left in `sending` by a previous crash before its
//! first drain. Startup failures are logged only; the daemon never aborts
//! because outbox delivery is unavailable.

use std::sync::Arc;

use tokio_util::sync::CancellationToken;

use sbot_channels::email::ENV_SMTP_HOST;
use sbot_channels::feishu_long::{
    ENV_FEISHU_APP_ID, ENV_FEISHU_APP_SECRET, FeishuLongConnectionConfig,
};
use sbot_channels::{ChannelRegistry, CliAdapter, EmailAdapter, EmailConfig, FeishuAdapter};
use sbot_server::{OutboxWorker, OutboxWorkerConfig};
use sbot_store::Store;

/// Build the registry used for outbound delivery.
pub fn build_channel_registry() -> ChannelRegistry {
    let registry = ChannelRegistry::new();
    if let Err(error) = registry.register_adapter(CliAdapter::new()) {
        tracing::warn!(error = %error, "outbox: CLI adapter registration failed");
    }
    register_feishu(&registry);
    register_email(&registry);
    registry
}

fn register_feishu(registry: &ChannelRegistry) {
    let configured = env_set(ENV_FEISHU_APP_ID) && env_set(ENV_FEISHU_APP_SECRET);
    if !configured {
        tracing::debug!(
            "outbox Feishu egress disabled: {ENV_FEISHU_APP_ID} and {ENV_FEISHU_APP_SECRET} are not set"
        );
        return;
    }
    let config = match FeishuLongConnectionConfig::from_env() {
        Ok(config) => config,
        Err(error) => {
            tracing::warn!(error = %error, "outbox Feishu egress disabled: invalid configuration");
            return;
        }
    };
    let adapter = match FeishuAdapter::new(config.adapter_config()) {
        Ok(adapter) => adapter,
        Err(error) => {
            tracing::warn!(error = %error, "outbox Feishu egress disabled: invalid adapter settings");
            return;
        }
    };
    match registry.register_adapter(adapter) {
        Ok(()) => tracing::info!("outbox channel adapter registered: feishu"),
        Err(error) => tracing::warn!(error = %error, "outbox Feishu adapter registration failed"),
    }
}

fn register_email(registry: &ChannelRegistry) {
    if !env_set(ENV_SMTP_HOST) {
        tracing::debug!("outbox email egress disabled: {ENV_SMTP_HOST} is not set");
        return;
    }
    let config = match EmailConfig::from_env() {
        Ok(config) => config,
        Err(error) => {
            tracing::warn!(error = %error, "outbox email egress disabled: invalid configuration");
            return;
        }
    };
    let adapter = match EmailAdapter::new(config) {
        Ok(adapter) => adapter,
        Err(error) => {
            tracing::warn!(error = %error, "outbox email egress disabled: invalid adapter settings");
            return;
        }
    };
    match registry.register_adapter(adapter) {
        Ok(()) => tracing::info!("outbox channel adapter registered: email"),
        Err(error) => tracing::warn!(error = %error, "outbox email adapter registration failed"),
    }
}

fn env_set(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|value| !value.to_string_lossy().trim().is_empty())
}

/// Spawn the outbox worker.
///
/// In-flight rows are requeued first, then the worker polls until `cancel`
/// fires. The returned handle is owned by the caller and dropped with the
/// daemon process.
pub fn spawn_outbox_worker(
    store: Arc<Store>,
    config: OutboxWorkerConfig,
    cancel: CancellationToken,
) -> tokio::task::JoinHandle<()> {
    let registry = build_channel_registry();
    tracing::info!(
        adapters = ?registry.names(),
        poll_interval_ms = config.poll_interval.as_millis(),
        "outbox worker starting"
    );
    tokio::spawn(async move {
        match store.requeue_inflight_outbox().await {
            Ok(0) => {}
            Ok(count) => tracing::info!(count, "outbox recovered in-flight entries"),
            Err(error) => {
                tracing::warn!(error = %error, "outbox could not recover in-flight entries");
            }
        }
        OutboxWorker::new(store, registry, config).run(cancel).await;
    })
}
