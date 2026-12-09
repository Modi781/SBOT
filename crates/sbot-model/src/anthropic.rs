//! Anthropic Messages protocol adapter.
//!
//! This adapter deliberately uses non-streaming requests (`stream: false`) and
//! replays the parsed content blocks through the same streaming trait, so the
//! gateway exposes one event model for every protocol.

use std::fmt;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::stream::{BoxStream, StreamExt};
use serde_json::{Value, json};

use crate::config::{AuthKind, ConfigError, Protocol, ProviderConfig};
use crate::error::{ModelError, sanitize_error_text};
use crate::http::{ensure_success, network_error};
use crate::pipeline::{RequestContext, RequestKind, RequestPipeline};
use crate::types::{
    ChatMessage, ChatRole, CompletionEvent, CompletionRequest, EmbeddingRequest, ToolCall,
    ToolDefinition, Usage,
};
use crate::{ModelProvider, RemoteModel};

const ANTHROPIC_VERSION: &str = "2023-06-01";
const DEFAULT_MAX_TOKENS: u32 = 4_096;
const X_API_KEY_HEADER: &str = "x-api-key";

/// Provider speaking the Anthropic Messages protocol.
pub struct AnthropicProvider {
    id: String,
    base_url: String,
    api_key: Option<String>,
    anthropic_version: String,
    timeout: Duration,
    default_model: Option<String>,
    default_max_tokens: u32,
    pipeline: RequestPipeline,
}

impl AnthropicProvider {
    pub fn new(
        id: impl Into<String>,
        base_url: impl Into<String>,
        api_key: Option<String>,
    ) -> Self {
        let pipeline =
            RequestPipeline::with_auth(AuthKind::XApiKey, api_key.clone(), X_API_KEY_HEADER);
        Self {
            id: id.into(),
            base_url: base_url.into(),
            api_key,
            anthropic_version: ANTHROPIC_VERSION.to_owned(),
            timeout: Duration::from_secs(120),
            default_model: None,
            default_max_tokens: DEFAULT_MAX_TOKENS,
            pipeline,
        }
    }

    pub fn from_config(config: &ProviderConfig) -> Result<Self, ConfigError> {
        if config.protocol != Protocol::Anthropic {
            return Err(ConfigError::Invalid(format!(
                "provider '{}' uses protocol '{}'; AnthropicProvider requires anthropic",
                config.id, config.protocol
            )));
        }
        Ok(Self {
            id: config.id.clone(),
            base_url: config.base_url.clone(),
            api_key: config.resolved_api_key(),
            anthropic_version: ANTHROPIC_VERSION.to_owned(),
            timeout: Duration::from_secs(config.timeout_secs.max(1)),
            default_model: config.models.first().map(|model| model.id.clone()),
            default_max_tokens: DEFAULT_MAX_TOKENS,
            pipeline: RequestPipeline::from_config(config, X_API_KEY_HEADER)?,
        })
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn with_default_model(mut self, model: impl Into<String>) -> Self {
        self.default_model = Some(model.into());
        self
    }

    pub fn with_default_max_tokens(mut self, max_tokens: u32) -> Self {
        self.default_max_tokens = max_tokens;
        self
    }

    /// Messages endpoint, tolerating a base URL that already ends in `/v1`.
    pub fn messages_url(&self) -> String {
        let base = self.base_url.trim_end_matches('/');
        if base.ends_with("/v1/messages") {
            base.to_owned()
        } else if base.ends_with("/v1") {
            format!("{base}/messages")
        } else {
            format!("{base}/v1/messages")
        }
    }

    /// Model listing endpoint, tolerating a base URL that already ends in
    /// `/v1` or `/v1/models`.
    pub fn models_url(&self) -> String {
        let base = self.base_url.trim_end_matches('/');
        if base.ends_with("/v1/models") {
            base.to_owned()
        } else if base.ends_with("/v1") {
            format!("{base}/models")
        } else {
            format!("{base}/v1/models")
        }
    }

    /// Build the JSON body for `/v1/messages`.
    pub fn request_body(&self, request: &CompletionRequest) -> Result<Value, ModelError> {
        let model = request
            .model
            .as_deref()
            .or(self.default_model.as_deref())
            .ok_or_else(|| ModelError::invalid_request("a model id is required"))?;
        let max_tokens = request.max_tokens.unwrap_or(self.default_max_tokens);
        if max_tokens == 0 {
            return Err(ModelError::invalid_request(
                "Anthropic requests require max_tokens >= 1",
            ));
        }

        let (system, messages) = convert_messages(&request.messages)?;
        let mut body = json!({
            "model": model,
            "max_tokens": max_tokens,
            "messages": messages,
            "stream": false,
        });
        if let Some(system) = system {
            body["system"] = Value::String(system);
        }
        if !request.tools.is_empty() {
            body["tools"] = Value::Array(request.tools.iter().map(tool_to_anthropic).collect());
        }
        if let Some(effort) = request.reasoning_effort {
            let effort = match effort {
                sbot_domain::ReasoningEffort::Off => None,
                sbot_domain::ReasoningEffort::Minimal => Some("low"),
                other => Some(other.as_str()),
            };
            if let Some(effort) = effort {
                body["output_config"] = json!({ "effort": effort });
            } else if let Some(temperature) = request.temperature {
                body["temperature"] = json!(temperature);
            }
        } else if let Some(temperature) = request.temperature {
            body["temperature"] = json!(temperature);
        }
        Ok(body)
    }

    async fn post(
        &self,
        body: &Value,
        session_id: Option<&str>,
    ) -> Result<reqwest::Response, ModelError> {
        let request = reqwest::Client::new()
            .post(self.messages_url())
            .timeout(self.timeout)
            .header("anthropic-version", &self.anthropic_version)
            .json(body);
        let context = RequestContext {
            provider_id: &self.id,
            kind: RequestKind::Chat,
            session_id,
        };
        let request = self.pipeline.apply(request, &context);
        let response = request
            .send()
            .await
            .map_err(|error| network_error(error, self.api_key.as_deref()))?;
        ensure_success(response, self.api_key.as_deref()).await
    }
}

impl fmt::Debug for AnthropicProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AnthropicProvider")
            .field("id", &self.id)
            .field("base_url", &self.base_url)
            .field("api_key", &self.api_key.as_ref().map(|_| "<redacted>"))
            .field("anthropic_version", &self.anthropic_version)
            .field("timeout", &self.timeout)
            .field("default_model", &self.default_model)
            .field("default_max_tokens", &self.default_max_tokens)
            .field("pipeline", &self.pipeline)
            .finish()
    }
}

fn text_block(text: &str) -> Value {
    json!({ "type": "text", "text": text })
}

fn convert_messages(messages: &[ChatMessage]) -> Result<(Option<String>, Vec<Value>), ModelError> {
    let mut system_parts = Vec::new();
    let mut converted: Vec<Value> = Vec::new();

    for message in messages {
        match message.role {
            ChatRole::System => {
                if let Some(content) = &message.content
                    && !content.is_empty()
                {
                    system_parts.push(content.clone());
                }
            }
            ChatRole::User => {
                push_blocks(
                    &mut converted,
                    "user",
                    vec![text_block(message.content_text())],
                );
            }
            ChatRole::Assistant => {
                let mut blocks = Vec::new();
                if let Some(content) = &message.content
                    && !content.is_empty()
                {
                    blocks.push(text_block(content));
                }
                for call in &message.tool_calls {
                    blocks.push(json!({
                        "type": "tool_use",
                        "id": call.id,
                        "name": call.name,
                        "input": call.arguments,
                    }));
                }
                if !blocks.is_empty() {
                    push_blocks(&mut converted, "assistant", blocks);
                }
            }
            ChatRole::Tool => {
                let tool_use_id = message.tool_call_id.as_deref().ok_or_else(|| {
                    ModelError::invalid_request("tool message requires tool_call_id")
                })?;
                push_blocks(
                    &mut converted,
                    "user",
                    vec![json!({
                        "type": "tool_result",
                        "tool_use_id": tool_use_id,
                        "content": message.content.clone().unwrap_or_default(),
                    })],
                );
            }
        }
    }

    if converted.is_empty() {
        return Err(ModelError::invalid_request(
            "Anthropic requests require at least one user or assistant message",
        ));
    }

    let system = if system_parts.is_empty() {
        None
    } else {
        Some(system_parts.join("\n\n"))
    };
    Ok((system, converted))
}

fn push_blocks(messages: &mut Vec<Value>, role: &str, blocks: Vec<Value>) {
    if let Some(last) = messages.last_mut()
        && last.get("role").and_then(Value::as_str) == Some(role)
        && let Some(content) = last.get_mut("content").and_then(Value::as_array_mut)
    {
        content.extend(blocks);
        return;
    }
    messages.push(json!({ "role": role, "content": blocks }));
}

fn tool_to_anthropic(tool: &ToolDefinition) -> Value {
    let schema = if tool.parameters.is_null() {
        json!({ "type": "object", "properties": {} })
    } else {
        tool.parameters.clone()
    };
    json!({
        "name": tool.name,
        "description": tool.description,
        "input_schema": schema,
    })
}

fn events_from_response(
    value: &Value,
    secret: Option<&str>,
) -> Result<Vec<CompletionEvent>, ModelError> {
    if let Some(error) = value.get("error").filter(|error| !error.is_null()) {
        return Err(ModelError::Server {
            status: 500,
            message: sanitize_error_text(
                error
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("provider returned an error body"),
                secret,
            ),
        });
    }

    let content = value
        .get("content")
        .and_then(Value::as_array)
        .ok_or_else(|| ModelError::parse("Anthropic response is missing 'content'"))?;

    let mut events = Vec::new();
    for block in content {
        match block.get("type").and_then(Value::as_str) {
            Some("text") => {
                if let Some(text) = block.get("text").and_then(Value::as_str)
                    && !text.is_empty()
                {
                    events.push(CompletionEvent::TextDelta(text.to_owned()));
                }
            }
            Some("thinking") => {
                if let Some(thinking) = block.get("thinking").and_then(Value::as_str)
                    && !thinking.is_empty()
                {
                    events.push(CompletionEvent::ReasoningDelta(thinking.to_owned()));
                }
            }
            Some("tool_use") => {
                let id = block
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| ModelError::parse("tool_use block is missing 'id'"))?;
                let name = block
                    .get("name")
                    .and_then(Value::as_str)
                    .ok_or_else(|| ModelError::parse("tool_use block is missing 'name'"))?;
                events.push(CompletionEvent::ToolCall(ToolCall {
                    id: id.to_owned(),
                    name: name.to_owned(),
                    arguments: block
                        .get("input")
                        .cloned()
                        .unwrap_or_else(|| Value::Object(serde_json::Map::new())),
                }));
            }
            _ => {}
        }
    }

    if let Some(usage) = value.get("usage").filter(|usage| !usage.is_null()) {
        events.push(CompletionEvent::Usage(Usage {
            input_tokens: token(usage.get("input_tokens")),
            output_tokens: token(usage.get("output_tokens")),
            cached_tokens: token(
                usage
                    .get("cache_read_input_tokens")
                    .or_else(|| usage.get("cached_tokens")),
            ),
            reasoning_tokens: token(usage.get("reasoning_tokens")),
        }));
    }
    events.push(CompletionEvent::Done);
    Ok(events)
}

fn token(value: Option<&Value>) -> u32 {
    value
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .min(u64::from(u32::MAX)) as u32
}

#[async_trait]
impl ModelProvider for AnthropicProvider {
    fn id(&self) -> &str {
        &self.id
    }

    async fn stream(
        &self,
        request: CompletionRequest,
    ) -> Result<BoxStream<'static, Result<CompletionEvent, ModelError>>, ModelError> {
        let body = self.request_body(&request)?;
        let response = self.post(&body, request.session_id.as_deref()).await?;
        let value: Value = response.json().await.map_err(|error| {
            ModelError::parse(format!(
                "invalid Anthropic response: {}",
                sanitize_error_text(&error.to_string(), self.api_key.as_deref())
            ))
        })?;
        let events = events_from_response(&value, self.api_key.as_deref())?;
        Ok(futures_util::stream::iter(events.into_iter().map(Ok)).boxed())
    }

    async fn list_models(&self) -> Result<Vec<RemoteModel>, ModelError> {
        let request = reqwest::Client::new()
            .get(self.models_url())
            .timeout(self.timeout)
            .header("anthropic-version", &self.anthropic_version);
        let context = RequestContext {
            provider_id: &self.id,
            kind: RequestKind::Models,
            session_id: None,
        };
        let response = self
            .pipeline
            .apply(request, &context)
            .send()
            .await
            .map_err(|error| network_error(error, self.api_key.as_deref()))?;
        let response = ensure_success(response, self.api_key.as_deref()).await?;
        let value: Value = response.json().await.map_err(|error| {
            ModelError::parse(format!(
                "invalid Anthropic model list response: {}",
                sanitize_error_text(&error.to_string(), self.api_key.as_deref())
            ))
        })?;
        Ok(value
            .get("data")
            .and_then(Value::as_array)
            .map(|models| {
                models
                    .iter()
                    .filter_map(|model| {
                        let id = model.get("id").and_then(Value::as_str)?.trim();
                        if id.is_empty() {
                            return None;
                        }
                        let display_name = model
                            .get("display_name")
                            .and_then(Value::as_str)
                            .filter(|name| !name.trim().is_empty())
                            .map(str::to_owned);
                        Some(RemoteModel {
                            id: id.to_owned(),
                            display_name,
                            reasoning: None,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    async fn embed(&self, _request: EmbeddingRequest) -> Result<Vec<Vec<f32>>, ModelError> {
        Err(ModelError::unsupported(format!(
            "provider '{}' does not support embeddings",
            self.id
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_body_extracts_system_and_converts_tools() {
        let provider = AnthropicProvider::new(
            "anthropic",
            "https://api.anthropic.com",
            Some("secret".into()),
        )
        .with_default_model("claude-test");
        let request = CompletionRequest::new(vec![
            ChatMessage::system("You are SBOT."),
            ChatMessage::user("weather in Paris?"),
            ChatMessage::assistant_tool_calls(vec![ToolCall {
                id: "toolu_1".into(),
                name: "get_weather".into(),
                arguments: json!({ "city": "Paris" }),
            }]),
            ChatMessage::tool("toolu_1", "sunny"),
        ])
        .with_tools(vec![ToolDefinition {
            name: "get_weather".into(),
            description: "Look up the weather".into(),
            parameters: json!({
                "type": "object",
                "properties": { "city": { "type": "string" } },
            }),
        }])
        .with_temperature(0.25)
        .with_max_tokens(512);

        let body = provider.request_body(&request).expect("body");
        assert_eq!(body["model"], "claude-test");
        assert_eq!(body["stream"], false);
        assert_eq!(body["max_tokens"], 512);
        assert_eq!(body["system"], "You are SBOT.");
        assert_eq!(body["messages"][0]["role"], "user");
        assert_eq!(body["messages"][0]["content"][0]["type"], "text");
        assert_eq!(body["messages"][1]["role"], "assistant");
        assert_eq!(body["messages"][1]["content"][0]["type"], "tool_use");
        assert_eq!(body["messages"][1]["content"][0]["name"], "get_weather");
        assert_eq!(body["messages"][1]["content"][0]["input"]["city"], "Paris");
        assert_eq!(body["messages"][2]["role"], "user");
        assert_eq!(body["messages"][2]["content"][0]["type"], "tool_result");
        assert_eq!(body["messages"][2]["content"][0]["tool_use_id"], "toolu_1");
        assert_eq!(body["messages"][2]["content"][0]["content"], "sunny");
        assert_eq!(body["tools"][0]["name"], "get_weather");
        assert_eq!(body["tools"][0]["input_schema"]["type"], "object");
        assert_eq!(body["temperature"], 0.25);
    }

    #[test]
    fn request_body_maps_reasoning_to_output_config_effort() {
        let provider = AnthropicProvider::new("anthropic", "https://api.anthropic.com", None)
            .with_default_model("claude-test");
        let request = CompletionRequest::new(vec![ChatMessage::user("plan")])
            .with_temperature(0.5)
            .with_reasoning_effort(sbot_domain::ReasoningEffort::High);
        let body = provider.request_body(&request).expect("body");
        assert_eq!(body["output_config"]["effort"], "high");
        assert!(body.get("temperature").is_none());

        let off = CompletionRequest::new(vec![ChatMessage::user("plan")])
            .with_temperature(0.5)
            .with_reasoning_effort(sbot_domain::ReasoningEffort::Off);
        let body = provider.request_body(&off).expect("body");
        assert!(body.get("output_config").is_none());
        assert_eq!(body["temperature"], 0.5);
    }

    #[test]
    fn request_body_merges_consecutive_tool_results() {
        let provider = AnthropicProvider::new("anthropic", "https://api.anthropic.com", None)
            .with_default_model("claude-test");
        let request = CompletionRequest::new(vec![
            ChatMessage::user("run both"),
            ChatMessage::assistant_tool_calls(vec![
                ToolCall {
                    id: "a".into(),
                    name: "one".into(),
                    arguments: json!({}),
                },
                ToolCall {
                    id: "b".into(),
                    name: "two".into(),
                    arguments: json!({}),
                },
            ]),
            ChatMessage::tool("a", "1"),
            ChatMessage::tool("b", "2"),
        ]);
        let body = provider.request_body(&request).expect("body");
        assert_eq!(body["messages"].as_array().unwrap().len(), 3);
        let blocks = body["messages"][2]["content"].as_array().unwrap();
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[1]["tool_use_id"], "b");
    }

    #[test]
    fn parses_text_tool_use_usage_and_done() {
        let response = json!({
            "id": "msg_1",
            "type": "message",
            "role": "assistant",
            "content": [
                { "type": "thinking", "thinking": "considering" },
                { "type": "text", "text": "Hello" },
                { "type": "tool_use", "id": "toolu_1", "name": "get_weather", "input": { "city": "Paris" } }
            ],
            "usage": { "input_tokens": 12, "output_tokens": 7, "cache_read_input_tokens": 3 },
            "stop_reason": "tool_use"
        });
        let events = events_from_response(&response, None).expect("events");
        assert_eq!(
            events,
            vec![
                CompletionEvent::ReasoningDelta("considering".into()),
                CompletionEvent::TextDelta("Hello".into()),
                CompletionEvent::ToolCall(ToolCall {
                    id: "toolu_1".into(),
                    name: "get_weather".into(),
                    arguments: json!({ "city": "Paris" }),
                }),
                CompletionEvent::Usage(Usage {
                    input_tokens: 12,
                    output_tokens: 7,
                    cached_tokens: 3,
                    reasoning_tokens: 0,
                }),
                CompletionEvent::Done,
            ]
        );
    }

    #[test]
    fn errors_on_invalid_tool_message_and_empty_conversation() {
        let provider = AnthropicProvider::new("anthropic", "https://api.anthropic.com", None)
            .with_default_model("claude-test");
        let bad_tool = CompletionRequest::new(vec![ChatMessage {
            role: ChatRole::Tool,
            content: Some("output".into()),
            ..ChatMessage::default()
        }]);
        assert!(matches!(
            provider.request_body(&bad_tool),
            Err(ModelError::InvalidRequest { .. })
        ));

        let system_only = CompletionRequest::new(vec![ChatMessage::system("system only")]);
        assert!(matches!(
            provider.request_body(&system_only),
            Err(ModelError::InvalidRequest { .. })
        ));
    }

    #[test]
    fn messages_url_handles_v1_suffixes() {
        let base = AnthropicProvider::new("a", "https://api.anthropic.com/", None);
        assert_eq!(base.messages_url(), "https://api.anthropic.com/v1/messages");
        let with_v1 = AnthropicProvider::new("a", "https://api.test/anthropic/v1", None);
        assert_eq!(
            with_v1.messages_url(),
            "https://api.test/anthropic/v1/messages"
        );
        let full = AnthropicProvider::new("a", "https://api.test/v1/messages", None);
        assert_eq!(full.messages_url(), "https://api.test/v1/messages");
    }

    #[test]
    fn debug_output_never_contains_the_api_key() {
        let provider = AnthropicProvider::new(
            "anthropic",
            "https://api.anthropic.com",
            Some("secret".into()),
        );
        let rendered = format!("{provider:?}");
        assert!(!rendered.contains("secret"));
        assert!(rendered.contains("<redacted>"));
    }
}
