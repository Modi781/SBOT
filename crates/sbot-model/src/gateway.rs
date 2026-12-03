//! Model gateway: resolution, capability validation, routing and cost helpers.

use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use futures_util::stream::BoxStream;

use crate::ModelProvider;
use crate::anthropic::AnthropicProvider;
use crate::config::{Capabilities, ConfigError, GatewayConfig, ModelSpec, Protocol};
use crate::error::ModelError;
use crate::gemini::GeminiProvider;
use crate::openai::OpenAiCompatProvider;
use crate::responses::OpenAiResponsesProvider;
use crate::types::{Completion, CompletionEvent, CompletionRequest, EmbeddingRequest, Role, Usage};

/// A model resolved from a role or a `provider/model` reference.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedModel {
    pub provider_id: String,
    pub model_id: String,
    /// Catalog entry, or a conservative synthetic entry for unknown models.
    pub spec: ModelSpec,
    /// Whether the model was present in the configured catalog.
    pub known: bool,
}

impl ResolvedModel {
    pub fn reference(&self) -> String {
        format!("{}/{}", self.provider_id, self.model_id)
    }
}

/// Gateway holding providers, a default model, role routing and the catalog.
pub struct Gateway {
    providers: BTreeMap<String, Arc<dyn ModelProvider>>,
    catalog: BTreeMap<(String, String), ModelSpec>,
    default_model: Option<String>,
    roles: BTreeMap<Role, String>,
}

impl Gateway {
    pub fn empty() -> Self {
        Self {
            providers: BTreeMap::new(),
            catalog: BTreeMap::new(),
            default_model: None,
            roles: BTreeMap::new(),
        }
    }

    /// Build providers from configuration.
    pub fn new(config: GatewayConfig) -> Result<Self, ConfigError> {
        config.validate()?;
        let mut gateway = Self::empty();
        gateway.default_model = config.default_model.clone();

        for provider_config in &config.providers {
            let provider: Arc<dyn ModelProvider> = match provider_config.protocol {
                Protocol::OpenAiChat => {
                    Arc::new(OpenAiCompatProvider::from_config(provider_config)?)
                }
                Protocol::Anthropic => Arc::new(AnthropicProvider::from_config(provider_config)?),
                Protocol::OpenAiResponses => {
                    Arc::new(OpenAiResponsesProvider::from_config(provider_config)?)
                }
                Protocol::Gemini => Arc::new(GeminiProvider::from_config(provider_config)?),
            };
            gateway
                .providers
                .insert(provider_config.id.clone(), provider);
            for spec in &provider_config.models {
                gateway
                    .catalog
                    .insert((provider_config.id.clone(), spec.id.clone()), spec.clone());
            }
        }

        gateway.roles = config.role_map()?;
        Ok(gateway)
    }

    pub fn from_toml_str(text: &str) -> Result<Self, ConfigError> {
        Self::new(GatewayConfig::from_toml_str(text)?)
    }

    pub fn from_path(path: impl AsRef<Path>) -> Result<Self, ConfigError> {
        Self::new(GatewayConfig::from_path(path)?)
    }

    pub fn from_env() -> Result<Self, ConfigError> {
        Self::new(GatewayConfig::from_env()?)
    }

    pub fn register_provider(&mut self, provider: Arc<dyn ModelProvider>) -> &mut Self {
        self.providers.insert(provider.id().to_owned(), provider);
        self
    }

    pub fn register_model(&mut self, provider_id: impl Into<String>, spec: ModelSpec) -> &mut Self {
        self.catalog
            .insert((provider_id.into(), spec.id.clone()), spec);
        self
    }

    pub fn set_default_model(&mut self, model: impl Into<String>) -> &mut Self {
        self.default_model = Some(model.into());
        self
    }

    pub fn set_role_model(&mut self, role: Role, model: impl Into<String>) -> &mut Self {
        self.roles.insert(role, model.into());
        self
    }

    pub fn default_model(&self) -> Option<&str> {
        self.default_model.as_deref()
    }

    pub fn role_model(&self, role: Role) -> Option<&str> {
        self.roles.get(&role).map(String::as_str)
    }

    pub fn provider_ids(&self) -> Vec<&str> {
        self.providers.keys().map(String::as_str).collect()
    }

    pub fn model_spec(&self, provider_id: &str, model_id: &str) -> Option<&ModelSpec> {
        self.catalog
            .get(&(provider_id.to_owned(), model_id.to_owned()))
    }

    /// Resolve a role name, an empty string (default model) or a model
    /// reference. `provider/model` splits on the first slash only.
    pub fn resolve(&self, role_or_model: &str) -> Result<ResolvedModel, ModelError> {
        let target = role_or_model.trim();
        if target.is_empty() {
            let default = self.default_model.as_deref().ok_or_else(|| {
                ModelError::invalid_request("no model specified and no default_model configured")
            })?;
            return self.resolve_reference(default);
        }
        if let Some(role) = Role::parse(target) {
            let mapped = self.roles.get(&role).ok_or_else(|| {
                ModelError::invalid_request(format!("model role '{role}' is not configured"))
            })?;
            return self.resolve_reference(mapped);
        }
        self.resolve_reference(target)
    }

    fn resolve_reference(&self, reference: &str) -> Result<ResolvedModel, ModelError> {
        if let Some((provider_id, model_id)) = reference.split_once('/') {
            if provider_id.is_empty() || model_id.is_empty() {
                return Err(ModelError::invalid_request(format!(
                    "invalid model reference '{reference}'; expected provider/model"
                )));
            }
            if !self.providers.contains_key(provider_id) {
                return Err(ModelError::invalid_request(format!(
                    "unknown model provider '{provider_id}'"
                )));
            }
            let spec = self
                .catalog
                .get(&(provider_id.to_owned(), model_id.to_owned()))
                .cloned();
            let known = spec.is_some();
            return Ok(ResolvedModel {
                provider_id: provider_id.to_owned(),
                model_id: model_id.to_owned(),
                spec: spec.unwrap_or_else(|| conservative_spec(model_id)),
                known,
            });
        }

        let matches: Vec<(&(String, String), &ModelSpec)> = self
            .catalog
            .iter()
            .filter(|((provider_id, model_id), _)| {
                model_id == reference && self.providers.contains_key(provider_id)
            })
            .collect();
        match matches.as_slice() {
            [] => Err(ModelError::invalid_request(format!(
                "unknown model '{reference}'"
            ))),
            [(key, spec)] => Ok(ResolvedModel {
                provider_id: key.0.clone(),
                model_id: key.1.clone(),
                spec: (*spec).clone(),
                known: true,
            }),
            many => {
                let names = many
                    .iter()
                    .map(|(key, _)| format!("{}/{}", key.0, key.1))
                    .collect::<Vec<_>>()
                    .join(", ");
                Err(ModelError::invalid_request(format!(
                    "model '{reference}' is ambiguous; use provider/model (matches: {names})"
                )))
            }
        }
    }

    /// Resolve and validate in one step; `stream` uses this internally.
    pub fn resolve_and_validate(
        &self,
        role_or_model: &str,
        request: &CompletionRequest,
    ) -> Result<ResolvedModel, ModelError> {
        let resolved = self.resolve(role_or_model)?;
        self.validate_request(&resolved, request)?;
        Ok(resolved)
    }

    /// Pre-flight capability checks. Rejects fast instead of relying on
    /// provider-specific error messages.
    pub fn validate_request(
        &self,
        resolved: &ResolvedModel,
        request: &CompletionRequest,
    ) -> Result<(), ModelError> {
        let reference = resolved.reference();
        let capabilities = &resolved.spec.capabilities;

        if !capabilities.streaming {
            return Err(ModelError::unsupported(format!(
                "model '{reference}' does not support streaming"
            )));
        }
        if !request.tools.is_empty() && !capabilities.tool_calls {
            return Err(ModelError::unsupported(format!(
                "model '{reference}' does not support tool calls; disable tools or choose another model"
            )));
        }
        if request.json_mode && !capabilities.json_mode {
            return Err(ModelError::unsupported(format!(
                "model '{reference}' does not support JSON mode"
            )));
        }
        if resolved.spec.context_window > 0 {
            let estimated = crate::types::estimate_tokens(request);
            if estimated > resolved.spec.context_window as usize {
                return Err(ModelError::invalid_request(format!(
                    "request needs roughly {estimated} tokens but model '{reference}' has a {} token context window",
                    resolved.spec.context_window
                )));
            }
        }
        Ok(())
    }

    fn provider(&self, provider_id: &str) -> Result<Arc<dyn ModelProvider>, ModelError> {
        self.providers.get(provider_id).cloned().ok_or_else(|| {
            ModelError::invalid_request(format!("unknown model provider '{provider_id}'"))
        })
    }

    /// Stream a completion. Retries once on 429/5xx/network before the first
    /// token; authentication and invalid-request errors are never retried.
    pub async fn stream(
        &self,
        role_or_model: &str,
        request: CompletionRequest,
    ) -> Result<BoxStream<'static, Result<CompletionEvent, ModelError>>, ModelError> {
        let resolved = self.resolve_and_validate(role_or_model, &request)?;
        let provider = self.provider(&resolved.provider_id)?;
        let mut request = request;
        request.model = Some(resolved.model_id.clone());

        let mut attempted = false;
        loop {
            match provider.stream(request.clone()).await {
                Ok(stream) => return Ok(stream),
                Err(error) if error.is_retryable() && !attempted => {
                    attempted = true;
                    let delay = error.retry_after_ms().unwrap_or(50).min(1_000);
                    tokio::time::sleep(Duration::from_millis(delay)).await;
                }
                Err(error) => return Err(error),
            }
        }
    }

    /// Collect a streamed completion into a single value.
    pub async fn complete(
        &self,
        role_or_model: &str,
        request: CompletionRequest,
    ) -> Result<Completion, ModelError> {
        let mut stream = self.stream(role_or_model, request).await?;
        let mut completion = Completion::default();
        while let Some(event) = stream.next().await {
            match event? {
                CompletionEvent::TextDelta(text) => completion.text.push_str(&text),
                CompletionEvent::ReasoningDelta(text) => completion.reasoning.push_str(&text),
                CompletionEvent::ToolCall(call) => completion.tool_calls.push(call),
                CompletionEvent::Usage(usage) => completion.usage = usage,
                CompletionEvent::Done => break,
            }
        }
        Ok(completion)
    }

    /// Embed via the resolved model. Embeddings never fall back to chat models.
    pub async fn embed(
        &self,
        role_or_model: &str,
        request: EmbeddingRequest,
    ) -> Result<Vec<Vec<f32>>, ModelError> {
        let resolved = self.resolve(role_or_model)?;
        if !resolved.spec.capabilities.embeddings {
            return Err(ModelError::unsupported(format!(
                "model '{}' does not support embeddings",
                resolved.reference()
            )));
        }
        let provider = self.provider(&resolved.provider_id)?;
        let mut request = request;
        request.model = Some(resolved.model_id.clone());
        provider.embed(request).await
    }

    /// Cost in micro-USD using catalog pricing.
    ///
    /// Returns `None` when the model is unknown or has no pricing configured;
    /// callers should still record the [`Usage`] token counts in that case.
    pub fn usage_cost_micros(&self, model: &str, usage: &Usage) -> Option<u64> {
        let spec = self.spec_for_cost(model)?;
        spec.pricing
            .as_ref()
            .map(|pricing| pricing.cost_micros(usage))
    }

    fn spec_for_cost(&self, model: &str) -> Option<&ModelSpec> {
        let model = model.trim();
        if let Some(role) = Role::parse(model) {
            let mapped = self.roles.get(&role)?;
            return self.spec_for_reference(mapped);
        }
        self.spec_for_reference(model)
    }

    fn spec_for_reference(&self, reference: &str) -> Option<&ModelSpec> {
        if let Some((provider_id, model_id)) = reference.split_once('/') {
            return self
                .catalog
                .get(&(provider_id.to_owned(), model_id.to_owned()));
        }
        let mut matches = self
            .catalog
            .iter()
            .filter(|((provider_id, model_id), _)| {
                model_id == reference && self.providers.contains_key(provider_id)
            })
            .map(|(_, spec)| spec);
        let first = matches.next()?;
        if matches.next().is_some() {
            return None;
        }
        Some(first)
    }
}

impl fmt::Debug for Gateway {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Gateway")
            .field("providers", &self.providers.keys().collect::<Vec<_>>())
            .field("default_model", &self.default_model)
            .field("roles", &self.roles)
            .field("models", &self.catalog.len())
            .finish()
    }
}

fn conservative_spec(model_id: &str) -> ModelSpec {
    ModelSpec {
        id: model_id.to_owned(),
        display_name: model_id.to_owned(),
        context_window: 0,
        max_output_tokens: 0,
        capabilities: Capabilities::default(),
        pricing: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Pricing, ProviderConfig};
    use crate::mock::MockProvider;
    use crate::types::{ChatMessage, ToolCall, ToolDefinition};
    use serde_json::json;

    fn spec(
        id: &str,
        context_window: u32,
        tool_calls: bool,
        json_mode: bool,
        embeddings: bool,
        pricing: Option<Pricing>,
    ) -> ModelSpec {
        ModelSpec {
            id: id.into(),
            display_name: id.into(),
            context_window,
            max_output_tokens: 4_096,
            capabilities: Capabilities {
                streaming: true,
                tool_calls,
                parallel_tool_calls: tool_calls,
                vision: false,
                reasoning: false,
                json_mode,
                embeddings,
            },
            pricing,
        }
    }

    fn gateway_with_mocks() -> (Gateway, Arc<MockProvider>, Arc<MockProvider>) {
        let mut gateway = Gateway::empty();
        let alpha = Arc::new(MockProvider::echo().with_id("alpha"));
        let beta = Arc::new(MockProvider::scripted_with_id(
            "beta",
            vec![vec![
                CompletionEvent::TextDelta("scripted".into()),
                CompletionEvent::Done,
            ]],
        ));
        gateway.register_provider(alpha.clone());
        gateway.register_provider(beta.clone());
        (gateway, alpha, beta)
    }

    #[test]
    fn resolves_provider_model_and_splits_on_first_slash() {
        let (mut gateway, _, _) = gateway_with_mocks();
        gateway.register_model("alpha", spec("model-a", 1_000, true, true, false, None));
        gateway.register_model("beta", spec("vendor/model", 1_000, true, true, false, None));

        let resolved = gateway.resolve("alpha/model-a").expect("explicit");
        assert_eq!(resolved.provider_id, "alpha");
        assert_eq!(resolved.model_id, "model-a");
        assert!(resolved.known);

        let nested = gateway.resolve("beta/vendor/model").expect("nested model");
        assert_eq!(nested.provider_id, "beta");
        assert_eq!(nested.model_id, "vendor/model");

        assert!(matches!(
            gateway.resolve("nope/model"),
            Err(ModelError::InvalidRequest { .. })
        ));
        assert!(matches!(
            gateway.resolve("/model"),
            Err(ModelError::InvalidRequest { .. })
        ));

        let unknown = gateway
            .resolve("alpha/not-in-catalog")
            .expect("conservative");
        assert!(!unknown.known);
        assert_eq!(unknown.spec.capabilities, Capabilities::default());
    }

    #[test]
    fn resolves_unambiguous_models_and_rejects_ambiguity() {
        let (mut gateway, _, _) = gateway_with_mocks();
        gateway.register_model("alpha", spec("shared", 1_000, true, true, false, None));
        gateway.register_model("beta", spec("shared", 1_000, true, true, false, None));
        gateway.register_model("alpha", spec("unique", 1_000, true, true, false, None));

        let error = gateway.resolve("shared").expect_err("ambiguous");
        let message = error.to_string();
        assert!(message.contains("ambiguous"));
        assert!(message.contains("alpha/shared"));
        assert!(message.contains("beta/shared"));

        let unique = gateway.resolve("unique").expect("unique");
        assert_eq!(unique.provider_id, "alpha");

        gateway.set_default_model("beta/shared");
        let defaulted = gateway.resolve("").expect("default");
        assert_eq!(defaulted.provider_id, "beta");

        gateway.set_role_model(Role::Worker, "alpha/unique");
        let role = gateway.resolve("worker").expect("role");
        assert_eq!(role.model_id, "unique");
        assert!(matches!(
            gateway.resolve("utility"),
            Err(ModelError::InvalidRequest { .. })
        ));
        assert!(matches!(
            gateway.resolve("missing-model"),
            Err(ModelError::InvalidRequest { .. })
        ));
    }

    #[tokio::test]
    async fn capability_validation_rejects_before_dispatch() {
        let (mut gateway, alpha, _) = gateway_with_mocks();
        gateway.register_model("alpha", spec("no-tools", 10, false, false, false, None));

        let tool_request = CompletionRequest::new(vec![ChatMessage::user("hi")]).with_tools(vec![
            ToolDefinition {
                name: "tool".into(),
                description: "d".into(),
                parameters: json!({ "type": "object" }),
            },
        ]);
        let error = gateway
            .stream("alpha/no-tools", tool_request)
            .await
            .err()
            .expect("tools rejected");
        assert!(matches!(error, ModelError::Unsupported { .. }));

        let json_error = gateway
            .stream(
                "alpha/no-tools",
                CompletionRequest::new(vec![ChatMessage::user("hi")]).with_json_mode(true),
            )
            .await
            .err()
            .expect("json rejected");
        assert!(matches!(json_error, ModelError::Unsupported { .. }));

        let long = "x".repeat(400);
        let context_error = gateway
            .stream(
                "alpha/no-tools",
                CompletionRequest::new(vec![ChatMessage::user(long)]),
            )
            .await
            .err()
            .expect("context rejected");
        assert!(matches!(context_error, ModelError::InvalidRequest { .. }));

        assert!(alpha.requests().is_empty(), "provider must not be called");
    }

    #[tokio::test]
    async fn complete_aggregates_events_and_sets_model() {
        let gateway_mock = Arc::new(MockProvider::scripted(vec![vec![
            CompletionEvent::TextDelta("Hel".into()),
            CompletionEvent::TextDelta("lo".into()),
            CompletionEvent::ReasoningDelta("thinking".into()),
            CompletionEvent::ToolCall(ToolCall {
                id: "call".into(),
                name: "lookup".into(),
                arguments: json!({ "q": "x" }),
            }),
            CompletionEvent::Usage(Usage {
                input_tokens: 10,
                output_tokens: 4,
                cached_tokens: 2,
                reasoning_tokens: 1,
            }),
            CompletionEvent::Done,
        ]]));
        let mut gateway = Gateway::empty();
        gateway.register_provider(gateway_mock.clone());
        gateway.register_model("mock", spec("chat", 10_000, true, true, false, None));
        gateway.set_role_model(Role::Router, "mock/chat");

        let completion = gateway
            .complete(
                "router",
                CompletionRequest::new(vec![ChatMessage::user("hello")]),
            )
            .await
            .expect("complete");
        assert_eq!(completion.text, "Hello");
        assert_eq!(completion.reasoning, "thinking");
        assert_eq!(completion.tool_calls.len(), 1);
        assert_eq!(completion.tool_calls[0].name, "lookup");
        assert_eq!(completion.usage.input_tokens, 10);
        assert_eq!(gateway_mock.requests()[0].model.as_deref(), Some("chat"));
    }

    #[test]
    fn cost_uses_pricing_and_leaves_tokens_when_absent() {
        let (mut gateway, _, _) = gateway_with_mocks();
        gateway.register_model(
            "alpha",
            spec(
                "priced",
                1_000,
                false,
                false,
                false,
                Some(Pricing {
                    input_per_mtok: 2.0,
                    output_per_mtok: 8.0,
                    cached_input_per_mtok: Some(1.0),
                    reasoning_per_mtok: None,
                }),
            ),
        );
        gateway.register_model("alpha", spec("unpriced", 1_000, false, false, false, None));
        gateway.set_role_model(Role::Utility, "alpha/priced");

        let usage = Usage {
            input_tokens: 1_000_000,
            output_tokens: 250_000,
            cached_tokens: 0,
            reasoning_tokens: 0,
        };
        assert_eq!(
            gateway.usage_cost_micros("alpha/priced", &usage),
            Some(4_000_000)
        );
        assert_eq!(
            gateway.usage_cost_micros("utility", &usage),
            Some(4_000_000)
        );
        assert_eq!(gateway.usage_cost_micros("alpha/unpriced", &usage), None);
        assert_eq!(gateway.usage_cost_micros("unknown", &usage), None);
        assert_eq!(gateway.usage_cost_micros("alpha/missing", &usage), None);
    }

    #[tokio::test]
    async fn embed_requires_embedding_capability() {
        let (mut gateway, _, _) = gateway_with_mocks();
        gateway.register_model("alpha", spec("chat", 1_000, true, true, false, None));
        gateway.register_model("alpha", spec("embed", 1_000, false, false, true, None));

        assert!(matches!(
            gateway
                .embed("alpha/chat", EmbeddingRequest::new(vec!["x".into()]))
                .await,
            Err(ModelError::Unsupported { .. })
        ));

        let vectors = gateway
            .embed("alpha/embed", EmbeddingRequest::new(vec!["x".into()]))
            .await
            .expect("embed");
        assert_eq!(vectors.len(), 1);
        assert_eq!(vectors[0].len(), 8);
    }

    #[test]
    fn constructs_all_four_protocols_and_resolves_models() {
        let providers = vec![
            ProviderConfig::preset("openai").expect("openai"),
            ProviderConfig::preset("opencode-go-responses").expect("responses"),
            ProviderConfig::preset("anthropic").expect("anthropic"),
            ProviderConfig::preset("gemini").expect("gemini"),
        ];
        let expected = providers
            .iter()
            .map(|provider| {
                assert!(!provider.models.is_empty());
                (
                    provider.id.clone(),
                    provider.models[0].id.clone(),
                    provider.protocol,
                )
            })
            .collect::<Vec<_>>();

        let config = GatewayConfig {
            providers,
            ..GatewayConfig::default()
        };
        let gateway = Gateway::new(config).expect("gateway");
        assert_eq!(
            gateway.provider_ids(),
            vec!["anthropic", "gemini", "openai", "opencode-go-responses"]
        );

        for (provider_id, model_id, protocol) in expected {
            assert!(matches!(
                protocol,
                Protocol::OpenAiChat
                    | Protocol::OpenAiResponses
                    | Protocol::Anthropic
                    | Protocol::Gemini
            ));
            let resolved = gateway
                .resolve(&format!("{provider_id}/{model_id}"))
                .expect("resolved model");
            assert!(resolved.known);
            assert_eq!(resolved.provider_id, provider_id);
            assert_eq!(resolved.model_id, model_id);
            assert_eq!(resolved.spec.id, model_id);
        }

        let resolved = gateway
            .resolve("gemini/gemini-2.5-pro")
            .expect("gemini model");
        assert_eq!(resolved.spec.context_window, 1_048_576);

        assert!(matches!(
            gateway.resolve("opencode-go-responses/missing"),
            Ok(resolved) if !resolved.known
        ));
    }

    #[test]
    fn debug_lists_ids_without_secrets() {
        let config = GatewayConfig {
            providers: vec![{
                let mut provider = ProviderConfig::preset("openai").expect("preset");
                provider.api_key = Some("sk-hidden".into());
                provider
            }],
            ..GatewayConfig::default()
        };
        let gateway = Gateway::new(config).expect("gateway");
        let rendered = format!("{gateway:?}");
        assert!(rendered.contains("openai"));
        assert!(!rendered.contains("sk-hidden"));
    }
}
