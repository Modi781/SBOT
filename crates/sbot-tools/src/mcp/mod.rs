//! Model Context Protocol (MCP) client.
//!
//! Speaks JSON-RPC 2.0 MCP messages over newline-delimited stdio (child
//! process) or HTTP (JSON or SSE responses). Connecting performs the MCP
//! handshake (`initialize` + `notifications/initialized`), pages through
//! `tools/list`, and caches [`McpToolSpec`]s. [`McpClient::tools`] exposes
//! registry adapters named `mcp.<server>.<tool>`.
//!
//! Safety rules implemented here:
//! - tools without risk annotations are R2; `readOnlyHint` is R0 and
//!   `destructiveHint` is R3;
//! - every tool result is labelled `untrusted: true` with `source: mcp:<name>`;
//! - environment values and HTTP header values never appear in logs or errors;
//! - child processes are spawned with argv (never a shell) and killed on
//!   shutdown/drop; request, initialize and call timeouts are bounded.
//!
//! ```text
//! McpClient::connect ── initialize / initialized / tools/list ──> cache
//!         │                                                      │
//!         ├── call_tool ── tools/call ── content blocks ──────────┤
//!         ├── restart ─── reconnect + re-handshake + refresh ────┤
//!         └── tools()/register_with ── McpToolAdapter ───────────┘
//! ```

use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

use sbot_domain::RiskLevel;
use serde_json::Value;

mod adapter;
mod client;
mod error;
mod protocol;
pub mod transport;

pub use adapter::McpToolAdapter;
pub use client::McpClient;
pub use error::McpError;
pub use protocol::{
    PROTOCOL_VERSION, risk_from_annotations, sanitize_tool_component, tool_adapter_name,
};
pub use transport::{HttpTransport, McpTransport, McpTransportFactory, StdioTransport};

/// Default timeout for `initialize` and `tools/list`.
pub const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

/// Default timeout for `tools/call` (tool work can be slow).
pub const DEFAULT_CALL_TIMEOUT: Duration = Duration::from_secs(120);

/// Default cap on reconnect attempts (each `restart` counts).
pub const DEFAULT_MAX_RESTARTS: usize = 3;

/// One MCP server's transport, timeouts and restart policy.
#[derive(Clone)]
pub struct McpServerConfig {
    pub name: String,
    pub transport: McpTransportConfig,
    pub request_timeout: Duration,
    pub call_timeout: Duration,
    pub restart_on_failure: bool,
    pub max_restarts: usize,
}

impl McpServerConfig {
    /// Configuration for a stdio server (argv only, no shell).
    pub fn stdio(name: impl Into<String>, command: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            transport: McpTransportConfig::stdio(command),
            request_timeout: DEFAULT_REQUEST_TIMEOUT,
            call_timeout: DEFAULT_CALL_TIMEOUT,
            restart_on_failure: true,
            max_restarts: DEFAULT_MAX_RESTARTS,
        }
    }

    /// Configuration for an HTTP MCP endpoint.
    pub fn http(name: impl Into<String>, url: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            transport: McpTransportConfig::http(url),
            request_timeout: DEFAULT_REQUEST_TIMEOUT,
            call_timeout: DEFAULT_CALL_TIMEOUT,
            restart_on_failure: true,
            max_restarts: DEFAULT_MAX_RESTARTS,
        }
    }

    pub fn with_request_timeout(mut self, timeout: Duration) -> Self {
        self.request_timeout = timeout;
        self
    }

    pub fn with_call_timeout(mut self, timeout: Duration) -> Self {
        self.call_timeout = timeout;
        self
    }

    pub fn with_restart_on_failure(mut self, enabled: bool) -> Self {
        self.restart_on_failure = enabled;
        self
    }

    pub fn with_max_restarts(mut self, max_restarts: usize) -> Self {
        self.max_restarts = max_restarts;
        self
    }
}

impl fmt::Debug for McpServerConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("McpServerConfig")
            .field("name", &self.name)
            .field("transport", &self.transport)
            .field("request_timeout", &self.request_timeout)
            .field("call_timeout", &self.call_timeout)
            .field("restart_on_failure", &self.restart_on_failure)
            .field("max_restarts", &self.max_restarts)
            .finish()
    }
}

/// Transport selection. `Debug` redacts env values and header values.
#[derive(Clone)]
pub enum McpTransportConfig {
    Stdio {
        command: String,
        args: Vec<String>,
        /// Values are passed to the child process and never logged.
        env: BTreeMap<String, String>,
        cwd: Option<PathBuf>,
    },
    Http {
        url: String,
        /// E.g. `Authorization: Bearer …`. Values are never logged.
        headers: BTreeMap<String, String>,
    },
}

impl McpTransportConfig {
    pub fn stdio(command: impl Into<String>) -> Self {
        Self::Stdio {
            command: command.into(),
            args: Vec::new(),
            env: BTreeMap::new(),
            cwd: None,
        }
    }

    pub fn http(url: impl Into<String>) -> Self {
        Self::Http {
            url: url.into(),
            headers: BTreeMap::new(),
        }
    }
}

impl fmt::Debug for McpTransportConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stdio {
                command,
                args,
                env,
                cwd,
            } => {
                let env_keys: Vec<&str> = env.keys().map(String::as_str).collect();
                formatter
                    .debug_struct("Stdio")
                    .field("command", command)
                    .field("args", args)
                    .field("env_keys", &env_keys)
                    .field("cwd", cwd)
                    .finish()
            }
            Self::Http { url, headers } => {
                let header_names: Vec<&str> = headers.keys().map(String::as_str).collect();
                formatter
                    .debug_struct("Http")
                    .field("url", url)
                    .field("header_names", &header_names)
                    .finish()
            }
        }
    }
}

/// Metadata from the MCP `initialize` response.
#[derive(Debug, Clone, PartialEq)]
pub struct McpServerInfo {
    pub name: String,
    pub version: String,
    pub protocol_version: String,
    pub capabilities: Value,
    pub instructions: Option<String>,
}

impl Default for McpServerInfo {
    fn default() -> Self {
        Self {
            name: String::new(),
            version: "unknown".to_owned(),
            protocol_version: PROTOCOL_VERSION.to_owned(),
            capabilities: Value::Object(Default::default()),
            instructions: None,
        }
    }
}

/// One tool advertised by `tools/list`.
#[derive(Debug, Clone, PartialEq)]
pub struct McpToolSpec {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
    pub annotations: Value,
    /// Risk derived deterministically from `annotations` (R0/R2/R3).
    pub risk: RiskLevel,
}

/// Normalized `tools/call` result.
#[derive(Debug, Clone, PartialEq)]
pub struct McpCallResult {
    /// Concatenated text blocks (plus textual resource bodies).
    pub content: String,
    pub is_error: bool,
    /// Content type inventory, image/resource summaries and URIs.
    pub metadata: Value,
    /// Complete MCP result object, for consumers that need the raw payload.
    pub raw: Value,
}

#[cfg(test)]
mod tests;
