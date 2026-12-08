//! Shared HTTP helpers for provider adapters.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use reqwest::Response;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, RETRY_AFTER, USER_AGENT};

use crate::config::{AuthKind, ConfigError};
use crate::error::{ModelError, http_error, sanitize_error_text};

/// Attach provider-configured compatibility headers.
///
/// `session_header` receives the conversation id (falling back to a stable
/// per-process id) on text requests; `user_agent` overrides the client
/// identity. Both are opt-in per provider, so unconfigured providers keep
/// their original headers.
pub(crate) fn with_provider_headers(
    mut request: reqwest::RequestBuilder,
    headers: &HeaderMap,
    session_header: Option<&str>,
    user_agent: Option<&str>,
    session_id: Option<&str>,
    provider_id: &str,
    include_session: bool,
) -> reqwest::RequestBuilder {
    if let Some(agent) = user_agent.filter(|value| !value.trim().is_empty())
        && !headers.contains_key(USER_AGENT)
    {
        request = request.header(USER_AGENT, agent);
    }
    if !include_session {
        return request;
    }
    let Some(name) = session_header.filter(|value| !value.trim().is_empty()) else {
        return request;
    };
    if headers.contains_key(name) {
        return request;
    }
    let session_id = match session_id.filter(|id| !id.trim().is_empty()) {
        Some(id) => id.to_owned(),
        None => default_session_id(provider_id),
    };
    request.header(name, session_id)
}

/// Stable per-process session id used when a caller has no conversation id.
fn default_session_id(provider_id: &str) -> String {
    static EPOCH: OnceLock<u128> = OnceLock::new();
    let epoch = EPOCH.get_or_init(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    });
    format!("sbot-{}-{epoch:x}-{provider_id}", std::process::id())
}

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
