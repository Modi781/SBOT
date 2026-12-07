//! Local-server integration tests: JSON-RPC roundtrip, error mapping,
//! idempotency-key generation and WebSocket push handling.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::http::header::AUTHORIZATION;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use sbot_client::{ClientConfig, ClientError, EventStream, SbotClient, new_idempotency_key};
use sbot_protocol::params::{TaskCreateParams, TaskSendParams};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use ulid::Ulid;

#[derive(Clone, Debug)]
struct CapturedRequest {
    body: Value,
    authorization: Option<String>,
    content_type: Option<String>,
}

#[derive(Clone, Default)]
struct RpcState {
    requests: Arc<Mutex<Vec<CapturedRequest>>>,
}

fn header_value(headers: &HeaderMap, name: axum::http::HeaderName) -> Option<String> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
}

fn json_response(id: Value, result: Value) -> Response {
    Json(json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result,
    }))
    .into_response()
}

fn error_response(id: Value, code: i64, message: &str, data: Value) -> Response {
    Json(json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message,
            "data": data,
        },
    }))
    .into_response()
}

fn task_create_result() -> Value {
    let task_id = format!("task_{}", Ulid::new());
    let workspace_id = format!("ws_{}", Ulid::new());
    json!({
        "task": {
            "id": task_id,
            "workspace_id": workspace_id,
            "thread_id": null,
            "title": "test task",
            "state": "proposed",
            "mandate": {
                "goal": "test",
                "scope": [],
                "risk_ceiling": "R2",
                "autonomy": "L2",
                "created_by": "test",
                "source": "user",
                "notes": null
            },
            "policy_version": 0,
            "created_at": "2026-12-03T00:00:00Z",
            "ended_at": null
        },
        "run": {
            "id": format!("run_{}", Ulid::new()),
            "task_id": task_id,
            "state": "starting",
            "model": null,
            "started_at": "2026-12-03T00:00:00Z",
            "ended_at": null,
            "report": null
        }
    })
}

async fn rpc_handler(State(state): State<RpcState>, headers: HeaderMap, body: Bytes) -> Response {
    let body: Value = serde_json::from_slice(&body).expect("valid JSON request");
    state.requests.lock().unwrap().push(CapturedRequest {
        body: body.clone(),
        authorization: header_value(&headers, AUTHORIZATION),
        content_type: header_value(&headers, axum::http::header::CONTENT_TYPE),
    });

    let id = body.get("id").cloned().unwrap_or(Value::Null);
    let method = body
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();

    match method {
        "server.health" => json_response(
            id,
            json!({
                "ok": true,
                "version": "0.1.0",
                "protocol_version": 1,
                "uptime_secs": 42
            }),
        ),
        "task.create" => json_response(id, task_create_result()),
        "task.send" => json_response(id, json!({})),
        "diagnostics.export" => json_response(
            id,
            json!({
                "path": "/tmp/sbot-diag.json",
                "bytes": 128,
                "generated_at": "2026-12-03T00:00:00Z",
                "sections": ["build", "store", "engine", "events"],
            }),
        ),
        "privacy.status" => json_response(
            id,
            json!({
                "local_first": true,
                "telemetry": "disabled",
                "telemetry_opt_in_required": true,
                "diagnostics_redacted": true,
                "diagnostics_confirmation": true,
                "data_retention_days": 30,
                "model_data_policy": "only run input",
                "export_targets": ["task.export"],
                "delete_targets": ["task.purge"],
            }),
        ),
        "task.purge" => json_response(
            id,
            json!({
                "task_id": "task_01J8Z9V6R6A0M2N4P6Q8S0T2V0",
                "runs": 1,
                "approvals": 2,
                "artifacts": 3,
                "receipts": 4,
                "events": 5,
                "notifications": 6,
            }),
        ),
        "workspace.export" => json_response(
            id,
            json!({
                "path": "/tmp/ws.json",
                "bytes": 2048,
                "generated_at": "2026-12-04T00:00:00Z",
                "counts": {
                    "tasks": 1,
                    "runs": 2,
                    "approvals": 3,
                    "artifacts": 4,
                    "receipts": 5,
                    "memories": 6,
                    "context_packs": 7,
                    "channels": 8,
                    "threads": 9,
                    "triggers": 10,
                },
            }),
        ),
        "workspace.purge" => json_response(
            id,
            json!({
                "workspace_id": "ws_01J8Z9V6R6A0M2N4P6Q8S0T2V0",
                "name": "Personal",
                "tasks": 1,
                "runs": 2,
                "approvals": 3,
                "artifacts": 4,
                "receipts": 5,
                "memories": 6,
                "context_packs": 7,
                "channels": 8,
                "devices": 9,
                "events": 10,
                "audit_entries": 11,
                "new_default_workspace": null,
            }),
        ),
        "test.fail" => error_response(
            id,
            40301,
            "policy_denied",
            json!({"rule": "deny-prod-shell", "risk": "R3"}),
        ),
        "http.fail" => (StatusCode::INTERNAL_SERVER_ERROR, "internal server error").into_response(),
        "http.rate" => (StatusCode::TOO_MANY_REQUESTS, "slow down").into_response(),
        "slow" => {
            tokio::time::sleep(Duration::from_millis(300)).await;
            json_response(id, json!({}))
        }
        other => error_response(
            id,
            -32601,
            &format!("method not found: {other}"),
            Value::Null,
        ),
    }
}

async fn spawn_rpc_server(state: RpcState) -> String {
    let app = Router::new()
        .route("/rpc", post(rpc_handler))
        .with_state(state);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    format!("http://{address}")
}

fn client_for(base_url: String) -> SbotClient {
    let config = ClientConfig::builder()
        .base_url(base_url)
        .token("test-token")
        .build()
        .unwrap();
    SbotClient::new(config).unwrap()
}

#[tokio::test]
async fn rpc_roundtrip_sends_documented_request_shape() {
    let state = RpcState::default();
    let base_url = spawn_rpc_server(state.clone()).await;
    let client = client_for(base_url);

    let health = client.health().await.unwrap();
    assert!(health.ok);
    assert_eq!(health.version, "0.1.0");

    let requests = state.requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    let captured = &requests[0];
    assert_eq!(captured.body["jsonrpc"], "2.0");
    assert_eq!(captured.body["method"], "server.health");
    assert_eq!(captured.body["params"], json!({}));
    let id = captured.body["id"].as_str().expect("string request id");
    assert!(id.parse::<Ulid>().is_ok(), "request id must be a ULID");
    assert_eq!(captured.authorization.as_deref(), Some("Bearer test-token"));
    assert_eq!(captured.content_type.as_deref(), Some("application/json"));
}

#[tokio::test]
async fn create_and_send_generate_idempotency_keys() {
    let state = RpcState::default();
    let base_url = spawn_rpc_server(state.clone()).await;
    let client = client_for(base_url);

    let created = client
        .create_task(TaskCreateParams {
            workspace_id: None,
            title: "test".into(),
            input: "input".into(),
            device: None,
            required_capabilities: Vec::new(),
            memory_mode: None,
            autonomy: None,
            risk_ceiling: None,
            approval_mode: None,
            idempotency_key: None,
            context_pack_id: None,
            project_id: None,
            model: None,
        })
        .await
        .unwrap();

    let generated = {
        let requests = state.requests.lock().unwrap();
        requests[0].body["params"]["idempotency_key"]
            .as_str()
            .expect("generated idempotency key")
            .to_owned()
    };
    assert!(generated.parse::<Ulid>().is_ok());

    let supplied = new_idempotency_key();
    client
        .create_task(TaskCreateParams {
            workspace_id: None,
            title: "test".into(),
            input: "input".into(),
            device: None,
            required_capabilities: Vec::new(),
            memory_mode: None,
            autonomy: None,
            risk_ceiling: None,
            approval_mode: None,
            idempotency_key: Some(supplied.clone()),
            context_pack_id: None,
            project_id: None,
            model: None,
        })
        .await
        .unwrap();
    {
        let requests = state.requests.lock().unwrap();
        assert_eq!(
            requests[1].body["params"]["idempotency_key"],
            Value::String(supplied)
        );
    }

    client
        .send_task(TaskSendParams {
            task_id: created.task.id,
            message: "follow up".into(),
            idempotency_key: None,
        })
        .await
        .unwrap();
    let requests = state.requests.lock().unwrap();
    let send_key = requests[2].body["params"]["idempotency_key"]
        .as_str()
        .expect("generated send idempotency key");
    assert!(send_key.parse::<Ulid>().is_ok());
}

#[tokio::test]
async fn diagnostics_export_sends_path_and_parses_result() {
    let state = RpcState::default();
    let base_url = spawn_rpc_server(state.clone()).await;
    let client = client_for(base_url);

    let result = client
        .diagnostics_export(sbot_protocol::params::DiagnosticsExportParams {
            workspace_id: None,
            path: "/tmp/sbot-diag.json".to_owned(),
        })
        .await
        .unwrap();
    assert_eq!(result.bytes, 128);
    assert_eq!(result.sections, vec!["build", "store", "engine", "events"]);

    let requests = state.requests.lock().unwrap();
    assert_eq!(requests[0].body["method"], "diagnostics.export");
    assert_eq!(requests[0].body["params"]["path"], "/tmp/sbot-diag.json");
}

#[tokio::test]
async fn privacy_status_and_task_purge_parse_typed_results() {
    let state = RpcState::default();
    let base_url = spawn_rpc_server(state.clone()).await;
    let client = client_for(base_url);

    let status = client.privacy_status().await.unwrap();
    assert!(status.local_first);
    assert_eq!(status.telemetry, "disabled");
    assert_eq!(status.data_retention_days, 30);
    assert_eq!(status.export_targets, vec!["task.export"]);

    let id = "task_01J8Z9V6R6A0M2N4P6Q8S0T2V0";
    let report = client
        .purge_task(sbot_protocol::params::TaskPurgeParams {
            task_id: id.parse().unwrap(),
            confirm: true,
        })
        .await
        .unwrap();
    assert_eq!(report.task_id.to_string(), id);
    assert_eq!(report.events, 5);
    assert_eq!(report.notifications, 6);

    let requests = state.requests.lock().unwrap();
    assert_eq!(requests[0].body["method"], "privacy.status");
    assert_eq!(requests[1].body["method"], "task.purge");
    assert_eq!(requests[1].body["params"]["task_id"], id);
    assert_eq!(requests[1].body["params"]["confirm"], true);
}

#[tokio::test]
async fn workspace_export_and_purge_parse_typed_results() {
    let state = RpcState::default();
    let base_url = spawn_rpc_server(state.clone()).await;
    let client = client_for(base_url);
    let workspace_id: sbot_domain::WorkspaceId = "ws_01J8Z9V6R6A0M2N4P6Q8S0T2V0".parse().unwrap();

    let export = client
        .export_workspace(sbot_protocol::params::WorkspaceExportParams {
            workspace_id,
            path: "/tmp/ws.json".to_owned(),
        })
        .await
        .unwrap();
    assert_eq!(export.path, "/tmp/ws.json");
    assert_eq!(export.bytes, 2048);
    assert_eq!(export.counts.tasks, 1);
    assert_eq!(export.counts.triggers, 10);

    let report = client
        .purge_workspace(sbot_protocol::params::WorkspacePurgeParams {
            workspace_id,
            confirm_name: "Personal".to_owned(),
        })
        .await
        .unwrap();
    assert_eq!(report.workspace_id, workspace_id);
    assert_eq!(report.name, "Personal");
    assert_eq!(report.audit_entries, 11);
    assert_eq!(report.new_default_workspace, None);

    let requests = state.requests.lock().unwrap();
    assert_eq!(requests[0].body["method"], "workspace.export");
    assert_eq!(
        requests[0].body["params"]["workspace_id"],
        workspace_id.to_string()
    );
    assert_eq!(requests[0].body["params"]["path"], "/tmp/ws.json");
    assert_eq!(requests[1].body["method"], "workspace.purge");
    assert_eq!(requests[1].body["params"]["confirm_name"], "Personal");
}

#[tokio::test]
async fn maps_json_rpc_error_fixture_to_typed_error() {
    let state = RpcState::default();
    let base_url = spawn_rpc_server(state).await;
    let client = client_for(base_url);

    let error = client.rpc("test.fail", json!({"x": 1})).await.unwrap_err();
    match error {
        ClientError::Rpc {
            code,
            message,
            data,
        } => {
            assert_eq!(code, 40301);
            assert_eq!(message, "policy_denied");
            assert_eq!(data.unwrap()["rule"], "deny-prod-shell");
        }
        other => panic!("expected Rpc error, got {other:?}"),
    }
}

#[tokio::test]
async fn maps_http_failures_and_timeouts() {
    let state = RpcState::default();
    let base_url = spawn_rpc_server(state).await;
    let client = client_for(base_url);

    let error = client.rpc("http.fail", json!({})).await.unwrap_err();
    assert!(error.is_retryable());
    match error {
        ClientError::Http {
            status: Some(500),
            message,
        } => assert!(message.contains("internal server error")),
        other => panic!("expected HTTP 500, got {other:?}"),
    }

    let error = client.rpc("http.rate", json!({})).await.unwrap_err();
    assert!(error.is_retryable());
    match error {
        ClientError::Http {
            status: Some(429), ..
        } => {}
        other => panic!("expected HTTP 429, got {other:?}"),
    }

    let config = ClientConfig::builder()
        .base_url(client.config().base_url.clone())
        .timeout(Duration::from_millis(50))
        .build()
        .unwrap();
    let short_timeout = SbotClient::new(config).unwrap();
    let error = short_timeout.rpc("slow", json!({})).await.unwrap_err();
    assert!(error.is_retryable());
    assert!(matches!(error, ClientError::Timeout));
}

#[derive(Clone, Default)]
struct WsState {
    subscribe: Arc<Mutex<Option<Value>>>,
    token: Arc<Mutex<Option<String>>>,
    authorization: Arc<Mutex<Option<String>>>,
}

async fn ws_handler(
    State(state): State<WsState>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
    websocket: WebSocketUpgrade,
) -> impl IntoResponse {
    *state.token.lock().unwrap() = query.get("token").cloned();
    *state.authorization.lock().unwrap() = header_value(&headers, AUTHORIZATION);
    websocket.on_upgrade(move |socket| ws_session(state, socket))
}

async fn ws_session(state: WsState, mut socket: WebSocket) {
    let subscribe = socket.recv().await.unwrap().unwrap();
    let Message::Text(subscribe) = subscribe else {
        panic!("expected text sync.subscribe request");
    };
    let subscribe: Value = serde_json::from_str(subscribe.as_str()).unwrap();
    *state.subscribe.lock().unwrap() = Some(subscribe);

    // A heartbeat request with an id must receive a matching response.
    socket
        .send(Message::Text(
            json!({
                "jsonrpc": "2.0",
                "id": "hb-1",
                "method": "heartbeat",
                "params": {}
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
    let reply = socket.recv().await.unwrap().unwrap();
    let Message::Text(reply) = reply else {
        panic!("expected text heartbeat response");
    };
    let reply: Value = serde_json::from_str(reply.as_str()).unwrap();
    assert_eq!(reply["id"], "hb-1");
    assert!(reply.get("result").is_some());

    // A heartbeat push is handled internally; the following event is yielded.
    socket
        .send(Message::Text(
            json!({
                "jsonrpc": "2.0",
                "method": "heartbeat",
                "params": {"latest_seq": 10}
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
    socket
        .send(Message::Text(
            json!({
                "jsonrpc": "2.0",
                "method": "task.updated",
                "params": {
                    "seq": 11,
                    "task_id": format!("task_{}", Ulid::new()),
                    "state": "running",
                    "summary": "ok",
                    "ts": "2026-12-03T00:00:01Z"
                }
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();

    // Keep the connection open until the client closes it.
    let _ = socket.recv().await;
}

async fn spawn_ws_server(state: WsState) -> String {
    let app = Router::new()
        .route("/ws", get(ws_handler))
        .with_state(state);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    format!("http://{address}")
}

#[tokio::test]
async fn websocket_subscribes_streams_push_and_answers_heartbeat() {
    let state = WsState::default();
    let base_url = spawn_ws_server(state.clone()).await;
    let client = client_for(base_url);

    let mut stream = EventStream::connect(&client, 9).await.unwrap();
    let push = stream.next_event(Duration::from_secs(2)).await.unwrap();
    assert_eq!(push.method, "task.updated");
    assert_eq!(push.params["seq"], 11);
    assert_eq!(stream.last_seq(), 11);

    {
        let subscribe = state.subscribe.lock().unwrap().clone().unwrap();
        assert_eq!(subscribe["jsonrpc"], "2.0");
        assert_eq!(subscribe["method"], "sync.subscribe");
        assert_eq!(subscribe["params"]["last_seq"], 9);
        assert!(subscribe["id"].as_str().unwrap().parse::<Ulid>().is_ok());
        assert_eq!(state.token.lock().unwrap().as_deref(), Some("test-token"));
        assert_eq!(
            state.authorization.lock().unwrap().as_deref(),
            Some("Bearer test-token")
        );
    }

    let error = stream
        .next_event(Duration::from_millis(100))
        .await
        .unwrap_err();
    assert!(matches!(error, ClientError::Timeout));

    stream.close().await.unwrap();
}

async fn ws_close_handler(websocket: WebSocketUpgrade) -> impl IntoResponse {
    websocket.on_upgrade(|mut socket| async move {
        let _ = socket.recv().await;
        socket.send(Message::Close(None)).await.ok();
    })
}

#[tokio::test]
async fn websocket_disconnect_is_reported_clearly() {
    let app = Router::new().route("/ws", get(ws_close_handler));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let client = client_for(format!("http://{address}"));
    let mut stream = EventStream::connect(&client, 0).await.unwrap();
    let error = stream.next_event(Duration::from_secs(2)).await.unwrap_err();
    match error {
        ClientError::WebSocket(message) => {
            assert!(
                message.contains("closed"),
                "disconnect error should be explicit: {message}"
            );
        }
        other => panic!("expected WebSocket close error, got {other:?}"),
    }
}
