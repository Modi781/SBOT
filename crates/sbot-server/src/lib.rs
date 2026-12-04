//! SBOT control-plane server: JSON-RPC, authentication, pairing and web assets.

pub mod auth;
mod diagnostics;
pub mod health;
mod metrics;
pub mod outbox;
pub mod pairing;
mod privacy;
pub mod rpc;
pub mod server;
pub mod tunnel;
pub mod tunnel_token;
#[cfg(unix)]
pub mod unix;
mod webhooks;

pub use auth::{AuthContext, AuthError, Authorizer};
pub use outbox::{
    DEFAULT_BASE_BACKOFF, DEFAULT_BATCH_LIMIT, DEFAULT_JITTER_CAP, DEFAULT_MAX_ATTEMPTS,
    DEFAULT_MAX_BACKOFF, DEFAULT_MAX_PER_SECOND_PER_ADAPTER, DEFAULT_POLL_INTERVAL,
    OutboxDrainStats, OutboxPayload, OutboxWorker, OutboxWorkerConfig, enqueue_outbox,
};
pub use pairing::{ClientRole, PairedClient, PairingManager, PairingSession};
pub use rpc::dispatch;
pub use server::{RateLimiter, Server, ServerConfig, ServerState, TlsSettings, session_token_for};
pub use tunnel::{
    NamedTunnelConfig, NamedTunnelStatus, RedactedToken, TunnelError, TunnelManager, TunnelState,
    TunnelStatus,
};
pub use tunnel_token::{
    ResolvedToken, TOKEN_FILE_MAX_BYTES, TokenSource, TokenStatus, TunnelTokenStore,
};
pub use webhooks::{DEFAULT_MAX_BODY_BYTES, WebhookIngressConfig};
