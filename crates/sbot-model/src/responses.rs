//! OpenAI Responses protocol adapter.
//!
//! Requests go to `POST {base_url}/responses` with `stream: true`; the SSE
//! events are normalized into the crate's single event model. If a compatible
//! endpoint answers with a non-SSE JSON body instead, the `output` items are
//! replayed through the same event model.
//!
//! Embeddings reuse the OpenAI-compatible `POST {base_url}/embeddings` endpoint
//! (the same base URL also serves Responses on OpenAI and OpenCode Go).

use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::stream::{BoxStream, Stream, StreamExt};
use reqwest::header::{CONTENT_TYPE, HeaderMap};
use serde_json::{Value, json};

use crate::config::{AuthKind, ConfigError, Protocol, ProviderConfig};
use crate::error::{ModelError, sanitize_error_text};
use crate::http::{
    ensure_success, header_map_from, join_url, network_error, with_auth, with_provider_headers,
};
use crate::sse::SseDecoder;
use crate::types::{
    ChatMessage, ChatRole, CompletionEvent, CompletionRequest, EmbeddingRequest, ToolCall,
    ToolDefinition, Usage,
};
use crate::{ModelProvider, RemoteModel};

/// Provider speaking the OpenAI Responses protocol.
pub struct OpenAiResponsesProvider {
    id: String,
    base_url: String,
    api_key: Option<String>,
    auth: AuthKind,
    headers: HeaderMap,
    timeout: Duration,
    default_model: Option<String>,
    /// Optional provider-configured session header and user agent.
    session_header: Option<String>,
    user_agent: Option<String>,
}

impl OpenAiResponsesProvider {
    pub fn new(
        id: impl Into<String>,
        base_url: impl Into<String>,
        api_key: Option<String>,
    ) -> Self {
        Self {
            id: id.into(),
            base_url: base_url.into(),
            api_key,
            auth: AuthKind::Bearer,
            headers: HeaderMap::new(),
            timeout: Duration::from_secs(120),
            default_model: None,
            session_header: None,
            user_agent: None,
        }
    }

    /// Build from configuration, resolving the secret from the environment.
    pub fn from_config(config: &ProviderConfig) -> Result<Self, ConfigError> {
        if config.protocol != Protocol::OpenAiResponses {
            return Err(ConfigError::Invalid(format!(
                "provider '{}' uses protocol '{}'; OpenAiResponsesProvider requires openai_responses",
                config.id, config.protocol
            )));
        }
        Ok(Self {
            id: config.id.clone(),
            base_url: config.base_url.clone(),
            api_key: config.resolved_api_key(),
            auth: config.auth,
            headers: header_map_from(&config.headers)?,
            timeout: Duration::from_secs(config.timeout_secs.max(1)),
            default_model: config.models.first().map(|model| model.id.clone()),
            session_header: config.session_header.clone(),
            user_agent: config.user_agent.clone(),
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

    pub fn with_auth(mut self, auth: AuthKind) -> Self {
        self.auth = auth;
        self
    }

    pub fn with_headers(mut self, headers: &BTreeMap<String, String>) -> Result<Self, ConfigError> {
        self.headers = header_map_from(headers)?;
        Ok(self)
    }

    /// Responses endpoint, tolerating a base URL that already ends in
    /// `/responses`.
    pub fn responses_url(&self) -> String {
        let base = self.base_url.trim_end_matches('/');
        if base.ends_with("/responses") {
            base.to_owned()
        } else {
            join_url(base, "responses")
        }
    }

    fn embeddings_url(&self) -> String {
        join_url(&self.base_url, "embeddings")
    }

    fn resolve_model<'a>(&'a self, request: &'a CompletionRequest) -> Result<&'a str, ModelError> {
        request
            .model
            .as_deref()
            .or(self.default_model.as_deref())
            .ok_or_else(|| ModelError::invalid_request("a model id is required"))
    }

    /// Build the JSON body for `/responses`.
    pub fn request_body(&self, request: &CompletionRequest) -> Result<Value, ModelError> {
        let model = self.resolve_model(request)?;
        let (instructions, input) = convert_input(&request.messages)?;

        let mut body = json!({
            "model": model,
            "input": input,
            "stream": true,
        });
        if let Some(instructions) = instructions {
            body["instructions"] = Value::String(instructions);
        }
        if !request.tools.is_empty() {
            body["tools"] = Value::Array(request.tools.iter().map(tool_to_responses).collect());
        }
        if let Some(temperature) = request.temperature {
            body["temperature"] = json!(temperature);
        }
        if let Some(max_tokens) = request.max_tokens {
            body["max_output_tokens"] = json!(max_tokens);
        }
        if let Some(effort) = request.reasoning_effort {
            body["reasoning"] = json!({ "effort": effort.as_str() });
        }
        if request.json_mode {
            body["text"] = json!({ "format": { "type": "json_object" } });
        }
        Ok(body)
    }

    async fn post(
        &self,
        url: &str,
        body: &Value,
        session_id: Option<&str>,
        include_session: bool,
    ) -> Result<reqwest::Response, ModelError> {
        let mut request = reqwest::Client::new()
            .post(url)
            .timeout(self.timeout)
            .json(body);
        for (name, value) in &self.headers {
            request = request.header(name, value);
        }
        request = with_provider_headers(
            request,
            &self.headers,
            self.session_header.as_deref(),
            self.user_agent.as_deref(),
            session_id,
            &self.id,
            include_session,
        );
        match self.auth {
            AuthKind::Bearer => {
                if let Some(key) = &self.api_key {
                    request = request.bearer_auth(key);
                }
            }
            AuthKind::XApiKey => {
                if let Some(key) = &self.api_key {
                    request = request.header("x-api-key", key);
                }
            }
            AuthKind::None => {}
        }
        let response = request
            .send()
            .await
            .map_err(|error| network_error(error, self.api_key.as_deref()))?;
        ensure_success(response, self.api_key.as_deref()).await
    }
}

impl fmt::Debug for OpenAiResponsesProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenAiResponsesProvider")
            .field("id", &self.id)
            .field("base_url", &self.base_url)
            .field("api_key", &self.api_key.as_ref().map(|_| "<redacted>"))
            .field("auth", &self.auth)
            .field(
                "headers",
                &self
                    .headers
                    .keys()
                    .map(|key| key.as_str())
                    .collect::<Vec<_>>(),
            )
            .field("timeout", &self.timeout)
            .field("default_model", &self.default_model)
            .field("session_header", &self.session_header)
            .field("user_agent", &self.user_agent)
            .finish()
    }
}

fn convert_input(messages: &[ChatMessage]) -> Result<(Option<String>, Vec<Value>), ModelError> {
    let mut instructions = Vec::new();
    let mut input = Vec::new();

    for message in messages {
        match message.role {
            ChatRole::System => {
                if !message.content_text().is_empty() {
                    instructions.push(message.content_text().to_owned());
                }
            }
            ChatRole::User => input.push(json!({
                "type": "message",
                "role": "user",
                "content": [{ "type": "input_text", "text": message.content_text() }],
            })),
            ChatRole::Assistant => {
                if !message.content_text().is_empty() {
                    input.push(json!({
                        "type": "message",
                        "role": "assistant",
                        "content": [{ "type": "output_text", "text": message.content_text() }],
                    }));
                }
                for call in &message.tool_calls {
                    let arguments =
                        serde_json::to_string(&call.arguments).unwrap_or_else(|_| "{}".to_owned());
                    input.push(json!({
                        "type": "function_call",
                        "call_id": call.id,
                        "name": call.name,
                        "arguments": arguments,
                    }));
                }
            }
            ChatRole::Tool => {
                let call_id = message.tool_call_id.as_deref().ok_or_else(|| {
                    ModelError::invalid_request("tool message requires tool_call_id")
                })?;
                input.push(json!({
                    "type": "function_call_output",
                    "call_id": call_id,
                    "output": message.content.clone().unwrap_or_default(),
                }));
            }
        }
    }

    if input.is_empty() {
        return Err(ModelError::invalid_request(
            "Responses requests require at least one user, assistant or tool message",
        ));
    }

    let instructions = if instructions.is_empty() {
        None
    } else {
        Some(instructions.join("\n\n"))
    };
    Ok((instructions, input))
}

fn tool_to_responses(tool: &ToolDefinition) -> Value {
    let parameters = if tool.parameters.is_null() {
        json!({ "type": "object", "properties": {} })
    } else {
        tool.parameters.clone()
    };
    json!({
        "type": "function",
        "name": tool.name,
        "description": tool.description,
        "parameters": parameters,
    })
}

#[derive(Debug, Default)]
struct ToolCallBuilder {
    item_id: String,
    call_id: String,
    name: String,
    arguments: String,
    output_index: Option<u64>,
}

#[derive(Default)]
struct ResponsesStreamState {
    pending: VecDeque<Result<CompletionEvent, ModelError>>,
    tool_calls: BTreeMap<String, ToolCallBuilder>,
    done: bool,
    errored: bool,
    secret: Option<String>,
}

impl ResponsesStreamState {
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
        self.on_event(&value);
    }

    fn on_event(&mut self, value: &Value) {
        if let Some(error) = value.get("error").filter(|error| !error.is_null()) {
            let mapped = responses_error(error, self.secret.as_deref());
            self.fail(mapped);
            return;
        }

        let event_type = value
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        match event_type {
            "response.output_text.delta" => {
                if let Some(delta) = value.get("delta").and_then(Value::as_str)
                    && !delta.is_empty()
                {
                    self.pending
                        .push_back(Ok(CompletionEvent::TextDelta(delta.to_owned())));
                }
            }
            "response.reasoning_summary_text.delta" | "response.reasoning_text.delta" => {
                if let Some(delta) = value.get("delta").and_then(Value::as_str)
                    && !delta.is_empty()
                {
                    self.pending
                        .push_back(Ok(CompletionEvent::ReasoningDelta(delta.to_owned())));
                }
            }
            "response.output_item.added" => self.register_tool_item(value),
            "response.function_call_arguments.delta" => self.accumulate_tool_delta(value),
            "response.output_item.done" => self.finish_tool_item(value),
            "response.completed" => {
                self.flush_tool_calls();
                if self.errored {
                    return;
                }
                let usage = value
                    .pointer("/response/usage")
                    .or_else(|| value.get("usage"))
                    .filter(|usage| !usage.is_null());
                if let Some(usage) = usage {
                    self.pending
                        .push_back(Ok(CompletionEvent::Usage(parse_usage(usage))));
                }
                self.finish();
            }
            "response.failed" => {
                let error = value
                    .pointer("/response/error")
                    .or_else(|| value.get("error"))
                    .filter(|error| !error.is_null());
                let mapped = match error {
                    Some(error) => responses_error(error, self.secret.as_deref()),
                    None => responses_error(value, self.secret.as_deref()),
                };
                self.fail(mapped);
            }
            "error" => {
                let error = value.get("error").filter(|error| !error.is_null());
                let mapped = match error {
                    Some(error) => responses_error(error, self.secret.as_deref()),
                    None => responses_error(value, self.secret.as_deref()),
                };
                self.fail(mapped);
            }
            "response.incomplete" => {
                let reason = value
                    .pointer("/response/incomplete_details/reason")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown");
                let message = sanitize_error_text(
                    &format!("response incomplete: {reason}"),
                    self.secret.as_deref(),
                );
                if reason.contains("content") || reason.contains("policy") {
                    self.fail(ModelError::invalid_request(message));
                } else {
                    self.fail(ModelError::Server {
                        status: 500,
                        message,
                    });
                }
            }
            _ => {}
        }
    }

    fn register_tool_item(&mut self, value: &Value) {
        let Some(item) = value.get("item") else {
            return;
        };
        if item.get("type").and_then(Value::as_str) != Some("function_call") {
            return;
        }
        let key = tool_key(value, Some(item));
        let builder = self.tool_calls.entry(key.clone()).or_default();
        builder.item_id = key;
        if let Some(call_id) = item
            .get("call_id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
        {
            builder.call_id = call_id.to_owned();
        }
        if let Some(name) = item
            .get("name")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
        {
            builder.name = name.to_owned();
        }
        builder.output_index = value
            .get("output_index")
            .and_then(Value::as_u64)
            .or(builder.output_index);
        if builder.arguments.is_empty()
            && let Some(arguments) = arguments_text(item.get("arguments"))
        {
            builder.arguments = arguments;
        }
    }

    fn accumulate_tool_delta(&mut self, value: &Value) {
        let item = value.get("item");
        let key = tool_key(value, item);
        let builder = self.tool_calls.entry(key.clone()).or_default();
        if !key.starts_with("output_") {
            builder.item_id = key;
        }
        if let Some(call_id) = field(value, item, "call_id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
        {
            builder.call_id = call_id.to_owned();
        }
        if let Some(name) = field(value, item, "name")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
        {
            builder.name = name.to_owned();
        }
        builder.output_index = value
            .get("output_index")
            .and_then(Value::as_u64)
            .or(builder.output_index);
        if let Some(delta) = value.get("delta").and_then(Value::as_str) {
            builder.arguments.push_str(delta);
        }
    }

    fn finish_tool_item(&mut self, value: &Value) {
        let Some(item) = value.get("item") else {
            return;
        };
        if item.get("type").and_then(Value::as_str) != Some("function_call") {
            return;
        }
        let key = tool_key(value, Some(item));
        let mut builder = self.tool_calls.remove(&key);
        if builder.is_none()
            && let Some(call_id) = item
                .get("call_id")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
        {
            let matching = self
                .tool_calls
                .iter()
                .find(|(_, builder)| builder.call_id == call_id)
                .map(|(key, _)| key.clone());
            if let Some(matching) = matching {
                builder = self.tool_calls.remove(&matching);
            }
        }

        let name = item
            .get("name")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
            .or_else(|| {
                builder
                    .as_ref()
                    .map(|builder| builder.name.as_str())
                    .filter(|name| !name.is_empty())
            });
        let call_id = item
            .get("call_id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
            .or_else(|| {
                builder
                    .as_ref()
                    .map(|builder| builder.call_id.clone())
                    .filter(|id| !id.is_empty())
            })
            .or_else(|| {
                item.get("id")
                    .and_then(Value::as_str)
                    .filter(|id| !id.is_empty())
                    .map(str::to_owned)
            });
        let arguments = arguments_text(item.get("arguments"))
            .filter(|arguments| !arguments.trim().is_empty())
            .or_else(|| builder.as_ref().map(|builder| builder.arguments.clone()))
            .unwrap_or_default();

        let (Some(name), Some(call_id)) = (name, call_id) else {
            self.fail(ModelError::parse(
                "function_call output item is missing 'name' or 'call_id'",
            ));
            return;
        };
        // Deltas may have been keyed by `item_id` while the done item uses a
        // different key; drop any remaining duplicate for this call id.
        self.tool_calls
            .retain(|_, builder| builder.call_id != call_id);
        match parse_arguments(name, &arguments) {
            Ok(arguments) => self
                .pending
                .push_back(Ok(CompletionEvent::ToolCall(ToolCall {
                    id: call_id,
                    name: name.to_owned(),
                    arguments,
                }))),
            Err(error) => self.fail(error),
        }
    }

    fn flush_tool_calls(&mut self) {
        if self.tool_calls.is_empty() {
            return;
        }
        let mut calls = std::mem::take(&mut self.tool_calls)
            .into_values()
            .collect::<Vec<_>>();
        calls.sort_by_key(|builder| builder.output_index.unwrap_or(u64::MAX));
        for builder in calls {
            if builder.name.is_empty() {
                self.fail(ModelError::parse(
                    "tool call delta is missing a function name",
                ));
                return;
            }
            let id = if builder.call_id.is_empty() {
                builder.item_id
            } else {
                builder.call_id
            };
            if id.is_empty() {
                self.fail(ModelError::parse(
                    "tool call delta is missing a call_id and item id",
                ));
                return;
            }
            match parse_arguments(&builder.name, &builder.arguments) {
                Ok(arguments) => self
                    .pending
                    .push_back(Ok(CompletionEvent::ToolCall(ToolCall {
                        id,
                        name: builder.name,
                        arguments,
                    }))),
                Err(error) => {
                    self.fail(error);
                    return;
                }
            }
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

fn field<'a>(value: &'a Value, item: Option<&'a Value>, name: &str) -> Option<&'a Value> {
    value
        .get(name)
        .or_else(|| item.and_then(|item| item.get(name)))
}

fn tool_key(value: &Value, item: Option<&Value>) -> String {
    if let Some(item_id) = field(value, item, "item_id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
    {
        return item_id.to_owned();
    }
    if let Some(item_id) = item
        .and_then(|item| item.get("id"))
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
    {
        return item_id.to_owned();
    }
    if let Some(call_id) = field(value, item, "call_id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
    {
        return call_id.to_owned();
    }
    format!(
        "output_{}",
        value
            .get("output_index")
            .and_then(Value::as_u64)
            .unwrap_or(0)
    )
}

fn arguments_text(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(text) => Some(text.clone()),
        Value::Null => None,
        other => serde_json::to_string(other).ok(),
    }
}

fn parse_arguments(name: &str, arguments: &str) -> Result<Value, ModelError> {
    if arguments.trim().is_empty() {
        return Ok(Value::Object(serde_json::Map::new()));
    }
    serde_json::from_str(arguments).map_err(|error| {
        ModelError::parse(format!("invalid JSON arguments for tool '{name}': {error}"))
    })
}

fn responses_error(error: &Value, secret: Option<&str>) -> ModelError {
    let message = sanitize_error_text(
        error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("provider reported an error"),
        secret,
    );
    let mut kind = ["type", "code"]
        .iter()
        .filter_map(|field| error.get(*field).and_then(Value::as_str))
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    if kind.is_empty()
        && let Some(code) = error.get("code").and_then(Value::as_u64)
    {
        kind = code.to_string();
    }

    if kind.contains("rate") || kind == "429" {
        ModelError::RateLimited {
            message,
            retry_after_ms: None,
        }
    } else if kind.contains("auth")
        || kind.contains("permission")
        || kind.contains("api_key")
        || kind == "401"
        || kind == "403"
    {
        ModelError::Auth { message }
    } else if kind.contains("invalid")
        || kind.contains("not_found")
        || kind.contains("content")
        || kind.contains("policy")
        || kind == "400"
    {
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
        input_tokens: token(value.get("input_tokens")),
        output_tokens: token(value.get("output_tokens")),
        cached_tokens: token(value.pointer("/input_tokens_details/cached_tokens")),
        reasoning_tokens: token(value.pointer("/output_tokens_details/reasoning_tokens")),
    }
}

fn token(value: Option<&Value>) -> u32 {
    value
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .min(u64::from(u32::MAX)) as u32
}

/// Replay a non-streaming JSON response through the event model.
fn events_from_response(
    value: &Value,
    secret: Option<&str>,
) -> Result<Vec<CompletionEvent>, ModelError> {
    if let Some(error) = value.get("error").filter(|error| !error.is_null()) {
        return Err(responses_error(error, secret));
    }

    let output = value
        .get("output")
        .and_then(Value::as_array)
        .ok_or_else(|| ModelError::parse("Responses JSON is missing 'output'"))?;

    let mut events = Vec::new();
    for item in output {
        match item.get("type").and_then(Value::as_str) {
            Some("message") => {
                if let Some(content) = item.get("content").and_then(Value::as_array) {
                    for block in content {
                        if let Some(text) = block.get("text").and_then(Value::as_str)
                            && !text.is_empty()
                            && matches!(
                                block.get("type").and_then(Value::as_str),
                                Some("output_text" | "text")
                            )
                        {
                            events.push(CompletionEvent::TextDelta(text.to_owned()));
                        }
                    }
                }
            }
            Some("function_call") => {
                let name = item
                    .get("name")
                    .and_then(Value::as_str)
                    .filter(|name| !name.is_empty())
                    .ok_or_else(|| ModelError::parse("function_call item is missing 'name'"))?;
                let call_id = item
                    .get("call_id")
                    .and_then(Value::as_str)
                    .filter(|id| !id.is_empty())
                    .or_else(|| item.get("id").and_then(Value::as_str))
                    .ok_or_else(|| {
                        ModelError::parse("function_call item is missing 'call_id' and 'id'")
                    })?;
                let arguments = arguments_text(item.get("arguments")).unwrap_or_default();
                events.push(CompletionEvent::ToolCall(ToolCall {
                    id: call_id.to_owned(),
                    name: name.to_owned(),
                    arguments: parse_arguments(name, &arguments)?,
                }));
            }
            Some("reasoning") => {
                for collection in ["summary", "content"] {
                    if let Some(blocks) = item.get(collection).and_then(Value::as_array) {
                        for block in blocks {
                            if let Some(text) = block.get("text").and_then(Value::as_str)
                                && !text.is_empty()
                            {
                                events.push(CompletionEvent::ReasoningDelta(text.to_owned()));
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    if let Some(usage) = value.get("usage").filter(|usage| !usage.is_null()) {
        events.push(CompletionEvent::Usage(parse_usage(usage)));
    }
    events.push(CompletionEvent::Done);
    Ok(events)
}

/// Stream adapter translating SSE payloads into normalized events.
struct ResponsesEventStream {
    inner: BoxStream<'static, Result<Vec<u8>, ModelError>>,
    decoder: SseDecoder,
    state: ResponsesStreamState,
    finished: bool,
}

impl ResponsesEventStream {
    fn new(inner: BoxStream<'static, Result<Vec<u8>, ModelError>>) -> Self {
        Self {
            inner,
            decoder: SseDecoder::default(),
            state: ResponsesStreamState::default(),
            finished: false,
        }
    }

    fn with_secret(mut self, secret: Option<String>) -> Self {
        self.state.secret = secret;
        self
    }
}

impl Stream for ResponsesEventStream {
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
impl ModelProvider for OpenAiResponsesProvider {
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
                &self.responses_url(),
                &body,
                request.session_id.as_deref(),
                true,
            )
            .await?;
        let secret = self.api_key.clone();

        let content_type = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        if !content_type.contains("text/event-stream") {
            let text = response
                .text()
                .await
                .map_err(|error| network_error(error, secret.as_deref()))?;
            let trimmed = text.trim_start();
            if content_type.contains("application/json")
                || trimmed.starts_with('{')
                || trimmed.starts_with('[')
            {
                let value: Value = serde_json::from_str(&text).map_err(|error| {
                    ModelError::parse(format!(
                        "invalid Responses JSON: {}",
                        sanitize_error_text(&error.to_string(), secret.as_deref())
                    ))
                })?;
                let events = events_from_response(&value, secret.as_deref())?;
                return Ok(futures_util::stream::iter(events.into_iter().map(Ok)).boxed());
            }
            let chunk: Result<Vec<u8>, ModelError> = Ok(text.into_bytes());
            let inner: BoxStream<'static, Result<Vec<u8>, ModelError>> =
                futures_util::stream::once(async move { chunk }).boxed();
            return Ok(Box::pin(
                ResponsesEventStream::new(inner).with_secret(secret),
            ));
        }

        let bytes = response.bytes_stream().map(move |item| {
            item.map(|chunk| chunk.to_vec())
                .map_err(|error| network_error(error, secret.as_deref()))
        });
        Ok(Box::pin(
            ResponsesEventStream::new(bytes.boxed()).with_secret(self.api_key.clone()),
        ))
    }

    async fn list_models(&self) -> Result<Vec<RemoteModel>, ModelError> {
        let mut request = reqwest::Client::new()
            .get(join_url(&self.base_url, "models"))
            .timeout(self.timeout);
        for (name, value) in &self.headers {
            request = request.header(name, value);
        }
        request = with_auth(request, self.auth, self.api_key.as_deref());
        let response = request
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
            .post(&self.embeddings_url(), &body, None, false)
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
    fn request_body_uses_responses_input_items() {
        let provider =
            OpenAiResponsesProvider::new("test", "https://api.test/v1", Some("secret".into()))
                .with_default_model("gpt-test");
        let request = CompletionRequest::new(vec![
            ChatMessage::system("be brief"),
            ChatMessage::user("weather in Paris?"),
            ChatMessage::assistant_tool_calls(vec![ToolCall {
                id: "call_1".into(),
                name: "get_weather".into(),
                arguments: json!({ "city": "Paris" }),
            }]),
            ChatMessage::tool("call_1", "sunny"),
        ])
        .with_tools(vec![tool_weather()])
        .with_temperature(0.5)
        .with_max_tokens(256)
        .with_json_mode(true);

        let body = provider.request_body(&request).expect("body");
        assert_eq!(body["model"], "gpt-test");
        assert_eq!(body["stream"], true);
        assert!(body.get("messages").is_none());
        assert_eq!(body["instructions"], "be brief");
        assert_eq!(body["max_output_tokens"], 256);
        assert_eq!(body["temperature"], 0.5);
        assert_eq!(body["text"]["format"]["type"], "json_object");

        assert_eq!(body["input"][0]["type"], "message");
        assert_eq!(body["input"][0]["role"], "user");
        assert_eq!(body["input"][0]["content"][0]["type"], "input_text");
        assert_eq!(body["input"][0]["content"][0]["text"], "weather in Paris?");

        assert_eq!(body["input"][1]["type"], "function_call");
        assert_eq!(body["input"][1]["call_id"], "call_1");
        assert_eq!(body["input"][1]["name"], "get_weather");
        assert_eq!(body["input"][1]["arguments"], "{\"city\":\"Paris\"}");

        assert_eq!(body["input"][2]["type"], "function_call_output");
        assert_eq!(body["input"][2]["call_id"], "call_1");
        assert_eq!(body["input"][2]["output"], "sunny");

        assert_eq!(body["tools"][0]["type"], "function");
        assert_eq!(body["tools"][0]["name"], "get_weather");
        assert_eq!(body["tools"][0]["parameters"]["type"], "object");
        assert!(body["tools"][0].get("function").is_none());
    }

    #[test]
    fn request_body_rejects_tool_results_without_call_id() {
        let provider = OpenAiResponsesProvider::new("test", "https://api.test/v1", None)
            .with_default_model("m");
        let request = CompletionRequest::new(vec![ChatMessage {
            role: ChatRole::Tool,
            content: Some("output".into()),
            ..ChatMessage::default()
        }]);
        assert!(matches!(
            provider.request_body(&request),
            Err(ModelError::InvalidRequest { .. })
        ));
    }

    #[test]
    fn responses_url_handles_suffixes() {
        let base = OpenAiResponsesProvider::new("r", "https://api.test/v1/", None);
        assert_eq!(base.responses_url(), "https://api.test/v1/responses");
        let full = OpenAiResponsesProvider::new("r", "https://api.test/v1/responses", None);
        assert_eq!(full.responses_url(), "https://api.test/v1/responses");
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
        let mut stream = ResponsesEventStream::new(inner);
        let mut events = Vec::new();
        while let Some(event) = stream.next().await {
            events.push(event);
        }
        events
    }

    #[tokio::test]
    async fn parses_text_reasoning_tool_call_and_usage_events() {
        let fixture = vec![
            "event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"Hel\"}\n\n",
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"lo\"}\n\n",
            "data: {\"type\":\"response.reasoning_summary_text.delta\",\"delta\":\"think \"}\n\n",
            "data: {\"type\":\"response.reasoning_text.delta\",\"delta\":\"hard\"}\n\n",
            "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"function_call\",\"id\":\"fc_1\",\"call_id\":\"call_1\",\"name\":\"get_weather\",\"arguments\":\"\"}}\n\n",
            r#"data: {"type":"response.function_call_arguments.delta","item_id":"fc_1","output_index":0,"delta":"{\"city\":"}"#,
            "\n\n",
            r#"data: {"type":"response.function_call_arguments.delta","item_id":"fc_1","output_index":0,"delta":"\"Paris\"}"}"#,
            "\n\n",
            "data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"function_call\",\"id\":\"fc_1\",\"call_id\":\"call_1\",\"name\":\"get_weather\"}}\n\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"usage\":{\"input_tokens\":20,\"output_tokens\":9,\"input_tokens_details\":{\"cached_tokens\":4},\"output_tokens_details\":{\"reasoning_tokens\":1}}}}\n\n",
        ];
        let events = events_from_chunks(fixture).await;

        assert_eq!(events.len(), 7, "events: {events:?}");
        assert_eq!(events[0], Ok(CompletionEvent::TextDelta("Hel".into())));
        assert_eq!(events[1], Ok(CompletionEvent::TextDelta("lo".into())));
        assert_eq!(
            events[2],
            Ok(CompletionEvent::ReasoningDelta("think ".into()))
        );
        assert_eq!(
            events[3],
            Ok(CompletionEvent::ReasoningDelta("hard".into()))
        );
        assert_eq!(
            events[4],
            Ok(CompletionEvent::ToolCall(ToolCall {
                id: "call_1".into(),
                name: "get_weather".into(),
                arguments: json!({ "city": "Paris" }),
            }))
        );
        assert_eq!(
            events[5],
            Ok(CompletionEvent::Usage(Usage {
                input_tokens: 20,
                output_tokens: 9,
                cached_tokens: 4,
                reasoning_tokens: 1,
            }))
        );
        assert_eq!(events[6], Ok(CompletionEvent::Done));
    }

    #[tokio::test]
    async fn flushes_tool_calls_when_completed_has_no_item_done() {
        let events = events_from_chunks(vec![
            "data: {\"type\":\"response.output_item.added\",\"output_index\":1,\"item\":{\"type\":\"function_call\",\"id\":\"fc_b\",\"call_id\":\"call_b\",\"name\":\"second\",\"arguments\":\"\"}}\n\n",
            "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"function_call\",\"id\":\"fc_a\",\"call_id\":\"call_a\",\"name\":\"first\",\"arguments\":\"{}\"}}\n\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"usage\":{\"input_tokens\":1,\"output_tokens\":2}}}\n\n",
        ])
        .await;
        assert_eq!(
            events[0],
            Ok(CompletionEvent::ToolCall(ToolCall {
                id: "call_a".into(),
                name: "first".into(),
                arguments: json!({}),
            }))
        );
        assert_eq!(
            events[1],
            Ok(CompletionEvent::ToolCall(ToolCall {
                id: "call_b".into(),
                name: "second".into(),
                arguments: json!({}),
            }))
        );
        assert!(matches!(events[2], Ok(CompletionEvent::Usage(_))));
        assert_eq!(events[3], Ok(CompletionEvent::Done));
    }

    #[tokio::test]
    async fn failed_event_maps_and_redacts_secret() {
        let inner: BoxStream<'static, Result<Vec<u8>, ModelError>> = stream::iter(vec![Ok(
            "data: {\"type\":\"response.failed\",\"response\":{\"error\":{\"code\":\"rate_limit_exceeded\",\"message\":\"slow down sk-secret\"}}}\n\n"
                .as_bytes()
                .to_vec(),
        )])
        .boxed();
        let mut stream = ResponsesEventStream::new(inner).with_secret(Some("sk-secret".into()));
        let events = stream.next().await.expect("event").expect_err("error");
        assert!(matches!(events, ModelError::RateLimited { .. }));
        assert!(!events.to_string().contains("sk-secret"));
        assert!(events.to_string().contains("<redacted>"));
    }

    #[tokio::test]
    async fn error_event_maps_to_invalid_request() {
        let events = events_from_chunks(vec![
            "data: {\"type\":\"error\",\"code\":\"invalid_request_error\",\"message\":\"bad input\"}\n\n",
        ])
        .await;
        assert!(matches!(
            &events[0],
            Err(ModelError::InvalidRequest { message }) if message.contains("bad input")
        ));
    }

    #[tokio::test]
    async fn malformed_sse_json_is_a_parse_error() {
        let events = events_from_chunks(vec!["data: {not json}\n\n"]).await;
        assert!(matches!(events[0], Err(ModelError::Parse { .. })));
    }

    #[test]
    fn parses_non_streaming_json_output_items() {
        let response = json!({
            "id": "resp_1",
            "output": [
                {
                    "type": "message",
                    "role": "assistant",
                    "content": [{ "type": "output_text", "text": "Hello" }]
                },
                {
                    "type": "function_call",
                    "id": "fc_1",
                    "call_id": "call_1",
                    "name": "get_weather",
                    "arguments": "{\"city\":\"Paris\"}"
                }
            ],
            "usage": { "input_tokens": 5, "output_tokens": 3 }
        });
        let events = events_from_response(&response, None).expect("events");
        assert_eq!(
            events,
            vec![
                CompletionEvent::TextDelta("Hello".into()),
                CompletionEvent::ToolCall(ToolCall {
                    id: "call_1".into(),
                    name: "get_weather".into(),
                    arguments: json!({ "city": "Paris" }),
                }),
                CompletionEvent::Usage(Usage {
                    input_tokens: 5,
                    output_tokens: 3,
                    cached_tokens: 0,
                    reasoning_tokens: 0,
                }),
                CompletionEvent::Done,
            ]
        );
    }

    #[test]
    fn non_streaming_error_body_is_an_error_and_redacts() {
        let response = json!({
            "error": {
                "type": "invalid_request_error",
                "message": "bad key sk-secret"
            }
        });
        let error = events_from_response(&response, Some("sk-secret")).expect_err("error");
        assert!(matches!(error, ModelError::InvalidRequest { .. }));
        assert!(!error.to_string().contains("sk-secret"));
        assert!(error.to_string().contains("<redacted>"));
    }

    #[test]
    fn debug_output_never_contains_the_api_key() {
        let provider = OpenAiResponsesProvider::new(
            "test",
            "https://api.test/v1",
            Some("sk-very-secret".into()),
        );
        let rendered = format!("{provider:?}");
        assert!(!rendered.contains("sk-very-secret"));
        assert!(rendered.contains("<redacted>"));
    }
}
