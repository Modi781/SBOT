//! Connected MCP server: handshake, tool discovery/calls, restart and the
//! [`Tool`] adapters used by the registry.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock, RwLock, Weak};
use std::time::Duration;

use serde_json::Value;

use crate::registry::{ToolRegistry, duration_millis};
use crate::tool::Tool;

use super::adapter::McpToolAdapter;
use super::error::McpError;
use super::protocol;
use super::transport::{HttpTransport, McpTransport, McpTransportFactory, StdioTransport};
use super::{McpCallResult, McpServerConfig, McpServerInfo, McpToolSpec, McpTransportConfig};

const MAX_TOOL_PAGES: usize = 100;

/// A connected MCP server.
///
/// Holds the current transport and a cache of discovered tool specifications.
/// `restart` re-spawns/reconnects, re-handshakes and refreshes the cache.
pub struct McpClient {
    config: McpServerConfig,
    factory: Arc<dyn McpTransportFactory>,
    transport: tokio::sync::RwLock<Option<Arc<dyn McpTransport>>>,
    generation: AtomicU64,
    tools: RwLock<Vec<McpToolSpec>>,
    restart_lock: tokio::sync::Mutex<()>,
    ids: AtomicU64,
    restarts: AtomicUsize,
    closed: AtomicBool,
    server_info: OnceLock<McpServerInfo>,
    self_ref: OnceLock<Weak<McpClient>>,
}

impl std::fmt::Debug for McpClient {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("McpClient")
            .field("server", &self.config.name)
            .field("generation", &self.generation.load(Ordering::Relaxed))
            .field("closed", &self.closed.load(Ordering::Relaxed))
            .finish_non_exhaustive()
    }
}

impl McpClient {
    /// Connect using the transport described by `config`.
    pub async fn connect(config: McpServerConfig) -> Result<Arc<Self>, McpError> {
        let factory: Arc<dyn McpTransportFactory> = Arc::new(ConfiguredFactory {
            config: config.clone(),
        });
        Self::connect_with_factory(config, factory).await
    }

    /// Connect through a caller-supplied transport factory. Primarily useful
    /// for tests and custom transports; the factory is also used by `restart`.
    pub async fn connect_with_factory(
        config: McpServerConfig,
        factory: Arc<dyn McpTransportFactory>,
    ) -> Result<Arc<Self>, McpError> {
        if config.name.trim().is_empty() {
            return Err(McpError::protocol(
                "<unnamed>",
                "MCP server name must not be empty",
            ));
        }

        let ids = AtomicU64::new(1);
        let transport = factory.create().await?;
        tracing::debug!(
            target: "sbot_tools::mcp",
            server = %config.name,
            transport = %transport.describe(),
            "connecting MCP server"
        );
        let (server_info, tools) = match handshake(&config, transport.as_ref(), &ids).await {
            Ok(result) => result,
            Err(error) => {
                let _ = transport.close().await;
                return Err(error);
            }
        };

        let client = Arc::new(Self {
            config,
            factory,
            transport: tokio::sync::RwLock::new(Some(transport)),
            generation: AtomicU64::new(0),
            tools: RwLock::new(tools),
            restart_lock: tokio::sync::Mutex::new(()),
            ids,
            restarts: AtomicUsize::new(0),
            closed: AtomicBool::new(false),
            server_info: OnceLock::new(),
            self_ref: OnceLock::new(),
        });
        let _ = client.server_info.set(server_info);
        let _ = client.self_ref.set(Arc::downgrade(&client));
        tracing::debug!(
            target: "sbot_tools::mcp",
            server = %client.config.name,
            tools = client.tool_count(),
            "MCP server ready"
        );
        Ok(client)
    }

    /// Raw configuration name used for `mcp.<server>.<tool>` and metadata.
    pub fn server_name(&self) -> &str {
        &self.config.name
    }

    /// Handshake metadata. Reflects the first successful handshake; a restart
    /// that reports different metadata only emits a warning (the reference
    /// returned here must remain valid without locking).
    pub fn server_info(&self) -> &McpServerInfo {
        self.server_info.get_or_init(|| McpServerInfo {
            name: self.config.name.clone(),
            ..McpServerInfo::default()
        })
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    /// Re-fetch `tools/list` (all pages), update the cache and return the specs.
    pub async fn list_tools(&self) -> Result<Vec<McpToolSpec>, McpError> {
        let (transport, generation) = self.snapshot().await?;
        let tools = fetch_tools(&self.config, transport.as_ref(), &self.ids).await?;
        if self.generation.load(Ordering::Acquire) == generation {
            *self
                .tools
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = tools.clone();
        }
        Ok(tools)
    }

    /// Call one MCP tool. If the transport fails and `restart_on_failure` is
    /// enabled, the server is restarted once and the call is retried once.
    /// JSON-RPC errors and timeouts are never retried.
    pub async fn call_tool(&self, name: &str, arguments: Value) -> Result<McpCallResult, McpError> {
        if name.trim().is_empty() {
            return Err(McpError::protocol(
                &self.config.name,
                "tool name must not be empty",
            ));
        }
        let arguments = if arguments.is_null() {
            Value::Object(Default::default())
        } else {
            arguments
        };
        let (transport, generation) = self.snapshot().await?;
        match self.invoke(transport.as_ref(), name, &arguments).await {
            Ok(result) => Ok(result),
            Err(error) if self.config.restart_on_failure && error.is_transport_failure() => {
                tracing::warn!(
                    target: "sbot_tools::mcp",
                    server = %self.config.name,
                    tool = name,
                    error = %error,
                    "MCP tool call failed at the transport layer; restarting once"
                );
                let _restart_guard = self.restart_lock.lock().await;
                self.ensure_open()?;
                if self.generation.load(Ordering::Acquire) == generation {
                    self.restart_locked().await?;
                }
                let transport = self.current_transport().await?;
                self.invoke(transport.as_ref(), name, &arguments).await
            }
            Err(error) => Err(error),
        }
    }

    /// Force a reconnect + re-handshake + tool refresh. Counts against
    /// `max_restarts`.
    pub async fn restart(&self) -> Result<(), McpError> {
        self.ensure_open()?;
        let _restart_guard = self.restart_lock.lock().await;
        self.restart_locked().await
    }

    pub async fn shutdown(&self) -> Result<(), McpError> {
        self.closed.store(true, Ordering::Release);
        let transport = self.transport.write().await.take();
        self.tools
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
        if let Some(transport) = transport {
            transport.close().await?;
        }
        Ok(())
    }

    /// Registry adapters named `mcp.<server>.<tool>` for the cached tool list.
    pub fn tools(&self) -> Vec<Arc<dyn Tool>> {
        let Some(client) = self.self_ref.get().and_then(Weak::upgrade) else {
            return Vec::new();
        };
        self.cached_tools()
            .into_iter()
            .map(|spec| Arc::new(McpToolAdapter::new(Arc::clone(&client), spec)) as Arc<dyn Tool>)
            .collect()
    }

    /// Convenience for `registry.register_arc` over [`Self::tools`].
    pub fn register_with(&self, registry: &mut ToolRegistry) {
        for tool in self.tools() {
            registry.register_arc(tool);
        }
    }

    fn tool_count(&self) -> usize {
        self.tools
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len()
    }

    fn cached_tools(&self) -> Vec<McpToolSpec> {
        self.tools
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn ensure_open(&self) -> Result<(), McpError> {
        if self.closed.load(Ordering::Acquire) {
            return Err(McpError::Closed {
                server: self.config.name.clone(),
            });
        }
        Ok(())
    }

    async fn current_transport(&self) -> Result<Arc<dyn McpTransport>, McpError> {
        self.transport
            .read()
            .await
            .clone()
            .ok_or_else(|| McpError::Closed {
                server: self.config.name.clone(),
            })
    }

    async fn snapshot(&self) -> Result<(Arc<dyn McpTransport>, u64), McpError> {
        self.ensure_open()?;
        let guard = self.transport.read().await;
        let generation = self.generation.load(Ordering::Acquire);
        let transport = guard.clone().ok_or_else(|| McpError::Closed {
            server: self.config.name.clone(),
        })?;
        Ok((transport, generation))
    }

    async fn invoke(
        &self,
        transport: &dyn McpTransport,
        name: &str,
        arguments: &Value,
    ) -> Result<McpCallResult, McpError> {
        let id = self.ids.fetch_add(1, Ordering::Relaxed);
        let request = protocol::tools_call_request(id, name, arguments);
        let response = rpc_request(
            &self.config.name,
            transport,
            request,
            self.config.call_timeout,
            "tools/call",
        )
        .await?;
        let result = protocol::rpc_result(&self.config.name, &response)?;
        protocol::parse_call_result(&self.config.name, result)
    }

    async fn restart_locked(&self) -> Result<(), McpError> {
        self.ensure_open()?;
        let used = self.restarts.load(Ordering::Acquire);
        if used >= self.config.max_restarts {
            return Err(McpError::RestartLimit {
                server: self.config.name.clone(),
                max: self.config.max_restarts,
            });
        }

        let transport = self.factory.create().await?;
        let (info, tools) = match handshake(&self.config, transport.as_ref(), &self.ids).await {
            Ok(result) => result,
            Err(error) => {
                let _ = transport.close().await;
                return Err(error);
            }
        };

        let previous = {
            let mut guard = self.transport.write().await;
            let previous = guard.replace(transport);
            self.generation.fetch_add(1, Ordering::AcqRel);
            previous
        };
        *self
            .tools
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = tools;
        self.restarts.fetch_add(1, Ordering::AcqRel);

        if let Some(current) = self.server_info.get() {
            if current.name != info.name
                || current.version != info.version
                || current.protocol_version != info.protocol_version
            {
                tracing::warn!(
                    target: "sbot_tools::mcp",
                    server = %self.config.name,
                    "MCP server metadata changed after restart; server_info() keeps reporting the initial handshake"
                );
            }
        } else {
            let _ = self.server_info.set(info);
        }

        if let Some(previous) = previous {
            let _ = previous.close().await;
        }
        tracing::debug!(
            target: "sbot_tools::mcp",
            server = %self.config.name,
            restarts = self.restarts.load(Ordering::Relaxed),
            "MCP server restarted"
        );
        Ok(())
    }
}

struct ConfiguredFactory {
    config: McpServerConfig,
}

#[async_trait::async_trait]
impl McpTransportFactory for ConfiguredFactory {
    async fn create(&self) -> Result<Arc<dyn McpTransport>, McpError> {
        match &self.config.transport {
            McpTransportConfig::Stdio { .. } => {
                Ok(Arc::new(StdioTransport::spawn(&self.config)?) as Arc<dyn McpTransport>)
            }
            McpTransportConfig::Http { .. } => {
                Ok(Arc::new(HttpTransport::new(&self.config)?) as Arc<dyn McpTransport>)
            }
        }
    }
}

async fn handshake(
    config: &McpServerConfig,
    transport: &dyn McpTransport,
    ids: &AtomicU64,
) -> Result<(McpServerInfo, Vec<McpToolSpec>), McpError> {
    let id = ids.fetch_add(1, Ordering::Relaxed);
    let request = protocol::initialize_request(id);
    let response = rpc_request(
        &config.name,
        transport,
        request,
        config.request_timeout,
        "initialize",
    )
    .await?;
    let result = protocol::rpc_result(&config.name, &response)?;
    let info = protocol::parse_server_info(&config.name, &result)?;
    transport
        .notify(&protocol::initialized_notification())
        .await?;
    let tools = fetch_tools(config, transport, ids).await?;
    Ok((info, tools))
}

async fn fetch_tools(
    config: &McpServerConfig,
    transport: &dyn McpTransport,
    ids: &AtomicU64,
) -> Result<Vec<McpToolSpec>, McpError> {
    let mut all = Vec::new();
    let mut cursor: Option<String> = None;
    let mut seen = BTreeSet::new();
    for _ in 0..MAX_TOOL_PAGES {
        let id = ids.fetch_add(1, Ordering::Relaxed);
        let request = protocol::tools_list_request(id, cursor.as_deref());
        let response = rpc_request(
            &config.name,
            transport,
            request,
            config.request_timeout,
            "tools/list",
        )
        .await?;
        let result = protocol::rpc_result(&config.name, &response)?;
        let (tools, next_cursor) = protocol::parse_tool_list(&config.name, &result)?;
        all.extend(tools);
        match next_cursor {
            Some(next_cursor) => {
                if !seen.insert(next_cursor.clone()) {
                    return Err(McpError::protocol(
                        &config.name,
                        "tools/list pagination cursor repeated; aborting",
                    ));
                }
                cursor = Some(next_cursor);
            }
            None => return Ok(all),
        }
    }
    Err(McpError::protocol(
        &config.name,
        format!("tools/list exceeded {MAX_TOOL_PAGES} pages"),
    ))
}

async fn rpc_request(
    server: &str,
    transport: &dyn McpTransport,
    request: Value,
    timeout: Duration,
    operation: &str,
) -> Result<Value, McpError> {
    match tokio::time::timeout(timeout, transport.request(&request, timeout)).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => Err(error),
        Err(_) => Err(McpError::Timeout {
            server: server.to_owned(),
            operation: operation.to_owned(),
            timeout_ms: duration_millis(timeout),
        }),
    }
}
