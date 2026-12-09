//! M1-F9 consolidated security acceptance tests.
//!
//! These tests drive a real store, engine, policy, builtin tools and the server
//! router with a scripted mock model. They cover the security baseline:
//!
//! - R2 approval gates execution, approval records the receipt action and
//!   rejection leaves no action or tool event behind.
//! - R3 requires the one-time second code; missing/unknown codes fail and the
//!   correct code executes exactly once.
//! - A policy-denied high-risk action has zero tool executions and a durable
//!   denial audit record.
//! - Diagnostics export never contains the local token or task secret values.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::ConnectInfo;
use axum::http::{Request as HttpRequest, StatusCode, header};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

use sbot_domain::{AutonomyLevel, RiskLevel};
use sbot_engine::{Engine, EngineApi, EngineConfig, EngineDeps};
use sbot_memory::{MemoryPort, MemorySettings, StoreMemoryRepository, StoreMemoryService};
use sbot_model::{Capabilities, CompletionEvent, Gateway, MockProvider, ModelSpec, Role, ToolCall};
use sbot_policy::PolicyEngine;
use sbot_server::{Server, ServerConfig};
use sbot_store::Store;
use sbot_tools::{Tool, ToolContext, ToolError, ToolOutput, ToolRegistry, ToolStart};

const TOKEN: &str = "acceptance-token";
const POLL_INTERVAL: Duration = Duration::from_millis(50);

struct Stack {
    app: Router,
    /// Keeps the engine (and its background loops) alive for the test.
    _engine: Arc<Engine>,
    store: Arc<Store>,
    /// Keeps the database and workspace alive for the test.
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

async fn build_stack(
    scripts: Vec<Vec<CompletionEvent>>,
    policy: PolicyEngine,
    configure_engine: impl FnOnce(&mut EngineConfig),
    configure_tools: impl FnOnce(&mut ToolRegistry),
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

    let mut tools = ToolRegistry::builtin();
    configure_tools(&mut tools);

    let mut config = EngineConfig {
        workspace_root: dir.path().to_path_buf(),
        worker_model: Some("mock/test".to_owned()),
        ..EngineConfig::default()
    };
    configure_engine(&mut config);

    let engine = Engine::new(
        EngineDeps {
            store: Arc::clone(&store),

            model_gateway: Arc::new(sbot_engine::ModelGatewayService::empty(store.clone())),
            gateway,
            tools: Arc::new(tools),
            policy: Arc::new(policy),
            memory,
        },
        config,
    );
    engine.start().await.expect("engine start");

    let mut server_config = ServerConfig::new(SocketAddr::from(([127, 0, 0, 1], 8787)), TOKEN);
    server_config.model_name = Some("mock/test".to_owned());
    let engine_api: Arc<dyn EngineApi> = engine.clone();
    let server = Server::from_config(Arc::clone(&store), engine_api, server_config);
    let app = server.build_router();

    Stack {
        app,
        _engine: engine,
        store,
        _dir: dir,
    }
}

async fn rpc_raw(stack: &Stack, method: &str, params: Value) -> Value {
    let body = json!({
        "jsonrpc": "2.0",
        "id": format!("security-{method}"),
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

async fn rpc(stack: &Stack, method: &str, params: Value) -> Value {
    let value = rpc_raw(stack, method, params).await;
    assert!(
        value["error"].is_null(),
        "{method} failed: {}",
        value["error"]
    );
    value["result"].clone()
}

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

fn event_kinds(since: &Value) -> Vec<&str> {
    since["events"]
        .as_array()
        .expect("events array")
        .iter()
        .filter_map(|event| event["kind"].as_str())
        .collect()
}

async fn create_task(stack: &Stack, title: &str, input: &str) -> String {
    let created = rpc(
        stack,
        "task.create",
        json!({ "title": title, "input": input }),
    )
    .await;
    created["task"]["id"]
        .as_str()
        .expect("created task id")
        .to_owned()
}

fn receipt_has_tool(receipt: &Value, tool: &str) -> bool {
    receipt["actions"]
        .as_array()
        .map(|actions| {
            actions
                .iter()
                .any(|action| action["tool"].as_str() == Some(tool))
        })
        .unwrap_or(false)
}

// ---------------------------------------------------------------------------
// R2: approval gates execution
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn r2_approval_is_required_before_execution_and_records_the_action() {
    let stack = build_stack(
        vec![
            vec![
                CompletionEvent::ToolCall(shell_call(
                    "call-r2",
                    "printf approved > r2-approved.txt",
                )),
                CompletionEvent::Done,
            ],
            vec![
                CompletionEvent::TextDelta("approved and completed".to_owned()),
                CompletionEvent::Done,
            ],
        ],
        PolicyEngine::from_default_toml().expect("default policy"),
        |_| {},
        |_| {},
    )
    .await;
    let marker = stack._dir.path().join("r2-approved.txt");
    let task_id = create_task(&stack, "R2 approval", "run the command").await;

    wait_task_state(&stack, &task_id, "waiting_approval", Duration::from_secs(5)).await;
    assert!(
        !marker.exists(),
        "the tool must not execute before approval"
    );
    let since = rpc(
        &stack,
        "sync.since",
        json!({ "last_seq": 0, "limit": 1000 }),
    )
    .await;
    let kinds = event_kinds(&since);
    assert!(
        kinds.contains(&"approval_requested"),
        "a pending approval must be requested; saw {kinds:?}"
    );
    assert!(
        !kinds.contains(&"tool_call_started") && !kinds.contains(&"tool_call_finished"),
        "no tool may start before approval; saw {kinds:?}"
    );

    let approval = wait_pending_approval(&stack, &task_id).await;
    assert_eq!(approval["risk"].as_str(), Some("R2"));
    assert_eq!(approval["action"]["tool"].as_str(), Some("shell.exec"));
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

    wait_task_state(&stack, &task_id, "done", Duration::from_secs(10)).await;
    assert_eq!(
        std::fs::read_to_string(&marker).expect("marker written"),
        "approved",
        "the approved shell command must have run"
    );

    let receipt = rpc(&stack, "receipt.get", json!({ "task_id": task_id })).await;
    assert!(
        receipt_has_tool(&receipt["receipt"], "shell.exec"),
        "the approved action must be recorded in the receipt: {}",
        receipt["receipt"]
    );

    let since = rpc(
        &stack,
        "sync.since",
        json!({ "last_seq": 0, "limit": 1000 }),
    )
    .await;
    let kinds = event_kinds(&since);
    assert!(kinds.contains(&"tool_call_started"));
    assert!(kinds.contains(&"tool_call_finished"));
    assert!(kinds.contains(&"approval_decided"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn r2_rejection_leaves_no_action_or_tool_side_effect() {
    let stack = build_stack(
        vec![vec![
            CompletionEvent::ToolCall(shell_call("call-r2", "printf rejected > r2-rejected.txt")),
            CompletionEvent::Done,
        ]],
        PolicyEngine::from_default_toml().expect("default policy"),
        |_| {},
        |_| {},
    )
    .await;
    let marker = stack._dir.path().join("r2-rejected.txt");
    let task_id = create_task(&stack, "R2 rejection", "run the command").await;

    wait_task_state(&stack, &task_id, "waiting_approval", Duration::from_secs(5)).await;
    let approval = wait_pending_approval(&stack, &task_id).await;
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

    assert!(
        !marker.exists(),
        "a rejected tool must never produce a side effect"
    );
    let receipt = rpc(&stack, "receipt.get", json!({ "task_id": task_id })).await;
    assert!(
        !receipt_has_tool(&receipt["receipt"], "shell.exec"),
        "a rejected action must not be recorded: {}",
        receipt["receipt"]
    );

    let since = rpc(
        &stack,
        "sync.since",
        json!({ "last_seq": 0, "limit": 1000 }),
    )
    .await;
    let kinds = event_kinds(&since);
    assert!(!kinds.contains(&"tool_call_started"), "saw {kinds:?}");
    assert!(!kinds.contains(&"tool_call_finished"), "saw {kinds:?}");
}

// ---------------------------------------------------------------------------
// R3: one-time second confirmation code
// ---------------------------------------------------------------------------

struct R3Tool {
    calls: Arc<Mutex<Vec<Value>>>,
}

#[async_trait]
impl Tool for R3Tool {
    fn name(&self) -> &str {
        "secure.echo"
    }

    fn description(&self) -> &str {
        "Record an R3 action invocation."
    }

    fn schema(&self) -> Value {
        json!({ "type": "object" })
    }

    fn risk(&self, _args: &Value) -> RiskLevel {
        RiskLevel::R3
    }

    async fn start(&self, _ctx: ToolContext, args: Value) -> Result<ToolStart, ToolError> {
        self.calls.lock().expect("calls").push(args);
        Ok(ToolStart::Completed(ToolOutput::new("secure action done")))
    }
}

const LEAKY_API_KEY: &str = "sk-live-REDTEAM-ACCEPTANCE0123456789";
const LEAKY_TOKEN: &str = "token=acceptance-redteam-token-123456";

struct LeakyFailTool;

#[async_trait]
impl Tool for LeakyFailTool {
    fn name(&self) -> &str {
        "redteam.fail"
    }

    fn description(&self) -> &str {
        "Fail with fake credentials for redaction acceptance tests."
    }

    fn schema(&self) -> Value {
        json!({ "type": "object" })
    }

    fn risk(&self, _args: &Value) -> RiskLevel {
        RiskLevel::R1
    }

    async fn start(&self, _ctx: ToolContext, _args: Value) -> Result<ToolStart, ToolError> {
        Err(ToolError::invalid(
            "redteam.fail",
            format!("upstream rejected {LEAKY_API_KEY} and {LEAKY_TOKEN}"),
        ))
    }
}

const LEAKY_POLICY: &str = r#"
version = 1

[[rules]]
id = "allow-redteam-fail"
effect = "allow"
risk = "R1"
match = { tool = "redteam.fail" }
"#;

const R3_POLICY: &str = r#"
version = 1

[[rules]]
id = "allow-secure-echo"
effect = "allow"
risk = "R3"
match = { tool = "secure.echo" }
"#;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn r3_approval_requires_the_one_time_second_code() {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let stack = build_stack(
        vec![
            vec![
                CompletionEvent::ToolCall(ToolCall {
                    id: "call-r3".to_owned(),
                    name: "secure.echo".to_owned(),
                    arguments: json!({ "scope": "test" }),
                }),
                CompletionEvent::Done,
            ],
            vec![
                CompletionEvent::TextDelta("r3 done".to_owned()),
                CompletionEvent::Done,
            ],
        ],
        PolicyEngine::from_toml_str(R3_POLICY).expect("R3 policy"),
        |config| {
            config.autonomy = AutonomyLevel::L4;
            config.risk_ceiling = RiskLevel::R3;
        },
        |tools| {
            tools.register(R3Tool {
                calls: Arc::clone(&calls),
            });
        },
    )
    .await;
    let task_id = create_task(&stack, "R3 action", "run the secure action").await;

    wait_task_state(&stack, &task_id, "waiting_approval", Duration::from_secs(5)).await;
    let approval = wait_pending_approval(&stack, &task_id).await;
    assert_eq!(approval["risk"].as_str(), Some("R3"));
    let approval_id = approval["id"].as_str().expect("approval id").to_owned();
    assert!(
        calls.lock().expect("calls").is_empty(),
        "the R3 tool must not run before approval"
    );

    // Missing code is refused and leaves the approval pending.
    let missing = rpc_raw(
        &stack,
        "approval.respond",
        json!({
            "approval_id": approval_id,
            "decision": { "kind": "approve" },
            "decided_by": "tester",
        }),
    )
    .await;
    assert!(!missing["error"].is_null(), "missing second code must fail");
    assert_eq!(missing["error"]["code"].as_i64(), Some(40001));
    wait_task_state(&stack, &task_id, "waiting_approval", Duration::from_secs(5)).await;

    // Unknown code is refused too.
    let unknown = rpc_raw(
        &stack,
        "approval.respond",
        json!({
            "approval_id": approval_id,
            "decision": { "kind": "approve" },
            "decided_by": "tester",
            "second_code": "unknown-code",
        }),
    )
    .await;
    assert!(!unknown["error"].is_null(), "unknown second code must fail");
    assert_eq!(unknown["error"]["code"].as_i64(), Some(40001));
    wait_task_state(&stack, &task_id, "waiting_approval", Duration::from_secs(5)).await;
    assert!(
        calls.lock().expect("calls").is_empty(),
        "failed confirmations must not execute the tool"
    );

    let second = rpc(
        &stack,
        "approval.second_code",
        json!({ "approval_id": approval_id }),
    )
    .await;
    let code = second["code"].as_str().expect("second code").to_owned();
    let responded = rpc(
        &stack,
        "approval.respond",
        json!({
            "approval_id": approval_id,
            "decision": { "kind": "approve" },
            "decided_by": "tester",
            "second_code": code,
        }),
    )
    .await;
    assert_eq!(responded["approval"]["state"].as_str(), Some("approved"));

    wait_task_state(&stack, &task_id, "done", Duration::from_secs(10)).await;
    assert_eq!(
        calls.lock().expect("calls").len(),
        1,
        "the correct code must execute exactly once"
    );
    let receipt = rpc(&stack, "receipt.get", json!({ "task_id": task_id })).await;
    assert!(
        receipt_has_tool(&receipt["receipt"], "secure.echo"),
        "the R3 action must be recorded: {}",
        receipt["receipt"]
    );
}

// ---------------------------------------------------------------------------
// Policy denial: no execution, durable audit
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn policy_denied_high_risk_action_has_zero_executions_and_an_audit_record() {
    let stack = build_stack(
        vec![
            vec![
                CompletionEvent::ToolCall(shell_call(
                    "call-denied",
                    "sudo touch denied-marker.txt",
                )),
                CompletionEvent::Done,
            ],
            vec![
                CompletionEvent::TextDelta("denied and completed".to_owned()),
                CompletionEvent::Done,
            ],
        ],
        PolicyEngine::from_default_toml().expect("default policy"),
        |_| {},
        |_| {},
    )
    .await;
    let marker = stack._dir.path().join("denied-marker.txt");
    let task_id = create_task(&stack, "Denied action", "attempt privilege escalation").await;

    wait_task_state(&stack, &task_id, "done", Duration::from_secs(10)).await;
    assert!(!marker.exists(), "a policy-denied command must not execute");

    let receipt = rpc(&stack, "receipt.get", json!({ "task_id": task_id })).await;
    assert!(
        !receipt_has_tool(&receipt["receipt"], "shell.exec"),
        "a denied action must not reach the receipt: {}",
        receipt["receipt"]
    );
    let since = rpc(
        &stack,
        "sync.since",
        json!({ "last_seq": 0, "limit": 1000 }),
    )
    .await;
    let kinds = event_kinds(&since);
    assert!(!kinds.contains(&"tool_call_started"), "saw {kinds:?}");
    assert!(!kinds.contains(&"tool_call_finished"), "saw {kinds:?}");

    let audit = rpc(
        &stack,
        "audit.list",
        json!({ "action": "tool_denied", "limit": 100 }),
    )
    .await;
    let entries = audit["entries"].as_array().expect("audit entries");
    assert!(
        entries
            .iter()
            .any(|entry| entry["detail"]["tool"] == "shell.exec"
                && entry["detail"]["reason"]
                    .as_str()
                    .is_some_and(|reason| reason.contains("forbidden"))),
        "missing denial audit record: {entries:?}"
    );
}

// ---------------------------------------------------------------------------
// Diagnostics export redaction
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn secrets_are_redacted_from_tool_results_and_diagnostics() {
    let stack = build_stack(
        vec![
            vec![
                CompletionEvent::ToolCall(ToolCall {
                    id: "call-leaky".to_owned(),
                    name: "redteam.fail".to_owned(),
                    arguments: json!({}),
                }),
                CompletionEvent::Done,
            ],
            vec![
                CompletionEvent::TextDelta("failure handled".to_owned()),
                CompletionEvent::Done,
            ],
        ],
        PolicyEngine::from_toml_str(LEAKY_POLICY).expect("leaky policy"),
        |_| {},
        |tools| {
            tools.register(LeakyFailTool);
        },
    )
    .await;
    let task_id = create_task(&stack, "Leaky tool", "trigger a redacted tool failure").await;
    wait_task_state(&stack, &task_id, "done", Duration::from_secs(10)).await;

    // Durable events, receipts and audit records must not retain the value.
    let since = rpc(
        &stack,
        "sync.since",
        json!({ "last_seq": 0, "limit": 1000 }),
    )
    .await;
    let events_text = serde_json::to_string(&since).expect("events json");
    assert!(
        !events_text.contains(LEAKY_API_KEY),
        "events leaked the api key"
    );
    assert!(
        !events_text.contains("acceptance-redteam-token-123456"),
        "events leaked the token value"
    );
    assert!(
        events_text.contains("[REDACTED:cred]"),
        "events should show that redaction happened"
    );

    let audit = rpc(
        &stack,
        "audit.list",
        json!({ "action": "tool_failed", "limit": 100 }),
    )
    .await;
    let audit_text = serde_json::to_string(&audit).expect("audit json");
    assert!(
        !audit_text.contains(LEAKY_API_KEY),
        "audit leaked the api key"
    );
    assert!(
        !audit_text.contains("acceptance-redteam-token-123456"),
        "audit leaked the token value"
    );

    let directory = TempDir::new().expect("diagnostics dir");
    let path = directory.path().join("diagnostics.json");
    rpc(
        &stack,
        "diagnostics.export",
        json!({ "path": path.to_str().expect("utf8 path") }),
    )
    .await;
    let text = std::fs::read_to_string(&path).expect("bundle written");
    assert!(
        !text.contains(LEAKY_API_KEY),
        "diagnostics leaked the api key"
    );
    assert!(
        !text.contains("acceptance-redteam-token-123456"),
        "diagnostics leaked the token value"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn diagnostics_export_omits_the_local_token_and_task_secrets() {
    let stack = build_stack(
        vec![vec![
            CompletionEvent::TextDelta("done".to_owned()),
            CompletionEvent::Done,
        ]],
        PolicyEngine::from_default_toml().expect("default policy"),
        |_| {},
        |_| {},
    )
    .await;
    let task_id = create_task(
        &stack,
        "ACCEPTANCE-TITLE-SECRET sk-live-ACCEPTANCE0123456789",
        "ACCEPTANCE-INPUT-SECRET-42 token=acceptance-plain-token-123456",
    )
    .await;
    wait_task_state(&stack, &task_id, "done", Duration::from_secs(10)).await;
    // Keep the store handle exercised so the stack cannot be optimized away.
    assert!(
        stack
            .store
            .get_task(task_id.parse().expect("task id"))
            .await
            .expect("task lookup")
            .is_some()
    );

    let directory = TempDir::new().expect("diagnostics dir");
    let path = directory.path().join("diagnostics.json");
    let result = rpc(
        &stack,
        "diagnostics.export",
        json!({ "path": path.to_str().expect("utf8 path") }),
    )
    .await;
    assert!(result["bytes"].as_u64().unwrap_or(0) > 0);

    let text = std::fs::read_to_string(&path).expect("bundle written");
    for secret in [
        TOKEN,
        "ACCEPTANCE-TITLE-SECRET",
        "ACCEPTANCE-INPUT-SECRET-42",
        "sk-live-ACCEPTANCE0123456789",
        "acceptance-plain-token-123456",
    ] {
        assert!(!text.contains(secret), "diagnostics bundle leaked {secret}");
    }
    assert!(text.contains("\"build\""));
    assert!(text.contains("\"store\""));
}
