//! The async tool contract.

use std::sync::Arc;

use sbot_domain::RiskLevel;
use serde_json::Value;

use crate::context::ToolContext;
use crate::error::ToolError;
use crate::types::{ToolHandle, ToolStart};

/// A capability the agent can invoke.
///
/// Implementations must be stateless with respect to the invocation or hold
/// their own interior synchronization; `start` receives the full context.
#[async_trait::async_trait]
pub trait Tool: Send + Sync {
    fn name(&self) -> &str;

    fn description(&self) -> &str;

    /// JSON Schema object describing accepted arguments.
    fn schema(&self) -> Value;

    /// Deterministic risk classification for these concrete arguments.
    fn risk(&self, args: &Value) -> RiskLevel;

    async fn start(&self, ctx: ToolContext, args: Value) -> Result<ToolStart, ToolError>;

    /// Request cooperative stop. The default implementation only cancels the
    /// handle token; long-running tools may override to perform cleanup.
    async fn stop(&self, handle: ToolHandle) -> Result<(), ToolError> {
        handle.cancel.cancel();
        Ok(())
    }
}

/// Let smart pointers be used where a `Tool` is expected (e.g. registration):
/// both `Arc<dyn Tool>` and `Arc<ConcreteTool>` implement [`Tool`].
#[async_trait::async_trait]
impl<T: Tool + ?Sized> Tool for Arc<T> {
    fn name(&self) -> &str {
        self.as_ref().name()
    }

    fn description(&self) -> &str {
        self.as_ref().description()
    }

    fn schema(&self) -> Value {
        self.as_ref().schema()
    }

    fn risk(&self, args: &Value) -> RiskLevel {
        self.as_ref().risk(args)
    }

    async fn start(&self, ctx: ToolContext, args: Value) -> Result<ToolStart, ToolError> {
        self.as_ref().start(ctx, args).await
    }

    async fn stop(&self, handle: ToolHandle) -> Result<(), ToolError> {
        self.as_ref().stop(handle).await
    }
}

#[async_trait::async_trait]
impl<T: Tool + ?Sized> Tool for Box<T> {
    fn name(&self) -> &str {
        self.as_ref().name()
    }

    fn description(&self) -> &str {
        self.as_ref().description()
    }

    fn schema(&self) -> Value {
        self.as_ref().schema()
    }

    fn risk(&self, args: &Value) -> RiskLevel {
        self.as_ref().risk(args)
    }

    async fn start(&self, ctx: ToolContext, args: Value) -> Result<ToolStart, ToolError> {
        self.as_ref().start(ctx, args).await
    }

    async fn stop(&self, handle: ToolHandle) -> Result<(), ToolError> {
        self.as_ref().stop(handle).await
    }
}
