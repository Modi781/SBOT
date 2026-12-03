//! Model/provider errors with stable codes and retry classification.

use serde_json::Value;
use thiserror::Error;

/// Error returned by provider adapters and the model gateway.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ModelError {
    #[error("model rate limited: {message}")]
    RateLimited {
        message: String,
        retry_after_ms: Option<u64>,
    },
    #[error("model server error ({status}): {message}")]
    Server { status: u16, message: String },
    #[error("model authentication failed: {message}")]
    Auth { message: String },
    #[error("invalid model request: {message}")]
    InvalidRequest { message: String },
    #[error("unsupported model capability: {message}")]
    Unsupported { message: String },
    #[error("model network error: {message}")]
    Network { message: String },
    #[error("failed to parse model response: {message}")]
    Parse { message: String },
}

impl ModelError {
    /// Stable machine-readable code. Safe to log and expose in protocol errors.
    pub fn code(&self) -> &'static str {
        match self {
            Self::RateLimited { .. } => "model_rate_limited",
            Self::Server { .. } => "model_server_error",
            Self::Auth { .. } => "model_auth_error",
            Self::InvalidRequest { .. } => "model_invalid_request",
            Self::Unsupported { .. } => "model_unsupported",
            Self::Network { .. } => "model_network_error",
            Self::Parse { .. } => "model_parse_error",
        }
    }

    /// Whether a retry (or fallback) may succeed without changing the request.
    pub fn is_retryable(&self) -> bool {
        matches!(
            self,
            Self::RateLimited { .. } | Self::Server { .. } | Self::Network { .. }
        )
    }

    /// Backoff hint supplied by the provider, in milliseconds.
    pub fn retry_after_ms(&self) -> Option<u64> {
        match self {
            Self::RateLimited { retry_after_ms, .. } => *retry_after_ms,
            _ => None,
        }
    }

    pub fn network(message: impl Into<String>) -> Self {
        Self::Network {
            message: message.into(),
        }
    }

    pub fn parse(message: impl Into<String>) -> Self {
        Self::Parse {
            message: message.into(),
        }
    }

    pub fn invalid_request(message: impl Into<String>) -> Self {
        Self::InvalidRequest {
            message: message.into(),
        }
    }

    pub fn unsupported(message: impl Into<String>) -> Self {
        Self::Unsupported {
            message: message.into(),
        }
    }
}

/// Build an error from a non-success HTTP response.
///
/// `secret` is scrubbed from the body so credentials can never surface in an
/// error message or log line.
pub(crate) fn http_error(
    status: u16,
    body: &str,
    retry_after_ms: Option<u64>,
    secret: Option<&str>,
) -> ModelError {
    let detail = error_detail(body, secret);
    let message = if detail.is_empty() {
        format!("HTTP {status}")
    } else {
        format!("HTTP {status}: {detail}")
    };
    match status {
        429 => ModelError::RateLimited {
            message,
            retry_after_ms,
        },
        401 | 403 => ModelError::Auth { message },
        s if (500..600).contains(&s) => ModelError::Server { status: s, message },
        s if (400..500).contains(&s) => ModelError::InvalidRequest { message },
        _ => ModelError::Server { status, message },
    }
}

fn error_detail(body: &str, secret: Option<&str>) -> String {
    let parsed = serde_json::from_str::<Value>(body).ok();
    let message = parsed
        .as_ref()
        .and_then(|value| {
            value
                .pointer("/error/message")
                .or_else(|| value.get("message"))
                .and_then(Value::as_str)
        })
        .map(str::to_owned)
        .unwrap_or_else(|| body.to_owned());

    let mut message = sanitize_error_text(&message, secret);
    if message.chars().count() > 512 {
        message = message.chars().take(512).collect::<String>();
        message.push_str("...");
    }
    message
}

/// Remove a known secret value and collapse whitespace for safe logging.
pub(crate) fn sanitize_error_text(text: &str, secret: Option<&str>) -> String {
    let mut text = text.to_owned();
    if let Some(secret) = secret.filter(|secret| !secret.is_empty()) {
        text = text.replace(secret, "<redacted>");
    }
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifications_and_codes_are_stable() {
        let rate = ModelError::RateLimited {
            message: "slow down".into(),
            retry_after_ms: Some(1500),
        };
        assert!(rate.is_retryable());
        assert_eq!(rate.code(), "model_rate_limited");
        assert_eq!(rate.retry_after_ms(), Some(1500));

        let auth = ModelError::Auth {
            message: "bad key".into(),
        };
        assert!(!auth.is_retryable());
        assert_eq!(auth.code(), "model_auth_error");

        assert!(!ModelError::invalid_request("bad").is_retryable());
        assert!(!ModelError::unsupported("bad").is_retryable());
        assert!(!ModelError::parse("bad").is_retryable());
        assert!(ModelError::network("down").is_retryable());
        assert!(
            ModelError::Server {
                status: 503,
                message: "unavailable".into()
            }
            .is_retryable()
        );
    }

    #[test]
    fn http_error_maps_statuses_and_redacts_secret() {
        let err = http_error(
            429,
            r#"{"error":{"message":"use sk-secret"}}"#,
            Some(900),
            Some("sk-secret"),
        );
        assert!(matches!(
            err,
            ModelError::RateLimited {
                retry_after_ms: Some(900),
                ..
            }
        ));
        assert_eq!(
            err.to_string(),
            "model rate limited: HTTP 429: use <redacted>"
        );

        assert!(matches!(
            http_error(401, "", None, None),
            ModelError::Auth { .. }
        ));
        assert!(matches!(
            http_error(503, "oops", None, None),
            ModelError::Server { status: 503, .. }
        ));
        assert!(matches!(
            http_error(400, "bad", None, None),
            ModelError::InvalidRequest { .. }
        ));
    }
}
