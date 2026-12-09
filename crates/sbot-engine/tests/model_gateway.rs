//! Model gateway document and hot-reload behavior.

use std::sync::Arc;

use sbot_engine::{EngineError, ModelGatewayService, ModelProbeResult, ModelProviderInput};
use sbot_model::{
    AuthKind, Capabilities, Gateway, MODEL_GATEWAY_SETTING_KEY, ModelGatewayRecord, ModelSpec,
    Protocol,
};
use sbot_store::Store;

struct Fixture {
    _dir: tempfile::TempDir,
    store: Arc<Store>,
    gateway: Arc<Gateway>,
    service: ModelGatewayService,
}

async fn fixture() -> Fixture {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = Arc::new(Store::open(dir.path().join("gateway.db")).expect("store"));
    let gateway = Arc::new(Gateway::empty());
    let service = ModelGatewayService::new(store.clone(), ModelGatewayRecord::default(), "test");
    Fixture {
        _dir: dir,
        store,
        gateway,
        service,
    }
}

fn spec(id: &str) -> ModelSpec {
    ModelSpec {
        id: id.to_owned(),
        display_name: id.to_owned(),
        enabled: true,
        context_window: 32_000,
        max_output_tokens: 4_000,
        capabilities: Capabilities {
            streaming: true,
            tool_calls: true,
            parallel_tool_calls: true,
            vision: false,
            reasoning: false,
            json_mode: true,
            embeddings: false,
        },
        pricing: None,
        reasoning: None,
    }
}

fn provider_input(id: &str, base_url: &str, model: &str) -> ModelProviderInput {
    ModelProviderInput {
        id: id.to_owned(),
        display_name: id.to_owned(),
        template_id: None,
        protocol: Protocol::OpenAiChat,
        base_url: base_url.to_owned(),
        auth: AuthKind::Bearer,
        api_key_env: None,
        enabled: true,
        timeout_secs: 30,
        headers: Default::default(),
        session_header: None,
        user_agent: None,
        models: vec![spec(model)],
        api_key: Some("sk-local-test".to_owned()),
        clear_api_key: false,
    }
}

#[tokio::test]
async fn saves_provider_binds_roles_and_hot_installs() {
    let fixture = fixture().await;
    let view = fixture
        .service
        .save_provider(
            &fixture.gateway,
            provider_input("local", "https://local.test/v1", "chat"),
        )
        .await
        .expect("save provider");
    assert_eq!(view.providers.len(), 1);
    assert!(view.providers[0].has_key);
    assert_eq!(view.providers[0].key_source, "local");

    assert!(
        fixture.gateway.resolve("local/chat").is_ok(),
        "new provider is usable without restarting"
    );
    assert_eq!(view.default_model.as_deref(), Some("local/chat"));
    assert!(
        fixture.gateway.resolve("").is_ok(),
        "the first provider becomes the default when no role was bound"
    );

    let view = fixture
        .service
        .set_role(&fixture.gateway, "worker", Some("local/chat".to_owned()))
        .await
        .expect("bind worker");
    assert_eq!(
        view.roles.get("worker").map(String::as_str),
        Some("local/chat")
    );
    assert_eq!(
        fixture
            .gateway
            .role_model(sbot_model::Role::Worker)
            .as_deref(),
        Some("local/chat")
    );

    let persisted = fixture
        .store
        .get_app_setting(MODEL_GATEWAY_SETTING_KEY)
        .await
        .expect("read setting")
        .expect("setting");
    assert_eq!(persisted["credentials"]["local"], "sk-local-test");
    assert!(
        persisted["config"]["providers"][0].get("api_key").is_none(),
        "provider config must not serialize the key"
    );
}

#[tokio::test]
async fn deleting_or_disabling_a_referenced_provider_requires_force() {
    let fixture = fixture().await;
    fixture
        .service
        .save_provider(
            &fixture.gateway,
            provider_input("local", "https://local.test/v1", "chat"),
        )
        .await
        .expect("save");
    fixture
        .service
        .set_role(&fixture.gateway, "worker", Some("local/chat".to_owned()))
        .await
        .expect("bind");

    let error = fixture
        .service
        .delete_provider(&fixture.gateway, "local", false)
        .await
        .expect_err("in use");
    match error {
        EngineError::InvalidState(message) => assert!(message.contains("model_in_use")),
        other => panic!("unexpected error: {other}"),
    }

    let error = fixture
        .service
        .set_provider_enabled(&fixture.gateway, "local", false, false)
        .await
        .expect_err("in use");
    assert!(matches!(error, EngineError::InvalidState(_)));

    let view = fixture
        .service
        .set_provider_enabled(&fixture.gateway, "local", false, true)
        .await
        .expect("force disable");
    assert!(!view.providers[0].enabled);
    assert!(!view.roles.contains_key("worker"));
    assert!(
        fixture.gateway.resolve("worker").is_err(),
        "disabled provider must not serve the role"
    );

    fixture
        .service
        .delete_provider(&fixture.gateway, "local", true)
        .await
        .expect("force delete");
    assert!(fixture.service.view().providers.is_empty());
}

#[tokio::test]
async fn enabled_provider_requires_a_key_and_a_model() {
    let fixture = fixture().await;
    let mut input = provider_input("local", "https://local.test/v1", "chat");
    input.api_key = None;
    let error = fixture
        .service
        .save_provider(&fixture.gateway, input)
        .await
        .expect_err("missing key");
    assert!(matches!(error, EngineError::Validation(_)));

    let mut input = provider_input("local", "https://local.test/v1", "chat");
    input.models.clear();
    let error = fixture
        .service
        .save_provider(&fixture.gateway, input)
        .await
        .expect_err("missing model");
    assert!(matches!(error, EngineError::Validation(_)));
}

#[tokio::test]
async fn invalid_role_reference_is_rejected_and_state_is_untouched() {
    let fixture = fixture().await;
    fixture
        .service
        .save_provider(
            &fixture.gateway,
            provider_input("local", "https://local.test/v1", "chat"),
        )
        .await
        .expect("save");
    let error = fixture
        .service
        .set_role(&fixture.gateway, "worker", Some("missing/model".to_owned()))
        .await
        .expect_err("unknown model");
    assert!(matches!(error, EngineError::Validation(_)));
    assert!(fixture.service.view().roles.is_empty());
}

#[tokio::test]
async fn reorder_requires_every_provider_once() {
    let fixture = fixture().await;
    for id in ["alpha", "beta"] {
        fixture
            .service
            .save_provider(
                &fixture.gateway,
                provider_input(id, "https://local.test/v1", "chat"),
            )
            .await
            .expect("save");
    }
    let view = fixture
        .service
        .reorder_providers(
            &fixture.gateway,
            vec!["beta".to_owned(), "alpha".to_owned()],
        )
        .await
        .expect("reorder");
    assert_eq!(
        view.providers
            .iter()
            .map(|provider| provider.id.as_str())
            .collect::<Vec<_>>(),
        vec!["beta", "alpha"]
    );

    let error = fixture
        .service
        .reorder_providers(&fixture.gateway, vec!["beta".to_owned()])
        .await
        .expect_err("missing provider");
    assert!(matches!(error, EngineError::Validation(_)));
}

#[tokio::test]
async fn disabled_provider_test_reports_disabled() {
    let fixture = fixture().await;
    let mut input = provider_input("local", "https://local.test/v1", "chat");
    input.enabled = false;
    fixture
        .service
        .save_provider(&fixture.gateway, input)
        .await
        .expect("save disabled");
    let result = fixture
        .service
        .test_provider(&fixture.gateway, "local", None)
        .await
        .expect("probe result");
    assert_eq!(
        result,
        ModelProbeResult {
            ok: false,
            provider_id: "local".to_owned(),
            model_id: None,
            latency_ms: 0,
            category: "disabled".to_owned(),
            detail: "provider is disabled; enable it before testing".to_owned(),
        }
    );
}

#[tokio::test]
async fn fetch_models_reads_the_saved_endpoint() {
    use axum::Router;
    use axum::routing::get;

    async fn models() -> axum::Json<serde_json::Value> {
        axum::Json(serde_json::json!({
            "data": [
                {
                    "id": "chat",
                    "name": "Chat",
                    "capabilities": {
                        "reasoning": { "supported": true, "effort": ["low", "high", "max"] }
                    }
                },
                { "id": "embed" }
            ]
        }))
    }

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("listener");
    let addr = listener.local_addr().expect("addr");
    let app = Router::new().route("/v1/models", get(models));
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let fixture = fixture().await;
    let mut input = provider_input("local", &format!("http://{addr}/v1"), "chat");
    input.enabled = false;
    fixture
        .service
        .save_provider(&fixture.gateway, input)
        .await
        .expect("save");
    let models = fixture
        .service
        .fetch_models("local")
        .await
        .expect("fetch models");
    assert_eq!(models.len(), 2);
    assert_eq!(models[0].id, "chat");
    assert_eq!(models[0].display_name.as_deref(), Some("Chat"));
    assert_eq!(
        models[0]
            .reasoning
            .as_ref()
            .expect("reasoning")
            .levels,
        vec![
            sbot_domain::ReasoningEffort::Low,
            sbot_domain::ReasoningEffort::High,
            sbot_domain::ReasoningEffort::Max,
        ]
    );
    assert_eq!(models[1].id, "embed");
}
