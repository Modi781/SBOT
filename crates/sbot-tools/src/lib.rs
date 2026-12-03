//! Tool runtime: async tool trait, registry, workspace path sandbox and the
//! built-in tool set (`fs.read/write/list/restore`, `shell.exec`, `http.request`).
//!
//! Risk classification is intentionally deterministic and colocated with each
//! tool's [`Tool::risk`] implementation. The policy layer consumes the returned
//! [`sbot_domain::RiskLevel`] and decides whether approval is required.
//!
//! ```text
//! registry ──execute──> Tool::start(ctx, args) ──> ToolStart::Completed | Started
//!     │                        │
//!     └── timeout/cancel ──────┘
//! ```

pub mod builtin;
pub mod context;
pub mod error;
pub mod mcp;
pub mod path;
pub mod registry;
pub mod tool;
pub mod types;

pub use builtin::{
    FsListTool, FsReadTool, FsRestoreTool, FsWriteTool, HttpRequestTool, ShellExecTool,
    classify_shell_command,
};
pub use context::{DEFAULT_TOOL_TIMEOUT, ToolContext, ToolContextBuilder};
pub use error::ToolError;
pub use mcp::{
    McpCallResult, McpClient, McpError, McpServerConfig, McpServerInfo, McpToolAdapter,
    McpToolSpec, McpTransport, McpTransportConfig, McpTransportFactory, PROTOCOL_VERSION,
};
pub use path::{WorkspacePath, resolve_workspace_path};
pub use registry::ToolRegistry;
pub use tool::Tool;
pub use types::{ToolHandle, ToolOutput, ToolStart};
