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
}
