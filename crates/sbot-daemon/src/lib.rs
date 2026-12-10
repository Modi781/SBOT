//! `sbotd` daemon: configuration, local token management and process wiring.

pub mod cleanup;
pub mod cli;
pub mod config;
pub mod doctor;
pub mod executor;
pub mod logging;
pub mod maintenance;
pub mod model_bootstrap;
pub mod outbox;
pub mod telemetry;

pub use cleanup::{CleanupPolicy, CleanupSummary, cleanup};
pub use cli::Args;
pub use config::{DaemonConfig, ModelConfig, TlsConfig, TunnelConfig};
pub use doctor::{DoctorCheck, DoctorReport, diagnose};
pub use executor::{StoreExecutorDirectory, build_hub, wire_engine_hooks};
pub use maintenance::{BackupSummary, MaintenanceError, RestoreSummary, backup, restore, run_cli};
pub use model_bootstrap::{
    ModelBootstrap, ModelSource, build_gateway, build_gateway_with_store, load_gateway_record,
    mock_bootstrap,
};
pub use outbox::{build_channel_registry, spawn_outbox_worker};
