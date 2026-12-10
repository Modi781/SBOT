//! Browser tools against an in-process mock CDP server.
//!
//! The mock exposes `/json/version` and a WebSocket endpoint that answers the
//! JSON-RPC commands used by `browser.*`. No real browser or network is used.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::Router;
use axum::extract::ws::{Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::response::IntoResponse;
use axum::routing::get;
use serde_json::{Value, json};

use sbot_domain::RiskLevel;
use sbot_tools::{
    BrowserClickTool, BrowserExtractTool, BrowserNavigateTool, BrowserScreenshotTool, BrowserTools,
    Tool, ToolContext, ToolError, ToolRegistry,
};

const TINY_PNG_BASE64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";
const TINY_PNG: [u8; 70] = [
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4,
    0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0xda, 0x63, 0x64, 0x60, 0xf8, 0x5f,
    0x0f, 0x00, 0x02, 0x87, 0x01, 0x80, 0xeb, 0x47, 0xba, 0x92, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45,
    0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
];

struct MockCdp {
    endpoint: String,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for MockCdp {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn start_mock_cdp() -> MockCdp {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    let ws_url = Arc::new(format!("ws://{addr}/devtools/page/1"));

    let app = Router::new()
        .route(
            "/json/version",
            get({
                let ws_url = Arc::clone(&ws_url);
                move || {
                    let ws_url = Arc::clone(&ws_url);
                    async move {
                        Json(json!({
                            "Browser": "MockCDP/1.0",
                            "webSocketDebuggerUrl": ws_url.as_str(),
                        }))
                    }
                }
            }),
        )
        .route("/devtools/page/1", get(ws_handler));

    let task = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    MockCdp {
        endpoint: format!("http://{addr}"),
        task,
    }
}

async fn ws_handler(ws: WebSocketUpgrade) -> impl IntoResponse {
    ws.on_upgrade(handle_socket)
}

async fn handle_socket(mut socket: WebSocket) {
    while let Some(Ok(message)) = socket.recv().await {
        let WsMessage::Text(text) = message else {
            continue;
        };
        let Ok(request) = serde_json::from_str::<Value>(text.as_str()) else {
            continue;
        };
        let id = request.get("id").cloned().unwrap_or(Value::Null);
        let method = request
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or_default();

        match method {
            "Page.enable" => send_result(&mut socket, &id, json!({})).await,
            "Page.navigate" => {
                // Sent before the response: the client must queue it.
                let event = json!({
                    "method": "Page.loadEventFired",
                    "params": { "timestamp": 1.0 },
                });
                if send_json(&mut socket, &event).await.is_err() {
                    return;
                }
                send_result(
                    &mut socket,
                    &id,
                    json!({ "frameId": "mock-frame", "loaderId": "mock-loader" }),
                )
                .await;
            }
            "Runtime.evaluate" => {
                let expression = request["params"]["expression"].as_str().unwrap_or_default();
                let value = if expression.contains("document.title") {
                    json!({ "title": "Mock Page", "url": "http://example.test/landing" })
                } else if expression.contains("typed:") {
                    json!({ "typed": !expression.contains("#missing"), "tag": "input" })
                } else if expression.contains("resolve({ found:") {
                    json!({ "found": !expression.contains("#missing") })
                } else if expression.contains("window.scrollX") {
                    json!({ "x": 0.0, "y": 120.0, "mode": "element" })
                } else if expression.contains("scrollIntoView") {
                    if expression.contains("#missing") {
                        json!({ "clicked": false })
                    } else {
                        json!({ "clicked": true, "tag": "button", "text": "Submit" })
                    }
                } else if expression.contains("document.querySelector") {
                    if expression.contains("#missing") || expression.contains("#blank") {
                        json!("")
                    } else {
                        json!("selected text")
                    }
                } else {
                    json!("body text\nsecond line")
                };
                send_result(
                    &mut socket,
                    &id,
                    json!({ "result": { "type": "string", "value": value } }),
                )
                .await;
            }
            "Page.captureScreenshot" => {
                send_result(&mut socket, &id, json!({ "data": TINY_PNG_BASE64 })).await
            }
            other => {
                let response = json!({
                    "id": id,
                    "error": { "code": -32601, "message": format!("unknown method {other}") },
                });
                let _ = send_json(&mut socket, &response).await;
            }
        }
    }
}

async fn send_json(socket: &mut WebSocket, value: &Value) -> Result<(), axum::Error> {
    let text = serde_json::to_string(value).expect("serialize mock CDP response");
    socket.send(WsMessage::Text(text.into())).await
}

async fn send_result(socket: &mut WebSocket, id: &Value, result: Value) {
    let response = json!({ "id": id, "result": result });
    let _ = send_json(socket, &response).await;
}

fn context(root: &Path) -> ToolContext {
    ToolContext::builder(root)
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap()
}

fn browser_registry(endpoint: &str) -> ToolRegistry {
    let mut registry = ToolRegistry::new();
    BrowserTools::with_endpoint(endpoint).register(&mut registry);
    registry
}

fn full_registry(endpoint: &str) -> ToolRegistry {
    let mut registry = ToolRegistry::builtin();
    BrowserTools::with_endpoint(endpoint).register(&mut registry);
    registry
}

fn unused_local_port() -> u16 {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.local_addr().unwrap().port()
}

#[tokio::test]
async fn type_wait_scroll_and_evaluate_are_exposed() {
    let mock = start_mock_cdp().await;
    let dir = tempfile::tempdir().unwrap();
    let registry = browser_registry(&mock.endpoint);
    let ctx = context(dir.path());

    let typed = registry
        .execute(
            "browser.type",
            ctx.clone(),
            json!({ "selector": "#name", "text": "hello" }),
        )
        .await
        .unwrap();
    let typed: Value = serde_json::from_str(&typed.content).unwrap();
    assert_eq!(typed["typed"], true);
    assert_eq!(typed["tag"], "input");

    let waited = registry
        .execute(
            "browser.wait",
            ctx.clone(),
            json!({ "selector": "#ready", "timeout_ms": 500 }),
        )
        .await
        .unwrap();
    let waited: Value = serde_json::from_str(&waited.content).unwrap();
    assert_eq!(waited["found"], true);

    let scrolled = registry
        .execute(
            "browser.scroll",
            ctx.clone(),
            json!({ "selector": "#footer" }),
        )
        .await
        .unwrap();
    let scrolled: Value = serde_json::from_str(&scrolled.content).unwrap();
    assert_eq!(scrolled["scrolled"], true);
    assert_eq!(scrolled["y"], 120.0);

    let evaluated = registry
        .execute(
            "browser.evaluate",
            ctx,
            json!({ "expression": "document.title" }),
        )
        .await
        .unwrap();
    let evaluated: Value = serde_json::from_str(&evaluated.content).unwrap();
    assert_eq!(evaluated["result"]["title"], "Mock Page");
}

#[tokio::test]
async fn navigate_returns_title_and_final_url() {
    let mock = start_mock_cdp().await;
    let dir = tempfile::tempdir().unwrap();
    let registry = browser_registry(&mock.endpoint);
    let ctx = context(dir.path());

    let output = registry
        .execute(
            "browser.navigate",
            ctx,
            json!({ "url": "https://example.test/page", "wait_ms": 1_000 }),
        )
        .await
        .unwrap();

    let content: Value = serde_json::from_str(&output.content).unwrap();
    assert_eq!(content["title"], "Mock Page");
    assert_eq!(content["url"], "http://example.test/landing");
    assert_eq!(output.metadata["status"], "loaded");
    assert_eq!(output.metadata["wait_ms"].as_u64(), Some(1_000));
    assert!(!output.reversible);
}

#[tokio::test]
async fn navigate_rejects_unsafe_urls() {
    let registry = browser_registry(&format!("http://127.0.0.1:{}", unused_local_port()));
    let dir = tempfile::tempdir().unwrap();
    let ctx = context(dir.path());

    for url in [
        "file:///etc/passwd",
        "javascript:alert(1)",
        "data:text/html,hello",
        "ws://example.test/socket",
    ] {
        let err = registry
            .execute("browser.navigate", ctx.clone(), json!({ "url": url }))
            .await
            .unwrap_err();
        assert!(
            matches!(&err, ToolError::InvalidArguments { message, .. } if message.contains("scheme")),
            "{url}: unexpected error {err:?}"
        );
    }

    let err = registry
        .execute(
            "browser.navigate",
            ctx,
            json!({ "url": "https://user:secret@example.test/" }),
        )
        .await
        .unwrap_err();
    match err {
        ToolError::InvalidArguments { message, .. } => {
            assert!(message.contains("credentials"), "{message}");
            assert!(!message.contains("secret"), "{message}");
        }
        other => panic!("unexpected error {other:?}"),
    }
}

#[tokio::test]
async fn extract_returns_body_and_selector_text() {
    let mock = start_mock_cdp().await;
    let dir = tempfile::tempdir().unwrap();
    let registry = browser_registry(&mock.endpoint);
    let ctx = context(dir.path());

    let body = registry
        .execute("browser.extract", ctx.clone(), json!({}))
        .await
        .unwrap();
    assert_eq!(body.content, "body text\nsecond line");
    assert_eq!(body.metadata["selector"], Value::Null);
    assert_eq!(
        body.metadata["length"].as_u64(),
        Some(body.content.len() as u64)
    );
    assert_eq!(body.metadata["truncated"].as_bool(), Some(false));

    let selected = registry
        .execute(
            "browser.extract",
            ctx.clone(),
            json!({ "selector": "#text" }),
        )
        .await
        .unwrap();
    assert_eq!(selected.content, "selected text");
    assert_eq!(selected.metadata["selector"], "#text");

    let missing = registry
        .execute(
            "browser.extract",
            ctx.clone(),
            json!({ "selector": "#missing" }),
        )
        .await
        .unwrap();
    assert_eq!(missing.content, "");
    assert_eq!(missing.metadata["length"].as_u64(), Some(0));
}

#[tokio::test]
async fn extract_rejects_oversized_selector() {
    let dir = tempfile::tempdir().unwrap();
    let registry = browser_registry(&format!("http://127.0.0.1:{}", unused_local_port()));
    let err = registry
        .execute(
            "browser.extract",
            context(dir.path()),
            json!({ "selector": "a".repeat(2 * 1024 + 1) }),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, ToolError::InvalidArguments { .. }));
}

#[tokio::test]
async fn screenshot_writes_png_and_backup_is_restorable() {
    let mock = start_mock_cdp().await;
    let dir = tempfile::tempdir().unwrap();
    let registry = full_registry(&mock.endpoint);
    let ctx = context(dir.path());

    registry
        .execute(
            "fs.write",
            ctx.clone(),
            json!({ "path": "shots/page.png", "content": "old" }),
        )
        .await
        .unwrap();

    let shot = registry
        .execute(
            "browser.screenshot",
            ctx.clone(),
            json!({ "path": "shots/page.png", "full_page": true }),
        )
        .await
        .unwrap();

    assert_eq!(shot.affected.as_deref(), Some("shots/page.png"));
    assert!(shot.reversible);
    assert_eq!(shot.compensator.as_deref(), Some("fs.restore"));
    assert_eq!(shot.metadata["bytes"].as_u64(), Some(TINY_PNG.len() as u64));
    assert_eq!(shot.metadata["full_page"].as_bool(), Some(true));

    let saved = std::fs::read(dir.path().join("shots/page.png")).unwrap();
    assert_eq!(saved, TINY_PNG);
    assert_eq!(&saved[..8], b"\x89PNG\r\n\x1a\n");

    let backup = shot.metadata["backup_path"]
        .as_str()
        .expect("backup path")
        .to_owned();
    assert!(backup.starts_with(".sbot/undo/"), "{backup}");
    assert!(dir.path().join(&backup).is_file());

    let restored = registry
        .execute("fs.restore", ctx.clone(), json!({ "backup": backup }))
        .await
        .unwrap();
    assert_eq!(restored.metadata["restored"].as_bool(), Some(true));
    assert_eq!(
        std::fs::read_to_string(dir.path().join("shots/page.png")).unwrap(),
        "old"
    );
}

#[tokio::test]
async fn screenshot_of_new_file_is_removed_by_restore() {
    let mock = start_mock_cdp().await;
    let dir = tempfile::tempdir().unwrap();
    let registry = full_registry(&mock.endpoint);
    let ctx = context(dir.path());

    let shot = registry
        .execute(
            "browser.screenshot",
            ctx.clone(),
            json!({ "path": "fresh.png" }),
        )
        .await
        .unwrap();
    let backup = shot.metadata["backup_path"].as_str().unwrap().to_owned();

    let restored = registry
        .execute("fs.restore", ctx, json!({ "backup": backup }))
        .await
        .unwrap();
    assert_eq!(restored.metadata["removed"].as_bool(), Some(true));
    assert!(!dir.path().join("fresh.png").exists());
}

#[tokio::test]
async fn click_returns_tag_and_text() {
    let mock = start_mock_cdp().await;
    let dir = tempfile::tempdir().unwrap();
    let registry = browser_registry(&mock.endpoint);

    let output = registry
        .execute(
            "browser.click",
            context(dir.path()),
            json!({ "selector": "#submit" }),
        )
        .await
        .unwrap();
    let content: Value = serde_json::from_str(&output.content).unwrap();
    assert_eq!(content["clicked"].as_bool(), Some(true));
    assert_eq!(content["tag"], "button");
    assert_eq!(content["text"], "Submit");
    assert_eq!(output.metadata["selector"], "#submit");
}

#[tokio::test]
async fn click_missing_element_is_a_clear_error() {
    let mock = start_mock_cdp().await;
    let dir = tempfile::tempdir().unwrap();
    let registry = browser_registry(&mock.endpoint);

    let err = registry
        .execute(
            "browser.click",
            context(dir.path()),
            json!({ "selector": "#missing" }),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&err, ToolError::NotFound(message) if message.contains("element not found")),
        "unexpected error {err:?}"
    );
}

#[tokio::test]
async fn unreachable_cdp_reports_start_hint_without_credentials() {
    let port = unused_local_port();
    let endpoint = format!("http://user:secret@127.0.0.1:{port}");
    let dir = tempfile::tempdir().unwrap();
    let registry = browser_registry(&endpoint);

    let err = registry
        .execute(
            "browser.navigate",
            context(dir.path()),
            json!({ "url": "https://example.test/" }),
        )
        .await
        .unwrap_err();
    match err {
        ToolError::Internal(message) => {
            assert!(
                message.contains("--remote-debugging-port=9222"),
                "{message}"
            );
            assert!(message.contains("cannot reach CDP endpoint"), "{message}");
            assert!(!message.contains("secret"), "{message}");
            assert!(!message.contains("user:"), "{message}");
        }
        other => panic!("unexpected error {other:?}"),
    }
}

#[test]
fn browser_tool_names_risks_and_schemas() {
    let registry = ToolRegistry::builtin();
    for name in [
        "browser.click",
        "browser.extract",
        "browser.navigate",
        "browser.screenshot",
    ] {
        assert!(registry.contains(name), "missing {name}");
    }

    assert_eq!(registry.risk("browser.extract", &json!({})), RiskLevel::R0);
    assert_eq!(
        registry.risk(
            "browser.navigate",
            &json!({ "url": "https://example.test" })
        ),
        RiskLevel::R1
    );
    assert_eq!(
        registry.risk("browser.screenshot", &json!({ "path": "x.png" })),
        RiskLevel::R1
    );
    assert_eq!(
        registry.risk("browser.click", &json!({ "selector": "#x" })),
        RiskLevel::R2
    );

    let expectations = [
        ("browser.navigate", "url"),
        ("browser.screenshot", "path"),
        ("browser.click", "selector"),
    ];
    for (name, required) in expectations {
        let definition = registry.definition(name).expect("definition");
        let parameters = &definition["parameters"];
        assert_eq!(parameters["type"], "object");
        assert_eq!(parameters["additionalProperties"], false);
        assert!(
            parameters["required"]
                .as_array()
                .unwrap()
                .contains(&json!(required)),
            "{name} must require {required}"
        );
    }

    let extract = registry.definition("browser.extract").unwrap();
    assert_eq!(extract["parameters"]["type"], "object");
    assert_eq!(extract["parameters"]["additionalProperties"], false);
    assert!(extract["parameters"].get("required").is_none());
}

#[test]
fn browser_tools_expose_constructors() {
    assert_eq!(BrowserNavigateTool::new().name(), "browser.navigate");
    assert_eq!(BrowserExtractTool::new().name(), "browser.extract");
    assert_eq!(BrowserScreenshotTool::new().name(), "browser.screenshot");
    assert_eq!(BrowserClickTool::new().name(), "browser.click");

    let endpoint = "http://127.0.0.1:9222";
    assert_eq!(
        BrowserNavigateTool::with_endpoint(endpoint).name(),
        "browser.navigate"
    );
    let tools = BrowserTools::with_endpoint(endpoint);
    assert_eq!(tools.extract().name(), "browser.extract");
    assert_eq!(tools.click().name(), "browser.click");
}
