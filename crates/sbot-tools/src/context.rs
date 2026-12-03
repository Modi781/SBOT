//! Execution context passed to every tool invocation.

use std::path::PathBuf;
use std::time::Duration;

use sbot_domain::{RunId, TaskId, WorkspaceId};
use tokio_util::sync::CancellationToken;

use crate::error::ToolError;
use crate::sandbox::SandboxPolicy;

/// Default wall-clock budget for a single tool invocation.
pub const DEFAULT_TOOL_TIMEOUT: Duration = Duration::from_secs(30);

/// Everything a tool may rely on during one invocation.
///
/// `workspace_root` is canonicalized by [`ToolContextBuilder::build`], so tools
/// can compare resolved paths against it directly.
#[derive(Debug, Clone)]
pub struct ToolContext {
    pub workspace_id: WorkspaceId,
    pub task_id: TaskId,
    pub run_id: RunId,
    pub workspace_root: PathBuf,
    pub cancel: CancellationToken,
    pub timeout: Duration,
    /// Allowed domains. Empty means "any public host"; non-empty restricts the
    /// request (and every redirect hop) to exact hosts or their subdomains.
    pub network_allowlist: Vec<String>,
    /// When true, loopback/RFC1918/link-local hosts become reachable.
    pub allow_private_network: bool,
    /// Process sandbox applied to child processes (currently `shell.exec`).
    /// Defaults to [`SandboxPolicy::default`]; set `enabled = false` to opt out.
    pub sandbox: SandboxPolicy,
}

impl ToolContext {
    /// Build a context rooted at `workspace_root` with defaults.
    pub fn new(workspace_root: impl Into<PathBuf>) -> Result<Self, ToolError> {
        Self::builder(workspace_root).build()
    }

    pub fn builder(workspace_root: impl Into<PathBuf>) -> ToolContextBuilder {
        ToolContextBuilder::new(workspace_root)
    }
}

impl Default for ToolContext {
    fn default() -> Self {
        Self::builder(std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
            .build()
            .unwrap_or_else(|_| Self {
                workspace_id: WorkspaceId::new(),
                task_id: TaskId::new(),
                run_id: RunId::new(),
                workspace_root: PathBuf::from("."),
                cancel: CancellationToken::new(),
                timeout: DEFAULT_TOOL_TIMEOUT,
                network_allowlist: Vec::new(),
                allow_private_network: false,
                sandbox: SandboxPolicy::default(),
            })
    }
}

/// Builder for [`ToolContext`]; canonicalizes the workspace root on `build`.
#[derive(Debug, Clone)]
pub struct ToolContextBuilder {
    workspace_id: WorkspaceId,
    task_id: TaskId,
    run_id: RunId,
    workspace_root: PathBuf,
    cancel: CancellationToken,
    timeout: Duration,
    network_allowlist: Vec<String>,
    allow_private_network: bool,
    sandbox: SandboxPolicy,
}

impl ToolContextBuilder {
    pub fn new(workspace_root: impl Into<PathBuf>) -> Self {
        Self {
            workspace_id: WorkspaceId::new(),
            task_id: TaskId::new(),
            run_id: RunId::new(),
            workspace_root: workspace_root.into(),
            cancel: CancellationToken::new(),
            timeout: DEFAULT_TOOL_TIMEOUT,
            network_allowlist: Vec::new(),
            allow_private_network: false,
            sandbox: SandboxPolicy::default(),
        }
    }

    pub fn workspace_id(mut self, workspace_id: WorkspaceId) -> Self {
        self.workspace_id = workspace_id;
        self
    }

    pub fn task_id(mut self, task_id: TaskId) -> Self {
        self.task_id = task_id;
        self
    }

    pub fn run_id(mut self, run_id: RunId) -> Self {
        self.run_id = run_id;
        self
    }

    pub fn cancel(mut self, token: CancellationToken) -> Self {
        self.cancel = token;
        self
    }

    /// Alias for [`Self::cancel`].
    pub fn cancellation_token(self, token: CancellationToken) -> Self {
        self.cancel(token)
    }

    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Replace the workspace root selected at construction time.
    pub fn workspace_root(mut self, workspace_root: impl Into<PathBuf>) -> Self {
        self.workspace_root = workspace_root.into();
        self
    }

    pub fn network_allowlist<I, S>(mut self, hosts: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.network_allowlist = hosts.into_iter().map(Into::into).collect();
        self
    }

    pub fn allow_private_network(mut self, allow: bool) -> Self {
        self.allow_private_network = allow;
        self
    }

    /// Replace the process sandbox policy for child processes.
    pub fn sandbox(mut self, sandbox: SandboxPolicy) -> Self {
        self.sandbox = sandbox;
        self
    }

    /// Enable or disable the process sandbox without replacing the policy.
    pub fn sandbox_enabled(mut self, enabled: bool) -> Self {
        self.sandbox.enabled = enabled;
        self
    }

    pub fn build(self) -> Result<ToolContext, ToolError> {
        let workspace_root = std::fs::canonicalize(&self.workspace_root)
            .map_err(|err| ToolError::io(self.workspace_root.display().to_string(), err))?;
        let metadata = std::fs::metadata(&workspace_root)
            .map_err(|err| ToolError::io(workspace_root.display().to_string(), err))?;
        if !metadata.is_dir() {
            return Err(ToolError::invalid(
                "ToolContext",
                format!(
                    "workspace root is not a directory: {}",
                    workspace_root.display()
                ),
            ));
        }
        Ok(ToolContext {
            workspace_id: self.workspace_id,
            task_id: self.task_id,
            run_id: self.run_id,
            workspace_root,
            cancel: self.cancel,
            timeout: self.timeout,
            network_allowlist: self.network_allowlist,
            allow_private_network: self.allow_private_network,
            sandbox: self.sandbox,
        })
    }
}

impl Default for ToolContextBuilder {
    fn default() -> Self {
        Self::new(".")
    }
}
