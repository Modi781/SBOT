//! Integration tests for the inbound Feishu and generic webhook ingress.
//!
//! These tests drive the real axum router through `tower::ServiceExt::oneshot`
//! with a fake engine that records normalized `InboundEvent` values.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::ConnectInfo;
use axum::http::{HeaderMap, HeaderValue, Request as HttpRequest, StatusCode, header};
use chrono::Utc;
use serde_json::{Value, json};
use tokio::sync::broadcast;
use tower::ServiceExt;

use sbot_channels::{
    HEADER_NONCE, HEADER_SIGNATURE, HEADER_TIMESTAMP, WebhookAdapter, WebhookConfig,
};
use sbot_domain::{ApprovalDecision, ApprovalId, ChannelKind, EventEnvelope, Task, TaskId};
use sbot_engine::{
    ApprovalOutcome, CreateTaskRequest, CreatedTask, EngineApi, EngineError, InboundEvent,
    InboundOutcome, SecondCode, TaskDetail, UndoOutcome, WatchdogSnapshot,
};
use sbot_server::{
    DEFAULT_MAX_BODY_BYTES, Server, ServerConfig, ServerState, WebhookIngressConfig,
};
use sbot_store::Store;

const FEISHU_TOKEN: &str = "feishu-verification-secret";
const GENERIC_SECRET: &str = "generic-hmac-secret";

struct FakeEngine {
    submitted: Mutex<Vec<InboundEvent>>,
    outcome: Mutex<InboundOutcome>,
    fail: AtomicBool,
    events: broadcast::Sender<EventEnvelope>,
}

impl FakeEngine {
    fn new() -> Self {
        let (events, _) = broadcast::channel(16);
        Self {
            submitted: Mutex::new(Vec::new()),
            outcome: Mutex::new(InboundOutcome {
                accepted: true,
                task_id: None,
                disposition: "accepted".to_owned(),
            }),
            fail: AtomicBool::new(false),
            events,
        }
    }

    fn submitted(&self) -> Vec<InboundEvent> {
        self.submitted.lock().expect("submitted lock").clone()
    }

    fn set_outcome(&self, accepted: bool, disposition: &str) {
        *self.outcome.lock().expect("outcome lock") = InboundOutcome {
            accepted,
            task_id: None,
            disposition: disposition.to_owned(),
        };
    }

    fn set_failing(&self) {
        self.fail.store(true, Ordering::SeqCst);
    }
}

#[async_trait]
impl EngineApi for FakeEngine {
    async fn create_task(&self, _request: CreateTaskRequest) -> Result<CreatedTask, EngineError> {
        unimplemented!("webhook tests never create tasks directly")
    }

    async fn send_task(&self, _task_id: TaskId, _message: String) -> Result<(), EngineError> {
        unimplemented!("webhook tests never send task messages")
    }

    async fn stop_task(&self, _task_id: TaskId) -> Result<Task, EngineError> {
        unimplemented!("webhook tests never stop tasks")
    }

    async fn pause_task(&self, _task_id: TaskId) -> Result<Task, EngineError> {
        unimplemented!("webhook tests never pause tasks")
    }

    async fn resume_task(&self, _task_id: TaskId) -> Result<Task, EngineError> {
        unimplemented!("webhook tests never resume tasks")
    }

    async fn submit_inbound(&self, event: InboundEvent) -> Result<InboundOutcome, EngineError> {
        self.submitted.lock().expect("submitted lock").push(event);
        if self.fail.load(Ordering::SeqCst) {
            return Err(EngineError::Internal(
                "engine-detail-should-not-leak".to_owned(),
            ));
        }
        Ok(self.outcome.lock().expect("outcome lock").clone())
    }

    async fn respond_approval(
        &self,
        _approval_id: ApprovalId,
        _decision: ApprovalDecision,
        _decided_by: Option<String>,
        _second_code: Option<String>,
    ) -> Result<ApprovalOutcome, EngineError> {
        unimplemented!("webhook tests never respond to approvals")
    }

    async fn undo_receipt(
        &self,
        _task_id: TaskId,
        _action_index: Option<usize>,
    ) -> Result<UndoOutcome, EngineError> {
        unimplemented!("webhook tests never undo receipts")
    }

    async fn approval_second_code(
        &self,
        _approval_id: ApprovalId,
    ) -> Result<SecondCode, EngineError> {
        unimplemented!("webhook tests never request second codes")
    }

    async fn task_detail(&self, _task_id: TaskId) -> Result<TaskDetail, EngineError> {
        unimplemented!("webhook tests never read task details")
    }

    async fn watchdog_status(&self) -> Result<WatchdogSnapshot, EngineError> {
        unimplemented!("webhook tests never read the watchdog")
    }

    fn subscribe(&self) -> broadcast::Receiver<EventEnvelope> {
        self.events.subscribe()
    }
}

struct Harness {
    app: Router,
    state: Arc<ServerState>,
    engine: Arc<FakeEngine>,
}

fn ingress_config(feishu: Option<&str>, generic: Option<&str>) -> WebhookIngressConfig {
    WebhookIngressConfig {
        feishu_verification_token: feishu.map(str::to_owned),
        feishu_encrypt_key: None,
        generic_hmac_secret: generic.map(str::to_owned),
        max_body_bytes: DEFAULT_MAX_BODY_BYTES,
        enabled: feishu.is_some() || generic.is_some(),
    }
}

fn build_harness(config: WebhookIngressConfig) -> Harness {
    let store = Arc::new(Store::open_in_memory().expect("in-memory store"));
    let engine = Arc::new(FakeEngine::new());
    let server_config = ServerConfig::new("127.0.0.1:0".parse().expect("bind addr"), "test-token");
    let state = Arc::new(ServerState::from_config(
        store,
        engine.clone(),
        &server_config,
    ));
    state.set_webhook_config(config);
    let app = Server::new(state.clone(), server_config).build_router();
    Harness { app, state, engine }
}

fn feishu_harness() -> Harness {
    build_harness(ingress_config(Some(FEISHU_TOKEN), None))
}

fn generic_harness() -> Harness {
    build_harness(ingress_config(None, Some(GENERIC_SECRET)))
}

fn remote(port: u16) -> SocketAddr {
    SocketAddr::from(([198, 51, 100, 10], port))
}

fn json_headers() -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    headers
}

async fn send(
    app: &Router,
    uri: &str,
    headers: HeaderMap,
    body: Vec<u8>,
    remote: SocketAddr,
) -> (StatusCode, String) {
    let mut request = HttpRequest::builder()
        .method("POST")
        .uri(uri)
        .body(Body::from(body))
        .expect("build request");
    *request.headers_mut() = headers;
    request.extensions_mut().insert(ConnectInfo(remote));

    let response = app.clone().oneshot(request).await.expect("router call");
    let status = response.status();
    let bytes = to_bytes(response.into_body(), DEFAULT_MAX_BODY_BYTES)
        .await
        .expect("read body");
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

async fn post_json(
    app: &Router,
    uri: &str,
    value: Value,
    remote: SocketAddr,
) -> (StatusCode, String) {
    send(
        app,
        uri,
        json_headers(),
        serde_json::to_vec(&value).expect("serialize payload"),
        remote,
    )
    .await
}

fn feishu_text_event(token: &str, sender_type: &str, message_type: &str, text: &str) -> Value {
    let content = serde_json::to_string(&json!({ "text": text })).expect("message content");
    json!({
        "schema": "2.0",
        "header": {
            "event_id": "evt_1",
            "event_type": "im.message.receive_v1",
            "create_time": "1700000000000",
            "token": token,
        },
        "event": {
            "sender": {
                "sender_id": { "open_id": "ou_sender" },
                "sender_type": sender_type,
            },
            "message": {
                "message_id": "om_msg_1",
                "chat_id": "oc_chat_1",
                "chat_type": "group",
                "message_type": message_type,
                "content": content,
                "create_time": "1700000000000",
            }
        }
    })
}

fn signed_headers(secret: &str, timestamp: i64, nonce: &str, body: &[u8]) -> HeaderMap {
    let adapter = WebhookAdapter::new(WebhookConfig::new(secret)).expect("test adapter");
    let mut headers = json_headers();
    headers.insert(
        HEADER_TIMESTAMP,
        HeaderValue::from_str(&timestamp.to_string()).expect("timestamp header"),
    );
    headers.insert(
        HEADER_NONCE,
        HeaderValue::from_str(nonce).expect("nonce header"),
    );
    headers.insert(
        HEADER_SIGNATURE,
        HeaderValue::from_str(&adapter.sign(timestamp, nonce, body)).expect("signature header"),
    );
    headers
}

fn generic_body() -> Vec<u8> {
    serde_json::to_vec(&json!({
        "external_id": "evt-1",
        "thread_external_id": "thread-1",
        "actor": "user-1",
        "text": "hello generic",
        "metadata": { "origin": "test" },
    }))
    .expect("generic body")
}

#[tokio::test]
async fn feishu_url_verification_returns_challenge() {
    let harness = feishu_harness();
    let (status, body) = post_json(
        &harness.app,
        "/webhook/feishu",
        json!({
            "type": "url_verification",
            "token": FEISHU_TOKEN,
            "challenge": "challenge-abc",
        }),
        remote(4101),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    let value: Value = serde_json::from_str(&body).expect("challenge response");
    assert_eq!(value, json!({ "challenge": "challenge-abc" }));
    assert!(!body.contains(FEISHU_TOKEN), "token leaked into response");
}

#[tokio::test]
async fn feishu_url_verification_rejects_wrong_token() {
    let harness = feishu_harness();
    let (status, body) = post_json(
        &harness.app,
        "/webhook/feishu",
        json!({
            "type": "url_verification",
            "token": "wrong-token",
            "challenge": "challenge-abc",
        }),
        remote(4102),
    )
    .await;

    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        serde_json::from_str::<Value>(&body).expect("error body")["code"],
        json!(40301)
    );
    assert!(!body.contains(FEISHU_TOKEN), "token leaked into response");
}

#[tokio::test]
async fn feishu_text_event_is_submitted_to_engine() {
    let harness = feishu_harness();
    let (status, body) = post_json(
        &harness.app,
        "/webhook/feishu",
        feishu_text_event(FEISHU_TOKEN, "user", "text", "hello webhook"),
        remote(4103),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        serde_json::from_str::<Value>(&body).expect("response"),
        json!({ "code": 0 })
    );
    assert!(!body.contains(FEISHU_TOKEN), "token leaked into response");

    let submitted = harness.engine.submitted();
    assert_eq!(submitted.len(), 1);
    let event = &submitted[0];
    assert_eq!(event.channel, ChannelKind::Feishu);
    assert!(event.workspace_id.is_none());
    assert_eq!(event.external_id, "om_msg_1");
    assert_eq!(event.thread_external_id, "oc_chat_1");
    assert_eq!(event.actor.as_deref(), Some("ou_sender"));
    assert_eq!(event.text, "hello webhook");
    assert_eq!(event.metadata["source"], json!("feishu"));
    assert_eq!(event.metadata["event_type"], json!("im.message.receive_v1"));
    assert_eq!(event.metadata["message_id"], json!("om_msg_1"));
}

#[tokio::test]
async fn feishu_duplicate_is_acknowledged_as_ignored() {
    let harness = feishu_harness();
    harness.engine.set_outcome(false, "duplicate");

    let (status, body) = post_json(
        &harness.app,
        "/webhook/feishu",
        feishu_text_event(FEISHU_TOKEN, "user", "text", "hello webhook"),
        remote(4104),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    let value: Value = serde_json::from_str(&body).expect("response");
    assert_eq!(value["code"], json!(0));
    assert_eq!(value["ignored"], json!(true));
    assert_eq!(harness.engine.submitted().len(), 1);
}

#[tokio::test]
async fn feishu_ignores_bot_and_non_text_events() {
    let harness = feishu_harness();

    let (status, body) = post_json(
        &harness.app,
        "/webhook/feishu",
        feishu_text_event(FEISHU_TOKEN, "app", "text", "bot message"),
        remote(4105),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        serde_json::from_str::<Value>(&body).expect("response"),
        json!({ "code": 0 })
    );

    let mut image_event = feishu_text_event(FEISHU_TOKEN, "user", "image", "placeholder");
    image_event["event"]["message"]["content"] = json!("{\"image_key\":\"img_1\"}");
    let (status, body) =
        post_json(&harness.app, "/webhook/feishu", image_event, remote(4106)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        serde_json::from_str::<Value>(&body).expect("response"),
        json!({ "code": 0 })
    );

    assert!(
        harness.engine.submitted().is_empty(),
        "ignored events must not reach the engine"
    );
}

#[tokio::test]
async fn feishu_bad_or_missing_token_is_forbidden() {
    let harness = feishu_harness();

    let (status, body) = post_json(
        &harness.app,
        "/webhook/feishu",
        feishu_text_event("bad-token", "user", "text", "hello"),
        remote(4107),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(!body.contains(FEISHU_TOKEN), "token leaked into response");

    let mut missing = feishu_text_event(FEISHU_TOKEN, "user", "text", "hello");
    missing["header"]
        .as_object_mut()
        .expect("header object")
        .remove("token");
    let (status, _) = post_json(&harness.app, "/webhook/feishu", missing, remote(4108)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    assert!(harness.engine.submitted().is_empty());
}

#[tokio::test]
async fn feishu_malformed_json_is_bad_request() {
    let harness = feishu_harness();
    let (status, body) = send(
        &harness.app,
        "/webhook/feishu",
        json_headers(),
        b"not-json".to_vec(),
        remote(4109),
    )
    .await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        serde_json::from_str::<Value>(&body).expect("error body")["msg"],
        json!("invalid_json")
    );
}

#[tokio::test]
async fn feishu_encrypted_callbacks_are_reported_as_unsupported() {
    let harness = feishu_harness();
    let (status, body) = post_json(
        &harness.app,
        "/webhook/feishu",
        json!({ "encrypt": "ciphertext-blob" }),
        remote(4110),
    )
    .await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        serde_json::from_str::<Value>(&body).expect("error body")["msg"],
        json!("encrypted_callbacks_unsupported")
    );
    assert!(harness.engine.submitted().is_empty());
}

#[tokio::test]
async fn feishu_engine_error_is_generic_internal_error() {
    let harness = feishu_harness();
    harness.engine.set_failing();

    let (status, body) = post_json(
        &harness.app,
        "/webhook/feishu",
        feishu_text_event(FEISHU_TOKEN, "user", "text", "hello webhook"),
        remote(4111),
    )
    .await;

    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(
        serde_json::from_str::<Value>(&body).expect("error body")["code"],
        json!(50001)
    );
    assert!(!body.contains("engine-detail-should-not-leak"));
    assert!(!body.contains(FEISHU_TOKEN), "token leaked into response");
}

#[tokio::test]
async fn generic_webhook_with_valid_signature_reaches_engine() {
    let harness = generic_harness();
    let body = generic_body();
    let timestamp = Utc::now().timestamp();
    let headers = signed_headers(GENERIC_SECRET, timestamp, "nonce-valid", &body);

    let (status, response) = send(
        &harness.app,
        "/webhook/generic",
        headers,
        body,
        remote(4201),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        serde_json::from_str::<Value>(&response).expect("response"),
        json!({ "ok": true, "ignored": false })
    );
    assert!(
        !response.contains(GENERIC_SECRET),
        "secret leaked into response"
    );

    let submitted = harness.engine.submitted();
    assert_eq!(submitted.len(), 1);
    let event = &submitted[0];
    assert_eq!(event.channel, ChannelKind::Webhook);
    assert_eq!(event.external_id, "evt-1");
    assert_eq!(event.thread_external_id, "thread-1");
    assert_eq!(event.actor.as_deref(), Some("user-1"));
    assert_eq!(event.text, "hello generic");
    assert_eq!(event.metadata["origin"], json!("test"));
    assert_eq!(event.metadata["source"], json!("webhook"));
}

#[tokio::test]
async fn generic_webhook_duplicate_is_acknowledged() {
    let harness = generic_harness();
    harness.engine.set_outcome(false, "duplicate");
    let body = generic_body();
    let timestamp = Utc::now().timestamp();
    let headers = signed_headers(GENERIC_SECRET, timestamp, "nonce-duplicate", &body);

    let (status, response) = send(
        &harness.app,
        "/webhook/generic",
        headers,
        body,
        remote(4202),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        serde_json::from_str::<Value>(&response).expect("response"),
        json!({ "ok": true, "ignored": true })
    );
    assert_eq!(harness.engine.submitted().len(), 1);
}

#[tokio::test]
async fn generic_webhook_rejects_invalid_signature() {
    let harness = generic_harness();
    let body = generic_body();
    let timestamp = Utc::now().timestamp();
    let mut headers = signed_headers(GENERIC_SECRET, timestamp, "nonce-bad-sig", &body);
    headers.insert(
        HEADER_SIGNATURE,
        HeaderValue::from_str(&"0".repeat(64)).expect("bad signature header"),
    );

    let (status, response) = send(
        &harness.app,
        "/webhook/generic",
        headers,
        body,
        remote(4203),
    )
    .await;

    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        serde_json::from_str::<Value>(&response).expect("error body")["code"],
        json!(40101)
    );
    assert!(
        !response.contains(GENERIC_SECRET),
        "secret leaked into response"
    );
    assert!(harness.engine.submitted().is_empty());
}

#[tokio::test]
async fn generic_webhook_rejects_stale_timestamp() {
    let harness = generic_harness();
    let body = generic_body();
    let stale = Utc::now().timestamp() - 301;
    let headers = signed_headers(GENERIC_SECRET, stale, "nonce-stale", &body);

    let (status, response) = send(
        &harness.app,
        "/webhook/generic",
        headers,
        body,
        remote(4204),
    )
    .await;

    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        serde_json::from_str::<Value>(&response).expect("error body")["msg"],
        json!("stale_request")
    );
    assert!(harness.engine.submitted().is_empty());
}

#[tokio::test]
async fn generic_webhook_rejects_replayed_nonce() {
    let harness = generic_harness();
    let body = generic_body();
    let timestamp = Utc::now().timestamp();
    let headers = signed_headers(GENERIC_SECRET, timestamp, "nonce-replay", &body);

    let (status, _) = send(
        &harness.app,
        "/webhook/generic",
        headers.clone(),
        body.clone(),
        remote(4205),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, response) = send(
        &harness.app,
        "/webhook/generic",
        headers,
        body,
        remote(4206),
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(
        serde_json::from_str::<Value>(&response).expect("error body")["msg"],
        json!("replay_detected")
    );
    assert_eq!(harness.engine.submitted().len(), 1);
}

#[tokio::test]
async fn unconfigured_ingress_returns_not_found() {
    let harness = build_harness(WebhookIngressConfig {
        enabled: true,
        ..ingress_config(None, None)
    });

    let (status, _) = post_json(
        &harness.app,
        "/webhook/feishu",
        json!({ "type": "url_verification", "token": "x", "challenge": "y" }),
        remote(4301),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let body = generic_body();
    let timestamp = Utc::now().timestamp();
    let headers = signed_headers("any-secret", timestamp, "nonce-unconfigured", &body);
    let (status, _) = send(
        &harness.app,
        "/webhook/generic",
        headers,
        body,
        remote(4302),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn set_webhook_config_enables_ingress_after_construction() {
    let harness = build_harness(ingress_config(None, None));

    let (status, _) = post_json(
        &harness.app,
        "/webhook/feishu",
        json!({
            "type": "url_verification",
            "token": FEISHU_TOKEN,
            "challenge": "late-challenge",
        }),
        remote(4303),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    harness
        .state
        .set_webhook_config(ingress_config(Some(FEISHU_TOKEN), None));
    assert_eq!(
        harness
            .state
            .webhook_config()
            .feishu_verification_token
            .as_deref(),
        Some(FEISHU_TOKEN)
    );

    let (status, body) = post_json(
        &harness.app,
        "/webhook/feishu",
        json!({
            "type": "url_verification",
            "token": FEISHU_TOKEN,
            "challenge": "late-challenge",
        }),
        remote(4304),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        serde_json::from_str::<Value>(&body).expect("challenge response"),
        json!({ "challenge": "late-challenge" })
    );
}

#[tokio::test]
async fn webhook_requires_json_content_type() {
    let harness = generic_harness();
    let (status, _) = send(
        &harness.app,
        "/webhook/generic",
        HeaderMap::new(),
        generic_body(),
        remote(4401),
    )
    .await;
    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);

    let mut headers = HeaderMap::new();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain"));
    let (status, _) = send(
        &harness.app,
        "/webhook/generic",
        headers,
        generic_body(),
        remote(4402),
    )
    .await;
    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
}

#[tokio::test]
async fn webhook_body_limit_is_enforced() {
    let harness = build_harness(WebhookIngressConfig {
        max_body_bytes: 32,
        ..ingress_config(Some(FEISHU_TOKEN), None)
    });

    let (status, _) = post_json(
        &harness.app,
        "/webhook/feishu",
        json!({
            "type": "url_verification",
            "token": FEISHU_TOKEN,
            "challenge": "a-challenge-that-does-not-fit",
        }),
        remote(4501),
    )
    .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    assert!(harness.engine.submitted().is_empty());
}

#[tokio::test]
async fn webhook_rate_limits_per_source_ip() {
    let harness = build_harness(ingress_config(None, None));
    let body = serde_json::to_vec(&json!({})).expect("body");
    let address = remote(4601);

    for _ in 0..60 {
        let (status, _) = send(
            &harness.app,
            "/webhook/generic",
            json_headers(),
            body.clone(),
            address,
        )
        .await;
        assert_ne!(status, StatusCode::TOO_MANY_REQUESTS);
    }

    let (status, response) = send(
        &harness.app,
        "/webhook/generic",
        json_headers(),
        body,
        address,
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(
        serde_json::from_str::<Value>(&response).expect("error body")["code"],
        json!(42901)
    );
}
