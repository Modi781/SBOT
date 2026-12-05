//! JSON-RPC tests for `memory.export` / `memory.import`.

use std::net::SocketAddr;
use std::sync::Arc;

use async_trait::async_trait;
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::ConnectInfo;
use axum::http::{HeaderMap, Request as HttpRequest, StatusCode, header};
use chrono::Utc;
use serde_json::{Value, json};
use tower::ServiceExt;

use sbot_domain::{
    ApprovalDecision, ApprovalId, EventEnvelope, Memory, MemoryId, MemoryKind, MemoryScope,
    MemorySource, MemoryState, MemoryTier, Sensitivity, Task, TaskId, Workspace, WorkspaceId,
};
use sbot_engine::{
    ApprovalOutcome, CreateTaskRequest, CreatedTask, EngineApi, EngineError, InboundEvent,
    InboundOutcome, SecondCode, TaskDetail, UndoOutcome, WatchdogSnapshot,
};
use sbot_protocol::app_codes;
use sbot_server::{Server, ServerConfig, ServerState};
use sbot_store::Store;

struct FakeEngine {
    events: tokio::sync::broadcast::Sender<EventEnvelope>,
}

impl FakeEngine {
    fn new() -> Self {
        let (events, _) = tokio::sync::broadcast::channel(16);
        Self { events }
    }
}

fn unused() -> EngineError {
    EngineError::Internal("engine is unused by memory archive RPCs".to_owned())
}

#[async_trait]
impl EngineApi for FakeEngine {
    async fn create_task(&self, _request: CreateTaskRequest) -> Result<CreatedTask, EngineError> {
        Err(unused())
    }

    async fn send_task(&self, _task_id: TaskId, _message: String) -> Result<(), EngineError> {
        Err(unused())
    }

    async fn stop_task(&self, _task_id: TaskId) -> Result<Task, EngineError> {
        Err(unused())
    }

    async fn pause_task(&self, _task_id: TaskId) -> Result<Task, EngineError> {
        Err(unused())
    }

    async fn resume_task(&self, _task_id: TaskId) -> Result<Task, EngineError> {
        Err(unused())
    }

    async fn submit_inbound(&self, _event: InboundEvent) -> Result<InboundOutcome, EngineError> {
        Ok(InboundOutcome {
            accepted: false,
            task_id: None,
            disposition: "ignored".to_owned(),
        })
    }

    async fn respond_approval(
        &self,
        _approval_id: ApprovalId,
        _decision: ApprovalDecision,
        _decided_by: Option<String>,
        _second_code: Option<String>,
    ) -> Result<ApprovalOutcome, EngineError> {
        Err(unused())
    }

    async fn undo_receipt(
        &self,
        _task_id: TaskId,
        _action_index: Option<usize>,
    ) -> Result<UndoOutcome, EngineError> {
        Err(unused())
    }

    async fn approval_second_code(
        &self,
        _approval_id: ApprovalId,
    ) -> Result<SecondCode, EngineError> {
        Err(unused())
    }

    async fn task_detail(&self, _task_id: TaskId) -> Result<TaskDetail, EngineError> {
        Err(unused())
    }

    async fn watchdog_status(&self) -> Result<WatchdogSnapshot, EngineError> {
        Ok(WatchdogSnapshot {
            running: false,
            last_tick_at: None,
            active_runs: 0,
            alerts: Vec::new(),
            config: Default::default(),
            external: None,
        })
    }

    fn subscribe(&self) -> tokio::sync::broadcast::Receiver<EventEnvelope> {
        self.events.subscribe()
    }
}

struct Harness {
    app: Router,
    store: Arc<Store>,
}

async fn harness() -> Harness {
    let store = Arc::new(Store::open_in_memory().expect("in-memory store"));
    let engine = Arc::new(FakeEngine::new());
    let config = ServerConfig::new("127.0.0.1:8787".parse().unwrap(), "test-token");
    let state = Arc::new(ServerState::from_config(store.clone(), engine, &config));
    let app = Server::new(state, config).build_router();
    Harness { app, store }
}

fn rpc_body(method: &str, params: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": format!("test-{method}"),
        "method": method,
        "params": params,
    })
}

async fn rpc_call(
    harness: &Harness,
    body: Value,
    token: Option<&str>,
    remote: Option<SocketAddr>,
) -> (StatusCode, HeaderMap, Value) {
    let mut builder = HttpRequest::builder()
        .method("POST")
        .uri("/rpc")
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(token) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    let mut request = builder
        .body(Body::from(serde_json::to_vec(&body).unwrap()))
        .unwrap();
    if let Some(remote) = remote {
        request.extensions_mut().insert(ConnectInfo(remote));
    }
    let response = harness.app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, headers, value)
}

fn loopback(port: u16) -> Option<SocketAddr> {
    Some(SocketAddr::from(([127, 0, 0, 1], port)))
}

fn remote(port: u16) -> Option<SocketAddr> {
    Some(SocketAddr::from(([203, 0, 113, 9], port)))
}

async fn create_workspace(store: &Store) -> Workspace {
    store
        .create_workspace(Workspace {
            id: WorkspaceId::new(),
            name: "archive-test".to_owned(),
            settings: json!({}),
            created_at: Utc::now(),
        })
        .await
        .expect("workspace")
}

fn memory(
    workspace_id: WorkspaceId,
    title: &str,
    content: &str,
    sensitivity: Sensitivity,
) -> Memory {
    let now = Utc::now();
    Memory {
        id: MemoryId::new(),
        workspace_id,
        project_id: None,
        scope: MemoryScope::Workspace,
        scope_id: workspace_id.to_string(),
        tier: MemoryTier::Semantic,
        kind: MemoryKind::Fact,
        title: title.to_owned(),
        content: content.to_owned(),
        source: MemorySource::User,
        source_ref: Some("conv_archive_test".to_owned()),
        confidence: 0.9,
        sensitivity,
        state: MemoryState::Active,
        pinned: false,
        superseded_by: None,
        valid_from: Some(now),
        valid_to: None,
        created_at: now,
        updated_at: now,
    }
}

#[tokio::test]
async fn export_and_import_round_trip_restores_deleted_memory() {
    let harness = harness().await;
    let workspace = create_workspace(&harness.store).await;

    let kept = memory(
        workspace.id,
        "Kept fact",
        "The report uses USD.",
        Sensitivity::Internal,
    );
    let restored = memory(
        workspace.id,
        "Restored fact",
        "Quarterly reviews happen in March.",
        Sensitivity::Internal,
    );
    let secret = memory(
        workspace.id,
        "Secret fact",
        "Deployment password is hunter2.",
        Sensitivity::Secret,
    );
    for entry in [kept.clone(), restored.clone(), secret] {
        harness.store.insert_memory(entry).await.expect("memory");
    }

    let dir = tempfile::tempdir().expect("tempdir");
    let archive = dir.path().join("memories.sbotmem");
    let archive_path = archive.to_string_lossy().into_owned();

    let (status, _, exported) = rpc_call(
        &harness,
        rpc_body(
            "memory.export",
            json!({"workspace_id": workspace.id, "path": archive_path}),
        ),
        Some("test-token"),
        loopback(6001),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(exported["error"].is_null(), "export failed: {exported}");
    assert!(archive.is_file(), "archive file was not written");
    assert_eq!(exported["result"]["path"], archive_path);
    assert_eq!(exported["result"]["memories"], 2);
    assert_eq!(exported["result"]["skipped_secret"], 1);
    assert_eq!(exported["result"]["manifest"]["format"], "sbotmem");
    assert_eq!(exported["result"]["manifest"]["counts"]["memories"], 2);
    assert_eq!(
        exported["result"]["manifest"]["workspace_id"],
        workspace.id.to_string()
    );

    harness
        .store
        .delete_memory(restored.id)
        .await
        .expect("delete memory");
    let before = harness
        .store
        .list_memories(workspace.id, None)
        .await
        .expect("list memories")
        .len();
    assert_eq!(before, 2);

    // Omitted mode defaults to dry_run and writes nothing.
    let (status, _, dry_run) = rpc_call(
        &harness,
        rpc_body(
            "memory.import",
            json!({"workspace_id": workspace.id, "path": archive_path}),
        ),
        Some("test-token"),
        loopback(6002),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(dry_run["error"].is_null(), "dry run failed: {dry_run}");
    assert_eq!(dry_run["result"]["mode"], "dry_run");
    assert_eq!(dry_run["result"]["read"], 2);
    assert_eq!(dry_run["result"]["inserted"], 1);
    assert_eq!(dry_run["result"]["duplicates"], 1);
    assert_eq!(dry_run["result"]["quarantined"], 1);
    assert_eq!(dry_run["result"]["replaced"], 0);
    let after_dry_run = harness
        .store
        .list_memories(workspace.id, None)
        .await
        .expect("list memories")
        .len();
    assert_eq!(after_dry_run, before, "dry run must not write");

    let (status, _, merged) = rpc_call(
        &harness,
        rpc_body(
            "memory.import",
            json!({
                "workspace_id": workspace.id,
                "path": archive_path,
                "mode": "merge",
                "promote_imported": true,
            }),
        ),
        Some("test-token"),
        loopback(6003),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(merged["error"].is_null(), "merge failed: {merged}");
    assert_eq!(merged["result"]["mode"], "merge");
    assert_eq!(merged["result"]["inserted"], 1);
    assert_eq!(merged["result"]["duplicates"], 1);
    assert_eq!(merged["result"]["quarantined"], 0);
    assert!(merged["result"]["errors"].as_array().unwrap().is_empty());

    let memories = harness
        .store
        .list_memories(workspace.id, None)
        .await
        .expect("list memories");
    assert_eq!(memories.len(), 3);
    let imported = memories
        .iter()
        .find(|entry| entry.source.as_str() == "import")
        .expect("imported memory");
    assert_eq!(imported.content, restored.content);
    assert_eq!(imported.state, MemoryState::Active);
    assert_eq!(imported.sensitivity, Sensitivity::Internal);

    let (status, _, invalid) = rpc_call(
        &harness,
        rpc_body(
            "memory.import",
            json!({
                "workspace_id": workspace.id,
                "path": archive_path,
                "mode": "replace",
            }),
        ),
        Some("test-token"),
        loopback(6004),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(invalid["error"]["code"], app_codes::BAD_PARAMS);
    assert_eq!(invalid["error"]["message"], "invalid_import_mode");
}

#[tokio::test]
async fn archive_methods_are_local_only() {
    let harness = harness().await;

    let (_, _, created) = rpc_call(
        &harness,
        rpc_body("pairing.create", json!({"connection_mode": "quick"})),
        Some("test-token"),
        loopback(6005),
    )
    .await;
    let sid = created["result"]["sid"].as_str().unwrap().to_owned();
    let code = created["result"]["code"].as_str().unwrap().to_owned();

    let (status, _, claimed) = rpc_call(
        &harness,
        rpc_body(
            "pairing.claim",
            json!({"sid": sid, "code": code, "device_name": "Phone", "platform": "web"}),
        ),
        None,
        remote(6006),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let capability = claimed["result"]["token"].as_str().unwrap().to_owned();

    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("remote.sbotmem");
    let path = path.to_string_lossy().into_owned();

    for (method, params) in [
        (
            "memory.export",
            json!({"path": path, "include_secret": true}),
        ),
        (
            "memory.import",
            json!({"path": path, "mode": "merge", "include_secret": true}),
        ),
    ] {
        let (status, _, denied) = rpc_call(
            &harness,
            rpc_body(method, params),
            Some(&capability),
            remote(6007),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(denied["error"]["code"], app_codes::POLICY_DENIED);
        assert_eq!(denied["error"]["message"], "local_only");
    }
}
