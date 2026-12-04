//! `/m/` static serving for the built NSH mobile web app.
//!
//! Drives the real axum router through `tower::ServiceExt::oneshot`. The fake
//! engine is never called: these routes only read files from the configured
//! mobile web directory.

use std::sync::Arc;

use async_trait::async_trait;
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{HeaderMap, Request as HttpRequest, StatusCode, header};
use tokio::sync::broadcast;
use tower::ServiceExt;

use sbot_domain::{ApprovalDecision, ApprovalId, EventEnvelope, Task, TaskId};
use sbot_engine::{
    ApprovalOutcome, CreateTaskRequest, CreatedTask, EngineApi, EngineError, InboundEvent,
    InboundOutcome, SecondCode, TaskDetail, UndoOutcome, WatchdogSnapshot,
};
use sbot_server::{Server, ServerConfig, ServerState};
use sbot_store::Store;

struct FakeEngine {
    events: broadcast::Sender<EventEnvelope>,
}

impl FakeEngine {
    fn new() -> Self {
        let (events, _) = broadcast::channel(8);
        Self { events }
    }
}

#[async_trait]
impl EngineApi for FakeEngine {
    async fn create_task(&self, _request: CreateTaskRequest) -> Result<CreatedTask, EngineError> {
        unimplemented!("mobile web tests never create tasks")
    }

    async fn send_task(&self, _task_id: TaskId, _message: String) -> Result<(), EngineError> {
        unimplemented!("mobile web tests never send task messages")
    }

    async fn stop_task(&self, _task_id: TaskId) -> Result<Task, EngineError> {
        unimplemented!("mobile web tests never stop tasks")
    }

    async fn pause_task(&self, _task_id: TaskId) -> Result<Task, EngineError> {
        unimplemented!("mobile web tests never pause tasks")
    }

    async fn resume_task(&self, _task_id: TaskId) -> Result<Task, EngineError> {
        unimplemented!("mobile web tests never resume tasks")
    }

    async fn submit_inbound(&self, _event: InboundEvent) -> Result<InboundOutcome, EngineError> {
        unimplemented!("mobile web tests never submit inbound events")
    }

    async fn respond_approval(
        &self,
        _approval_id: ApprovalId,
        _decision: ApprovalDecision,
        _decided_by: Option<String>,
        _second_code: Option<String>,
    ) -> Result<ApprovalOutcome, EngineError> {
        unimplemented!("mobile web tests never approve")
    }

    async fn undo_receipt(
        &self,
        _task_id: TaskId,
        _action_index: Option<usize>,
    ) -> Result<UndoOutcome, EngineError> {
        unimplemented!("mobile web tests never undo receipts")
    }

    async fn approval_second_code(
        &self,
        _approval_id: ApprovalId,
    ) -> Result<SecondCode, EngineError> {
        unimplemented!("mobile web tests never request second codes")
    }

    async fn task_detail(&self, _task_id: TaskId) -> Result<TaskDetail, EngineError> {
        unimplemented!("mobile web tests never read task details")
    }

    async fn watchdog_status(&self) -> Result<WatchdogSnapshot, EngineError> {
        unimplemented!("mobile web tests never read the watchdog")
    }

    fn subscribe(&self) -> broadcast::Receiver<EventEnvelope> {
        self.events.subscribe()
    }
}

struct Harness {
    app: Router,
}

fn harness(mobile_web_dir: Option<&std::path::Path>) -> Harness {
    let store = Arc::new(Store::open_in_memory().expect("in-memory store"));
    let engine = Arc::new(FakeEngine::new());
    let mut config = ServerConfig::new("127.0.0.1:0".parse().expect("bind addr"), "test-token");
    config.mobile_web_dir = mobile_web_dir.map(std::path::Path::to_path_buf);
    let state = Arc::new(ServerState::from_config(store, engine, &config));
    let app = Server::new(state, config).build_router();
    Harness { app }
}

async fn get(harness: &Harness, uri: &str) -> (StatusCode, HeaderMap, Vec<u8>) {
    let request = HttpRequest::builder()
        .method("GET")
        .uri(uri)
        .body(Body::empty())
        .expect("build request");
    let response = harness
        .app
        .clone()
        .oneshot(request)
        .await
        .expect("router call");
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = to_bytes(response.into_body(), 16 * 1024 * 1024)
        .await
        .expect("read body");
    (status, headers, bytes.to_vec())
}

fn header(headers: &HeaderMap, name: header::HeaderName) -> &str {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
}

fn write_site(dir: &std::path::Path) {
    std::fs::write(dir.join("index.html"), "<!doctype html><title>SBOT</title>").unwrap();
    std::fs::write(dir.join("nsh.abc123.wasm"), b"\0asm").unwrap();
    std::fs::write(dir.join("app.abc123.js"), "console.log('sbot')").unwrap();
    std::fs::write(dir.join("theme.abc123.css"), "body{background:#0B0C0E}").unwrap();
    std::fs::write(
        dir.join("manifest.webmanifest"),
        r#"{"name":"SBOT 移动端"}"#,
    )
    .unwrap();
    std::fs::create_dir_all(dir.join("browser.abc123")).unwrap();
    std::fs::write(dir.join("browser.abc123").join("values.bin"), b"bin").unwrap();
}

#[tokio::test]
async fn serves_index_and_assets_with_correct_mime() {
    let dir = tempfile::tempdir().expect("tempdir");
    write_site(dir.path());
    let harness = harness(Some(dir.path()));

    for uri in ["/m", "/m/", "/m/index.html"] {
        let (status, headers, body) = get(&harness, uri).await;
        assert_eq!(status, StatusCode::OK, "{uri} should serve the app shell");
        assert!(
            header(&headers, header::CONTENT_TYPE).starts_with("text/html"),
            "{uri} content type is {}",
            header(&headers, header::CONTENT_TYPE)
        );
        assert!(String::from_utf8_lossy(&body).contains("SBOT"));
        let csp = header(&headers, header::CONTENT_SECURITY_POLICY);
        assert!(
            csp.contains("wasm-unsafe-eval"),
            "mobile CSP must allow the wasm runtime: {csp}"
        );
    }

    let (status, headers, _) = get(&harness, "/m/nsh.abc123.wasm").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(header(&headers, header::CONTENT_TYPE), "application/wasm");
    assert!(header(&headers, header::CACHE_CONTROL).contains("immutable"));

    let (status, headers, _) = get(&harness, "/m/app.abc123.js").await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        header(&headers, header::CONTENT_TYPE).starts_with("text/javascript"),
        "js content type is {}",
        header(&headers, header::CONTENT_TYPE)
    );

    let (status, headers, _) = get(&harness, "/m/theme.abc123.css").await;
    assert_eq!(status, StatusCode::OK);
    assert!(header(&headers, header::CONTENT_TYPE).starts_with("text/css"));

    let (status, headers, _) = get(&harness, "/m/manifest.webmanifest").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        header(&headers, header::CONTENT_TYPE),
        "application/manifest+json"
    );

    let (status, headers, _) = get(&harness, "/m/browser.abc123/values.bin").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        header(&headers, header::CONTENT_TYPE),
        "application/octet-stream"
    );
}

#[tokio::test]
async fn rejects_traversal_outside_the_mobile_root() {
    let parent = tempfile::tempdir().expect("tempdir");
    let site = parent.path().join("site");
    std::fs::create_dir_all(&site).unwrap();
    write_site(&site);
    std::fs::write(parent.path().join("secret.txt"), "TOP-SECRET").unwrap();
    let harness = harness(Some(&site));

    for uri in [
        "/m/%2e%2e/secret.txt",
        "/m/..%2fsecret.txt",
        "/m/%2e%2e%2fsecret.txt",
        "/m/../../secret.txt",
    ] {
        let (status, _, body) = get(&harness, uri).await;
        assert!(
            status == StatusCode::BAD_REQUEST || status == StatusCode::NOT_FOUND,
            "{uri} returned {status}"
        );
        assert!(
            !String::from_utf8_lossy(&body).contains("TOP-SECRET"),
            "{uri} leaked a file outside the root"
        );
    }
}

#[tokio::test]
async fn missing_directory_is_503_with_build_hint() {
    let harness = harness(Some(std::path::Path::new("/nonexistent/sbot/mobile-web")));
    let (status, headers, body) = get(&harness, "/m/").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    let text = String::from_utf8_lossy(&body);
    assert!(
        text.contains("build-mobile-web.sh"),
        "503 should name the build script: {text}"
    );
    assert_eq!(header(&headers, header::CACHE_CONTROL), "no-store");
}

#[tokio::test]
async fn unknown_assets_404_and_extensionless_routes_fall_back_to_index() {
    let dir = tempfile::tempdir().expect("tempdir");
    write_site(dir.path());
    let harness = harness(Some(dir.path()));

    let (status, _, _) = get(&harness, "/m/missing.abc123.js").await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, headers, body) = get(&harness, "/m/tasks/task_1").await;
    assert_eq!(status, StatusCode::OK);
    assert!(header(&headers, header::CONTENT_TYPE).starts_with("text/html"));
    assert!(String::from_utf8_lossy(&body).contains("SBOT"));
}
