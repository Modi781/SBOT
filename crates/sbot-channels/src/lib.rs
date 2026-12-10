//! Channel adapters for SBOT delivery.
//!
//! v1 only ships the CLI adapter. External channels (email, Feishu, webhook)
//! are not part of the v1 product and their adapters have been removed; the
//! generic [`ChannelAdapter`] and [`ChannelRegistry`] interfaces stay so a
//! future channel can be added without changing the outbox.

pub mod cli;
pub mod helpers;
pub mod registry;
pub mod types;

pub use cli::CliAdapter;
pub use helpers::{
    MAX_TEXT_CHARS, ReadPosition, is_self_message, read_position, validate_source_event,
    validate_text, validate_thread_id,
};
pub use registry::ChannelRegistry;
pub use types::{
    ChannelAdapter, ChannelError, ChannelHealth, OutboundMessage, SendReceipt, SourceEvent,
};
