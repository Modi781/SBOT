//! Local CLI channel adapter.
//!
//! The CLI adapter is intentionally simple: it never touches the network and
//! only needs a synchronous mutex. It is useful for local tests and for the
//! `sbot` CLI to render outbound messages.

use std::sync::{Mutex, MutexGuard};

use async_trait::async_trait;
use sbot_domain::ChannelKind;

use crate::types::{ChannelAdapter, ChannelError, ChannelHealth, OutboundMessage, SendReceipt};

/// Captures outbound messages in memory and optionally echoes them to stdout.
#[derive(Debug)]
pub struct CliAdapter {
    name: String,
    echo: bool,
    outbox: Mutex<Vec<OutboundMessage>>,
}

impl Default for CliAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl CliAdapter {
    pub fn new() -> Self {
        Self {
            name: "cli".to_owned(),
            echo: true,
            outbox: Mutex::new(Vec::new()),
        }
    }

    /// CLI adapter that captures messages without printing.
    pub fn silent() -> Self {
        Self {
            echo: false,
            ..Self::new()
        }
    }

    pub fn with_name(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ..Self::new()
        }
    }

    pub fn with_name_silent(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            echo: false,
            outbox: Mutex::new(Vec::new()),
        }
    }

    /// Enable or disable stdout echo.
    pub fn set_echo(&mut self, echo: bool) {
        self.echo = echo;
    }

    /// All messages captured so far, in send order.
    pub fn outbox(&self) -> Vec<OutboundMessage> {
        self.lock().clone()
    }

    pub fn last(&self) -> Option<OutboundMessage> {
        self.lock().last().cloned()
    }

    pub fn clear_outbox(&self) {
        self.lock().clear();
    }

    fn lock(&self) -> MutexGuard<'_, Vec<OutboundMessage>> {
        self.outbox
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[async_trait]
impl ChannelAdapter for CliAdapter {
    fn kind(&self) -> ChannelKind {
        ChannelKind::Cli
    }

    fn name(&self) -> &str {
        &self.name
    }

    async fn send(&self, message: OutboundMessage) -> Result<SendReceipt, ChannelError> {
        message.validate()?;
        let count = {
            let mut outbox = self.lock();
            outbox.push(message.clone());
            outbox.len()
        };
        if self.echo {
            println!(
                "[{} -> {}] {}",
                self.name, message.thread_external_id, message.text
            );
        }
        Ok(SendReceipt::delivered(
            None,
            format!("captured in CLI outbox ({count} message(s))"),
        ))
    }

    async fn health(&self) -> ChannelHealth {
        ChannelHealth::healthy("local in-memory adapter")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sbot_domain::WorkspaceId;

    #[tokio::test]
    async fn captures_messages_in_order_and_clears() {
        let adapter = CliAdapter::silent();
        let workspace_id = WorkspaceId::new();
        let first = OutboundMessage::new(workspace_id, "thread-1", "hello");
        let second = OutboundMessage::new(workspace_id, "thread-2", "world")
            .with_metadata(serde_json::json!({"source": "test"}));

        let receipt = adapter.send(first.clone()).await.unwrap();
        assert!(receipt.delivered);
        assert_eq!(receipt.external_id, None);
        adapter.send(second.clone()).await.unwrap();

        assert_eq!(adapter.outbox(), vec![first, second.clone()]);
        assert_eq!(adapter.last(), Some(second));
        adapter.clear_outbox();
        assert!(adapter.outbox().is_empty());
    }

    #[tokio::test]
    async fn exposes_kind_name_and_health() {
        let adapter = CliAdapter::with_name("local-cli");
        assert_eq!(adapter.kind(), ChannelKind::Cli);
        assert_eq!(adapter.name(), "local-cli");
        assert!(adapter.health().await.ok);
    }

    #[tokio::test]
    async fn rejects_blank_and_oversized_messages_without_capture() {
        let adapter = CliAdapter::silent();
        let workspace_id = WorkspaceId::new();
        let blank = OutboundMessage::new(workspace_id, "thread", "   ");
        assert!(matches!(
            adapter.send(blank).await,
            Err(ChannelError::Validation(_))
        ));
        let oversized = OutboundMessage::new(
            workspace_id,
            "thread",
            "x".repeat(crate::helpers::MAX_TEXT_CHARS + 1),
        );
        assert!(matches!(
            adapter.send(oversized).await,
            Err(ChannelError::Validation(_))
        ));
        assert!(adapter.outbox().is_empty());
    }
}
