//! Persisted model gateway document.
//!
//! The runtime gateway only needs [`crate::GatewayConfig`]. Local settings also
//! carry plaintext API keys so the desktop UI can save and reuse a provider
//! without an operating-system keychain. Keys stay in this record, are never
//! serialized by [`crate::ProviderConfig`], and are never rendered by `Debug`
//! or protocol views.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::config::{
    AuthKind, ConfigError, GatewayConfig, OPENCODE_SESSION_HEADER, ProviderConfig, SBOT_USER_AGENT,
};
use crate::gateway::Gateway;
use crate::types::Role;

/// `app_settings` key holding the global model gateway document.
pub const MODEL_GATEWAY_SETTING_KEY: &str = "model.gateway";

/// Current persisted document version.
pub const MODEL_GATEWAY_VERSION: u32 = 1;

/// OpenCode Go subscription endpoint. Pay-as-you-go keys use a different URL,
/// and Go rejects text requests without `x-opencode-session`.
pub const OPENCODE_GO_BASE_URL: &str = "https://opencode.ai/inference/go/openai/v1";

/// Old preset URL, which serves pay-as-you-go keys rather than a Go plan.
const LEGACY_OPENCODE_GO_BASE_URL: &str = "https://opencode.ai/inference/openai/v1";

/// Known incorrect OpenCode Go endpoints seen in earlier builds.
const LEGACY_OPENCODE_GO_BASE_URLS: [&str; 3] = [
    LEGACY_OPENCODE_GO_BASE_URL,
    "https://opencode.ai/zen/go/v1",
    "https://opencode.ai/inference/go/v1",
];

/// Free chat models only work inside OpenCode; external harnesses receive 403.
const LEGACY_OPENCODE_GO_FREE_MODEL: &str = "minimax-m3.1-flash-free";

/// Paid replacement for the old free preset model.
const OPENCODE_GO_UTILITY_MODEL: &str = "minimax-m3.1-flash";

/// Where a provider's API key comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeySource {
    /// Stored in this document's `credentials` map.
    Local,
    /// Read from the process environment through `api_key_env`.
    Env(String),
    /// Inline key from a legacy provider file (runtime only).
    Config,
    /// No key source configured.
    None,
}

/// Global model gateway document: routing plus local credentials.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ModelGatewayRecord {
    pub version: u32,
    pub config: GatewayConfig,
    /// Plaintext local API keys keyed by provider id.
    ///
    /// Kept separate from [`ProviderConfig`] so provider serialization and
    /// `Debug` stay secret-free.
    pub credentials: BTreeMap<String, String>,
}

impl ModelGatewayRecord {
    pub fn new(config: GatewayConfig) -> Self {
        Self {
            version: MODEL_GATEWAY_VERSION,
            config,
            credentials: BTreeMap::new(),
        }
    }

    /// Repair documents created from the old OpenCode Go preset.
    ///
    /// The old preset pointed at the pay-as-you-go URL and shipped a free
    /// model that external harnesses cannot call. Either one makes a Go
    /// subscription unusable, so the fix is applied as soon as a stored
    /// document is loaded. Returns `true` when anything changed.
    pub fn migrate(&mut self) -> bool {
        let mut changed = false;
        let mut renamed_providers = Vec::new();
        for provider in &mut self.config.providers {
            if !provider.is_opencode_go() {
                continue;
            }
            if LEGACY_OPENCODE_GO_BASE_URLS.contains(&provider.base_url.trim_end_matches('/')) {
                provider.base_url = OPENCODE_GO_BASE_URL.to_owned();
                changed = true;
            }
            if provider
                .session_header
                .as_deref()
                .is_none_or(|value| value.trim().is_empty())
            {
                provider.session_header = Some(OPENCODE_SESSION_HEADER.to_owned());
                changed = true;
            }
            if provider
                .user_agent
                .as_deref()
                .is_none_or(|value| value.trim().is_empty())
            {
                provider.user_agent = Some(SBOT_USER_AGENT.to_owned());
                changed = true;
            }
            let mut index = 0;
            while index < provider.models.len() {
                if provider.models[index].id != LEGACY_OPENCODE_GO_FREE_MODEL {
                    index += 1;
                    continue;
                }
                renamed_providers.push(provider.id.clone());
                changed = true;
                // A paid model may already be configured; drop the free
                // duplicate instead of producing two models with one id.
                if provider
                    .models
                    .iter()
                    .enumerate()
                    .any(|(other, model)| other != index && model.id == OPENCODE_GO_UTILITY_MODEL)
                {
                    provider.models.remove(index);
                } else {
                    provider.models[index].id = OPENCODE_GO_UTILITY_MODEL.to_owned();
                    provider.models[index].display_name = "MiniMax M3.1 Flash".to_owned();
                    index += 1;
                }
            }
        }
        for provider_id in renamed_providers {
            let legacy = format!("{provider_id}/{LEGACY_OPENCODE_GO_FREE_MODEL}");
            let replacement = format!("{provider_id}/{OPENCODE_GO_UTILITY_MODEL}");
            for value in self.config.roles.values_mut() {
                if value == &legacy {
                    *value = replacement.clone();
                }
            }
            if self.config.default_model.as_deref() == Some(legacy.as_str()) {
                self.config.default_model = Some(replacement.clone());
            }
            for chain in self.config.fallbacks.values_mut() {
                for entry in chain {
                    if entry == &legacy {
                        *entry = replacement.clone();
                    }
                }
            }
        }
        changed
    }

    /// Local key for one provider, if configured and non-empty.
    pub fn credential(&self, provider_id: &str) -> Option<&str> {
        self.credentials
            .get(provider_id)
            .map(String::as_str)
            .filter(|key| !key.trim().is_empty())
    }

    pub fn key_source(&self, provider: &ProviderConfig) -> KeySource {
        if self.credential(&provider.id).is_some() {
            return KeySource::Local;
        }
        if let Some(name) = provider
            .api_key_env
            .as_deref()
            .filter(|name| !name.trim().is_empty())
        {
            return KeySource::Env(name.to_owned());
        }
        if provider.api_key.is_some() {
            return KeySource::Config;
        }
        KeySource::None
    }

    /// Clone the routing configuration with local credentials merged into the
    /// runtime-only `api_key` field.
    pub fn runtime_config(&self) -> GatewayConfig {
        let mut config = self.config.clone();
        for provider in &mut config.providers {
            if let Some(key) = self.credential(&provider.id) {
                provider.api_key = Some(key.to_owned());
            }
        }
        config
    }

    /// Replace the local key for a provider. An empty value removes it.
    pub fn set_credential(&mut self, provider_id: &str, key: &str) {
        let key = key.trim();
        if key.is_empty() {
            self.credentials.remove(provider_id);
        } else {
            self.credentials
                .insert(provider_id.to_owned(), key.to_owned());
        }
    }

    pub fn clear_credential(&mut self, provider_id: &str) {
        self.credentials.remove(provider_id);
    }

    /// Validate the document before it is persisted or installed.
    ///
    /// This is stricter than [`GatewayConfig::validate`]: enabled providers
    /// need at least one enabled model and a key source, and every configured
    /// role/default must resolve against the enabled runtime catalog.
    pub fn validate(&self) -> Result<(), ConfigError> {
        self.config.validate()?;
        if !self.credentials.is_empty() {
            for id in self.credentials.keys() {
                if self.config.provider(id).is_none() {
                    return Err(ConfigError::Invalid(format!(
                        "credential references unknown provider '{id}'"
                    )));
                }
            }
        }

        for provider in &self.config.providers {
            if !provider.enabled {
                continue;
            }
            if !provider.models.iter().any(|model| model.enabled) {
                return Err(ConfigError::Invalid(format!(
                    "provider '{}' is enabled but has no enabled models",
                    provider.id
                )));
            }
            if provider.auth != AuthKind::None && self.key_source(provider) == KeySource::None {
                return Err(ConfigError::Invalid(format!(
                    "provider '{}' is enabled but has no API key source",
                    provider.id
                )));
            }
        }

        let runtime = self.runtime_config();
        let prepared = Gateway::prepare(runtime.clone())?;
        let gateway = Gateway::empty();
        gateway.install(prepared);

        for role in Role::ALL {
            if let Some(reference) = runtime.roles.get(role.as_str()) {
                gateway.resolve(reference).map_err(|error| {
                    ConfigError::Invalid(format!(
                        "role '{}' references an unavailable model: {error}",
                        role.as_str()
                    ))
                })?;
            }
        }
        if let Some(reference) = runtime.default_model.as_deref() {
            gateway.resolve(reference).map_err(|error| {
                ConfigError::Invalid(format!(
                    "default_model references an unavailable model: {error}"
                ))
            })?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{ModelSpec, Protocol};

    fn legacy_record() -> ModelGatewayRecord {
        let mut config = GatewayConfig::defaults();
        let provider = config
            .providers
            .iter_mut()
            .find(|provider| provider.id == "opencode-go")
            .expect("opencode-go preset");
        provider.base_url = LEGACY_OPENCODE_GO_BASE_URL.to_owned();
        provider.session_header = None;
        provider.user_agent = None;
        provider
            .models
            .retain(|model| model.id != OPENCODE_GO_UTILITY_MODEL);
        provider.models.push(ModelSpec {
            id: LEGACY_OPENCODE_GO_FREE_MODEL.to_owned(),
            display_name: "MiniMax M3.1 Flash (free)".to_owned(),
            enabled: true,
            ..ModelSpec::default()
        });
        config.roles.insert(
            "utility".to_owned(),
            format!("opencode-go/{LEGACY_OPENCODE_GO_FREE_MODEL}"),
        );
        config.default_model = Some(format!("opencode-go/{LEGACY_OPENCODE_GO_FREE_MODEL}"));
        ModelGatewayRecord::new(config)
    }

    #[test]
    fn migrates_the_legacy_opencode_go_preset() {
        let mut record = legacy_record();
        assert!(record.migrate());

        let provider = record.config.provider("opencode-go").expect("provider");
        assert_eq!(provider.base_url, OPENCODE_GO_BASE_URL);
        assert_eq!(
            provider.session_header.as_deref(),
            Some(OPENCODE_SESSION_HEADER)
        );
        assert_eq!(provider.user_agent.as_deref(), Some(SBOT_USER_AGENT));
        assert!(
            provider
                .models
                .iter()
                .any(|model| model.id == OPENCODE_GO_UTILITY_MODEL)
        );
        assert!(
            !provider
                .models
                .iter()
                .any(|model| model.id == LEGACY_OPENCODE_GO_FREE_MODEL)
        );
        assert_eq!(
            record.config.roles.get("utility").map(String::as_str),
            Some("opencode-go/minimax-m3.1-flash")
        );
        assert_eq!(
            record.config.default_model.as_deref(),
            Some("opencode-go/minimax-m3.1-flash")
        );
        assert!(!record.migrate(), "migration must be idempotent");
        record.validate().expect("migrated record validates");
    }

    #[test]
    fn normalizes_known_go_endpoints_by_id_or_template() {
        for url in LEGACY_OPENCODE_GO_BASE_URLS {
            let mut config = GatewayConfig::defaults();
            let provider = config
                .providers
                .iter_mut()
                .find(|provider| provider.id == "opencode-go")
                .expect("opencode-go preset");
            provider.base_url = url.to_owned();
            provider.template_id = None;

            let mut record = ModelGatewayRecord::new(config);
            assert!(record.migrate(), "legacy url must migrate: {url}");
            assert_eq!(
                record
                    .config
                    .provider("opencode-go")
                    .expect("provider")
                    .base_url,
                OPENCODE_GO_BASE_URL
            );
        }
    }

    #[test]
    fn migration_drops_a_free_model_when_the_paid_one_already_exists() {
        let mut record = legacy_record();
        record
            .config
            .providers
            .iter_mut()
            .find(|provider| provider.id == "opencode-go")
            .expect("provider")
            .models
            .push(ModelSpec {
                id: OPENCODE_GO_UTILITY_MODEL.to_owned(),
                display_name: "MiniMax M3.1 Flash".to_owned(),
                enabled: true,
                ..ModelSpec::default()
            });

        assert!(record.migrate());
        let provider = record.config.provider("opencode-go").expect("provider");
        assert_eq!(
            provider
                .models
                .iter()
                .filter(|model| model.id == OPENCODE_GO_UTILITY_MODEL)
                .count(),
            1
        );
        assert!(
            !provider
                .models
                .iter()
                .any(|model| model.id == LEGACY_OPENCODE_GO_FREE_MODEL)
        );
        record.validate().expect("migrated record validates");
    }

    #[test]
    fn leaves_custom_providers_on_the_pay_as_you_go_url() {
        let mut config = GatewayConfig::defaults();
        config.providers.push(ProviderConfig::new(
            "custom",
            Protocol::OpenAiChat,
            LEGACY_OPENCODE_GO_BASE_URL,
        ));

        let mut record = ModelGatewayRecord::new(config);
        assert!(!record.migrate());
        assert_eq!(
            record.config.provider("custom").expect("provider").base_url,
            LEGACY_OPENCODE_GO_BASE_URL
        );
    }
}
