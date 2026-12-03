//! In-crate tests for the MCP client. A scripted in-memory transport exercises
//! the protocol without network/processes; one test re-executes the test binary
//! as a real stdio MCP server fixture.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sbot_domain::RiskLevel;
use serde_json::{Value, json};

use crate::registry::ToolRegistry;
use crate::types::ToolStart;

use super::transport::{McpTransport, McpTransportFactory};
use super::{McpClient, McpError, McpServerConfig, McpTransportConfig, risk_from_annotations};

type Handler = Arc<dyn Fn(&Value) -> Result<Value, McpError> + Send + Sync>;
type TransportBuilder = dyn Fn(usize) -> Result<Arc<dyn McpTransport>, McpError> + Send + Sync;

struct MockTransport {
    handler: Handler,
    sent: Arc<Mutex<Vec<Value>>>,
    closed: Arc<AtomicUsize>,
    call_delay: Option<Duration>,
    request_delay: Option<Duration>,
}

impl MockTransport {
    fn new(handler: Handler) -> Self {
        Self {
            handler,
            sent: Arc::new(Mutex::new(Vec::new())),
            closed: Arc::new(AtomicUsize::new(0)),
            call_delay: None,
            request_delay: None,
        }
    }

    fn with_call_delay(mut self, delay: Duration) -> Self {
        self.call_delay = Some(delay);
        self
    }

    fn with_request_delay(mut self, delay: Duration) -> Self {
        self.request_delay = Some(delay);
        self
    }
}

impl std::fmt::Debug for MockTransport {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("MockTransport")
            .field("sent", &self.sent.lock().unwrap().len())
            .finish()
    }
}

#[async_trait::async_trait]
impl McpTransport for MockTransport {
    async fn request(&self, request: &Value, _timeout: Duration) -> Result<Value, McpError> {
        self.sent.lock().unwrap().push(request.clone());
        if let Some(delay) = self.request_delay {
            tokio::time::sleep(delay).await;
        }
        if request.get("method").and_then(Value::as_str) == Some("tools/call")
            && let Some(delay) = self.call_delay
        {
            tokio::time::sleep(delay).await;
        }
        (self.handler)(request)
    }

    async fn notify(&self, notification: &Value) -> Result<(), McpError> {
        self.sent.lock().unwrap().push(notification.clone());
        Ok(())
    }

    async fn close(&self) -> Result<(), McpError> {
        self.closed.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn describe(&self) -> String {
        "mock".to_owned()
    }
}

struct MockFactory {
    builder: Arc<TransportBuilder>,
    created: AtomicUsize,
}

impl MockFactory {
    fn new(
        builder: impl Fn(usize) -> Result<Arc<dyn McpTransport>, McpError> + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            builder: Arc::new(builder),
            created: AtomicUsize::new(0),
        })
    }

    fn created(&self) -> usize {
        self.created.load(Ordering::SeqCst)
    }
}

#[async_trait::async_trait]
impl McpTransportFactory for MockFactory {
    async fn create(&self) -> Result<Arc<dyn McpTransport>, McpError> {
        let index = self.created.fetch_add(1, Ordering::SeqCst);
        (self.builder)(index)
    }
}

fn single_factory(transport: Arc<MockTransport>) -> Arc<MockFactory> {
    MockFactory::new(move |_| Ok(Arc::clone(&transport) as Arc<dyn McpTransport>))
}

fn config(restart_on_failure: bool) -> McpServerConfig {
    McpServerConfig {
        name: "demo".to_owned(),
        transport: McpTransportConfig::stdio("mock-server"),
        request_timeout: Duration::from_secs(2),
        call_timeout: Duration::from_secs(2),
        restart_on_failure,
        max_restarts: 3,
    }
}

fn id_of(request: &Value) -> Value {
    request.get("id").cloned().unwrap_or(Value::Null)
}

fn init_response(request: &Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id_of(request),
        "result": {
            "protocolVersion": "2024-11-05",
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "mock-server", "version": "1.2.3" },
            "instructions": "use wisely"
        }
    })
}

fn tools_response(request: &Value, tools: Vec<Value>) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id_of(request),
        "result": { "tools": tools }
    })
}

fn call_response(request: &Value, content: Value, is_error: bool) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id_of(request),
        "result": { "content": content, "isError": is_error }
    })
}

fn tool_json(name: &str, description: &str, schema: Value, annotations: Value) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": schema,
        "annotations": annotations
    })
}

fn media_content() -> Value {
    json!([
        { "type": "text", "text": "hello" },
        { "type": "text", "text": "world" },
        { "type": "image", "data": "aGVsbG8=", "mimeType": "image/png" },
        {
            "type": "resource",
            "resource": {
                "uri": "file:///tmp/notes.txt",
                "mimeType": "text/plain",
                "text": "resource text"
            }
        },
        {
            "type": "resource_link",
            "uri": "https://example.com/doc",
            "name": "doc",
            "mimeType": "text/html"
        }
    ])
}

fn full_handler() -> Handler {
    Arc::new(|request: &Value| {
        let method = request
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or_default();
        match method {
            "initialize" => Ok(init_response(request)),
            "tools/list" => Ok(tools_response(
                request,
                vec![tool_json(
                    "weather",
                    "Get weather",
                    json!({
                        "type": "object",
                        "properties": { "city": { "type": "string" } },
                        "required": ["city"]
                    }),
                    json!({ "readOnlyHint": true }),
                )],
            )),
            "tools/call" => {
                let name = request
                    .pointer("/params/name")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                match name {
                    "weather" => Ok(call_response(request, media_content(), false)),
                    "explode" => Ok(call_response(
                        request,
                        json!([{ "type": "text", "text": "tool exploded" }]),
                        true,
                    )),
                    other => Ok(json!({
                        "jsonrpc": "2.0",
                        "id": id_of(request),
                        "error": { "code": -32602, "message": format!("unknown tool {other}") }
                    })),
                }
            }
            other => Ok(json!({
                "jsonrpc": "2.0",
                "id": id_of(request),
                "error": { "code": -32601, "message": format!("unknown method {other}") }
            })),
        }
    })
}

#[tokio::test]
async fn mock_transport_full_sequence_and_content_mapping() {
    let transport = Arc::new(MockTransport::new(full_handler()));
    let factory = single_factory(Arc::clone(&transport));
    let client = McpClient::connect_with_factory(config(true), factory)
        .await
        .expect("connect");

    let info = client.server_info();
    assert_eq!(info.name, "mock-server");
    assert_eq!(info.version, "1.2.3");
    assert_eq!(info.protocol_version, "2024-11-05");
    assert_eq!(info.instructions.as_deref(), Some("use wisely"));
    assert_eq!(info.capabilities["tools"], json!({}));

    let sent = transport.sent.lock().unwrap().clone();
    assert_eq!(sent.len(), 3);
    assert_eq!(sent[0]["jsonrpc"], "2.0");
    assert_eq!(sent[0]["method"], "initialize");
    assert_eq!(sent[0]["params"]["protocolVersion"], "2024-11-05");
    assert_eq!(sent[0]["params"]["capabilities"], json!({}));
    assert_eq!(sent[0]["params"]["clientInfo"]["name"], "sbot");
    assert_eq!(
        sent[0]["params"]["clientInfo"]["version"],
        env!("CARGO_PKG_VERSION")
    );
    assert!(sent[0]["id"].is_u64());
    assert_eq!(sent[1]["jsonrpc"], "2.0");
    assert_eq!(sent[1]["method"], "notifications/initialized");
    assert!(sent[1].get("id").is_none());
    assert_eq!(sent[2]["method"], "tools/list");

    let call = client
        .call_tool("weather", json!({ "city": "Paris" }))
        .await
        .expect("call");
    assert_eq!(call.content, "hello\nworld\nresource text");
    assert!(!call.is_error);
    assert_eq!(
        call.metadata["content_types"],
        json!(["text", "image", "resource", "resource_link"])
    );
    assert_eq!(call.metadata["images"][0]["mime_type"], "image/png");
    assert_eq!(call.metadata["images"][0]["bytes"], 5);
    assert_eq!(
        call.metadata["resources"][0]["uri"],
        "file:///tmp/notes.txt"
    );
    assert_eq!(call.metadata["resources"][0]["kind"], "text");
    assert_eq!(
        call.metadata["resource_links"][0]["uri"],
        "https://example.com/doc"
    );
    assert_eq!(call.raw["isError"], false);

    let sent = transport.sent.lock().unwrap().clone();
    assert_eq!(sent.len(), 4);
    assert_eq!(sent[3]["method"], "tools/call");
    assert_eq!(sent[3]["params"]["name"], "weather");
    assert_eq!(sent[3]["params"]["arguments"], json!({ "city": "Paris" }));

    let failure = client.call_tool("explode", json!({})).await.expect("call");
    assert!(failure.is_error);
    assert_eq!(failure.content, "tool exploded");

    let adapters = client.tools();
    assert_eq!(adapters.len(), 1);
    assert_eq!(adapters[0].name(), "mcp.demo.weather");
    assert_eq!(adapters[0].description(), "Get weather");
    assert_eq!(
        adapters[0].schema(),
        json!({
            "type": "object",
            "properties": { "city": { "type": "string" } },
            "required": ["city"]
        })
    );
    assert_eq!(adapters[0].risk(&json!({})), RiskLevel::R0);

    client.shutdown().await.expect("shutdown");
    assert!(client.is_closed());
}

#[tokio::test]
async fn tools_list_pagination_merges_pages() {
    let handler: Handler = Arc::new(|request: &Value| {
        let method = request
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or_default();
        match method {
            "initialize" => Ok(init_response(request)),
            "tools/list" => {
                let cursor = request.pointer("/params/cursor").and_then(Value::as_str);
                match cursor {
                    None => Ok(json!({
                        "jsonrpc": "2.0",
                        "id": id_of(request),
                        "result": {
                            "tools": [tool_json("a", "A", json!({}), json!({}))],
                            "nextCursor": "page-2"
                        }
                    })),
                    Some("page-2") => Ok(tools_response(
                        request,
                        vec![tool_json("b", "B", json!({}), json!({}))],
                    )),
                    Some(other) => Ok(json!({
                        "jsonrpc": "2.0",
                        "id": id_of(request),
                        "error": { "code": -32602, "message": format!("bad cursor {other}") }
                    })),
                }
            }
            other => Ok(json!({
                "jsonrpc": "2.0",
                "id": id_of(request),
                "error": { "code": -32601, "message": format!("unknown method {other}") }
            })),
        }
    });
    let transport = Arc::new(MockTransport::new(handler));
    let client =
        McpClient::connect_with_factory(config(false), single_factory(Arc::clone(&transport)))
            .await
            .expect("connect");

    let names: Vec<String> = client
        .tools()
        .iter()
        .map(|tool| tool.name().to_owned())
        .collect();
    assert_eq!(names, vec!["mcp.demo.a", "mcp.demo.b"]);

    let sent = transport.sent.lock().unwrap().clone();
    let list_requests: Vec<&Value> = sent
        .iter()
        .filter(|message| message["method"] == "tools/list")
        .collect();
    assert_eq!(list_requests.len(), 2);
    assert_eq!(list_requests[0]["params"], json!({}));
    assert_eq!(list_requests[1]["params"]["cursor"], "page-2");
}

#[test]
fn risk_mapping_from_annotations() {
    assert_eq!(
        risk_from_annotations(&json!({ "readOnlyHint": true })),
        RiskLevel::R0
    );
    assert_eq!(
        risk_from_annotations(&json!({ "destructiveHint": true })),
        RiskLevel::R3
    );
    assert_eq!(risk_from_annotations(&json!({})), RiskLevel::R2);
    assert_eq!(
        risk_from_annotations(&json!({ "readOnlyHint": false })),
        RiskLevel::R2
    );
    assert_eq!(
        risk_from_annotations(&json!({ "readOnlyHint": true, "destructiveHint": true })),
        RiskLevel::R3
    );
    assert_eq!(
        risk_from_annotations(&json!({ "readOnlyHint": "true" })),
        RiskLevel::R2
    );
}

#[tokio::test]
async fn adapter_naming_schema_fallback_and_registry_integration() {
    let handler: Handler = Arc::new(|request: &Value| {
        let method = request
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or_default();
        match method {
            "initialize" => Ok(init_response(request)),
            "tools/list" => Ok(tools_response(
                request,
                vec![
                    tool_json(
                        "weird tool/name",
                        "Weird",
                        Value::Null,
                        json!({ "readOnlyHint": true }),
                    ),
                    tool_json(
                        "delete_all",
                        "Destructive",
                        json!({ "type": "object" }),
                        json!({ "destructiveHint": true }),
                    ),
                    tool_json("explode_it", "Fails", json!({}), json!({})),
                ],
            )),
            "tools/call" => {
                let name = request
                    .pointer("/params/name")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                match name {
                    "explode_it" => Ok(call_response(
                        request,
                        json!([{ "type": "text", "text": "boom" }]),
                        true,
                    )),
                    _ => Ok(call_response(
                        request,
                        json!([{ "type": "text", "text": "ok" }]),
                        false,
                    )),
                }
            }
            other => Ok(json!({
                "jsonrpc": "2.0",
                "id": id_of(request),
                "error": { "code": -32601, "message": format!("unknown method {other}") }
            })),
        }
    });
    let transport = Arc::new(MockTransport::new(handler));
    let mut cfg = config(false);
    cfg.name = "my server!".to_owned();
    let client = McpClient::connect_with_factory(cfg, single_factory(transport))
        .await
        .expect("connect");

    let tools = client.tools();
    assert_eq!(tools.len(), 3);
    let weird = tools
        .iter()
        .find(|tool| tool.name() == "mcp.my_server_.weird_tool_name")
        .expect("sanitized adapter name");
    assert_eq!(
        weird.schema(),
        json!({ "type": "object", "properties": {} })
    );
    assert_eq!(weird.risk(&json!({})), RiskLevel::R0);

    let mut registry = ToolRegistry::new();
    client.register_with(&mut registry);
    assert!(registry.contains("mcp.my_server_.weird_tool_name"));
    assert!(registry.contains("mcp.my_server_.delete_all"));

    let mut direct = ToolRegistry::new();
    direct.register_arc(Arc::clone(&tools[0]));
    assert!(direct.contains("mcp.my_server_.weird_tool_name"));
    assert_eq!(
        registry.risk("mcp.my_server_.delete_all", &json!({})),
        RiskLevel::R3
    );
    assert!(
        registry
            .definitions()
            .iter()
            .any(|definition| definition["name"] == "mcp.my_server_.weird_tool_name")
    );

    let dir = tempfile::tempdir().unwrap();
    let ctx = crate::context::ToolContext::new(dir.path()).unwrap();
    let output = registry
        .execute(
            "mcp.my_server_.weird_tool_name",
            ctx.clone(),
            json!({ "anything": true }),
        )
        .await
        .expect("execute");
    assert_eq!(output.content, "ok");
    assert_eq!(output.metadata["untrusted"], true);
    assert_eq!(output.metadata["source"], "mcp:my server!");
    assert_eq!(output.metadata["mcp_tool"], "weird tool/name");
    assert_eq!(output.metadata["is_error"], false);
    assert_eq!(output.metadata["content_types"], json!(["text"]));
    assert_eq!(output.cost_micros, 0);
    assert!(output.affected.is_none());
    assert!(output.compensator.is_none());

    let failed = registry
        .execute("mcp.my_server_.explode_it", ctx, json!({}))
        .await
        .expect("isError results stay Ok");
    assert_eq!(failed.content, "boom");
    assert_eq!(failed.metadata["untrusted"], true);
    assert_eq!(failed.metadata["is_error"], true);
}

#[tokio::test]
async fn json_rpc_error_maps_to_mcp_error() {
    let handler: Handler = Arc::new(|request: &Value| {
        match request
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or_default()
        {
            "initialize" => Ok(init_response(request)),
            "tools/list" => Ok(tools_response(request, Vec::new())),
            "tools/call" => Ok(json!({
                "jsonrpc": "2.0",
                "id": id_of(request),
                "error": { "code": -32000, "message": "boom", "data": { "retry": false } }
            })),
            other => Ok(json!({
                "jsonrpc": "2.0",
                "id": id_of(request),
                "error": { "code": -32601, "message": format!("unknown method {other}") }
            })),
        }
    });
    let transport = Arc::new(MockTransport::new(handler));
    let client = McpClient::connect_with_factory(config(false), single_factory(transport))
        .await
        .expect("connect");
    let error = client.call_tool("x", json!({})).await.unwrap_err();
    let display = error.to_string();
    match error {
        McpError::Rpc {
            code,
            message,
            data,
            ..
        } => {
            assert_eq!(code, -32000);
            assert_eq!(message, "boom");
            assert_eq!(data, Some(json!({ "retry": false })));
        }
        other => panic!("unexpected error: {other:?}"),
    }
    assert!(display.contains("-32000"));
    assert!(display.contains("boom"));
}

#[tokio::test]
async fn call_timeout_is_enforced() {
    let transport =
        Arc::new(MockTransport::new(full_handler()).with_call_delay(Duration::from_millis(300)));
    let mut cfg = config(false);
    cfg.request_timeout = Duration::from_secs(2);
    cfg.call_timeout = Duration::from_millis(30);
    let client = McpClient::connect_with_factory(cfg, single_factory(transport))
        .await
        .expect("connect");
    let error = client.call_tool("weather", json!({})).await.unwrap_err();
    match error {
        McpError::Timeout {
            operation,
            timeout_ms,
            ..
        } => {
            assert_eq!(operation, "tools/call");
            assert_eq!(timeout_ms, 30);
        }
        other => panic!("unexpected error: {other:?}"),
    }
}

#[tokio::test]
async fn initialize_request_timeout_is_enforced() {
    let transport =
        Arc::new(MockTransport::new(full_handler()).with_request_delay(Duration::from_millis(300)));
    let mut cfg = config(false);
    cfg.request_timeout = Duration::from_millis(30);
    let error = McpClient::connect_with_factory(cfg, single_factory(transport))
        .await
        .unwrap_err();
    match error {
        McpError::Timeout {
            operation,
            timeout_ms,
            ..
        } => {
            assert_eq!(operation, "initialize");
            assert_eq!(timeout_ms, 30);
        }
        other => panic!("unexpected error: {other:?}"),
    }
}

fn restart_factory(attempts: Arc<AtomicUsize>, fail_all: bool) -> Arc<MockFactory> {
    MockFactory::new(move |index| {
        let attempts = Arc::clone(&attempts);
        let handler: Handler = Arc::new(move |request: &Value| {
            match request
                .get("method")
                .and_then(Value::as_str)
                .unwrap_or_default()
            {
                "initialize" => Ok(init_response(request)),
                "tools/list" => Ok(tools_response(
                    request,
                    vec![tool_json("flaky", "Flaky", json!({}), json!({}))],
                )),
                "tools/call" => {
                    attempts.fetch_add(1, Ordering::SeqCst);
                    if index == 0 || fail_all {
                        return Err(McpError::Transport {
                            server: "demo".to_owned(),
                            message: "connection reset".to_owned(),
                        });
                    }
                    Ok(call_response(
                        request,
                        json!([{ "type": "text", "text": "after restart" }]),
                        false,
                    ))
                }
                other => Ok(json!({
                    "jsonrpc": "2.0",
                    "id": id_of(request),
                    "error": { "code": -32601, "message": format!("unknown method {other}") }
                })),
            }
        });
        Ok(Arc::new(MockTransport::new(handler)) as Arc<dyn McpTransport>)
    })
}

#[tokio::test]
async fn transport_failure_restarts_once_and_retries_the_call() {
    let attempts = Arc::new(AtomicUsize::new(0));
    let factory = restart_factory(Arc::clone(&attempts), false);
    let client = McpClient::connect_with_factory(config(true), factory.clone())
        .await
        .expect("connect");
    let result = client
        .call_tool("flaky", json!({}))
        .await
        .expect("call after restart");
    assert_eq!(result.content, "after restart");
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
    assert_eq!(factory.created(), 2);
    assert_eq!(client.tools().len(), 1);
}

#[tokio::test]
async fn retry_after_restart_happens_at_most_once() {
    let attempts = Arc::new(AtomicUsize::new(0));
    let factory = restart_factory(Arc::clone(&attempts), true);
    let client = McpClient::connect_with_factory(config(true), factory.clone())
        .await
        .expect("connect");
    let error = client.call_tool("flaky", json!({})).await.unwrap_err();
    assert!(matches!(error, McpError::Transport { .. }));
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
    assert_eq!(factory.created(), 2);
}

#[tokio::test]
async fn transport_failure_does_not_retry_when_disabled() {
    let attempts = Arc::new(AtomicUsize::new(0));
    let factory = restart_factory(Arc::clone(&attempts), false);
    let client = McpClient::connect_with_factory(config(false), factory.clone())
        .await
        .expect("connect");
    let error = client.call_tool("flaky", json!({})).await.unwrap_err();
    assert!(matches!(error, McpError::Transport { .. }));
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
    assert_eq!(factory.created(), 1);
}

#[tokio::test]
async fn explicit_restart_reinitializes_and_refreshes_tools() {
    let factory = MockFactory::new(|index| {
        let handler: Handler = Arc::new(move |request: &Value| {
            match request
                .get("method")
                .and_then(Value::as_str)
                .unwrap_or_default()
            {
                "initialize" => Ok(init_response(request)),
                "tools/list" => Ok(tools_response(
                    request,
                    vec![tool_json(
                        &format!("tool_{index}"),
                        "Generated",
                        json!({}),
                        json!({}),
                    )],
                )),
                other => Ok(json!({
                    "jsonrpc": "2.0",
                    "id": id_of(request),
                    "error": { "code": -32601, "message": format!("unknown method {other}") }
                })),
            }
        });
        Ok(Arc::new(MockTransport::new(handler)) as Arc<dyn McpTransport>)
    });
    let client = McpClient::connect_with_factory(config(true), factory.clone())
        .await
        .expect("connect");
    assert_eq!(client.tools()[0].name(), "mcp.demo.tool_0");
    client.restart().await.expect("restart");
    assert_eq!(client.tools()[0].name(), "mcp.demo.tool_1");
    assert_eq!(factory.created(), 2);
    client.restart().await.expect("second restart");
    assert_eq!(client.tools()[0].name(), "mcp.demo.tool_2");
}

#[tokio::test]
async fn restart_limit_is_capped() {
    let transport = Arc::new(MockTransport::new(full_handler()));
    let mut cfg = config(true);
    cfg.max_restarts = 1;
    let client = McpClient::connect_with_factory(cfg, single_factory(transport))
        .await
        .expect("connect");
    client.restart().await.expect("first restart");
    let error = client.restart().await.unwrap_err();
    assert!(matches!(error, McpError::RestartLimit { max: 1, .. }));
}

#[test]
fn debug_and_errors_redact_env_and_header_values() {
    let env_secret = "s3cr3t-env-value";
    let header_secret = "Bearer s3cr3t-header-value";

    let mut stdio = McpServerConfig::stdio("redact", "definitely-not-a-real-sbot-binary");
    stdio.transport = McpTransportConfig::Stdio {
        command: "definitely-not-a-real-sbot-binary".to_owned(),
        args: vec!["--flag".to_owned()],
        env: BTreeMap::from([("API_TOKEN".to_owned(), env_secret.to_owned())]),
        cwd: None,
    };
    let debug = format!("{stdio:?}");
    assert!(!debug.contains(env_secret));
    assert!(debug.contains("API_TOKEN"));

    let error = super::StdioTransport::spawn(&stdio).unwrap_err();
    assert!(!format!("{error}").contains(env_secret));
    assert!(!format!("{error:?}").contains(env_secret));

    let mut http = McpServerConfig::http("redact", "https://example.com/mcp");
    http.transport = McpTransportConfig::Http {
        url: "https://example.com/mcp".to_owned(),
        headers: BTreeMap::from([("Authorization".to_owned(), header_secret.to_owned())]),
    };
    let debug = format!("{http:?}");
    assert!(!debug.contains("s3cr3t-header-value"));
    assert!(debug.contains("Authorization"));

    let transport = super::HttpTransport::new(&http).unwrap();
    let debug = format!("{transport:?}");
    assert!(!debug.contains("s3cr3t-header-value"));
    assert!(debug.contains("Authorization"));

    http.transport = McpTransportConfig::Http {
        url: "https://example.com/mcp".to_owned(),
        headers: BTreeMap::from([("Authorization".to_owned(), "bad\nvalue".to_owned())]),
    };
    let error = super::HttpTransport::new(&http).unwrap_err();
    let message = error.to_string();
    assert!(!message.contains("bad\nvalue"));
    assert!(message.contains("Authorization"));
}

#[test]
#[ignore = "spawned as a child process by stdio_roundtrip_with_real_process"]
fn stdio_fixture_child() {
    if std::env::var_os("SBOT_MCP_FIXTURE").is_none() {
        return;
    }
    use std::io::{BufRead, Write};
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut stdout = stdout.lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let Ok(request) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let method = request
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let id = id_of(&request);
        let response = match method {
            "initialize" => Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "protocolVersion": "2024-11-05",
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "fixture", "version": "1.0.0" }
                }
            })),
            "notifications/initialized" => None,
            "tools/list" => Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "tools": [{
                        "name": "echo",
                        "description": "Echo text",
                        "inputSchema": {
                            "type": "object",
                            "properties": { "text": { "type": "string" } }
                        },
                        "annotations": { "readOnlyHint": true }
                    }]
                }
            })),
            "tools/call" => {
                let name = request
                    .pointer("/params/name")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let text = request
                    .pointer("/params/arguments/text")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                Some(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "content": [{ "type": "text", "text": format!("{name}: {text}") }],
                        "isError": false
                    }
                }))
            }
            _ => Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": "not supported" }
            })),
        };
        if let Some(response) = response {
            let _ = writeln!(stdout, "{response}");
            let _ = stdout.flush();
        }
    }
}

#[tokio::test]
async fn stdio_roundtrip_with_real_process() {
    let executable = std::env::current_exe().expect("current test executable");
    let mut env = BTreeMap::new();
    env.insert("SBOT_MCP_FIXTURE".to_owned(), "1".to_owned());
    let config = McpServerConfig {
        name: "fixture".to_owned(),
        transport: McpTransportConfig::Stdio {
            command: executable.to_string_lossy().into_owned(),
            args: vec![
                "--exact".to_owned(),
                "--ignored".to_owned(),
                "mcp::tests::stdio_fixture_child".to_owned(),
            ],
            env,
            cwd: None,
        },
        request_timeout: Duration::from_secs(10),
        call_timeout: Duration::from_secs(10),
        restart_on_failure: false,
        max_restarts: 0,
    };

    let client = tokio::time::timeout(Duration::from_secs(20), McpClient::connect(config))
        .await
        .expect("connect timed out")
        .expect("connect failed");
    assert_eq!(client.server_info().name, "fixture");
    assert_eq!(client.server_info().version, "1.0.0");

    let tools = client.tools();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].name(), "mcp.fixture.echo");
    assert_eq!(tools[0].description(), "Echo text");
    assert_eq!(tools[0].risk(&json!({})), RiskLevel::R0);

    let dir = tempfile::tempdir().unwrap();
    let ctx = crate::context::ToolContext::new(dir.path()).unwrap();
    let started = tokio::time::timeout(
        Duration::from_secs(10),
        tools[0].start(ctx, json!({ "text": "hi" })),
    )
    .await
    .expect("tool call timed out")
    .expect("tool call failed");
    match started {
        ToolStart::Completed(output) => {
            assert_eq!(output.content, "echo: hi");
            assert_eq!(output.metadata["untrusted"], true);
            assert_eq!(output.metadata["source"], "mcp:fixture");
            assert_eq!(output.metadata["mcp_tool"], "echo");
        }
        ToolStart::Started { .. } => panic!("MCP adapters always complete synchronously"),
    }
    client.shutdown().await.expect("shutdown");
}
