//! Errors produced by tool lookup, validation and execution.

use thiserror::Error;

#[derive(Debug, Error)]
pub enum ToolError {
    #[error("unknown tool: {0}")]
    UnknownTool(String),

    #[error("invalid arguments for {tool}: {message}")]
    InvalidArguments { tool: String, message: String },

    #[error("path escapes workspace root: {path}")]
    PathOutsideWorkspace { path: String },

    #[error("not found: {0}")]
    NotFound(String),

    #[error("permission denied: {0}")]
    PermissionDenied(String),

    #[error("unsupported: {0}")]
    Unsupported(String),

    #[error("tool {tool} timed out after {timeout_ms} ms")]
    Timeout { tool: String, timeout_ms: u64 },

    #[error("tool {tool} was cancelled")]
    Cancelled { tool: String },

    #[error("http error: {0}")]
    Http(String),

    #[error("failed to spawn command: {0}")]
    Spawn(String),

    #[error("io error at {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },

    #[error("internal tool error: {0}")]
    Internal(String),
}

impl ToolError {
    /// Convenience constructor for argument validation failures.
    pub fn invalid(tool: impl Into<String>, message: impl Into<String>) -> Self {
        Self::InvalidArguments {
            tool: tool.into(),
            message: message.into(),
        }
    }

    /// Convenience constructor attaching the affected path to an IO failure.
    pub fn io(path: impl Into<String>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }

    /// Stable, coarse error code suitable for protocol/UI mapping.
    pub fn code(&self) -> u32 {
        match self {
            Self::InvalidArguments { .. } => 40001,
            Self::PathOutsideWorkspace { .. } => 40302,
            Self::PermissionDenied(_) => 40303,
            Self::Unsupported(_) => 50101,
            Self::UnknownTool(_) => 40402,
            Self::NotFound(_) => 40401,
            Self::Timeout { .. } => 40801,
            Self::Cancelled { .. } => 49901,
            Self::Http(_) => 50201,
            Self::Spawn(_) | Self::Io { .. } | Self::Internal(_) => 50001,
        }
    }
}
