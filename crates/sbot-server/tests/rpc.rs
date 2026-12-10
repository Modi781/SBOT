//! End-to-end tests for the control-plane HTTP and JSON-RPC surface.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::ConnectInfo;
use axum::http::{HeaderMap, Request as HttpRequest, StatusCode, header};
use chrono::{Duration as ChronoDuration, Utc};
use serde_json::{Value, json};
use tower::ServiceExt;

use sbot_domain::{
    ActionRequest, Approval, ApprovalDecision, ApprovalId, ApprovalState, AutonomyLevel, Channel,
    ChannelId, ChannelKind, ContextPack, ContextPackId, ContextPackState, Device, DeviceId,
    DeviceStatus, Mandate, MemoryId, Notification, NotificationCategory, NotificationId,
    NotificationState, Priority, RiskLevel, Run, RunState, Task, TaskId, TaskState, UndoState,
    Workspace, WorkspaceId,
};
use sbot_engine::{
    ApprovalOutcome, CreateTaskRequest, CreatedTask, EngineApi, EngineError, EngineMetricsSnapshot,
    InboundEvent, InboundOutcome, ModelProbe, ModelRoleView, SecondCode, TaskDetail, UndoOutcome,
    WatchdogConfigView, WatchdogSnapshot,
};
use sbot_protocol::{INVALID_PARAMS, METHOD_NOT_FOUND, app_codes};
use sbot_server::{Server, ServerConfig, ServerState, session_token_for};
use sbot_store::Store;

struct FakeEngine {
    store: Arc<Store>,
    events: tokio::sync::broadcast::Sender<sbot_domain::EventEnvelope>,
    calls: Mutex<Vec<String>>,
    decisions: Mutex<Vec<(ApprovalId, ApprovalDecision)>>,
}

impl FakeEngine {
    fn new(store: Arc<Store>) -> Self {
        let (events, _) = tokio::sync::broadcast::channel(64);
        Self {
            store,
            events,
            calls: Mutex::new(Vec::new()),
            decisions: Mutex::new(Vec::new()),
        }
    }

    fn record(&self, method: &str) {
        self.calls
            .lock()
            .expect("calls lock")
            .push(method.to_owned());
    }

    fn called(&self, method: &str) -> bool {
        self.calls
            .lock()
            .expect("calls lock")
            .iter()
            .any(|call| call == method)
    }

    fn decision_for(&self, approval_id: ApprovalId) -> Option<ApprovalDecision> {
        self.decisions
            .lock()
            .expect("decisions lock")
            .iter()
            .find(|(id, _)| *id == approval_id)
            .map(|(_, decision)| decision.clone())
    }

    fn store_error(error: sbot_store::StoreError) -> EngineError {
        EngineError::Store(error.to_string())
    }
}

#[async_trait]
impl EngineApi for FakeEngine {
    async fn create_task(&self, request: CreateTaskRequest) -> Result<CreatedTask, EngineError> {
        self.record("create_task");
        let workspace_id = match request.workspace_id {
            Some(workspace_id) => workspace_id,
            None => {
                self.store
                    .get_or_create_default_workspace()
                    .await
                    .map_err(Self::store_error)?
                    .id
            }
        };
        let mut mandate = Mandate::for_task(request.input, "test");
        mandate.risk_ceiling = request.risk_ceiling.unwrap_or(RiskLevel::R2);
        mandate.autonomy = request.autonomy.unwrap_or(AutonomyLevel::L2);
        let task = Task {
            id: TaskId::new(),
            workspace_id,
            thread_id: request.thread_id,
            title: request.title,
            state: TaskState::Running,
            mandate,
            policy_version: 1,
            device_id: None,
            project_id: request.project_id,
            skill_id: request.skill_id,
            bot_id: None,
            memory_mode: Default::default(),
            created_at: Utc::now(),
            ended_at: None,
        };
        let run = Run {
            id: sbot_domain::RunId::new(),
            task_id: task.id,
            state: RunState::Running,
            model: Some("fake-model".to_owned()),
            started_at: Utc::now(),
            ended_at: None,
            report: None,
        };
        let (task, run) = self
            .store
            .create_task_with_run(task, run)
            .await
            .map_err(Self::store_error)?;
        Ok(CreatedTask { task, run })
    }

    async fn send_task(&self, _task_id: TaskId, _message: String) -> Result<(), EngineError> {
        self.record("send_task");
        Ok(())
    }

    async fn stop_task(&self, task_id: TaskId) -> Result<Task, EngineError> {
        self.record("stop_task");
        self.store
            .update_task_state(task_id, TaskState::Cancelled, Some("stopped by test"))
            .await
            .map_err(Self::store_error)
    }

    async fn pause_task(&self, task_id: TaskId) -> Result<Task, EngineError> {
        self.record("pause_task");
        self.store
            .update_task_state(task_id, TaskState::Paused, Some("paused by test"))
            .await
            .map_err(Self::store_error)
    }

    async fn resume_task(&self, task_id: TaskId) -> Result<Task, EngineError> {
        self.record("resume_task");
        self.store
            .update_task_state(task_id, TaskState::Running, Some("resumed by test"))
            .await
            .map_err(Self::store_error)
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
        approval_id: ApprovalId,
        decision: ApprovalDecision,
        decided_by: Option<String>,
        second_code: Option<String>,
    ) -> Result<ApprovalOutcome, EngineError> {
        self.record("respond_approval");
        let state = match decision {
            ApprovalDecision::Approve | ApprovalDecision::ModifyApprove { .. } => {
                ApprovalState::Approved
            }
            ApprovalDecision::Reject { .. } => ApprovalState::Rejected,
        };
        let approval = self
            .store
            .decide_approval(
                approval_id,
                state,
                Some(decision.clone()),
                decided_by.as_deref().unwrap_or("test"),
                second_code.is_some(),
            )
            .await
            .map_err(Self::store_error)?;
        self.decisions
            .lock()
            .expect("decisions lock")
            .push((approval_id, decision));
        let task = self
            .store
            .get_task(approval.task_id)
            .await
            .map_err(Self::store_error)?
            .ok_or_else(|| EngineError::NotFound(format!("task {}", approval.task_id)))?;
        let run = self
            .store
            .list_runs(task.id)
            .await
            .map_err(Self::store_error)?
            .into_iter()
            .next()
            .ok_or_else(|| EngineError::NotFound(format!("run for task {}", task.id)))?;
        Ok(ApprovalOutcome {
            approval,
            task,
            run,
        })
    }

    async fn undo_receipt(
        &self,
        task_id: TaskId,
        _action_index: Option<usize>,
    ) -> Result<UndoOutcome, EngineError> {
        self.record("undo_receipt");
        let receipt = self
            .store
            .set_receipt_undo(task_id, UndoState::Undone, Some(Utc::now()))
            .await
            .map_err(Self::store_error)?;
        let undone = receipt.actions.len();
        Ok(UndoOutcome {
            receipt,
            undone,
            failures: Vec::new(),
        })
    }

    async fn approval_second_code(
        &self,
        _approval_id: ApprovalId,
    ) -> Result<SecondCode, EngineError> {
        Ok(SecondCode {
            code: "123456".to_owned(),
            expires_at: Utc::now() + ChronoDuration::minutes(5),
        })
    }

    async fn task_detail(&self, task_id: TaskId) -> Result<TaskDetail, EngineError> {
        self.record("task_detail");
        let task = self
            .store
            .get_task(task_id)
            .await
            .map_err(Self::store_error)?
            .ok_or_else(|| EngineError::NotFound(format!("task {task_id}")))?;
        let runs = self
            .store
            .list_runs(task.id)
            .await
            .map_err(Self::store_error)?;
        let artifacts = self
            .store
            .list_artifacts(task.id)
            .await
            .map_err(Self::store_error)?;
        let approvals = self
            .store
            .list_approvals(task.workspace_id, None)
            .await
            .map_err(Self::store_error)?
            .into_iter()
            .filter(|approval| approval.task_id == task.id)
            .collect();
        let receipt = self
            .store
            .get_receipt(task.id)
            .await
            .map_err(Self::store_error)?;
        let events = self
            .store
            .events_since(task.workspace_id, 0, 200)
            .await
            .map_err(Self::store_error)?;
        Ok(TaskDetail {
            task,
            runs,
            artifacts,
            approvals,
            receipt,
            events,
        })
    }

    async fn task_trace(&self, task_id: TaskId) -> Result<sbot_engine::TaskTrace, EngineError> {
        self.record("task_trace");
        let detail = self.task_detail(task_id).await?;
        Ok(sbot_engine::build_task_trace(
            &detail.task,
            &detail.runs,
            &detail.events,
            &detail.approvals,
            detail.receipt.as_ref(),
        ))
    }

    async fn resume_device_tasks(
        &self,
        _device_id: sbot_domain::DeviceId,
    ) -> Result<Vec<TaskId>, EngineError> {
        self.record("resume_device_tasks");
        Ok(Vec::new())
    }

    async fn policy_preview(
        &self,
        request: sbot_engine::PolicyPreviewRequest,
    ) -> Result<sbot_engine::PolicyPreview, EngineError> {
        self.record("policy_preview");
        Ok(sbot_engine::PolicyPreview {
            decision: if request.risk >= RiskLevel::R2 {
                "ask".to_owned()
            } else {
                "allow".to_owned()
            },
            rule_id: "test.rule".to_owned(),
            reason: Some(format!("synthetic preview for {}", request.tool)),
            ttl_secs: Some(60),
        })
    }

    async fn metrics_snapshot(&self) -> EngineMetricsSnapshot {
        EngineMetricsSnapshot {
            runs_started: 3,
            runs_completed: 2,
            runs_failed: 1,
            tool_calls: 5,
            model_errors: 1,
            approvals_requested: 2,
            approvals_approved: 1,
            approvals_rejected: 1,
            tokens_input: 100,
            tokens_output: 50,
            cost_micros: 1_234,
            ..EngineMetricsSnapshot::default()
        }
    }

    fn model_roles(&self) -> Vec<ModelRoleView> {
        vec![
            ModelRoleView {
                role: "default".to_owned(),
                model: Some("fake-model".to_owned()),
            },
            ModelRoleView {
                role: "worker".to_owned(),
                model: Some("fake-model".to_owned()),
            },
        ]
    }

    async fn test_model(&self) -> Result<ModelProbe, EngineError> {
        self.record("test_model");
        Ok(ModelProbe {
            ok: true,
            model: Some("fake-model".to_owned()),
            latency_ms: 4,
            detail: "reply: OK".to_owned(),
        })
    }

    async fn watchdog_status(&self) -> Result<WatchdogSnapshot, EngineError> {
        Ok(WatchdogSnapshot {
            running: true,
            last_tick_at: Some(Utc::now()),
            active_runs: 1,
            alerts: vec![json!({"kind": "test"})],
            external: None,
            config: WatchdogConfigView {
                no_progress_secs: 300,
                prompt_secs: 60,
                restart_secs: 180,
                terminate_secs: 240,
                long_task_grace_secs: 900,
                loop_repeat_threshold: 5,
                error_threshold: 3,
                backlog_threshold: 64,
                provider_error_threshold: 5,
                long_task_tools: vec!["browser.navigate".to_owned(), "pty.exec".to_owned()],
            },
        })
    }

    async fn diagnose_task(&self, task_id: TaskId) -> Result<sbot_engine::Diagnosis, EngineError> {
        self.record("diagnose_task");
        let task = self
            .store
            .get_task(task_id)
            .await
            .map_err(Self::store_error)?
            .ok_or_else(|| EngineError::NotFound(format!("task {task_id}")))?;
        Ok(sbot_engine::Diagnosis {
            task_id,
            state: task.state,
            generated_by: "rules".to_owned(),
            model: None,
            summary: format!("Task \"{}\" is running.", task.title),
            facts: vec!["trace: 0 tools, 0 approvals".to_owned()],
            suggested_actions: vec![
                "Wait if the current tool is declared long-running.".to_owned(),
            ],
        })
    }

    fn subscribe(&self) -> tokio::sync::broadcast::Receiver<sbot_domain::EventEnvelope> {
        self.events.subscribe()
    }
}

struct Harness {
    app: Router,
    store: Arc<Store>,
    engine: Arc<FakeEngine>,
    state: Arc<ServerState>,
}

async fn harness() -> Harness {
    harness_with_loopback(false).await
}

async fn harness_with_loopback(allow_loopback: bool) -> Harness {
    let store = Arc::new(Store::open_in_memory().expect("in-memory store"));
    store
        .get_or_create_default_workspace()
        .await
        .expect("default workspace");
    let engine = Arc::new(FakeEngine::new(store.clone()));
    let mut config = ServerConfig::new("127.0.0.1:8787".parse().unwrap(), "test-token");
    config.model_name = Some("fake-model".to_owned());
    config.allow_loopback_without_token = allow_loopback;
    let state = Arc::new(ServerState::from_config(
        store.clone(),
        engine.clone(),
        &config,
    ));
    let app = Server::new(state.clone(), config).build_router();
    Harness {
        app,
        store,
        engine,
        state,
    }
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

async fn get_call(
    harness: &Harness,
    uri: &str,
    remote: Option<SocketAddr>,
) -> (StatusCode, HeaderMap, String) {
    get_call_with_token(harness, uri, None, remote).await
}

async fn get_call_with_token(
    harness: &Harness,
    uri: &str,
    token: Option<&str>,
    remote: Option<SocketAddr>,
) -> (StatusCode, HeaderMap, String) {
    let mut builder = HttpRequest::builder().method("GET").uri(uri);
    if let Some(token) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    let mut request = builder.body(Body::empty()).unwrap();
    if let Some(remote) = remote {
        request.extensions_mut().insert(ConnectInfo(remote));
    }
    let response = harness.app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    (
        status,
        headers,
        String::from_utf8_lossy(&bytes).into_owned(),
    )
}

fn remote_addr(port: u16) -> SocketAddr {
    SocketAddr::from(([203, 0, 113, 9], port))
}

#[tokio::test]
async fn rpc_rate_limit_returns_429() {
    let harness = harness().await;
    // Key the limiter on one stable token; the 600/min budget is shared by
    // RPC and WS and is enforced before authentication.
    let loopback = Some(SocketAddr::from(([127, 0, 0, 1], 5099)));

    for index in 0..600 {
        let mut body = rpc_body("server.info", json!({}));
        body["id"] = json!(format!("rate-limit-{index}"));
        let (status, _, response) = rpc_call(&harness, body, Some("test-token"), loopback).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "request {index} should be within the 600/min budget"
        );
        assert!(
            response["error"].is_null(),
            "request {index} failed unexpectedly: {}",
            response["error"]
        );
    }

    let (status, _, response) = rpc_call(
        &harness,
        rpc_body("server.info", json!({})),
        Some("test-token"),
        loopback,
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(response["error"]["code"], app_codes::RATE_LIMITED);
    assert_eq!(response["error"]["message"], "rate_limited");
}

#[tokio::test]
async fn unpaired_non_loopback_request_is_rejected() {
    let harness = harness().await;
    let (status, _, body) = rpc_call(
        &harness,
        rpc_body("workspace.list", json!({})),
        None,
        Some(remote_addr(5001)),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"]["code"], 40101);
    assert_eq!(body["error"]["message"], "unauthenticated");
}

#[tokio::test]
async fn local_token_lists_workspaces() {
    let harness = harness().await;
    let (status, headers, body) = rpc_call(
        &harness,
        rpc_body("workspace.list", json!({})),
        Some("test-token"),
        Some(SocketAddr::from(([127, 0, 0, 1], 5002))),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers
            .get(header::CACHE_CONTROL)
            .and_then(|value| value.to_str().ok()),
        Some("no-store")
    );
    let workspaces = body["result"]["workspaces"].as_array().unwrap();
    assert_eq!(workspaces.len(), 1);
}

#[tokio::test]
async fn pairing_qr_is_public_until_the_session_is_claimed() {
    let harness = harness().await;

    let (status, _, created) = rpc_call(
        &harness,
        rpc_body("pairing.create", json!({"connection_mode": "quick"})),
        Some("test-token"),
        Some(SocketAddr::from(([127, 0, 0, 1], 5002))),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let sid = created["result"]["sid"].as_str().unwrap().to_owned();
    let code = created["result"]["code"].as_str().unwrap().to_owned();

    // The desktop renders the QR through an <Image>, which cannot attach the
    // local token; the endpoint is public but only exists for live sessions.
    let (status, headers, body) = get_call(
        &harness,
        &format!("/api/pairing/{sid}/qr.svg"),
        Some(remote_addr(5003)),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("image/svg+xml; charset=utf-8")
    );
    assert!(body.contains("<svg"));

    let (status, _, _) = rpc_call(
        &harness,
        rpc_body(
            "pairing.claim",
            json!({
                "sid": sid,
                "code": code,
                "device_name": "QR test phone",
                "platform": "web",
            }),
        ),
        None,
        Some(remote_addr(5004)),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, _, _) = get_call(
        &harness,
        &format!("/api/pairing/{sid}/qr.svg"),
        Some(remote_addr(5005)),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn pairing_grants_remote_read_but_not_local_only_methods() {
    let harness = harness().await;

    let (status, _, created) = rpc_call(
        &harness,
        rpc_body("pairing.create", json!({"connection_mode": "quick"})),
        Some("test-token"),
        Some(SocketAddr::from(([127, 0, 0, 1], 5003))),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let sid = created["result"]["sid"].as_str().unwrap().to_owned();
    let code = created["result"]["code"].as_str().unwrap().to_owned();
    assert_eq!(code.len(), 6);
    assert!(
        created["result"]["endpoint"]
            .as_str()
            .unwrap()
            .starts_with("http://")
    );

    // The claim is public: no local token, non-loopback remote.
    let (status, _, claimed) = rpc_call(
        &harness,
        rpc_body(
            "pairing.claim",
            json!({
                "sid": sid,
                "code": code,
                "device_name": "Test phone",
                "platform": "web",
            }),
        ),
        None,
        Some(remote_addr(5004)),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let capability = claimed["result"]["token"].as_str().unwrap().to_owned();
    assert!(claimed["result"]["workspace_id"].as_str().is_some());

    let (status, _, listed) = rpc_call(
        &harness,
        rpc_body("task.list", json!({})),
        Some(&capability),
        Some(remote_addr(5005)),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(listed["result"]["tasks"].is_array());

    let (status, _, revoked) = rpc_call(
        &harness,
        rpc_body("pairing.revoke", json!({"sid": sid})),
        Some(&capability),
        Some(remote_addr(5006)),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(revoked["error"]["code"], 40301);
    assert_eq!(revoked["error"]["message"], "local_only");

    let (status, _, settings) = rpc_call(
        &harness,
        rpc_body("settings.update", json!({"settings": {"theme": "dark"}})),
        Some(&capability),
        Some(remote_addr(5007)),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(settings["error"]["code"], 40301);
    assert_eq!(settings["error"]["message"], "local_only");
}

#[tokio::test]
async fn paired_token_is_bound_to_workspace() {
    let harness = harness().await;
    let default_workspace = harness
        .store
        .get_or_create_default_workspace()
        .await
        .expect("default workspace");
    let second = harness
        .store
        .create_workspace(Workspace {
            id: WorkspaceId::new(),
            name: "Second".to_owned(),
            settings: json!({}),
            created_at: Utc::now(),
        })
        .await
        .expect("second workspace");

    let loopback = Some(SocketAddr::from(([127, 0, 0, 1], 5030)));
    let (status, _, created) = rpc_call(
        &harness,
        rpc_body(
            "pairing.create",
            json!({
                "connection_mode": "quick",
                "workspace_id": second.id.to_string(),
            }),
        ),
        Some("test-token"),
        loopback,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(created["result"]["workspace_id"], second.id.to_string());
    assert_eq!(created["result"]["max_risk"], "R2");

    let sid = created["result"]["sid"].as_str().unwrap().to_owned();
    let code = created["result"]["code"].as_str().unwrap().to_owned();
    let (status, _, claimed) = rpc_call(
        &harness,
        rpc_body("pairing.claim", json!({"sid": sid, "code": code})),
        None,
        Some(remote_addr(5031)),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(claimed["result"]["workspace_id"], second.id.to_string());
    assert_eq!(claimed["result"]["max_risk"], "R2");
    let token = claimed["result"]["token"].as_str().unwrap().to_owned();

    // No workspace in the request: the dispatcher injects the bound one.
    let (status, _, listed) = rpc_call(
        &harness,
        rpc_body("task.list", json!({})),
        Some(&token),
        Some(remote_addr(5032)),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(listed["result"]["tasks"].is_array());

    // Another workspace is denied even though the method itself is readable.
    let (status, _, denied) = rpc_call(
        &harness,
        rpc_body(
            "task.list",
            json!({"workspace_id": default_workspace.id.to_string()}),
        ),
        Some(&token),
        Some(remote_addr(5033)),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(denied["error"]["code"], 40301);
    assert_eq!(denied["error"]["message"], "workspace_scope_denied");
    assert_eq!(
        denied["error"]["data"]["token_workspace"],
        second.id.to_string()
    );
    assert_eq!(
        denied["error"]["data"]["requested"],
        default_workspace.id.to_string()
    );
}

#[tokio::test]
async fn paired_token_risk_ceiling_caps_task_and_approvals() {
    let harness = harness().await;
    let loopback = Some(SocketAddr::from(([127, 0, 0, 1], 5040)));
    let (_, _, created) = rpc_call(
        &harness,
        rpc_body(
            "pairing.create",
            json!({"connection_mode": "quick", "max_risk": "R1"}),
        ),
        Some("test-token"),
        loopback,
    )
    .await;
    assert_eq!(created["result"]["max_risk"], "R1");
    let sid = created["result"]["sid"].as_str().unwrap().to_owned();
    let code = created["result"]["code"].as_str().unwrap().to_owned();
    let (_, _, claimed) = rpc_call(
        &harness,
        rpc_body("pairing.claim", json!({"sid": sid, "code": code})),
        None,
        Some(remote_addr(5041)),
    )
    .await;
    assert_eq!(claimed["result"]["max_risk"], "R1");
    let token = claimed["result"]["token"].as_str().unwrap().to_owned();

    // An explicit risk above the token cap is denied.
    let (_, _, too_risky) = rpc_call(
        &harness,
        rpc_body(
            "task.create",
            json!({"title": "too risky", "input": "x", "risk_ceiling": "R2"}),
        ),
        Some(&token),
        Some(remote_addr(5042)),
    )
    .await;
    assert_eq!(too_risky["error"]["code"], 40301);
    assert_eq!(too_risky["error"]["message"], "risk_ceiling_exceeded");

    // Omitted risk falls back to the engine default (R2) and is also denied.
    let (_, _, default_risky) = rpc_call(
        &harness,
        rpc_body(
            "task.create",
            json!({"title": "default risky", "input": "x"}),
        ),
        Some(&token),
        Some(remote_addr(5043)),
    )
    .await;
    assert_eq!(default_risky["error"]["code"], 40301);
    assert_eq!(default_risky["error"]["message"], "risk_ceiling_exceeded");

    // At or below the cap the task is created.
    let (_, _, allowed) = rpc_call(
        &harness,
        rpc_body(
            "task.create",
            json!({"title": "within cap", "input": "x", "risk_ceiling": "R1"}),
        ),
        Some(&token),
        Some(remote_addr(5044)),
    )
    .await;
    assert!(allowed["result"]["task"]["id"].is_string());

    // Seed an R2 approval owned by a locally created task.
    let (_, _, local_created) = rpc_call(
        &harness,
        rpc_body(
            "task.create",
            json!({"title": "approval target", "input": "write a file"}),
        ),
        Some("test-token"),
        loopback,
    )
    .await;
    let task_id: TaskId = local_created["result"]["task"]["id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let task = harness.store.get_task(task_id).await.unwrap().unwrap();
    let run = harness
        .store
        .list_runs(task_id)
        .await
        .unwrap()
        .into_iter()
        .next()
        .unwrap();
    let approval_id = ApprovalId::new();
    harness
        .store
        .create_approval(Approval {
            id: approval_id,
            workspace_id: task.workspace_id,
            task_id,
            run_id: run.id,
            action: ActionRequest {
                tool: "fs.write".to_owned(),
                arguments: json!({"path": "report.md"}),
                summary: "Write report".to_owned(),
                impact: "Creates a file".to_owned(),
                preview: None,
                reversible: true,
                compensator: None,
                idempotency_key: "idem-risk-ceiling".to_owned(),
            },
            risk: RiskLevel::R2,
            policy_rule_id: None,
            state: ApprovalState::Pending,
            requested_at: Utc::now(),
            expires_at: Utc::now() + ChronoDuration::minutes(10),
            decided_at: None,
            decided_by: None,
            delegation_id: None,
            decision: None,
            second_confirmed: false,
        })
        .await
        .unwrap();

    // Approving an R2 approval exceeds the R1 token cap.
    let (_, _, denied_approval) = rpc_call(
        &harness,
        rpc_body(
            "approval.respond",
            json!({"approval_id": approval_id, "decision": {"kind": "approve"}}),
        ),
        Some(&token),
        Some(remote_addr(5045)),
    )
    .await;
    assert_eq!(denied_approval["error"]["code"], 40301);
    assert_eq!(denied_approval["error"]["message"], "risk_ceiling_exceeded");

    // Rejections stay allowed regardless of the approval's risk.
    let (status, _, rejected) = rpc_call(
        &harness,
        rpc_body(
            "approval.respond",
            json!({
                "approval_id": approval_id,
                "decision": {"kind": "reject", "reason": "not now"},
            }),
        ),
        Some(&token),
        Some(remote_addr(5046)),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(rejected["result"]["approval"]["state"], "rejected");
    assert_eq!(
        harness.engine.decision_for(approval_id),
        Some(ApprovalDecision::Reject {
            reason: Some("not now".to_owned()),
        })
    );
}

#[tokio::test]
async fn bound_token_cannot_read_task_from_another_workspace() {
    let harness = harness().await;
    let default = harness
        .store
        .get_or_create_default_workspace()
        .await
        .expect("default workspace");
    let other = create_second_workspace(&harness, "Other").await;
    let foreign_task = insert_task_in_workspace(&harness, other.id, "foreign task").await;
    let own_task = insert_task_in_workspace(&harness, default.id, "own task").await;
    let token = paired_capability_for(&harness, 5100, default.id).await;

    let (status, _, denied) = rpc_call(
        &harness,
        rpc_body("task.get", json!({"task_id": foreign_task.to_string()})),
        Some(&token),
        Some(remote_addr(5101)),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(denied["error"]["code"], 40301);
    assert_eq!(denied["error"]["message"], "workspace_scope_denied");
    assert_eq!(
        denied["error"]["data"]["token_workspace"],
        default.id.to_string()
    );
    assert_eq!(denied["error"]["data"]["requested"], other.id.to_string());

    // The same token can still read its own workspace.
    let (_, _, own) = rpc_call(
        &harness,
        rpc_body("task.get", json!({"task_id": own_task.to_string()})),
        Some(&token),
        Some(remote_addr(5102)),
    )
    .await;
    assert_eq!(own["result"]["task"]["id"], own_task.to_string());
}

#[tokio::test]
async fn bound_token_settings_get_returns_bound_workspace_settings() {
    let harness = harness().await;
    let default = harness
        .store
        .get_or_create_default_workspace()
        .await
        .expect("default workspace");
    let other = create_second_workspace(&harness, "Other").await;
    harness
        .store
        .set_settings(default.id, json!({"marker": "default", "theme": "dark"}))
        .await
        .unwrap();
    harness
        .store
        .set_settings(other.id, json!({"marker": "bound", "theme": "light"}))
        .await
        .unwrap();
    let token = paired_capability_for(&harness, 5110, other.id).await;

    let (status, _, body) = rpc_call(
        &harness,
        rpc_body("settings.get", json!({})),
        Some(&token),
        Some(remote_addr(5111)),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["result"]["settings"]["marker"], "bound");
    assert_eq!(body["result"]["settings"]["theme"], "light");
}

#[tokio::test]
async fn bound_token_workspace_list_returns_only_bound_workspace() {
    let harness = harness().await;
    harness
        .store
        .get_or_create_default_workspace()
        .await
        .expect("default workspace");
    let other = create_second_workspace(&harness, "Other").await;
    let token = paired_capability_for(&harness, 5120, other.id).await;

    let (status, _, body) = rpc_call(
        &harness,
        rpc_body("workspace.list", json!({})),
        Some(&token),
        Some(remote_addr(5121)),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let workspaces = body["result"]["workspaces"].as_array().unwrap();
    assert_eq!(workspaces.len(), 1);
    assert_eq!(workspaces[0]["id"], other.id.to_string());
}

#[tokio::test]
async fn bound_token_cannot_read_context_pack_from_another_workspace() {
    let harness = harness().await;
    let default = harness
        .store
        .get_or_create_default_workspace()
        .await
        .expect("default workspace");
    let other = create_second_workspace(&harness, "Other").await;
    let make_pack = |workspace_id: WorkspaceId, name: &str| ContextPack {
        id: ContextPackId::new(),
        workspace_id,
        task_id: None,
        name: Some(name.to_owned()),
        sources: Vec::new(),
        state: ContextPackState::Active,
        created_at: Utc::now(),
    };
    let foreign = harness
        .store
        .create_context_pack(make_pack(default.id, "foreign"))
        .await
        .unwrap();
    let own = harness
        .store
        .create_context_pack(make_pack(other.id, "own"))
        .await
        .unwrap();
    let token = paired_capability_for(&harness, 5130, other.id).await;

    let (status, _, denied) = rpc_call(
        &harness,
        rpc_body(
            "context_pack.get",
            json!({"context_pack_id": foreign.id.to_string()}),
        ),
        Some(&token),
        Some(remote_addr(5131)),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(denied["error"]["code"], 40301);
    assert_eq!(denied["error"]["message"], "workspace_scope_denied");
    assert_eq!(
        denied["error"]["data"]["token_workspace"],
        other.id.to_string()
    );
    assert_eq!(denied["error"]["data"]["requested"], default.id.to_string());

    let (_, _, own_pack) = rpc_call(
        &harness,
        rpc_body(
            "context_pack.get",
            json!({"context_pack_id": own.id.to_string()}),
        ),
        Some(&token),
        Some(remote_addr(5132)),
    )
    .await;
    assert_eq!(own_pack["result"]["context_pack"]["id"], own.id.to_string());
}

#[tokio::test]
async fn expired_paired_token_requires_repairing() {
    let harness = harness().await;
    let workspace = harness
        .store
        .get_or_create_default_workspace()
        .await
        .expect("default workspace");
    let pairing = harness.state.authorizer.pairing();
    let session = pairing
        .create_session("http://localhost", "quick", workspace.id, RiskLevel::R2)
        .unwrap();
    let claimed = pairing
        .claim(&session.sid, &session.code, None, None)
        .unwrap();
    pairing.expire_client_for_test(&claimed.token);

    let (status, _, body) = rpc_call(
        &harness,
        rpc_body("task.list", json!({})),
        Some(&claimed.token),
        Some(remote_addr(5050)),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"]["code"], 40102);
    assert_eq!(body["error"]["message"], "reauth_required");

    // Re-pairing issues a fresh token that works again.
    let session = pairing
        .create_session("http://localhost", "quick", workspace.id, RiskLevel::R2)
        .unwrap();
    let claimed = pairing
        .claim(&session.sid, &session.code, None, None)
        .unwrap();
    let (status, _, body) = rpc_call(
        &harness,
        rpc_body("task.list", json!({})),
        Some(&claimed.token),
        Some(remote_addr(5051)),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(body["result"]["tasks"].is_array());
}

#[tokio::test]
async fn context_pack_crud_is_local_and_validates_sources() {
    let harness = harness().await;
    let loopback = Some(SocketAddr::from(([127, 0, 0, 1], 5020)));

    // Absolute paths, traversal and non-HTTP URLs are rejected before storage.
    for sources in [
        json!([{"kind": "file", "uri": "/etc/passwd"}]),
        json!([{"kind": "folder", "uri": "../outside"}]),
        json!([{"kind": "url", "uri": "ftp://example.com/file"}]),
        json!([{"kind": "url", "uri": "https://user:pass@example.com/"}]),
    ] {
        let (status, _, body) = rpc_call(
            &harness,
            rpc_body(
                "context_pack.create",
                json!({"name": "bad", "sources": sources}),
            ),
            Some("test-token"),
            loopback,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["error"]["message"], "invalid_source_uri");
    }

    let (status, _, created) = rpc_call(
        &harness,
        rpc_body(
            "context_pack.create",
            json!({
                "name": "Research",
                "sources": [
                    {"kind": "file", "uri": "notes.md", "label": "notes"},
                    {"kind": "url", "uri": "https://example.com/article"}
                ]
            }),
        ),
        Some("test-token"),
        loopback,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let pack_id = created["result"]["context_pack"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(pack_id.starts_with("ctx_"));
    assert_eq!(
        created["result"]["context_pack"]["sources"][0]["kind"],
        "file"
    );
    assert_eq!(created["result"]["context_pack"]["state"], "active");

    let (_, _, listed) = rpc_call(
        &harness,
        rpc_body("context_pack.list", json!({})),
        Some("test-token"),
        loopback,
    )
    .await;
    assert_eq!(
        listed["result"]["context_packs"].as_array().unwrap().len(),
        1
    );

    let (_, _, fetched) = rpc_call(
        &harness,
        rpc_body("context_pack.get", json!({"context_pack_id": pack_id})),
        Some("test-token"),
        loopback,
    )
    .await;
    assert_eq!(fetched["result"]["context_pack"]["name"], "Research");

    let (_, _, updated) = rpc_call(
        &harness,
        rpc_body(
            "context_pack.update",
            json!({
                "context_pack_id": pack_id,
                "sources": [{"kind": "folder", "uri": "docs"}]
            }),
        ),
        Some("test-token"),
        loopback,
    )
    .await;
    assert_eq!(
        updated["result"]["context_pack"]["sources"][0]["kind"],
        "folder"
    );

    let (_, _, deleted) = rpc_call(
        &harness,
        rpc_body("context_pack.delete", json!({"context_pack_id": pack_id})),
        Some("test-token"),
        loopback,
    )
    .await;
    assert_eq!(deleted["result"]["deleted"], true);

    let (_, _, missing) = rpc_call(
        &harness,
        rpc_body("context_pack.get", json!({"context_pack_id": pack_id})),
        Some("test-token"),
        loopback,
    )
    .await;
    assert_eq!(missing["error"]["message"], "not_found");
}

#[tokio::test]
async fn context_pack_reads_allow_remote_but_writes_are_local_only() {
    let harness = harness().await;
    let loopback = Some(SocketAddr::from(([127, 0, 0, 1], 5021)));
    let (_, _, created) = rpc_call(
        &harness,
        rpc_body("pairing.create", json!({"connection_mode": "quick"})),
        Some("test-token"),
        loopback,
    )
    .await;
    let sid = created["result"]["sid"].as_str().unwrap().to_owned();
    let code = created["result"]["code"].as_str().unwrap().to_owned();
    let (_, _, claimed) = rpc_call(
        &harness,
        rpc_body("pairing.claim", json!({"sid": sid, "code": code})),
        None,
        Some(remote_addr(5022)),
    )
    .await;
    let capability = claimed["result"]["token"].as_str().unwrap().to_owned();

    let (status, _, listed) = rpc_call(
        &harness,
        rpc_body("context_pack.list", json!({})),
        Some(&capability),
        Some(remote_addr(5023)),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(listed["result"]["context_packs"].is_array());

    for body in [
        rpc_body(
            "context_pack.create",
            json!({"name": "remote", "sources": []}),
        ),
        rpc_body(
            "context_pack.update",
            json!({"context_pack_id": "ctx_01J8Z9V6R6A0M2N4P6Q8S0T2V0", "sources": []}),
        ),
        rpc_body(
            "context_pack.delete",
            json!({"context_pack_id": "ctx_01J8Z9V6R6A0M2N4P6Q8S0T2V0"}),
        ),
    ] {
        let (status, _, denied) =
            rpc_call(&harness, body, Some(&capability), Some(remote_addr(5024))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(denied["error"]["code"], 40301);
        assert_eq!(denied["error"]["message"], "local_only");
    }
}

#[tokio::test]
async fn task_create_maps_to_engine_and_lists_from_store() {
    let harness = harness().await;
    let loopback = Some(SocketAddr::from(([127, 0, 0, 1], 5008)));
    let (status, _, created) = rpc_call(
        &harness,
        rpc_body(
            "task.create",
            json!({"title": "Research competitors", "input": "focus on remote control"}),
        ),
        Some("test-token"),
        loopback,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let task_id = created["result"]["task"]["id"].as_str().unwrap().to_owned();
    assert!(created["result"]["run"]["id"].as_str().is_some());
    assert!(harness.engine.called("create_task"));

    let (_, _, listed) = rpc_call(
        &harness,
        rpc_body("task.list", json!({})),
        Some("test-token"),
        loopback,
    )
    .await;
    let tasks = listed["result"]["tasks"].as_array().unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0]["id"], task_id);

    let (_, _, detail) = rpc_call(
        &harness,
        rpc_body("task.get", json!({"task_id": task_id})),
        Some("test-token"),
        loopback,
    )
    .await;
    assert_eq!(detail["result"]["task"]["id"], task_id);
    assert_eq!(detail["result"]["runs"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn memory_episodes_search_and_chain_use_task_history() {
    let harness = harness().await;
    let loopback = Some(SocketAddr::from(([127, 0, 0, 1], 5012)));
    let (_, _, created) = rpc_call(
        &harness,
        rpc_body(
            "task.create",
            json!({"title": "Deploy analytics", "input": "deploy analytics"}),
        ),
        Some("test-token"),
        loopback,
    )
    .await;
    let task_id = created["result"]["task"]["id"].as_str().unwrap().to_owned();

    let (status, _, search) = rpc_call(
        &harness,
        rpc_body("memory.episodes", json!({"query": "deploy"})),
        Some("test-token"),
        loopback,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let episodes = search["result"]["episodes"].as_array().unwrap();
    assert_eq!(episodes.len(), 1);
    assert_eq!(episodes[0]["task_id"], task_id);

    let (status, _, chain) = rpc_call(
        &harness,
        rpc_body("memory.episodes", json!({"task_id": task_id})),
        Some("test-token"),
        loopback,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(chain["result"]["episodes"][0]["task_id"], task_id);
    assert_eq!(chain["result"]["runs"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn memory_conflicts_returns_significant_conflicts_for_remote_readers() {
    let harness = harness().await;
    let loopback = Some(SocketAddr::from(([127, 0, 0, 1], 5060)));
    let (_, _, first) = rpc_call(
        &harness,
        rpc_body(
            "memory.create",
            json!({"title": "Deploy target", "content": "Deploy target is staging"}),
        ),
        Some("test-token"),
        loopback,
    )
    .await;
    let first_id = first["result"]["memory"]["id"].as_str().unwrap().to_owned();
    let (_, _, second) = rpc_call(
        &harness,
        rpc_body(
            "memory.create",
            json!({"title": "Deploy target", "content": "Deploy target is production"}),
        ),
        Some("test-token"),
        loopback,
    )
    .await;
    let second_id = second["result"]["memory"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // A remote viewer with memory.read may inspect conflicts.
    let workspace = harness
        .store
        .get_or_create_default_workspace()
        .await
        .unwrap()
        .id;
    let token = paired_capability_for(&harness, 5061, workspace).await;
    let (status, _, conflicts) = rpc_call(
        &harness,
        rpc_body("memory.conflicts", json!({"memory_id": first_id})),
        Some(&token),
        Some(remote_addr(5062)),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(conflicts["error"].is_null());
    let rows = conflicts["result"]["conflicts"]
        .as_array()
        .expect("conflicts array");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["memory"]["id"], second_id);
    assert!(rows[0]["score"].as_f64().unwrap() >= 0.5);

    // A token bound to another workspace is denied before the handler runs.
    let other = create_second_workspace(&harness, "Other").await;
    let other_token = paired_capability_for(&harness, 5063, other.id).await;
    let (_, _, denied) = rpc_call(
        &harness,
        rpc_body("memory.conflicts", json!({"memory_id": first_id})),
        Some(&other_token),
        Some(remote_addr(5064)),
    )
    .await;
    assert_eq!(denied["error"]["code"], 40301);
    assert_eq!(denied["error"]["message"], "workspace_scope_denied");

    // Unknown ids report not_found instead of leaking existence.
    let missing_id = MemoryId::new();
    let (_, _, missing) = rpc_call(
        &harness,
        rpc_body("memory.conflicts", json!({"memory_id": missing_id})),
        Some("test-token"),
        loopback,
    )
    .await;
    assert_eq!(missing["error"]["code"], 40401);
}

#[tokio::test]
async fn task_trace_returns_why_and_runs() {
    let harness = harness().await;
    let loopback = Some(SocketAddr::from(([127, 0, 0, 1], 5010)));
    let (_, _, created) = rpc_call(
        &harness,
        rpc_body(
            "task.create",
            json!({"title": "Trace", "input": "trace me"}),
        ),
        Some("test-token"),
        loopback,
    )
    .await;
    let task_id = created["result"]["task"]["id"].as_str().unwrap().to_owned();
    let (status, _, trace) = rpc_call(
        &harness,
        rpc_body("task.trace", json!({"task_id": task_id})),
        Some("test-token"),
        loopback,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(trace["result"]["task_id"], task_id);
    assert!(trace["result"]["why"].as_str().is_some());
    assert_eq!(trace["result"]["runs"].as_array().unwrap().len(), 1);
    assert!(harness.engine.called("task_trace"));
}

#[tokio::test]
async fn sync_since_returns_events_and_status_reports_latest_seq() {
    let harness = harness().await;
    let loopback = Some(SocketAddr::from(([127, 0, 0, 1], 5009)));
    let (_, _, created) = rpc_call(
        &harness,
        rpc_body("task.create", json!({"title": "Sync", "input": "events"})),
        Some("test-token"),
        loopback,
    )
    .await;
    assert!(created["result"]["task"]["id"].as_str().is_some());

    let (status, _, since) = rpc_call(
        &harness,
        rpc_body("sync.since", json!({"last_seq": 0, "limit": 100})),
        Some("test-token"),
        loopback,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let events = since["result"]["events"].as_array().unwrap();
    assert!(!events.is_empty());
    let latest = since["result"]["latest_seq"].as_u64().unwrap();
    assert!(latest >= events.len() as u64);
    assert!(!since["result"]["has_more"].as_bool().unwrap());

    let (_, _, sync_status) = rpc_call(
        &harness,
        rpc_body("sync.status", json!({})),
        Some("test-token"),
        loopback,
    )
    .await;
    assert_eq!(
        sync_status["result"]["latest_seq"].as_u64().unwrap(),
        latest
    );
    assert!(sync_status["result"]["workspace_id"].as_str().is_some());

    let (_, _, subscribed) = rpc_call(
        &harness,
        rpc_body("sync.subscribe", json!({"last_seq": latest})),
        Some("test-token"),
        loopback,
    )
    .await;
    assert_eq!(subscribed["result"]["latest_seq"].as_u64().unwrap(), latest);
}

#[tokio::test]
async fn root_redirects_to_mobile_and_loopback_session_token() {
    let harness = harness().await;
    let (status, headers, _) = get_call(&harness, "/", None).await;
    assert_eq!(status, StatusCode::TEMPORARY_REDIRECT);
    assert_eq!(
        headers
            .get(header::LOCATION)
            .and_then(|value| value.to_str().ok()),
        Some("/m/")
    );
    let csp = headers
        .get(header::CONTENT_SECURITY_POLICY)
        .and_then(|value| value.to_str().ok())
        .unwrap();
    assert!(csp.contains("default-src 'self'"));
    assert!(csp.contains("frame-ancestors 'none'"));

    let loopback = SocketAddr::from(([127, 0, 0, 1], 5010));
    let (status, _, body) = get_call(&harness, "/api/session", Some(loopback)).await;
    assert_eq!(status, StatusCode::OK);
    let value: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(value["token"], "test-token");

    let (status, _, _) = get_call(&harness, "/api/session", Some(remote_addr(5011))).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    assert_eq!(
        session_token_for(&harness.state, IpAddr::V4(Ipv4Addr::LOCALHOST)),
        Some("test-token")
    );
    assert_eq!(
        session_token_for(&harness.state, IpAddr::V4(Ipv4Addr::new(203, 0, 113, 9))),
        None
    );
}

#[tokio::test]
async fn invalid_params_and_unknown_methods_return_protocol_errors() {
    let harness = harness().await;
    let loopback = Some(SocketAddr::from(([127, 0, 0, 1], 5012)));
    let (status, _, invalid) = rpc_call(
        &harness,
        rpc_body("task.create", json!({"title": "missing input"})),
        Some("test-token"),
        loopback,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(invalid["error"]["code"], INVALID_PARAMS);
    assert_eq!(invalid["error"]["message"], "invalid_params");

    let (_, _, unknown) = rpc_call(
        &harness,
        rpc_body("does.not.exist", json!({})),
        Some("test-token"),
        loopback,
    )
    .await;
    assert_eq!(unknown["error"]["code"], METHOD_NOT_FOUND);
}

#[tokio::test]
async fn approval_respond_maps_decision_to_engine() {
    let harness = harness().await;
    let loopback = Some(SocketAddr::from(([127, 0, 0, 1], 5013)));
    let (_, _, created) = rpc_call(
        &harness,
        rpc_body(
            "task.create",
            json!({"title": "Approve me", "input": "write a file"}),
        ),
        Some("test-token"),
        loopback,
    )
    .await;
    let task_id: TaskId = created["result"]["task"]["id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let task = harness.store.get_task(task_id).await.unwrap().unwrap();
    let run = harness
        .store
        .list_runs(task_id)
        .await
        .unwrap()
        .into_iter()
        .next()
        .unwrap();
    let approval_id = ApprovalId::new();
    harness
        .store
        .create_approval(Approval {
            id: approval_id,
            workspace_id: task.workspace_id,
            task_id,
            run_id: run.id,
            action: ActionRequest {
                tool: "fs.write".to_owned(),
                arguments: json!({"path": "report.md"}),
                summary: "Write report".to_owned(),
                impact: "Creates a file".to_owned(),
                preview: None,
                reversible: true,
                compensator: None,
                idempotency_key: "idem-1".to_owned(),
            },
            risk: RiskLevel::R2,
            policy_rule_id: None,
            state: ApprovalState::Pending,
            requested_at: Utc::now(),
            expires_at: Utc::now() + ChronoDuration::minutes(10),
            decided_at: None,
            decided_by: None,
            delegation_id: None,
            decision: None,
            second_confirmed: false,
        })
        .await
        .unwrap();

    let (status, _, responded) = rpc_call(
        &harness,
        rpc_body(
            "approval.respond",
            json!({
                "approval_id": approval_id,
                "decision": {"kind": "approve"},
                "decided_by": "phone",
            }),
        ),
        Some("test-token"),
        loopback,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(responded["result"]["approval"]["state"], "approved");
    assert_eq!(responded["result"]["approval"]["decided_by"], "phone");
    assert_eq!(responded["result"]["task"]["id"], task_id.to_string());

    let stored = harness
        .store
        .get_approval(approval_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.state, ApprovalState::Approved);
    assert_eq!(
        harness.engine.decision_for(approval_id),
        Some(ApprovalDecision::Approve)
    );
}

#[tokio::test]
async fn tunnel_proxy_headers_do_not_grant_local_trust() {
    let harness = harness_with_loopback(true).await;
    let loopback = SocketAddr::from(([127, 0, 0, 1], 5014));

    // /api/session must not leak the local token when a tunnel is in front.
    let mut request = HttpRequest::builder()
        .method("GET")
        .uri("/api/session")
        .header("cf-connecting-ip", "203.0.113.9")
        .body(Body::empty())
        .unwrap();
    request.extensions_mut().insert(ConnectInfo(loopback));
    let response = harness.app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    // Anonymous loopback trust must not apply to proxied requests either.
    let mut request = HttpRequest::builder()
        .method("POST")
        .uri("/rpc")
        .header(header::CONTENT_TYPE, "application/json")
        .header("cf-connecting-ip", "203.0.113.9")
        .body(Body::from(
            serde_json::to_vec(&rpc_body("workspace.list", json!({}))).unwrap(),
        ))
        .unwrap();
    request.extensions_mut().insert(ConnectInfo(loopback));
    let response = harness.app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

async fn insert_secret_notification(harness: &Harness) {
    let workspace = harness
        .store
        .get_or_create_default_workspace()
        .await
        .expect("default workspace");
    harness
        .store
        .create_notification(Notification {
            id: NotificationId::new(),
            workspace_id: workspace.id,
            user_id: "local".to_owned(),
            category: NotificationCategory::Anomaly,
            priority: Priority::High,
            state: NotificationState::Queued,
            title: "NOTIFICATION-TITLE-SECRET".to_owned(),
            body: "NOTIFICATION-BODY-SECRET".to_owned(),
            why: "NOTIFICATION-WHY-SECRET".to_owned(),
            payload: json!({"secret": "NOTIFICATION-PAYLOAD-SECRET"}),
            created_at: Utc::now(),
            read_at: None,
            snoozed_until: None,
            batch_id: None,
        })
        .await
        .expect("create notification");
}

async fn paired_capability(harness: &Harness, port: u16) -> String {
    let loopback = Some(SocketAddr::from(([127, 0, 0, 1], port)));
    let (_, _, created) = rpc_call(
        harness,
        rpc_body("pairing.create", json!({"connection_mode": "quick"})),
        Some("test-token"),
        loopback,
    )
    .await;
    let sid = created["result"]["sid"].as_str().unwrap().to_owned();
    let code = created["result"]["code"].as_str().unwrap().to_owned();
    let (_, _, claimed) = rpc_call(
        harness,
        rpc_body("pairing.claim", json!({"sid": sid, "code": code})),
        None,
        Some(remote_addr(port + 1)),
    )
    .await;
    claimed["result"]["token"].as_str().unwrap().to_owned()
}

async fn pair_client(harness: &Harness, port: u16, name: &str) -> (String, String) {
    let loopback = Some(SocketAddr::from(([127, 0, 0, 1], port)));
    let (_, _, created) = rpc_call(
        harness,
        rpc_body("pairing.create", json!({"connection_mode": "quick"})),
        Some("test-token"),
        loopback,
    )
    .await;
    let sid = created["result"]["sid"].as_str().unwrap().to_owned();
    let code = created["result"]["code"].as_str().unwrap().to_owned();
    let (_, _, claimed) = rpc_call(
        harness,
        rpc_body(
            "pairing.claim",
            json!({"sid": sid, "code": code, "device_name": name}),
        ),
        None,
        Some(remote_addr(port + 1)),
    )
    .await;
    let token = claimed["result"]["token"].as_str().unwrap().to_owned();
    (sid, token)
}

async fn paired_capability_for(harness: &Harness, port: u16, workspace_id: WorkspaceId) -> String {
    let (_, _, created) = rpc_call(
        harness,
        rpc_body(
            "pairing.create",
            json!({
                "connection_mode": "quick",
                "workspace_id": workspace_id.to_string(),
            }),
        ),
        Some("test-token"),
        Some(SocketAddr::from(([127, 0, 0, 1], port))),
    )
    .await;
    let sid = created["result"]["sid"].as_str().unwrap().to_owned();
    let code = created["result"]["code"].as_str().unwrap().to_owned();
    let (_, _, claimed) = rpc_call(
        harness,
        rpc_body("pairing.claim", json!({"sid": sid, "code": code})),
        None,
        Some(remote_addr(port + 1)),
    )
    .await;
    claimed["result"]["token"].as_str().unwrap().to_owned()
}

async fn create_second_workspace(harness: &Harness, name: &str) -> Workspace {
    harness
        .store
        .create_workspace(Workspace {
            id: WorkspaceId::new(),
            name: name.to_owned(),
            settings: json!({}),
            created_at: Utc::now(),
        })
        .await
        .expect("second workspace")
}

async fn insert_task_in_workspace(
    harness: &Harness,
    workspace_id: WorkspaceId,
    title: &str,
) -> TaskId {
    let now = Utc::now();
    let task = Task {
        id: TaskId::new(),
        workspace_id,
        thread_id: None,
        title: title.to_owned(),
        state: TaskState::Running,
        mandate: Mandate::for_task("Seed goal", "tester"),
        policy_version: 1,
        device_id: None,
        project_id: None,
        skill_id: None,
        bot_id: None,
        memory_mode: Default::default(),
        created_at: now,
        ended_at: None,
    };
    let task_id = task.id;
    let run = Run {
        id: sbot_domain::RunId::new(),
        task_id,
        state: RunState::Running,
        model: Some("fake-model".to_owned()),
        started_at: now,
        ended_at: None,
        report: None,
    };
    harness
        .store
        .create_task_with_run(task, run)
        .await
        .expect("seed task");
    task_id
}

#[tokio::test]
async fn metrics_require_auth_and_expose_only_aggregates() {
    let harness = harness().await;
    let loopback = Some(SocketAddr::from(([127, 0, 0, 1], 6001)));
    let remote = Some(remote_addr(6002));

    // Unpaired remote callers are rejected.
    let (status, _, body) = get_call(&harness, "/metrics", remote).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let body: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(body["code"], 40101);
    assert_eq!(body["error"], "unauthenticated");

    // Loopback is trusted without the local token.
    let (status, headers, body) = get_call(&harness, "/metrics", loopback).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok()),
        Some("text/plain; version=0.0.4; charset=utf-8")
    );
    assert_eq!(
        headers
            .get(header::CACHE_CONTROL)
            .and_then(|value| value.to_str().ok()),
        Some("no-store")
    );
    assert!(body.contains("sbot_build_info{version=\"0.1.0\"} 1"));

    // Seed a task and a notification whose user text must never leak.
    let (_, _, created) = rpc_call(
        &harness,
        rpc_body(
            "task.create",
            json!({"title": "TASK-TITLE-SECRET", "input": "TASK-INPUT-SECRET"}),
        ),
        Some("test-token"),
        loopback,
    )
    .await;
    assert!(created["result"]["task"]["id"].as_str().is_some());
    insert_secret_notification(&harness).await;

    let (status, _, body) =
        get_call_with_token(&harness, "/metrics", Some("test-token"), remote).await;
    assert_eq!(status, StatusCode::OK);
    for metric in [
        "sbot_uptime_seconds",
        "sbot_workspaces_total",
        "sbot_tasks_total{state=\"running\"}",
        "sbot_events_total",
        "sbot_approvals_pending",
        "sbot_notifications_pending",
        "sbot_workspace_runs_active",
        "sbot_watchdog_alerts_total",
        "sbot_cost_micros_total",
        "sbot_engine_runs_total{state=\"started\"}",
        "sbot_engine_runs_total{state=\"completed\"}",
        "sbot_engine_runs_total{state=\"failed\"}",
        "sbot_engine_runs_total{state=\"cancelled\"}",
        "sbot_engine_tool_calls_total",
        "sbot_engine_model_errors_total",
        "sbot_engine_approvals_requested_total",
        "sbot_engine_approvals_decided_total{decision=\"approved\"}",
        "sbot_engine_approvals_decided_total{decision=\"rejected\"}",
        "sbot_engine_tokens_total{direction=\"input\"}",
        "sbot_engine_tokens_total{direction=\"output\"}",
        "sbot_engine_cost_micros_total",
        "sbot_engine_queue_depth",
        "sbot_engine_task_success_ratio",
        "sbot_engine_run_duration_ms_bucket{le=\"+Inf\"}",
        "sbot_engine_tool_duration_ms_sum",
        "sbot_engine_model_duration_ms_count",
    ] {
        assert!(body.contains(metric), "missing metric {metric}");
    }
    assert!(body.contains("sbot_workspaces_total 1"));
    assert!(body.contains("sbot_workspace_runs_active 1"));
    assert!(body.contains("sbot_watchdog_alerts_total 1"));
    assert!(body.contains("sbot_notifications_pending 1"));
    for secret in [
        "test-token",
        "TASK-TITLE-SECRET",
        "TASK-INPUT-SECRET",
        "NOTIFICATION-TITLE-SECRET",
        "NOTIFICATION-BODY-SECRET",
    ] {
        assert!(!body.contains(secret), "metrics leaked {secret}");
    }
}

#[tokio::test]
async fn metrics_accept_a_paired_token_with_task_read() {
    let harness = harness().await;
    let capability = paired_capability(&harness, 6010).await;
    let (status, _, body) = get_call_with_token(
        &harness,
        "/metrics",
        Some(&capability),
        Some(remote_addr(6012)),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("sbot_build_info"));
    assert!(!body.contains(&capability));
}

#[tokio::test]
async fn health_status_aggregates_channels_devices_and_metrics() {
    let harness = harness().await;
    let loopback = Some(SocketAddr::from(([127, 0, 0, 1], 7201)));
    let workspace = harness
        .store
        .get_or_create_default_workspace()
        .await
        .expect("workspace")
        .id;
    let channel = harness
        .store
        .ensure_channel(Channel {
            id: ChannelId::new(),
            workspace_id: workspace,
            kind: ChannelKind::Feishu,
            config: json!({"name": "Alerts", "app_secret": "CHANNEL-SECRET"}),
            enabled: true,
            read_position: None,
            created_at: Utc::now(),
        })
        .await
        .expect("channel");
    let now = Utc::now();
    let online = harness
        .store
        .register_device(Device {
            id: DeviceId::new(),
            workspace_id: workspace,
            name: "Laptop".to_owned(),
            platform: "linux".to_owned(),
            public_key: String::new(),
            capabilities: vec!["shell".to_owned()],
            status: DeviceStatus::Online,
            last_seen_at: Some(now),
            max_concurrent_tasks: 1,
            max_daily_tasks: 0,
        })
        .await
        .expect("online device");
    let offline = harness
        .store
        .register_device(Device {
            id: DeviceId::new(),
            workspace_id: workspace,
            name: "Phone".to_owned(),
            platform: "ios".to_owned(),
            public_key: String::new(),
            capabilities: Vec::new(),
            status: DeviceStatus::Online,
            last_seen_at: Some(now - ChronoDuration::seconds(300)),
            max_concurrent_tasks: 1,
            max_daily_tasks: 0,
        })
        .await
        .expect("offline device");
    harness
        .store
        .update_device_status(offline.id, DeviceStatus::Offline)
        .await
        .expect("offline status");

    let (status, _, body) = rpc_call(
        &harness,
        rpc_body("health.status", json!({})),
        Some("test-token"),
        loopback,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(body["error"].is_null(), "health.status failed: {body}");
    let result = &body["result"];

    assert!(result["generated_at"].as_str().is_some());
    assert_eq!(result["server"]["version"], "0.1.0");
    assert_eq!(result["server"]["tls"], false);
    assert_eq!(result["server"]["model_name"], "fake-model");
    assert!(result["server"]["uptime_secs"].as_u64().is_some());

    let providers = result["providers"].as_array().expect("providers");
    assert!(
        providers
            .iter()
            .any(|role| role["role"] == "worker" && role["model"] == "fake-model"),
        "providers: {providers:?}"
    );

    let channels = result["channels"].as_array().expect("channels");
    assert_eq!(channels.len(), 1);
    assert_eq!(channels[0]["id"], channel.id.to_string());
    assert_eq!(channels[0]["kind"], "feishu");
    assert_eq!(channels[0]["name"], "Alerts");
    assert_eq!(channels[0]["enabled"], true);
    assert_eq!(channels[0]["status"], "enabled");

    let devices = &result["devices"];
    assert_eq!(devices["total"], 2);
    assert_eq!(devices["online"], 1);
    assert_eq!(devices["offline"], 1);
    assert_eq!(devices["stale"], 0);
    assert_eq!(devices["devices"].as_array().unwrap().len(), 2);
    assert!(
        devices["devices"]
            .as_array()
            .unwrap()
            .iter()
            .any(|device| device["id"] == online.id.to_string() && device["status"] == "online")
    );

    assert_eq!(result["watchdog"]["running"], true);
    assert_eq!(result["watchdog"]["active_runs"], 1);
    assert_eq!(result["watchdog"]["alerts"], 1);

    assert_eq!(result["metrics"]["runs_started"], 3);
    assert_eq!(result["metrics"]["runs_failed"], 1);
    assert_eq!(result["metrics"]["tool_calls"], 5);
    assert_eq!(result["metrics"]["tokens_input"], 100);
    assert_eq!(result["metrics"]["cost_micros"], 1_234);

    assert_eq!(result["storage"]["integrity_ok"], true);
    assert_eq!(result["storage"]["foreign_key_violations"], 0);
    assert!(result["storage"]["workspace_root"].as_str().is_some());

    assert_eq!(result["pairing"]["role"], "local");
    assert_eq!(result["pairing"]["viewers"], 0);
    assert!(result["warnings"].as_array().is_some());

    let serialized = serde_json::to_string(&body).unwrap();
    for secret in ["CHANNEL-SECRET", "app_secret", "test-token"] {
        assert!(
            !serialized.contains(secret),
            "health.status leaked {secret}"
        );
    }
}

#[tokio::test]
async fn health_test_device_probe_reports_age() {
    let harness = harness().await;
    let loopback = Some(SocketAddr::from(([127, 0, 0, 1], 7202)));
    let workspace = harness
        .store
        .get_or_create_default_workspace()
        .await
        .expect("workspace")
        .id;
    let now = Utc::now();
    let online = harness
        .store
        .register_device(Device {
            id: DeviceId::new(),
            workspace_id: workspace,
            name: "Laptop".to_owned(),
            platform: "linux".to_owned(),
            public_key: String::new(),
            capabilities: vec!["shell".to_owned(), "files".to_owned()],
            status: DeviceStatus::Online,
            last_seen_at: Some(now - ChronoDuration::seconds(5)),
            max_concurrent_tasks: 1,
            max_daily_tasks: 0,
        })
        .await
        .expect("online device");
    let offline = harness
        .store
        .register_device(Device {
            id: DeviceId::new(),
            workspace_id: workspace,
            name: "Phone".to_owned(),
            platform: "ios".to_owned(),
            public_key: String::new(),
            capabilities: Vec::new(),
            status: DeviceStatus::Offline,
            last_seen_at: Some(now - ChronoDuration::seconds(400)),
            max_concurrent_tasks: 1,
            max_daily_tasks: 0,
        })
        .await
        .expect("offline device");

    let (status, _, body) = rpc_call(
        &harness,
        rpc_body(
            "health.test",
            json!({"target": format!("device:{}", online.id)}),
        ),
        Some("test-token"),
        loopback,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(body["error"].is_null(), "probe failed: {body}");
    assert_eq!(body["result"]["ok"], true);
    assert_eq!(body["result"]["target"], format!("device:{}", online.id));
    let detail = body["result"]["detail"].as_str().unwrap();
    assert!(detail.contains("online"), "{detail}");
    assert!(detail.contains("last heartbeat"), "{detail}");
    assert!(detail.contains("shell"), "{detail}");

    let (_, _, body) = rpc_call(
        &harness,
        rpc_body(
            "health.test",
            json!({"target": format!("device:{}", offline.id)}),
        ),
        Some("test-token"),
        loopback,
    )
    .await;
    assert_eq!(body["result"]["ok"], false);
    assert!(
        body["result"]["detail"]
            .as_str()
            .unwrap()
            .contains("offline")
    );

    // Malformed targets are protocol errors, not probe results.
    for target in ["nope", "device:not-an-id", "channel:", "device:"] {
        let (status, _, body) = rpc_call(
            &harness,
            rpc_body("health.test", json!({"target": target})),
            Some("test-token"),
            loopback,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["error"]["code"], 40001);
        assert_eq!(body["error"]["message"], "invalid_target");
    }
}

#[tokio::test]
async fn device_quotas_register_list_and_update() {
    let harness = harness().await;
    let loopback = Some(SocketAddr::from(([127, 0, 0, 1], 7204)));
    let workspace = harness
        .store
        .get_or_create_default_workspace()
        .await
        .expect("workspace")
        .id;

    let (status, _, body) = rpc_call(
        &harness,
        rpc_body(
            "device.register",
            json!({
                "name": "quota-node",
                "platform": "linux",
                "capabilities": ["shell"],
                "max_concurrent_tasks": 2,
                "max_daily_tasks": 5,
            }),
        ),
        Some("test-token"),
        loopback,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(body["error"].is_null(), "register failed: {body}");
    let device_id = body["result"]["device"]["id"]
        .as_str()
        .expect("device id")
        .to_owned();
    assert_eq!(body["result"]["device"]["max_concurrent_tasks"], 2);
    assert_eq!(body["result"]["device"]["max_daily_tasks"], 5);

    let (_, _, listed) = rpc_call(
        &harness,
        rpc_body("device.list", json!({})),
        Some("test-token"),
        loopback,
    )
    .await;
    assert_eq!(listed["result"]["devices"][0]["max_concurrent_tasks"], 2);
    assert_eq!(listed["result"]["devices"][0]["max_daily_tasks"], 5);
    let usage = listed["result"]["usage"].as_array().expect("usage");
    assert_eq!(usage.len(), 1);
    assert_eq!(usage[0]["device_id"], device_id);
    assert_eq!(usage[0]["active_tasks"], 0);
    assert_eq!(usage[0]["tasks_created_today"], 0);

    let (status, _, updated) = rpc_call(
        &harness,
        rpc_body(
            "device.quotas.set",
            json!({
                "device_id": device_id,
                "max_concurrent_tasks": 3,
                "max_daily_tasks": 1,
            }),
        ),
        Some("test-token"),
        loopback,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(updated["error"].is_null(), "quota set failed: {updated}");
    assert_eq!(updated["result"]["device"]["max_concurrent_tasks"], 3);
    assert_eq!(updated["result"]["device"]["max_daily_tasks"], 1);

    let stored = harness
        .store
        .get_device(device_id.parse().expect("device id"))
        .await
        .expect("device")
        .expect("exists");
    assert_eq!(stored.max_concurrent_tasks, 3);
    assert_eq!(stored.max_daily_tasks, 1);
    let audit = harness
        .store
        .list_audit(workspace, 100)
        .await
        .expect("audit");
    assert!(
        audit.iter().any(|entry| {
            entry.action == "device_quotas_updated"
                && entry.target == device_id
                && entry.detail["max_concurrent_tasks"] == 3
        }),
        "quota update must be audited: {audit:?}"
    );

    // Explicit zero concurrent capacity and an oversized daily quota are
    // rejected as bad parameters, and the stored row is unchanged.
    for (concurrent, daily) in [(0, 0), (1, 10_001)] {
        let (status, _, rejected) = rpc_call(
            &harness,
            rpc_body(
                "device.quotas.set",
                json!({
                    "device_id": device_id,
                    "max_concurrent_tasks": concurrent,
                    "max_daily_tasks": daily,
                }),
            ),
            Some("test-token"),
            loopback,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(rejected["error"]["code"], 40001, "{rejected}");
        assert_eq!(rejected["error"]["message"], "invalid_device_quota");
    }
    assert_eq!(
        harness
            .store
            .get_device(device_id.parse().expect("device id"))
            .await
            .expect("device")
            .expect("exists")
            .max_concurrent_tasks,
        3
    );
}

#[tokio::test]
async fn health_test_model_returns_probe() {
    let harness = harness().await;
    let loopback = Some(SocketAddr::from(([127, 0, 0, 1], 7203)));
    let (status, _, body) = rpc_call(
        &harness,
        rpc_body("health.test", json!({"target": "model"})),
        Some("test-token"),
        loopback,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(body["error"].is_null(), "model probe failed: {body}");
    assert_eq!(body["result"]["target"], "model");
    assert_eq!(body["result"]["ok"], true);
    assert_eq!(body["result"]["latency_ms"], 4);
    let detail = body["result"]["detail"].as_str().unwrap();
    assert!(detail.contains("OK"), "{detail}");
    assert!(detail.contains("fake-model"), "{detail}");
    assert!(!detail.contains("test-token"));
    assert!(harness.engine.called("test_model"));

    // A viewer may read health but may not spend tokens on the model probe.
    let (_controller_sid, _controller) = pair_client(&harness, 7211, "Desktop").await;
    let (_viewer_sid, viewer) = pair_client(&harness, 7221, "Phone").await;
    let (_, _, denied) = rpc_call(
        &harness,
        rpc_body("health.test", json!({"target": "model"})),
        Some(&viewer),
        Some(remote_addr(7222)),
    )
    .await;
    assert_eq!(denied["error"]["code"], 40350);
    assert_eq!(denied["error"]["message"], "not_controller");

    // Read-only probes remain available to the viewer.
    let (_, _, tunnel) = rpc_call(
        &harness,
        rpc_body("health.test", json!({"target": "tunnel"})),
        Some(&viewer),
        Some(remote_addr(7223)),
    )
    .await;
    assert!(tunnel["error"].is_null(), "viewer tunnel probe: {tunnel}");
    assert_eq!(tunnel["result"]["ok"], true);

    // Channel probes are configuration-only and bounded.
    let workspace = harness
        .store
        .get_or_create_default_workspace()
        .await
        .expect("workspace")
        .id;
    let channel = harness
        .store
        .ensure_channel(Channel {
            id: ChannelId::new(),
            workspace_id: workspace,
            kind: ChannelKind::Cli,
            config: json!({"name": "Local CLI"}),
            enabled: true,
            read_position: None,
            created_at: Utc::now(),
        })
        .await
        .expect("channel");
    let (_, _, channel_probe) = rpc_call(
        &harness,
        rpc_body(
            "health.test",
            json!({"target": format!("channel:{}", channel.id)}),
        ),
        Some(&viewer),
        Some(remote_addr(7224)),
    )
    .await;
    assert_eq!(channel_probe["result"]["ok"], true);
    assert!(
        channel_probe["result"]["detail"]
            .as_str()
            .unwrap()
            .contains("configuration probe only")
    );
}
