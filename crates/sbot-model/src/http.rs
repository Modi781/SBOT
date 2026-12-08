//! Shared HTTP helpers for provider adapters.

use std::collections::BTreeMap;

use reqwest::Response;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, RETRY_AFTER};

use crate::config::{AuthKind, ConfigError};
use crate::error::{ModelError, http_error, sanitize_error_text};

/// Append a path to a base URL without duplicating slashes.
pub(crate) fn join_url(base_url: &str, path: &str) -> String {
    format!(
        "{}/{}",
        base_url.trim_end_matches('/'),
        path.trim_start_matches('/')
    )
}

/// Apply the configured authentication scheme to an outgoing request.
pub(crate) fn with_auth(
    mut request: reqwest::RequestBuilder,
    auth: AuthKind,
    api_key: Option<&str>,
) -> reqwest::RequestBuilder {
    match auth {
        AuthKind::Bearer => {
            if let Some(key) = api_key {
                request = request.bearer_auth(key);
            }
        }
        AuthKind::XApiKey => {
            if let Some(key) = api_key {
                request = request.header("x-api-key", key);
            }
        }
        AuthKind::None => {}
    }
    request
}

pub(crate) fn header_map_from(
    headers: &BTreeMap<String, String>,
) -> Result<HeaderMap, ConfigError> {
    let mut map = HeaderMap::new();
    for (name, value) in headers {
        let header_name = HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| ConfigError::Invalid(format!("invalid header name: {name}")))?;
        let header_value = HeaderValue::from_str(value)
            .map_err(|_| ConfigError::Invalid(format!("invalid value for header '{name}'")))?;
        map.insert(header_name, header_value);
    }
    Ok(map)
}

pub(crate) fn network_error(error: reqwest::Error, secret: Option<&str>) -> ModelError {
    let message = if error.is_timeout() {
        "request timed out".to_owned()
    } else if error.is_connect() {
        format!(
            "connection failed: {}",
            sanitize_error_text(&error.to_string(), secret)
        )
    } else {
        sanitize_error_text(&error.to_string(), secret)
    };
    ModelError::Network { message }
}

pub(crate) fn retry_after_ms(headers: &HeaderMap) -> Option<u64> {
    let value = headers.get(RETRY_AFTER)?.to_str().ok()?.trim();
    value
        .parse::<u64>()
        .ok()
        .map(|seconds| seconds.saturating_mul(1_000))
}

/// Return the response for 2xx statuses, otherwise map the body to a
/// [`ModelError`] with the secret scrubbed.
pub(crate) async fn ensure_success(
    response: Response,
    secret: Option<&str>,
) -> Result<Response, ModelError> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let retry_after = retry_after_ms(response.headers());
    let body = response.text().await.unwrap_or_default();
    Err(http_error(status.as_u16(), &body, retry_after, secret))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_urls_without_double_slashes() {
        assert_eq!(
            join_url("https://api.test/v1/", "/chat/completions"),
            "https://api.test/v1/chat/completions"
        );
        assert_eq!(
            join_url("https://api.test", "v1/messages"),
            "https://api.test/v1/messages"
        );
    }

    #[test]
    fn rejects_invalid_header_names_without_echoing_values() {
        let mut headers = BTreeMap::new();
        headers.insert("bad header".to_owned(), "secret-value".to_owned());
        let error = header_map_from(&headers).expect_err("invalid header");
        assert!(!error.to_string().contains("secret-value"));
    }
}
