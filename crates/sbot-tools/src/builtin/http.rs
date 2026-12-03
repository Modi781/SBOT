//! `http.request`: constrained HTTP client.
//!
//! Risk map:
//! - GET/HEAD: R0 (read-only).
//! - Any other method: R2.
//!
//! Network policy: only `http`/`https`; loopback/RFC1918/link-local and other
//! non-public IP literals are blocked unless `allow_private_network` is set.
//! A non-empty `network_allowlist` restricts both the initial host and every
//! redirect hop to the listed domains (exact host or subdomain). Redirects are
//! followed manually so each hop is re-validated; automatic redirects are off.
//! Hostnames are not DNS-resolved before the request, so a public name that
//! resolves to a private address is not caught here (sandbox/DNS rebinding
//! protection is a later layer).

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::net::IpAddr;

use base64::Engine as _;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, LOCATION};
use reqwest::{Client, Method, StatusCode, Url, redirect::Policy};
use serde::Deserialize;
use serde_json::{Value, json};

use sbot_domain::RiskLevel;

use super::{millis, parse_args, truncate_utf8};
use crate::context::ToolContext;
use crate::error::ToolError;
use crate::tool::Tool;
use crate::types::{ToolOutput, ToolStart};

const NAME: &str = "http.request";
const DEFAULT_MAX_BYTES: usize = 1024 * 1024;
const MAX_BYTES: usize = 8 * 1024 * 1024;
const MAX_REDIRECTS: u32 = 5;
const MAX_BODY_SNIPPET: usize = 64 * 1024;

#[derive(Debug, Default, Clone, Copy)]
pub struct HttpRequestTool;

impl HttpRequestTool {
    pub const fn new() -> Self {
        Self
    }
}

#[derive(Debug, Deserialize)]
struct HttpArgs {
    url: String,
    #[serde(default = "default_method")]
    method: String,
    #[serde(default)]
    headers: BTreeMap<String, String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    max_bytes: Option<usize>,
}

fn default_method() -> String {
    "GET".to_owned()
}

#[async_trait::async_trait]
impl Tool for HttpRequestTool {
    fn name(&self) -> &str {
        NAME
    }

    fn description(&self) -> &str {
        "Perform an HTTP(S) request with allowlisted hosts, redirect re-validation, timeouts and response size caps."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "url": {
                    "type": "string",
                    "description": "Absolute http:// or https:// URL."
                },
                "method": {
                    "type": "string",
                    "default": "GET",
                    "description": "HTTP method. GET/HEAD are R0; other methods are R2."
                },
                "headers": {
                    "type": "object",
                    "additionalProperties": { "type": "string" },
                    "description": "Extra request headers."
                },
                "body": {
                    "type": "string",
                    "description": "Optional request body."
                },
                "max_bytes": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": MAX_BYTES,
                    "description": "Maximum response bytes read (default 1 MiB)."
                }
            },
            "required": ["url"],
            "additionalProperties": false
        })
    }

    fn risk(&self, args: &Value) -> RiskLevel {
        let method = args
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or("GET")
            .to_ascii_uppercase();
        if method == "GET" || method == "HEAD" {
            RiskLevel::R0
        } else {
            RiskLevel::R2
        }
    }

    async fn start(&self, ctx: ToolContext, args: Value) -> Result<ToolStart, ToolError> {
        let args: HttpArgs = parse_args(NAME, args)?;
        let timeout = ctx.timeout;
        let work = run_http(&ctx, args);
        tokio::pin!(work);

        let result = tokio::select! {
            biased;
            _ = ctx.cancel.cancelled() => {
                return Err(ToolError::Cancelled { tool: NAME.to_owned() });
            }
            result = tokio::time::timeout(timeout, &mut work) => result,
        };

        match result {
            Ok(output) => Ok(ToolStart::Completed(output?)),
            Err(_) => Err(ToolError::Timeout {
                tool: NAME.to_owned(),
                timeout_ms: millis(timeout),
            }),
        }
    }
}

async fn run_http(ctx: &ToolContext, args: HttpArgs) -> Result<ToolOutput, ToolError> {
    let initial_url = Url::parse(&args.url)
        .map_err(|err| ToolError::invalid(NAME, format!("invalid url: {err}")))?;
    validate_url(&initial_url, ctx)?;

    let method = Method::from_bytes(args.method.trim().to_ascii_uppercase().as_bytes())
        .map_err(|err| ToolError::invalid(NAME, format!("invalid method: {err}")))?;
    let max_bytes = args
        .max_bytes
        .unwrap_or(DEFAULT_MAX_BYTES)
        .clamp(1, MAX_BYTES);

    let mut headers = HeaderMap::new();
    for (key, value) in &args.headers {
        let name = HeaderName::from_bytes(key.as_bytes()).map_err(|err| {
            ToolError::invalid(NAME, format!("invalid header name {key:?}: {err}"))
        })?;
        let value = HeaderValue::from_str(value).map_err(|err| {
            ToolError::invalid(NAME, format!("invalid header value for {key:?}: {err}"))
        })?;
        headers.insert(name, value);
    }

    let client = Client::builder()
        .redirect(Policy::none())
        .timeout(ctx.timeout)
        .build()
        .map_err(|err| ToolError::Http(format!("build http client: {err}")))?;

    let mut current_url = initial_url;
    let mut current_method = method;
    let mut current_body = args.body;
    let mut redirects = 0u32;

    loop {
        validate_url(&current_url, ctx)?;
        let mut request = client
            .request(current_method.clone(), current_url.clone())
            .headers(headers.clone());
        if let Some(body) = &current_body {
            request = request.body(body.clone());
        }
        let response = request
            .send()
            .await
            .map_err(|err| map_request_error(err, ctx.timeout))?;
        let status = response.status();

        if status.is_redirection() && status != StatusCode::NOT_MODIFIED {
            if redirects >= MAX_REDIRECTS {
                return Err(ToolError::Http(format!(
                    "too many redirects (limit {MAX_REDIRECTS})"
                )));
            }
            let location = response
                .headers()
                .get(LOCATION)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned);
            let Some(location) = location else {
                return render_response(
                    response,
                    status,
                    current_url,
                    redirects,
                    max_bytes,
                    ctx.timeout,
                )
                .await;
            };
            let next_url = current_url.join(&location).map_err(|err| {
                ToolError::Http(format!("invalid redirect location {location:?}: {err}"))
            })?;
            validate_url(&next_url, ctx)?;

            let next_method = redirect_method(&current_method, status);
            if next_method != current_method {
                current_body = None;
            }
            if next_method == Method::GET || next_method == Method::HEAD {
                current_body = None;
            }
            current_method = next_method;
            current_url = next_url;
            redirects += 1;
            continue;
        }

        return render_response(
            response,
            status,
            current_url,
            redirects,
            max_bytes,
            ctx.timeout,
        )
        .await;
    }
}

fn redirect_method(method: &Method, status: StatusCode) -> Method {
    match status.as_u16() {
        // 301 historically rewrites POST to GET; other methods are preserved.
        301 => {
            if method == Method::POST {
                Method::GET
            } else {
                method.clone()
            }
        }
        // 302/303 are defined to become GET for non-GET/HEAD methods.
        302 | 303 => {
            if method == Method::GET || method == Method::HEAD {
                method.clone()
            } else {
                Method::GET
            }
        }
        // 307/308 preserve method and body.
        _ => method.clone(),
    }
}

async fn render_response(
    mut response: reqwest::Response,
    status: StatusCode,
    url: Url,
    redirects: u32,
    max_bytes: usize,
    timeout: std::time::Duration,
) -> Result<ToolOutput, ToolError> {
    let headers: BTreeMap<String, String> = response
        .headers()
        .iter()
        .map(|(name, value)| {
            (
                name.as_str().to_owned(),
                value.to_str().unwrap_or_default().to_owned(),
            )
        })
        .collect();

    let mut bytes = Vec::new();
    let mut body_truncated = false;
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|err| map_request_error(err, timeout))?
    {
        let remaining = max_bytes.saturating_sub(bytes.len());
        if chunk.len() > remaining {
            bytes.extend_from_slice(&chunk[..remaining]);
            body_truncated = true;
            break;
        }
        bytes.extend_from_slice(&chunk);
    }

    let (encoding, snippet, snippet_truncated) = match std::str::from_utf8(&bytes) {
        Ok(text) if !bytes.contains(&0) => {
            let (cut, truncated) = truncate_utf8(text, MAX_BODY_SNIPPET);
            ("utf8", cut.to_owned(), truncated)
        }
        _ => {
            let take = bytes.len().min(MAX_BODY_SNIPPET);
            (
                "base64",
                base64::engine::general_purpose::STANDARD.encode(&bytes[..take]),
                take < bytes.len(),
            )
        }
    };

    let mut content = format!(
        "HTTP {} {}\n",
        status.as_u16(),
        status.canonical_reason().unwrap_or_default()
    );
    for (name, value) in &headers {
        let _ = writeln!(content, "{name}: {value}");
    }
    content.push('\n');
    content.push_str(&snippet);

    Ok(ToolOutput {
        content,
        metadata: json!({
            "url": url.as_str(),
            "status": status.as_u16(),
            "headers": headers,
            "bytes_read": bytes.len(),
            "encoding": encoding,
            "body_truncated": body_truncated,
            "snippet_truncated": snippet_truncated,
            "truncated": body_truncated || snippet_truncated,
            "redirects": redirects,
        }),
        affected: None,
        preview: None,
        reversible: false,
        compensator: None,
        cost_micros: 0,
    })
}

fn map_request_error(err: reqwest::Error, timeout: std::time::Duration) -> ToolError {
    if err.is_timeout() {
        ToolError::Timeout {
            tool: NAME.to_owned(),
            timeout_ms: millis(timeout),
        }
    } else {
        ToolError::Http(err.to_string())
    }
}

/// Validate scheme, credentials, private-host policy and allowlist.
fn validate_url(url: &Url, ctx: &ToolContext) -> Result<(), ToolError> {
    match url.scheme() {
        "http" | "https" => {}
        other => {
            return Err(ToolError::Http(format!("blocked url scheme: {other}")));
        }
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(ToolError::Http(
            "credentials in URLs are not allowed".to_owned(),
        ));
    }
    let host = url
        .host_str()
        .ok_or_else(|| ToolError::Http("url has no host".to_owned()))?
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase();

    if !ctx.allow_private_network {
        if host == "localhost" || host.ends_with(".localhost") || host.ends_with(".local") {
            return Err(ToolError::Http(format!("blocked private host: {host}")));
        }
        if host.parse::<IpAddr>().is_ok_and(is_non_public_ip) {
            return Err(ToolError::Http(format!("blocked private host: {host}")));
        }
    }

    if !ctx.network_allowlist.is_empty() && !host_allowed(&host, &ctx.network_allowlist) {
        return Err(ToolError::Http(format!(
            "host {host} is not in the network allowlist"
        )));
    }
    Ok(())
}

fn is_non_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let octets = v4.octets();
            v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_unspecified()
                || v4.is_multicast()
                || octets[0] == 0
                || (octets[0] == 100 && (64..=127).contains(&octets[1]))
                || (octets[0] == 192 && octets[1] == 0 && octets[2] == 0)
                || (octets[0] == 198 && (18..=19).contains(&octets[1]))
                || (octets[0] == 192 && octets[1] == 0 && octets[2] == 2)
                || (octets[0] == 198 && octets[1] == 51 && octets[2] == 100)
                || (octets[0] == 203 && octets[1] == 0 && octets[2] == 113)
                || octets[0] >= 240
        }
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_non_public_ip(IpAddr::V4(mapped));
            }
            let segments = v6.segments();
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (segments[0] & 0xfe00) == 0xfc00
                || (segments[0] & 0xffc0) == 0xfe80
                || (segments[0] == 0x2001 && segments[1] == 0x0db8)
        }
    }
}

fn host_allowed(host: &str, allowlist: &[String]) -> bool {
    allowlist.iter().any(|entry| {
        let entry = entry.trim().trim_end_matches('.').to_ascii_lowercase();
        let entry = entry
            .strip_prefix("*.")
            .or_else(|| entry.strip_prefix('.'))
            .unwrap_or(&entry);
        if entry.is_empty() {
            return false;
        }
        host == entry
            || host
                .strip_suffix(entry)
                .is_some_and(|prefix| prefix.ends_with('.'))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_address_ranges_are_rejected() {
        for address in [
            "127.0.0.1",
            "10.0.0.1",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.1.1",
            "0.0.0.0",
            "::1",
            "fc00::1",
            "fe80::1",
        ] {
            let ip: IpAddr = address.parse().unwrap();
            assert!(is_non_public_ip(ip), "{address} should be non-public");
        }
        let public: IpAddr = "93.184.216.34".parse().unwrap();
        assert!(!is_non_public_ip(public));
    }

    #[test]
    fn allowlist_matches_domains_and_subdomains() {
        let list = vec!["example.com".to_owned(), "*.internal.test".to_owned()];
        assert!(host_allowed("example.com", &list));
        assert!(host_allowed("api.example.com", &list));
        assert!(host_allowed("deep.internal.test", &list));
        assert!(!host_allowed("example.org", &list));
        assert!(!host_allowed("notexample.com", &list));
    }
}
