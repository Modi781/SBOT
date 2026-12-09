//! Gemini native (`generateContent`) protocol adapter.
//!
//! Gemini is non-streaming here: `POST {base}/models/{model}:generateContent`
//! is called once and the parsed content parts are replayed through the same
//! streaming trait as the other adapters. This keeps one event model for every
//! protocol. Usage, text, thinking parts and function calls are normalized.
//!
//! Embeddings use `POST {base}/models/{model}:batchEmbedContents` and are only
//! called when the catalog marks the model as supporting embeddings.

use std::collections::BTreeMap;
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

const X_API_KEY_HEADER: &str = "x-goog-api-key";

/// Provider speaking the Gemini native protocol.
pub struct GeminiProvider {
    id: String,
    base_url: String,
    api_key: Option<String>,
    timeout: Duration,
    default_model: Option<String>,
    pipeline: RequestPipeline,
}

impl GeminiProvider {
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
            timeout: Duration::from_secs(120),
            default_model: None,
            pipeline,
        }
    }

    /// Build from configuration, resolving the secret from the environment.
    pub fn from_config(config: &ProviderConfig) -> Result<Self, ConfigError> {
        if config.protocol != Protocol::Gemini {
            return Err(ConfigError::Invalid(format!(
                "provider '{}' uses protocol '{}'; GeminiProvider requires gemini",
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

    /// `GET`-style model method URL, e.g.
    /// `{base}/models/{model}:generateContent`. A base URL that already ends in
    /// `/models` is tolerated.
    pub fn generate_content_url(&self, model: &str) -> String {
        self.model_url(model, "generateContent")
    }

    fn model_url(&self, model: &str, method: &str) -> String {
        let model = model.trim_start_matches("models/");
        let base = self.base_url.trim_end_matches('/');
        if base.ends_with(":generateContent") || base.ends_with(":batchEmbedContents") {
            return base.to_owned();
        }
        let base = base.strip_suffix("/models").unwrap_or(base);
        format!("{base}/models/{model}:{method}")
    }

    fn resolve_model<'a>(&'a self, request: &'a CompletionRequest) -> Result<&'a str, ModelError> {
        request
            .model
            .as_deref()
            .or(self.default_model.as_deref())
            .ok_or_else(|| ModelError::invalid_request("a model id is required"))
    }

    /// Gemini 3+ uses a discrete thinking level; 2.x uses a token budget.
    fn uses_thinking_level(model: &str) -> bool {
        let id = model.trim_start_matches("models/").to_ascii_lowercase();
        id.starts_with("gemini-3") || id.starts_with("gemini-4")
    }

    /// Build the JSON body for `generateContent`.
    pub fn request_body(&self, request: &CompletionRequest) -> Result<Value, ModelError> {
        let model = self.resolve_model(request)?;
        let (system, contents) = convert_messages(&request.messages)?;

        let mut body = json!({ "contents": contents });
        if let Some(system) = system {
            body["systemInstruction"] = json!({ "parts": [{ "text": system }] });
        }
        if !request.tools.is_empty() {
            body["tools"] = json!([{
                "functionDeclarations": request
                    .tools
                    .iter()
                    .map(tool_to_gemini)
                    .collect::<Vec<_>>(),
            }]);
        }

        let mut generation = serde_json::Map::new();
        if let Some(temperature) = request.temperature {
            generation.insert("temperature".into(), json!(temperature));
        }
        if let Some(max_tokens) = request.max_tokens {
            generation.insert("maxOutputTokens".into(), json!(max_tokens));
        }
        if let Some(effort) = request.reasoning_effort {
            if Self::uses_thinking_level(model) && effort != sbot_domain::ReasoningEffort::Off {
                generation.insert(
                    "thinkingConfig".into(),
                    json!({ "thinkingLevel": effort.as_str() }),
                );
            } else {
                // Gemini 2.x exposes a token budget instead of named levels.
                let budget = match effort {
                    sbot_domain::ReasoningEffort::Off => 0,
                    sbot_domain::ReasoningEffort::Minimal => 512,
                    sbot_domain::ReasoningEffort::Low => 1024,
                    sbot_domain::ReasoningEffort::Medium => 4096,
                    sbot_domain::ReasoningEffort::High => 8192,
                    sbot_domain::ReasoningEffort::XHigh => 12288,
                    sbot_domain::ReasoningEffort::Max => 16384,
                };
                generation.insert("thinkingConfig".into(), json!({ "thinkingBudget": budget }));
            }
        }
        if request.json_mode {
            generation.insert("responseMimeType".into(), json!("application/json"));
        }
        if !generation.is_empty() {
            body["generationConfig"] = Value::Object(generation);
        }
        Ok(body)
    }

    async fn post(
        &self,
        url: &str,
        body: &Value,
        kind: RequestKind,
        session_id: Option<&str>,
    ) -> Result<reqwest::Response, ModelError> {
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

impl fmt::Debug for GeminiProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GeminiProvider")
            .field("id", &self.id)
            .field("base_url", &self.base_url)
            .field("api_key", &self.api_key.as_ref().map(|_| "<redacted>"))
            .field("timeout", &self.timeout)
            .field("default_model", &self.default_model)
            .field("pipeline", &self.pipeline)
            .finish()
    }
}

fn convert_messages(messages: &[ChatMessage]) -> Result<(Option<String>, Vec<Value>), ModelError> {
    let mut system_parts = Vec::new();
    let mut contents: Vec<Value> = Vec::new();
    let mut tool_names: BTreeMap<String, String> = BTreeMap::new();

    for message in messages {
        match message.role {
            ChatRole::System => {
                if !message.content_text().is_empty() {
                    system_parts.push(message.content_text().to_owned());
                }
            }
            ChatRole::User => {
                if !message.content_text().is_empty() {
                    push_parts(
                        &mut contents,
                        "user",
                        vec![json!({ "text": message.content_text() })],
                    );
                }
            }
            ChatRole::Assistant => {
                let mut parts = Vec::new();
                if !message.content_text().is_empty() {
                    parts.push(json!({ "text": message.content_text() }));
                }
                for call in &message.tool_calls {
                    if !call.id.is_empty() {
                        tool_names.insert(call.id.clone(), call.name.clone());
                    }
                    parts.push(json!({
                        "functionCall": {
                            "name": call.name,
                            "args": call.arguments,
                        },
                    }));
                }
                if !parts.is_empty() {
                    push_parts(&mut contents, "model", parts);
                }
            }
            ChatRole::Tool => {
                let call_id = message.tool_call_id.as_deref().ok_or_else(|| {
                    ModelError::invalid_request("tool message requires tool_call_id")
                })?;
                let name = message
                    .name
                    .clone()
                    .or_else(|| tool_names.get(call_id).cloned())
                    .ok_or_else(|| {
                        ModelError::invalid_request(format!(
                            "tool result references unknown call id '{call_id}'"
                        ))
                    })?;
                push_parts(
                    &mut contents,
                    "user",
                    vec![json!({
                        "functionResponse": {
                            "name": name,
                            "response": tool_response_value(message.content_text()),
                        },
                    })],
                );
            }
        }
    }

    if contents.is_empty() {
        return Err(ModelError::invalid_request(
            "Gemini requests require at least one user, assistant or tool message",
        ));
    }

    let system = if system_parts.is_empty() {
        None
    } else {
        Some(system_parts.join("\n\n"))
    };
    Ok((system, contents))
}

fn push_parts(contents: &mut Vec<Value>, role: &str, parts: Vec<Value>) {
    if let Some(last) = contents.last_mut()
        && last.get("role").and_then(Value::as_str) == Some(role)
        && let Some(existing) = last.get_mut("parts").and_then(Value::as_array_mut)
    {
        existing.extend(parts);
        return;
    }
    contents.push(json!({ "role": role, "parts": parts }));
}

fn tool_response_value(content: &str) -> Value {
    match serde_json::from_str::<Value>(content) {
        Ok(Value::Object(map)) => Value::Object(map),
        Ok(value) => json!({ "result": value }),
        Err(_) => json!({ "result": content }),
    }
}

fn tool_to_gemini(tool: &ToolDefinition) -> Value {
    let parameters = if tool.parameters.is_null() {
        json!({ "type": "object", "properties": {} })
    } else {
        tool.parameters.clone()
    };
    json!({
        "name": tool.name,
        "description": tool.description,
        "parameters": parameters,
    })
}

fn gemini_error(error: &Value, secret: Option<&str>) -> ModelError {
    let message = sanitize_error_text(
        error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("provider returned an error"),
        secret,
    );
    let kind = error
        .get("status")
        .or_else(|| error.get("code").filter(|code| code.is_string()))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_ascii_lowercase();
    let numeric = error.get("code").and_then(Value::as_u64);

    if kind.contains("rate") || kind.contains("resource_exhausted") || numeric == Some(429) {
        ModelError::RateLimited {
            message,
            retry_after_ms: None,
        }
    } else if kind.contains("permission")
        || kind.contains("unauthenticated")
        || kind.contains("api_key")
        || matches!(numeric, Some(401 | 403))
    {
        ModelError::Auth { message }
    } else if kind.contains("invalid") || matches!(numeric, Some(400 | 404 | 422)) {
        ModelError::InvalidRequest { message }
    } else {
        ModelError::Server {
            status: numeric
                .filter(|code| (500..600).contains(code))
                .unwrap_or(500) as u16,
            message,
        }
    }
}

fn parse_usage(value: &Value) -> Usage {
    Usage {
        input_tokens: token(value.get("promptTokenCount")),
        output_tokens: token(value.get("candidatesTokenCount")),
        cached_tokens: token(value.get("cachedContentTokenCount")),
        reasoning_tokens: token(value.get("thoughtsTokenCount")),
    }
}

fn token(value: Option<&Value>) -> u32 {
    value
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .min(u64::from(u32::MAX)) as u32
}

fn events_from_response(
    value: &Value,
    secret: Option<&str>,
) -> Result<Vec<CompletionEvent>, ModelError> {
    if let Some(error) = value.get("error").filter(|error| !error.is_null()) {
        return Err(gemini_error(error, secret));
    }
    if let Some(reason) = value
        .pointer("/promptFeedback/blockReason")
        .and_then(Value::as_str)
        .filter(|reason| !reason.is_empty())
    {
        return Err(ModelError::invalid_request(format!(
            "Gemini blocked the prompt ({reason})"
        )));
    }

    let candidates = value
        .get("candidates")
        .and_then(Value::as_array)
        .filter(|candidates| !candidates.is_empty())
        .ok_or_else(|| ModelError::parse("Gemini response is missing 'candidates'"))?;
    let candidate = &candidates[0];

    if let Some(reason) = candidate.get("finishReason").and_then(Value::as_str) {
        match reason {
            "SAFETY" | "RECITATION" | "PROHIBITED_CONTENT" | "BLOCKLIST" | "SPII"
            | "IMAGE_SAFETY" => {
                return Err(ModelError::invalid_request(format!(
                    "Gemini stopped the response for content policy reasons ({reason})"
                )));
            }
            "MALFORMED_FUNCTION_CALL" => {
                return Err(ModelError::parse(
                    "Gemini could not produce a valid function call",
                ));
            }
            _ => {}
        }
    }

    let mut events = Vec::new();
    let mut call_index = 0u32;
    if let Some(parts) = candidate
        .pointer("/content/parts")
        .and_then(Value::as_array)
    {
        for part in parts {
            if let Some(text) = part.get("text").and_then(Value::as_str)
                && !text.is_empty()
            {
                if part
                    .get("thought")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                {
                    events.push(CompletionEvent::ReasoningDelta(text.to_owned()));
                } else {
                    events.push(CompletionEvent::TextDelta(text.to_owned()));
                }
            }
            if let Some(call) = part.get("functionCall") {
                let name = call
                    .get("name")
                    .and_then(Value::as_str)
                    .filter(|name| !name.is_empty())
                    .ok_or_else(|| ModelError::parse("Gemini functionCall is missing 'name'"))?;
                call_index += 1;
                events.push(CompletionEvent::ToolCall(ToolCall {
                    id: format!("call_{call_index}"),
                    name: name.to_owned(),
                    arguments: call
                        .get("args")
                        .cloned()
                        .unwrap_or_else(|| Value::Object(serde_json::Map::new())),
                }));
            }
        }
    }

    if let Some(usage) = value.get("usageMetadata").filter(|usage| !usage.is_null()) {
        events.push(CompletionEvent::Usage(parse_usage(usage)));
    }
    events.push(CompletionEvent::Done);
    Ok(events)
}

fn parse_response_json(
    text: &str,
    secret: Option<&str>,
) -> Result<Vec<CompletionEvent>, ModelError> {
    let value: Value = serde_json::from_str(text).map_err(|error| {
        ModelError::parse(format!(
            "invalid Gemini response: {}",
            sanitize_error_text(&error.to_string(), secret)
        ))
    })?;
    events_from_response(&value, secret)
}

#[async_trait]
impl ModelProvider for GeminiProvider {
    fn id(&self) -> &str {
        &self.id
    }

    async fn stream(
        &self,
        request: CompletionRequest,
    ) -> Result<BoxStream<'static, Result<CompletionEvent, ModelError>>, ModelError> {
        let model = self.resolve_model(&request)?.to_owned();
        let body = self.request_body(&request)?;
        let response = self
            .post(
                &self.generate_content_url(&model),
                &body,
                RequestKind::Chat,
                request.session_id.as_deref(),
            )
            .await?;
        let text = response
            .text()
            .await
            .map_err(|error| network_error(error, self.api_key.as_deref()))?;
        let events = parse_response_json(&text, self.api_key.as_deref())?;
        Ok(futures_util::stream::iter(events.into_iter().map(Ok)).boxed())
    }

    async fn list_models(&self) -> Result<Vec<RemoteModel>, ModelError> {
        let base = self.base_url.trim_end_matches('/');
        let base = base.strip_suffix("/models").unwrap_or(base);
        let request = reqwest::Client::new()
            .get(format!("{base}/models"))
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
                "invalid Gemini model list response: {}",
                sanitize_error_text(&error.to_string(), self.api_key.as_deref())
            ))
        })?;
        Ok(value
            .get("models")
            .and_then(Value::as_array)
            .map(|models| {
                models
                    .iter()
                    .filter_map(|model| {
                        let name = model.get("name").and_then(Value::as_str)?.trim();
                        if name.is_empty() {
                            return None;
                        }
                        let id = name.trim_start_matches("models/");
                        let display_name = model
                            .get("displayName")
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

    async fn embed(&self, request: EmbeddingRequest) -> Result<Vec<Vec<f32>>, ModelError> {
        let model = request
            .model
            .as_deref()
            .or(self.default_model.as_deref())
            .ok_or_else(|| ModelError::invalid_request("a model id is required"))?;
        if request.input.is_empty() {
            return Ok(Vec::new());
        }
        let model_path = format!("models/{}", model.trim_start_matches("models/"));
        let requests = request
            .input
            .iter()
            .map(|text| {
                json!({
                    "model": model_path,
                    "content": { "parts": [{ "text": text }] },
                })
            })
            .collect::<Vec<_>>();
        let body = json!({ "requests": requests });
        let response = self
            .post(
                &self.model_url(model, "batchEmbedContents"),
                &body,
                RequestKind::Embeddings,
                None,
            )
            .await?;
        let value: Value = response.json().await.map_err(|error| {
            ModelError::parse(format!(
                "invalid Gemini embedding response: {}",
                sanitize_error_text(&error.to_string(), self.api_key.as_deref())
            ))
        })?;
        let embeddings = value
            .get("embeddings")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                ModelError::parse("Gemini embedding response is missing 'embeddings'")
            })?;

        let mut vectors = Vec::with_capacity(embeddings.len());
        for item in embeddings {
            let values = item
                .get("values")
                .and_then(Value::as_array)
                .ok_or_else(|| ModelError::parse("Gemini embedding item is missing 'values'"))?;
            let vector = values
                .iter()
                .map(|value| {
                    value
                        .as_f64()
                        .map(|value| value as f32)
                        .ok_or_else(|| ModelError::parse("embedding contains a non-number"))
                })
                .collect::<Result<Vec<f32>, ModelError>>()?;
            vectors.push(vector);
        }
        Ok(vectors)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn request_body_uses_contents_and_function_declarations() {
        let provider =
            GeminiProvider::new("gemini", "https://api.test/v1beta", Some("secret".into()))
                .with_default_model("gemini-test");
        let request = CompletionRequest::new(vec![
            ChatMessage::system("You are SBOT."),
            ChatMessage::user("weather in Paris?"),
            ChatMessage::assistant_tool_calls(vec![ToolCall {
                id: "call_1".into(),
                name: "get_weather".into(),
                arguments: json!({ "city": "Paris" }),
            }]),
            ChatMessage::tool("call_1", "{\"temp_c\":21}"),
        ])
        .with_tools(vec![tool_weather()])
        .with_temperature(0.25)
        .with_max_tokens(512)
        .with_json_mode(true);

        let body = provider.request_body(&request).expect("body");
        assert!(body.get("model").is_none());
        assert_eq!(
            body["systemInstruction"]["parts"][0]["text"],
            "You are SBOT."
        );

        assert_eq!(body["contents"][0]["role"], "user");
        assert_eq!(body["contents"][0]["parts"][0]["text"], "weather in Paris?");
        assert_eq!(body["contents"][1]["role"], "model");
        assert_eq!(
            body["contents"][1]["parts"][0]["functionCall"]["name"],
            "get_weather"
        );
        assert_eq!(
            body["contents"][1]["parts"][0]["functionCall"]["args"]["city"],
            "Paris"
        );
        assert_eq!(body["contents"][2]["role"], "user");
        assert_eq!(
            body["contents"][2]["parts"][0]["functionResponse"]["name"],
            "get_weather"
        );
        assert_eq!(
            body["contents"][2]["parts"][0]["functionResponse"]["response"]["temp_c"],
            21
        );

        assert_eq!(
            body["tools"][0]["functionDeclarations"][0]["name"],
            "get_weather"
        );
        assert_eq!(
            body["tools"][0]["functionDeclarations"][0]["parameters"]["type"],
            "object"
        );
        assert_eq!(body["generationConfig"]["temperature"], 0.25);
        assert_eq!(body["generationConfig"]["maxOutputTokens"], 512);
        assert_eq!(
            body["generationConfig"]["responseMimeType"],
            "application/json"
        );
    }

    #[test]
    fn request_body_wraps_plain_text_tool_outputs() {
        let provider =
            GeminiProvider::new("gemini", "https://api.test/v1beta", None).with_default_model("m");
        let request = CompletionRequest::new(vec![
            ChatMessage::user("weather?"),
            ChatMessage::assistant_tool_calls(vec![ToolCall {
                id: "call_1".into(),
                name: "get_weather".into(),
                arguments: json!({ "city": "Paris" }),
            }]),
            ChatMessage::tool("call_1", "sunny"),
        ]);
        let body = provider.request_body(&request).expect("body");
        assert_eq!(
            body["contents"][2]["parts"][0]["functionResponse"]["response"]["result"],
            "sunny"
        );
    }

    #[test]
    fn request_body_rejects_unknown_tool_result() {
        let provider =
            GeminiProvider::new("gemini", "https://api.test/v1beta", None).with_default_model("m");
        let request = CompletionRequest::new(vec![
            ChatMessage::user("weather?"),
            ChatMessage::tool("call_missing", "sunny"),
        ]);
        assert!(matches!(
            provider.request_body(&request),
            Err(ModelError::InvalidRequest { .. })
        ));
    }

    #[test]
    fn request_body_uses_levels_for_gemini_3_and_budgets_for_2_5() {
        let level = GeminiProvider::new("gemini", "https://api.test/v1beta", None)
            .with_default_model("gemini-3-flash");
        let request = CompletionRequest::new(vec![ChatMessage::user("plan")])
            .with_reasoning_effort(sbot_domain::ReasoningEffort::High);
        let body = level.request_body(&request).expect("body");
        assert_eq!(
            body["generationConfig"]["thinkingConfig"]["thinkingLevel"],
            "high"
        );
        assert!(
            body["generationConfig"]["thinkingConfig"]
                .get("thinkingBudget")
                .is_none()
        );

        let budget = GeminiProvider::new("gemini", "https://api.test/v1beta", None)
            .with_default_model("gemini-2.5-pro");
        let body = budget.request_body(&request).expect("body");
        assert_eq!(
            body["generationConfig"]["thinkingConfig"]["thinkingBudget"],
            8192
        );
    }

    #[test]
    fn generate_content_url_handles_base_variants() {
        let provider = GeminiProvider::new(
            "gemini",
            "https://generativelanguage.googleapis.com/v1beta/",
            None,
        );
        assert_eq!(
            provider.generate_content_url("gemini-2.5-pro"),
            "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-pro:generateContent"
        );
        assert_eq!(
            provider.generate_content_url("models/gemini-2.5-pro"),
            "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-pro:generateContent"
        );
        let with_models = GeminiProvider::new("gemini", "https://api.test/v1beta/models", None);
        assert_eq!(
            with_models.generate_content_url("gemini-test"),
            "https://api.test/v1beta/models/gemini-test:generateContent"
        );
    }

    #[test]
    fn parses_text_thinking_function_call_usage_and_done() {
        let response = json!({
            "candidates": [{
                "content": {
                    "role": "model",
                    "parts": [
                        { "text": "considering", "thought": true },
                        { "text": "Hello" },
                        { "functionCall": { "name": "get_weather", "args": { "city": "Paris" } } }
                    ]
                },
                "finishReason": "STOP"
            }],
            "usageMetadata": {
                "promptTokenCount": 12,
                "candidatesTokenCount": 7,
                "cachedContentTokenCount": 3,
                "thoughtsTokenCount": 2
            }
        });
        let events = events_from_response(&response, None).expect("events");
        assert_eq!(
            events,
            vec![
                CompletionEvent::ReasoningDelta("considering".into()),
                CompletionEvent::TextDelta("Hello".into()),
                CompletionEvent::ToolCall(ToolCall {
                    id: "call_1".into(),
                    name: "get_weather".into(),
                    arguments: json!({ "city": "Paris" }),
                }),
                CompletionEvent::Usage(Usage {
                    input_tokens: 12,
                    output_tokens: 7,
                    cached_tokens: 3,
                    reasoning_tokens: 2,
                }),
                CompletionEvent::Done,
            ]
        );
    }

    #[test]
    fn max_tokens_finish_still_returns_partial_text_and_done() {
        let response = json!({
            "candidates": [{
                "content": { "role": "model", "parts": [{ "text": "partial" }] },
                "finishReason": "MAX_TOKENS"
            }]
        });
        let events = events_from_response(&response, None).expect("events");
        assert_eq!(events[0], CompletionEvent::TextDelta("partial".into()));
        assert_eq!(events[1], CompletionEvent::Done);
    }

    #[test]
    fn safety_and_recitation_finish_reasons_are_invalid_requests() {
        for reason in ["SAFETY", "RECITATION"] {
            let response = json!({
                "candidates": [{
                    "content": { "role": "model", "parts": [{ "text": "blocked" }] },
                    "finishReason": reason
                }]
            });
            let error = events_from_response(&response, None).expect_err("policy error");
            assert!(matches!(error, ModelError::InvalidRequest { .. }));
        }
    }

    #[test]
    fn prompt_block_reason_is_an_invalid_request() {
        let response = json!({ "promptFeedback": { "blockReason": "SAFETY" } });
        let error = events_from_response(&response, None).expect_err("blocked prompt");
        assert!(matches!(error, ModelError::InvalidRequest { .. }));
    }

    #[test]
    fn malformed_json_is_a_parse_error() {
        let error = parse_response_json("{not json", None).expect_err("parse error");
        assert!(matches!(error, ModelError::Parse { .. }));
    }

    #[test]
    fn error_body_maps_status_and_redacts_secret() {
        let response = json!({
            "error": {
                "code": 429,
                "status": "RESOURCE_EXHAUSTED",
                "message": "slow down sk-secret"
            }
        });
        let error =
            parse_response_json(&response.to_string(), Some("sk-secret")).expect_err("rate limit");
        assert!(matches!(error, ModelError::RateLimited { .. }));
        assert!(!error.to_string().contains("sk-secret"));
        assert!(error.to_string().contains("<redacted>"));
    }

    #[test]
    fn debug_output_never_contains_the_api_key() {
        let provider = GeminiProvider::new(
            "gemini",
            "https://api.test/v1beta",
            Some("goog-secret".into()),
        );
        let rendered = format!("{provider:?}");
        assert!(!rendered.contains("goog-secret"));
        assert!(rendered.contains("<redacted>"));
    }
}
