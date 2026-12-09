//! Full-stack integration tests: a real store, engine, policy, builtin tools,
//! memory service and server router fronting a scripted mock model provider.
//!
//! These tests drive the control plane exactly like a client would: JSON-RPC
//! over `POST /rpc` through `tower::ServiceExt::oneshot`, with `ConnectInfo`
//! and a bearer token, while the real engine worker executes in the background.

use std::collections::HashSet;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::ConnectInfo;
use axum::http::{Request as HttpRequest, StatusCode, header};
use futures_util::{SinkExt, StreamExt};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::Error as WsError;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::{
    Connector, MaybeTlsStream, WebSocketStream, connect_async, connect_async_tls_with_config,
};
use tower::ServiceExt;

use sbot_engine::{Engine, EngineApi, EngineConfig, EngineDeps};
use sbot_memory::{MemoryPort, MemorySettings, StoreMemoryRepository, StoreMemoryService};
use sbot_model::{Capabilities, CompletionEvent, Gateway, MockProvider, ModelSpec, Role, ToolCall};
use sbot_policy::PolicyEngine;
use sbot_protocol::app_codes;
use sbot_server::{Server, ServerConfig, TlsSettings};
use sbot_store::Store;
use sbot_tools::ToolRegistry;

const TOKEN: &str = "test-token";
const POLL_INTERVAL: Duration = Duration::from_millis(50);

struct Stack {
    app: Router,
    /// Unconsumed listener for tests that need to run the real HTTPS/WSS
    /// server. Most tests drive `app` directly through `oneshot`.
    server: Option<Server>,
    /// Keeps the engine (and its background loops) alive for the test.
    _engine: Arc<Engine>,
    /// Keeps the database alive for the test.
    _store: Arc<Store>,
    /// Keeps the engine workspace directory alive for the test.
    _dir: TempDir,
}

fn test_spec() -> ModelSpec {
    ModelSpec {
        id: "test".to_owned(),
        display_name: "Test".to_owned(),
        context_window: 128_000,
        max_output_tokens: 8_192,
        enabled: true,
        capabilities: Capabilities {
            streaming: true,
            tool_calls: true,
            parallel_tool_calls: false,
            vision: false,
            reasoning: false,
            json_mode: false,
            embeddings: false,
        },
        pricing: None,
        reasoning: None,
    }
}

fn shell_call(id: &str, command: &str) -> ToolCall {
    ToolCall {
        id: id.to_owned(),
        name: "shell.exec".to_owned(),
        arguments: json!({ "command": command }),
    }
}

async fn build_stack(scripts: Vec<Vec<CompletionEvent>>) -> Stack {
    let mut config = ServerConfig::new(SocketAddr::from(([127, 0, 0, 1], 8787)), TOKEN);
    config.model_name = Some("mock/test".to_owned());
    build_stack_with_config(scripts, config).await
}

async fn build_stack_with_config(
    scripts: Vec<Vec<CompletionEvent>>,
    config: ServerConfig,
) -> Stack {
    let dir = TempDir::new().expect("temp workspace");
    let store = Arc::new(Store::open_in_memory().expect("in-memory store"));

    let mut gateway = Gateway::empty();
    gateway.register_provider(Arc::new(MockProvider::scripted(scripts)));
    gateway.register_model("mock", test_spec());
    gateway.set_default_model("mock/test");
    gateway.set_role_model(Role::Worker, "mock/test");
    let gateway = Arc::new(gateway);

    let memory: Arc<dyn MemoryPort> = Arc::new(StoreMemoryService::new(
        Arc::new(StoreMemoryRepository::new(Arc::clone(&store))),
        MemorySettings::default(),
    ));

    let engine = Engine::new(
        EngineDeps {
            store: Arc::clone(&store),

            model_gateway: Arc::new(sbot_engine::ModelGatewayService::empty(store.clone())),
            gateway,
            tools: Arc::new(ToolRegistry::builtin()),
            policy: Arc::new(PolicyEngine::from_default_toml().expect("default policy")),
            memory,
        },
        EngineConfig {
            workspace_root: dir.path().to_path_buf(),
            worker_model: Some("mock/test".to_owned()),
            ..EngineConfig::default()
        },
    );
    engine.start().await.expect("engine start");

    let engine_api: Arc<dyn EngineApi> = engine.clone();
    let server = Server::from_config(Arc::clone(&store), engine_api, config);
    let app = server.build_router();

    Stack {
        app,
        server: Some(server),
        _engine: engine,
        _store: store,
        _dir: dir,
    }
}

/// Issue one authenticated JSON-RPC call from a loopback client and return the
/// raw response envelope.
async fn rpc_raw(stack: &Stack, method: &str, params: Value) -> Value {
    let body = json!({
        "jsonrpc": "2.0",
        "id": format!("full-stack-{method}"),
        "method": method,
        "params": params,
    });
    let mut request = HttpRequest::builder()
        .method("POST")
        .uri("/rpc")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
        .body(Body::from(
            serde_json::to_vec(&body).expect("serialize rpc"),
        ))
        .expect("build request");
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 46000))));

    let response = stack
        .app
        .clone()
        .oneshot(request)
        .await
        .expect("router call");
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "{method} returned an unexpected HTTP status"
    );
    let bytes = to_bytes(response.into_body(), 1024 * 1024)
        .await
        .expect("read body");
    serde_json::from_slice(&bytes).expect("parse rpc response")
}

/// Issue one authenticated JSON-RPC call and return the `result` object,
/// failing on transport or protocol errors.
async fn rpc(stack: &Stack, method: &str, params: Value) -> Value {
    let value = rpc_raw(stack, method, params).await;
    assert!(
        value["error"].is_null(),
        "{method} failed: {}",
        value["error"]
    );
    value["result"].clone()
}

/// Poll `task.get` until the task reaches `target`, bounded by `timeout`.
async fn wait_task_state(stack: &Stack, task_id: &str, target: &str, timeout: Duration) -> Value {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let detail = rpc(stack, "task.get", json!({ "task_id": task_id })).await;
        let state = detail["task"]["state"]
            .as_str()
            .unwrap_or("<missing>")
            .to_owned();
        if state == target {
            return detail;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out after {timeout:?} waiting for task {task_id} to reach \
             '{target}' (currently '{state}')"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Poll `approval.list` until a pending approval for `task_id` is visible.
async fn wait_pending_approval(stack: &Stack, task_id: &str) -> Value {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let listed = rpc(
            stack,
            "approval.list",
            json!({ "state": "pending", "limit": 100 }),
        )
        .await;
        let approvals = listed["approvals"].as_array().cloned().unwrap_or_default();
        if let Some(approval) = approvals
            .iter()
            .find(|approval| approval["task_id"].as_str() == Some(task_id))
        {
            return approval.clone();
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for a pending approval for task {task_id}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

fn event_kinds(since: &Value) -> HashSet<&str> {
    since["events"]
        .as_array()
        .expect("events array")
        .iter()
        .filter_map(|event| event["kind"].as_str())
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn approve_r2_shell_action_end_to_end() {
    let stack = build_stack(vec![
        vec![
            CompletionEvent::ToolCall(shell_call("call_1", "echo full-stack")),
            CompletionEvent::Done,
        ],
        vec![
            CompletionEvent::TextDelta("approved and completed".to_owned()),
            CompletionEvent::Done,
        ],
    ])
    .await;

    let created = rpc(
        &stack,
        "task.create",
        json!({ "title": "full stack approval", "input": "run the command" }),
    )
    .await;
    let task_id = created["task"]["id"]
        .as_str()
        .expect("created task id")
        .to_owned();

    wait_task_state(&stack, &task_id, "waiting_approval", Duration::from_secs(5)).await;

    let approval = wait_pending_approval(&stack, &task_id).await;
    assert_eq!(approval["task_id"].as_str(), Some(task_id.as_str()));
    assert_eq!(approval["action"]["tool"].as_str(), Some("shell.exec"));
    assert_eq!(approval["risk"].as_str(), Some("R2"));
    assert_eq!(approval["state"].as_str(), Some("pending"));
    let approval_id = approval["id"].as_str().expect("approval id").to_owned();

    let responded = rpc(
        &stack,
        "approval.respond",
        json!({
            "approval_id": approval_id,
            "decision": { "kind": "approve" },
            "decided_by": "tester",
        }),
    )
    .await;
    assert_eq!(responded["approval"]["state"].as_str(), Some("approved"));
    assert_eq!(responded["approval"]["decided_by"].as_str(), Some("tester"));

    let detail = wait_task_state(&stack, &task_id, "done", Duration::from_secs(10)).await;

    let summary = detail["runs"]
        .as_array()
        .and_then(|runs| runs.last())
        .and_then(|run| run["report"]["summary"].as_str())
        .unwrap_or_default();
    assert!(
        summary.contains("approved and completed"),
        "task report should carry the model's final answer, got {summary:?}"
    );

    let receipt = rpc(&stack, "receipt.get", json!({ "task_id": task_id })).await;
    let receipt = &receipt["receipt"];
    assert!(!receipt.is_null(), "receipt should exist after the task");
    let actions = receipt["actions"].as_array().expect("receipt actions");
    let shell_actions: Vec<&Value> = actions
        .iter()
        .filter(|action| action["tool"].as_str() == Some("shell.exec"))
        .collect();
    assert_eq!(
        shell_actions.len(),
        1,
        "expected exactly one shell action, got {actions:?}"
    );
    let action = shell_actions[0];
    assert_eq!(action["reversible"], false);
    assert_eq!(action["compensated"], false);
    let action_result = action["result"].as_str().unwrap_or_default();
    assert!(
        action_result.contains("full-stack"),
        "shell receipt result should contain the command output, got {action_result:?}"
    );

    let approved = rpc(
        &stack,
        "approval.list",
        json!({ "state": "approved", "limit": 100 }),
    )
    .await;
    let approved_ids: Vec<&str> = approved["approvals"]
        .as_array()
        .expect("approvals array")
        .iter()
        .filter_map(|approval| approval["id"].as_str())
        .collect();
    assert!(
        approved_ids.contains(&approval_id.as_str()),
        "approval {approval_id} should be persisted as approved"
    );

    let since = rpc(
        &stack,
        "sync.since",
        json!({ "last_seq": 0, "limit": 1000 }),
    )
    .await;
    let kinds = event_kinds(&since);
    for expected in [
        "approval_requested",
        "approval_decided",
        "tool_call_started",
        "tool_call_finished",
        "task_state_changed",
    ] {
        assert!(
            kinds.contains(expected),
            "event log is missing '{expected}'; saw {kinds:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reject_r2_shell_action_blocks_execution() {
    let stack = build_stack(vec![vec![
        CompletionEvent::ToolCall(shell_call("call_1", "echo should-not-run")),
        CompletionEvent::Done,
    ]])
    .await;

    let created = rpc(
        &stack,
        "task.create",
        json!({ "title": "full stack reject", "input": "run the command" }),
    )
    .await;
    let task_id = created["task"]["id"]
        .as_str()
        .expect("created task id")
        .to_owned();

    wait_task_state(&stack, &task_id, "waiting_approval", Duration::from_secs(5)).await;

    let approval = wait_pending_approval(&stack, &task_id).await;
    assert_eq!(approval["action"]["tool"].as_str(), Some("shell.exec"));
    let approval_id = approval["id"].as_str().expect("approval id").to_owned();

    let responded = rpc(
        &stack,
        "approval.respond",
        json!({
            "approval_id": approval_id,
            "decision": { "kind": "reject", "reason": "no" },
            "decided_by": "tester",
        }),
    )
    .await;
    assert_eq!(responded["approval"]["state"].as_str(), Some("rejected"));
    assert_eq!(responded["task"]["state"].as_str(), Some("waiting_input"));

    wait_task_state(&stack, &task_id, "waiting_input", Duration::from_secs(5)).await;

    let rejected = rpc(
        &stack,
        "approval.list",
        json!({ "state": "rejected", "limit": 100 }),
    )
    .await;
    let rejected_ids: Vec<&str> = rejected["approvals"]
        .as_array()
        .expect("approvals array")
        .iter()
        .filter_map(|approval| approval["id"].as_str())
        .collect();
    assert!(
        rejected_ids.contains(&approval_id.as_str()),
        "approval {approval_id} should be persisted as rejected"
    );

    let receipt = rpc(&stack, "receipt.get", json!({ "task_id": task_id })).await;
    let receipt = &receipt["receipt"];
    assert!(!receipt.is_null(), "receipt should exist after the task");
    let actions = receipt["actions"].as_array().expect("receipt actions");
    assert!(
        actions
            .iter()
            .all(|action| action["tool"].as_str() != Some("shell.exec")),
        "a rejected shell action must never be recorded, got {actions:?}"
    );

    let since = rpc(
        &stack,
        "sync.since",
        json!({ "last_seq": 0, "limit": 1000 }),
    )
    .await;
    let kinds = event_kinds(&since);
    assert!(
        !kinds.contains("tool_call_started"),
        "rejected tool must not start; saw {kinds:?}"
    );
    assert!(
        !kinds.contains("tool_call_finished"),
        "rejected tool must not finish; saw {kinds:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn task_create_round_trips_the_model_and_rejects_unknown_models() {
    let stack = build_stack(vec![vec![
        CompletionEvent::TextDelta("done".to_owned()),
        CompletionEvent::Done,
    ]])
    .await;

    let created = rpc(
        &stack,
        "task.create",
        json!({
            "title": "Model override",
            "input": "say hi",
            "model": "mock/test",
        }),
    )
    .await;
    assert_eq!(created["run"]["model"], "mock/test");

    let task_id = created["task"]["id"].as_str().expect("task id").to_owned();
    let detail = rpc(&stack, "task.get", json!({ "task_id": task_id })).await;
    assert_eq!(detail["runs"][0]["model"], "mock/test");

    let before = rpc(&stack, "task.list", json!({})).await["tasks"]
        .as_array()
        .expect("tasks array")
        .len();
    let response = rpc_raw(
        &stack,
        "task.create",
        json!({
            "title": "Bad model",
            "input": "nope",
            "model": "missing/model",
        }),
    )
    .await;
    assert_eq!(response["error"]["code"], app_codes::BAD_PARAMS);
    assert_eq!(response["error"]["message"], "invalid_params");

    let after = rpc(&stack, "task.list", json!({})).await["tasks"]
        .as_array()
        .expect("tasks array")
        .len();
    assert_eq!(after, before, "a rejected model must not create a task");
}

type ClientWs = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// Serve a built router on an ephemeral loopback port for wire-level tests.
async fn serve_router(app: Router) -> (SocketAddr, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind ephemeral test listener");
    let addr = listener.local_addr().expect("ephemeral listener address");
    let handle = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .expect("test control-plane listener");
    });
    (addr, handle)
}

/// Read JSON frames until the response carrying `request_id` arrives, ignoring
/// event pushes and keepalives that share the socket.
async fn ws_response(socket: &mut ClientWs, request_id: &str) -> Value {
    let result = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match socket.next().await {
                Some(Ok(WsMessage::Text(text))) => {
                    let value: Value =
                        serde_json::from_str(text.as_str()).expect("parse ws json frame");
                    if value["id"].as_str() == Some(request_id) {
                        return value;
                    }
                }
                Some(Ok(WsMessage::Ping(_) | WsMessage::Pong(_) | WsMessage::Binary(_))) => {}
                Some(Ok(WsMessage::Close(_))) => {
                    panic!("websocket closed before {request_id} response")
                }
                Some(Ok(_)) => {}
                Some(Err(error)) => panic!("websocket read failed: {error}"),
                None => panic!("websocket ended before {request_id} response"),
            }
        }
    })
    .await;
    match result {
        Ok(value) => value,
        Err(_) => panic!("timed out waiting for websocket response {request_id}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn websocket_roundtrip_and_auth() {
    let stack = build_stack(Vec::new()).await;
    let (addr, server) = serve_router(stack.app.clone()).await;

    let (mut socket, _) = tokio::time::timeout(
        Duration::from_secs(5),
        connect_async(format!("ws://{addr}/ws?token={TOKEN}")),
    )
    .await
    .expect("ws connect timed out")
    .expect("ws handshake with local token");

    socket
        .send(WsMessage::Text(
            json!({
                "jsonrpc": "2.0",
                "id": "hb",
                "method": "heartbeat",
                "params": {},
            })
            .to_string()
            .into(),
        ))
        .await
        .expect("send heartbeat");
    let heartbeat = ws_response(&mut socket, "hb").await;
    assert!(
        heartbeat["result"]["latest_seq"].is_number(),
        "heartbeat result is missing latest_seq: {heartbeat}"
    );

    socket
        .send(WsMessage::Text(
            json!({
                "jsonrpc": "2.0",
                "id": "info",
                "method": "server.info",
                "params": {},
            })
            .to_string()
            .into(),
        ))
        .await
        .expect("send server.info");
    let info = ws_response(&mut socket, "info").await;
    assert!(
        info["result"].get("tunnel_mode").is_some(),
        "server.info must expose tunnel_mode: {info}"
    );
    assert!(
        info["result"].get("tunnel_demo_only").is_some(),
        "server.info must expose tunnel_demo_only: {info}"
    );
    socket.close(None).await.ok();
    drop(socket);

    let bad = tokio::time::timeout(
        Duration::from_secs(5),
        connect_async(format!("ws://{addr}/ws?token=wrong")),
    )
    .await
    .expect("bad-token handshake timed out");
    let error = match bad {
        Ok(_) => panic!("bad token unexpectedly opened a websocket"),
        Err(error) => error,
    };
    match error {
        WsError::Http(response) => {
            assert_eq!(
                response.status().as_u16(),
                401,
                "bad token must be rejected during the handshake"
            );
        }
        other => panic!("expected HTTP 401 for a bad token, got {other:?}"),
    }

    let client = reqwest::Client::builder()
        .no_proxy()
        .build()
        .expect("test http client");
    let events = tokio::time::timeout(
        Duration::from_secs(5),
        client.get(format!("http://{addr}/events")).send(),
    )
    .await
    .expect("GET /events timed out")
    .expect("GET /events failed");
    assert_eq!(
        events.status().as_u16(),
        404,
        "M1-K4 intentionally exposes no SSE endpoint"
    );

    server.abort();
}

/// Test-only certificate verifier for the server's in-memory self-signed
/// certificate. Signature checks still use the ring provider; only the chain
/// and hostname validation are skipped.
#[derive(Debug)]
struct AcceptAnyServerCert(Arc<CryptoProvider>);

impl ServerCertVerifier for AcceptAnyServerCert {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

/// rustls client config that trusts the test server's self-signed certificate.
fn wss_client_config() -> rustls::ClientConfig {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    rustls::ClientConfig::builder_with_provider(Arc::clone(&provider))
        .with_safe_default_protocol_versions()
        .expect("rustls default protocol versions")
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AcceptAnyServerCert(provider)))
        .with_no_client_auth()
}

/// Fetch `/health` over HTTPS, retrying until the TLS listener accepts
/// connections. Reqwest accepts the in-memory self-signed certificate.
async fn wait_https_health(port: u16) -> Value {
    let client = reqwest::Client::builder()
        .danger_accept_invalid_certs(true)
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .build()
        .expect("https test client");
    let url = format!("https://127.0.0.1:{port}/health");

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        match client.get(&url).send().await {
            Ok(response) if response.status() == StatusCode::OK => {
                return response.json::<Value>().await.expect("health json");
            }
            Ok(response) => panic!("HTTPS /health returned {}", response.status()),
            Err(error) => {
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "TLS server never became ready: {error}"
                );
                tokio::time::sleep(POLL_INTERVAL).await;
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tls_https_and_wss_roundtrip() {
    // Reserve an ephemeral port, then release it for the TLS listener. This
    // mirrors how the daemon binds a configured port.
    let port = {
        let listener =
            std::net::TcpListener::bind("127.0.0.1:0").expect("bind ephemeral test port");
        listener
            .local_addr()
            .expect("ephemeral test address")
            .port()
    };

    let mut config = ServerConfig::new(SocketAddr::from(([127, 0, 0, 1], port)), TOKEN);
    config.model_name = Some("mock/test".to_owned());
    config.tls = Some(TlsSettings {
        cert_path: None,
        key_path: None,
        self_signed: true,
    });

    let mut stack = build_stack_with_config(Vec::new(), config).await;
    let server = stack.server.take().expect("unconsumed server handle");
    let server_task = tokio::spawn(async move { server.run().await });

    let health = wait_https_health(port).await;
    assert_eq!(health["ok"], true, "health response: {health}");
    assert!(
        health["protocol_version"].is_number(),
        "health response is missing protocol_version: {health}"
    );

    let wss_url = format!("wss://127.0.0.1:{port}/ws?token={TOKEN}");
    let (mut socket, handshake) = tokio::time::timeout(
        Duration::from_secs(5),
        connect_async_tls_with_config(
            wss_url,
            None,
            false,
            Some(Connector::Rustls(Arc::new(wss_client_config()))),
        ),
    )
    .await
    .expect("WSS connect timed out")
    .expect("WSS handshake with the self-signed certificate");
    assert_eq!(handshake.status().as_u16(), 101);

    socket
        .send(WsMessage::Text(
            json!({
                "jsonrpc": "2.0",
                "id": "wss-hb",
                "method": "heartbeat",
                "params": {},
            })
            .to_string()
            .into(),
        ))
        .await
        .expect("send WSS heartbeat");
    let heartbeat = ws_response(&mut socket, "wss-hb").await;
    assert!(
        heartbeat["result"]["latest_seq"].is_number(),
        "WSS heartbeat result is missing latest_seq: {heartbeat}"
    );

    socket
        .send(WsMessage::Text(
            json!({
                "jsonrpc": "2.0",
                "id": "wss-info",
                "method": "server.info",
                "params": {},
            })
            .to_string()
            .into(),
        ))
        .await
        .expect("send WSS server.info");
    let info = ws_response(&mut socket, "wss-info").await;
    assert_eq!(
        info["result"]["tls"], true,
        "server.info must report TLS on a WSS connection: {info}"
    );
    socket.close(None).await.ok();
    drop(socket);

    let bad = tokio::time::timeout(
        Duration::from_secs(5),
        connect_async_tls_with_config(
            format!("wss://127.0.0.1:{port}/ws?token=wrong"),
            None,
            false,
            Some(Connector::Rustls(Arc::new(wss_client_config()))),
        ),
    )
    .await
    .expect("bad-token WSS handshake timed out");
    match bad {
        Ok(_) => panic!("bad token unexpectedly opened a WSS connection"),
        Err(WsError::Http(response)) => assert_eq!(
            response.status().as_u16(),
            401,
            "bad token must be rejected during the WSS handshake"
        ),
        Err(other) => panic!("expected HTTP 401 for a bad WSS token, got {other:?}"),
    }

    server_task.abort();
    let _ = server_task.await;
}
