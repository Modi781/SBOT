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
//! - IMAP polling ingress (`UNSEEN` search, RFC 822 parsing, thread mapping)
//!
//! Deferred: Feishu long-connection subscriber, WebSocket event loop, IMAP
//! IDLE, and the generic rate limiter (owned by the ingress server).

pub mod cli;
pub mod email;
pub mod feishu;
pub mod helpers;
pub mod imap;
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
pub use imap::{
    DEFAULT_IMAP_MAILBOX, DEFAULT_IMAP_MAX_MESSAGES_PER_POLL, DEFAULT_IMAP_POLL_INTERVAL,
    DEFAULT_IMAP_PORT, DEFAULT_IMAP_REQUEST_TIMEOUT, EmailPoller, ImapConfig, ImapMailbox,
    MailboxSource, RawMessage,
};
pub use registry::ChannelRegistry;
pub use types::{
    ChannelAdapter, ChannelError, ChannelHealth, OutboundMessage, SendReceipt, SourceEvent,
};
pub use webhook::{
    DEFAULT_MAX_AGE_SECS, HEADER_NONCE, HEADER_SIGNATURE, HEADER_TIMESTAMP, WebhookAdapter,
    WebhookConfig,
};
