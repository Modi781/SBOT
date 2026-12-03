//! Model gateway bootstrap.
//!
//! A fresh install has no API keys. In that case the daemon must still start
//! and run the demo/offline loop, so we register a deterministic mock provider
//! under `mock/echo`. When a provider config or any P0 API key exists we build
//! the real gateway and only fall back to mock when explicitly allowed.

use std::sync::Arc;

use sbot_model::{Capabilities, Gateway, GatewayConfig, MockProvider, ModelSpec, Role};

use crate::config::ModelConfig;

#[derive(Debug, Clone)]
pub struct ModelBootstrap {
    pub gateway: Arc<Gateway>,
    pub model: String,
    pub mock: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum ModelBootstrapError {
    #[error("model gateway config error: {0}")]
    Config(String),
    #[error("no provider API key configured; set a key or enable mock_if_missing")]
    NoProvider,
}

pub fn build_gateway(config: &ModelConfig) -> Result<ModelBootstrap, ModelBootstrapError> {
    let configured_path = config
        .config_path
        .clone()
        .or_else(|| std::env::var("SBOT_CONFIG").ok().map(Into::into));

    let mut real_config = match configured_path {
        Some(path) => Some(
            GatewayConfig::from_path(&path)
                .map_err(|err| ModelBootstrapError::Config(format!("{}: {err}", path.display())))?,
        ),
        None => None,
    };

    if real_config.is_none() {
        let defaults = GatewayConfig::defaults();
        if defaults
            .providers
            .iter()
            .any(|provider| provider.resolved_api_key().is_some())
        {
            real_config = Some(defaults);
        }
    }

    match real_config {
        Some(mut cfg) => {
            if config.default_model != "mock/echo" {
                cfg.default_model = Some(config.default_model.clone());
            }
            if let Some(router) = &config.router_model {
                cfg.roles.insert("router".to_owned(), router.clone());
            }
            if let Some(worker) = &config.worker_model {
                cfg.roles.insert("worker".to_owned(), worker.clone());
            }
            if let Some(utility) = &config.utility_model {
                cfg.roles.insert("utility".to_owned(), utility.clone());
            }
            let gateway =
                Gateway::new(cfg).map_err(|err| ModelBootstrapError::Config(err.to_string()))?;
            let model = gateway
                .default_model()
                .unwrap_or(&config.default_model)
                .to_owned();
            Ok(ModelBootstrap {
                gateway: Arc::new(gateway),
                model,
                mock: false,
            })
        }
        None if config.mock_if_missing => Ok(mock_bootstrap()),
        None => Err(ModelBootstrapError::NoProvider),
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
        },
    );
    gateway.set_default_model("mock/echo");
    gateway.set_role_model(Role::Worker, "mock/echo");
    gateway.set_role_model(Role::Router, "mock/echo");
    gateway.set_role_model(Role::Utility, "mock/echo");
    ModelBootstrap {
        gateway: Arc::new(gateway),
        model: "mock/echo".to_owned(),
        mock: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mock_gateway_resolves_worker_and_default() {
        let boot = mock_bootstrap();
        assert!(boot.mock);
        assert_eq!(boot.model, "mock/echo");
        assert!(boot.gateway.resolve("worker").is_ok());
        assert!(boot.gateway.resolve("mock/echo").is_ok());
    }

    #[test]
    fn missing_provider_can_fail_closed() {
        let config = ModelConfig {
            config_path: None,
            default_model: "mock/echo".to_owned(),
            mock_if_missing: false,
            ..Default::default()
        };
        // No keys are expected in the test environment; this asserts the
        // fail-closed path without mutating process env.
        if std::env::var("OPENCODE_API_KEY").is_err()
            && std::env::var("DEEPSEEK_API_KEY").is_err()
            && std::env::var("OPENAI_API_KEY").is_err()
            && std::env::var("ANTHROPIC_API_KEY").is_err()
            && std::env::var("GEMINI_API_KEY").is_err()
        {
            assert!(matches!(
                build_gateway(&config),
                Err(ModelBootstrapError::NoProvider)
            ));
        }
    }
}
