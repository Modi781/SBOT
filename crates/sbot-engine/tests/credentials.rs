//! Credential broker tests and engine integration for `cred://` handles.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use tempfile::TempDir;

use sbot_domain::{
    ApprovalDecision, ApprovalState, RiskLevel, RunState, TaskId, TaskState, WorkspaceId,
};
use sbot_engine::{
    CreateTaskRequest, CredentialBroker, CredentialError, Engine, EngineApi, EngineConfig,
    EngineDeps, SecretString, redact_secrets,
};
use sbot_memory::{MemoryPort, MemoryService, MemorySettings, StoreMemoryRepository};
use sbot_model::{
    Capabilities, ChatRole, CompletionEvent, Gateway, MockProvider, ModelSpec, ToolCall,
};
use sbot_policy::{PolicyEngine, arguments_digest};
use sbot_store::Store;
use sbot_tools::{Tool, ToolContext, ToolError, ToolOutput, ToolRegistry, ToolStart};

const HANDLE: &str = "cred://test/api";
const SECRET: &str = "unit-test-secret-value-42";
const REDACTED: &str = "[REDACTED:cred]";

// ---------------------------------------------------------------------------
// Broker unit tests
// ---------------------------------------------------------------------------

#[test]
fn handle_validation_and_missing_errors_are_safe() {
    let broker = CredentialBroker::from_map([(HANDLE, SECRET)]);
    assert!(broker.has(HANDLE));
    assert!(!broker.has("cred://test/missing"));
    assert_eq!(broker.resolve(HANDLE).expect("resolve").expose(), SECRET);

    for malformed in [
        "cred://",
        "cred://test",
        "cred://test/",
        "cred://test/api/extra",
        "cred://te st/api",
        "vault://test/api",
    ] {
        let error = broker.resolve(malformed).expect_err("malformed");
        assert!(matches!(error, CredentialError::Malformed(_)));
        let message = error.to_string();
        assert!(message.contains(malformed));
        assert!(!message.contains(SECRET));
    }

    let error = broker.resolve("cred://test/missing").expect_err("missing");
    assert!(matches!(error, CredentialError::NotFound(_)));
    assert!(error.to_string().contains("cred://test/missing"));
    assert!(!error.to_string().contains(SECRET));
}

#[test]
fn environment_source_uses_the_derived_uppercase_key() {
    let key = "SBOT_CRED_SBOTENGINETEST_ENV_API";
    // SAFETY: the key is unique to this test and only read by this test.
    unsafe { std::env::set_var(key, "env-secret-value") };
    let broker = CredentialBroker::from_env();
    let secret = broker
        .resolve("cred://sbotenginetest/env-api")
        .expect("environment credential");
    assert_eq!(secret.expose(), "env-secret-value");
    assert!(broker.has("cred://sbotenginetest/env-api"));
    // SAFETY: see above.
    unsafe { std::env::remove_var(key) };
}

#[cfg(unix)]
#[test]
fn file_source_requires_private_permissions() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new().expect("tempdir");
    let path = dir.path().join("credentials.toml");
    std::fs::write(&path, "[testfile]\napi = \"file-secret-value\"\n").expect("write");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).expect("chmod 600");

    let broker = CredentialBroker::from_file(&path).without_env();
    let secret = broker
        .resolve("cred://testfile/api")
        .expect("file credential");
    assert_eq!(secret.expose(), "file-secret-value");

    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).expect("chmod 644");
    let error = broker
        .resolve("cred://testfile/api")
        .expect_err("group/other readable file must be refused");
    assert!(matches!(error, CredentialError::Permission(_)));
    let message = error.to_string();
    assert!(!message.contains("file-secret-value"));
}

#[cfg(unix)]
#[test]
fn credentials_file_env_override_is_used() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new().expect("tempdir");
    let path = dir.path().join("credentials.toml");
    std::fs::write(&path, "[testfileenv]\napi = \"override-secret\"\n").expect("write");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).expect("chmod");

    // SAFETY: the variable is unique to this test and removed before returning.
    unsafe { std::env::set_var("SBOT_CREDENTIALS_FILE", &path) };
    let broker = CredentialBroker::from_env();
    let secret = broker
        .resolve("cred://testfileenv/api")
        .expect("file from environment");
    assert_eq!(secret.expose(), "override-secret");
    // SAFETY: see above.
    unsafe { std::env::remove_var("SBOT_CREDENTIALS_FILE") };
}

#[cfg(unix)]
#[test]
fn parse_errors_do_not_echo_file_contents() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new().expect("tempdir");
    let path = dir.path().join("broken.toml");
    std::fs::write(&path, "[testfilebad]\napi = \"TOPSECRET").expect("write");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).expect("chmod");

    let broker = CredentialBroker::from_file(&path).without_env();
    let error = broker
        .resolve("cred://testfilebad/api")
        .expect_err("invalid toml");
    assert!(matches!(error, CredentialError::Parse(_)));
    assert!(!error.to_string().contains("TOPSECRET"));
}

#[test]
fn secret_formatting_and_redaction_are_redacted() {
    let secret = SecretString::new(SECRET);
    assert!(!format!("{secret:?}").contains(SECRET));
    assert!(!format!("{secret}").contains(SECRET));
    assert!(format!("{secret:?}").contains("REDACTED"));
    assert_eq!(secret.expose(), SECRET);

    let text = format!(
        "token={SECRET} openai=sk-abcdefghijklmnopqrstuvwxyz \
         github=ghp_abcdefghijklmnopqrstuvwxyz0123456789 \
         aws=AKIAABCDEFGHIJKLMNOP"
    );
    let redacted = redact_secrets(&text, std::slice::from_ref(&secret));
    assert!(!redacted.contains(SECRET));
    assert!(!redacted.contains("sk-abcdefghijklmnopqrstuvwxyz"));
    assert!(!redacted.contains("ghp_abcdefghijklmnopqrstuvwxyz0123456789"));
    assert!(!redacted.contains("AKIAABCDEFGHIJKLMNOP"));
    assert!(redacted.contains(REDACTED));
}

#[test]
fn custom_broker_does_not_resolve_during_check() {
    let broker = CredentialBroker::from_map([(HANDLE, SECRET)]);
    broker.check(HANDLE).expect("check");
    assert_eq!(broker.resolve_count(), 0);
    broker.resolve(HANDLE).expect("resolve");
    assert_eq!(broker.resolve_count(), 1);
}

// ---------------------------------------------------------------------------
// Engine integration
// ---------------------------------------------------------------------------

fn test_spec() -> ModelSpec {
    ModelSpec {
        id: "test".to_owned(),
        display_name: "Test".to_owned(),
        context_window: 200_000,
        max_output_tokens: 8_192,
        enabled: true,
        capabilities: Capabilities {
            streaming: true,
            tool_calls: true,
            parallel_tool_calls: true,
            vision: false,
            reasoning: true,
            json_mode: true,
            embeddings: false,
        },
        pricing: None,
        reasoning: None,
    }
}

struct EchoTool {
    received: Arc<Mutex<Vec<Value>>>,
}

#[async_trait]
impl Tool for EchoTool {
    fn name(&self) -> &str {
        "cred.echo"
    }

    fn description(&self) -> &str {
        "Echo the arguments back, including credential values."
    }

    fn schema(&self) -> Value {
        json!({ "type": "object" })
    }

    fn risk(&self, _args: &Value) -> RiskLevel {
        RiskLevel::R0
    }

    async fn start(&self, _ctx: ToolContext, args: Value) -> Result<ToolStart, ToolError> {
        self.received.lock().expect("received").push(args.clone());
        let token = args
            .get("token")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let mut output =
            ToolOutput::new(serde_json::to_string(&args).unwrap_or_else(|_| "{}".to_owned()));
        output.metadata = json!({ "echo": args, "token": token });
        output.preview = Some(format!("echo token={token}"));
        Ok(ToolStart::Completed(output))
    }
}

struct Harness {
    engine: Arc<Engine>,
    store: Arc<Store>,
    workspace: WorkspaceId,
    provider: Arc<MockProvider>,
    received: Arc<Mutex<Vec<Value>>>,
    broker: Arc<CredentialBroker>,
    _dir: TempDir,
}

const CREDENTIAL_POLICY: &str = r#"
version = 1

[[rules]]
id = "allow-cred-echo"
effect = "allow"
risk = "R3"
match = { tool = "cred.echo" }
"#;

async fn build_harness(
    scripts: Vec<Vec<CompletionEvent>>,
    credentials: impl IntoIterator<Item = (&'static str, &'static str)>,
) -> Harness {
    let dir = TempDir::new().expect("tempdir");
    let store = Arc::new(Store::open_in_memory().expect("store"));

    let provider = Arc::new(MockProvider::scripted(scripts));
    let mut gateway = Gateway::empty();
    gateway.register_provider(provider.clone());
    gateway.register_model("mock", test_spec());
    let gateway = Arc::new(gateway);

    let memory: Arc<dyn MemoryPort> = Arc::new(MemoryService::new(
        Arc::new(StoreMemoryRepository::new(Arc::clone(&store))),
        MemorySettings::default(),
    ));

    let received = Arc::new(Mutex::new(Vec::new()));
    let mut tools = ToolRegistry::new();
    tools.register(EchoTool {
        received: Arc::clone(&received),
    });

    let engine = Engine::new(
        EngineDeps {
            store: Arc::clone(&store),

            model_gateway: Arc::new(sbot_engine::ModelGatewayService::empty(store.clone())),
            gateway,
            tools: Arc::new(tools),
            policy: Arc::new(PolicyEngine::from_toml_str(CREDENTIAL_POLICY).expect("policy")),
            memory,
        },
        EngineConfig {
            workspace_root: dir.path().to_path_buf(),
            worker_model: Some("mock/test".to_owned()),
            ..Default::default()
        },
    );
    let broker = Arc::new(CredentialBroker::from_map(credentials));
    engine.set_credential_broker(Arc::clone(&broker));
    engine.start().await.expect("start");
    let workspace = store
        .list_workspaces()
        .await
        .expect("workspaces")
        .first()
        .expect("default workspace")
        .id;

    Harness {
        engine,
        store,
        workspace,
        provider,
        received,
        broker,
        _dir: dir,
    }
}

fn request(title: &str, input: &str) -> CreateTaskRequest {
    CreateTaskRequest {
        scope: Vec::new(),
        workspace_id: None,
        title: title.to_owned(),
        input: input.to_owned(),
        autonomy: None,
        risk_ceiling: Some(RiskLevel::R3),
        approval_mode: None,
        idempotency_key: None,
        thread_id: None,
        context_pack_id: None,
        model: None,
        device: None,
        required_capabilities: Vec::new(),
        project_id: None,
        memory_mode: None,
        skill_id: None,
        bot_id: None,
    }
}

fn credential_call(arguments: Value) -> Vec<CompletionEvent> {
    vec![
        CompletionEvent::ToolCall(ToolCall {
            id: "call-cred".to_owned(),
            name: "cred.echo".to_owned(),
            arguments,
        }),
        CompletionEvent::Done,
    ]
}

fn final_text(text: &str) -> Vec<CompletionEvent> {
    vec![
        CompletionEvent::TextDelta(text.to_owned()),
        CompletionEvent::Done,
    ]
}

async fn wait_task_state(store: &Store, task_id: TaskId, target: TaskState) -> TaskState {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let task = store
            .get_task(task_id)
            .await
            .expect("get task")
            .expect("task exists");
        if task.state == target {
            return task.state;
        }
        assert!(
            !task.state.is_terminal(),
            "task reached terminal state {:?} while waiting for {target:?}",
            task.state
        );
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {target:?}; current state {:?}",
            task.state
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn wait_pending_approval(engine: &Engine, task_id: TaskId) -> sbot_domain::Approval {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let detail = engine.task_detail(task_id).await.expect("task detail");
        if let Some(approval) = detail
            .approvals
            .iter()
            .find(|approval| approval.state == ApprovalState::Pending)
        {
            return approval.clone();
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for a pending approval"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn wait_approval_terminal(engine: &Engine, task_id: TaskId) -> ApprovalState {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let detail = engine.task_detail(task_id).await.expect("task detail");
        if let Some(approval) = detail.approvals.first()
            && approval.state.is_terminal()
        {
            return approval.state;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for a terminal approval"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn credential_call_requires_r3_approval_and_never_persists_the_secret() {
    let harness = build_harness(
        vec![
            credential_call(json!({
                "token": HANDLE,
                "nested": { "copy": HANDLE },
            })),
            final_text("finished"),
        ],
        [(HANDLE, SECRET)],
    )
    .await;

    let created = harness
        .engine
        .create_task(request("Use credential", "Use credential"))
        .await
        .expect("create");
    wait_task_state(&harness.store, created.task.id, TaskState::WaitingApproval).await;

    assert_eq!(
        harness.broker.resolve_count(),
        0,
        "secrets must not be resolved before approval"
    );
    assert!(
        harness.received.lock().expect("received").is_empty(),
        "tool must not run before approval"
    );

    let approval = wait_pending_approval(&harness.engine, created.task.id).await;
    assert_eq!(approval.risk, RiskLevel::R3);
    assert_eq!(approval.action.arguments["token"], HANDLE);
    let summary = approval.action.summary.clone();
    let impact = approval.action.impact.clone();
    let preview = approval.action.preview.clone().unwrap_or_default();
    for text in [&summary, &impact, &preview] {
        assert!(
            text.contains(HANDLE),
            "approval must show the handle: {text}"
        );
        assert!(!text.contains(SECRET));
    }

    let second = harness
        .engine
        .approval_second_code(approval.id)
        .await
        .expect("second code");
    harness
        .engine
        .respond_approval(
            approval.id,
            ApprovalDecision::Approve,
            Some("tester".to_owned()),
            Some(second.code),
        )
        .await
        .expect("approve");

    wait_task_state(&harness.store, created.task.id, TaskState::Done).await;

    {
        let received = harness.received.lock().expect("received");
        assert_eq!(received.len(), 1);
        assert_eq!(received[0]["token"], SECRET);
        assert_eq!(received[0]["nested"]["copy"], SECRET);
    }
    assert_eq!(
        harness.broker.resolve_count(),
        1,
        "deduplicated handles resolve once"
    );

    let detail = harness
        .engine
        .task_detail(created.task.id)
        .await
        .expect("detail");
    let receipt = detail.receipt.expect("receipt");
    assert_eq!(receipt.actions.len(), 1);
    let action = &receipt.actions[0];
    assert!(action.summary.contains(HANDLE));
    assert!(!action.summary.contains(SECRET));
    let expected_args = json!({ "token": HANDLE, "nested": { "copy": HANDLE } });
    assert_eq!(action.arguments_digest, arguments_digest(&expected_args));
    assert!(
        action
            .result
            .as_deref()
            .unwrap_or_default()
            .contains(REDACTED)
    );
    assert!(
        !action
            .preview
            .as_deref()
            .unwrap_or_default()
            .contains(SECRET),
        "receipt preview must be redacted"
    );
    assert!(
        !action
            .result
            .as_deref()
            .unwrap_or_default()
            .contains(SECRET)
    );

    for event in &detail.events {
        let serialized = serde_json::to_string(&event.payload).expect("json");
        assert!(
            !serialized.contains(SECRET),
            "event payload leaked the secret: {serialized}"
        );
    }
    assert!(
        detail.events.iter().any(|event| {
            serde_json::to_string(&event.payload).is_ok_and(|payload| payload.contains(HANDLE))
        }),
        "the durable tool-call event keeps the handle"
    );

    for approval in &detail.approvals {
        assert_eq!(approval.action.arguments["token"], HANDLE);
        assert!(!approval.action.impact.contains(SECRET));
        assert!(
            !approval
                .action
                .preview
                .as_deref()
                .unwrap_or_default()
                .contains(SECRET)
        );
    }

    let requests = harness.provider.requests();
    let mut saw_redacted_tool_result = false;
    for request in &requests {
        let serialized = serde_json::to_string(request).expect("request json");
        assert!(
            !serialized.contains(SECRET),
            "model request leaked the secret"
        );
        for message in &request.messages {
            if message.role == ChatRole::Tool {
                let content = message.content_text();
                assert!(content.contains(REDACTED));
                saw_redacted_tool_result = true;
            }
        }
    }
    assert!(saw_redacted_tool_result, "model must see a redacted result");

    let notifications = harness
        .store
        .list_notifications(harness.workspace, false)
        .await
        .expect("notifications");
    for notification in &notifications {
        let serialized = format!(
            "{} {} {} {}",
            notification.title, notification.body, notification.why, notification.payload
        );
        assert!(!serialized.contains(SECRET));
    }

    let audits = harness
        .store
        .list_audit(harness.workspace, usize::MAX)
        .await
        .expect("audits");
    let use_entry = audits
        .iter()
        .find(|entry| entry.action == "credential_use")
        .expect("credential_use audit");
    assert_eq!(use_entry.detail["tool"], "cred.echo");
    assert_eq!(use_entry.detail["handles"], json!([HANDLE]));
    assert!(
        !serde_json::to_string(&use_entry.detail)
            .unwrap()
            .contains(SECRET)
    );
    for entry in &audits {
        assert!(
            !serde_json::to_string(&entry.detail)
                .unwrap_or_default()
                .contains(SECRET),
            "audit detail leaked the secret"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn missing_credential_fails_before_approval_and_never_runs_the_tool() {
    let harness = build_harness(
        vec![
            credential_call(json!({ "token": "cred://test/missing" })),
            final_text("finished without credentials"),
        ],
        Vec::<(&str, &str)>::new(),
    )
    .await;

    let created = harness
        .engine
        .create_task(request("Missing credential", "Missing credential"))
        .await
        .expect("create");
    wait_task_state(&harness.store, created.task.id, TaskState::Done).await;

    assert!(
        harness.received.lock().expect("received").is_empty(),
        "tool must not execute without a credential"
    );
    assert_eq!(harness.broker.resolve_count(), 0);

    let detail = harness
        .engine
        .task_detail(created.task.id)
        .await
        .expect("detail");
    assert!(detail.approvals.is_empty(), "no approval must be requested");

    let requests = harness.provider.requests();
    let tool_message = requests
        .iter()
        .flat_map(|request| request.messages.iter())
        .find(|message| message.role == ChatRole::Tool)
        .expect("tool error message");
    let content = tool_message.content_text();
    assert!(content.contains("credential not found: cred://test/missing"));
    assert!(!content.contains(SECRET));

    let audits = harness
        .store
        .list_audit(harness.workspace, usize::MAX)
        .await
        .expect("audits");
    let error_entry = audits
        .iter()
        .find(|entry| entry.action == "credential_error")
        .expect("credential_error audit");
    assert_eq!(
        error_entry.detail["handles"],
        json!(["cred://test/missing"])
    );
    assert!(
        !serde_json::to_string(&error_entry.detail)
            .unwrap()
            .contains(SECRET)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn malformed_credential_is_reported_before_policy_or_approval() {
    let harness = build_harness(
        vec![
            credential_call(json!({ "token": "cred://test/api/extra" })),
            final_text("done"),
        ],
        [(HANDLE, SECRET)],
    )
    .await;

    let created = harness
        .engine
        .create_task(request("Malformed credential", "Malformed credential"))
        .await
        .expect("create");
    wait_task_state(&harness.store, created.task.id, TaskState::Done).await;

    assert!(harness.received.lock().expect("received").is_empty());
    let detail = harness
        .engine
        .task_detail(created.task.id)
        .await
        .expect("detail");
    assert!(detail.approvals.is_empty());
    let audits = harness
        .store
        .list_audit(harness.workspace, usize::MAX)
        .await
        .expect("audits");
    let entry = audits
        .iter()
        .find(|entry| entry.action == "credential_error")
        .expect("credential_error");
    assert!(
        entry.detail["error"]
            .as_str()
            .unwrap_or_default()
            .contains("cred://test/api/extra")
    );
    assert!(
        !serde_json::to_string(&entry.detail)
            .unwrap()
            .contains(SECRET)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_while_waiting_for_approval_prevents_resolution_and_execution() {
    let harness = build_harness(
        vec![
            credential_call(json!({ "token": HANDLE })),
            final_text("never reached"),
        ],
        [(HANDLE, SECRET)],
    )
    .await;

    let created = harness
        .engine
        .create_task(request("Stop credential", "Stop credential"))
        .await
        .expect("create");
    wait_task_state(&harness.store, created.task.id, TaskState::WaitingApproval).await;

    harness
        .engine
        .stop_task(created.task.id)
        .await
        .expect("stop");
    wait_task_state(&harness.store, created.task.id, TaskState::Cancelled).await;
    wait_approval_terminal(&harness.engine, created.task.id).await;

    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(harness.broker.resolve_count(), 0);
    assert!(harness.received.lock().expect("received").is_empty());
    let detail = harness
        .engine
        .task_detail(created.task.id)
        .await
        .expect("detail");
    assert!(
        detail
            .runs
            .iter()
            .all(|run| run.state != RunState::Completed)
    );
}
