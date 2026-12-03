//! Value types returned by tools and the registry.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

/// Opaque identifier for an asynchronous tool invocation plus its own
/// cancellation token. `stop(handle)` cancels this token.
#[derive(Debug, Clone)]
pub struct ToolHandle {
    pub id: Arc<str>,
    pub cancel: CancellationToken,
}

impl ToolHandle {
    pub fn new(id: impl Into<Arc<str>>, cancel: CancellationToken) -> Self {
        Self {
            id: id.into(),
            cancel,
        }
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn cancel(&self) {
        self.cancel.cancel();
    }
}

/// Normalized result of a tool invocation.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ToolOutput {
    /// Primary model-facing content. Text, JSON, or base64 for binary bodies.
    pub content: String,
    /// Structured side channel: sizes, hashes, status codes, truncation flags…
    pub metadata: Value,
    /// Workspace-relative path or resource changed by the tool, if any.
    pub affected: Option<String>,
    /// Human-readable diff/preview captured before or during execution.
    pub preview: Option<String>,
    /// Whether the effect can be undone through `compensator`.
    pub reversible: bool,
    /// Name of the tool that can undo this action (e.g. `fs.restore`).
    pub compensator: Option<String>,
    /// Cost attributed by the tool itself, in micros of account currency.
    pub cost_micros: u64,
}

impl Default for ToolOutput {
    fn default() -> Self {
        Self::new("")
    }
}

impl ToolOutput {
    pub fn new(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            metadata: Value::Object(Default::default()),
            affected: None,
            preview: None,
            reversible: false,
            compensator: None,
            cost_micros: 0,
        }
    }

    pub fn with_metadata(mut self, metadata: Value) -> Self {
        self.metadata = metadata;
        self
    }
}

/// Result of `Tool::start`.
#[derive(Debug, Clone)]
pub enum ToolStart {
    /// The tool finished inside `start`; the output is final.
    Completed(ToolOutput),
    /// The tool accepted the work and will report progress/completion as
    /// events keyed by `handle`. `eta_ms` is a best-effort estimate.
    Started { handle: ToolHandle, eta_ms: u64 },
}
