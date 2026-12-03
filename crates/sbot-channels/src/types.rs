//! Core channel types shared by every adapter.
//!
//! The types in this module are transport agnostic: adapters translate their
//! native wire format into [`SourceEvent`] for ingress and accept
//! [`OutboundMessage`] for egress.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sbot_domain::{Attachment, ChannelKind, WorkspaceId};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thiserror::Error;

fn default_metadata() -> Value {
    json!({})
}

/// A normalized inbound event, ready to become a domain `Trigger`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceEvent {
    /// Provider message id; used for idempotent deduplication.
    pub external_id: String,
    /// Provider thread/chat/conversation id.
    pub thread_external_id: String,
    /// Provider user id of the person who spoke, when known.
    pub actor: Option<String>,
    pub text: String,
    #[serde(default)]
    pub attachments: Vec<Attachment>,
    #[serde(default = "default_metadata")]
    pub metadata: Value,
    pub received_at: DateTime<Utc>,
}

impl SourceEvent {
    /// Build a minimal event with an empty metadata object.
    pub fn new(
        external_id: impl Into<String>,
        thread_external_id: impl Into<String>,
        text: impl Into<String>,
    ) -> Self {
        Self {
            external_id: external_id.into(),
            thread_external_id: thread_external_id.into(),
            actor: None,
            text: text.into(),
            attachments: Vec::new(),
            metadata: default_metadata(),
            received_at: Utc::now(),
        }
    }

    /// Reject empty identifiers and empty/oversized payloads.
    pub fn validate(&self) -> Result<(), ChannelError> {
        crate::helpers::validate_source_event(self)
    }
}

/// A message to deliver through a channel adapter.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutboundMessage {
    pub workspace_id: WorkspaceId,
    pub thread_external_id: String,
    pub text: String,
    #[serde(default = "default_metadata")]
    pub metadata: Value,
}

impl OutboundMessage {
    pub fn new(
        workspace_id: WorkspaceId,
        thread_external_id: impl Into<String>,
        text: impl Into<String>,
    ) -> Self {
        Self {
            workspace_id,
            thread_external_id: thread_external_id.into(),
            text: text.into(),
            metadata: default_metadata(),
        }
    }

    pub fn with_metadata(mut self, metadata: Value) -> Self {
        self.metadata = metadata;
        self
    }

    /// Reject empty thread ids and empty/oversized text before any I/O.
    pub fn validate(&self) -> Result<(), ChannelError> {
        crate::helpers::validate_thread_id("thread_external_id", &self.thread_external_id)?;
        crate::helpers::validate_text("text", &self.text)
    }
}

/// Result of a successful adapter send.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SendReceipt {
    /// Provider message id, when the provider returns one.
    pub external_id: Option<String>,
    pub delivered: bool,
    pub detail: String,
}

impl SendReceipt {
    pub fn delivered(external_id: Option<String>, detail: impl Into<String>) -> Self {
        Self {
            external_id,
            delivered: true,
            detail: detail.into(),
        }
    }
}

/// Lightweight adapter health snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelHealth {
    /// Whether the adapter is configured well enough to attempt delivery.
    pub ok: bool,
    pub detail: String,
}

impl ChannelHealth {
    pub fn healthy(detail: impl Into<String>) -> Self {
        Self {
            ok: true,
            detail: detail.into(),
        }
    }

    pub fn unhealthy(detail: impl Into<String>) -> Self {
        Self {
            ok: false,
            detail: detail.into(),
        }
    }
}

/// Errors produced by channel adapters and ingress verification.
#[derive(Debug, Error)]
pub enum ChannelError {
    #[error("validation failed: {0}")]
    Validation(String),
    #[error("unsupported operation: {0}")]
    Unsupported(String),
    #[error("authentication failed: {0}")]
    Authentication(String),
    #[error("signature verification failed: {0}")]
    Signature(String),
    #[error("stale request: {0}")]
    Stale(String),
    #[error("replayed request: {0}")]
    Replay(String),
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("parse error: {0}")]
    Parse(String),
    #[error("configuration error: {0}")]
    Config(String),
    #[error("transport error: {0}")]
    Transport(String),
    #[error("provider error (status {status}): {detail}")]
    Provider { status: u16, detail: String },
    #[error("ignored event: {0}")]
    Ignored(String),
}

/// Common interface implemented by every channel adapter.
#[async_trait]
pub trait ChannelAdapter: Send + Sync {
    fn kind(&self) -> ChannelKind;

    fn name(&self) -> &str;

    async fn send(&self, message: OutboundMessage) -> Result<SendReceipt, ChannelError>;

    /// Optional check. The default assumes the adapter is usable when
    /// constructed; network probes are intentionally adapter specific.
    async fn health(&self) -> ChannelHealth {
        ChannelHealth::healthy("ok")
    }
}
