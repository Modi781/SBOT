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
//! - Feishu v2 message normalization, text egress with threaded replies,
//!   approval-card primitives and long-connection ingress
//! - SMTP email egress with `In-Reply-To`/`References` threading, storable
//!   [`EmailDraft`]s and JSON inbound normalization
//! - IMAP polling ingress (`UNSEEN` search, RFC 822 parsing, sender/subject
//!   allow/deny rules, read-only mode, thread mapping)
//!
//! Deferred: IMAP IDLE and the generic rate limiter (owned by the ingress
//! server).

pub mod cli;
pub mod email;
pub mod feishu;
pub mod feishu_long;
pub mod helpers;
pub mod imap;
pub mod registry;
pub mod types;
pub mod webhook;

pub use cli::CliAdapter;
pub use email::{EmailAdapter, EmailConfig, EmailDraft, MAX_HEADER_VALUE_LEN, parse_email_event};
pub use feishu::{
    ApprovalCardRequest, CardAction, CardActionKind, DEFAULT_FEISHU_BASE_URL, FeishuAdapter,
    FeishuCardConfig, FeishuConfig, FeishuTextRequest, approval_card, build_chat_text_request,
    build_message_request, build_reply_text_request, card_action_response, parse_card_action,
};
pub use feishu_long::{
    DEFAULT_FEISHU_LONG_DEDUP_CAPACITY, DEFAULT_FEISHU_LONG_MAX_QUEUE, ENV_FEISHU_APP_ID,
    ENV_FEISHU_APP_SECRET, ENV_FEISHU_SELF_IDS, ENV_FEISHU_VERIFICATION_TOKEN,
    FeishuLongConnection, FeishuLongConnectionConfig, FeishuLongConnectionStats,
    FeishuPayloadFilter, HandleOutcome,
};
pub use helpers::{
    MAX_TEXT_CHARS, ReadPosition, is_self_message, read_position, validate_source_event,
    validate_text, validate_thread_id,
};
pub use imap::{
    DEFAULT_IMAP_MAILBOX, DEFAULT_IMAP_MAX_MESSAGES_PER_POLL, DEFAULT_IMAP_POLL_INTERVAL,
    DEFAULT_IMAP_PORT, DEFAULT_IMAP_REQUEST_TIMEOUT, EmailPoller, ImapConfig, ImapMailbox,
    InboundDecision, MailboxSource, RawMessage, RejectReason,
};
pub use registry::ChannelRegistry;
pub use types::{
    ChannelAdapter, ChannelError, ChannelHealth, OutboundMessage, SendReceipt, SourceEvent,
};
pub use webhook::{
    DEFAULT_MAX_AGE_SECS, HEADER_NONCE, HEADER_SIGNATURE, HEADER_TIMESTAMP, WebhookAdapter,
    WebhookConfig,
};
