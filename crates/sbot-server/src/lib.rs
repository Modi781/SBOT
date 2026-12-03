//! SBOT control-plane server: JSON-RPC, authentication, pairing and web assets.

pub mod auth;
mod diagnostics;
mod metrics;
pub mod pairing;
pub mod rpc;
pub mod server;
pub mod tunnel;
mod webhooks;

pub use auth::{AuthContext, AuthError, Authorizer};
pub use pairing::{PairedClient, PairingManager, PairingSession};
pub use rpc::dispatch;
pub use server::{RateLimiter, Server, ServerConfig, ServerState, TlsSettings, session_token_for};
pub use tunnel::{
    NamedTunnelConfig, NamedTunnelStatus, TunnelError, TunnelManager, TunnelState, TunnelStatus,
};
pub use webhooks::{DEFAULT_MAX_BODY_BYTES, WebhookIngressConfig};
