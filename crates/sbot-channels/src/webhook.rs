//! HMAC-verified generic webhook ingress.
//!
//! The webhook surface is ingress-only. Requests are authenticated with
//! HMAC-SHA256 over `timestamp.nonce.body`; the signed timestamp must fall
//! inside a configurable replay window and every nonce may be used once.
//! Verification happens before JSON normalization so unauthenticated bodies
//! never reach the domain layer.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Mutex, MutexGuard};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use http::HeaderMap;
use sbot_domain::{Attachment, ChannelKind};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::Sha256;
use subtle::ConstantTimeEq;

use crate::types::{
    ChannelAdapter, ChannelError, ChannelHealth, OutboundMessage, SendReceipt, SourceEvent,
};

pub const HEADER_TIMESTAMP: &str = "x-sbot-timestamp";
pub const HEADER_NONCE: &str = "x-sbot-nonce";
pub const HEADER_SIGNATURE: &str = "x-sbot-signature";

/// Default replay window in seconds (5 minutes).
pub const DEFAULT_MAX_AGE_SECS: i64 = 300;

type HmacSha256 = Hmac<Sha256>;

/// Webhook verification settings.
#[derive(Clone)]
pub struct WebhookConfig {
    /// Shared HMAC secret. Never logged.
    pub secret: String,
    /// Maximum accepted clock skew in seconds.
    pub max_age_secs: i64,
    pub name: String,
}

impl WebhookConfig {
    pub fn new(secret: impl Into<String>) -> Self {
        Self {
            secret: secret.into(),
            max_age_secs: DEFAULT_MAX_AGE_SECS,
            name: "webhook".to_owned(),
        }
    }

    pub fn with_max_age_secs(mut self, max_age_secs: i64) -> Self {
        self.max_age_secs = max_age_secs;
        self
    }

    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }
}

impl fmt::Debug for WebhookConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebhookConfig")
            .field("secret", &"<redacted>")
            .field("max_age_secs", &self.max_age_secs)
            .field("name", &self.name)
            .finish()
    }
}

/// Ingress adapter that verifies signed webhook callbacks.
pub struct WebhookAdapter {
    config: WebhookConfig,
    /// Nonce -> first-seen time. Pruned on every accepted request.
    nonces: Mutex<HashMap<String, DateTime<Utc>>>,
}

impl WebhookAdapter {
    pub fn new(config: WebhookConfig) -> Result<Self, ChannelError> {
        if config.secret.trim().is_empty() {
            return Err(ChannelError::Config(
                "webhook HMAC secret must not be empty".to_owned(),
            ));
        }
        if config.max_age_secs <= 0 {
            return Err(ChannelError::Config(
                "webhook max_age_secs must be positive".to_owned(),
            ));
        }
        if config.name.trim().is_empty() {
            return Err(ChannelError::Config(
                "webhook adapter name must not be empty".to_owned(),
            ));
        }
        Ok(Self {
            config,
            nonces: Mutex::new(HashMap::new()),
        })
    }

    pub fn max_age_secs(&self) -> i64 {
        self.config.max_age_secs
    }

    /// Canonical signature for outbound use (tests, simulators).
    pub fn sign(&self, timestamp: i64, nonce: &str, body: &[u8]) -> String {
        hex::encode(self.compute_signature(&timestamp.to_string(), nonce, body))
    }

    /// Verify headers and normalize the JSON body into a [`SourceEvent`].
    ///
    /// Header contract:
    /// - `x-sbot-timestamp`: Unix seconds
    /// - `x-sbot-nonce`: unique request nonce
    /// - `x-sbot-signature`: lowercase hex HMAC-SHA256, optional `sha256=` prefix
    pub fn verify_and_normalize(
        &self,
        headers: &HeaderMap,
        body: &[u8],
    ) -> Result<SourceEvent, ChannelError> {
        let timestamp = header_str(headers, HEADER_TIMESTAMP)?;
        let nonce = header_str(headers, HEADER_NONCE)?;
        let signature = header_str(headers, HEADER_SIGNATURE)?;

        let timestamp_secs: i64 = timestamp.parse().map_err(|_| {
            ChannelError::Signature("timestamp header must be Unix seconds".to_owned())
        })?;
        self.verify_signature(timestamp, nonce, signature, body)?;

        let now = Utc::now();
        let skew = (now.timestamp() as i128 - timestamp_secs as i128).unsigned_abs();
        if skew > self.config.max_age_secs as u128 {
            return Err(ChannelError::Stale(format!(
                "request timestamp is {skew}s outside the {}s replay window",
                self.config.max_age_secs
            )));
        }
        if nonce.trim().is_empty() {
            return Err(ChannelError::Signature(
                "nonce header must not be empty".to_owned(),
            ));
        }
        self.remember_nonce(nonce, now)?;

        let payload: WebhookPayload = serde_json::from_slice(body)
            .map_err(|error| ChannelError::Parse(format!("invalid webhook JSON: {error}")))?;
        payload.into_event()
    }

    fn compute_signature(&self, timestamp: &str, nonce: &str, body: &[u8]) -> Vec<u8> {
        let mut mac = HmacSha256::new_from_slice(self.config.secret.as_bytes())
            .expect("HMAC-SHA256 accepts keys of any length");
        mac.update(timestamp.as_bytes());
        mac.update(b".");
        mac.update(nonce.as_bytes());
        mac.update(b".");
        mac.update(body);
        mac.finalize().into_bytes().to_vec()
    }

    fn verify_signature(
        &self,
        timestamp: &str,
        nonce: &str,
        signature: &str,
        body: &[u8],
    ) -> Result<(), ChannelError> {
        let signature = signature.trim();
        let signature = signature
            .strip_prefix("sha256=")
            .or_else(|| signature.strip_prefix("SHA256="))
            .unwrap_or(signature);
        let supplied = hex::decode(signature)
            .map_err(|_| ChannelError::Signature("signature header is not valid hex".to_owned()))?;
        let expected = self.compute_signature(timestamp, nonce, body);
        if supplied.len() != expected.len()
            || expected.as_slice().ct_eq(supplied.as_slice()).unwrap_u8() != 1
        {
            return Err(ChannelError::Signature(
                "HMAC signature mismatch".to_owned(),
            ));
        }
        Ok(())
    }

    fn remember_nonce(&self, nonce: &str, now: DateTime<Utc>) -> Result<(), ChannelError> {
        let mut nonces = self.lock_nonces();
        nonces.retain(|_, seen| {
            now.signed_duration_since(*seen).num_seconds() <= self.config.max_age_secs
        });
        if nonces.contains_key(nonce) {
            return Err(ChannelError::Replay(format!(
                "nonce '{nonce}' has already been used"
            )));
        }
        nonces.insert(nonce.to_owned(), now);
        Ok(())
    }

    fn lock_nonces(&self) -> MutexGuard<'_, HashMap<String, DateTime<Utc>>> {
        self.nonces
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> Result<&'a str, ChannelError> {
    headers
        .get(name)
        .ok_or_else(|| ChannelError::Signature(format!("missing {name} header")))?
        .to_str()
        .map_err(|_| ChannelError::Signature(format!("{name} header is not valid ASCII")))
}

#[derive(Debug, Deserialize)]
struct WebhookPayload {
    external_id: String,
    thread_external_id: String,
    #[serde(default)]
    actor: Option<String>,
    #[serde(default)]
    text: String,
    #[serde(default)]
    attachments: Vec<Attachment>,
    #[serde(default = "empty_object")]
    metadata: Value,
    #[serde(default)]
    received_at: Option<DateTime<Utc>>,
}

fn empty_object() -> Value {
    json!({})
}

impl WebhookPayload {
    fn into_event(self) -> Result<SourceEvent, ChannelError> {
        let event = SourceEvent {
            external_id: self.external_id,
            thread_external_id: self.thread_external_id,
            actor: self.actor.filter(|actor| !actor.trim().is_empty()),
            text: self.text,
            attachments: self.attachments,
            metadata: self.metadata,
            received_at: self.received_at.unwrap_or_else(Utc::now),
        };
        event.validate()?;
        Ok(event)
    }
}

#[async_trait]
impl ChannelAdapter for WebhookAdapter {
    fn kind(&self) -> ChannelKind {
        ChannelKind::Webhook
    }

    fn name(&self) -> &str {
        &self.config.name
    }

    async fn send(&self, _message: OutboundMessage) -> Result<SendReceipt, ChannelError> {
        Err(ChannelError::Unsupported(
            "webhook adapter is ingress-only".to_owned(),
        ))
    }

    async fn health(&self) -> ChannelHealth {
        ChannelHealth::healthy(format!(
            "HMAC verification configured ({}s replay window)",
            self.config.max_age_secs
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use http::HeaderValue;

    fn adapter() -> WebhookAdapter {
        WebhookAdapter::new(WebhookConfig::new("test-secret")).unwrap()
    }

    fn payload() -> Vec<u8> {
        serde_json::to_vec(&json!({
            "external_id": "evt_1",
            "thread_external_id": "room_1",
            "actor": "user_1",
            "text": "hello",
            "metadata": {"origin": "test"}
        }))
        .unwrap()
    }

    fn headers(adapter: &WebhookAdapter, body: &[u8], timestamp: i64, nonce: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(
            HEADER_TIMESTAMP,
            HeaderValue::from_str(&timestamp.to_string()).unwrap(),
        );
        headers.insert(HEADER_NONCE, HeaderValue::from_str(nonce).unwrap());
        headers.insert(
            HEADER_SIGNATURE,
            HeaderValue::from_str(&adapter.sign(timestamp, nonce, body)).unwrap(),
        );
        headers
    }

    #[test]
    fn accepts_valid_signature_and_normalizes_body() {
        let adapter = adapter();
        let body = payload();
        let now = Utc::now().timestamp();
        let event = adapter
            .verify_and_normalize(&headers(&adapter, &body, now, "nonce-1"), &body)
            .unwrap();
        assert_eq!(event.external_id, "evt_1");
        assert_eq!(event.thread_external_id, "room_1");
        assert_eq!(event.actor.as_deref(), Some("user_1"));
        assert_eq!(event.text, "hello");
        assert_eq!(event.metadata["origin"], "test");
    }

    #[test]
    fn rejects_invalid_signature() {
        let adapter = adapter();
        let body = payload();
        let now = Utc::now().timestamp();
        let mut headers = headers(&adapter, &body, now, "nonce-bad");
        let mut signature = adapter.sign(now, "nonce-bad", &body).into_bytes();
        signature[0] = if signature[0] == b'a' { b'b' } else { b'a' };
        headers.insert(
            HEADER_SIGNATURE,
            HeaderValue::from_bytes(&signature).unwrap(),
        );
        assert!(matches!(
            adapter.verify_and_normalize(&headers, &body),
            Err(ChannelError::Signature(_))
        ));
    }

    #[test]
    fn rejects_stale_timestamp() {
        let adapter = adapter();
        let body = payload();
        let stale = Utc::now().timestamp() - adapter.max_age_secs() - 1;
        let headers = headers(&adapter, &body, stale, "nonce-stale");
        assert!(matches!(
            adapter.verify_and_normalize(&headers, &body),
            Err(ChannelError::Stale(_))
        ));
    }

    #[test]
    fn rejects_replayed_nonce() {
        let adapter = adapter();
        let body = payload();
        let now = Utc::now().timestamp();
        let headers = headers(&adapter, &body, now, "nonce-replay");
        assert!(adapter.verify_and_normalize(&headers, &body).is_ok());
        assert!(matches!(
            adapter.verify_and_normalize(&headers, &body),
            Err(ChannelError::Replay(_))
        ));
    }

    #[test]
    fn rejects_missing_headers_and_bad_json() {
        let adapter = adapter();
        let body = payload();
        assert!(matches!(
            adapter.verify_and_normalize(&HeaderMap::new(), &body),
            Err(ChannelError::Signature(_))
        ));

        let malformed = b"not json".to_vec();
        let now = Utc::now().timestamp();
        let headers = headers(&adapter, &malformed, now, "nonce-json");
        assert!(matches!(
            adapter.verify_and_normalize(&headers, &malformed),
            Err(ChannelError::Parse(_))
        ));
    }

    #[tokio::test]
    async fn webhook_is_ingress_only() {
        let adapter = adapter();
        assert_eq!(adapter.kind(), ChannelKind::Webhook);
        assert_eq!(adapter.name(), "webhook");
        assert!(adapter.health().await.ok);
        let message = OutboundMessage::new(sbot_domain::WorkspaceId::new(), "room", "hi");
        assert!(matches!(
            adapter.send(message).await,
            Err(ChannelError::Unsupported(_))
        ));
    }
}
