//! Error type shared by the HTTP and WebSocket client transports.

use sbot_protocol::{RpcError, app_codes};
use serde_json::Value;
use thiserror::Error;

/// Errors returned by [`crate::SbotClient`] and [`crate::EventStream`].
#[derive(Debug, Error)]
pub enum ClientError {
    /// Transport-level HTTP failure.
    ///
    /// `status` is `None` for connection/DNS/TLS failures and `Some` for a
    /// non-success HTTP response.
    #[error("http error (status {status:?}): {message}")]
    Http {
        /// HTTP status code, when a response was received.
        status: Option<u16>,
        /// Human-readable description; never contains credentials.
        message: String,
    },

    /// JSON-RPC error returned by the server.
    #[error("rpc error {code}: {message}")]
    Rpc {
        /// Numeric JSON-RPC or application error code.
        code: i64,
        /// Error message.
        message: String,
        /// Optional structured error payload.
        data: Option<Value>,
    },

    /// Malformed or unexpected protocol data.
    #[error("protocol error: {0}")]
    Protocol(String),

    /// WebSocket transport failure or remote close.
    #[error("websocket error: {0}")]
    WebSocket(String),

    /// The request exceeded the configured timeout.
    #[error("request timed out")]
    Timeout,

    /// Invalid client configuration or a local setup failure.
    #[error("configuration error: {0}")]
    Config(String),
}

impl ClientError {
    /// Whether the operation may succeed if retried.
    ///
    /// Connection failures, timeouts, HTTP 408/429, HTTP 5xx, and the
    /// documented rate-limit/internal application error codes are retryable.
    pub fn is_retryable(&self) -> bool {
        match self {
            Self::Http { status: None, .. } | Self::Timeout | Self::WebSocket(_) => true,
            Self::Http {
                status: Some(status),
                ..
            } => matches!(*status, 408 | 429) || (500..=599).contains(status),
            Self::Rpc { code, .. } => {
                *code == app_codes::RATE_LIMITED
                    || *code == app_codes::INTERNAL
                    || (42900..43000).contains(code)
                    || (50000..50100).contains(code)
            }
            Self::Protocol(_) | Self::Config(_) => false,
        }
    }
}

impl From<RpcError> for ClientError {
    fn from(error: RpcError) -> Self {
        Self::Rpc {
            code: error.code,
            message: error.message,
            data: error.data,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn maps_rpc_error_fixture() {
        let rpc = RpcError::new(app_codes::POLICY_DENIED, "policy_denied")
            .with_data(json!({"rule": "deny-prod-shell", "risk": "R3"}));
        let error = ClientError::from(rpc);
        match error {
            ClientError::Rpc {
                code,
                message,
                data,
            } => {
                assert_eq!(code, 40301);
                assert_eq!(message, "policy_denied");
                assert_eq!(data.unwrap()["rule"], "deny-prod-shell");
            }
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    #[test]
    fn classifies_retryable_errors() {
        let network = ClientError::Http {
            status: None,
            message: "connection refused".into(),
        };
        assert!(network.is_retryable());

        for status in [408, 429, 500, 503, 599] {
            assert!(
                ClientError::Http {
                    status: Some(status),
                    message: String::new(),
                }
                .is_retryable(),
                "status {status} should be retryable"
            );
        }

        for status in [400, 401, 403, 404, 409, 422] {
            assert!(
                !ClientError::Http {
                    status: Some(status),
                    message: String::new(),
                }
                .is_retryable(),
                "status {status} should not be retryable"
            );
        }

        assert!(ClientError::Timeout.is_retryable());
        assert!(ClientError::WebSocket("closed".into()).is_retryable());
        assert!(
            ClientError::Rpc {
                code: app_codes::RATE_LIMITED,
                message: "slow down".into(),
                data: None,
            }
            .is_retryable()
        );
        assert!(
            !ClientError::Rpc {
                code: app_codes::POLICY_DENIED,
                message: "denied".into(),
                data: None,
            }
            .is_retryable()
        );
        assert!(!ClientError::Protocol("bad".into()).is_retryable());
        assert!(!ClientError::Config("bad".into()).is_retryable());
    }
}
