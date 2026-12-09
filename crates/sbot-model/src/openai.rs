//! OpenAI Chat Completions protocol adapter (also used by DeepSeek, OpenCode
//! Go, OpenRouter and other OpenAI-compatible endpoints).

use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::stream::{BoxStream, Stream, StreamExt};
use serde_json::{Value, json};

use crate::config::{AuthKind, ConfigError, Protocol, ProviderConfig, ReasoningSource, ReasoningSpec};
use crate::error::{ModelError, sanitize_error_text};
use crate::http::{ensure_success, join_url, network_error};
use crate::pipeline::{RequestContext, RequestKind, RequestPipeline};
use crate::sse::SseDecoder;
use crate::types::{
    ChatMessage, ChatRole, CompletionEvent, CompletionRequest, EmbeddingRequest, ToolCall,
    ToolDefinition, Usage,
};
use crate::{ModelProvider, RemoteModel};
use sbot_domain::ReasoningEffort;

const X_API_KEY_HEADER: &str = "x-api-key";

/// Extract thinking-level metadata from an OpenAI-compatible model entry.
///
/// OpenCode Go exposes it under `capabilities.reasoning`; OpenRouter uses a
/// top-level `reasoning` object. Unknown shapes are intentionally ignored.
pub(crate) fn reasoning_from_openai_model(model: &Value) -> Option<ReasoningSpec> {
    let reasoning = model
        .pointer("/capabilities/reasoning")
        .or_else(|| model.get("reasoning"))?;
    if reasoning.get("supported").and_then(Value::as_bool) == Some(false) {
        return None;
    }

    let toggle = reasoning
        .get("toggle")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mut levels = Vec::new();
    if let Some(values) = reasoning
        .get("effort")
        .or_else(|| reasoning.get("supported_efforts"))
        .and_then(Value::as_array)
    {
        for value in values {
            let name = value.as_str().or_else(|| {
                value
                    .get("effort")
                    .and_then(Value::as_str)
                    .or_else(|| value.get("value").and_then(Value::as_str))
            });
            let Some(name) = name else { continue };
            let Some(level) = ReasoningEffort::from_wire(&name.trim().to_ascii_lowercase()) else {
                continue;
            };
            if !levels.contains(&level) {
                levels.push(level);
            }
        }
    }
    levels.sort_by_key(|level| level.rank());

    let default_level = reasoning
        .get("default_effort")
        .and_then(Value::as_str)
        .or_else(|| {
            let default = reasoning.get("default")?;
            (default.get("type").and_then(Value::as_str) == Some("effort"))
                .then(|| default.get("value").and_then(Value::as_str))
                .flatten()
        })
        .and_then(|value| ReasoningEffort::from_wire(&value.trim().to_ascii_lowercase()))
        .filter(|level| levels.contains(level));

    let has_metadata = reasoning
        .get("supported")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || !levels.is_empty()
        || toggle
        || default_level.is_some();
    if !has_metadata {
        return None;
    }

    Some(ReasoningSpec {
        levels,
        default_level,
        supports_toggle: toggle,
        source: ReasoningSource::Provider,
    })
}

/// Provider speaking the OpenAI Chat Completions protocol.
pub struct OpenAiCompatProvider {
    id: String,
    base_url: String,
    api_key: Option<String>,
    timeout: Duration,
    default_model: Option<String>,
    pipeline: RequestPipeline,
}

impl OpenAiCompatProvider {
    pub fn new(
        id: impl Into<String>,
        base_url: impl Into<String>,
        api_key: Option<String>,
    ) -> Self {
        let pipeline =
            RequestPipeline::with_auth(AuthKind::Bearer, api_key.clone(), X_API_KEY_HEADER);
        Self {
            id: id.into(),
            base_url: base_url.into(),
            api_key,
            timeout: Duration::from_secs(120),
            default_model: None,
            pipeline,
        }
    }

    /// Build from configuration, resolving the secret from the environment.
    pub fn from_config(config: &ProviderConfig) -> Result<Self, ConfigError> {
        if config.protocol != Protocol::OpenAiChat {
            return Err(ConfigError::Invalid(format!(
                "provider '{}' uses protocol '{}'; OpenAiCompatProvider requires openai_chat",
                config.id, config.protocol
            )));
        }
        Ok(Self {
            id: config.id.clone(),
            base_url: config.base_url.clone(),
            api_key: config.resolved_api_key(),
            timeout: Duration::from_secs(config.timeout_secs.max(1)),
            default_model: config.models.first().map(|model| model.id.clone()),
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

    /// Build the JSON body sent to `/chat/completions`.
    pub fn request_body(&self, request: &CompletionRequest) -> Result<Value, ModelError> {
        let model = request
            .model
            .as_deref()
            .or(self.default_model.as_deref())
            .ok_or_else(|| ModelError::invalid_request("a model id is required"))?;

        let messages = request
            .messages
            .iter()
            .map(message_to_openai)
            .collect::<Result<Vec<_>, _>>()?;

        let mut body = json!({
            "model": model,
            "messages": messages,
            "stream": true,
            "stream_options": { "include_usage": true },
        });

        if !request.tools.is_empty() {
            body["tools"] = Value::Array(request.tools.iter().map(tool_to_openai).collect());
        }
        if let Some(temperature) = request.temperature {
            body["temperature"] = json!(temperature);
        }
        if let Some(max_tokens) = request.max_tokens {
            body["max_tokens"] = json!(max_tokens);
        }
        if let Some(effort) = request.reasoning_effort {
            body["reasoning_effort"] = json!(match effort {
                ReasoningEffort::Off => "none",
                other => other.as_str(),
            });
        }
        if request.json_mode {
            body["response_format"] = json!({ "type": "json_object" });
        }
        Ok(body)
    }

    async fn post(
        &self,
        path: &str,
        body: &Value,
        kind: RequestKind,
        session_id: Option<&str>,
    ) -> Result<reqwest::Response, ModelError> {
        let url = join_url(&self.base_url, path);
        let request = reqwest::Client::new()
            .post(url)
            .timeout(self.timeout)
            .json(body);
        let context = RequestContext {
            provider_id: &self.id,
            kind,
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

impl fmt::Debug for OpenAiCompatProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenAiCompatProvider")
            .field("id", &self.id)
            .field("base_url", &self.base_url)
            .field("api_key", &self.api_key.as_ref().map(|_| "<redacted>"))
            .field("timeout", &self.timeout)
            .field("default_model", &self.default_model)
            .field("pipeline", &self.pipeline)
            .finish()
    }
}

fn message_to_openai(message: &ChatMessage) -> Result<Value, ModelError> {
    let mut object = serde_json::Map::new();
    object.insert(
        "role".into(),
        Value::String(message.role.as_str().to_owned()),
    );

    match message.role {
        ChatRole::Tool => {
            let tool_call_id = message
                .tool_call_id
                .as_deref()
                .ok_or_else(|| ModelError::invalid_request("tool message requires tool_call_id"))?;
            object.insert(
                "content".into(),
                Value::String(message.content.clone().unwrap_or_default()),
            );
            object.insert(
                "tool_call_id".into(),
                Value::String(tool_call_id.to_owned()),
            );
        }
        ChatRole::Assistant => {
            object.insert(
                "content".into(),
                message
                    .content
                    .clone()
                    .map(Value::String)
                    .unwrap_or(Value::Null),
            );
            if !message.tool_calls.is_empty() {
                object.insert(
                    "tool_calls".into(),
                    Value::Array(message.tool_calls.iter().map(tool_call_to_openai).collect()),
                );
            }
        }
        ChatRole::System | ChatRole::User => {
            object.insert(
                "content".into(),
                Value::String(message.content.clone().unwrap_or_default()),
            );
        }
    }

    if let Some(name) = &message.name {
        object.insert("name".into(), Value::String(name.clone()));
    }
    Ok(Value::Object(object))
}

fn tool_call_to_openai(call: &ToolCall) -> Value {
    let arguments = serde_json::to_string(&call.arguments).unwrap_or_else(|_| "{}".to_owned());
    json!({
        "id": call.id,
        "type": "function",
        "function": { "name": call.name, "arguments": arguments },
    })
}

fn tool_to_openai(tool: &ToolDefinition) -> Value {
    json!({
        "type": "function",
        "function": {
            "name": tool.name,
            "description": tool.description,
            "parameters": tool.parameters,
        },
    })
}

#[derive(Debug, Default)]
struct ToolCallBuilder {
    id: String,
    name: String,
    arguments: String,
}

#[derive(Default)]
struct ChatStreamState {
    pending: VecDeque<Result<CompletionEvent, ModelError>>,
    tool_calls: BTreeMap<u64, ToolCallBuilder>,
    done: bool,
    errored: bool,
    secret: Option<String>,
}

impl ChatStreamState {
    fn on_data(&mut self, data: &str) {
        if self.done || self.errored {
            return;
        }
        let data = data.trim();
        if data.is_empty() {
            return;
        }
        if data == "[DONE]" {
            self.finish();
            return;
        }
        let value: Value = match serde_json::from_str(data) {
            Ok(value) => value,
            Err(error) => {
                self.fail(ModelError::parse(format!("invalid SSE JSON: {error}")));
                return;
            }
        };
        self.on_chunk(&value);
    }

    fn on_chunk(&mut self, value: &Value) {
        if let Some(error) = value.get("error").filter(|error| !error.is_null()) {
            self.fail(stream_error(error, self.secret.as_deref()));
            return;
        }

        let mut flush_tools = false;
        if let Some(choices) = value.get("choices").and_then(Value::as_array) {
            for choice in choices {
                if let Some(delta) = choice.get("delta") {
                    if let Some(content) = delta.get("content").and_then(Value::as_str)
                        && !content.is_empty()
                    {
                        self.pending
                            .push_back(Ok(CompletionEvent::TextDelta(content.to_owned())));
                    }
                    let reasoning = delta
                        .get("reasoning_content")
                        .and_then(Value::as_str)
                        .or_else(|| delta.get("reasoning").and_then(Value::as_str));
                    if let Some(reasoning) = reasoning
                        && !reasoning.is_empty()
                    {
                        self.pending
                            .push_back(Ok(CompletionEvent::ReasoningDelta(reasoning.to_owned())));
                    }
                    if let Some(tool_calls) = delta.get("tool_calls").and_then(Value::as_array) {
                        for tool_call in tool_calls {
                            self.accumulate_tool_call(tool_call);
                        }
                    }
                }
                if choice
                    .get("finish_reason")
                    .is_some_and(|reason| !reason.is_null())
                {
                    flush_tools = true;
                }
            }
        }

        if flush_tools {
            self.flush_tool_calls();
            if self.errored {
                return;
            }
        }

        if let Some(usage) = value.get("usage").filter(|usage| !usage.is_null()) {
            self.pending
                .push_back(Ok(CompletionEvent::Usage(parse_usage(usage))));
        }
    }

    fn accumulate_tool_call(&mut self, call: &Value) {
        let index = call.get("index").and_then(Value::as_u64).unwrap_or(0);
        let builder = self.tool_calls.entry(index).or_default();
        if let Some(id) = call.get("id").and_then(Value::as_str)
            && !id.is_empty()
        {
            builder.id = id.to_owned();
        }
        if let Some(function) = call.get("function") {
            if let Some(name) = function.get("name").and_then(Value::as_str) {
                builder.name.push_str(name);
            }
            if let Some(arguments) = function.get("arguments") {
                if let Some(arguments) = arguments.as_str() {
                    builder.arguments.push_str(arguments);
                } else if !arguments.is_null() {
                    builder.arguments.push_str(&arguments.to_string());
                }
            }
        }
    }

    fn flush_tool_calls(&mut self) {
        if self.tool_calls.is_empty() {
            return;
        }
        let calls = std::mem::take(&mut self.tool_calls);
        for builder in calls.into_values() {
            if builder.name.is_empty() {
                self.fail(ModelError::parse(
                    "tool call delta is missing a function name",
                ));
                return;
            }
            let arguments = if builder.arguments.trim().is_empty() {
                Value::Object(serde_json::Map::new())
            } else {
                match serde_json::from_str(&builder.arguments) {
                    Ok(arguments) => arguments,
                    Err(error) => {
                        self.fail(ModelError::parse(format!(
                            "invalid JSON arguments for tool '{}': {error}",
                            builder.name
                        )));
                        return;
                    }
                }
            };
            self.pending
                .push_back(Ok(CompletionEvent::ToolCall(ToolCall {
                    id: builder.id,
                    name: builder.name,
                    arguments,
                })));
        }
    }

    fn finish(&mut self) {
        if self.done || self.errored {
            return;
        }
        self.flush_tool_calls();
        if self.errored {
            return;
        }
        self.done = true;
        self.pending.push_back(Ok(CompletionEvent::Done));
    }

    fn fail(&mut self, error: ModelError) {
        if self.done || self.errored {
            return;
        }
        self.errored = true;
        self.pending.push_back(Err(error));
    }
}

fn stream_error(error: &Value, secret: Option<&str>) -> ModelError {
    let message = sanitize_error_text(
        error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("provider reported a stream error"),
        secret,
    );
    let kind = error
        .get("type")
        .or_else(|| error.get("code"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    if kind.contains("rate") {
        ModelError::RateLimited {
            message,
            retry_after_ms: None,
        }
    } else if kind.contains("auth") {
        ModelError::Auth { message }
    } else if kind.contains("invalid") {
        ModelError::InvalidRequest { message }
    } else {
        ModelError::Server {
            status: 500,
            message,
        }
    }
}

fn parse_usage(value: &Value) -> Usage {
    Usage {
        input_tokens: token(
            value
                .get("prompt_tokens")
                .or_else(|| value.get("input_tokens")),
        ),
        output_tokens: token(
            value
                .get("completion_tokens")
                .or_else(|| value.get("output_tokens")),
        ),
        cached_tokens: token(
            value
                .pointer("/prompt_tokens_details/cached_tokens")
                .or_else(|| value.get("prompt_cache_hit_tokens")),
        ),
        reasoning_tokens: token(
            value
                .pointer("/completion_tokens_details/reasoning_tokens")
                .or_else(|| value.get("reasoning_tokens")),
        ),
    }
}

fn token(value: Option<&Value>) -> u32 {
    value
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .min(u64::from(u32::MAX)) as u32
}

/// Stream adapter translating SSE payloads into normalized events.
struct OpenAiEventStream {
    inner: BoxStream<'static, Result<Vec<u8>, ModelError>>,
    decoder: SseDecoder,
    state: ChatStreamState,
    finished: bool,
}

impl OpenAiEventStream {
    fn new(inner: BoxStream<'static, Result<Vec<u8>, ModelError>>) -> Self {
        Self {
            inner,
            decoder: SseDecoder::default(),
            state: ChatStreamState::default(),
            finished: false,
        }
    }

    fn with_secret(mut self, secret: Option<String>) -> Self {
        self.state.secret = secret;
        self
    }
}

impl Stream for OpenAiEventStream {
    type Item = Result<CompletionEvent, ModelError>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        loop {
            if let Some(event) = this.state.pending.pop_front() {
                return Poll::Ready(Some(event));
            }
            if this.finished {
                return Poll::Ready(None);
            }
            match this.inner.as_mut().poll_next(cx) {
                Poll::Ready(Some(Ok(chunk))) => {
                    let events = this.decoder.push(&chunk);
                    for event in events {
                        this.state.on_data(&event);
                    }
                }
                Poll::Ready(Some(Err(error))) => {
                    this.state.fail(error);
                    this.finished = true;
                }
                Poll::Ready(None) => {
                    let events = this.decoder.finish();
                    for event in events {
                        this.state.on_data(&event);
                    }
                    this.state.finish();
                    this.finished = true;
                }
                Poll::Pending => return Poll::Pending,
            }
        }
    }
}

#[async_trait]
impl ModelProvider for OpenAiCompatProvider {
    fn id(&self) -> &str {
        &self.id
    }

    async fn stream(
        &self,
        request: CompletionRequest,
    ) -> Result<BoxStream<'static, Result<CompletionEvent, ModelError>>, ModelError> {
        let body = self.request_body(&request)?;
        let response = self
            .post(
                "chat/completions",
                &body,
                RequestKind::Chat,
                request.session_id.as_deref(),
            )
            .await?;
        let secret = self.api_key.clone();
        let bytes = response.bytes_stream().map(move |item| {
            item.map(|chunk| chunk.to_vec())
                .map_err(|error| network_error(error, secret.as_deref()))
        });
        Ok(Box::pin(
            OpenAiEventStream::new(bytes.boxed()).with_secret(self.api_key.clone()),
        ))
    }

    async fn list_models(&self) -> Result<Vec<RemoteModel>, ModelError> {
        let request = reqwest::Client::new()
            .get(join_url(&self.base_url, "models"))
            .timeout(self.timeout);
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
                "invalid model list response: {}",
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
                            .get("name")
                            .and_then(Value::as_str)
                            .filter(|name| !name.trim().is_empty())
                            .map(str::to_owned);
                        Some(RemoteModel {
                            id: id.to_owned(),
                            display_name,
                            reasoning: reasoning_from_openai_model(model),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    async fn embed(&self, request: EmbeddingRequest) -> Result<Vec<Vec<f32>>, ModelError> {
        let model = request
            .model
            .as_deref()
            .or(self.default_model.as_deref())
            .ok_or_else(|| ModelError::invalid_request("a model id is required"))?;
        if request.input.is_empty() {
            return Ok(Vec::new());
        }
        let body = json!({ "model": model, "input": request.input });
        let response = self
            .post("embeddings", &body, RequestKind::Embeddings, None)
            .await?;
        let value: Value = response.json().await.map_err(|error| {
            ModelError::parse(format!(
                "invalid embedding response: {}",
                sanitize_error_text(&error.to_string(), self.api_key.as_deref())
            ))
        })?;

        let data = value
            .get("data")
            .and_then(Value::as_array)
            .ok_or_else(|| ModelError::parse("embedding response is missing 'data'"))?;

        let mut indexed = Vec::with_capacity(data.len());
        for item in data {
            let index = item.get("index").and_then(Value::as_u64).unwrap_or(0);
            let embedding = item
                .get("embedding")
                .and_then(Value::as_array)
                .ok_or_else(|| ModelError::parse("embedding item is missing 'embedding'"))?;
            let vector = embedding
                .iter()
                .map(|value| {
                    value
                        .as_f64()
                        .map(|value| value as f32)
                        .ok_or_else(|| ModelError::parse("embedding contains a non-number"))
                })
                .collect::<Result<Vec<f32>, ModelError>>()?;
            indexed.push((index, vector));
        }
        indexed.sort_by_key(|(index, _)| *index);
        Ok(indexed.into_iter().map(|(_, vector)| vector).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::stream;

    fn tool_weather() -> ToolDefinition {
        ToolDefinition {
            name: "get_weather".into(),
            description: "Look up the weather".into(),
            parameters: json!({
                "type": "object",
                "properties": { "city": { "type": "string" } },
                "required": ["city"],
            }),
        }
    }

    #[test]
    fn parses_opencode_go_reasoning_metadata() {
        let model = json!({
            "id": "deepseek-v4.1-flash",
            "capabilities": {
                "reasoning": {
                    "supported": true,
                    "effort": ["low", "high", "max"],
                    "default": { "type": "effort", "value": "high" }
                }
            }
        });
        let reasoning = reasoning_from_openai_model(&model).expect("reasoning");
        assert_eq!(
            reasoning.levels,
            vec![
                ReasoningEffort::Low,
                ReasoningEffort::High,
                ReasoningEffort::Max
            ]
        );
        assert_eq!(reasoning.default_level, Some(ReasoningEffort::High));
        assert!(!reasoning.supports_toggle);
        assert_eq!(reasoning.source, ReasoningSource::Provider);
    }

    #[test]
    fn parses_openrouter_reasoning_metadata() {
        let model = json!({
            "id": "anthropic/claude",
            "reasoning": {
                "supported_efforts": ["max", "low", "high"],
                "default_effort": "high"
            }
        });
        let reasoning = reasoning_from_openai_model(&model).expect("reasoning");
        assert_eq!(
            reasoning.levels,
            vec![
                ReasoningEffort::Low,
                ReasoningEffort::High,
                ReasoningEffort::Max
            ]
        );
        assert_eq!(reasoning.default_level, Some(ReasoningEffort::High));
    }

    #[test]
    fn reasoning_metadata_handles_toggle_and_none_alias() {
        let model = json!({
            "capabilities": {
                "reasoning": {
                    "supported": true,
                    "toggle": true,
                    "effort": ["none", "high"]
                }
            }
        });
        let reasoning = reasoning_from_openai_model(&model).expect("reasoning");
        assert_eq!(
            reasoning.levels,
            vec![ReasoningEffort::Off, ReasoningEffort::High]
        );
        assert!(reasoning.supports_toggle);
    }

    #[test]
    fn ignores_plain_openai_model_entries() {
        let model = json!({ "id": "gpt-4.1", "object": "model" });
        assert_eq!(reasoning_from_openai_model(&model), None);
    }

    #[test]
    fn request_body_matches_openai_chat_shape() {
        let provider =
            OpenAiCompatProvider::new("test", "https://api.test/v1", Some("secret".into()))
                .with_default_model("test-model");
        let request = CompletionRequest::new(vec![
            ChatMessage::system("be brief"),
            ChatMessage::user("weather?"),
        ])
        .with_tools(vec![tool_weather()])
        .with_temperature(0.5)
        .with_max_tokens(256)
        .with_json_mode(true);

        let body = provider.request_body(&request).expect("body");
        assert_eq!(body["model"], "test-model");
        assert_eq!(body["stream"], true);
        assert_eq!(body["stream_options"]["include_usage"], true);
        assert_eq!(body["messages"][0]["role"], "system");
        assert_eq!(body["messages"][0]["content"], "be brief");
        assert_eq!(body["messages"][1]["role"], "user");
        assert_eq!(body["tools"][0]["type"], "function");
        assert_eq!(body["tools"][0]["function"]["name"], "get_weather");
        assert_eq!(body["tools"][0]["function"]["parameters"]["type"], "object");
        assert_eq!(body["temperature"], 0.5);
        assert_eq!(body["max_tokens"], 256);
        assert_eq!(body["response_format"]["type"], "json_object");
    }

    #[test]
    fn request_body_maps_reasoning_effort() {
        let provider = OpenAiCompatProvider::new("test", "https://api.test/v1", None)
            .with_default_model("test-model");
        let request = CompletionRequest::new(vec![ChatMessage::user("plan")])
            .with_reasoning_effort(sbot_domain::ReasoningEffort::High);
        let body = provider.request_body(&request).expect("body");
        assert_eq!(body["reasoning_effort"], "high");

        let off = CompletionRequest::new(vec![ChatMessage::user("plan")])
            .with_reasoning_effort(sbot_domain::ReasoningEffort::Off);
        let body = provider.request_body(&off).expect("body");
        assert_eq!(body["reasoning_effort"], "none");
    }

    #[test]
    fn request_body_serializes_assistant_tool_calls_and_tool_results() {
        let provider =
            OpenAiCompatProvider::new("test", "https://api.test/v1", None).with_default_model("m");
        let request = CompletionRequest::new(vec![
            ChatMessage::user("weather in Paris?"),
            ChatMessage::assistant_tool_calls(vec![ToolCall {
                id: "call_1".into(),
                name: "get_weather".into(),
                arguments: json!({ "city": "Paris" }),
            }]),
            ChatMessage::tool("call_1", "sunny"),
        ]);

        let body = provider.request_body(&request).expect("body");
        assert_eq!(body["messages"][1]["content"], Value::Null);
        assert_eq!(body["messages"][1]["tool_calls"][0]["id"], "call_1");
        assert_eq!(
            body["messages"][1]["tool_calls"][0]["function"]["arguments"],
            "{\"city\":\"Paris\"}"
        );
        assert_eq!(body["messages"][2]["role"], "tool");
        assert_eq!(body["messages"][2]["tool_call_id"], "call_1");
        assert_eq!(body["messages"][2]["content"], "sunny");
    }

    #[test]
    fn missing_model_is_an_invalid_request() {
        let provider = OpenAiCompatProvider::new("test", "https://api.test/v1", None);
        let error = provider
            .request_body(&CompletionRequest::new(vec![ChatMessage::user("hi")]))
            .expect_err("no model");
        assert!(matches!(error, ModelError::InvalidRequest { .. }));
    }

    async fn events_from_chunks(
        chunks: Vec<&'static str>,
    ) -> Vec<Result<CompletionEvent, ModelError>> {
        let inner: BoxStream<'static, Result<Vec<u8>, ModelError>> = stream::iter(
            chunks
                .into_iter()
                .map(|chunk| Ok(chunk.as_bytes().to_vec())),
        )
        .boxed();
        let mut stream = OpenAiEventStream::new(inner);
        let mut events = Vec::new();
        while let Some(event) = stream.next().await {
            events.push(event);
        }
        events
    }

    #[tokio::test]
    async fn list_models_fetches_ids_with_bearer_auth() {
        use axum::Router;
        use axum::routing::get;

        async fn models(headers: axum::http::HeaderMap) -> axum::Json<Value> {
            assert_eq!(
                headers
                    .get(axum::http::header::AUTHORIZATION)
                    .and_then(|value| value.to_str().ok()),
                Some("Bearer test-key")
            );
            axum::Json(json!({
                "data": [
                    { "id": "model-a", "name": "Model A" },
                    { "id": "model-b" }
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

        let provider =
            OpenAiCompatProvider::new("test", format!("http://{addr}/v1"), Some("test-key".into()));
        let models = provider.list_models().await.expect("model list");
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].id, "model-a");
        assert_eq!(models[0].display_name.as_deref(), Some("Model A"));
        assert_eq!(models[1].id, "model-b");
        assert_eq!(models[1].display_name, None);
    }

    #[tokio::test]
    async fn configured_provider_headers_are_sent_and_scoped() {
        use axum::Router;
        use axum::extract::State;
        use axum::routing::post;
        use tokio::sync::mpsc::UnboundedSender;

        fn capture(headers: &axum::http::HeaderMap) -> (Option<String>, Option<String>) {
            let session = headers
                .get("x-conversation-id")
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned);
            let user_agent = headers
                .get(axum::http::header::USER_AGENT)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned);
            (session, user_agent)
        }

        async fn chat(
            State(tx): State<UnboundedSender<(Option<String>, Option<String>)>>,
            headers: axum::http::HeaderMap,
        ) -> impl axum::response::IntoResponse {
            let _ = tx.send(capture(&headers));
            (
                [(axum::http::header::CONTENT_TYPE, "text/event-stream")],
                "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
            )
        }

        async fn embeddings(
            State(tx): State<UnboundedSender<(Option<String>, Option<String>)>>,
            headers: axum::http::HeaderMap,
        ) -> impl axum::response::IntoResponse {
            let _ = tx.send(capture(&headers));
            axum::Json(json!({ "data": [] }))
        }

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("listener");
        let addr = listener.local_addr().expect("addr");
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let app = Router::new()
            .route("/v1/chat/completions", post(chat))
            .route("/v1/embeddings", post(embeddings))
            .with_state(tx);
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let mut config =
            ProviderConfig::new("compat", Protocol::OpenAiChat, format!("http://{addr}/v1"));
        config.session_header = Some("x-conversation-id".to_owned());
        config.user_agent = Some("sbot/test".to_owned());
        config.api_key = Some("test-key".to_owned());
        let provider = OpenAiCompatProvider::from_config(&config).expect("provider");

        let request = CompletionRequest::new(vec![ChatMessage::user("hi")])
            .with_model("deepseek-v4.1-flash")
            .with_session_id("ses_test");
        let mut stream = provider.stream(request).await.expect("stream");
        while let Some(event) = stream.next().await {
            event.expect("event");
        }
        let (session, user_agent) = rx.recv().await.expect("captured headers");
        assert_eq!(session.as_deref(), Some("ses_test"));
        assert_eq!(user_agent.as_deref(), Some("sbot/test"));

        // Calls without a conversation id still carry the configured header.
        let request =
            CompletionRequest::new(vec![ChatMessage::user("hi")]).with_model("deepseek-v4.1-flash");
        let mut stream = provider.stream(request).await.expect("stream");
        while let Some(event) = stream.next().await {
            event.expect("event");
        }
        let (session, _) = rx.recv().await.expect("captured headers");
        let session = session.expect("fallback session");
        assert!(
            session.starts_with("sbot-"),
            "unexpected session: {session}"
        );

        // Embeddings are not conversations and skip the session header.
        provider
            .embed(EmbeddingRequest::new(vec!["hello".to_owned()]).with_model("m"))
            .await
            .expect("embed");
        let (session, user_agent) = rx.recv().await.expect("captured headers");
        assert_eq!(session, None);
        assert_eq!(user_agent.as_deref(), Some("sbot/test"));

        // Other OpenAI-compatible providers keep the original request headers.
        let mut config =
            ProviderConfig::new("custom", Protocol::OpenAiChat, format!("http://{addr}/v1"));
        config.api_key = Some("test-key".to_owned());
        let provider = OpenAiCompatProvider::from_config(&config).expect("provider");
        let request = CompletionRequest::new(vec![ChatMessage::user("hi")]).with_model("m");
        let mut stream = provider.stream(request).await.expect("stream");
        while let Some(event) = stream.next().await {
            event.expect("event");
        }
        let (session, user_agent) = rx.recv().await.expect("captured headers");
        assert_eq!(session, None);
        assert_eq!(user_agent, None);
    }

    #[tokio::test]
    async fn parses_text_reasoning_tool_call_and_usage_fixture() {
        let fixture = vec![
            "data: {\"id\":\"1\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"reasoning_content\":\"think \"},\"finish_reason\":null}]}\n\n",
            "data: {\"id\":\"1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Hel\"},\"finish_reason\":null}]}\n\ndata: {\"id\":\"1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"lo\"},\"finish_reason\":null}]}\n\n",
            "data: {\"id\":\"1\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"get_weather\",\"arguments\":\"\"}}]},\"finish_reason\":null}]}\n\n",
            "data: {\"id\":\"1\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"city\\\":\"}}]},\"finish_reason\":null}]}\n\n",
            "data: {\"id\":\"1\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\"Paris\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: {\"id\":\"1\",\"choices\":[],\"usage\":{\"prompt_tokens\":20,\"completion_tokens\":9,\"prompt_tokens_details\":{\"cached_tokens\":4},\"completion_tokens_details\":{\"reasoning_tokens\":1}}}\n\n",
            "data: [DONE]\n\n",
        ];
        let events = events_from_chunks(fixture).await;

        assert_eq!(events.len(), 6, "events: {events:?}");
        assert_eq!(
            events[0],
            Ok(CompletionEvent::ReasoningDelta("think ".into()))
        );
        assert_eq!(events[1], Ok(CompletionEvent::TextDelta("Hel".into())));
        assert_eq!(events[2], Ok(CompletionEvent::TextDelta("lo".into())));
        assert_eq!(
            events[3],
            Ok(CompletionEvent::ToolCall(ToolCall {
                id: "call_1".into(),
                name: "get_weather".into(),
                arguments: json!({ "city": "Paris" }),
            }))
        );
        assert_eq!(
            events[4],
            Ok(CompletionEvent::Usage(Usage {
                input_tokens: 20,
                output_tokens: 9,
                cached_tokens: 4,
                reasoning_tokens: 1,
            }))
        );
        assert_eq!(events[5], Ok(CompletionEvent::Done));
    }

    #[tokio::test]
    async fn assembles_parallel_tool_calls_in_index_order() {
        let fixture = vec![
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":1,\"id\":\"b\",\"function\":{\"name\":\"second\",\"arguments\":\"{}\"}}]},\"finish_reason\":null}]}\n\n",
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"a\",\"function\":{\"name\":\"first\",\"arguments\":\"{}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\ndata: [DONE]\n\n",
        ];
        let events = events_from_chunks(fixture).await;
        assert_eq!(
            events[0],
            Ok(CompletionEvent::ToolCall(ToolCall {
                id: "a".into(),
                name: "first".into(),
                arguments: json!({}),
            }))
        );
        assert_eq!(
            events[1],
            Ok(CompletionEvent::ToolCall(ToolCall {
                id: "b".into(),
                name: "second".into(),
                arguments: json!({}),
            }))
        );
        assert_eq!(events[2], Ok(CompletionEvent::Done));
    }

    #[tokio::test]
    async fn sse_error_payload_becomes_retryable_error() {
        let events = events_from_chunks(vec![
            "data: {\"error\":{\"type\":\"rate_limit_error\",\"message\":\"slow down\"}}\n\n",
        ])
        .await;
        assert!(matches!(
            &events[0],
            Err(ModelError::RateLimited { message, .. }) if message == "slow down"
        ));
    }

    #[tokio::test]
    async fn stream_end_without_done_still_finishes() {
        let events = events_from_chunks(vec![
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\n",
        ])
        .await;
        assert_eq!(events[0], Ok(CompletionEvent::TextDelta("ok".into())));
        assert_eq!(events[1], Ok(CompletionEvent::Done));
    }

    #[test]
    fn debug_output_never_contains_the_api_key() {
        let provider =
            OpenAiCompatProvider::new("test", "https://api.test/v1", Some("sk-very-secret".into()));
        let rendered = format!("{provider:?}");
        assert!(!rendered.contains("sk-very-secret"));
        assert!(rendered.contains("<redacted>"));
    }
}
