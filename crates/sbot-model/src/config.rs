//! TOML configuration, model catalog and built-in vendor presets.
//!
//! Secrets are only resolved from the environment (or an explicitly configured
//! `api_key`). They are never rendered by `Debug`, error messages or logs.

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::path::Path;

use reqwest::header::{HeaderName, HeaderValue};
use serde::{Deserialize, Serialize};
use sbot_domain::ReasoningEffort;
use thiserror::Error;

use crate::types::Role;

/// Header OpenCode Go uses to route a conversation consistently.
pub(crate) const OPENCODE_SESSION_HEADER: &str = "x-opencode-session";

/// User agent sent by presets whose gateway requires a client identity.
pub(crate) const SBOT_USER_AGENT: &str = concat!("sbot/", env!("CARGO_PKG_VERSION"));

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

/// Model-level thinking-level metadata.
///
/// `levels` is empty when the endpoint only advertises thinking support
/// without a level ladder. `source` records where the values came from so a
/// manual edit is never overwritten by a later `/models` refresh.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReasoningSpec {
    pub levels: Vec<ReasoningEffort>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_level: Option<ReasoningEffort>,
    /// Whether the endpoint also accepts an explicit off/on toggle.
    pub supports_toggle: bool,
    pub source: ReasoningSource,
}

impl Default for ReasoningSpec {
    fn default() -> Self {
        Self {
            levels: Vec::new(),
            default_level: None,
            supports_toggle: false,
            source: ReasoningSource::Unknown,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasoningSource {
    #[default]
    Unknown,
    /// Discovered from the provider's `/models` endpoint.
    Provider,
    /// Seeded from a built-in preset or static catalog.
    Catalog,
    /// Configured by the user; discovery must not overwrite it.
    Manual,
}

impl ReasoningSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Provider => "provider",
            Self::Catalog => "catalog",
            Self::Manual => "manual",
        }
    }

    pub fn from_wire(value: &str) -> Option<Self> {
        Some(match value {
            "unknown" => Self::Unknown,
            "provider" => Self::Provider,
            "catalog" => Self::Catalog,
            "manual" => Self::Manual,
            _ => return None,
        })
    }
}

const DEFAULT_REASONING_LEVELS: [ReasoningEffort; 3] = [
    ReasoningEffort::Low,
    ReasoningEffort::Medium,
    ReasoningEffort::High,
];

/// One model in the capability catalog.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ModelSpec {
    pub id: String,
    pub display_name: String,
    /// Disabled models stay in the local catalog but are not registered with
    /// the runtime gateway, so roles and tasks cannot select them.
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    pub context_window: u32,
    pub max_output_tokens: u32,
    pub capabilities: Capabilities,
    pub pricing: Option<Pricing>,
    /// Optional thinking-level ladder for this model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<ReasoningSpec>,
}

impl ModelSpec {
    pub fn display_name(&self) -> &str {
        if self.display_name.is_empty() {
            &self.id
        } else {
            &self.display_name
        }
    }

    /// Levels the UI may offer. A reasoning-capable model without metadata
    /// keeps the historical low/medium/high choices instead of silently
    /// losing the control.
    pub fn reasoning_levels(&self) -> &[ReasoningEffort] {
        if !self.capabilities.reasoning {
            return &[];
        }
        match self.reasoning.as_ref() {
            Some(spec) => &spec.levels,
            None => &DEFAULT_REASONING_LEVELS,
        }
    }

    /// Declared default, if it is still valid for this model.
    pub fn default_reasoning_level(&self) -> Option<ReasoningEffort> {
        self.reasoning
            .as_ref()
            .and_then(|spec| spec.default_level)
            .filter(|level| self.reasoning_levels().contains(level))
    }

    /// Keep a requested level when supported, otherwise choose the closest
    /// supported level. Returns `None` for models without an effort ladder.
    pub fn resolve_reasoning_level(
        &self,
        requested: ReasoningEffort,
    ) -> Option<ReasoningEffort> {
        let levels = self.reasoning_levels();
        if levels.is_empty() {
            return None;
        }
        if levels.contains(&requested) {
            Some(requested)
        } else {
            requested.nearest(levels)
        }
    }
}

/// Provider entry in configuration.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct ProviderConfig {
    pub id: String,
    /// Name shown by the model gateway UI. Empty falls back to `id`.
    #[serde(default)]
    pub display_name: String,
    /// Built-in preset this provider was created from, when any.
    #[serde(default)]
    pub template_id: Option<String>,
    /// Disabled providers are kept in local settings but are not registered
    /// with the runtime gateway.
    #[serde(default = "default_enabled")]
    pub enabled: bool,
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
    /// Header name that carries the conversation session id on text requests.
    ///
    /// Providers that route or cache by conversation (for example OpenCode
    /// Go) set this to their session header name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_header: Option<String>,
    /// User-Agent override for providers that require a client identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_agent: Option<String>,
    #[serde(default = "default_timeout_secs")]
    pub timeout_secs: u64,
    #[serde(default)]
    pub models: Vec<ModelSpec>,
}

fn default_timeout_secs() -> u64 {
    120
}

fn default_enabled() -> bool {
    true
}

impl ProviderConfig {
    pub fn new(id: impl Into<String>, protocol: Protocol, base_url: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            display_name: String::new(),
            template_id: None,
            enabled: true,
            protocol,
            base_url: base_url.into(),
            auth: AuthKind::default(),
            api_key: None,
            api_key_env: None,
            headers: BTreeMap::new(),
            session_header: None,
            user_agent: None,
            timeout_secs: default_timeout_secs(),
            models: Vec::new(),
        }
    }

    /// Display name with an id fallback for older provider files.
    pub fn display_name(&self) -> &str {
        if self.display_name.is_empty() {
            &self.id
        } else {
            &self.display_name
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

    /// Whether this provider belongs to the OpenCode Go family.
    ///
    /// Presets set `template_id`; hand-written provider files may only carry
    /// the conventional id, so both are accepted.
    pub(crate) fn is_opencode_go(&self) -> bool {
        matches!(
            self.template_id.as_deref(),
            Some("opencode-go" | "opencode-go-responses")
        ) || matches!(self.id.as_str(), "opencode-go" | "opencode-go-responses")
    }

    /// Built-in preset by id or documented alias (see [`Preset::parse`]).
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
        if let Some(name) = self.session_header.as_deref() {
            if name.trim().is_empty() {
                return Err(ConfigError::Invalid(format!(
                    "provider '{}' has an empty session_header",
                    self.id
                )));
            }
            HeaderName::from_bytes(name.as_bytes()).map_err(|_| {
                ConfigError::Invalid(format!(
                    "provider '{}' has an invalid session_header",
                    self.id
                ))
            })?;
        }
        if let Some(agent) = self.user_agent.as_deref() {
            if agent.trim().is_empty() {
                return Err(ConfigError::Invalid(format!(
                    "provider '{}' has an empty user_agent",
                    self.id
                )));
            }
            HeaderValue::from_str(agent).map_err(|_| {
                ConfigError::Invalid(format!("provider '{}' has an invalid user_agent", self.id))
            })?;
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
            if let Some(reasoning) = model.reasoning.as_ref() {
                let mut levels = HashSet::new();
                for level in &reasoning.levels {
                    if !levels.insert(*level) {
                        return Err(ConfigError::Invalid(format!(
                            "provider '{}' model '{}' repeats reasoning level '{}'",
                            self.id,
                            model.id,
                            level.as_str()
                        )));
                    }
                }
                if let Some(default) = reasoning.default_level
                    && !levels.contains(&default)
                {
                    return Err(ConfigError::Invalid(format!(
                        "provider '{}' model '{}' has default reasoning level '{}' outside its supported levels",
                        self.id,
                        model.id,
                        default.as_str()
                    )));
                }
            }
        }
        Ok(())
    }
}

impl fmt::Debug for ProviderConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProviderConfig")
            .field("id", &self.id)
            .field("display_name", &self.display_name)
            .field("template_id", &self.template_id)
            .field("enabled", &self.enabled)
            .field("protocol", &self.protocol)
            .field("base_url", &self.base_url)
            .field("auth", &self.auth)
            .field("api_key", &self.api_key.as_ref().map(|_| "<redacted>"))
            .field("api_key_env", &self.api_key_env)
            .field("headers", &HeaderNames(&self.headers))
            .field("session_header", &self.session_header)
            .field("user_agent", &self.user_agent)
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

/// Default per-provider stream-open concurrency limit.
pub const DEFAULT_PER_PROVIDER_CONCURRENCY: usize = 4;

/// Retry policy for model stream opens.
///
/// `max_attempts` counts the first attempt. Delays grow exponentially from
/// `base_backoff_ms` with a deterministic jitter and are capped by
/// `max_backoff_ms`. A provider `retry_after` hint replaces the computed delay
/// and is capped by the same upper bound.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RetryConfig {
    /// Total attempts per candidate, including the first one. Must be >= 1.
    pub max_attempts: u32,
    /// Base delay for the exponential backoff, in milliseconds.
    pub base_backoff_ms: u64,
    /// Upper bound for a single backoff, in milliseconds.
    pub max_backoff_ms: u64,
    /// Maximum deterministic jitter added to a computed backoff, in milliseconds.
    pub jitter_ms: u64,
}

impl Default for RetryConfig {
    fn default() -> Self {
        Self {
            max_attempts: 3,
            base_backoff_ms: 200,
            max_backoff_ms: 2_000,
            jitter_ms: 100,
        }
    }
}

impl RetryConfig {
    pub(crate) fn validate(&self) -> Result<(), ConfigError> {
        if self.max_attempts == 0 {
            return Err(ConfigError::Invalid(
                "retry.max_attempts must be at least 1".to_owned(),
            ));
        }
        Ok(())
    }
}

/// Per-provider circuit breaker policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CircuitBreakerConfig {
    /// Consecutive retryable failures that open the breaker. `0` disables it.
    pub failure_threshold: u32,
    /// Time the breaker stays open before allowing a probe, in seconds.
    pub cooldown_secs: u64,
}

impl Default for CircuitBreakerConfig {
    fn default() -> Self {
        Self {
            failure_threshold: 3,
            cooldown_secs: 30,
        }
    }
}

/// Top-level gateway configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GatewayConfig {
    pub default_model: Option<String>,
    /// Maximum concurrent stream opens per provider. `0` disables the limit.
    pub per_provider_concurrency: usize,
    pub retry: RetryConfig,
    pub circuit_breaker: CircuitBreakerConfig,
    /// Ordered fallback references keyed by role name or `provider/model`.
    ///
    /// Entries may themselves be role names or model references. Unknown
    /// providers are rejected when a fallback is first used, not at config
    /// load, because callers may register additional providers later.
    pub fallbacks: BTreeMap<String, Vec<String>>,
    pub providers: Vec<ProviderConfig>,
    /// Role routing table, e.g. `router = "opencode-go/deepseek-v4.1-flash"`.
    pub roles: BTreeMap<String, String>,
}

impl Default for GatewayConfig {
    fn default() -> Self {
        Self {
            default_model: None,
            per_provider_concurrency: DEFAULT_PER_PROVIDER_CONCURRENCY,
            retry: RetryConfig::default(),
            circuit_breaker: CircuitBreakerConfig::default(),
            fallbacks: BTreeMap::new(),
            providers: Vec::new(),
            roles: BTreeMap::new(),
        }
    }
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

    /// Built-in defaults.
    ///
    /// `SBOT_CONFIG` is the `sbotd` daemon configuration path, not a provider
    /// registry, so it is deliberately never read here. Callers that have a
    /// provider config file should use [`Self::from_path`] instead.
    pub fn from_env() -> Result<Self, ConfigError> {
        Ok(Self::defaults())
    }

    /// Default configuration: all five P0 vendors, a default model and role
    /// mappings. The OpenCode Go OpenAI Responses variant and the P1 presets are
    /// available via [`Self::presets`].
    pub fn defaults() -> Self {
        let providers = ["opencode-go", "deepseek", "openai", "anthropic", "gemini"]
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
            "opencode-go/minimax-m3.1-flash".to_owned(),
        );
        roles.insert("judge".to_owned(), "deepseek/deepseek-v4-pro".to_owned());

        Self {
            default_model: Some("opencode-go/deepseek-v4.1-flash".to_owned()),
            per_provider_concurrency: DEFAULT_PER_PROVIDER_CONCURRENCY,
            retry: RetryConfig::default(),
            circuit_breaker: CircuitBreakerConfig::default(),
            fallbacks: BTreeMap::new(),
            providers,
            roles,
        }
    }

    /// Restrict this configuration to providers accepted by `available` and
    /// repoint the default model plus every role at the first remaining
    /// provider's first model.
    ///
    /// Used by the daemon for built-in defaults: a fresh install must route to
    /// a vendor that actually has a credential instead of the first preset.
    /// Returns the selected `provider/model` reference, or `None` (leaving
    /// `self` untouched) when no provider passes `available` or none has a
    /// model.
    pub fn select_available(
        &mut self,
        available: impl Fn(&ProviderConfig) -> bool,
    ) -> Option<String> {
        let selected = self.providers.iter().find_map(|provider| {
            if !available(provider) {
                return None;
            }
            provider
                .models
                .first()
                .map(|model| format!("{}/{}", provider.id, model.id))
        })?;

        self.providers.retain(|provider| available(provider));
        self.default_model = Some(selected.clone());
        self.roles.clear();
        for role in ["router", "worker", "utility", "judge"] {
            self.roles.insert(role.to_owned(), selected.clone());
        }
        Some(selected)
    }

    /// All built-in vendor presets, including Gemini native, the OpenCode Go
    /// OpenAI Responses variant and the P1 OpenAI-compatible vendors.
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

        self.retry.validate()?;
        self.validate_fallbacks()?;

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

    /// Validate fallback entries without requiring providers to be present.
    ///
    /// Provider and model existence is checked lazily by the gateway on first
    /// use, so partial preset configurations remain loadable.
    fn validate_fallbacks(&self) -> Result<(), ConfigError> {
        for (target, chain) in &self.fallbacks {
            let target = target.trim();
            if target.is_empty() {
                return Err(ConfigError::Invalid(
                    "fallbacks must not contain an empty target".to_owned(),
                ));
            }
            let target_reference = self.canonical_reference(target);
            for entry in chain {
                let entry = entry.trim();
                if entry.is_empty() {
                    return Err(ConfigError::Invalid(format!(
                        "fallback for '{target}' must not be empty"
                    )));
                }
                if entry == target {
                    return Err(ConfigError::Invalid(format!(
                        "fallback for '{target}' must not point at itself"
                    )));
                }
                if let Some(target_reference) = target_reference.as_deref()
                    && self.canonical_reference(entry).as_deref() == Some(target_reference)
                {
                    return Err(ConfigError::Invalid(format!(
                        "fallback for '{target}' resolves to itself via '{entry}'"
                    )));
                }
            }
        }
        Ok(())
    }

    /// Resolve a role name through `[roles]`; model references are returned
    /// as-is. Returns `None` for roles that are not configured.
    fn canonical_reference(&self, target: &str) -> Option<String> {
        let target = target.trim();
        if target.is_empty() {
            return None;
        }
        if let Some(role) = Role::parse(target) {
            return self
                .roles
                .get(role.as_str())
                .map(|model| model.trim().to_owned());
        }
        Some(target.to_owned())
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
    OpenRouter,
    Ollama,
    Qwen,
    Moonshot,
    Zhipu,
    SiliconFlow,
    Volcengine,
}

impl Preset {
    pub const ALL: [Preset; 13] = [
        Preset::OpencodeGo,
        Preset::OpencodeGoResponses,
        Preset::Deepseek,
        Preset::OpenAi,
        Preset::Anthropic,
        Preset::Gemini,
        Preset::OpenRouter,
        Preset::Ollama,
        Preset::Qwen,
        Preset::Moonshot,
        Preset::Zhipu,
        Preset::SiliconFlow,
        Preset::Volcengine,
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
            "openrouter" | "open-router" | "open_router" => Self::OpenRouter,
            "ollama" => Self::Ollama,
            "qwen" | "dashscope" | "tongyi" | "qwen-dashscope" => Self::Qwen,
            "moonshot" | "kimi" | "moonshot-ai" => Self::Moonshot,
            "zhipu" | "glm" | "zhipuai" | "bigmodel" => Self::Zhipu,
            "siliconflow" | "silicon-flow" | "silicon_flow" => Self::SiliconFlow,
            "volcengine" | "ark" | "volcengine-ark" | "doubao" => Self::Volcengine,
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
            Self::OpenRouter => "openrouter",
            Self::Ollama => "ollama",
            Self::Qwen => "qwen",
            Self::Moonshot => "moonshot",
            Self::Zhipu => "zhipu",
            Self::SiliconFlow => "siliconflow",
            Self::Volcengine => "volcengine",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::OpencodeGo => "OpenCode Go",
            Self::OpencodeGoResponses => "OpenCode Go (Responses)",
            Self::Deepseek => "DeepSeek",
            Self::OpenAi => "OpenAI",
            Self::Anthropic => "Anthropic",
            Self::Gemini => "Google Gemini",
            Self::OpenRouter => "OpenRouter",
            Self::Ollama => "Ollama",
            Self::Qwen => "通义千问",
            Self::Moonshot => "Moonshot / Kimi",
            Self::Zhipu => "智谱 GLM",
            Self::SiliconFlow => "SiliconFlow",
            Self::Volcengine => "火山方舟",
        }
    }

    pub fn protocol(self) -> Protocol {
        match self {
            Self::OpencodeGo
            | Self::Deepseek
            | Self::OpenAi
            | Self::OpenRouter
            | Self::Ollama
            | Self::Qwen
            | Self::Moonshot
            | Self::Zhipu
            | Self::SiliconFlow
            | Self::Volcengine => Protocol::OpenAiChat,
            Self::OpencodeGoResponses => Protocol::OpenAiResponses,
            Self::Anthropic => Protocol::Anthropic,
            Self::Gemini => Protocol::Gemini,
        }
    }

    /// Documented base URL (verify against vendor docs before release).
    pub fn base_url(self) -> &'static str {
        match self {
            Self::OpencodeGo | Self::OpencodeGoResponses => "https://opencode.ai/zen/go/v1",
            Self::Deepseek => "https://api.deepseek.com",
            Self::OpenAi => "https://api.openai.com/v1",
            Self::Anthropic => "https://api.anthropic.com",
            Self::Gemini => "https://generativelanguage.googleapis.com/v1beta",
            Self::OpenRouter => "https://openrouter.ai/api/v1",
            Self::Ollama => "http://localhost:11434/v1",
            Self::Qwen => "https://dashscope.aliyuncs.com/compatible-mode/v1",
            Self::Moonshot => "https://api.moonshot.cn/v1",
            Self::Zhipu => "https://open.bigmodel.cn/api/paas/v4",
            Self::SiliconFlow => "https://api.siliconflow.cn/v1",
            Self::Volcengine => "https://ark.cn-beijing.volces.com/api/v3",
        }
    }

    pub fn auth(self) -> AuthKind {
        match self {
            Self::Anthropic | Self::Gemini => AuthKind::XApiKey,
            Self::Ollama => AuthKind::None,
            Self::OpencodeGo
            | Self::OpencodeGoResponses
            | Self::Deepseek
            | Self::OpenAi
            | Self::OpenRouter
            | Self::Qwen
            | Self::Moonshot
            | Self::Zhipu
            | Self::SiliconFlow
            | Self::Volcengine => AuthKind::Bearer,
        }
    }

    /// Key environment variable, or `None` for keyless local endpoints.
    pub fn api_key_env(self) -> Option<&'static str> {
        match self {
            Self::OpencodeGo | Self::OpencodeGoResponses => Some("OPENCODE_API_KEY"),
            Self::Deepseek => Some("DEEPSEEK_API_KEY"),
            Self::OpenAi => Some("OPENAI_API_KEY"),
            Self::Anthropic => Some("ANTHROPIC_API_KEY"),
            Self::Gemini => Some("GEMINI_API_KEY"),
            Self::OpenRouter => Some("OPENROUTER_API_KEY"),
            Self::Ollama => None,
            Self::Qwen => Some("DASHSCOPE_API_KEY"),
            Self::Moonshot => Some("MOONSHOT_API_KEY"),
            Self::Zhipu => Some("ZHIPU_API_KEY"),
            Self::SiliconFlow => Some("SILICONFLOW_API_KEY"),
            Self::Volcengine => Some("ARK_API_KEY"),
        }
    }

    /// Conversation session header required by this provider, if any.
    pub fn session_header(self) -> Option<&'static str> {
        match self {
            Self::OpencodeGo | Self::OpencodeGoResponses => Some(OPENCODE_SESSION_HEADER),
            _ => None,
        }
    }

    /// User agent required by this provider, if any.
    pub fn user_agent(self) -> Option<&'static str> {
        match self {
            Self::OpencodeGo | Self::OpencodeGoResponses => Some(SBOT_USER_AGENT),
            _ => None,
        }
    }

    pub fn provider_config(self) -> ProviderConfig {
        ProviderConfig {
            id: self.id().to_owned(),
            display_name: self.display_name().to_owned(),
            template_id: Some(self.id().to_owned()),
            enabled: true,
            protocol: self.protocol(),
            base_url: self.base_url().to_owned(),
            auth: self.auth(),
            api_key: None,
            api_key_env: self.api_key_env().map(str::to_owned),
            headers: BTreeMap::new(),
            session_header: self.session_header().map(str::to_owned),
            user_agent: self.user_agent().map(str::to_owned),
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
                    enabled: true,
                    capabilities: capabilities(true, true, true, true, true),
                    pricing: None,
                    reasoning: opencode_go_reasoning("deepseek-v4.1-flash"),
                },
                ModelSpec {
                    id: "kimi-k3".into(),
                    display_name: "Kimi K3".into(),
                    context_window: 512_000,
                    max_output_tokens: 32_768,
                    enabled: true,
                    capabilities: capabilities(true, true, true, true, true),
                    pricing: None,
                    reasoning: opencode_go_reasoning("kimi-k3"),
                },
                ModelSpec {
                    id: "minimax-m3.1-flash".into(),
                    display_name: "MiniMax M3.1 Flash".into(),
                    context_window: 200_000,
                    max_output_tokens: 16_384,
                    enabled: true,
                    capabilities: capabilities(true, true, false, true, true),
                    pricing: None,
                    reasoning: opencode_go_reasoning("minimax-m3.1-flash"),
                },
            ],
            Self::Deepseek => vec![
                ModelSpec {
                    id: "deepseek-flash".into(),
                    display_name: "DeepSeek Flash".into(),
                    context_window: 128_000,
                    max_output_tokens: 8_192,
                    enabled: true,
                    capabilities: capabilities(true, true, false, true, true),
                    pricing: None,
                    reasoning: None,
                },
                ModelSpec {
                    id: "deepseek-v4-pro".into(),
                    display_name: "DeepSeek V4 Pro".into(),
                    context_window: 256_000,
                    max_output_tokens: 64_000,
                    enabled: true,
                    capabilities: capabilities(true, true, false, true, true),
                    pricing: None,
                    reasoning: None,
                },
            ],
            Self::OpenAi => vec![
                ModelSpec {
                    id: "gpt-6.1-sol".into(),
                    display_name: "GPT-6.1 Sol".into(),
                    context_window: 400_000,
                    max_output_tokens: 128_000,
                    enabled: true,
                    capabilities: capabilities(true, true, true, true, true),
                    pricing: None,
                    reasoning: None,
                },
                ModelSpec {
                    id: "gpt-5.5".into(),
                    display_name: "GPT-5.5".into(),
                    context_window: 400_000,
                    max_output_tokens: 128_000,
                    enabled: true,
                    capabilities: capabilities(true, true, true, true, true),
                    pricing: None,
                    reasoning: None,
                },
                ModelSpec {
                    id: "text-embedding-3-small".into(),
                    display_name: "Text Embedding 3 Small".into(),
                    context_window: 8_191,
                    max_output_tokens: 0,
                    enabled: true,
                    capabilities: Capabilities {
                        streaming: false,
                        embeddings: true,
                        ..Capabilities::default()
                    },
                    pricing: None,
                    reasoning: None,
                },
            ],
            Self::Anthropic => vec![
                ModelSpec {
                    id: "claude-sonnet-4-5".into(),
                    display_name: "Claude Sonnet 4.5".into(),
                    context_window: 200_000,
                    max_output_tokens: 64_000,
                    enabled: true,
                    capabilities: capabilities(true, true, true, true, true),
                    pricing: None,
                    reasoning: None,
                },
                ModelSpec {
                    id: "claude-opus-4-1".into(),
                    display_name: "Claude Opus 4.1".into(),
                    context_window: 200_000,
                    max_output_tokens: 32_000,
                    enabled: true,
                    capabilities: capabilities(true, true, true, true, true),
                    pricing: None,
                    reasoning: None,
                },
            ],
            Self::Gemini => vec![
                ModelSpec {
                    id: "gemini-2.5-pro".into(),
                    display_name: "Gemini 2.5 Pro".into(),
                    context_window: 1_048_576,
                    max_output_tokens: 65_536,
                    enabled: true,
                    capabilities: capabilities(true, true, true, true, true),
                    pricing: None,
                    reasoning: None,
                },
                ModelSpec {
                    id: "gemini-2.5-flash".into(),
                    display_name: "Gemini 2.5 Flash".into(),
                    context_window: 1_048_576,
                    max_output_tokens: 65_536,
                    enabled: true,
                    capabilities: capabilities(true, true, true, true, true),
                    pricing: None,
                    reasoning: None,
                },
            ],
            Self::OpenRouter => vec![
                ModelSpec {
                    id: "openai/gpt-5.5".into(),
                    display_name: "GPT-5.5 (OpenRouter)".into(),
                    context_window: 400_000,
                    max_output_tokens: 128_000,
                    enabled: true,
                    capabilities: capabilities(true, true, true, true, true),
                    pricing: None,
                    reasoning: None,
                },
                ModelSpec {
                    id: "anthropic/claude-sonnet-4-5".into(),
                    display_name: "Claude Sonnet 4.5 (OpenRouter)".into(),
                    context_window: 200_000,
                    max_output_tokens: 64_000,
                    enabled: true,
                    capabilities: capabilities(true, true, true, true, true),
                    pricing: None,
                    reasoning: None,
                },
                ModelSpec {
                    id: "deepseek/deepseek-v4-pro".into(),
                    display_name: "DeepSeek V4 Pro (OpenRouter)".into(),
                    context_window: 256_000,
                    max_output_tokens: 64_000,
                    enabled: true,
                    capabilities: capabilities(true, true, false, true, true),
                    pricing: None,
                    reasoning: None,
                },
            ],
            Self::Ollama => vec![
                ModelSpec {
                    id: "qwen3:8b".into(),
                    display_name: "Qwen3 8B (Ollama)".into(),
                    context_window: 32_768,
                    max_output_tokens: 8_192,
                    enabled: true,
                    capabilities: capabilities(true, false, false, false, true),
                    pricing: None,
                    reasoning: None,
                },
                ModelSpec {
                    id: "llama3.3:70b".into(),
                    display_name: "Llama 3.3 70B (Ollama)".into(),
                    context_window: 131_072,
                    max_output_tokens: 8_192,
                    enabled: true,
                    capabilities: capabilities(true, false, false, false, true),
                    pricing: None,
                    reasoning: None,
                },
            ],
            Self::Qwen => vec![
                ModelSpec {
                    id: "qwen3-max".into(),
                    display_name: "Qwen3 Max".into(),
                    context_window: 262_144,
                    max_output_tokens: 32_768,
                    enabled: true,
                    capabilities: capabilities(true, false, false, true, true),
                    pricing: None,
                    reasoning: None,
                },
                ModelSpec {
                    id: "qwen-plus".into(),
                    display_name: "Qwen Plus".into(),
                    context_window: 131_072,
                    max_output_tokens: 16_384,
                    enabled: true,
                    capabilities: capabilities(true, false, false, false, true),
                    pricing: None,
                    reasoning: None,
                },
            ],
            Self::Moonshot => vec![
                ModelSpec {
                    id: "kimi-k3".into(),
                    display_name: "Kimi K3".into(),
                    context_window: 256_000,
                    max_output_tokens: 32_768,
                    enabled: true,
                    capabilities: capabilities(true, false, false, true, true),
                    pricing: None,
                    reasoning: None,
                },
                ModelSpec {
                    id: "moonshot-v1-128k".into(),
                    display_name: "Moonshot V1 128K".into(),
                    context_window: 128_000,
                    max_output_tokens: 8_192,
                    enabled: true,
                    capabilities: capabilities(true, false, false, false, true),
                    pricing: None,
                    reasoning: None,
                },
            ],
            Self::Zhipu => vec![ModelSpec {
                id: "glm-4.6".into(),
                display_name: "GLM-4.6".into(),
                context_window: 200_000,
                max_output_tokens: 65_536,
                enabled: true,
                capabilities: capabilities(true, false, false, true, true),
                pricing: None,
                reasoning: None,
            }],
            Self::SiliconFlow => vec![ModelSpec {
                id: "deepseek-ai/DeepSeek-V3".into(),
                display_name: "DeepSeek V3 (SiliconFlow)".into(),
                context_window: 128_000,
                max_output_tokens: 8_192,
                enabled: true,
                capabilities: capabilities(true, false, false, false, true),
                pricing: None,
                reasoning: None,
            }],
            Self::Volcengine => vec![ModelSpec {
                id: "doubao-seed-1.6".into(),
                display_name: "Doubao Seed 1.6".into(),
                context_window: 256_000,
                max_output_tokens: 32_768,
                enabled: true,
                capabilities: capabilities(true, false, true, true, true),
                pricing: None,
                reasoning: None,
            }],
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

fn catalog_reasoning(levels: &[ReasoningEffort]) -> ReasoningSpec {
    ReasoningSpec {
        levels: levels.to_vec(),
        default_level: None,
        supports_toggle: false,
        source: ReasoningSource::Catalog,
    }
}

/// Verified thinking levels exposed by the OpenCode Go model endpoint.
///
/// Kept in one place so the preset and the stored-document migration cannot
/// drift apart.
pub(crate) fn opencode_go_reasoning(model_id: &str) -> Option<ReasoningSpec> {
    match model_id {
        "deepseek-v4.1-flash" => Some(catalog_reasoning(&[
            ReasoningEffort::Low,
            ReasoningEffort::High,
            ReasoningEffort::Max,
        ])),
        "kimi-k3" => Some(catalog_reasoning(&[ReasoningEffort::Max])),
        "minimax-m3.1-flash" => Some(catalog_reasoning(&[
            ReasoningEffort::Low,
            ReasoningEffort::Medium,
            ReasoningEffort::High,
            ReasoningEffort::XHigh,
            ReasoningEffort::Max,
        ])),
        _ => None,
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
base_url = "https://opencode.ai/zen/go/v1"
auth = "bearer"
api_key_env = "OPENCODE_API_KEY"
timeout_secs = 90
headers = { "X-Title" = "SBOT" }
session_header = "x-opencode-session"
user_agent = "sbot/test"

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
        assert_eq!(
            config.providers[0].session_header.as_deref(),
            Some("x-opencode-session")
        );
        assert_eq!(config.providers[0].user_agent.as_deref(), Some("sbot/test"));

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
    fn parses_model_reasoning_levels() {
        let config = GatewayConfig::from_toml_str(
            r#"
[[providers]]
id = "custom"
protocol = "openai_chat"
base_url = "https://example.com/v1"

[[providers.models]]
id = "thinking-model"
capabilities = { reasoning = true }

[providers.models.reasoning]
levels = ["low", "high", "max"]
default_level = "high"
source = "catalog"
"#,
        )
        .expect("valid reasoning config");
        let model = config.model_spec("custom", "thinking-model").expect("model");
        let reasoning = model.reasoning.as_ref().expect("reasoning");
        assert_eq!(
            reasoning.levels,
            vec![
                ReasoningEffort::Low,
                ReasoningEffort::High,
                ReasoningEffort::Max
            ]
        );
        assert_eq!(reasoning.default_level, Some(ReasoningEffort::High));
        assert_eq!(reasoning.source, ReasoningSource::Catalog);
        assert_eq!(
            model.resolve_reasoning_level(ReasoningEffort::Medium),
            Some(ReasoningEffort::High)
        );
    }

    #[test]
    fn rejects_reasoning_default_outside_supported_levels() {
        let error = GatewayConfig::from_toml_str(
            r#"
[[providers]]
id = "custom"
protocol = "openai_chat"
base_url = "https://example.com/v1"

[[providers.models]]
id = "thinking-model"
[providers.models.reasoning]
levels = ["low", "high"]
default_level = "max"
"#,
        )
        .expect_err("invalid default");
        assert!(error.to_string().contains("default reasoning level"));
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
base_url = "https://opencode.ai/zen/go/v1"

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
        assert_eq!(presets.len(), 13);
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
        assert_eq!(responses.base_url, "https://opencode.ai/zen/go/v1");
        assert_eq!(responses.api_key_env.as_deref(), Some("OPENCODE_API_KEY"));
        assert_eq!(responses.models.len(), 3);
        assert_eq!(
            ProviderConfig::preset("opencode-go").unwrap().base_url,
            "https://opencode.ai/zen/go/v1"
        );
        let go = ProviderConfig::preset("opencode-go").expect("open code go preset");
        assert_eq!(go.session_header.as_deref(), Some(OPENCODE_SESSION_HEADER));
        assert_eq!(go.user_agent.as_deref(), Some(SBOT_USER_AGENT));
        assert!(
            go.models
                .iter()
                .any(|model| model.id == "minimax-m3.1-flash")
        );
        assert!(
            !go.models.iter().any(|model| model.id.ends_with("-free")),
            "free chat models are rejected outside OpenCode"
        );
        let deepseek = ProviderConfig::preset("deepseek").expect("deepseek preset");
        assert_eq!(deepseek.session_header, None);
        assert_eq!(deepseek.user_agent, None);
        assert_eq!(
            ProviderConfig::preset("deepseek").unwrap().base_url,
            "https://api.deepseek.com"
        );
        assert_eq!(
            ProviderConfig::preset("openai").unwrap().base_url,
            "https://api.openai.com/v1"
        );

        let defaults = GatewayConfig::defaults();
        assert_eq!(defaults.providers.len(), 5);
        assert_eq!(
            defaults
                .providers
                .iter()
                .map(|p| p.id.as_str())
                .collect::<Vec<_>>(),
            vec!["opencode-go", "deepseek", "openai", "anthropic", "gemini"]
        );
        assert_eq!(
            defaults.provider("gemini").unwrap().protocol,
            Protocol::Gemini
        );
        defaults.validate().expect("defaults validate");
    }

    #[test]
    fn defaults_include_all_p0_provider_ids() {
        let defaults = GatewayConfig::defaults();
        for id in ["opencode-go", "deepseek", "openai", "anthropic", "gemini"] {
            assert!(defaults.provider(id).is_some(), "missing P0 provider {id}");
        }
        assert_eq!(defaults.providers.len(), 5);
        defaults.validate().expect("defaults validate");
    }

    #[test]
    fn select_available_follows_the_only_keyed_provider() {
        let mut openai = GatewayConfig::defaults();
        let selected = openai
            .select_available(|provider| provider.id == "openai")
            .expect("openai is available");
        assert_eq!(selected, "openai/gpt-6.1-sol");
        assert_eq!(openai.default_model.as_deref(), Some("openai/gpt-6.1-sol"));
        assert_eq!(openai.providers.len(), 1);
        assert_eq!(openai.providers[0].id, "openai");
        for role in ["router", "worker", "utility", "judge"] {
            assert_eq!(
                openai.roles.get(role).map(String::as_str),
                Some("openai/gpt-6.1-sol")
            );
        }

        let mut deepseek = GatewayConfig::defaults();
        let selected = deepseek
            .select_available(|provider| provider.id == "deepseek")
            .expect("deepseek is available");
        assert_eq!(selected, "deepseek/deepseek-flash");
        assert_eq!(
            deepseek.default_model.as_deref(),
            Some("deepseek/deepseek-flash")
        );
        assert_eq!(deepseek.providers.len(), 1);
        assert_eq!(deepseek.providers[0].id, "deepseek");
        for role in ["router", "worker", "utility", "judge"] {
            assert_eq!(
                deepseek.roles.get(role).map(String::as_str),
                Some("deepseek/deepseek-flash")
            );
        }
    }

    #[test]
    fn select_available_without_keys_leaves_defaults_untouched() {
        let mut config = GatewayConfig::defaults();
        assert!(config.select_available(|_| false).is_none());
        assert_eq!(
            config.default_model.as_deref(),
            Some("opencode-go/deepseek-v4.1-flash")
        );
        assert_eq!(config.providers.len(), 5);
        assert_eq!(
            config.roles.get("worker").map(String::as_str),
            Some("opencode-go/deepseek-v4.1-flash")
        );
        config
            .validate()
            .expect("untouched defaults still validate");
    }

    #[test]
    fn select_available_skips_providers_without_models() {
        let mut config = GatewayConfig::defaults();
        let mut empty = ProviderConfig::new("empty", Protocol::OpenAiChat, "https://empty.test");
        empty.api_key_env = Some("EMPTY_API_KEY".to_owned());
        config.providers.insert(0, empty);
        let selected = config
            .select_available(|provider| provider.id == "empty" || provider.id == "openai")
            .expect("openai has models");
        assert_eq!(selected, "openai/gpt-6.1-sol");
        assert_eq!(config.providers.len(), 2);
        assert_eq!(config.default_model.as_deref(), Some("openai/gpt-6.1-sol"));
    }

    #[test]
    fn every_preset_is_complete_and_round_trips() {
        assert_eq!(Preset::ALL.len(), 13);
        for preset in Preset::ALL {
            let provider = preset.provider_config();
            assert!(!preset.id().is_empty());
            assert!(!preset.base_url().is_empty());
            assert!(
                !preset.models().is_empty(),
                "preset {} has no models",
                preset.id()
            );
            assert_eq!(Preset::parse(preset.id()), Some(preset));
            assert_eq!(ProviderConfig::preset(preset.id()), Some(provider.clone()));
            provider
                .validate()
                .unwrap_or_else(|error| panic!("preset {} is invalid: {error}", preset.id()));
        }
    }

    #[test]
    fn p1_presets_parse_and_validate() {
        let expected = [
            (
                "openrouter",
                "https://openrouter.ai/api/v1",
                Some("OPENROUTER_API_KEY"),
            ),
            ("ollama", "http://localhost:11434/v1", None),
            (
                "qwen",
                "https://dashscope.aliyuncs.com/compatible-mode/v1",
                Some("DASHSCOPE_API_KEY"),
            ),
            (
                "moonshot",
                "https://api.moonshot.cn/v1",
                Some("MOONSHOT_API_KEY"),
            ),
            (
                "zhipu",
                "https://open.bigmodel.cn/api/paas/v4",
                Some("ZHIPU_API_KEY"),
            ),
            (
                "siliconflow",
                "https://api.siliconflow.cn/v1",
                Some("SILICONFLOW_API_KEY"),
            ),
            (
                "volcengine",
                "https://ark.cn-beijing.volces.com/api/v3",
                Some("ARK_API_KEY"),
            ),
        ];
        for (id, base_url, api_key_env) in expected {
            let preset = Preset::parse(id).unwrap_or_else(|| panic!("missing preset {id}"));
            let provider = ProviderConfig::preset(id).expect("provider preset");
            assert_eq!(preset.id(), id);
            assert_eq!(provider.protocol, Protocol::OpenAiChat);
            assert_eq!(provider.base_url, base_url);
            assert_eq!(provider.api_key_env.as_deref(), api_key_env);
            assert!(!provider.models.is_empty());
            provider.validate().expect("P1 preset validates");
        }

        assert_eq!(Preset::parse("open-router"), Some(Preset::OpenRouter));
        assert_eq!(Preset::parse("dashscope"), Some(Preset::Qwen));
        assert_eq!(Preset::parse("kimi"), Some(Preset::Moonshot));
        assert_eq!(Preset::parse("glm"), Some(Preset::Zhipu));
        assert_eq!(Preset::parse("ark"), Some(Preset::Volcengine));
        assert_eq!(
            ProviderConfig::preset("ollama").unwrap().auth,
            AuthKind::None
        );
    }

    #[test]
    fn rejects_invalid_compatibility_headers() {
        let mut provider = ProviderConfig::new("x", Protocol::OpenAiChat, "https://x.test");
        provider.session_header = Some("bad header".to_owned());
        assert!(matches!(
            provider.validate(),
            Err(ConfigError::Invalid(message)) if message.contains("session_header")
        ));

        provider.session_header = Some("x-session".to_owned());
        provider.user_agent = Some("bad\nagent".to_owned());
        assert!(matches!(
            provider.validate(),
            Err(ConfigError::Invalid(message)) if message.contains("user_agent")
        ));

        provider.user_agent = Some("sbot/test".to_owned());
        provider.validate().expect("valid compatibility headers");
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

    #[test]
    fn resilience_defaults_are_backward_compatible() {
        let config = GatewayConfig::default();
        assert_eq!(config.per_provider_concurrency, 4);
        assert_eq!(
            config.retry,
            RetryConfig {
                max_attempts: 3,
                base_backoff_ms: 200,
                max_backoff_ms: 2_000,
                jitter_ms: 100,
            }
        );
        assert_eq!(
            config.circuit_breaker,
            CircuitBreakerConfig {
                failure_threshold: 3,
                cooldown_secs: 30,
            }
        );
        assert!(config.fallbacks.is_empty());

        let legacy = GatewayConfig::from_toml_str("default_model = \"alpha/chat\"\n")
            .expect("legacy config still parses");
        assert_eq!(legacy.retry, RetryConfig::default());
        assert_eq!(legacy.per_provider_concurrency, 4);
        assert_eq!(legacy.circuit_breaker, CircuitBreakerConfig::default());
        assert!(legacy.fallbacks.is_empty());

        let defaults = GatewayConfig::defaults();
        assert_eq!(defaults.per_provider_concurrency, 4);
        assert_eq!(defaults.retry, RetryConfig::default());
        assert_eq!(defaults.circuit_breaker, CircuitBreakerConfig::default());
    }

    #[test]
    fn parses_and_round_trips_resilience_config() {
        let config = GatewayConfig::from_toml_str(
            r#"
per_provider_concurrency = 2

[retry]
max_attempts = 5
base_backoff_ms = 40
max_backoff_ms = 500
jitter_ms = 17

[circuit_breaker]
failure_threshold = 4
cooldown_secs = 7

[fallbacks]
worker = ["deepseek/deepseek-v4-pro", "openai/gpt-5.5"]
"opencode-go/deepseek-v4.1-flash" = ["deepseek/deepseek-v4-pro"]

[roles]
worker = "opencode-go/deepseek-v4.1-flash"
"#,
        )
        .expect("resilience config");

        assert_eq!(config.per_provider_concurrency, 2);
        assert_eq!(
            config.retry,
            RetryConfig {
                max_attempts: 5,
                base_backoff_ms: 40,
                max_backoff_ms: 500,
                jitter_ms: 17,
            }
        );
        assert_eq!(
            config.circuit_breaker,
            CircuitBreakerConfig {
                failure_threshold: 4,
                cooldown_secs: 7,
            }
        );
        assert_eq!(
            config.fallbacks["worker"],
            vec![
                "deepseek/deepseek-v4-pro".to_owned(),
                "openai/gpt-5.5".to_owned()
            ]
        );
        assert_eq!(
            config.fallbacks["opencode-go/deepseek-v4.1-flash"],
            vec!["deepseek/deepseek-v4-pro".to_owned()]
        );

        let rendered = toml::to_string(&config).expect("serialize");
        let reparsed = GatewayConfig::from_toml_str(&rendered).expect("reparse");
        assert_eq!(reparsed, config);
    }

    #[test]
    fn rejects_invalid_resilience_settings() {
        let mut config = GatewayConfig::default();
        config.retry.max_attempts = 0;
        assert!(matches!(
            config.validate(),
            Err(ConfigError::Invalid(message)) if message.contains("max_attempts")
        ));

        let mut config = GatewayConfig::default();
        config
            .fallbacks
            .insert("worker".to_owned(), vec![String::new()]);
        assert!(matches!(
            config.validate(),
            Err(ConfigError::Invalid(message)) if message.contains("must not be empty")
        ));

        let mut config = GatewayConfig::default();
        config
            .fallbacks
            .insert("worker".to_owned(), vec!["worker".to_owned()]);
        assert!(matches!(
            config.validate(),
            Err(ConfigError::Invalid(message)) if message.contains("itself")
        ));

        // A role key that resolves to the same model as its fallback.
        let mut config = GatewayConfig::default();
        config
            .roles
            .insert("worker".to_owned(), "alpha/model".to_owned());
        config
            .fallbacks
            .insert("worker".to_owned(), vec!["alpha/model".to_owned()]);
        assert!(matches!(
            config.validate(),
            Err(ConfigError::Invalid(message)) if message.contains("itself")
        ));

        // A model key whose fallback is a role resolving to that model.
        let mut config = GatewayConfig::default();
        config
            .roles
            .insert("worker".to_owned(), "alpha/model".to_owned());
        config
            .fallbacks
            .insert("alpha/model".to_owned(), vec!["worker".to_owned()]);
        assert!(matches!(
            config.validate(),
            Err(ConfigError::Invalid(message)) if message.contains("itself")
        ));
    }

    #[test]
    fn unknown_fallback_providers_are_not_rejected_at_load() {
        let config = GatewayConfig::from_toml_str(
            r#"
[fallbacks]
worker = ["ghost/model"]
"#,
        )
        .expect("partial presets may be registered later");
        assert_eq!(config.fallbacks["worker"], vec!["ghost/model".to_owned()]);
    }
}
