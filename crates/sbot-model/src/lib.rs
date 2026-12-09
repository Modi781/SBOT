//! Unified model gateway for SBOT.
//!
//! Protocol adapters normalize streaming text, reasoning, tool calls and usage
//! into one event model. Configuration drives vendor selection; secrets are
//! resolved from the environment and never rendered by `Debug` or errors.

pub mod anthropic;
pub mod config;
pub mod error;
pub mod gateway;
pub mod gemini;
mod http;
pub mod mock;
pub mod openai;
pub mod pipeline;
pub mod registry;
pub mod responses;
mod sse;
pub mod types;

use futures_util::stream::BoxStream;

pub use anthropic::AnthropicProvider;
pub use config::{
    AuthKind, Capabilities, CircuitBreakerConfig, ConfigError, DEFAULT_PER_PROVIDER_CONCURRENCY,
    GatewayConfig, ModelSpec, Preset, Pricing, Protocol, ProviderConfig, ReasoningSource,
    ReasoningSpec, RetryConfig,
};
pub use error::ModelError;
pub use gateway::{Gateway, PreparedGateway, ResolvedModel};
pub use gemini::GeminiProvider;
pub use mock::MockProvider;
pub use openai::OpenAiCompatProvider;
pub use pipeline::{RequestContext, RequestKind, RequestPipeline, RequestProcessor};
pub use registry::{
    KeySource, MODEL_GATEWAY_SETTING_KEY, MODEL_GATEWAY_VERSION, ModelGatewayRecord,
};
pub use responses::OpenAiResponsesProvider;
pub use types::{
    ChatMessage, ChatRole, Completion, CompletionEvent, CompletionRequest, EmbeddingRequest, Role,
    ToolCall, ToolDefinition, Usage, estimate_tokens, object_schema,
};

/// One model advertised by a provider's remote model listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteModel {
    pub id: String,
    pub display_name: Option<String>,
    /// Thinking-level metadata advertised by the endpoint, when present.
    pub reasoning: Option<config::ReasoningSpec>,
}

/// A protocol adapter that can stream completions and produce embeddings.
#[async_trait::async_trait]
pub trait ModelProvider: Send + Sync {
    fn id(&self) -> &str;

    async fn stream(
        &self,
        req: CompletionRequest,
    ) -> Result<BoxStream<'static, Result<CompletionEvent, ModelError>>, ModelError>;

    async fn embed(&self, req: EmbeddingRequest) -> Result<Vec<Vec<f32>>, ModelError>;

    /// List models advertised by the provider endpoint.
    ///
    /// Adapters that cannot enumerate models keep the default and let the UI
    /// fall back to manual model IDs.
    async fn list_models(&self) -> Result<Vec<RemoteModel>, ModelError> {
        Err(ModelError::unsupported(format!(
            "provider '{}' does not support listing models",
            self.id()
        )))
    }
}
