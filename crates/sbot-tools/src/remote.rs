//! Remote tool dispatch boundary.
//!
//! The engine resolves a tool call through [`ToolRegistry`]; when a task is
//! bound to a device, [`ToolRegistry::remote`] is consulted instead of running
//! the local implementation. The executor transport lives outside this crate;
//! it only has to implement [`RemoteToolDispatcher`].

use std::time::Duration;

use async_trait::async_trait;
use sbot_domain::{DeviceId, RunId, TaskId, WorkspaceId};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::context::ToolReporter;
use crate::error::ToolError;
use crate::types::ToolStart;

/// One tool invocation routed to a remote executor.
#[derive(Debug)]
pub struct RemoteInvoke {
    pub device_id: DeviceId,
    pub workspace_id: WorkspaceId,
    pub task_id: TaskId,
    pub run_id: RunId,
    /// Tool-call id from the model turn; unique within the run.
    pub call_id: String,
    pub tool: String,
    pub arguments: Value,
    pub timeout: Duration,
    pub cancel: CancellationToken,
    /// Completion slot the dispatcher fills when the executor reports back.
    pub reporter: ToolReporter,
}

/// Outcome of staging Core-side files into an executor workspace.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemoteMaterialization {
    pub written: usize,
    pub skipped: usize,
    /// Paths the executor refused because a different local file exists.
    pub rejected: Vec<String>,
}

/// A connected executor pool.
#[async_trait]
pub trait RemoteToolDispatcher: Send + Sync {
    fn is_online(&self, device_id: DeviceId) -> bool;

    /// Whether the connected executor advertises this tool.
    fn supports(&self, device_id: DeviceId, tool: &str) -> bool;

    async fn invoke(&self, request: RemoteInvoke) -> Result<ToolStart, ToolError>;

    /// Ask the executor to cancel a handle. Local accounting stays with the
    /// engine.
    async fn stop(&self, device_id: DeviceId, handle_id: &str, reason: &str);

    /// Stage context files into the executor workspace before a task starts.
    ///
    /// Transports that cannot carry files report `Unsupported`; the engine
    /// treats materialization as best-effort because the context block is
    /// already part of the prompt.
    async fn materialize(
        &self,
        device_id: DeviceId,
        workspace_id: WorkspaceId,
        task_id: TaskId,
        files: Vec<(String, String)>,
    ) -> Result<RemoteMaterialization, ToolError> {
        let _ = (device_id, workspace_id, task_id, files);
        Err(ToolError::Unsupported(
            "workspace materialization is not supported by this dispatcher".to_owned(),
        ))
    }
}
