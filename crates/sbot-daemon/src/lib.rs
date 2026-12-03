//! `sbotd` daemon: configuration, local token management and process wiring.

pub mod config;
pub mod model_bootstrap;

pub use config::{DaemonConfig, ModelConfig, TlsConfig, TunnelConfig};
pub use model_bootstrap::{ModelBootstrap, build_gateway, mock_bootstrap};
