//! Tool registry: lookup, model-facing definitions and guarded execution.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

use sbot_domain::RiskLevel;

use crate::builtin::{
    BrowserClickTool, BrowserExtractTool, BrowserNavigateTool, BrowserScreenshotTool,
    CalendarDeleteTool, CalendarReadTool, CalendarUpcomingTool, CalendarWriteTool, DeviceTools,
    DocxReadTool, DocxWriteTool, FsListTool, FsReadManyTool, FsReadTool, FsRestoreTool,
    FsWriteTool, GitAddTool, GitCommitTool, GitDiffTool, GitLogTool, GitShowTool, GitStatusTool,
    HttpRequestTool, PdfReadTool, PdfWriteTool, PptxReadTool, PptxWriteTool, PtyExecTool,
    ReadObjectTool, ShellExecTool, TimerCancelTool, TimerCreateTool, TimerListTool, XlsxReadTool,
    XlsxWriteTool,
};
use crate::context::ToolContext;
use crate::error::ToolError;
use crate::remote::RemoteToolDispatcher;
use crate::tool::Tool;
use crate::types::{ToolOutput, ToolStart};

/// Name-keyed collection of tools. Iteration order is deterministic (sorted).
#[derive(Default)]
pub struct ToolRegistry {
    tools: BTreeMap<String, Arc<dyn Tool>>,
    /// When set, device-bound tasks dispatch here instead of running the
    /// local implementation.
    remote: Option<Arc<dyn RemoteToolDispatcher>>,
}

impl ToolRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registry containing the built-in tool set.
    pub fn builtin() -> Self {
        let mut registry = Self::new();
        registry
            .register(FsReadTool)
            .register(FsReadManyTool)
            .register(FsWriteTool)
            .register(FsListTool)
            .register(FsRestoreTool)
            .register(ReadObjectTool)
            .register(DocxReadTool)
            .register(DocxWriteTool)
            .register(XlsxReadTool)
            .register(XlsxWriteTool)
            .register(PptxReadTool)
            .register(PptxWriteTool)
            .register(PdfReadTool)
            .register(PdfWriteTool)
            .register(CalendarReadTool)
            .register(CalendarWriteTool)
            .register(CalendarDeleteTool)
            .register(CalendarUpcomingTool)
            .register(TimerCreateTool)
            .register(TimerListTool)
            .register(TimerCancelTool)
            .register(ShellExecTool)
            .register(HttpRequestTool)
            .register(GitStatusTool)
            .register(GitDiffTool)
            .register(GitLogTool)
            .register(GitShowTool)
            .register(GitAddTool)
            .register(GitCommitTool)
            .register(PtyExecTool)
            .register(BrowserNavigateTool::new())
            .register(BrowserExtractTool::new())
            .register(BrowserScreenshotTool::new())
            .register(BrowserClickTool::new());
        let device = DeviceTools::new();
        registry
            .register(device.clipboard_read())
            .register(device.clipboard_write())
            .register(device.screenshot_capture());
        registry
    }

    /// Register a tool, replacing any previous tool with the same name.
    pub fn register<T: Tool + 'static>(&mut self, tool: T) -> &mut Self {
        self.tools.insert(tool.name().to_owned(), Arc::new(tool));
        self
    }

    /// Register a type-erased tool. Accepts `Arc<dyn Tool>` (which itself
    /// implements [`Tool`]) as well.
    pub fn register_arc(&mut self, tool: Arc<dyn Tool>) -> &mut Self {
        self.tools.insert(tool.name().to_owned(), tool);
        self
    }

    pub fn get(&self, name: &str) -> Option<Arc<dyn Tool>> {
        self.tools.get(name).cloned()
    }

    /// Enable remote dispatch for device-bound tasks.
    pub fn set_remote(&mut self, remote: Arc<dyn RemoteToolDispatcher>) {
        self.remote = Some(remote);
    }

    /// The remote dispatcher, when this deployment has executors.
    pub fn remote(&self) -> Option<&Arc<dyn RemoteToolDispatcher>> {
        self.remote.as_ref()
    }

    pub fn contains(&self, name: &str) -> bool {
        self.tools.contains_key(name)
    }

    /// All tools in deterministic name order.
    pub fn list(&self) -> Vec<Arc<dyn Tool>> {
        self.tools.values().cloned().collect()
    }

    pub fn names(&self) -> Vec<&str> {
        self.tools.keys().map(String::as_str).collect()
    }

    /// Model-facing tool definitions in `sbot-model::ToolDefinition`-compatible
    /// JSON: `{"name","description","parameters"}`. Iteration order is sorted.
    pub fn definitions(&self) -> Vec<Value> {
        self.tools
            .values()
            .map(|tool| definition_json(tool.as_ref()))
            .collect()
    }

    /// Same definitions wrapped in the OpenAI `{"type":"function",...}` shape,
    /// for providers that accept raw tool objects.
    pub fn openai_definitions(&self) -> Vec<Value> {
        self.tools
            .values()
            .map(|tool| openai_definition_json(tool.as_ref()))
            .collect()
    }

    pub fn definition(&self, name: &str) -> Option<Value> {
        self.tools
            .get(name)
            .map(|tool| definition_json(tool.as_ref()))
    }

    /// Deterministic risk for a tool call. Unknown tools default to R2, per the
    /// MCP/extension rule that undeclared capabilities must not be treated as
    /// safe.
    pub fn risk(&self, name: &str, args: &Value) -> RiskLevel {
        self.get(name).map_or(RiskLevel::R2, |tool| tool.risk(args))
    }

    /// Implemented compensator for a mutating tool, if any. Unknown tools and
    /// tools without undo support return `None`.
    pub fn compensator(&self, name: &str) -> Option<&'static str> {
        match name {
            "fs.write" | "docx.write" | "xlsx.write" | "pptx.write" | "pdf.write"
            | "calendar.write" | "calendar.delete" | "browser.screenshot"
            | "screenshot.capture" => Some("fs.restore"),
            _ => None,
        }
    }

    /// Whether `name` is the compensation tool itself. Compensation calls are
    /// already covered by the receipt that produced them.
    pub fn is_compensator(&self, name: &str) -> bool {
        name == "fs.restore"
    }

    /// Mutating R1 tools without an implemented compensator. These are
    /// escalated to R2 so approval shows that no automatic undo exists.
    /// `browser.navigate` is deliberately absent: its effect is transient and
    /// not persisted.
    pub fn requires_compensation(&self, name: &str) -> bool {
        matches!(
            name,
            "clipboard.write" | "git.add" | "timer.create" | "timer.cancel"
        )
    }

    /// Execute `name` under `ctx`.
    ///
    /// The registry enforces the context timeout and races the invocation
    /// against the context cancellation token. Tools started asynchronously
    /// are surfaced as a `ToolOutput` whose metadata carries `status`,
    /// `handle` and `eta_ms`; callers track completion through events.
    pub async fn execute(
        &self,
        name: &str,
        ctx: ToolContext,
        args: Value,
    ) -> Result<ToolOutput, ToolError> {
        match self.start(name, ctx, args).await? {
            ToolStart::Completed(output) => Ok(output),
            ToolStart::Started { handle, eta_ms } => Ok(ToolOutput {
                content: String::new(),
                metadata: json!({
                    "status": "started",
                    "handle": handle.id(),
                    "eta_ms": eta_ms,
                }),
                affected: None,
                preview: None,
                reversible: false,
                compensator: None,
                cost_micros: 0,
            }),
        }
    }

    /// Start one invocation and preserve `Started` handles for the caller.
    ///
    /// This is the full-duplex entry point: the engine stores the handle and
    /// receives completion through the context's [`crate::context::ToolReporter`].
    pub async fn start(
        &self,
        name: &str,
        ctx: ToolContext,
        args: Value,
    ) -> Result<ToolStart, ToolError> {
        let tool = self
            .get(name)
            .ok_or_else(|| ToolError::UnknownTool(name.to_owned()))?;
        let tool_name = tool.name().to_owned();
        let cancel = ctx.cancel.clone();
        let timeout = ctx.timeout;
        let timeout_ms = duration_millis(timeout);

        let start = tool.start(ctx, args);
        tokio::pin!(start);

        tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                Err(ToolError::Cancelled { tool: tool_name })
            }
            result = tokio::time::timeout(timeout, &mut start) => {
                match result {
                    Ok(result) => result,
                    Err(_) => Err(ToolError::Timeout {
                        tool: tool_name,
                        timeout_ms,
                    }),
                }
            }
        }
    }

    /// Stop one asynchronous invocation by name and handle.
    pub async fn stop(
        &self,
        name: &str,
        handle: crate::types::ToolHandle,
    ) -> Result<(), ToolError> {
        let tool = self
            .get(name)
            .ok_or_else(|| ToolError::UnknownTool(name.to_owned()))?;
        tool.stop(handle).await
    }
}

fn definition_json(tool: &dyn Tool) -> Value {
    json!({
        "name": tool.name(),
        "description": tool.description(),
        "parameters": tool.schema(),
    })
}

fn openai_definition_json(tool: &dyn Tool) -> Value {
    json!({
        "type": "function",
        "function": definition_json(tool),
    })
}

pub(crate) fn duration_millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compensable_tools_map_to_fs_restore() {
        let registry = ToolRegistry::builtin();
        for name in [
            "fs.write",
            "docx.write",
            "xlsx.write",
            "pptx.write",
            "pdf.write",
            "calendar.write",
            "calendar.delete",
            "browser.screenshot",
            "screenshot.capture",
        ] {
            assert_eq!(registry.compensator(name), Some("fs.restore"), "{name}");
        }
    }

    #[test]
    fn read_only_and_unknown_tools_have_no_compensator() {
        let registry = ToolRegistry::builtin();
        for name in [
            "fs.read",
            "fs.list",
            "fs.restore",
            "browser.navigate",
            "shell.exec",
            "timer.create",
            "does.not.exist",
        ] {
            assert_eq!(registry.compensator(name), None, "{name}");
        }
        assert!(registry.is_compensator("fs.restore"));
        assert!(!registry.is_compensator("fs.write"));
    }

    #[test]
    fn mutating_tools_without_compensation_require_compensation() {
        let registry = ToolRegistry::builtin();
        for name in ["clipboard.write", "git.add", "timer.create", "timer.cancel"] {
            assert!(registry.requires_compensation(name), "{name}");
            assert_eq!(registry.compensator(name), None, "{name}");
        }
        for name in [
            "fs.write",
            "browser.navigate",
            "fs.read",
            "fs.restore",
            "does.not.exist",
        ] {
            assert!(!registry.requires_compensation(name), "{name}");
        }
    }
}
