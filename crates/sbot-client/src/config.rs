//! Client configuration and URL derivation.

use std::env;
use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

use sbot_domain::WorkspaceId;
use url::Url;

use crate::error::ClientError;

/// Default local daemon endpoint.
pub const DEFAULT_BASE_URL: &str = "http://127.0.0.1:8787";

/// Default request timeout.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);

/// Environment variable overriding the base URL.
pub const ENV_BASE_URL: &str = "SBOT_URL";

/// Environment variable supplying the bearer token.
pub const ENV_TOKEN: &str = "SBOT_TOKEN";

/// Environment variable selecting a local Unix-socket transport.
pub const ENV_UNIX_SOCKET: &str = "SBOT_UNIX_SOCKET";

/// Connection settings for [`crate::SbotClient`] and [`crate::EventStream`].
///
/// `base_url` is normalized (trailing slashes removed) when built. The
/// WebSocket endpoint is derived from it by swapping the scheme
/// (`http` -> `ws`, `https` -> `wss`) and appending `/ws` to the path.
#[derive(Clone, PartialEq, Eq)]
pub struct ClientConfig {
    /// HTTP base URL, e.g. `http://127.0.0.1:8787`.
    pub base_url: String,
    /// Optional bearer token sent on HTTP and WebSocket requests.
    pub token: Option<String>,
    /// Optional workspace selected for convenience / subscriptions.
    pub workspace_id: Option<WorkspaceId>,
    /// HTTP and WebSocket read timeout.
    pub timeout: Duration,
    /// When set, request/response RPC uses this Unix socket instead of HTTP.
    /// Streaming WebSocket subscriptions still use `base_url`.
    pub unix_socket: Option<PathBuf>,
}

impl ClientConfig {
    /// Build a configuration for `base_url` with default token/timeout.
    pub fn new(base_url: impl Into<String>) -> Result<Self, ClientError> {
        Self::builder().base_url(base_url).build()
    }

    /// Start a builder seeded with the defaults.
    pub fn builder() -> ClientConfigBuilder {
        ClientConfigBuilder::default()
    }

    /// Read configuration from the process environment.
    ///
    /// * `SBOT_URL` — base URL; defaults to [`DEFAULT_BASE_URL`].
    /// * `SBOT_TOKEN` — optional bearer token; empty values are ignored.
    pub fn from_env() -> Result<Self, ClientError> {
        Self::from_lookup(|key| env::var(key).ok())
    }

    fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Result<Self, ClientError> {
        let base_url = lookup(ENV_BASE_URL)
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_BASE_URL.to_owned());
        let token = lookup(ENV_TOKEN).filter(|value| !value.is_empty());
        let unix_socket = lookup(ENV_UNIX_SOCKET).filter(|value| !value.trim().is_empty());

        let mut builder = ClientConfigBuilder::default().base_url(base_url);
        builder.token = token;
        builder.unix_socket = unix_socket.map(PathBuf::from);
        builder.build()
    }

    /// JSON-RPC endpoint (`{base}/rpc`).
    pub fn rpc_url(&self) -> String {
        format!("{}/rpc", self.base_url.trim_end_matches('/'))
    }

    /// WebSocket endpoint (`{base with ws/wss scheme}/ws`) without credentials.
    pub fn ws_url(&self) -> String {
        let base = self.base_url.trim_end_matches('/');
        let Ok(mut url) = Url::parse(base) else {
            return format!("{base}/ws");
        };
        let scheme = if url.scheme() == "https" { "wss" } else { "ws" };
        if url.set_scheme(scheme).is_err() {
            return format!("{base}/ws");
        }
        url.set_query(None);
        url.set_fragment(None);
        let path = url.path().trim_end_matches('/').to_owned();
        url.set_path(&format!("{path}/ws"));
        url.to_string()
    }

    /// WebSocket endpoint with the bearer token appended as a query parameter.
    ///
    /// Browser WebSocket clients cannot set an `Authorization` header, so the
    /// token is carried in the URL for the remote console as well.
    pub fn ws_url_with_token(&self) -> Result<String, ClientError> {
        let ws_url = self.ws_url();
        let Some(token) = self.token.as_deref() else {
            return Ok(ws_url);
        };
        let mut url = Url::parse(&ws_url)
            .map_err(|_| ClientError::Config("derived websocket URL is invalid".into()))?;
        url.query_pairs_mut().append_pair("token", token);
        Ok(url.to_string())
    }
}

impl Default for ClientConfig {
    fn default() -> Self {
        Self {
            base_url: DEFAULT_BASE_URL.to_owned(),
            token: None,
            workspace_id: None,
            timeout: DEFAULT_TIMEOUT,
            unix_socket: None,
        }
    }
}

impl fmt::Debug for ClientConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClientConfig")
            .field("base_url", &self.base_url)
            .field("token", &self.token.as_ref().map(|_| "<redacted>"))
            .field("workspace_id", &self.workspace_id)
            .field("timeout", &self.timeout)
            .field("unix_socket", &self.unix_socket)
            .finish()
    }
}

/// Builder for [`ClientConfig`].
#[derive(Clone)]
pub struct ClientConfigBuilder {
    base_url: String,
    token: Option<String>,
    workspace_id: Option<WorkspaceId>,
    timeout: Duration,
    unix_socket: Option<PathBuf>,
}

impl Default for ClientConfigBuilder {
    fn default() -> Self {
        Self {
            base_url: DEFAULT_BASE_URL.to_owned(),
            token: None,
            workspace_id: None,
            timeout: DEFAULT_TIMEOUT,
            unix_socket: None,
        }
    }
}

impl ClientConfigBuilder {
    /// Override the HTTP base URL.
    pub fn base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into();
        self
    }

    /// Set the bearer token. An empty string clears the token.
    pub fn token(mut self, token: impl Into<String>) -> Self {
        let token = token.into();
        self.token = if token.is_empty() { None } else { Some(token) };
        self
    }

    /// Select the workspace used by subscriptions.
    pub fn workspace_id(mut self, workspace_id: WorkspaceId) -> Self {
        self.workspace_id = Some(workspace_id);
        self
    }

    /// Override the request timeout.
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Route request/response RPC through a local Unix socket.
    pub fn unix_socket(mut self, path: impl Into<PathBuf>) -> Self {
        self.unix_socket = Some(path.into());
        self
    }

    /// Validate and normalize the configuration.
    pub fn build(self) -> Result<ClientConfig, ClientError> {
        Ok(ClientConfig {
            base_url: normalize_base_url(&self.base_url)?,
            token: self.token,
            workspace_id: self.workspace_id,
            timeout: self.timeout,
            unix_socket: self.unix_socket,
        })
    }
}

impl fmt::Debug for ClientConfigBuilder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClientConfigBuilder")
            .field("base_url", &self.base_url)
            .field("token", &self.token.as_ref().map(|_| "<redacted>"))
            .field("workspace_id", &self.workspace_id)
            .field("timeout", &self.timeout)
            .field("unix_socket", &self.unix_socket)
            .finish()
    }
}

fn normalize_base_url(input: &str) -> Result<String, ClientError> {
    let input = input.trim();
    if input.is_empty() {
        return Err(ClientError::Config("base URL must not be empty".into()));
    }

    let mut url = Url::parse(input)
        .map_err(|error| ClientError::Config(format!("invalid base URL: {error}")))?;

    match url.scheme() {
        "http" | "https" => {}
        scheme => {
            return Err(ClientError::Config(format!(
                "unsupported base URL scheme `{scheme}`; expected http or https"
            )));
        }
    }

    if url.host_str().is_none() {
        return Err(ClientError::Config("base URL must include a host".into()));
    }

    if url.query().is_some() || url.fragment().is_some() {
        return Err(ClientError::Config(
            "base URL must not contain a query string or fragment".into(),
        ));
    }

    let path = url.path().trim_end_matches('/').to_owned();
    url.set_path(&path);

    let mut normalized = url.to_string();
    while normalized.ends_with('/') {
        normalized.pop();
    }
    Ok(normalized)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derives_urls_from_http_with_trailing_slash() {
        let config = ClientConfig::new("http://127.0.0.1:8787/").unwrap();
        assert_eq!(config.base_url, "http://127.0.0.1:8787");
        assert_eq!(config.rpc_url(), "http://127.0.0.1:8787/rpc");
        assert_eq!(config.ws_url(), "ws://127.0.0.1:8787/ws");
    }

    #[test]
    fn derives_wss_for_https() {
        let config = ClientConfig::new("https://sbot.example.com/").unwrap();
        assert_eq!(config.base_url, "https://sbot.example.com");
        assert_eq!(config.ws_url(), "wss://sbot.example.com/ws");
    }

    #[test]
    fn preserves_custom_base_path() {
        let config = ClientConfig::new("https://example.com/sbot/api///").unwrap();
        assert_eq!(config.base_url, "https://example.com/sbot/api");
        assert_eq!(config.rpc_url(), "https://example.com/sbot/api/rpc");
        assert_eq!(config.ws_url(), "wss://example.com/sbot/api/ws");
    }

    #[test]
    fn appends_token_to_websocket_query() {
        let config = ClientConfig::builder()
            .base_url("http://127.0.0.1:8787")
            .token("a b/c")
            .build()
            .unwrap();
        let ws_url = config.ws_url_with_token().unwrap();
        assert!(ws_url.starts_with("ws://127.0.0.1:8787/ws?"));
        assert!(ws_url.contains("token=a+b%2Fc"));
    }

    #[test]
    fn parses_environment_lookup_with_defaults() {
        let config = ClientConfig::from_lookup(|key| match key {
            "SBOT_URL" => Some("https://example.test/api/".into()),
            "SBOT_TOKEN" => Some("sekret".into()),
            _ => None,
        })
        .unwrap();
        assert_eq!(config.base_url, "https://example.test/api");
        assert_eq!(config.token.as_deref(), Some("sekret"));
        assert_eq!(config.ws_url(), "wss://example.test/api/ws");

        let defaults = ClientConfig::from_lookup(|key| match key {
            "SBOT_TOKEN" => Some(String::new()),
            _ => None,
        })
        .unwrap();
        assert_eq!(defaults.base_url, DEFAULT_BASE_URL);
        assert_eq!(defaults.token, None);
    }

    #[test]
    fn debug_redacts_the_token() {
        let config = ClientConfig::builder()
            .base_url("http://127.0.0.1:8787")
            .token("super-secret-token")
            .build()
            .unwrap();
        let rendered = format!("{config:?}");
        assert!(!rendered.contains("super-secret-token"));
        assert!(rendered.contains("<redacted>"));

        let builder = ClientConfig::builder().token("super-secret-token");
        let rendered = format!("{builder:?}");
        assert!(!rendered.contains("super-secret-token"));
    }

    #[test]
    fn rejects_unsupported_or_malformed_urls() {
        assert!(matches!(
            ClientConfig::new("ftp://example.com"),
            Err(ClientError::Config(_))
        ));
        assert!(matches!(
            ClientConfig::new("not a url"),
            Err(ClientError::Config(_))
        ));
        assert!(matches!(
            ClientConfig::new("http://example.com/api?x=1"),
            Err(ClientError::Config(_))
        ));
        assert!(matches!(ClientConfig::new(""), Err(ClientError::Config(_))));
    }
}
