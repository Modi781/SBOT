//! [`Tool`] adapter for one MCP tool. Results are untrusted model input and are
//! labelled as such in metadata.

use std::fmt;
use std::sync::Arc;

use sbot_domain::RiskLevel;
use serde_json::{Map, Value, json};

use crate::context::ToolContext;
use crate::error::ToolError;
use crate::tool::Tool;
use crate::types::{ToolOutput, ToolStart};

use super::client::McpClient;
use super::error::McpError;
use super::protocol;
use super::{McpCallResult, McpToolSpec};

/// Bridges an MCP tool into the local tool runtime.
pub struct McpToolAdapter {
    client: Arc<McpClient>,
    server: String,
    name: String,
    mcp_name: String,
    description: String,
    schema: Value,
    risk: RiskLevel,
}

impl McpToolAdapter {
    pub(crate) fn new(client: Arc<McpClient>, spec: McpToolSpec) -> Self {
        let server = client.server_name().to_owned();
        let name = protocol::tool_adapter_name(&server, &spec.name);
        let schema = if spec.input_schema.is_object() {
            spec.input_schema
        } else {
            protocol::default_input_schema()
        };
        Self {
            client,
            server,
            name,
            mcp_name: spec.name,
            description: spec.description,
            schema,
            risk: spec.risk,
        }
    }

    /// Original MCP tool name (before sanitization).
    pub fn mcp_name(&self) -> &str {
        &self.mcp_name
    }

    fn output(&self, call: McpCallResult) -> ToolOutput {
        let mut metadata = match call.metadata {
            Value::Object(metadata) => metadata,
            _ => Map::new(),
        };
        // A server can never clear the untrusted marking.
        metadata.insert("untrusted".to_owned(), json!(true));
        metadata.insert("source".to_owned(), json!(format!("mcp:{}", self.server)));
        metadata.insert("mcp_tool".to_owned(), json!(self.mcp_name));
        metadata.insert("is_error".to_owned(), json!(call.is_error));
        metadata
            .entry("content_types".to_owned())
            .or_insert_with(|| json!([]));

        ToolOutput {
            content: call.content,
            metadata: Value::Object(metadata),
            // MCP results carry no workspace-relative effect or compensator.
            // Only tools that explicitly declare read-only semantics could
            // safely claim anything here; even then we stay conservative.
            affected: None,
            preview: None,
            reversible: false,
            compensator: None,
            cost_micros: 0,
        }
    }

    fn tool_error(&self, error: McpError) -> ToolError {
        match error {
            McpError::Timeout { timeout_ms, .. } => ToolError::Timeout {
                tool: self.name.clone(),
                timeout_ms,
            },
            McpError::Rpc { code, message, .. } => {
                ToolError::Internal(format!("mcp json-rpc error {code}: {message}"))
            }
            other => ToolError::Internal(other.to_string()),
        }
    }
}

impl fmt::Debug for McpToolAdapter {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("McpToolAdapter")
            .field("name", &self.name)
            .field("mcp_name", &self.mcp_name)
            .field("server", &self.server)
            .field("risk", &self.risk)
            .finish_non_exhaustive()
    }
}

#[async_trait::async_trait]
impl Tool for McpToolAdapter {
    fn name(&self) -> &str {
        &self.name
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn schema(&self) -> Value {
        self.schema.clone()
    }

    fn risk(&self, _args: &Value) -> RiskLevel {
        self.risk
    }

    async fn start(&self, ctx: ToolContext, args: Value) -> Result<ToolStart, ToolError> {
        let call = self.client.call_tool(&self.mcp_name, args);
        tokio::pin!(call);
        let result = tokio::select! {
            biased;
            _ = ctx.cancel.cancelled() => {
                return Err(ToolError::Cancelled { tool: self.name.clone() });
            }
            result = &mut call => result,
        };
        match result {
            Ok(call) => Ok(ToolStart::Completed(self.output(call))),
            Err(error) => Err(self.tool_error(error)),
        }
    }
}
