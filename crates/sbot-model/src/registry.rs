//! Persisted model gateway document.
//!
//! The runtime gateway only needs [`crate::GatewayConfig`]. Local settings also
//! carry plaintext API keys so the desktop UI can save and reuse a provider
//! without an operating-system keychain. Keys stay in this record, are never
//! serialized by [`crate::ProviderConfig`], and are never rendered by `Debug`
//! or protocol views.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::config::{AuthKind, ConfigError, GatewayConfig, ProviderConfig};
use crate::gateway::Gateway;
use crate::types::Role;

/// `app_settings` key holding the global model gateway document.
pub const MODEL_GATEWAY_SETTING_KEY: &str = "model.gateway";

/// Current persisted document version.
pub const MODEL_GATEWAY_VERSION: u32 = 1;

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
