//! Typed JSON-RPC + WebSocket client for the SBOT local and remote API.
//!
//! The transport is deliberately WebSocket + JSON-RPC only; this crate has no
//! SSE dependency and does not use server-sent events.
//!
//! ```no_run
//! use sbot_client::SbotClient;
//!
//! # async fn example() -> Result<(), sbot_client::ClientError> {
//! let client = SbotClient::from_env()?;
//! let health = client.health().await?;
//! println!("server {} healthy={}", health.version, health.ok);
//! # Ok(())
//! # }
//! ```

pub mod client;
pub mod config;
pub mod error;
pub mod stream;

pub use client::{SbotClient, new_idempotency_key};
pub use config::{
    ClientConfig, ClientConfigBuilder, DEFAULT_BASE_URL, DEFAULT_TIMEOUT, ENV_BASE_URL, ENV_TOKEN,
};
pub use error::ClientError;
pub use sbot_protocol::params::{
    MemoryExportParams, MemoryExportResult, MemoryImportParams, MemoryImportResult,
};
pub use stream::{EventStream, SyncSubscribeParams};

#[cfg(test)]
mod tests {
    #[test]
    fn does_not_depend_on_sse() {
        let manifest = include_str!("../Cargo.toml").to_ascii_lowercase();
        assert!(
            !manifest.contains("eventsource"),
            "SSE clients are not part of the SBOT transport"
        );
        assert!(
            !manifest.contains("sse"),
            "SSE dependencies are not allowed (WebSocket + JSON-RPC only)"
        );
    }
}
