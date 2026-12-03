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
pub mod responses;
mod sse;
pub mod types;

use futures_util::stream::BoxStream;

pub use anthropic::AnthropicProvider;
pub use config::{
    AuthKind, Capabilities, CircuitBreakerConfig, ConfigError, DEFAULT_PER_PROVIDER_CONCURRENCY,
    GatewayConfig, ModelSpec, Preset, Pricing, Protocol, ProviderConfig, RetryConfig,
};
pub use error::ModelError;
pub use gateway::{Gateway, ResolvedModel};
pub use gemini::GeminiProvider;
pub use mock::MockProvider;
pub use openai::OpenAiCompatProvider;
pub use responses::OpenAiResponsesProvider;
pub use types::{
    ChatMessage, ChatRole, Completion, CompletionEvent, CompletionRequest, EmbeddingRequest, Role,
    ToolCall, ToolDefinition, Usage, estimate_tokens, object_schema,
};

/// A protocol adapter that can stream completions and produce embeddings.
#[async_trait::async_trait]
pub trait ModelProvider: Send + Sync {
    fn id(&self) -> &str;

    async fn stream(
        &self,
        req: CompletionRequest,
    ) -> Result<BoxStream<'static, Result<CompletionEvent, ModelError>>, ModelError>;

    async fn embed(&self, req: EmbeddingRequest) -> Result<Vec<Vec<f32>>, ModelError>;
}
