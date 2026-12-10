//! Outbox delivery wiring: channel registry construction and worker startup.
//!
//! v1 only delivers through the CLI adapter; external channel adapters are
//! not registered. The worker recovers rows left in `sending` by a previous
//! crash before its first drain. Startup failures are logged only; the daemon
//! never aborts because outbox delivery is unavailable.

use std::sync::Arc;

use tokio_util::sync::CancellationToken;

use sbot_channels::{ChannelRegistry, CliAdapter};
use sbot_server::{OutboxWorker, OutboxWorkerConfig};
use sbot_store::Store;

/// Build the registry used for outbound delivery.
pub fn build_channel_registry() -> ChannelRegistry {
    let registry = ChannelRegistry::new();
    if let Err(error) = registry.register_adapter(CliAdapter::new()) {
        tracing::warn!(error = %error, "outbox: CLI adapter registration failed");
    }
    registry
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
