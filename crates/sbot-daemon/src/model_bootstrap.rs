//! Model gateway bootstrap.
//!
//! A fresh install has no API keys. In that case the daemon must still start
//! and run the offline loop, so we register a deterministic mock provider
//! under `mock/echo`. When keys are present we build the real gateway and pick
//! a default model, plus router/worker/utility/judge roles, from the providers
//! that can actually authenticate.
//!
//! `SBOT_CONFIG` is the `sbotd` daemon configuration path (`--config`), not a
//! provider registry. Provider configuration comes only from
//! `[model].config_path` or a discovered providers file; daemon TOML is never
//! parsed as a [`GatewayConfig`].

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use sbot_model::{
    AuthKind, Capabilities, Gateway, GatewayConfig, MODEL_GATEWAY_SETTING_KEY, MockProvider,
    ModelGatewayRecord, ModelSpec, ProviderConfig, Role,
};
use sbot_store::Store;

use crate::config::{ModelConfig, expand_tilde};

/// Sentinel used by the daemon configuration to mean "no model requested".
const MOCK_MODEL: &str = "mock/echo";

#[derive(Debug, Clone)]
pub struct ModelBootstrap {
    pub gateway: Arc<Gateway>,
    pub model: String,
    pub mock: bool,
    /// Where the provider catalog came from. Safe to log (no secrets).
    pub source: ModelSource,
    /// Sanitized global gateway document backing this gateway.
    pub record: ModelGatewayRecord,
}

/// Provider-configuration origin, reported at startup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelSource {
    /// A global document persisted in `app_settings`.
    Stored,
    /// A provider registry loaded from this path.
    ConfigFile(PathBuf),
    /// Built-in P0 presets, filtered to providers with credentials.
    Defaults,
    /// Deterministic offline mock.
    Mock,
}

impl fmt::Display for ModelSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stored => f.write_str("stored"),
            Self::ConfigFile(path) => write!(f, "config:{}", path.display()),
            Self::Defaults => f.write_str("defaults"),
            Self::Mock => f.write_str("mock"),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ModelBootstrapError {
    #[error("model gateway config error: {0}")]
    Config(String),
    #[error("no provider API key configured: {0}")]
    NoProvider(String),
    /// An explicitly requested model cannot be served. The message names the
    /// missing environment variable and the providers that do have keys.
    #[error("{0}")]
    ModelUnavailable(String),
}

/// Key lookup used for selection and validation. Production resolves the
/// provider environment variable; tests inject a deterministic closure without
/// mutating process state.
type KeyLookup<'a> = &'a dyn Fn(&ProviderConfig) -> Option<String>;

pub fn build_gateway(config: &ModelConfig) -> Result<ModelBootstrap, ModelBootstrapError> {
    let path = match &config.config_path {
        Some(path) => Some(expand_tilde(path)),
        None => discover_provider_config(),
    };
    build_gateway_from(
        config,
        &|provider| provider.resolved_api_key(),
        path.as_deref(),
    )
}

/// Build the gateway from the persisted global document when present.
///
/// A stored document wins over provider files and `[model]` overrides; the UI
/// is the source of truth after the first save. Without one, the existing file
/// or built-in selection runs unchanged.
/// Load the stored gateway document and persist any migration.
async fn load_stored_record(
    store: &Store,
) -> Result<Option<ModelGatewayRecord>, ModelBootstrapError> {
    let stored = store
        .get_app_setting(MODEL_GATEWAY_SETTING_KEY)
        .await
        .map_err(|error| ModelBootstrapError::Config(format!("reading stored gateway: {error}")))?;
    let Some(value) = stored else {
        return Ok(None);
    };
    let mut record: ModelGatewayRecord = serde_json::from_value(value).map_err(|error| {
        ModelBootstrapError::Config(format!("invalid stored gateway document: {error}"))
    })?;
    // Persist the migration once so later restarts and direct readers see the
    // normalized document, not just the in-memory copy.
    if record.migrate() {
        match serde_json::to_value(&record) {
            Ok(value) => {
                if let Err(error) = store
                    .set_app_setting(MODEL_GATEWAY_SETTING_KEY, value)
                    .await
                {
                    tracing::warn!(
                        error = %error,
                        "failed to persist migrated model gateway document"
                    );
                }
            }
            Err(error) => tracing::warn!(
                error = %error,
                "failed to serialize migrated model gateway document"
            ),
        }
    }
    Ok(Some(record))
}

/// Load the persisted gateway document for the model gateway UI/RPC service.
///
/// Mock mode still needs the stored document; otherwise the UI starts from an
/// empty record and a save can overwrite the operator's real configuration.
pub async fn load_gateway_record(store: &Store) -> ModelGatewayRecord {
    match load_stored_record(store).await {
        Ok(Some(record)) => record,
        Ok(None) => ModelGatewayRecord::default(),
        Err(error) => {
            tracing::warn!(error = %error, "failed to load stored model gateway document");
            ModelGatewayRecord::default()
        }
    }
}

pub async fn build_gateway_with_store(
    config: &ModelConfig,
    store: &Store,
) -> Result<ModelBootstrap, ModelBootstrapError> {
    let Some(record) = load_stored_record(store).await? else {
        return build_gateway(config);
    };
    if config.default_model.trim() != MOCK_MODEL || config.router_model.is_some() {
        tracing::warn!("stored model gateway document overrides [model] default/role settings");
    }
    build_from_record(config, record)
}

fn build_from_record(
    config: &ModelConfig,
    mut record: ModelGatewayRecord,
) -> Result<ModelBootstrap, ModelBootstrapError> {
    record
        .validate()
        .map_err(|error| ModelBootstrapError::Config(error.to_string()))?;
    let mut runtime = record.runtime_config();
    let has_enabled_provider = runtime.providers.iter().any(|provider| provider.enabled);
    if !has_enabled_provider {
        if config.mock_if_missing {
            return Ok(mock_bootstrap());
        }
        return Err(ModelBootstrapError::NoProvider(
            "stored model gateway has no enabled provider".to_owned(),
        ));
    }
    // A stored document may predate role binding (or a UI save may have only
    // added one provider). Point the runtime default at its first model so
    // tasks can run before the operator binds roles.
    if runtime.default_model.is_none() && runtime.roles.is_empty() {
        runtime.default_model = runtime
            .providers
            .iter()
            .filter(|provider| provider.enabled)
            .find_map(|provider| {
                provider
                    .models
                    .iter()
                    .find(|spec| spec.enabled)
                    .map(|spec| format!("{}/{}", provider.id, spec.id))
            });
        record.config.default_model = runtime.default_model.clone();
    }
    let gateway = Gateway::new(runtime.clone())
        .map_err(|error| ModelBootstrapError::Config(error.to_string()))?;
    let model = runtime
        .default_model
        .clone()
        .or_else(|| {
            runtime
                .providers
                .iter()
                .filter(|provider| provider.enabled)
                .find_map(|provider| {
                    provider
                        .models
                        .iter()
                        .find(|spec| spec.enabled)
                        .map(|spec| format!("{}/{}", provider.id, spec.id))
                })
        })
        .unwrap_or_else(|| MOCK_MODEL.to_owned());
    Ok(ModelBootstrap {
        gateway: Arc::new(gateway),
        model,
        mock: false,
        source: ModelSource::Stored,
        record,
    })
}

/// Provider registry candidates, in priority order.
///
/// Only provider files (`[[providers]]`) are listed here. The sbotd daemon
/// config written by the installer (`sbot.toml`) is a different document and
/// is discovered by the daemon itself.
pub fn provider_config_candidates() -> Vec<PathBuf> {
    let home = expand_tilde(Path::new("~"));
    let config_home = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config"));

    let mut candidates = vec![config_home.join("sbot").join("providers.toml")];
    let conventional = home.join(".config").join("sbot").join("providers.toml");
    if conventional != candidates[0] {
        candidates.push(conventional);
    }
    candidates.push(home.join(".sbot").join("providers.toml"));
    candidates
}

/// First existing provider registry, if any.
pub fn discover_provider_config() -> Option<PathBuf> {
    provider_config_candidates()
        .into_iter()
        .find(|path| path.is_file())
}

fn build_gateway_from(
    config: &ModelConfig,
    key_for: KeyLookup<'_>,
    provider_path: Option<&Path>,
) -> Result<ModelBootstrap, ModelBootstrapError> {
    let (mut gateway_config, source) = match provider_path {
        Some(path) => {
            let gateway_config = GatewayConfig::from_path(path).map_err(|error| {
                ModelBootstrapError::Config(format!("{}: {error}", path.display()))
            })?;
            (gateway_config, ModelSource::ConfigFile(path.to_path_buf()))
        }
        None => (GatewayConfig::defaults(), ModelSource::Defaults),
    };

    // `mock/echo` is the daemon's "not explicitly requested" sentinel, not a
    // provider reference. Drop it so selection can pick a usable model.
    if gateway_config.default_model.as_deref() == Some(MOCK_MODEL) {
        gateway_config.default_model = None;
    }

    let requested = explicit_model_reference(config);
    let has_explicit_model = requested.is_some();
    let overrides = role_overrides(config);

    // Validate explicit choices against the full catalog first. Filtering
    // keyless providers later must not hide which env key is missing.
    if let Some(model) = requested.as_deref() {
        validate_model_reference(&gateway_config, model, key_for, "model")?;
    }
    for (role, model) in &overrides {
        validate_model_reference(&gateway_config, model, key_for, role)?;
    }

    if source == ModelSource::Defaults {
        // A fresh install: keep only providers that can authenticate and point
        // the default plus all roles at the first usable model.
        if gateway_config
            .select_available(|provider| provider_available(provider, key_for))
            .is_none()
        {
            return mock_or_no_provider(config, &gateway_config, key_for);
        }
    }

    if let Some(model) = requested {
        gateway_config.default_model = Some(model);
    }
    for (role, model) in overrides {
        gateway_config.roles.insert(role.to_owned(), model);
    }

    if !has_explicit_model {
        match gateway_config.default_model.clone() {
            Some(default) => {
                if let Err(error) =
                    validate_model_reference(&gateway_config, &default, key_for, "default_model")
                {
                    // A providers file naming a keyless default is explicit
                    // config: report it instead of silently mocking, unless
                    // the machine has no usable provider at all.
                    if !has_any_credentials(&gateway_config, key_for) {
                        return mock_or_no_provider(config, &gateway_config, key_for);
                    }
                    return Err(error);
                }
            }
            None => match first_available_model(&gateway_config, key_for) {
                Some(selected) => {
                    gateway_config.default_model = Some(selected.clone());
                    if gateway_config.roles.is_empty() {
                        for role in ["router", "worker", "utility", "judge"] {
                            gateway_config
                                .roles
                                .insert(role.to_owned(), selected.clone());
                        }
                    }
                }
                None => return mock_or_no_provider(config, &gateway_config, key_for),
            },
        }
    }

    let model = gateway_config
        .default_model
        .clone()
        .unwrap_or_else(|| config.default_model.clone());
    let record = ModelGatewayRecord::new(gateway_config.clone());
    let gateway = Gateway::new(gateway_config)
        .map_err(|error| ModelBootstrapError::Config(error.to_string()))?;
    Ok(ModelBootstrap {
        gateway: Arc::new(gateway),
        model,
        mock: false,
        source,
        record,
    })
}

/// Explicit `[model].default_model` / `--model` value, ignoring the sentinel.
fn explicit_model_reference(config: &ModelConfig) -> Option<String> {
    let model = config.default_model.trim();
    (!model.is_empty() && model != MOCK_MODEL).then(|| model.to_owned())
}

/// Explicit role overrides from `[model]`.
fn role_overrides(config: &ModelConfig) -> Vec<(&'static str, String)> {
    [
        ("router", config.router_model.as_deref()),
        ("worker", config.worker_model.as_deref()),
        ("utility", config.utility_model.as_deref()),
    ]
    .into_iter()
    .filter_map(|(role, model)| {
        model
            .map(str::trim)
            .filter(|model| !model.is_empty())
            .map(|model| (role, model.to_owned()))
    })
    .collect()
}

fn provider_available(provider: &ProviderConfig, key_for: KeyLookup<'_>) -> bool {
    provider.auth == AuthKind::None || key_for(provider).is_some_and(|key| !key.trim().is_empty())
}

fn has_any_credentials(gateway_config: &GatewayConfig, key_for: KeyLookup<'_>) -> bool {
    gateway_config
        .providers
        .iter()
        .any(|provider| provider_available(provider, key_for))
}

fn first_available_model(gateway_config: &GatewayConfig, key_for: KeyLookup<'_>) -> Option<String> {
    gateway_config.providers.iter().find_map(|provider| {
        if !provider_available(provider, key_for) {
            return None;
        }
        provider
            .models
            .first()
            .map(|model| format!("{}/{}", provider.id, model.id))
    })
}

fn mock_or_no_provider(
    config: &ModelConfig,
    gateway_config: &GatewayConfig,
    key_for: KeyLookup<'_>,
) -> Result<ModelBootstrap, ModelBootstrapError> {
    if config.mock_if_missing {
        Ok(mock_bootstrap())
    } else {
        Err(ModelBootstrapError::NoProvider(no_provider_hint(
            gateway_config,
            key_for,
        )))
    }
}

fn no_provider_hint(gateway_config: &GatewayConfig, key_for: KeyLookup<'_>) -> String {
    let mut keys: Vec<&str> = Vec::new();
    for provider in &gateway_config.providers {
        if let Some(env) = provider.api_key_env.as_deref()
            && !env.trim().is_empty()
            && !keys.contains(&env)
        {
            keys.push(env);
        }
    }
    let providers = available_provider_list(gateway_config, key_for);
    if keys.is_empty() {
        format!("configure a provider API key (providers with keys: {providers})")
    } else {
        format!(
            "set one of {} (providers with keys: {providers})",
            keys.join(", ")
        )
    }
}

fn available_provider_list(gateway_config: &GatewayConfig, key_for: KeyLookup<'_>) -> String {
    let providers: Vec<&str> = gateway_config
        .providers
        .iter()
        .filter(|provider| provider_available(provider, key_for))
        .map(|provider| provider.id.as_str())
        .collect();
    if providers.is_empty() {
        "none".to_owned()
    } else {
        providers.join(", ")
    }
}

fn key_hint(provider: &ProviderConfig) -> String {
    match provider
        .api_key_env
        .as_deref()
        .map(str::trim)
        .filter(|env| !env.is_empty())
    {
        Some(env) => format!("Set {env} in the environment and restart."),
        None => "Set api_key or api_key_env in the provider config and restart.".to_owned(),
    }
}

/// Validate that `reference` (a role, a unique model id, or provider/model)
/// resolves to a configured provider that can authenticate.
fn validate_model_reference(
    gateway_config: &GatewayConfig,
    reference: &str,
    key_for: KeyLookup<'_>,
    label: &str,
) -> Result<(), ModelBootstrapError> {
    let reference = reference.trim();
    let resolved = if let Some(role) = Role::parse(reference) {
        gateway_config
            .roles
            .get(role.as_str())
            .map(String::as_str)
            .ok_or_else(|| {
                ModelBootstrapError::ModelUnavailable(format!(
                    "{label} '{reference}' is unavailable: role '{role}' has no model mapping; \
                     providers with configured keys: {}",
                    available_provider_list(gateway_config, key_for)
                ))
            })?
    } else {
        reference
    };

    let provider_id = match resolved.split_once('/') {
        Some((provider, model)) if !provider.trim().is_empty() && !model.trim().is_empty() => {
            provider
        }
        _ => {
            let matches: Vec<&ProviderConfig> = gateway_config
                .providers
                .iter()
                .filter(|provider| provider.model(resolved).is_some())
                .collect();
            match matches.as_slice() {
                [provider] => provider.id.as_str(),
                [] => {
                    return Err(ModelBootstrapError::ModelUnavailable(format!(
                        "{label} '{reference}' is unavailable: unknown model '{resolved}'; \
                         providers with configured keys: {}",
                        available_provider_list(gateway_config, key_for)
                    )));
                }
                _ => {
                    return Err(ModelBootstrapError::ModelUnavailable(format!(
                        "{label} '{reference}' is ambiguous; use provider/model; \
                         providers with configured keys: {}",
                        available_provider_list(gateway_config, key_for)
                    )));
                }
            }
        }
    };

    let provider = gateway_config.provider(provider_id).ok_or_else(|| {
        ModelBootstrapError::ModelUnavailable(format!(
            "{label} '{reference}' is unavailable: unknown provider '{provider_id}'; \
             providers with configured keys: {}",
            available_provider_list(gateway_config, key_for)
        ))
    })?;

    if provider_available(provider, key_for) {
        Ok(())
    } else {
        Err(ModelBootstrapError::ModelUnavailable(format!(
            "{label} '{reference}' is unavailable: provider '{provider_id}' has no API key. {} \
             Providers with configured keys: {}.",
            key_hint(provider),
            available_provider_list(gateway_config, key_for)
        )))
    }
}

/// Deterministic offline provider used by `sbotd` when no keys are configured.
pub fn mock_bootstrap() -> ModelBootstrap {
    let mut gateway = Gateway::empty();
    gateway.register_provider(Arc::new(MockProvider::echo()));
    gateway.register_model(
        "mock",
        ModelSpec {
            id: "echo".to_owned(),
            display_name: "Offline echo".to_owned(),
            context_window: 128_000,
            max_output_tokens: 8_192,
            enabled: true,
            capabilities: Capabilities {
                streaming: true,
                tool_calls: true,
                parallel_tool_calls: false,
                vision: false,
                reasoning: false,
                json_mode: true,
                embeddings: false,
            },
            pricing: None,
            reasoning: None,
        },
    );
    gateway.set_default_model(MOCK_MODEL);
    gateway.set_role_model(Role::Worker, MOCK_MODEL);
    gateway.set_role_model(Role::Router, MOCK_MODEL);
    gateway.set_role_model(Role::Utility, MOCK_MODEL);
    ModelBootstrap {
        gateway: Arc::new(gateway),
        model: MOCK_MODEL.to_owned(),
        mock: true,
        source: ModelSource::Mock,
        record: ModelGatewayRecord::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys_for<'a>(ids: &'a [&'a str]) -> impl Fn(&ProviderConfig) -> Option<String> + 'a {
        move |provider| {
            ids.contains(&provider.id.as_str())
                .then(|| "test-key".to_owned())
        }
    }

    fn model_config() -> ModelConfig {
        ModelConfig {
            config_path: None,
            default_model: MOCK_MODEL.to_owned(),
            mock_if_missing: true,
            ..Default::default()
        }
    }

    #[test]
    fn only_openai_key_selects_openai_for_default_and_roles() {
        let bootstrap = build_gateway_from(&model_config(), &keys_for(&["openai"]), None)
            .expect("real gateway");
        assert!(!bootstrap.mock);
        assert_eq!(bootstrap.source, ModelSource::Defaults);
        assert_eq!(bootstrap.model, "openai/gpt-6.1-sol");
        assert_eq!(
            bootstrap.gateway.default_model().as_deref(),
            Some("openai/gpt-6.1-sol")
        );
        for role in [Role::Router, Role::Worker, Role::Utility, Role::Judge] {
            assert_eq!(
                bootstrap.gateway.role_model(role).as_deref(),
                Some("openai/gpt-6.1-sol")
            );
            assert!(bootstrap.gateway.resolve(role.as_str()).is_ok());
        }
        assert_eq!(bootstrap.gateway.provider_ids(), vec!["openai".to_owned()]);
    }

    #[test]
    fn only_deepseek_key_selects_deepseek_for_default_and_roles() {
        let bootstrap = build_gateway_from(&model_config(), &keys_for(&["deepseek"]), None)
            .expect("real gateway");
        assert!(!bootstrap.mock);
        assert_eq!(bootstrap.model, "deepseek/deepseek-flash");
        for role in [Role::Router, Role::Worker, Role::Utility, Role::Judge] {
            assert_eq!(
                bootstrap.gateway.role_model(role).as_deref(),
                Some("deepseek/deepseek-flash")
            );
        }
        assert_eq!(
            bootstrap.gateway.provider_ids(),
            vec!["deepseek".to_owned()]
        );
    }

    #[test]
    fn no_keys_mocks_only_when_enabled() {
        let mock = build_gateway_from(&model_config(), &keys_for(&[]), None).expect("mock");
        assert!(mock.mock);
        assert_eq!(mock.model, MOCK_MODEL);
        assert_eq!(mock.source, ModelSource::Mock);

        let strict = ModelConfig {
            mock_if_missing: false,
            ..model_config()
        };
        let error = build_gateway_from(&strict, &keys_for(&[]), None).expect_err("no provider");
        match error {
            ModelBootstrapError::NoProvider(message) => {
                assert!(message.contains("OPENCODE_API_KEY"), "{message}");
                assert!(message.contains("OPENAI_API_KEY"), "{message}");
                assert!(message.contains("providers with keys: none"), "{message}");
            }
            other => panic!("expected NoProvider, got {other}"),
        }
    }

    #[test]
    fn explicit_model_without_its_key_is_actionable_and_never_mocks() {
        let config = ModelConfig {
            default_model: "openai/gpt-6.1-sol".to_owned(),
            mock_if_missing: true,
            ..model_config()
        };
        let error =
            build_gateway_from(&config, &keys_for(&["deepseek"]), None).expect_err("missing key");
        let message = error.to_string();
        assert!(message.contains("openai/gpt-6.1-sol"), "{message}");
        assert!(message.contains("OPENAI_API_KEY"), "{message}");
        assert!(message.contains("deepseek"), "{message}");
        assert!(!message.contains("test-key"), "keys must never be logged");
    }

    #[test]
    fn explicit_model_wins_when_its_provider_has_a_key() {
        let config = ModelConfig {
            default_model: "deepseek/deepseek-v4-pro".to_owned(),
            ..model_config()
        };
        let bootstrap =
            build_gateway_from(&config, &keys_for(&["deepseek"]), None).expect("explicit model");
        assert!(!bootstrap.mock);
        assert_eq!(bootstrap.model, "deepseek/deepseek-v4-pro");
        assert_eq!(
            bootstrap.gateway.default_model().as_deref(),
            Some("deepseek/deepseek-v4-pro")
        );
        assert_eq!(
            bootstrap.gateway.role_model(Role::Worker).as_deref(),
            Some("deepseek/deepseek-flash")
        );
    }

    #[test]
    fn explicit_provider_file_is_used_and_reported_as_source() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("providers.toml");
        std::fs::write(
            &path,
            r#"
default_model = "local/test"

[[providers]]
id = "local"
protocol = "openai_chat"
base_url = "https://local.test/v1"
api_key = "inline-test-key"

[[providers.models]]
id = "test"
display_name = "Local Test"
"#,
        )
        .expect("write providers");
        let config = ModelConfig {
            config_path: Some(path.clone()),
            default_model: MOCK_MODEL.to_owned(),
            mock_if_missing: false,
            ..Default::default()
        };
        let bootstrap = build_gateway_from(
            &config,
            &|provider| provider.resolved_api_key(),
            Some(&path),
        )
        .expect("explicit providers file");
        assert!(!bootstrap.mock);
        assert_eq!(bootstrap.model, "local/test");
        assert_eq!(bootstrap.source, ModelSource::ConfigFile(path));
    }

    #[test]
    fn sbot_config_is_not_parsed_as_a_provider_registry() {
        // `SBOT_CONFIG` belongs to the daemon (`--config` / `SBOT_CONFIG`).
        // Parsing it as a provider registry silently produced a gateway with
        // no providers and the `mock/echo` sentinel as its model. Guard the
        // removal of that fallback at the source level so it cannot return.
        let source = include_str!("model_bootstrap.rs");
        let env_reads =
            ["env::var(", "env::var_os("].map(|call| [call, "\"SBOT", "_CONFIG\""].concat());
        for needle in &env_reads {
            assert!(
                !source.contains(needle),
                "model bootstrap must not read SBOT_CONFIG as a provider registry"
            );
        }
    }

    #[test]
    fn provider_config_candidates_follow_xdg_then_legacy_paths() {
        let candidates = provider_config_candidates();
        assert!(
            candidates
                .iter()
                .all(|path| path.file_name() == Some(std::ffi::OsStr::new("providers.toml"))),
            "only provider registries belong here: {candidates:?}"
        );
        assert!(
            candidates
                .iter()
                .any(|path| path.ends_with(".sbot/providers.toml")),
            "{candidates:?}"
        );
    }

    #[tokio::test]
    async fn stored_document_wins_and_uses_local_credentials() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = Store::open(dir.path().join("models.db")).expect("store");

        let mut provider = ProviderConfig::new(
            "local",
            sbot_model::Protocol::OpenAiChat,
            "https://local.test/v1",
        );
        provider.api_key_env = None;
        provider.models.push(ModelSpec {
            id: "test".to_owned(),
            display_name: "Local Test".to_owned(),
            enabled: true,
            context_window: 8_000,
            max_output_tokens: 1_000,
            capabilities: Capabilities::default(),
            pricing: None,
            reasoning: None,
        });
        let mut config = GatewayConfig::default();
        config.default_model = Some("local/test".to_owned());
        config
            .roles
            .insert("worker".to_owned(), "local/test".to_owned());
        config.providers.push(provider);

        let mut record = ModelGatewayRecord::new(config);
        record.set_credential("local", "sk-local-test");
        store
            .set_app_setting(
                MODEL_GATEWAY_SETTING_KEY,
                serde_json::to_value(&record).expect("record json"),
            )
            .await
            .expect("persist record");

        let bootstrap = build_gateway_with_store(
            &ModelConfig {
                mock_if_missing: false,
                ..ModelConfig::default()
            },
            &store,
        )
        .await
        .expect("stored gateway");

        assert_eq!(bootstrap.source, ModelSource::Stored);
        assert_eq!(bootstrap.model, "local/test");
        assert!(bootstrap.gateway.resolve("worker").is_ok());
        assert_eq!(bootstrap.record.credential("local"), Some("sk-local-test"));
        assert_eq!(
            bootstrap
                .record
                .runtime_config()
                .provider("local")
                .and_then(|provider| provider.api_key.as_deref()),
            Some("sk-local-test"),
            "local credentials must be merged into the runtime config"
        );
    }

    #[tokio::test]
    async fn startup_persists_the_legacy_gateway_migration() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = Store::open(dir.path().join("migrate.db")).expect("store");

        let mut config = GatewayConfig::default();
        let mut provider = ProviderConfig::preset("opencode-go").expect("go preset");
        provider.base_url = "https://opencode.ai/inference/openai/v1".to_owned();
        provider.session_header = None;
        provider.user_agent = None;
        config.default_model = Some("opencode-go/deepseek-v4.1-flash".to_owned());
        config.providers.push(provider);

        let mut record = ModelGatewayRecord::new(config);
        record.set_credential("opencode-go", "sk-local-test");
        store
            .set_app_setting(
                MODEL_GATEWAY_SETTING_KEY,
                serde_json::to_value(&record).expect("record json"),
            )
            .await
            .expect("persist record");

        let bootstrap = build_gateway_with_store(
            &ModelConfig {
                mock_if_missing: false,
                ..ModelConfig::default()
            },
            &store,
        )
        .await
        .expect("stored gateway");
        assert_eq!(
            bootstrap
                .record
                .config
                .provider("opencode-go")
                .expect("provider")
                .base_url,
            sbot_model::registry::OPENCODE_GO_BASE_URL
        );

        let stored = store
            .get_app_setting(MODEL_GATEWAY_SETTING_KEY)
            .await
            .expect("read setting")
            .expect("setting");
        let provider = &stored["config"]["providers"][0];
        assert_eq!(
            provider["base_url"],
            sbot_model::registry::OPENCODE_GO_BASE_URL
        );
        assert_eq!(provider["session_header"], "x-opencode-session");
        assert!(
            provider["user_agent"]
                .as_str()
                .is_some_and(|value| value.starts_with("sbot/")),
            "user agent must be persisted: {provider}"
        );
    }

    #[tokio::test]
    async fn mock_mode_can_load_the_stored_record_for_the_ui() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = Store::open(dir.path().join("ui.db")).expect("store");

        let mut config = GatewayConfig::default();
        config.default_model = Some("opencode-go/deepseek-v4.1-flash".to_owned());
        config
            .providers
            .push(ProviderConfig::preset("opencode-go").expect("go preset"));
        let mut record = ModelGatewayRecord::new(config);
        record.set_credential("opencode-go", "sk-local-test");
        store
            .set_app_setting(
                MODEL_GATEWAY_SETTING_KEY,
                serde_json::to_value(&record).expect("record json"),
            )
            .await
            .expect("persist record");

        let loaded = load_gateway_record(&store).await;
        assert_eq!(loaded.config.providers.len(), 1);
        assert_eq!(loaded.credential("opencode-go"), Some("sk-local-test"));
    }
}
