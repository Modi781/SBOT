//! Provider request pipeline.
//!
//! Protocol adapters only build the protocol-specific URL and body. Every
//! outgoing request is then run through the provider's pipeline, which applies
//! configured headers, authentication, compatibility headers and any
//! provider-specific stages before the request is sent.

use std::fmt;
use std::sync::Arc;
use std::sync::OnceLock;

use reqwest::RequestBuilder;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, USER_AGENT};

use crate::config::{
    AuthKind, ConfigError, OPENCODE_SESSION_HEADER, ProviderConfig, SBOT_USER_AGENT,
};
use crate::http::header_map_from;

/// The operation an outgoing request performs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestKind {
    /// A streaming or non-streaming text completion.
    Chat,
    /// An embedding request.
    Embeddings,
    /// A model catalog request.
    Models,
}

/// Per-request data available to every pipeline stage.
pub struct RequestContext<'a> {
    pub provider_id: &'a str,
    pub kind: RequestKind,
    /// Conversation id for chat requests, when the caller has one.
    pub session_id: Option<&'a str>,
}

/// One stage of a provider request pipeline.
///
/// Implement this trait to add provider-specific request rewriting, such as
/// signatures, tenant headers or dedicated session protocols.
pub trait RequestProcessor: Send + Sync {
    fn process(&self, request: RequestBuilder, context: &RequestContext<'_>) -> RequestBuilder;
}

/// Ordered request stages for one provider.
#[derive(Clone, Default)]
pub struct RequestPipeline {
    processors: Vec<Arc<dyn RequestProcessor>>,
}

impl RequestPipeline {
    /// Pipeline containing exactly `processors`, in order.
    pub fn from_processors(processors: Vec<Arc<dyn RequestProcessor>>) -> Self {
        Self { processors }
    }

    /// Standard pipeline for a configured provider.
    ///
    /// `x_api_key_header` is the header used for [`AuthKind::XApiKey`]:
    /// `x-api-key` for OpenAI-compatible and Anthropic endpoints,
    /// `x-goog-api-key` for Gemini.
    pub fn from_config(
        config: &ProviderConfig,
        x_api_key_header: &'static str,
    ) -> Result<Self, ConfigError> {
        let mut processors: Vec<Arc<dyn RequestProcessor>> = Vec::new();
        if !config.headers.is_empty() {
            processors.push(Arc::new(StaticHeaders::new(&config.headers)?));
        }
        processors.push(Arc::new(Auth::new(
            config.auth,
            config.resolved_api_key(),
            x_api_key_header,
        )));
        if let Some(name) = config
            .session_header
            .as_deref()
            .filter(|name| !name.trim().is_empty())
        {
            processors.push(Arc::new(SessionHeader::new(config, name)?));
        }
        if let Some(agent) = config
            .user_agent
            .as_deref()
            .filter(|agent| !agent.trim().is_empty())
        {
            processors.push(Arc::new(UserAgent::new(config, agent)?));
        }
        processors.extend(provider_processors(config)?);
        Ok(Self { processors })
    }

    /// Minimal pipeline for programmatic provider constructors.
    pub fn with_auth(
        auth: AuthKind,
        api_key: Option<String>,
        x_api_key_header: &'static str,
    ) -> Self {
        Self {
            processors: vec![Arc::new(Auth::new(auth, api_key, x_api_key_header))],
        }
    }

    /// Run every stage against one request.
    pub fn apply(
        &self,
        mut request: RequestBuilder,
        context: &RequestContext<'_>,
    ) -> RequestBuilder {
        for processor in &self.processors {
            request = processor.process(request, context);
        }
        request
    }

    pub fn stage_count(&self) -> usize {
        self.processors.len()
    }
}

impl fmt::Debug for RequestPipeline {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RequestPipeline")
            .field("stages", &self.stage_count())
            .finish()
    }
}

/// Static headers from the provider configuration.
struct StaticHeaders {
    headers: HeaderMap,
}

impl StaticHeaders {
    fn new(headers: &std::collections::BTreeMap<String, String>) -> Result<Self, ConfigError> {
        Ok(Self {
            headers: header_map_from(headers)?,
        })
    }
}

impl RequestProcessor for StaticHeaders {
    fn process(
        &self,
        mut request: RequestBuilder,
        _context: &RequestContext<'_>,
    ) -> RequestBuilder {
        for (name, value) in &self.headers {
            request = request.header(name, value);
        }
        request
    }
}

/// Authentication from the provider configuration.
struct Auth {
    auth: AuthKind,
    api_key: Option<String>,
    x_api_key_header: &'static str,
}

impl Auth {
    fn new(auth: AuthKind, api_key: Option<String>, x_api_key_header: &'static str) -> Self {
        Self {
            auth,
            api_key,
            x_api_key_header,
        }
    }
}

impl RequestProcessor for Auth {
    fn process(&self, request: RequestBuilder, _context: &RequestContext<'_>) -> RequestBuilder {
        let Some(key) = self.api_key.as_deref().filter(|key| !key.is_empty()) else {
            return request;
        };
        match self.auth {
            AuthKind::Bearer => request.bearer_auth(key),
            AuthKind::XApiKey => request.header(self.x_api_key_header, key),
            AuthKind::None => request,
        }
    }
}

/// Conversation session header for text requests.
struct SessionHeader {
    provider_id: String,
    name: HeaderName,
    /// A header explicitly configured by the provider wins over the session id.
    pinned: bool,
}

impl SessionHeader {
    fn new(config: &ProviderConfig, name: &str) -> Result<Self, ConfigError> {
        let name = HeaderName::from_bytes(name.trim().as_bytes()).map_err(|_| {
            ConfigError::Invalid(format!(
                "provider '{}' has an invalid session_header",
                config.id
            ))
        })?;
        let pinned = config
            .headers
            .keys()
            .any(|header| header.eq_ignore_ascii_case(name.as_str()));
        Ok(Self {
            provider_id: config.id.clone(),
            name,
            pinned,
        })
    }
}

impl RequestProcessor for SessionHeader {
    fn process(&self, request: RequestBuilder, context: &RequestContext<'_>) -> RequestBuilder {
        if context.kind != RequestKind::Chat || self.pinned {
            return request;
        }
        let session_id = context
            .session_id
            .filter(|id| !id.trim().is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| default_session_id(&self.provider_id));
        request.header(self.name.clone(), session_id)
    }
}

/// User-Agent override from the provider configuration.
struct UserAgent {
    value: HeaderValue,
    /// A header explicitly configured by the provider wins.
    pinned: bool,
}

impl UserAgent {
    fn new(config: &ProviderConfig, agent: &str) -> Result<Self, ConfigError> {
        let value = HeaderValue::from_str(agent.trim()).map_err(|_| {
            ConfigError::Invalid(format!(
                "provider '{}' has an invalid user_agent",
                config.id
            ))
        })?;
        let pinned = config
            .headers
            .keys()
            .any(|header| header.eq_ignore_ascii_case("user-agent"));
        Ok(Self { value, pinned })
    }
}

impl RequestProcessor for UserAgent {
    fn process(&self, request: RequestBuilder, _context: &RequestContext<'_>) -> RequestBuilder {
        if self.pinned {
            return request;
        }
        request.header(USER_AGENT, self.value.clone())
    }
}

/// Provider-specific stages.
///
/// Providers that need request rewriting beyond the declarative compatibility
/// fields implement [`RequestProcessor`] and append it here. These stages run
/// after the standard ones, so they can intentionally replace earlier values.
fn provider_processors(
    config: &ProviderConfig,
) -> Result<Vec<Arc<dyn RequestProcessor>>, ConfigError> {
    let mut processors: Vec<Arc<dyn RequestProcessor>> = Vec::new();
    if config.is_opencode_go() {
        // Older documents may predate the generic fields; the Go preset still
        // requires both headers, so fill them here.
        if config
            .session_header
            .as_deref()
            .is_none_or(|value| value.trim().is_empty())
        {
            processors.push(Arc::new(SessionHeader::new(
                config,
                OPENCODE_SESSION_HEADER,
            )?));
        }
        if config
            .user_agent
            .as_deref()
            .is_none_or(|value| value.trim().is_empty())
        {
            processors.push(Arc::new(UserAgent::new(config, SBOT_USER_AGENT)?));
        }
    }
    Ok(processors)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Protocol;

    struct CustomHeader;

    impl RequestProcessor for CustomHeader {
        fn process(
            &self,
            request: RequestBuilder,
            _context: &RequestContext<'_>,
        ) -> RequestBuilder {
            request.header("x-custom", "yes")
        }
    }

    fn context<'a>(kind: RequestKind, session_id: Option<&'a str>) -> RequestContext<'a> {
        RequestContext {
            provider_id: "test",
            kind,
            session_id,
        }
    }

    fn headers(pipeline: &RequestPipeline, context: &RequestContext<'_>) -> HeaderMap {
        pipeline
            .apply(reqwest::Client::new().post("https://example.test"), context)
            .build()
            .expect("request")
            .headers()
            .clone()
    }

    #[test]
    fn custom_processors_are_part_of_the_pipeline() {
        let pipeline = RequestPipeline::from_processors(vec![Arc::new(CustomHeader)]);
        assert_eq!(
            headers(&pipeline, &context(RequestKind::Chat, None))["x-custom"],
            "yes"
        );
    }

    #[test]
    fn session_header_only_applies_to_chat_requests() {
        let mut config = ProviderConfig::new("test", Protocol::OpenAiChat, "https://example.test");
        config.session_header = Some("x-session".to_owned());
        let pipeline = RequestPipeline::from_config(&config, "x-api-key").expect("pipeline");

        let chat = headers(&pipeline, &context(RequestKind::Chat, Some("ses_1")));
        assert_eq!(chat["x-session"], "ses_1");
        let embeddings = headers(&pipeline, &context(RequestKind::Embeddings, Some("ses_1")));
        assert!(embeddings.get("x-session").is_none());
        let models = headers(&pipeline, &context(RequestKind::Models, None));
        assert!(models.get("x-session").is_none());
    }

    #[test]
    fn provider_specific_defaults_fill_go_headers() {
        let mut config = ProviderConfig::preset("opencode-go").expect("go preset");
        // Hand-written provider files may only carry the conventional id.
        config.template_id = None;
        config.session_header = None;
        config.user_agent = None;
        let pipeline = RequestPipeline::from_config(&config, "x-api-key").expect("pipeline");

        let chat = headers(&pipeline, &context(RequestKind::Chat, Some("ses_go")));
        assert_eq!(chat["x-opencode-session"], "ses_go");
        assert_eq!(chat["user-agent"], SBOT_USER_AGENT);
    }

    #[test]
    fn pinned_static_headers_win_over_compatibility_stages() {
        let mut config = ProviderConfig::new("test", Protocol::OpenAiChat, "https://example.test");
        config.session_header = Some("x-session".to_owned());
        config.user_agent = Some("sbot/test".to_owned());
        config
            .headers
            .insert("x-session".to_owned(), "pinned".to_owned());
        config
            .headers
            .insert("User-Agent".to_owned(), "pinned-agent".to_owned());
        let pipeline = RequestPipeline::from_config(&config, "x-api-key").expect("pipeline");

        let chat = headers(&pipeline, &context(RequestKind::Chat, Some("ses_1")));
        assert_eq!(chat["x-session"], "pinned");
        assert_eq!(chat["user-agent"], "pinned-agent");
    }

    #[test]
    fn auth_and_user_agent_apply_to_every_request() {
        let mut config = ProviderConfig::new("test", Protocol::OpenAiChat, "https://example.test");
        config.api_key = Some("secret".to_owned());
        config.user_agent = Some("sbot/test".to_owned());
        let pipeline = RequestPipeline::from_config(&config, "x-api-key").expect("pipeline");

        let headers = headers(&pipeline, &context(RequestKind::Models, None));
        assert_eq!(headers["authorization"], "Bearer secret");
        assert_eq!(headers["user-agent"], "sbot/test");
    }

    #[test]
    fn x_api_key_uses_the_configured_header() {
        let mut config = ProviderConfig::new("test", Protocol::Gemini, "https://example.test");
        config.auth = AuthKind::XApiKey;
        config.api_key = Some("secret".to_owned());
        let pipeline = RequestPipeline::from_config(&config, "x-goog-api-key").expect("pipeline");

        let headers = headers(&pipeline, &context(RequestKind::Chat, None));
        assert_eq!(headers["x-goog-api-key"], "secret");
        assert!(headers.get("x-api-key").is_none());
    }

    #[test]
    fn missing_session_id_falls_back_to_a_stable_value() {
        let mut config = ProviderConfig::new("test", Protocol::OpenAiChat, "https://example.test");
        config.session_header = Some("x-session".to_owned());
        let pipeline = RequestPipeline::from_config(&config, "x-api-key").expect("pipeline");

        let first = headers(&pipeline, &context(RequestKind::Chat, None));
        let second = headers(&pipeline, &context(RequestKind::Chat, None));
        let first = first["x-session"].to_str().expect("session");
        let second = second["x-session"].to_str().expect("session");
        assert!(first.starts_with("sbot-"));
        assert_eq!(first, second);
    }
}
