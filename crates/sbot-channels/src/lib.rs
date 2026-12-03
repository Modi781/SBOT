//! Channel adapters for SBOT ingestion and delivery.
//!
//! Every adapter implements [`ChannelAdapter`]. Ingress-only adapters (webhook)
//! normalize provider callbacks into [`SourceEvent`]; egress adapters (CLI,
//! Feishu, email) deliver [`OutboundMessage`] values and return a
//! [`SendReceipt`].
//!
//! Implemented here:
//! - CLI capture adapter for local runs and tests
//! - HMAC/timestamp/nonce verified webhook ingress
//! - Feishu v2 message normalization and text egress
//! - SMTP email egress plus JSON inbound normalization
//!
//! Deferred: Feishu long-connection subscriber, WebSocket event loop, IMAP
//! IDLE/polling, and the generic rate limiter (owned by the ingress server).

pub mod cli;
pub mod email;
pub mod feishu;
pub mod helpers;
pub mod registry;
pub mod types;
pub mod webhook;

pub use cli::CliAdapter;
pub use email::{EmailAdapter, EmailConfig, parse_email_event};
pub use feishu::{DEFAULT_FEISHU_BASE_URL, FeishuAdapter, FeishuConfig};
pub use helpers::{
    MAX_TEXT_CHARS, ReadPosition, is_self_message, read_position, validate_source_event,
    validate_text, validate_thread_id,
};
pub use registry::ChannelRegistry;
pub use types::{
    ChannelAdapter, ChannelError, ChannelHealth, OutboundMessage, SendReceipt, SourceEvent,
};
pub use webhook::{
    DEFAULT_MAX_AGE_SECS, HEADER_NONCE, HEADER_SIGNATURE, HEADER_TIMESTAMP, WebhookAdapter,
    WebhookConfig,
};
