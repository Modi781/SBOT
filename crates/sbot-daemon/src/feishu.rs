//! Feishu long-connection ingress wiring.
//!
//! Starts only when `SBOT_FEISHU_APP_ID` and `SBOT_FEISHU_APP_SECRET` are set.
//! The connection forwards normalized events to the engine with
//! `source = "feishu_long"`; the engine's `external_id` dedup keeps it
//! compatible with the webhook ingress when both are configured.
//!
//! Logs contain counts, ids and categories only, never message bodies, tokens
//! or app secrets.

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use sbot_channels::SourceEvent;
use sbot_channels::feishu_long::{
    ENV_FEISHU_APP_ID, ENV_FEISHU_APP_SECRET, ENV_FEISHU_SELF_IDS, ENV_FEISHU_VERIFICATION_TOKEN,
    FeishuLongConnection, FeishuLongConnectionConfig,
};
use sbot_domain::ChannelKind;
use sbot_engine::{Engine, EngineApi, InboundEvent};

/// Start Feishu long-connection ingress when the environment is configured.
///
/// Returns `None` when the app id/secret are absent or the configuration is
/// invalid. The returned task exits when `cancel` fires.
pub fn spawn_feishu_long_connection(
    engine: Arc<Engine>,
    cancel: CancellationToken,
) -> Option<tokio::task::JoinHandle<()>> {
    let config = feishu_long_config_from(|key| std::env::var(key).ok())?;
    let connection = match FeishuLongConnection::new(config) {
        Ok(connection) => connection,
        Err(error) => {
            tracing::warn!(error = %error, "feishu long connection disabled: invalid settings");
            return None;
        }
    };
    tracing::info!(
        app_id = %connection.config().app_id,
        self_ids = connection.config().self_ids.len(),
        max_queue = connection.config().max_queue,
        "feishu long connection ingress starting"
    );

    Some(tokio::spawn(async move {
        let result = connection
            .run(
                move |event| {
                    let engine = engine.clone();
                    async move {
                        let message_id = event.external_id.clone();
                        let inbound = feishu_long_inbound(event);
                        match engine.submit_inbound(inbound).await {
                            Ok(outcome) if !outcome.accepted => {
                                tracing::debug!(
                                    message_id = %message_id,
                                    "feishu long inbound ignored"
                                );
                            }
                            Ok(_) => {}
                            Err(error) => {
                                tracing::warn!(
                                    code = error.code(),
                                    "feishu long inbound submit failed"
                                );
                            }
                        }
                    }
                },
                cancel.cancelled_owned(),
            )
            .await;
        if let Err(error) = result {
            tracing::warn!(error = %error, "feishu long connection task stopped");
        }
    }))
}

/// Read the long-connection environment; `None` disables the ingress.
fn feishu_long_config_from<G>(mut lookup: G) -> Option<FeishuLongConnectionConfig>
where
    G: FnMut(&str) -> Option<String>,
{
    let keys = [
        ENV_FEISHU_APP_ID,
        ENV_FEISHU_APP_SECRET,
        ENV_FEISHU_VERIFICATION_TOKEN,
        ENV_FEISHU_SELF_IDS,
    ];
    let mut values = HashMap::new();
    for key in keys {
        values.insert(key, lookup(key));
    }

    let app_id = values.get(ENV_FEISHU_APP_ID).cloned().flatten();
    let app_secret = values.get(ENV_FEISHU_APP_SECRET).cloned().flatten();
    let app_id_set = app_id
        .as_deref()
        .is_some_and(|value| !value.trim().is_empty());
    let secret_set = app_secret
        .as_deref()
        .is_some_and(|value| !value.trim().is_empty());
    if !app_id_set && !secret_set {
        tracing::debug!(
            "feishu long connection disabled: SBOT_FEISHU_APP_ID and SBOT_FEISHU_APP_SECRET are not set"
        );
        return None;
    }

    match FeishuLongConnectionConfig::from_lookup(|key| values.get(key).cloned().flatten()) {
        Ok(config) => Some(config),
        Err(error) => {
            tracing::warn!(error = %error, "feishu long connection disabled: invalid configuration");
            None
        }
    }
}

/// Map a normalized event into the engine's inbound contract.
fn feishu_long_inbound(event: SourceEvent) -> InboundEvent {
    let event_type = event
        .metadata
        .get("event_type")
        .and_then(Value::as_str)
        .unwrap_or("im.message.receive_v1")
        .to_owned();
    let message_id = event.external_id.clone();
    InboundEvent {
        workspace_id: None,
        channel: ChannelKind::Feishu,
        external_id: event.external_id,
        thread_external_id: event.thread_external_id,
        actor: event.actor,
        text: event.text,
        metadata: json!({
            "source": "feishu_long",
            "event_type": event_type,
            "message_id": message_id,
        }),
        trust: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lookup(vars: &[(&str, &str)]) -> impl FnMut(&str) -> Option<String> {
        let map: HashMap<String, String> = vars
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect();
        move |key| map.get(key).cloned()
    }

    #[test]
    fn missing_env_disables_the_long_connection() {
        assert!(feishu_long_config_from(|_| None).is_none());
    }

    #[test]
    fn partial_env_is_rejected_without_echoing_the_secret() {
        assert!(
            feishu_long_config_from(lookup(&[(ENV_FEISHU_APP_ID, "cli_app")])).is_none(),
            "app id without a secret must not start the connection"
        );
        assert!(
            feishu_long_config_from(lookup(&[(ENV_FEISHU_APP_SECRET, "app-secret")])).is_none()
        );
    }

    #[test]
    fn complete_env_builds_the_connection_config() {
        let config = feishu_long_config_from(lookup(&[
            (ENV_FEISHU_APP_ID, "cli_app"),
            (ENV_FEISHU_APP_SECRET, "app-secret"),
            (ENV_FEISHU_VERIFICATION_TOKEN, "verify-token"),
            (ENV_FEISHU_SELF_IDS, "ou_1, ou_2"),
        ]))
        .expect("complete environment must build a config");
        assert_eq!(config.app_id, "cli_app");
        assert_eq!(config.verification_token.as_deref(), Some("verify-token"));
        assert_eq!(config.self_ids, ["ou_1", "ou_2"]);
        assert!(config.validate().is_ok());
    }

    #[test]
    fn inbound_mapping_uses_feishu_long_metadata() {
        let mut event = SourceEvent::new("om_1", "oc_1", "hello");
        event.actor = Some("ou_user".to_owned());
        event.metadata = json!({ "event_type": "im.message.receive_v1" });

        let inbound = feishu_long_inbound(event);
        assert_eq!(inbound.channel, ChannelKind::Feishu);
        assert_eq!(inbound.external_id, "om_1");
        assert_eq!(inbound.thread_external_id, "oc_1");
        assert_eq!(inbound.actor.as_deref(), Some("ou_user"));
        assert_eq!(inbound.text, "hello");
        assert_eq!(inbound.metadata["source"], "feishu_long");
        assert_eq!(inbound.metadata["event_type"], "im.message.receive_v1");
        assert_eq!(inbound.metadata["message_id"], "om_1");
        assert!(inbound.workspace_id.is_none());
    }
}
