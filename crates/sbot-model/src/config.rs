//! TOML configuration, model catalog and built-in vendor presets.
//!
//! Secrets are only resolved from the environment (or an explicitly configured
//! `api_key`). They are never rendered by `Debug`, error messages or logs.

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::path::Path;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::types::Role;

/// Configuration errors. Messages never contain API key values.
#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("failed to read config file {path}: {message}")]
    Io { path: String, message: String },
    #[error("invalid config TOML: {0}")]
    Parse(String),
    #[error("invalid model provider config: {0}")]
    Invalid(String),
    #[error("unsupported provider protocol: {0}")]
    UnsupportedProtocol(String),
    #[error("duplicate provider id: {0}")]
    DuplicateProvider(String),
}

/// Protocol adapter selected by configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Protocol {
    #[serde(rename = "openai_chat")]
    OpenAiChat,
    #[serde(rename = "openai_responses")]
    OpenAiResponses,
    #[serde(rename = "anthropic")]
    Anthropic,
    #[serde(rename = "gemini")]
    Gemini,
}

impl Protocol {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OpenAiChat => "openai_chat",
            Self::OpenAiResponses => "openai_responses",
            Self::Anthropic => "anthropic",
            Self::Gemini => "gemini",
        }
    }
}

impl fmt::Display for Protocol {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Authentication scheme used for a provider endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AuthKind {
    #[default]
    Bearer,
    #[serde(rename = "x_api_key", alias = "api_key")]
    XApiKey,
    #[serde(rename = "none", alias = "no_auth")]
    None,
}

impl AuthKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Bearer => "bearer",
            Self::XApiKey => "x_api_key",
            Self::None => "none",
        }
    }
}

/// Per-million-token prices in USD.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Pricing {
    pub input_per_mtok: f64,
    pub output_per_mtok: f64,
    pub cached_input_per_mtok: Option<f64>,
    pub reasoning_per_mtok: Option<f64>,
}

impl Pricing {
    /// Cost in micro-USD (1e-6 USD).
    ///
    /// Since prices are USD per million tokens, `tokens * price` is already
    /// micro-USD. Cached tokens use `cached_input_per_mtok` when set and the
    /// normal input price otherwise. Reasoning tokens are charged in addition
    /// only when an explicit reasoning price is configured.
    pub fn cost_micros(&self, usage: &crate::types::Usage) -> u64 {
        let cached = f64::from(usage.cached_tokens);
        let uncached = f64::from(usage.input_tokens.saturating_sub(usage.cached_tokens));
        let cached_price = self.cached_input_per_mtok.unwrap_or(self.input_per_mtok);
        let reasoning_price = self.reasoning_per_mtok.unwrap_or(0.0);

        let micros = uncached * self.input_per_mtok
            + cached * cached_price
            + f64::from(usage.output_tokens) * self.output_per_mtok
            + f64::from(usage.reasoning_tokens) * reasoning_price;
        if micros.is_finite() {
            micros.max(0.0).round() as u64
        } else {
            0
        }
    }

    pub(crate) fn is_valid(&self) -> bool {
        [
            self.input_per_mtok,
            self.output_per_mtok,
            self.cached_input_per_mtok.unwrap_or(0.0),
            self.reasoning_per_mtok.unwrap_or(0.0),
        ]
        .iter()
        .all(|value| value.is_finite() && *value >= 0.0)
    }
}

/// Capability flags for a model. Unknown models default to streaming only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Capabilities {
    pub streaming: bool,
    pub tool_calls: bool,
    pub parallel_tool_calls: bool,
    pub vision: bool,
    pub reasoning: bool,
    pub json_mode: bool,
    pub embeddings: bool,
}

impl Default for Capabilities {
    fn default() -> Self {
        Self {
            streaming: true,
            tool_calls: false,
            parallel_tool_calls: false,
            vision: false,
            reasoning: false,
            json_mode: false,
            embeddings: false,
        }
    }
}

/// One model in the capability catalog.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ModelSpec {
    pub id: String,
    pub display_name: String,
    pub context_window: u32,
    pub max_output_tokens: u32,
    pub capabilities: Capabilities,
    pub pricing: Option<Pricing>,
}

impl ModelSpec {
    pub fn display_name(&self) -> &str {
        if self.display_name.is_empty() {
            &self.id
        } else {
            &self.display_name
        }
    }
}

/// Provider entry in configuration.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct ProviderConfig {
    pub id: String,
    pub protocol: Protocol,
    pub base_url: String,
    #[serde(default)]
    pub auth: AuthKind,
    /// Inline secret. Prefer `api_key_env`; never serialized or debug-printed.
    #[serde(default, skip_serializing)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub api_key_env: Option<String>,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(default = "default_timeout_secs")]
    pub timeout_secs: u64,
    #[serde(default)]
    pub models: Vec<ModelSpec>,
}

fn default_timeout_secs() -> u64 {
    120
}

impl ProviderConfig {
    pub fn new(id: impl Into<String>, protocol: Protocol, base_url: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            protocol,
            base_url: base_url.into(),
            auth: AuthKind::default(),
            api_key: None,
            api_key_env: None,
            headers: BTreeMap::new(),
            timeout_secs: default_timeout_secs(),
            models: Vec::new(),
        }
    }

    /// Resolve the secret from the inline value or the configured environment
    /// variable. Missing variables mean "no key", never an error containing a key.
    pub fn resolved_api_key(&self) -> Option<String> {
        if let Some(key) = self.api_key.as_ref().filter(|key| !key.is_empty()) {
            return Some(key.clone());
        }
        let env_name = self
            .api_key_env
            .as_deref()
            .filter(|name| !name.is_empty())?;
        std::env::var(env_name)
            .ok()
            .filter(|value| !value.is_empty())
    }

    /// Safe reference for logs, e.g. `env:OPENAI_API_KEY`.
    pub fn key_ref(&self) -> Option<String> {
        if let Some(env_name) = self.api_key_env.as_deref().filter(|name| !name.is_empty()) {
            Some(format!("env:{env_name}"))
        } else if self.api_key.is_some() {
            Some("config:api_key".to_owned())
        } else {
            None
        }
    }

    pub fn model(&self, model_id: &str) -> Option<&ModelSpec> {
        self.models.iter().find(|spec| spec.id == model_id)
    }

    /// Built-in preset by name (`opencode-go`, `opencode-go-responses`,
    /// `deepseek`, `openai`, `anthropic`, `gemini`).
    pub fn preset(name: &str) -> Option<Self> {
        Preset::parse(name).map(Preset::provider_config)
    }

    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.id.trim().is_empty() {
            return Err(ConfigError::Invalid(
                "provider id must not be empty".to_owned(),
            ));
        }
        if self.base_url.trim().is_empty() {
            return Err(ConfigError::Invalid(format!(
                "provider '{}' has an empty base_url",
                self.id
            )));
        }
        if self.timeout_secs == 0 {
            return Err(ConfigError::Invalid(format!(
                "provider '{}' has timeout_secs = 0",
                self.id
            )));
        }
        if self.api_key_env.as_deref().is_some_and(str::is_empty) {
            return Err(ConfigError::Invalid(format!(
                "provider '{}' has an empty api_key_env",
                self.id
            )));
        }

        let mut model_ids = HashSet::new();
        for model in &self.models {
            if model.id.trim().is_empty() {
                return Err(ConfigError::Invalid(format!(
                    "provider '{}' has a model with an empty id",
                    self.id
                )));
            }
            if !model_ids.insert(model.id.as_str()) {
                return Err(ConfigError::Invalid(format!(
                    "provider '{}' declares model '{}' twice",
                    self.id, model.id
                )));
            }
            if model.pricing.as_ref().is_some_and(|p| !p.is_valid()) {
                return Err(ConfigError::Invalid(format!(
                    "provider '{}' model '{}' has invalid pricing",
                    self.id, model.id
                )));
            }
        }
        Ok(())
    }
}

impl fmt::Debug for ProviderConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProviderConfig")
            .field("id", &self.id)
            .field("protocol", &self.protocol)
            .field("base_url", &self.base_url)
            .field("auth", &self.auth)
            .field("api_key", &self.api_key.as_ref().map(|_| "<redacted>"))
            .field("api_key_env", &self.api_key_env)
            .field("headers", &HeaderNames(&self.headers))
            .field("timeout_secs", &self.timeout_secs)
            .field("models", &self.models)
            .finish()
    }
}

struct HeaderNames<'a>(&'a BTreeMap<String, String>);

impl fmt::Debug for HeaderNames<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map()
            .entries(self.0.keys().map(|name| (name, "<redacted>")))
            .finish()
    }
}

/// Top-level gateway configuration.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct GatewayConfig {
    pub default_model: Option<String>,
    pub providers: Vec<ProviderConfig>,
    /// Role routing table, e.g. `router = "opencode-go/deepseek-v4.1-flash"`.
    pub roles: BTreeMap<String, String>,
}

impl GatewayConfig {
    pub fn from_toml_str(text: &str) -> Result<Self, ConfigError> {
        let config: Self = toml::from_str(text).map_err(|error| {
            // `message()` excludes the source snippet, which may contain an
            // inline api_key value. Never render it in a config error.
            let message = match error.span() {
                Some(span) => format!(
                    "{} (at bytes {}..{})",
                    error.message(),
                    span.start,
                    span.end
                ),
                None => error.message().to_owned(),
            };
            ConfigError::Parse(message)
        })?;
        config.validate()?;
        Ok(config)
    }

    pub fn from_path(path: impl AsRef<Path>) -> Result<Self, ConfigError> {
        let path = path.as_ref();
        let text = std::fs::read_to_string(path).map_err(|error| ConfigError::Io {
            path: path.display().to_string(),
            message: error.to_string(),
        })?;
        Self::from_toml_str(&text)
    }

    /// Load from `$SBOT_CONFIG` when set; otherwise use built-in defaults.
    pub fn from_env() -> Result<Self, ConfigError> {
        match std::env::var("SBOT_CONFIG") {
            Ok(path) if !path.trim().is_empty() => Self::from_path(path),
            _ => Ok(Self::defaults()),
        }
    }

    /// Default configuration: implemented OpenAI Chat providers, a default model
    /// and role mappings. The Gemini native and OpenAI Responses presets are
    /// available via [`Self::presets`].
    pub fn defaults() -> Self {
        let providers = ["opencode-go", "deepseek", "openai", "anthropic"]
            .into_iter()
            .filter_map(ProviderConfig::preset)
            .collect();

        let mut roles = BTreeMap::new();
        roles.insert(
            "router".to_owned(),
            "opencode-go/deepseek-v4.1-flash".to_owned(),
        );
        roles.insert(
            "worker".to_owned(),
            "opencode-go/deepseek-v4.1-flash".to_owned(),
        );
        roles.insert(
            "utility".to_owned(),
            "opencode-go/minimax-m3.1-flash-free".to_owned(),
        );
        roles.insert("judge".to_owned(), "deepseek/deepseek-v4-pro".to_owned());

        Self {
            default_model: Some("opencode-go/deepseek-v4.1-flash".to_owned()),
            providers,
            roles,
        }
    }

    /// All six built-in vendor presets, including Gemini native and the
    /// OpenCode Go OpenAI Responses variant.
    pub fn presets() -> Vec<ProviderConfig> {
        Preset::ALL
            .iter()
            .copied()
            .map(Preset::provider_config)
            .collect()
    }

    pub fn provider(&self, id: &str) -> Option<&ProviderConfig> {
        self.providers.iter().find(|provider| provider.id == id)
    }

    pub fn model_spec(&self, provider_id: &str, model_id: &str) -> Option<&ModelSpec> {
        self.provider(provider_id)?.model(model_id)
    }

    pub fn role_map(&self) -> Result<BTreeMap<Role, String>, ConfigError> {
        let mut map = BTreeMap::new();
        for (name, model) in &self.roles {
            let role = Role::parse(name)
                .ok_or_else(|| ConfigError::Invalid(format!("unknown role '{name}' in [roles]")))?;
            if model.trim().is_empty() {
                return Err(ConfigError::Invalid(format!(
                    "role '{name}' maps to an empty model"
                )));
            }
            map.insert(role, model.clone());
        }
        Ok(map)
    }

    pub fn validate(&self) -> Result<(), ConfigError> {
        if self
            .default_model
            .as_deref()
            .is_some_and(|model| model.trim().is_empty())
        {
            return Err(ConfigError::Invalid(
                "default_model must not be empty".to_owned(),
            ));
        }

        let mut ids = HashSet::new();
        for provider in &self.providers {
            provider.validate()?;
            if !ids.insert(provider.id.as_str()) {
                return Err(ConfigError::DuplicateProvider(provider.id.clone()));
            }
        }
        self.role_map()?;
        Ok(())
    }
}

/// Built-in vendor preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Preset {
    OpencodeGo,
    OpencodeGoResponses,
    Deepseek,
    OpenAi,
    Anthropic,
    Gemini,
}

impl Preset {
    pub const ALL: [Preset; 6] = [
        Preset::OpencodeGo,
        Preset::OpencodeGoResponses,
        Preset::Deepseek,
        Preset::OpenAi,
        Preset::Anthropic,
        Preset::Gemini,
    ];

    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "opencode-go" | "opencode_go" | "opencode" => Self::OpencodeGo,
            "opencode-go-responses" | "opencode_go_responses" | "opencode-responses" => {
                Self::OpencodeGoResponses
            }
            "deepseek" => Self::Deepseek,
            "openai" => Self::OpenAi,
            "anthropic" | "claude" => Self::Anthropic,
            "gemini" | "google" => Self::Gemini,
            _ => return None,
        })
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::OpencodeGo => "opencode-go",
            Self::OpencodeGoResponses => "opencode-go-responses",
            Self::Deepseek => "deepseek",
            Self::OpenAi => "openai",
            Self::Anthropic => "anthropic",
            Self::Gemini => "gemini",
        }
    }

    pub fn protocol(self) -> Protocol {
        match self {
            Self::OpencodeGo | Self::Deepseek | Self::OpenAi => Protocol::OpenAiChat,
            Self::OpencodeGoResponses => Protocol::OpenAiResponses,
            Self::Anthropic => Protocol::Anthropic,
            Self::Gemini => Protocol::Gemini,
        }
    }

    /// Documented base URL (verify against vendor docs before release).
    pub fn base_url(self) -> &'static str {
        match self {
            Self::OpencodeGo | Self::OpencodeGoResponses => {
                "https://opencode.ai/inference/openai/v1"
            }
            Self::Deepseek => "https://api.deepseek.com",
            Self::OpenAi => "https://api.openai.com/v1",
            Self::Anthropic => "https://api.anthropic.com",
            Self::Gemini => "https://generativelanguage.googleapis.com/v1beta",
        }
    }

    pub fn auth(self) -> AuthKind {
        match self {
            Self::Anthropic | Self::Gemini => AuthKind::XApiKey,
            Self::OpencodeGo | Self::OpencodeGoResponses | Self::Deepseek | Self::OpenAi => {
                AuthKind::Bearer
            }
        }
    }

    pub fn api_key_env(self) -> &'static str {
        match self {
            Self::OpencodeGo | Self::OpencodeGoResponses => "OPENCODE_API_KEY",
            Self::Deepseek => "DEEPSEEK_API_KEY",
            Self::OpenAi => "OPENAI_API_KEY",
            Self::Anthropic => "ANTHROPIC_API_KEY",
            Self::Gemini => "GEMINI_API_KEY",
        }
    }

    pub fn provider_config(self) -> ProviderConfig {
        ProviderConfig {
            id: self.id().to_owned(),
            protocol: self.protocol(),
            base_url: self.base_url().to_owned(),
            auth: self.auth(),
            api_key: None,
            api_key_env: Some(self.api_key_env().to_owned()),
            headers: BTreeMap::new(),
            timeout_secs: default_timeout_secs(),
            models: self.models(),
        }
    }

    pub fn models(self) -> Vec<ModelSpec> {
        match self {
            Self::OpencodeGoResponses => Self::OpencodeGo.models(),
            Self::OpencodeGo => vec![
                ModelSpec {
                    id: "deepseek-v4.1-flash".into(),
                    display_name: "DeepSeek V4.1 Flash".into(),
                    context_window: 1_000_000,
                    max_output_tokens: 128_000,
                    capabilities: capabilities(true, true, true, true, true),
                    pricing: None,
                },
                ModelSpec {
                    id: "kimi-k3".into(),
                    display_name: "Kimi K3".into(),
                    context_window: 512_000,
                    max_output_tokens: 32_768,
                    capabilities: capabilities(true, true, true, true, true),
                    pricing: None,
                },
                ModelSpec {
                    id: "minimax-m3.1-flash-free".into(),
                    display_name: "MiniMax M3.1 Flash (free)".into(),
                    context_window: 200_000,
                    max_output_tokens: 16_384,
                    capabilities: capabilities(true, true, false, false, true),
                    pricing: None,
                },
            ],
            Self::Deepseek => vec![
                ModelSpec {
                    id: "deepseek-flash".into(),
                    display_name: "DeepSeek Flash".into(),
                    context_window: 128_000,
                    max_output_tokens: 8_192,
                    capabilities: capabilities(true, true, false, true, true),
                    pricing: None,
                },
                ModelSpec {
                    id: "deepseek-v4-pro".into(),
                    display_name: "DeepSeek V4 Pro".into(),
                    context_window: 256_000,
                    max_output_tokens: 64_000,
                    capabilities: capabilities(true, true, false, true, true),
                    pricing: None,
                },
            ],
            Self::OpenAi => vec![
                ModelSpec {
                    id: "gpt-6.1-sol".into(),
                    display_name: "GPT-6.1 Sol".into(),
                    context_window: 400_000,
                    max_output_tokens: 128_000,
                    capabilities: capabilities(true, true, true, true, true),
                    pricing: None,
                },
                ModelSpec {
                    id: "gpt-5.5".into(),
                    display_name: "GPT-5.5".into(),
                    context_window: 400_000,
                    max_output_tokens: 128_000,
                    capabilities: capabilities(true, true, true, true, true),
                    pricing: None,
                },
                ModelSpec {
                    id: "text-embedding-3-small".into(),
                    display_name: "Text Embedding 3 Small".into(),
                    context_window: 8_191,
                    max_output_tokens: 0,
                    capabilities: Capabilities {
                        streaming: false,
                        embeddings: true,
                        ..Capabilities::default()
                    },
                    pricing: None,
                },
            ],
            Self::Anthropic => vec![
                ModelSpec {
                    id: "claude-sonnet-4-5".into(),
                    display_name: "Claude Sonnet 4.5".into(),
                    context_window: 200_000,
                    max_output_tokens: 64_000,
                    capabilities: capabilities(true, true, true, true, true),
                    pricing: None,
                },
                ModelSpec {
                    id: "claude-opus-4-1".into(),
                    display_name: "Claude Opus 4.1".into(),
                    context_window: 200_000,
                    max_output_tokens: 32_000,
                    capabilities: capabilities(true, true, true, true, true),
                    pricing: None,
                },
            ],
            Self::Gemini => vec![
                ModelSpec {
                    id: "gemini-2.5-pro".into(),
                    display_name: "Gemini 2.5 Pro".into(),
                    context_window: 1_048_576,
                    max_output_tokens: 65_536,
                    capabilities: capabilities(true, true, true, true, true),
                    pricing: None,
                },
                ModelSpec {
                    id: "gemini-2.5-flash".into(),
                    display_name: "Gemini 2.5 Flash".into(),
                    context_window: 1_048_576,
                    max_output_tokens: 65_536,
                    capabilities: capabilities(true, true, true, true, true),
                    pricing: None,
                },
            ],
        }
    }
}

fn capabilities(
    tool_calls: bool,
    parallel_tool_calls: bool,
    vision: bool,
    reasoning: bool,
    json_mode: bool,
) -> Capabilities {
    Capabilities {
        streaming: true,
        tool_calls,
        parallel_tool_calls,
        vision,
        reasoning,
        json_mode,
        embeddings: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Usage;

    const CONFIG: &str = r#"
default_model = "opencode-go/deepseek-v4.1-flash"

[[providers]]
id = "opencode-go"
protocol = "openai_chat"
base_url = "https://opencode.ai/inference/openai/v1"
auth = "bearer"
api_key_env = "OPENCODE_API_KEY"
timeout_secs = 90
headers = { "X-Title" = "SBOT" }

[[providers.models]]
id = "deepseek-v4.1-flash"
display_name = "DeepSeek V4.1 Flash"
context_window = 1000000
max_output_tokens = 128000
capabilities = { streaming = true, tool_calls = true, reasoning = true, vision = true, json_mode = true }
pricing = { input_per_mtok = 0.2, output_per_mtok = 0.8 }

[[providers]]
id = "anthropic"
protocol = "anthropic"
base_url = "https://api.anthropic.com"
auth = "x_api_key"
api_key_env = "ANTHROPIC_API_KEY"

[roles]
router = "opencode-go/deepseek-v4.1-flash"
worker = "opencode-go/deepseek-v4.1-flash"
"#;

    #[test]
    fn parses_full_toml() {
        let config = GatewayConfig::from_toml_str(CONFIG).expect("valid config");
        assert_eq!(config.providers.len(), 2);
        assert_eq!(
            config.default_model.as_deref(),
            Some("opencode-go/deepseek-v4.1-flash")
        );
        assert_eq!(config.providers[0].timeout_secs, 90);
        assert_eq!(config.providers[0].headers["X-Title"], "SBOT");

        let model = config
            .model_spec("opencode-go", "deepseek-v4.1-flash")
            .expect("model");
        assert_eq!(model.context_window, 1_000_000);
        assert!(model.capabilities.tool_calls);
        assert!(!model.capabilities.embeddings);
        assert_eq!(model.pricing.expect("pricing").input_per_mtok, 0.2);

        let roles = config.role_map().expect("roles");
        assert_eq!(roles[&Role::Router], "opencode-go/deepseek-v4.1-flash");
        assert_eq!(roles.len(), 2);
    }

    #[test]
    fn parse_errors_do_not_echo_inline_secrets() {
        let bad = "[[providers]]\nid = \"x\"\napi_key = \"sk-inline-secret\"\nprotocol = \"openai_chat\"\nbase_url = 42\n";
        let error = GatewayConfig::from_toml_str(bad).expect_err("invalid toml");
        assert!(!error.to_string().contains("sk-inline-secret"));
    }

    #[test]
    fn rejects_duplicates_and_unknown_roles() {
        let duplicate = r#"
[[providers]]
id = "x"
protocol = "openai_chat"
base_url = "https://example.test"
[[providers]]
id = "x"
protocol = "openai_chat"
base_url = "https://example.test"
"#;
        assert!(matches!(
            GatewayConfig::from_toml_str(duplicate),
            Err(ConfigError::DuplicateProvider(id)) if id == "x"
        ));

        let bad_role = r#"
[roles]
captain = "x/y"
"#;
        assert!(matches!(
            GatewayConfig::from_toml_str(bad_role),
            Err(ConfigError::Invalid(_))
        ));
    }

    #[test]
    fn parses_responses_and_gemini_protocol_names() {
        let config = GatewayConfig::from_toml_str(
            r#"
[[providers]]
id = "responses"
protocol = "openai_responses"
base_url = "https://opencode.ai/inference/openai/v1"

[[providers]]
id = "gemini"
protocol = "gemini"
base_url = "https://generativelanguage.googleapis.com/v1beta"
auth = "x_api_key"
"#,
        )
        .expect("config");
        assert_eq!(config.providers[0].protocol, Protocol::OpenAiResponses);
        assert_eq!(config.providers[1].protocol, Protocol::Gemini);
        assert_eq!(config.providers[1].auth, AuthKind::XApiKey);
    }

    #[test]
    fn presets_have_documented_urls_and_models() {
        let presets = GatewayConfig::presets();
        assert_eq!(presets.len(), 6);
        let gemini = ProviderConfig::preset("gemini").expect("gemini preset");
        assert_eq!(gemini.protocol, Protocol::Gemini);
        assert_eq!(gemini.api_key_env.as_deref(), Some("GEMINI_API_KEY"));
        assert_eq!(
            gemini.base_url,
            "https://generativelanguage.googleapis.com/v1beta"
        );
        let responses = ProviderConfig::preset("opencode-go-responses").expect("responses preset");
        assert_eq!(responses.id, "opencode-go-responses");
        assert_eq!(responses.protocol, Protocol::OpenAiResponses);
        assert_eq!(responses.auth, AuthKind::Bearer);
        assert_eq!(
            responses.base_url,
            "https://opencode.ai/inference/openai/v1"
        );
        assert_eq!(responses.api_key_env.as_deref(), Some("OPENCODE_API_KEY"));
        assert_eq!(responses.models.len(), 3);
        assert_eq!(
            ProviderConfig::preset("opencode-go").unwrap().base_url,
            "https://opencode.ai/inference/openai/v1"
        );
        assert_eq!(
            ProviderConfig::preset("deepseek").unwrap().base_url,
            "https://api.deepseek.com"
        );
        assert_eq!(
            ProviderConfig::preset("openai").unwrap().base_url,
            "https://api.openai.com/v1"
        );

        let defaults = GatewayConfig::defaults();
        assert_eq!(defaults.providers.len(), 4);
        assert!(
            defaults
                .providers
                .iter()
                .all(|p| p.protocol != Protocol::Gemini)
        );
        defaults.validate().expect("defaults validate");
    }

    #[test]
    fn debug_redacts_api_keys_and_header_values() {
        let mut provider = ProviderConfig::new("secure", Protocol::OpenAiChat, "https://x.test");
        provider.api_key = Some("super-secret-key".to_owned());
        provider.headers.insert(
            "Authorization".to_owned(),
            "Bearer super-secret-key".to_owned(),
        );
        let rendered = format!("{provider:?}");
        assert!(!rendered.contains("super-secret-key"));
        assert!(rendered.contains("<redacted>"));
        assert!(rendered.contains("Authorization"));
    }

    #[test]
    fn pricing_cost_is_micro_usd() {
        let pricing = Pricing {
            input_per_mtok: 2.5,
            output_per_mtok: 10.0,
            cached_input_per_mtok: Some(1.25),
            reasoning_per_mtok: Some(20.0),
        };
        let usage = Usage {
            input_tokens: 1_000_000,
            output_tokens: 500_000,
            cached_tokens: 200_000,
            reasoning_tokens: 100_000,
        };
        // 800k * 2.5 + 200k * 1.25 + 500k * 10 + 100k * 20 = 9_250_000 micro-USD
        assert_eq!(pricing.cost_micros(&usage), 9_250_000);
        assert!(pricing.is_valid());
    }
}
