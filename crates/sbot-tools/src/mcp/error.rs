//! Errors surfaced by the MCP client.
//!
//! Error messages never embed transport configuration values (environment
//! variables, HTTP header values, credentials). Server-supplied error text is
//! preserved because the model must be able to react to it, but callers should
//! treat it as untrusted.

use serde_json::Value;
use thiserror::Error;

#[derive(Debug, Clone, Error)]
pub enum McpError {
    #[error("mcp server {server}: protocol error: {message}")]
    Protocol { server: String, message: String },

    #[error("mcp server {server}: transport error: {message}")]
    Transport { server: String, message: String },

    #[error("mcp server {server}: {operation} timed out after {timeout_ms} ms")]
    Timeout {
        server: String,
        operation: String,
        timeout_ms: u64,
    },

    #[error("mcp server {server}: JSON-RPC error {code}: {message}")]
    Rpc {
        server: String,
        code: i64,
        message: String,
        data: Option<Value>,
    },

    #[error("mcp server {server}: unsupported: {message}")]
    Unsupported { server: String, message: String },

    #[error("mcp server {server}: client is shut down")]
    Closed { server: String },

    #[error("mcp server {server}: restart limit reached ({max})")]
    RestartLimit { server: String, max: usize },
}

impl McpError {
    pub(crate) fn protocol(server: impl Into<String>, message: impl Into<String>) -> McpError {
        McpError::Protocol {
            server: server.into(),
            message: message.into(),
        }
    }

    /// Whether retrying after a restart could plausibly succeed.
    ///
    /// JSON-RPC errors, protocol violations and timeouts are deliberately not
    /// considered transport failures: the request may have been executed, and
    /// automatically repeating a mutating call is unsafe.
    pub(crate) fn is_transport_failure(&self) -> bool {
        matches!(self, McpError::Transport { .. })
    }
}
