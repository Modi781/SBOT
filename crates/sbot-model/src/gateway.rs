//! Model gateway: resolution, capability validation, routing and cost helpers.

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::path::Path;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::task::{Context, Poll};
use std::time::Duration;

use futures_util::StreamExt;
use futures_util::stream::BoxStream;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::anthropic::AnthropicProvider;
use crate::config::{
    Capabilities, CircuitBreakerConfig, ConfigError, DEFAULT_PER_PROVIDER_CONCURRENCY,
    GatewayConfig, ModelSpec, Protocol, RetryConfig,
};
use crate::error::ModelError;
use crate::gemini::GeminiProvider;
use crate::openai::OpenAiCompatProvider;
use crate::responses::OpenAiResponsesProvider;
use crate::types::{Completion, CompletionEvent, CompletionRequest, EmbeddingRequest, Role, Usage};
use crate::{ModelProvider, RemoteModel};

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
///
/// The routing state is replaceable at runtime: a prepared configuration can
/// be installed atomically while in-flight calls keep the provider handles
/// they already resolved. Reads only take a short read lock; no configuration
/// parsing happens on the request path.
pub struct Gateway {
    state: RwLock<GatewayState>,
    semaphores: Mutex<SemaphoreRegistry>,
    breakers: Mutex<BTreeMap<String, BreakerState>>,
}

/// Prepared routing state that has passed validation and adapter construction.
///
/// Building this value cannot mutate a live gateway. Callers persist the
/// matching configuration first, then [`Gateway::install`] swaps it in.
pub struct PreparedGateway {
    state: GatewayState,
}

struct GatewayState {
    providers: BTreeMap<String, Arc<dyn ModelProvider>>,
    catalog: BTreeMap<(String, String), ModelSpec>,
    default_model: Option<String>,
    roles: BTreeMap<Role, String>,
    retry: RetryConfig,
    fallbacks: BTreeMap<String, Vec<String>>,
    per_provider_concurrency: usize,
    circuit_breaker: CircuitBreakerConfig,
}

impl Default for GatewayState {
    fn default() -> Self {
        Self {
            providers: BTreeMap::new(),
            catalog: BTreeMap::new(),
            default_model: None,
            roles: BTreeMap::new(),
            retry: RetryConfig::default(),
            fallbacks: BTreeMap::new(),
            per_provider_concurrency: DEFAULT_PER_PROVIDER_CONCURRENCY,
            circuit_breaker: CircuitBreakerConfig::default(),
        }
    }
}

#[derive(Debug, Default)]
struct SemaphoreRegistry {
    limit: usize,
    semaphores: BTreeMap<String, Arc<Semaphore>>,
}

#[derive(Debug, Default)]
struct BreakerState {
    consecutive_failures: u32,
    open_until: Option<tokio::time::Instant>,
    /// A half-open probe is in flight; all other requests skip the provider.
    probing: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BreakerDecision {
    Allowed,
    /// Cooldown elapsed; this request owns the single half-open probe.
    Probe,
    Denied,
}

/// Clears a half-open probe flag if the attempt is cancelled before it records
/// success or failure. Without this, a dropped request would leave the
/// provider skipped forever.
struct ProbeGuard<'a> {
    gateway: &'a Gateway,
    provider_id: &'a str,
    active: bool,
}

impl<'a> ProbeGuard<'a> {
    fn new(gateway: &'a Gateway, provider_id: &'a str) -> Self {
        Self {
            gateway,
            provider_id,
            active: true,
        }
    }

    fn disarm(&mut self) {
        self.active = false;
    }
}

impl Drop for ProbeGuard<'_> {
    fn drop(&mut self) {
        if self.active {
            let mut breakers = lock(&self.gateway.breakers);
            if let Some(state) = breakers.get_mut(self.provider_id) {
                state.probing = false;
            }
        }
    }
}

/// Holds a concurrency permit for as long as the returned stream lives.
struct PermitStream {
    inner: BoxStream<'static, Result<CompletionEvent, ModelError>>,
    _permit: OwnedSemaphorePermit,
}

impl futures_util::Stream for PermitStream {
    type Item = Result<CompletionEvent, ModelError>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.get_mut().inner.as_mut().poll_next(cx)
    }
}

impl Gateway {
    pub fn empty() -> Self {
        Self {
            state: RwLock::new(GatewayState::default()),
            semaphores: Mutex::new(SemaphoreRegistry::default()),
            breakers: Mutex::new(BTreeMap::new()),
        }
    }

    fn read_state(&self) -> RwLockReadGuard<'_, GatewayState> {
        self.state
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn write_state(&self) -> RwLockWriteGuard<'_, GatewayState> {
        self.state
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Validate `config` and build every provider adapter without touching a
    /// live gateway. Disabled providers and models are left out of the runtime
    /// routing state but stay in the persisted configuration.
    pub fn prepare(config: GatewayConfig) -> Result<PreparedGateway, ConfigError> {
        config.validate()?;
        let mut state = GatewayState {
            default_model: config.default_model.clone(),
            retry: config.retry,
            fallbacks: config.fallbacks.clone(),
            per_provider_concurrency: config.per_provider_concurrency,
            circuit_breaker: config.circuit_breaker,
            ..GatewayState::default()
        };

        for provider_config in config.providers.iter().filter(|provider| provider.enabled) {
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
            state.providers.insert(provider_config.id.clone(), provider);
            for spec in provider_config.models.iter().filter(|spec| spec.enabled) {
                state
                    .catalog
                    .insert((provider_config.id.clone(), spec.id.clone()), spec.clone());
            }
        }

        state.roles = config.role_map()?;
        Ok(PreparedGateway { state })
    }

    /// Build providers from configuration.
    pub fn new(config: GatewayConfig) -> Result<Self, ConfigError> {
        let gateway = Self::empty();
        gateway.install(Self::prepare(config)?);
        Ok(gateway)
    }

    /// Atomically replace the routing state. In-flight calls keep the provider
    /// handles they already hold; new calls use the installed state.
    pub fn install(&self, prepared: PreparedGateway) {
        let provider_ids = prepared
            .state
            .providers
            .keys()
            .cloned()
            .collect::<HashSet<_>>();
        *self.write_state() = prepared.state;

        let mut breakers = lock(&self.breakers);
        breakers.retain(|id, _| provider_ids.contains(id));
        drop(breakers);

        let mut semaphores = lock(&self.semaphores);
        semaphores
            .semaphores
            .retain(|id, _| provider_ids.contains(id));
    }

    /// Validate and install a new configuration in one step.
    pub fn reload(&self, config: GatewayConfig) -> Result<(), ConfigError> {
        self.install(Self::prepare(config)?);
        Ok(())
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
        self.write_state()
            .providers
            .insert(provider.id().to_owned(), provider);
        self
    }

    pub fn register_model(&mut self, provider_id: impl Into<String>, spec: ModelSpec) -> &mut Self {
        self.write_state()
            .catalog
            .insert((provider_id.into(), spec.id.clone()), spec);
        self
    }

    pub fn set_default_model(&mut self, model: impl Into<String>) -> &mut Self {
        self.write_state().default_model = Some(model.into());
        self
    }

    pub fn set_role_model(&mut self, role: Role, model: impl Into<String>) -> &mut Self {
        self.write_state().roles.insert(role, model.into());
        self
    }

    pub fn retry_config(&self) -> RetryConfig {
        self.read_state().retry
    }

    pub fn set_retry_config(&mut self, retry: RetryConfig) -> &mut Self {
        self.write_state().retry = retry;
        self
    }

    pub fn circuit_breaker_config(&self) -> CircuitBreakerConfig {
        self.read_state().circuit_breaker
    }

    pub fn set_circuit_breaker_config(&mut self, config: CircuitBreakerConfig) -> &mut Self {
        self.write_state().circuit_breaker = config;
        self
    }

    pub fn per_provider_concurrency(&self) -> usize {
        self.read_state().per_provider_concurrency
    }

    /// Set the maximum concurrent stream opens per provider. `0` disables the
    /// limit. In-flight streams keep the permit they already acquired.
    pub fn set_per_provider_concurrency(&mut self, limit: usize) -> &mut Self {
        self.write_state().per_provider_concurrency = limit;
        self
    }

    pub fn fallbacks(&self) -> BTreeMap<String, Vec<String>> {
        self.read_state().fallbacks.clone()
    }

    pub fn set_fallbacks(&mut self, fallbacks: BTreeMap<String, Vec<String>>) -> &mut Self {
        self.write_state().fallbacks = fallbacks;
        self
    }

    pub fn default_model(&self) -> Option<String> {
        self.read_state().default_model.clone()
    }

    pub fn role_model(&self, role: Role) -> Option<String> {
        self.read_state().roles.get(&role).cloned()
    }

    pub fn provider_ids(&self) -> Vec<String> {
        self.read_state().providers.keys().cloned().collect()
    }

    pub fn model_spec(&self, provider_id: &str, model_id: &str) -> Option<ModelSpec> {
        self.read_state()
            .catalog
            .get(&(provider_id.to_owned(), model_id.to_owned()))
            .cloned()
    }

    /// List models advertised by one configured provider.
    pub async fn list_models(&self, provider_id: &str) -> Result<Vec<RemoteModel>, ModelError> {
        let provider = self.provider(provider_id)?;
        provider.list_models().await
    }

    /// Resolve a role name, an empty string (default model) or a model
    /// reference. `provider/model` splits on the first slash only.
    pub fn resolve(&self, role_or_model: &str) -> Result<ResolvedModel, ModelError> {
        self.read_state().resolve(role_or_model)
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
        if let Some(effort) = request.reasoning_effort {
            if !capabilities.reasoning {
                return Err(ModelError::unsupported(format!(
                    "model '{reference}' does not support reasoning"
                )));
            }
            let levels = resolved.spec.reasoning_levels();
            if levels.is_empty() {
                return Err(ModelError::unsupported(format!(
                    "model '{reference}' does not expose named reasoning levels"
                )));
            }
            if !levels.contains(&effort) {
                let supported = levels
                    .iter()
                    .map(|level| level.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                return Err(ModelError::unsupported(format!(
                    "model '{reference}' does not support reasoning effort '{}'; supported: {supported}",
                    effort.as_str()
                )));
            }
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
        self.read_state()
            .providers
            .get(provider_id)
            .cloned()
            .ok_or_else(|| {
                ModelError::invalid_request(format!("unknown model provider '{provider_id}'"))
            })
    }

    /// Resolve the primary target and its configured fallbacks.
    ///
    /// The primary model is always first. Fallback entries are resolved with
    /// the same rules as normal model targets (role name or `provider/model`)
    /// and deduplicated by resolved provider/model. Entries that cannot be
    /// resolved are skipped here and again when a fallback is actually needed.
    pub fn candidate_chain(&self, role_or_model: &str) -> Result<Vec<ResolvedModel>, ModelError> {
        let primary = self.resolve(role_or_model)?;
        let mut chain = vec![primary.clone()];
        let mut seen = HashSet::from([(primary.provider_id.clone(), primary.model_id.clone())]);
        for reference in self.fallback_references(role_or_model, &primary) {
            match self.resolve(&reference) {
                Ok(candidate) => {
                    let key = (candidate.provider_id.clone(), candidate.model_id.clone());
                    if seen.insert(key) {
                        chain.push(candidate);
                    }
                }
                Err(error) => {
                    tracing::debug!(
                        fallback = reference.as_str(),
                        error = %error,
                        "skipping unresolvable model fallback"
                    );
                }
            }
        }
        Ok(chain)
    }

    /// Ordered fallback references configured for the literal target, plus
    /// references configured under the primary's canonical `provider/model`.
    fn fallback_references(&self, target: &str, primary: &ResolvedModel) -> Vec<String> {
        let target = target.trim();
        let fallbacks = self.fallbacks();
        let mut references = Vec::new();
        if let Some(chain) = fallbacks.get(target) {
            references.extend(chain.iter().cloned());
        }
        let primary_reference = primary.reference();
        if primary_reference != target
            && let Some(chain) = fallbacks.get(&primary_reference)
        {
            references.extend(chain.iter().cloned());
        }
        references
    }

    /// Stream a completion.
    ///
    /// The primary target is attempted first and retried up to
    /// `retry.max_attempts` on retryable errors (429/5xx/network) before the
    /// first token. Configured fallbacks are tried in order when the primary
    /// fails for availability reasons or is skipped by its circuit breaker.
    /// Authentication, invalid-request, content and unsupported errors from
    /// the primary stop immediately without retry or fallback.
    pub async fn stream(
        &self,
        role_or_model: &str,
        request: CompletionRequest,
    ) -> Result<BoxStream<'static, Result<CompletionEvent, ModelError>>, ModelError> {
        let primary = self.resolve(role_or_model)?;

        let primary_error: Option<ModelError>;
        let mut primary_availability_failure = false;
        match self.validate_request(&primary, &request) {
            Err(error) => {
                // A missing capability may still be available on a fallback;
                // an over-long context is a user error and must not be masked.
                if !matches!(error, ModelError::Unsupported { .. }) {
                    return Err(error);
                }
                primary_error = Some(error);
            }
            Ok(()) => match self.try_candidate(&primary, &request).await {
                Ok(stream) => return Ok(stream),
                Err(error) => {
                    if !error.is_retryable() {
                        return Err(error);
                    }
                    primary_availability_failure = true;
                    primary_error = Some(error);
                }
            },
        }

        let mut last_fallback_error = None;
        let mut seen = HashSet::from([(primary.provider_id.clone(), primary.model_id.clone())]);
        for reference in self.fallback_references(role_or_model, &primary) {
            let resolved = match self.resolve(&reference) {
                Ok(resolved) => resolved,
                Err(error) => {
                    tracing::debug!(
                        fallback = reference.as_str(),
                        error = %error,
                        "skipping unresolvable model fallback"
                    );
                    last_fallback_error = Some(error);
                    continue;
                }
            };
            let key = (resolved.provider_id.clone(), resolved.model_id.clone());
            if !seen.insert(key) {
                continue;
            }
            if let Err(error) = self.validate_request(&resolved, &request) {
                tracing::debug!(
                    fallback = reference.as_str(),
                    error = %error,
                    "skipping capability-incompatible model fallback"
                );
                last_fallback_error = Some(error);
                continue;
            }
            match self.try_candidate(&resolved, &request).await {
                Ok(stream) => return Ok(stream),
                Err(error) => {
                    tracing::debug!(
                        fallback = reference.as_str(),
                        error = %error,
                        "model fallback failed"
                    );
                    last_fallback_error = Some(error);
                }
            }
        }

        match primary_error {
            Some(primary_error) => {
                // Availability failures prefer a non-retryable fallback error
                // because it is more actionable (bad fallback key/config).
                if primary_availability_failure
                    && let Some(error) = last_fallback_error.filter(|error| !error.is_retryable())
                {
                    return Err(error);
                }
                Err(primary_error)
            }
            None => Err(last_fallback_error
                .unwrap_or_else(|| ModelError::invalid_request("no eligible model candidate"))),
        }
    }

    /// Attempt one candidate with retries, circuit breaker and concurrency cap.
    async fn try_candidate(
        &self,
        resolved: &ResolvedModel,
        request: &CompletionRequest,
    ) -> Result<BoxStream<'static, Result<CompletionEvent, ModelError>>, ModelError> {
        let provider = self.provider(&resolved.provider_id)?;
        let mut request = request.clone();
        request.model = Some(resolved.model_id.clone());
        let reference = resolved.reference();
        let max_attempts = self.retry_config().max_attempts.max(1);
        let mut last_error = None;

        for attempt in 1..=max_attempts {
            let mut probe = match self.breaker_check(&resolved.provider_id) {
                BreakerDecision::Denied => {
                    return Err(
                        last_error.unwrap_or_else(|| circuit_open_error(&resolved.provider_id))
                    );
                }
                BreakerDecision::Allowed => None,
                BreakerDecision::Probe => Some(ProbeGuard::new(self, &resolved.provider_id)),
            };
            let permit = self.acquire_permit(&resolved.provider_id).await?;
            match provider.stream(request.clone()).await {
                Ok(stream) => {
                    if let Some(probe) = probe.as_mut() {
                        probe.disarm();
                    }
                    self.breaker_record_success(&resolved.provider_id);
                    return Ok(with_permit(stream, permit));
                }
                Err(error) => {
                    drop(permit);
                    if let Some(probe) = probe.as_mut() {
                        probe.disarm();
                    }
                    if !error.is_retryable() {
                        self.breaker_record_neutral(&resolved.provider_id);
                        return Err(error);
                    }
                    let delay = self.retry_delay(attempt, &error, &reference);
                    self.breaker_record_failure(&resolved.provider_id);
                    last_error = Some(error);
                    if attempt == max_attempts || self.breaker_is_open(&resolved.provider_id) {
                        break;
                    }
                    tokio::time::sleep(delay).await;
                }
            }
        }

        Err(last_error.unwrap_or_else(|| circuit_open_error(&resolved.provider_id)))
    }

    /// Delay before retrying `attempt` (1-based) after `error`.
    ///
    /// Exponential backoff is `base_backoff_ms * 2^(attempt-1)` plus a
    /// deterministic jitter derived from the candidate reference, capped by
    /// `max_backoff_ms`. A provider `retry_after` replaces the computed delay
    /// and is capped by the same bound.
    fn retry_delay(&self, attempt: u32, error: &ModelError, reference: &str) -> Duration {
        let retry = self.retry_config();
        let delay_ms = match error.retry_after_ms() {
            Some(retry_after) => retry_after,
            None => {
                let exponent = attempt.saturating_sub(1).min(32);
                let backoff = retry.base_backoff_ms.saturating_mul(1u64 << exponent);
                backoff.saturating_add(deterministic_jitter(retry.jitter_ms, attempt, reference))
            }
        };
        Duration::from_millis(delay_ms.min(retry.max_backoff_ms))
    }

    fn semaphore_for(&self, provider_id: &str) -> Option<Arc<Semaphore>> {
        let limit = self.per_provider_concurrency();
        if limit == 0 {
            return None;
        }
        let mut registry = lock(&self.semaphores);
        if registry.limit != limit {
            // Configuration changed; streams already holding old permits keep
            // them, new opens use the new limit.
            registry.semaphores.clear();
            registry.limit = limit;
        }
        let semaphore = registry
            .semaphores
            .entry(provider_id.to_owned())
            .or_insert_with(|| Arc::new(Semaphore::new(limit)));
        Some(Arc::clone(semaphore))
    }

    async fn acquire_permit(
        &self,
        provider_id: &str,
    ) -> Result<Option<OwnedSemaphorePermit>, ModelError> {
        let Some(semaphore) = self.semaphore_for(provider_id) else {
            return Ok(None);
        };
        semaphore.acquire_owned().await.map(Some).map_err(|error| {
            ModelError::network(format!(
                "provider '{provider_id}' concurrency gate is closed: {error}"
            ))
        })
    }

    fn breaker_check(&self, provider_id: &str) -> BreakerDecision {
        let config = self.circuit_breaker_config();
        if config.failure_threshold == 0 {
            return BreakerDecision::Allowed;
        }
        let mut breakers = lock(&self.breakers);
        let state = breakers.entry(provider_id.to_owned()).or_default();
        let now = tokio::time::Instant::now();
        match state.open_until {
            None => BreakerDecision::Allowed,
            Some(until) if now < until => BreakerDecision::Denied,
            Some(_) if state.probing => BreakerDecision::Denied,
            Some(_) => {
                // Cooldown elapsed: allow exactly one half-open probe.
                state.probing = true;
                BreakerDecision::Probe
            }
        }
    }

    fn breaker_is_open(&self, provider_id: &str) -> bool {
        if self.circuit_breaker_config().failure_threshold == 0 {
            return false;
        }
        let breakers = lock(&self.breakers);
        let Some(state) = breakers.get(provider_id) else {
            return false;
        };
        match state.open_until {
            Some(until) => tokio::time::Instant::now() < until || state.probing,
            None => false,
        }
    }

    fn breaker_record_success(&self, provider_id: &str) {
        let mut breakers = lock(&self.breakers);
        if let Some(state) = breakers.get_mut(provider_id) {
            *state = BreakerState::default();
        }
    }

    fn breaker_record_failure(&self, provider_id: &str) {
        let config = self.circuit_breaker_config();
        if config.failure_threshold == 0 {
            return;
        }
        let mut breakers = lock(&self.breakers);
        let state = breakers.entry(provider_id.to_owned()).or_default();
        state.consecutive_failures = state.consecutive_failures.saturating_add(1);
        let should_open = state.probing || state.consecutive_failures >= config.failure_threshold;
        state.probing = false;
        if should_open {
            state.open_until =
                Some(tokio::time::Instant::now() + Duration::from_secs(config.cooldown_secs));
        }
    }

    /// A non-retryable response means the provider is reachable. If a
    /// half-open probe saw it, close the breaker; otherwise leave the failure
    /// counter alone because auth/param errors never trip or reset it.
    fn breaker_record_neutral(&self, provider_id: &str) {
        let mut breakers = lock(&self.breakers);
        if let Some(state) = breakers.get_mut(provider_id) {
            state.probing = false;
            if state.open_until.is_some() {
                state.consecutive_failures = 0;
                state.open_until = None;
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

    fn spec_for_cost(&self, model: &str) -> Option<ModelSpec> {
        let model = model.trim();
        let state = self.read_state();
        if let Some(role) = Role::parse(model) {
            let mapped = state.roles.get(&role)?;
            return state.spec_for_reference(mapped);
        }
        state.spec_for_reference(model)
    }
}

impl GatewayState {
    fn resolve(&self, role_or_model: &str) -> Result<ResolvedModel, ModelError> {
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

    fn spec_for_reference(&self, reference: &str) -> Option<ModelSpec> {
        if let Some((provider_id, model_id)) = reference.split_once('/') {
            return self
                .catalog
                .get(&(provider_id.to_owned(), model_id.to_owned()))
                .cloned();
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
        Some(first.clone())
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Deterministic, rand-free jitter in `0..=max_ms`.
fn deterministic_jitter(max_ms: u64, attempt: u32, reference: &str) -> u64 {
    if max_ms == 0 {
        return 0;
    }
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in reference.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash ^= u64::from(attempt).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    hash ^= hash >> 12;
    hash ^= hash << 25;
    hash ^= hash >> 27;
    hash.wrapping_mul(0x2545_F491_4F6C_DD1D) % max_ms.saturating_add(1)
}

fn circuit_open_error(provider_id: &str) -> ModelError {
    ModelError::Server {
        status: 503,
        message: format!("circuit breaker open for provider '{provider_id}'"),
    }
}

fn with_permit(
    stream: BoxStream<'static, Result<CompletionEvent, ModelError>>,
    permit: Option<OwnedSemaphorePermit>,
) -> BoxStream<'static, Result<CompletionEvent, ModelError>> {
    match permit {
        Some(permit) => Box::pin(PermitStream {
            inner: stream,
            _permit: permit,
        }),
        None => stream,
    }
}

impl fmt::Debug for Gateway {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = self.read_state();
        f.debug_struct("Gateway")
            .field("providers", &state.providers.keys().collect::<Vec<_>>())
            .field("default_model", &state.default_model)
            .field("roles", &state.roles)
            .field("models", &state.catalog.len())
            .field("retry", &state.retry)
            .field("fallbacks", &state.fallbacks)
            .field("per_provider_concurrency", &state.per_provider_concurrency)
            .field("circuit_breaker", &state.circuit_breaker)
            .finish()
    }
}

fn conservative_spec(model_id: &str) -> ModelSpec {
    ModelSpec {
        id: model_id.to_owned(),
        display_name: model_id.to_owned(),
        context_window: 0,
        max_output_tokens: 0,
        enabled: true,
        capabilities: Capabilities::default(),
        pricing: None,
        reasoning: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{GatewayConfig, Pricing, Protocol, ProviderConfig, RetryConfig};
    use crate::mock::MockProvider;
    use crate::types::{ChatMessage, ToolCall, ToolDefinition};
    use futures_util::Stream;
    use serde_json::json;
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicUsize, Ordering};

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
            enabled: true,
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
            reasoning: None,
        }
    }

    #[test]
    fn reasoning_effort_must_match_the_model_levels() {
        use crate::config::{ReasoningSource, ReasoningSpec};
        use sbot_domain::ReasoningEffort;

        let mut gateway = Gateway::empty();
        gateway.register_provider(Arc::new(MockProvider::echo().with_id("alpha")));
        let mut model = spec("chat", 100_000, true, false, false, None);
        model.capabilities.reasoning = true;
        model.reasoning = Some(ReasoningSpec {
            levels: vec![ReasoningEffort::High, ReasoningEffort::Max],
            default_level: None,
            supports_toggle: false,
            source: ReasoningSource::Catalog,
        });
        gateway.register_model("alpha", model);
        let resolved = gateway.resolve("alpha/chat").expect("model");

        let supported =
            CompletionRequest::new(vec![]).with_reasoning_effort(ReasoningEffort::High);
        assert!(gateway.validate_request(&resolved, &supported).is_ok());

        let unsupported =
            CompletionRequest::new(vec![]).with_reasoning_effort(ReasoningEffort::Medium);
        let error = gateway
            .validate_request(&resolved, &unsupported)
            .expect_err("unsupported level");
        assert!(matches!(error, ModelError::Unsupported { .. }));
        assert!(error.to_string().contains("supported: high, max"));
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

    #[derive(Debug)]
    enum Step {
        Events(Vec<CompletionEvent>),
        Fail(ModelError),
    }

    struct ScriptedProvider {
        id: String,
        steps: Mutex<VecDeque<Step>>,
        calls: AtomicUsize,
    }

    impl ScriptedProvider {
        fn new(id: &str, steps: Vec<Step>) -> Self {
            Self {
                id: id.to_owned(),
                steps: Mutex::new(steps.into()),
                calls: AtomicUsize::new(0),
            }
        }

        fn calls(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }
    }

    #[async_trait::async_trait]
    impl ModelProvider for ScriptedProvider {
        fn id(&self) -> &str {
            &self.id
        }

        async fn stream(
            &self,
            _request: CompletionRequest,
        ) -> Result<BoxStream<'static, Result<CompletionEvent, ModelError>>, ModelError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let step = lock(&self.steps)
                .pop_front()
                .unwrap_or(Step::Events(vec![CompletionEvent::Done]));
            match step {
                Step::Events(events) => {
                    Ok(futures_util::stream::iter(events.into_iter().map(Ok)).boxed())
                }
                Step::Fail(error) => Err(error),
            }
        }

        async fn embed(&self, _request: EmbeddingRequest) -> Result<Vec<Vec<f32>>, ModelError> {
            Ok(Vec::new())
        }
    }

    struct OpenGuard(Arc<AtomicUsize>);

    impl Drop for OpenGuard {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }

    struct CountedStream {
        event: Option<CompletionEvent>,
        _guard: OpenGuard,
    }

    impl Stream for CountedStream {
        type Item = Result<CompletionEvent, ModelError>;

        fn poll_next(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
            Poll::Ready(self.get_mut().event.take().map(Ok))
        }
    }

    struct ConcurrencyProvider {
        id: String,
        current: Arc<AtomicUsize>,
        max: Arc<AtomicUsize>,
        opens: Arc<AtomicUsize>,
    }

    impl ConcurrencyProvider {
        fn new(id: &str) -> Self {
            Self {
                id: id.to_owned(),
                current: Arc::new(AtomicUsize::new(0)),
                max: Arc::new(AtomicUsize::new(0)),
                opens: Arc::new(AtomicUsize::new(0)),
            }
        }
    }

    #[async_trait::async_trait]
    impl ModelProvider for ConcurrencyProvider {
        fn id(&self) -> &str {
            &self.id
        }

        async fn stream(
            &self,
            _request: CompletionRequest,
        ) -> Result<BoxStream<'static, Result<CompletionEvent, ModelError>>, ModelError> {
            let current = self.current.fetch_add(1, Ordering::SeqCst) + 1;
            self.max.fetch_max(current, Ordering::SeqCst);
            self.opens.fetch_add(1, Ordering::SeqCst);
            Ok(Box::pin(CountedStream {
                event: Some(CompletionEvent::Done),
                _guard: OpenGuard(Arc::clone(&self.current)),
            }))
        }

        async fn embed(&self, _request: EmbeddingRequest) -> Result<Vec<Vec<f32>>, ModelError> {
            Ok(Vec::new())
        }
    }

    fn server_error() -> ModelError {
        ModelError::Server {
            status: 503,
            message: "unavailable".into(),
        }
    }

    fn chat_request() -> CompletionRequest {
        CompletionRequest::new(vec![ChatMessage::user("hello")])
    }

    fn tool_request() -> CompletionRequest {
        CompletionRequest::new(vec![ChatMessage::user("hello")]).with_tools(vec![ToolDefinition {
            name: "tool".into(),
            description: "d".into(),
            parameters: json!({ "type": "object" }),
        }])
    }

    fn mock_spec(id: &str, tool_calls: bool) -> ModelSpec {
        spec(id, 100_000, tool_calls, true, false, None)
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
    fn reload_atomically_swaps_routing_state() {
        fn provider(id: &str, model: &str) -> ProviderConfig {
            let mut config =
                ProviderConfig::new(id, Protocol::OpenAiChat, "https://test.invalid/v1");
            config
                .models
                .push(spec(model, 1_000, true, true, false, None));
            config
        }

        let gateway = Gateway::empty();
        gateway
            .reload(GatewayConfig {
                providers: vec![provider("alpha", "a")],
                ..GatewayConfig::default()
            })
            .expect("first install");
        assert_eq!(gateway.provider_ids(), vec!["alpha"]);
        assert!(gateway.resolve("alpha/a").expect("alpha").known);

        gateway
            .reload(GatewayConfig {
                providers: vec![provider("beta", "b")],
                ..GatewayConfig::default()
            })
            .expect("second install");
        assert_eq!(gateway.provider_ids(), vec!["beta"]);
        assert!(gateway.resolve("alpha/a").is_err());

        let invalid = GatewayConfig {
            providers: vec![ProviderConfig::new("bad", Protocol::OpenAiChat, "")],
            ..GatewayConfig::default()
        };
        assert!(gateway.reload(invalid).is_err());
        assert_eq!(
            gateway.provider_ids(),
            vec!["beta"],
            "failed prepare must keep the previous routing state"
        );
    }

    #[test]
    fn disabled_providers_and_models_never_reach_the_gateway() {
        let mut provider =
            ProviderConfig::new("alpha", Protocol::OpenAiChat, "https://test.invalid/v1");
        provider
            .models
            .push(spec("a", 1_000, true, true, false, None));
        provider.enabled = false;
        let gateway = Gateway::empty();
        gateway
            .reload(GatewayConfig {
                providers: vec![provider],
                ..GatewayConfig::default()
            })
            .expect("disabled provider");
        assert!(gateway.provider_ids().is_empty());

        let mut provider =
            ProviderConfig::new("alpha", Protocol::OpenAiChat, "https://test.invalid/v1");
        let mut model = spec("a", 1_000, true, true, false, None);
        model.enabled = false;
        provider.models.push(model);
        gateway
            .reload(GatewayConfig {
                providers: vec![provider],
                ..GatewayConfig::default()
            })
            .expect("disabled model");
        assert_eq!(gateway.provider_ids(), vec!["alpha"]);
        assert!(!gateway.resolve("alpha/a").expect("provider exists").known);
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

    #[tokio::test(start_paused = true)]
    async fn retryable_errors_are_retried_with_backoff_then_succeed() {
        let provider = Arc::new(ScriptedProvider::new(
            "alpha",
            vec![
                Step::Fail(server_error()),
                Step::Fail(ModelError::RateLimited {
                    message: "slow down".into(),
                    retry_after_ms: Some(25),
                }),
                Step::Events(vec![
                    CompletionEvent::TextDelta("ok".into()),
                    CompletionEvent::Done,
                ]),
            ],
        ));
        let mut gateway = Gateway::empty();
        gateway.register_provider(provider.clone());
        gateway.register_model("alpha", mock_spec("chat", true));
        gateway.set_retry_config(RetryConfig {
            max_attempts: 3,
            base_backoff_ms: 10,
            max_backoff_ms: 100,
            jitter_ms: 0,
        });

        let started = tokio::time::Instant::now();
        let completion = gateway
            .complete("alpha/chat", chat_request())
            .await
            .expect("eventually succeeds");
        assert_eq!(completion.text, "ok");
        assert_eq!(provider.calls(), 3);
        // First backoff (10ms) plus the provider's retry_after (25ms).
        assert!(started.elapsed() >= Duration::from_millis(35));
    }

    #[test]
    fn retry_delay_is_exponential_capped_and_deterministic() {
        let mut gateway = Gateway::empty();
        gateway.set_retry_config(RetryConfig {
            max_attempts: 5,
            base_backoff_ms: 10,
            max_backoff_ms: 25,
            jitter_ms: 0,
        });
        let error = server_error();
        assert_eq!(
            gateway.retry_delay(1, &error, "alpha/chat"),
            Duration::from_millis(10)
        );
        assert_eq!(
            gateway.retry_delay(2, &error, "alpha/chat"),
            Duration::from_millis(20)
        );
        assert_eq!(
            gateway.retry_delay(3, &error, "alpha/chat"),
            Duration::from_millis(25),
            "backoff is capped by max_backoff_ms"
        );

        let rate_limited = ModelError::RateLimited {
            message: "slow down".into(),
            retry_after_ms: Some(5_000),
        };
        assert_eq!(
            gateway.retry_delay(1, &rate_limited, "alpha/chat"),
            Duration::from_millis(25),
            "retry_after is capped by max_backoff_ms"
        );

        gateway.set_retry_config(RetryConfig {
            max_attempts: 5,
            base_backoff_ms: 10,
            max_backoff_ms: 1_000,
            jitter_ms: 100,
        });
        let first = gateway.retry_delay(2, &error, "alpha/chat");
        let again = gateway.retry_delay(2, &error, "alpha/chat");
        assert_eq!(first, again, "jitter must be deterministic");
        assert!((Duration::from_millis(20)..=Duration::from_millis(120)).contains(&first));
    }

    #[tokio::test(start_paused = true)]
    async fn non_retryable_errors_are_not_retried_or_replaced() {
        let primary = Arc::new(ScriptedProvider::new(
            "alpha",
            vec![Step::Fail(ModelError::Auth {
                message: "bad key".into(),
            })],
        ));
        let fallback = Arc::new(ScriptedProvider::new(
            "beta",
            vec![Step::Events(vec![
                CompletionEvent::TextDelta("should not run".into()),
                CompletionEvent::Done,
            ])],
        ));
        let mut gateway = Gateway::empty();
        gateway.register_provider(primary.clone());
        gateway.register_provider(fallback.clone());
        gateway.register_model("alpha", mock_spec("primary", true));
        gateway.register_model("beta", mock_spec("backup", true));
        gateway.set_retry_config(RetryConfig {
            max_attempts: 5,
            base_backoff_ms: 10,
            max_backoff_ms: 20,
            jitter_ms: 0,
        });
        gateway.set_fallbacks(BTreeMap::from([(
            "alpha/primary".to_owned(),
            vec!["beta/backup".to_owned()],
        )]));

        let error = gateway
            .stream("alpha/primary", chat_request())
            .await
            .err()
            .expect("auth fails");
        assert!(matches!(error, ModelError::Auth { .. }));
        assert_eq!(primary.calls(), 1, "auth errors are not retried");
        assert_eq!(fallback.calls(), 0, "auth errors do not fall back");
    }

    #[tokio::test(start_paused = true)]
    async fn fallback_is_used_after_primary_exhausts_retries() {
        let primary = Arc::new(ScriptedProvider::new(
            "alpha",
            vec![Step::Fail(server_error()), Step::Fail(server_error())],
        ));
        let fallback = Arc::new(ScriptedProvider::new(
            "beta",
            vec![Step::Events(vec![
                CompletionEvent::TextDelta("fallback".into()),
                CompletionEvent::Done,
            ])],
        ));
        let mut gateway = Gateway::empty();
        gateway.register_provider(primary.clone());
        gateway.register_provider(fallback.clone());
        gateway.register_model("alpha", mock_spec("primary", true));
        gateway.register_model("beta", mock_spec("backup", true));
        gateway.set_retry_config(RetryConfig {
            max_attempts: 2,
            base_backoff_ms: 5,
            max_backoff_ms: 10,
            jitter_ms: 0,
        });
        gateway.set_fallbacks(BTreeMap::from([(
            "alpha/primary".to_owned(),
            vec!["beta/backup".to_owned()],
        )]));

        let completion = gateway
            .complete("alpha/primary", chat_request())
            .await
            .expect("fallback succeeds");
        assert_eq!(completion.text, "fallback");
        assert_eq!(primary.calls(), 2);
        assert_eq!(fallback.calls(), 1);
    }

    #[tokio::test]
    async fn capability_mismatch_on_primary_falls_back_to_capable_model() {
        let primary = Arc::new(ScriptedProvider::new(
            "alpha",
            vec![Step::Events(vec![CompletionEvent::Done])],
        ));
        let fallback = Arc::new(ScriptedProvider::new(
            "beta",
            vec![Step::Events(vec![
                CompletionEvent::TextDelta("capable".into()),
                CompletionEvent::Done,
            ])],
        ));
        let mut gateway = Gateway::empty();
        gateway.register_provider(primary.clone());
        gateway.register_provider(fallback.clone());
        gateway.register_model("alpha", mock_spec("no-tools", false));
        gateway.register_model("beta", mock_spec("tools", true));
        gateway.set_fallbacks(BTreeMap::from([(
            "alpha/no-tools".to_owned(),
            vec!["beta/tools".to_owned()],
        )]));

        let completion = gateway
            .complete("alpha/no-tools", tool_request())
            .await
            .expect("capable fallback");
        assert_eq!(completion.text, "capable");
        assert_eq!(primary.calls(), 0);
        assert_eq!(fallback.calls(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn capability_incompatible_fallback_is_skipped() {
        let primary = Arc::new(ScriptedProvider::new(
            "alpha",
            vec![Step::Fail(server_error())],
        ));
        let fallback = Arc::new(ScriptedProvider::new(
            "beta",
            vec![Step::Events(vec![
                CompletionEvent::TextDelta("should not run".into()),
                CompletionEvent::Done,
            ])],
        ));
        let mut gateway = Gateway::empty();
        gateway.register_provider(primary.clone());
        gateway.register_provider(fallback.clone());
        gateway.register_model("alpha", mock_spec("primary", true));
        gateway.register_model("beta", mock_spec("no-tools", false));
        gateway.set_retry_config(RetryConfig {
            max_attempts: 1,
            base_backoff_ms: 1,
            max_backoff_ms: 1,
            jitter_ms: 0,
        });
        gateway.set_fallbacks(BTreeMap::from([(
            "alpha/primary".to_owned(),
            vec!["beta/no-tools".to_owned()],
        )]));

        let error = gateway
            .stream("alpha/primary", tool_request())
            .await
            .err()
            .expect("no eligible fallback");
        assert!(matches!(error, ModelError::Unsupported { .. }));
        assert_eq!(primary.calls(), 1);
        assert_eq!(fallback.calls(), 0, "incompatible fallback is skipped");
    }

    #[tokio::test]
    async fn invalid_primary_is_not_replaced_by_fallback() {
        let fallback = Arc::new(ScriptedProvider::new(
            "alpha",
            vec![Step::Events(vec![CompletionEvent::Done])],
        ));
        let mut gateway = Gateway::empty();
        gateway.register_provider(fallback.clone());
        gateway.register_model("alpha", mock_spec("chat", true));
        gateway.set_fallbacks(BTreeMap::from([(
            "ghost/model".to_owned(),
            vec!["alpha/chat".to_owned()],
        )]));

        let error = gateway
            .stream("ghost/model", chat_request())
            .await
            .err()
            .expect("invalid primary");
        assert!(matches!(error, ModelError::InvalidRequest { .. }));
        assert_eq!(fallback.calls(), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn circuit_opens_skips_provider_and_half_opens_after_cooldown() {
        let provider = Arc::new(ScriptedProvider::new(
            "alpha",
            vec![
                Step::Fail(server_error()),
                Step::Events(vec![
                    CompletionEvent::TextDelta("probe".into()),
                    CompletionEvent::Done,
                ]),
            ],
        ));
        let mut gateway = Gateway::empty();
        gateway.register_provider(provider.clone());
        gateway.register_model("alpha", mock_spec("chat", true));
        gateway.set_retry_config(RetryConfig {
            max_attempts: 1,
            base_backoff_ms: 1,
            max_backoff_ms: 1,
            jitter_ms: 0,
        });
        gateway.set_circuit_breaker_config(CircuitBreakerConfig {
            failure_threshold: 1,
            cooldown_secs: 10,
        });

        let first = gateway
            .stream("alpha/chat", chat_request())
            .await
            .err()
            .expect("first failure");
        assert!(first.is_retryable());
        assert_eq!(provider.calls(), 1);

        let second = gateway
            .stream("alpha/chat", chat_request())
            .await
            .err()
            .expect("breaker open");
        assert!(second.to_string().contains("circuit breaker"));
        assert_eq!(provider.calls(), 1, "open breaker skips the provider");

        tokio::time::advance(Duration::from_millis(10_001)).await;
        let probe = gateway
            .stream("alpha/chat", chat_request())
            .await
            .expect("half-open probe");
        drop(probe);
        assert_eq!(provider.calls(), 2, "probe reaches the provider");

        let closed = gateway
            .stream("alpha/chat", chat_request())
            .await
            .expect("breaker closed after success");
        drop(closed);
        assert_eq!(provider.calls(), 3);
    }

    #[tokio::test(start_paused = true)]
    async fn auth_errors_do_not_trip_the_breaker() {
        let provider = Arc::new(ScriptedProvider::new(
            "alpha",
            vec![
                Step::Fail(ModelError::Auth {
                    message: "bad key".into(),
                }),
                Step::Fail(ModelError::Auth {
                    message: "bad key".into(),
                }),
            ],
        ));
        let mut gateway = Gateway::empty();
        gateway.register_provider(provider.clone());
        gateway.register_model("alpha", mock_spec("chat", true));
        gateway.set_retry_config(RetryConfig {
            max_attempts: 1,
            base_backoff_ms: 1,
            max_backoff_ms: 1,
            jitter_ms: 0,
        });
        gateway.set_circuit_breaker_config(CircuitBreakerConfig {
            failure_threshold: 1,
            cooldown_secs: 60,
        });

        for _ in 0..2 {
            let error = gateway
                .stream("alpha/chat", chat_request())
                .await
                .err()
                .expect("auth fails");
            assert!(matches!(error, ModelError::Auth { .. }));
        }
        assert_eq!(provider.calls(), 2, "auth failures never open the breaker");
    }

    #[tokio::test]
    async fn fallback_on_same_provider_releases_the_semaphore() {
        let provider = Arc::new(ScriptedProvider::new(
            "alpha",
            vec![
                Step::Fail(server_error()),
                Step::Events(vec![
                    CompletionEvent::TextDelta("backup".into()),
                    CompletionEvent::Done,
                ]),
            ],
        ));
        let mut gateway = Gateway::empty();
        gateway.register_provider(provider.clone());
        gateway.register_model("alpha", mock_spec("primary", true));
        gateway.register_model("alpha", mock_spec("backup", true));
        gateway.set_retry_config(RetryConfig {
            max_attempts: 1,
            base_backoff_ms: 1,
            max_backoff_ms: 1,
            jitter_ms: 0,
        });
        gateway.set_per_provider_concurrency(1);
        gateway.set_fallbacks(BTreeMap::from([(
            "alpha/primary".to_owned(),
            vec!["alpha/backup".to_owned()],
        )]));

        let completion = tokio::time::timeout(
            Duration::from_secs(2),
            gateway.complete("alpha/primary", chat_request()),
        )
        .await
        .expect("fallback must not deadlock")
        .expect("fallback succeeds");
        assert_eq!(completion.text, "backup");
        assert_eq!(provider.calls(), 2);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn per_provider_concurrency_caps_open_streams() {
        let provider = Arc::new(ConcurrencyProvider::new("alpha"));
        let mut gateway = Gateway::empty();
        gateway.register_provider(provider.clone());
        gateway.register_model("alpha", mock_spec("chat", true));
        gateway.set_per_provider_concurrency(2);
        let gateway = Arc::new(gateway);

        let mut tasks = Vec::new();
        for _ in 0..8 {
            let gateway = Arc::clone(&gateway);
            tasks.push(tokio::spawn(async move {
                let stream = gateway
                    .stream("alpha/chat", chat_request())
                    .await
                    .expect("open");
                // Keep the stream alive so the permit is held.
                tokio::time::sleep(Duration::from_millis(20)).await;
                drop(stream);
            }));
        }
        for task in tasks {
            task.await.expect("task");
        }

        assert_eq!(provider.opens.load(Ordering::SeqCst), 8);
        assert_eq!(
            provider.max.load(Ordering::SeqCst),
            2,
            "per-provider concurrency cap must hold for the stream lifetime"
        );
    }

    #[test]
    fn fallback_chain_is_deduplicated_across_role_and_reference_keys() {
        let mut gateway = Gateway::empty();
        gateway.register_provider(Arc::new(MockProvider::echo().with_id("alpha")));
        gateway.register_provider(Arc::new(MockProvider::echo().with_id("beta")));
        gateway.register_model("alpha", mock_spec("a", true));
        gateway.register_model("alpha", mock_spec("b", true));
        gateway.register_model("beta", mock_spec("c", true));
        gateway.register_model("beta", mock_spec("d", true));
        gateway.set_role_model(Role::Worker, "alpha/a");
        gateway.set_fallbacks(BTreeMap::from([
            (
                "worker".to_owned(),
                vec![
                    "alpha/b".to_owned(),
                    "beta/c".to_owned(),
                    "beta/c".to_owned(),
                ],
            ),
            (
                "alpha/a".to_owned(),
                vec!["alpha/b".to_owned(), "beta/d".to_owned()],
            ),
        ]));

        let chain = gateway.candidate_chain("worker").expect("candidate chain");
        let references = chain
            .iter()
            .map(ResolvedModel::reference)
            .collect::<Vec<_>>();
        assert_eq!(
            references,
            vec!["alpha/a", "alpha/b", "beta/c", "beta/d"],
            "primary first, then role and canonical-reference fallbacks, deduplicated"
        );
    }
}
