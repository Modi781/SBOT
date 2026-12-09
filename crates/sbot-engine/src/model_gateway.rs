//! Global model gateway service.
//!
//! Owns the persisted [`ModelGatewayRecord`], validates edits, prepares a new
//! routing state, persists the sanitized document and installs the prepared
//! state into the shared gateway. Saves are serialized; in-flight model calls
//! keep the provider handles they already resolved.

use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use sbot_model::{
    AuthKind, ChatMessage, CompletionRequest, Gateway, GatewayConfig, KeySource,
    MODEL_GATEWAY_SETTING_KEY, ModelGatewayRecord, ModelSpec, Protocol, ProviderConfig,
    ReasoningSpec, Role,
};
use sbot_store::Store;

use crate::api::EngineError;

/// Provider input accepted by the RPC layer after wire parsing.
#[derive(Debug, Clone)]
pub struct ModelProviderInput {
    pub id: String,
    pub display_name: String,
    pub template_id: Option<String>,
    pub protocol: Protocol,
    pub base_url: String,
    pub auth: AuthKind,
    pub api_key_env: Option<String>,
    pub enabled: bool,
    pub timeout_secs: u64,
    pub headers: BTreeMap<String, String>,
    /// Optional header that receives the conversation session id.
    pub session_header: Option<String>,
    /// Optional User-Agent override.
    pub user_agent: Option<String>,
    pub models: Vec<ModelSpec>,
    /// Write-only local key. `None` keeps the existing one.
    pub api_key: Option<String>,
    pub clear_api_key: bool,
}

#[derive(Debug, Clone)]
pub struct ModelProviderView {
    pub id: String,
    pub display_name: String,
    pub template_id: Option<String>,
    pub protocol: String,
    pub base_url: String,
    pub auth: String,
    pub enabled: bool,
    pub has_key: bool,
    pub key_source: String,
    pub api_key_env: Option<String>,
    pub timeout_secs: u64,
    pub session_header: Option<String>,
    pub user_agent: Option<String>,
    pub models: Vec<ModelSpec>,
}

#[derive(Debug, Clone)]
pub struct ModelGatewayPolicyView {
    pub max_attempts: u32,
    pub base_backoff_ms: u64,
    pub max_backoff_ms: u64,
    pub per_provider_concurrency: usize,
}

#[derive(Debug, Clone)]
pub struct ModelGatewayView {
    pub providers: Vec<ModelProviderView>,
    pub roles: BTreeMap<String, String>,
    pub default_model: Option<String>,
    pub source: String,
    pub policy: ModelGatewayPolicyView,
}

/// Result of one bounded provider/model probe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelProbeResult {
    pub ok: bool,
    pub provider_id: String,
    pub model_id: Option<String>,
    pub latency_ms: u64,
    pub category: String,
    pub detail: String,
}

/// One model advertised by a provider endpoint.
#[derive(Debug, Clone)]
pub struct RemoteModel {
    pub id: String,
    pub display_name: Option<String>,
    pub reasoning: Option<ReasoningSpec>,
}

pub struct ModelGatewayService {
    store: Arc<Store>,
    document: RwLock<ModelGatewayRecord>,
    source: RwLock<String>,
    /// Serializes read-modify-write saves so two UI actions cannot interleave.
    write_lock: tokio::sync::Mutex<()>,
}

impl ModelGatewayService {
    pub fn new(
        store: Arc<Store>,
        mut record: ModelGatewayRecord,
        source: impl Into<String>,
    ) -> Self {
        record.migrate();
        Self {
            store,
            document: RwLock::new(record),
            source: RwLock::new(source.into()),
            write_lock: tokio::sync::Mutex::new(()),
        }
    }

    /// Service for tests and engines without a stored document.
    pub fn empty(store: Arc<Store>) -> Self {
        Self::new(store, ModelGatewayRecord::default(), "runtime")
    }

    fn read_document(&self) -> ModelGatewayRecord {
        self.document
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn write_document(&self, record: ModelGatewayRecord) {
        *self
            .document
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = record;
    }

    fn source(&self) -> String {
        self.source
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn set_source(&self, source: &str) {
        *self
            .source
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = source.to_owned();
    }

    pub fn view(&self) -> ModelGatewayView {
        let document = self.read_document();
        let providers = document
            .config
            .providers
            .iter()
            .map(|provider| provider_view(&document, provider))
            .collect();
        ModelGatewayView {
            providers,
            roles: document.config.roles.clone(),
            default_model: document.config.default_model.clone(),
            source: self.source(),
            policy: ModelGatewayPolicyView {
                max_attempts: document.config.retry.max_attempts,
                base_backoff_ms: document.config.retry.base_backoff_ms,
                max_backoff_ms: document.config.retry.max_backoff_ms,
                per_provider_concurrency: document.config.per_provider_concurrency,
            },
        }
    }

    /// Create or replace one provider, persist the document and install the
    /// prepared routing state.
    pub async fn save_provider(
        &self,
        gateway: &Gateway,
        input: ModelProviderInput,
    ) -> Result<ModelGatewayView, EngineError> {
        let _guard = self.write_lock.lock().await;
        let id = input.id.trim().to_owned();
        if id.is_empty() {
            return Err(EngineError::Validation(
                "provider id must not be empty".to_owned(),
            ));
        }
        if input.base_url.trim().is_empty() {
            return Err(EngineError::Validation(
                "provider base_url must not be empty".to_owned(),
            ));
        }

        let mut next = self.read_document();
        let provider = ProviderConfig {
            id: id.clone(),
            display_name: input.display_name.trim().to_owned(),
            template_id: input.template_id.filter(|value| !value.trim().is_empty()),
            enabled: input.enabled,
            protocol: input.protocol,
            base_url: input.base_url.trim().to_owned(),
            auth: input.auth,
            api_key: None,
            api_key_env: input
                .api_key_env
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty()),
            headers: input.headers,
            session_header: input
                .session_header
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty()),
            user_agent: input
                .user_agent
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty()),
            timeout_secs: input.timeout_secs.max(1),
            models: input.models,
        };
        match next
            .config
            .providers
            .iter_mut()
            .find(|existing| existing.id == id)
        {
            Some(existing) => *existing = provider,
            None => next.config.providers.push(provider),
        }

        if input.clear_api_key {
            next.clear_credential(&id);
        } else if let Some(key) = input
            .api_key
            .as_deref()
            .filter(|key| !key.trim().is_empty())
        {
            next.set_credential(&id, key);
        }

        // A first provider with no explicit routing should still be usable.
        // Tasks fall back to `default_model`, so fill it when nobody chose one.
        if next.config.default_model.is_none() && next.config.roles.is_empty() {
            if let Some(provider) = next.config.provider(&id) {
                if provider.enabled {
                    if let Some(model) = provider.models.iter().find(|model| model.enabled) {
                        next.config.default_model = Some(format!("{id}/{}", model.id));
                    }
                }
            }
        }

        self.commit(gateway, next).await
    }

    pub async fn delete_provider(
        &self,
        gateway: &Gateway,
        provider_id: &str,
        force: bool,
    ) -> Result<ModelGatewayView, EngineError> {
        let _guard = self.write_lock.lock().await;
        let mut next = self.read_document();
        if next.config.provider(provider_id).is_none() {
            return Err(EngineError::NotFound(format!(
                "model provider '{provider_id}'"
            )));
        }
        let references = role_references(&next, provider_id);
        if !force && !references.is_empty() {
            return Err(EngineError::InvalidState(format!(
                "model_in_use:{}",
                references.join(",")
            )));
        }
        clear_references(&mut next, provider_id);
        next.config
            .providers
            .retain(|provider| provider.id != provider_id);
        next.clear_credential(provider_id);
        self.commit(gateway, next).await
    }

    pub async fn set_provider_enabled(
        &self,
        gateway: &Gateway,
        provider_id: &str,
        enabled: bool,
        force: bool,
    ) -> Result<ModelGatewayView, EngineError> {
        let _guard = self.write_lock.lock().await;
        let mut next = self.read_document();
        if next.config.provider(provider_id).is_none() {
            return Err(EngineError::NotFound(format!(
                "model provider '{provider_id}'"
            )));
        }
        if !enabled {
            let references = role_references(&next, provider_id);
            if !force && !references.is_empty() {
                return Err(EngineError::InvalidState(format!(
                    "model_in_use:{}",
                    references.join(",")
                )));
            }
            clear_references(&mut next, provider_id);
        }
        if let Some(provider) = next
            .config
            .providers
            .iter_mut()
            .find(|provider| provider.id == provider_id)
        {
            provider.enabled = enabled;
        }
        self.commit(gateway, next).await
    }

    pub async fn reorder_providers(
        &self,
        gateway: &Gateway,
        provider_ids: Vec<String>,
    ) -> Result<ModelGatewayView, EngineError> {
        let _guard = self.write_lock.lock().await;
        let mut next = self.read_document();
        let existing = next
            .config
            .providers
            .iter()
            .map(|provider| provider.id.clone())
            .collect::<Vec<_>>();
        let requested = provider_ids
            .iter()
            .map(|id| id.trim().to_owned())
            .filter(|id| !id.is_empty())
            .collect::<Vec<_>>();
        let existing_set = existing.iter().cloned().collect::<HashSet<_>>();
        let requested_set = requested.iter().cloned().collect::<HashSet<_>>();
        if requested.len() != existing.len()
            || requested_set.len() != requested.len()
            || existing_set != requested_set
        {
            return Err(EngineError::Validation(
                "provider order must list every provider exactly once".to_owned(),
            ));
        }
        next.config.providers.sort_by_key(|provider| {
            requested
                .iter()
                .position(|id| id == &provider.id)
                .unwrap_or(usize::MAX)
        });
        self.commit(gateway, next).await
    }

    pub async fn set_role(
        &self,
        gateway: &Gateway,
        role: &str,
        model: Option<String>,
    ) -> Result<ModelGatewayView, EngineError> {
        let _guard = self.write_lock.lock().await;
        let mut next = self.read_document();
        let role = role.trim().to_ascii_lowercase();
        let model = model
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
        if role == "default" {
            next.config.default_model = model;
        } else {
            let role = Role::parse(&role)
                .ok_or_else(|| EngineError::Validation(format!("unknown model role '{role}'")))?;
            match model {
                Some(model) => {
                    next.config.roles.insert(role.as_str().to_owned(), model);
                }
                None => {
                    next.config.roles.remove(role.as_str());
                }
            }
        }
        self.commit(gateway, next).await
    }

    /// Probe one provider/model with a minimal completion. Errors are returned
    /// as categorized results; only an unknown provider is a call error.
    pub async fn test_provider(
        &self,
        gateway: &Gateway,
        provider_id: &str,
        model_id: Option<&str>,
    ) -> Result<ModelProbeResult, EngineError> {
        let document = self.read_document();
        let provider = document
            .config
            .provider(provider_id)
            .ok_or_else(|| EngineError::NotFound(format!("model provider '{provider_id}'")))?;
        if !provider.enabled {
            return Ok(ModelProbeResult {
                ok: false,
                provider_id: provider_id.to_owned(),
                model_id: model_id.map(str::to_owned),
                latency_ms: 0,
                category: "disabled".to_owned(),
                detail: "provider is disabled; enable it before testing".to_owned(),
            });
        }
        let model = match model_id {
            Some(model) => provider.model(model).filter(|spec| spec.enabled),
            None => provider.models.iter().find(|spec| spec.enabled),
        }
        .ok_or_else(|| {
            EngineError::Validation(format!(
                "provider '{provider_id}' has no enabled model to test"
            ))
        })?;
        let reference = format!("{provider_id}/{}", model.id);
        let model_id = Some(model.id.clone());
        drop(document);

        let request =
            CompletionRequest::new(vec![ChatMessage::user("Reply with the single word OK.")])
                .with_temperature(0.0)
                .with_max_tokens(8);
        let started = Instant::now();
        let outcome = tokio::time::timeout(
            Duration::from_secs(5),
            gateway.complete(&reference, request),
        )
        .await;
        let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        match outcome {
            Ok(Ok(completion)) => Ok(ModelProbeResult {
                ok: true,
                provider_id: provider_id.to_owned(),
                model_id,
                latency_ms,
                category: "ok".to_owned(),
                detail: truncate_detail(format!("reply: {}", completion.text.trim()).as_str(), 200),
            }),
            Ok(Err(error)) => Ok(ModelProbeResult {
                ok: false,
                provider_id: provider_id.to_owned(),
                model_id,
                latency_ms,
                category: error_category(&error).to_owned(),
                detail: truncate_detail(&error.to_string(), 300),
            }),
            Err(_) => Ok(ModelProbeResult {
                ok: false,
                provider_id: provider_id.to_owned(),
                model_id,
                latency_ms,
                category: "timeout".to_owned(),
                detail: "probe timed out after 5s".to_owned(),
            }),
        }
    }

    /// Fetch the remote model listing for one provider, including disabled
    /// providers (the temporary gateway enables just this endpoint).
    pub async fn fetch_models(&self, provider_id: &str) -> Result<Vec<RemoteModel>, EngineError> {
        let document = self.read_document();
        let runtime = document.runtime_config();
        let mut provider = runtime
            .provider(provider_id)
            .cloned()
            .ok_or_else(|| EngineError::NotFound(format!("model provider '{provider_id}'")))?;
        provider.enabled = true;
        provider.models.clear();
        let mut config = GatewayConfig::default();
        config.providers.push(provider);
        let gateway =
            Gateway::new(config).map_err(|error| EngineError::Validation(error.to_string()))?;
        drop(document);
        gateway
            .list_models(provider_id)
            .await
            .map(|models| {
                models
                    .into_iter()
                    .map(|model| RemoteModel {
                        id: model.id,
                        display_name: model.display_name,
                        reasoning: model.reasoning,
                    })
                    .collect()
            })
            .map_err(|error| EngineError::Validation(format!("catalog_fetch_failed: {error}")))
    }

    async fn commit(
        &self,
        gateway: &Gateway,
        next: ModelGatewayRecord,
    ) -> Result<ModelGatewayView, EngineError> {
        next.validate()
            .map_err(|error| EngineError::Validation(error.to_string()))?;
        let runtime = next.runtime_config();
        let prepared = Gateway::prepare(runtime)
            .map_err(|error| EngineError::Validation(error.to_string()))?;
        let value = serde_json::to_value(&next)
            .map_err(|error| EngineError::Internal(format!("serialize model gateway: {error}")))?;
        self.store
            .set_app_setting(MODEL_GATEWAY_SETTING_KEY, value)
            .await
            .map_err(|error| EngineError::Store(format!("persist model gateway: {error}")))?;
        gateway.install(prepared);
        self.write_document(next);
        self.set_source("local");
        Ok(self.view())
    }
}

fn provider_view(document: &ModelGatewayRecord, provider: &ProviderConfig) -> ModelProviderView {
    let key_source = document.key_source(provider);
    let has_key = match &key_source {
        KeySource::Local => true,
        KeySource::Env(name) => std::env::var(name)
            .ok()
            .is_some_and(|value| !value.trim().is_empty()),
        KeySource::Config => provider.api_key.is_some(),
        KeySource::None => provider.auth == AuthKind::None,
    };
    let key_source = match key_source {
        KeySource::Local => "local".to_owned(),
        KeySource::Env(name) => format!("env:{name}"),
        KeySource::Config => "config".to_owned(),
        KeySource::None => "none".to_owned(),
    };
    ModelProviderView {
        id: provider.id.clone(),
        display_name: provider.display_name().to_owned(),
        template_id: provider.template_id.clone(),
        protocol: provider.protocol.as_str().to_owned(),
        base_url: provider.base_url.clone(),
        auth: provider.auth.as_str().to_owned(),
        enabled: provider.enabled,
        has_key,
        key_source,
        api_key_env: provider.api_key_env.clone(),
        timeout_secs: provider.timeout_secs,
        session_header: provider.session_header.clone(),
        user_agent: provider.user_agent.clone(),
        models: provider.models.clone(),
    }
}

/// Roles (plus `default`) whose reference resolves to `provider_id`.
fn role_references(document: &ModelGatewayRecord, provider_id: &str) -> Vec<String> {
    let runtime = document.runtime_config();
    let Ok(gateway) = Gateway::new(runtime.clone()) else {
        return Vec::new();
    };
    let mut references = Vec::new();
    for role in Role::ALL {
        if let Some(reference) = runtime.roles.get(role.as_str())
            && gateway
                .resolve(reference)
                .is_ok_and(|resolved| resolved.provider_id == provider_id)
        {
            references.push(role.as_str().to_owned());
        }
    }
    if let Some(reference) = runtime.default_model.as_deref()
        && gateway
            .resolve(reference)
            .is_ok_and(|resolved| resolved.provider_id == provider_id)
    {
        references.push("default".to_owned());
    }
    references
}

fn clear_references(document: &mut ModelGatewayRecord, provider_id: &str) {
    let runtime = document.runtime_config();
    let Ok(gateway) = Gateway::new(runtime.clone()) else {
        return;
    };
    let mut roles = Vec::new();
    for role in Role::ALL {
        if let Some(reference) = runtime.roles.get(role.as_str())
            && gateway
                .resolve(reference)
                .is_ok_and(|resolved| resolved.provider_id == provider_id)
        {
            roles.push(role.as_str().to_owned());
        }
    }
    for role in roles {
        document.config.roles.remove(&role);
    }
    if let Some(reference) = runtime.default_model.as_deref()
        && gateway
            .resolve(reference)
            .is_ok_and(|resolved| resolved.provider_id == provider_id)
    {
        document.config.default_model = None;
    }
}

fn error_category(error: &sbot_model::ModelError) -> &'static str {
    use sbot_model::ModelError::*;
    match error {
        Auth { .. } => "auth",
        RateLimited { .. } => "rate_limit",
        Server { .. } => "server",
        Network { .. } => "network",
        InvalidRequest { .. } => "invalid_request",
        Unsupported { .. } => "unsupported",
        Parse { .. } => "parse",
    }
}

fn truncate_detail(detail: &str, max_chars: usize) -> String {
    let mut chars = detail.chars();
    let truncated = chars.by_ref().take(max_chars).collect::<String>();
    if chars.next().is_some() {
        format!("{truncated}…")
    } else {
        truncated
    }
}
