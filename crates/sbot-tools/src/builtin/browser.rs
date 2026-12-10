//! Browser automation over the Chrome DevTools Protocol (CDP).
//!
//! No browser is embedded or launched: the tools connect to a user-provided
//! DevTools endpoint (`SBOT_CDP_URL`, default `http://127.0.0.1:9222`). The
//! endpoint is resolved through `GET /json/version`, preferring a page target
//! from `GET /json/list` so `Page`/`Runtime` commands work against a real page
//! session. Everything after that is JSON-RPC over one WebSocket per command.
//!
//! Risk map:
//! - `browser.extract` / `browser.wait`: R0, read-only page inspection.
//! - `browser.navigate` / `browser.scroll`: R1, changes the visible page.
//! - `browser.screenshot`: R1, writes a workspace file with an `fs.restore`
//!   backup.
//! - `browser.click` / `browser.type` / `browser.evaluate`: R2, external side
//!   effects in the page (evaluate also requires explicit policy approval).
//!
//! Safety:
//! - Navigation accepts only `http`/`https` URLs without embedded credentials.
//! - User strings are embedded into JavaScript through `serde_json` escaping,
//!   never by raw interpolation; selectors are capped at 2 KiB.
//! - Page content is never logged, and URL userinfo is redacted before it is
//!   returned or included in an error.
//! - WebSocket messages and extracted text are size-capped; each CDP command
//!   has a 30 s timeout.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use reqwest::Url;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async_with_config};

use sbot_domain::RiskLevel;

use super::fs::write_backup;
use super::{millis, parse_args, sha256_hex, truncate_utf8};
use crate::context::ToolContext;
use crate::error::ToolError;
use crate::path::{WorkspacePath, resolve_workspace_path};
use crate::registry::ToolRegistry;
use crate::tool::Tool;
use crate::types::{ToolOutput, ToolStart};

/// Environment variable holding the CDP HTTP endpoint.
pub const CDP_URL_ENV: &str = "SBOT_CDP_URL";
/// Default CDP endpoint, matching Chrome/Chromium's `--remote-debugging-port`.
pub const DEFAULT_CDP_URL: &str = "http://127.0.0.1:9222";
/// Restore compensator for screenshot files.
pub const RESTORE_TOOL: &str = "fs.restore";

const CDP_TIMEOUT: Duration = Duration::from_secs(30);
const RESOLVE_TIMEOUT: Duration = Duration::from_secs(10);
const TARGET_LIST_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_CDP_MESSAGE_BYTES: usize = 32 * 1024 * 1024;
const MAX_JSON_BYTES: usize = 64 * 1024;
const MAX_QUEUED_EVENTS: usize = 64;
const DEFAULT_WAIT_MS: u64 = 5_000;
const MAX_WAIT_MS: u64 = 30_000;
const MAX_SELECTOR_BYTES: usize = 2 * 1024;
const MAX_EXTRACT_BYTES: usize = 2 * 1024 * 1024;
const MAX_SCREENSHOT_BYTES: usize = 16 * 1024 * 1024;
const MAX_BACKUP_BYTES: u64 = 64 * 1024 * 1024;
const MAX_CLICK_TEXT_CHARS: usize = 200;
const MAX_TITLE_CHARS: usize = 512;
const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

const NAVIGATE_NAME: &str = "browser.navigate";
const EXTRACT_NAME: &str = "browser.extract";
const SCREENSHOT_NAME: &str = "browser.screenshot";
const CLICK_NAME: &str = "browser.click";
const TYPE_NAME: &str = "browser.type";
const WAIT_NAME: &str = "browser.wait";
const SCROLL_NAME: &str = "browser.scroll";
const EVALUATE_NAME: &str = "browser.evaluate";

const MAX_EVALUATE_EXPRESSION_BYTES: usize = 8 * 1024;
const MAX_EVALUATE_RESULT_CHARS: usize = 64 * 1024;
const DEFAULT_WAIT_SELECTOR_MS: u64 = 5_000;

const NAVIGATE_STATE_EXPRESSION: &str = "({ title: document.title, url: location.href })";

static SCREENSHOT_SEQUENCE: AtomicU64 = AtomicU64::new(0);

// ---------------------------------------------------------------------------
// Shared endpoint + tool bundle
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
struct Endpoint {
    url: Option<Arc<str>>,
}

impl Endpoint {
    fn with_url(url: impl Into<String>) -> Self {
        Self {
            url: Some(Arc::from(url.into())),
        }
    }

    /// Explicit endpoint when set, otherwise `SBOT_CDP_URL` or the default.
    fn resolve(&self) -> String {
        match &self.url {
            Some(url) => url.to_string(),
            None => std::env::var(CDP_URL_ENV)
                .ok()
                .filter(|url| !url.trim().is_empty())
                .unwrap_or_else(|| DEFAULT_CDP_URL.to_owned()),
        }
    }
}

/// Factory for the four browser tools, optionally pointed at a specific CDP
/// endpoint (useful for tests and non-default debugging ports).
#[derive(Debug, Clone, Default)]
pub struct BrowserTools {
    endpoint: Endpoint,
}

impl BrowserTools {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_endpoint(endpoint: impl Into<String>) -> Self {
        Self {
            endpoint: Endpoint::with_url(endpoint),
        }
    }

    pub fn navigate(&self) -> BrowserNavigateTool {
        BrowserNavigateTool {
            endpoint: self.endpoint.clone(),
        }
    }

    pub fn extract(&self) -> BrowserExtractTool {
        BrowserExtractTool {
            endpoint: self.endpoint.clone(),
        }
    }

    pub fn screenshot(&self) -> BrowserScreenshotTool {
        BrowserScreenshotTool {
            endpoint: self.endpoint.clone(),
        }
    }

    pub fn click(&self) -> BrowserClickTool {
        BrowserClickTool {
            endpoint: self.endpoint.clone(),
        }
    }

    pub fn type_text(&self) -> BrowserTypeTool {
        BrowserTypeTool {
            endpoint: self.endpoint.clone(),
        }
    }

    pub fn wait(&self) -> BrowserWaitTool {
        BrowserWaitTool {
            endpoint: self.endpoint.clone(),
        }
    }

    pub fn scroll(&self) -> BrowserScrollTool {
        BrowserScrollTool {
            endpoint: self.endpoint.clone(),
        }
    }

    pub fn evaluate(&self) -> BrowserEvaluateTool {
        BrowserEvaluateTool {
            endpoint: self.endpoint.clone(),
        }
    }

    /// Register all browser tools, replacing same-named entries.
    pub fn register<'a>(&self, registry: &'a mut ToolRegistry) -> &'a mut ToolRegistry {
        registry
            .register(self.navigate())
            .register(self.extract())
            .register(self.screenshot())
            .register(self.click())
            .register(self.type_text())
            .register(self.wait())
            .register(self.scroll())
            .register(self.evaluate())
    }
}

// ---------------------------------------------------------------------------
// browser.navigate
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct BrowserNavigateTool {
    endpoint: Endpoint,
}

impl BrowserNavigateTool {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_endpoint(endpoint: impl Into<String>) -> Self {
        Self {
            endpoint: Endpoint::with_url(endpoint),
        }
    }
}

#[derive(Debug, Deserialize)]
struct NavigateArgs {
    url: String,
    #[serde(default)]
    wait_ms: Option<u64>,
}

#[async_trait::async_trait]
impl Tool for BrowserNavigateTool {
    fn name(&self) -> &str {
        NAVIGATE_NAME
    }

    fn description(&self) -> &str {
        "Navigate an existing Chrome/Chromium DevTools session to an http(s) URL and return the final URL and title."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "url": {
                    "type": "string",
                    "description": "Absolute http:// or https:// URL. Credentials in the URL are rejected."
                },
                "wait_ms": {
                    "type": "integer",
                    "minimum": 0,
                    "maximum": MAX_WAIT_MS,
                    "description": "Maximum time to wait for the load event (default 5000 ms)."
                }
            },
            "required": ["url"],
            "additionalProperties": false
        })
    }

    fn risk(&self, _args: &Value) -> RiskLevel {
        RiskLevel::R1
    }

    async fn start(&self, _ctx: ToolContext, args: Value) -> Result<ToolStart, ToolError> {
        let args: NavigateArgs = parse_args(NAVIGATE_NAME, args)?;
        let url = validate_page_url(&args.url)?.to_string();
        let wait_ms = args.wait_ms.unwrap_or(DEFAULT_WAIT_MS).min(MAX_WAIT_MS);

        let mut session = CdpSession::connect(NAVIGATE_NAME, &self.endpoint.resolve()).await?;
        let result = async {
            session.call("Page.enable", json!({})).await?;

            let navigation = session.call("Page.navigate", json!({ "url": url })).await?;
            if let Some(error_text) = navigation.get("errorText").and_then(Value::as_str) {
                return Err(ToolError::Internal(format!(
                    "{NAVIGATE_NAME} failed: {}",
                    truncate_chars(error_text, 200)
                )));
            }

            let loaded = session
                .wait_for_event("Page.loadEventFired", Duration::from_millis(wait_ms))
                .await?;
            let status = if loaded { "loaded" } else { "load_timeout" };

            let evaluation = session
                .call(
                    "Runtime.evaluate",
                    json!({
                        "expression": NAVIGATE_STATE_EXPRESSION,
                        "returnByValue": true,
                        "awaitPromise": false,
                    }),
                )
                .await?;
            if evaluation.get("exceptionDetails").is_some() {
                return Err(ToolError::Internal(format!(
                    "{NAVIGATE_NAME} failed: page state could not be evaluated"
                )));
            }
            let value = evaluation
                .get("result")
                .and_then(|result| result.get("value"))
                .ok_or_else(|| {
                    ToolError::Internal(format!("{NAVIGATE_NAME} failed: missing page state"))
                })?;
            let title = truncate_chars(
                value
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
                MAX_TITLE_CHARS,
            );
            let url = redact_url(value.get("url").and_then(Value::as_str).unwrap_or_default());

            let content = serde_json::to_string_pretty(&json!({
                "url": url,
                "title": title,
            }))
            .map_err(|err| ToolError::Internal(format!("serialize navigation result: {err}")))?;

            Ok(ToolOutput {
                content,
                metadata: json!({
                    "status": status,
                    "url": url,
                    "title": title,
                    "wait_ms": wait_ms,
                }),
                affected: None,
                preview: None,
                reversible: false,
                compensator: None,
                cost_micros: 0,
            })
        }
        .await;
        session.close().await;
        result.map(ToolStart::Completed)
    }
}

fn validate_page_url(raw: &str) -> Result<Url, ToolError> {
    let url = Url::parse(raw)
        .map_err(|_| ToolError::invalid(NAVIGATE_NAME, "url is not a valid absolute URL"))?;
    match url.scheme() {
        "http" | "https" => {}
        scheme => {
            return Err(ToolError::invalid(
                NAVIGATE_NAME,
                format!("blocked URL scheme: {scheme} (only http/https are allowed)"),
            ));
        }
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(ToolError::invalid(
            NAVIGATE_NAME,
            "URL credentials are not allowed",
        ));
    }
    Ok(url)
}

/// Remove userinfo from a URL before returning it to the model or an error.
fn redact_url(raw: &str) -> String {
    match Url::parse(raw) {
        Ok(mut url) => {
            if !url.username().is_empty() || url.password().is_some() {
                let _ = url.set_username("");
                let _ = url.set_password(None);
            }
            url.to_string()
        }
        Err(_) => String::new(),
    }
}

// ---------------------------------------------------------------------------
// browser.extract
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct BrowserExtractTool {
    endpoint: Endpoint,
}

impl BrowserExtractTool {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_endpoint(endpoint: impl Into<String>) -> Self {
        Self {
            endpoint: Endpoint::with_url(endpoint),
        }
    }
}

#[derive(Debug, Deserialize)]
struct ExtractArgs {
    #[serde(default)]
    selector: Option<String>,
}

#[async_trait::async_trait]
impl Tool for BrowserExtractTool {
    fn name(&self) -> &str {
        EXTRACT_NAME
    }

    fn description(&self) -> &str {
        "Extract the visible text of the current page, or of the first element matching a CSS selector."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "selector": {
                    "type": "string",
                    "maxLength": MAX_SELECTOR_BYTES,
                    "description": "Optional CSS selector. Without it the whole body text is returned."
                }
            },
            "additionalProperties": false
        })
    }

    fn risk(&self, _args: &Value) -> RiskLevel {
        RiskLevel::R0
    }

    async fn start(&self, _ctx: ToolContext, args: Value) -> Result<ToolStart, ToolError> {
        let args: ExtractArgs = parse_args(EXTRACT_NAME, args)?;
        let selector = validate_selector(EXTRACT_NAME, args.selector.as_deref())?;
        let expression = match &selector {
            Some(selector) => format!(
                "document.querySelector({})?.innerText ?? ''",
                json_string(EXTRACT_NAME, selector)?
            ),
            None => "document.body?.innerText ?? ''".to_owned(),
        };

        let mut session = CdpSession::connect(EXTRACT_NAME, &self.endpoint.resolve()).await?;
        let result = async {
            let evaluation = session
                .call(
                    "Runtime.evaluate",
                    json!({
                        "expression": expression,
                        "returnByValue": true,
                        "awaitPromise": false,
                    }),
                )
                .await?;
            if evaluation.get("exceptionDetails").is_some() {
                return Err(ToolError::Internal(format!(
                    "{EXTRACT_NAME} failed: selector could not be evaluated"
                )));
            }
            let text = evaluation
                .get("result")
                .and_then(|result| result.get("value"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            let length = text.len();
            let (content, truncated) = truncate_utf8(text, MAX_EXTRACT_BYTES);
            let content = content.to_owned();

            Ok(ToolOutput {
                content,
                metadata: json!({
                    "length": length,
                    "truncated": truncated,
                    "selector": selector,
                }),
                affected: None,
                preview: None,
                reversible: false,
                compensator: None,
                cost_micros: 0,
            })
        }
        .await;
        session.close().await;
        result.map(ToolStart::Completed)
    }
}

fn validate_selector(tool: &str, selector: Option<&str>) -> Result<Option<String>, ToolError> {
    match selector {
        None => Ok(None),
        Some(selector) => {
            if selector.is_empty() {
                return Err(ToolError::invalid(tool, "selector must not be empty"));
            }
            if selector.len() > MAX_SELECTOR_BYTES {
                return Err(ToolError::invalid(
                    tool,
                    format!("selector exceeds {MAX_SELECTOR_BYTES} bytes"),
                ));
            }
            Ok(Some(selector.to_owned()))
        }
    }
}

/// JSON-escape a user string for safe JavaScript embedding.
fn json_string(tool: &str, value: &str) -> Result<String, ToolError> {
    serde_json::to_string(value)
        .map_err(|err| ToolError::Internal(format!("{tool} failed to encode selector: {err}")))
}

// ---------------------------------------------------------------------------
// browser.screenshot
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct BrowserScreenshotTool {
    endpoint: Endpoint,
}

impl BrowserScreenshotTool {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_endpoint(endpoint: impl Into<String>) -> Self {
        Self {
            endpoint: Endpoint::with_url(endpoint),
        }
    }
}

#[derive(Debug, Deserialize)]
struct ScreenshotArgs {
    path: String,
    #[serde(default)]
    full_page: bool,
}

#[async_trait::async_trait]
impl Tool for BrowserScreenshotTool {
    fn name(&self) -> &str {
        SCREENSHOT_NAME
    }

    fn description(&self) -> &str {
        "Capture the current page as a PNG inside the workspace, keeping a backup for fs.restore."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "Workspace-relative PNG destination; parent directories are created."
                },
                "full_page": {
                    "type": "boolean",
                    "default": false,
                    "description": "Capture beyond the viewport (full page) when true."
                }
            },
            "required": ["path"],
            "additionalProperties": false
        })
    }

    fn risk(&self, _args: &Value) -> RiskLevel {
        RiskLevel::R1
    }

    async fn start(&self, ctx: ToolContext, args: Value) -> Result<ToolStart, ToolError> {
        let args: ScreenshotArgs = parse_args(SCREENSHOT_NAME, args)?;
        let target = resolve_workspace_path(&ctx.workspace_root, &args.path)?;

        let mut session = CdpSession::connect(SCREENSHOT_NAME, &self.endpoint.resolve()).await?;
        let result = async {
            let captured = session
                .call(
                    "Page.captureScreenshot",
                    json!({
                        "format": "png",
                        "captureBeyondViewport": args.full_page,
                        "fromSurface": true,
                    }),
                )
                .await?;
            let encoded = captured
                .get("data")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    ToolError::Internal(format!("{SCREENSHOT_NAME} failed: missing PNG data"))
                })?;
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(encoded)
                .map_err(|_| {
                    ToolError::Internal(format!(
                        "{SCREENSHOT_NAME} failed: invalid base64 PNG data"
                    ))
                })?;
            if bytes.len() > MAX_SCREENSHOT_BYTES {
                return Err(ToolError::invalid(
                    SCREENSHOT_NAME,
                    format!(
                        "screenshot is {} bytes; limit is {MAX_SCREENSHOT_BYTES}",
                        bytes.len()
                    ),
                ));
            }
            if !bytes.starts_with(&PNG_SIGNATURE) {
                return Err(ToolError::Internal(format!(
                    "{SCREENSHOT_NAME} failed: CDP did not return a PNG image"
                )));
            }

            let previous = read_previous_screenshot(&target).await?;
            let backup_path = write_backup(&ctx, &target, previous.as_deref()).await?;
            write_atomic(&ctx, &target, &bytes).await?;

            Ok(ToolOutput {
                content: format!(
                    "saved {} PNG bytes to {}{}",
                    bytes.len(),
                    target.relative,
                    if args.full_page { " (full page)" } else { "" }
                ),
                metadata: json!({
                    "path": target.relative,
                    "bytes": bytes.len(),
                    "full_page": args.full_page,
                    "sha256": sha256_hex(&bytes),
                    "backup_path": backup_path,
                }),
                affected: Some(target.relative.clone()),
                preview: None,
                reversible: true,
                compensator: Some(RESTORE_TOOL.to_owned()),
                cost_micros: 0,
            })
        }
        .await;
        session.close().await;
        result.map(ToolStart::Completed)
    }
}

async fn read_previous_screenshot(target: &WorkspacePath) -> Result<Option<Vec<u8>>, ToolError> {
    match tokio::fs::metadata(&target.absolute).await {
        Ok(metadata) => {
            if !metadata.is_file() {
                return Err(ToolError::invalid(
                    SCREENSHOT_NAME,
                    format!("destination is not a regular file: {}", target.relative),
                ));
            }
            if metadata.len() > MAX_BACKUP_BYTES {
                return Err(ToolError::invalid(
                    SCREENSHOT_NAME,
                    format!(
                        "existing file is {} bytes; backup limit is {MAX_BACKUP_BYTES}",
                        metadata.len()
                    ),
                ));
            }
            let bytes = tokio::fs::read(&target.absolute)
                .await
                .map_err(|err| ToolError::io(target.relative.clone(), err))?;
            Ok(Some(bytes))
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(ToolError::io(target.relative.clone(), err)),
    }
}

/// Write to a sibling temp file, then rename over the destination.
async fn write_atomic(
    ctx: &ToolContext,
    target: &WorkspacePath,
    bytes: &[u8],
) -> Result<(), ToolError> {
    if let Some(parent) = target.absolute.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|err| ToolError::io(target.relative.clone(), err))?;
    }
    let sequence = SCREENSHOT_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let temp = target
        .absolute
        .with_file_name(format!(".sbot-shot-{}-{sequence}.tmp", ctx.run_id.as_str()));
    tokio::fs::write(&temp, bytes)
        .await
        .map_err(|err| ToolError::io(temp.display().to_string(), err))?;
    if let Err(err) = tokio::fs::rename(&temp, &target.absolute).await {
        let _ = tokio::fs::remove_file(&temp).await;
        return Err(ToolError::io(target.relative.clone(), err));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// browser.click
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct BrowserClickTool {
    endpoint: Endpoint,
}

impl BrowserClickTool {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_endpoint(endpoint: impl Into<String>) -> Self {
        Self {
            endpoint: Endpoint::with_url(endpoint),
        }
    }
}

#[derive(Debug, Deserialize)]
struct ClickArgs {
    selector: String,
}

#[async_trait::async_trait]
impl Tool for BrowserClickTool {
    fn name(&self) -> &str {
        CLICK_NAME
    }

    fn description(&self) -> &str {
        "Click the first element matching a CSS selector in the current page and report its tag and text."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "selector": {
                    "type": "string",
                    "maxLength": MAX_SELECTOR_BYTES,
                    "description": "CSS selector of the element to click."
                }
            },
            "required": ["selector"],
            "additionalProperties": false
        })
    }

    fn risk(&self, _args: &Value) -> RiskLevel {
        RiskLevel::R2
    }

    async fn start(&self, _ctx: ToolContext, args: Value) -> Result<ToolStart, ToolError> {
        let args: ClickArgs = parse_args(CLICK_NAME, args)?;
        let selector = validate_selector(CLICK_NAME, Some(&args.selector))?
            .unwrap_or_else(|| unreachable!("selector is always present"));
        let selector_json = json_string(CLICK_NAME, &selector)?;
        let expression = format!(
            "(() => {{ const el = document.querySelector({selector_json}); \
             if (!el) {{ return {{ clicked: false }}; }} \
             el.scrollIntoView({{ block: 'center', inline: 'center' }}); \
             el.click(); \
             const text = String(el.innerText ?? el.textContent ?? '').trim().slice(0, {MAX_CLICK_TEXT_CHARS}); \
             return {{ clicked: true, tag: String(el.tagName || '').toLowerCase(), text }}; }})()"
        );

        let mut session = CdpSession::connect(CLICK_NAME, &self.endpoint.resolve()).await?;
        let result = async {
            let evaluation = session
                .call(
                    "Runtime.evaluate",
                    json!({
                        "expression": expression,
                        "returnByValue": true,
                        "awaitPromise": false,
                    }),
                )
                .await?;
            if evaluation.get("exceptionDetails").is_some() {
                return Err(ToolError::Internal(format!(
                    "{CLICK_NAME} failed: selector could not be evaluated"
                )));
            }
            let value = evaluation
                .get("result")
                .and_then(|result| result.get("value"))
                .ok_or_else(|| {
                    ToolError::Internal(format!("{CLICK_NAME} failed: missing result"))
                })?;
            let clicked = value
                .get("clicked")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if !clicked {
                return Err(ToolError::NotFound(format!(
                    "element not found for selector {selector}"
                )));
            }
            let tag = truncate_chars(
                value.get("tag").and_then(Value::as_str).unwrap_or_default(),
                MAX_CLICK_TEXT_CHARS,
            );
            let text = truncate_chars(
                value
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
                MAX_CLICK_TEXT_CHARS,
            );
            let content = serde_json::to_string_pretty(&json!({
                "clicked": true,
                "tag": tag,
                "text": text,
            }))
            .map_err(|err| ToolError::Internal(format!("serialize click result: {err}")))?;

            Ok(ToolOutput {
                content,
                metadata: json!({
                    "status": "clicked",
                    "selector": selector,
                    "tag": tag,
                    "text": text,
                }),
                affected: None,
                preview: None,
                reversible: false,
                compensator: None,
                cost_micros: 0,
            })
        }
        .await;
        session.close().await;
        result.map(ToolStart::Completed)
    }
}

// ---------------------------------------------------------------------------
// browser.type
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct BrowserTypeTool {
    endpoint: Endpoint,
}

impl BrowserTypeTool {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_endpoint(endpoint: impl Into<String>) -> Self {
        Self {
            endpoint: Endpoint::with_url(endpoint),
        }
    }
}

#[derive(Debug, Deserialize)]
struct TypeArgs {
    selector: String,
    text: String,
    #[serde(default)]
    clear: Option<bool>,
    #[serde(default)]
    submit: Option<bool>,
}

#[async_trait::async_trait]
impl Tool for BrowserTypeTool {
    fn name(&self) -> &str {
        TYPE_NAME
    }

    fn description(&self) -> &str {
        "Type text into the first input, textarea or contenteditable element matching a CSS selector. Replaces the current value unless clear=false."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "selector": {
                    "type": "string",
                    "maxLength": MAX_SELECTOR_BYTES,
                    "description": "CSS selector of the input element."
                },
                "text": {
                    "type": "string",
                    "description": "Text to type."
                },
                "clear": {
                    "type": "boolean",
                    "description": "Replace the current value instead of appending (default true)."
                },
                "submit": {
                    "type": "boolean",
                    "description": "Submit the surrounding form after typing (default false)."
                }
            },
            "required": ["selector", "text"],
            "additionalProperties": false
        })
    }

    fn risk(&self, _args: &Value) -> RiskLevel {
        RiskLevel::R2
    }

    async fn start(&self, _ctx: ToolContext, args: Value) -> Result<ToolStart, ToolError> {
        let args: TypeArgs = parse_args(TYPE_NAME, args)?;
        let selector = validate_selector(TYPE_NAME, Some(&args.selector))?
            .unwrap_or_else(|| unreachable!("selector is always present"));
        let selector_json = json_string(TYPE_NAME, &selector)?;
        let text_json = json_string(TYPE_NAME, &args.text)?;
        let clear = args.clear.unwrap_or(true);
        let submit = args.submit.unwrap_or(false);
        let expression = format!(
            "(() => {{ const el = document.querySelector({selector_json}); \
             if (!el) return {{ typed: false }}; \
             const text = {text_json}; \
             el.focus(); \
             if (el.isContentEditable) {{ \
               const current = {clear} ? '' : String(el.textContent ?? ''); \
               el.textContent = current + text; \
             }} else {{ \
               const proto = el instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype; \
               const setter = Object.getOwnPropertyDescriptor(proto, 'value')?.set; \
               const current = {clear} ? '' : String(el.value ?? ''); \
               const next = current + text; \
               if (setter) setter.call(el, next); else el.value = next; \
             }} \
             el.dispatchEvent(new Event('input', {{ bubbles: true }})); \
             el.dispatchEvent(new Event('change', {{ bubbles: true }})); \
             if ({submit}) {{ \
               const form = el.form; \
               if (form && typeof form.requestSubmit === 'function') {{ form.requestSubmit(); }} \
               else {{ el.dispatchEvent(new KeyboardEvent('keydown', {{ key: 'Enter', bubbles: true }})); }} \
             }} \
             return {{ typed: true, tag: String(el.tagName || '').toLowerCase() }}; }})()"
        );
        let value = evaluate_page(TYPE_NAME, &self.endpoint.resolve(), expression, false).await?;
        let typed = value.get("typed").and_then(Value::as_bool).unwrap_or(false);
        if !typed {
            return Err(ToolError::NotFound(format!(
                "element not found for selector {selector}"
            )));
        }
        let tag = truncate_chars(
            value.get("tag").and_then(Value::as_str).unwrap_or_default(),
            MAX_CLICK_TEXT_CHARS,
        );
        Ok(ToolStart::Completed(ToolOutput {
            content: serde_json::to_string_pretty(&json!({
                "typed": true,
                "selector": selector,
                "tag": tag,
            }))
            .map_err(|err| ToolError::Internal(format!("serialize type result: {err}")))?,
            metadata: json!({
                "status": "typed",
                "selector": selector,
                "chars": args.text.chars().count(),
            }),
            affected: None,
            preview: None,
            reversible: false,
            compensator: None,
            cost_micros: 0,
        }))
    }
}

// ---------------------------------------------------------------------------
// browser.wait
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct BrowserWaitTool {
    endpoint: Endpoint,
}

impl BrowserWaitTool {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_endpoint(endpoint: impl Into<String>) -> Self {
        Self {
            endpoint: Endpoint::with_url(endpoint),
        }
    }
}

#[derive(Debug, Deserialize)]
struct WaitSelectorArgs {
    #[serde(default)]
    selector: Option<String>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    timeout_ms: Option<u64>,
}

#[async_trait::async_trait]
impl Tool for BrowserWaitTool {
    fn name(&self) -> &str {
        WAIT_NAME
    }

    fn description(&self) -> &str {
        "Wait until a CSS selector appears or visible page text is present. Returns found=false on timeout instead of failing."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "selector": {
                    "type": "string",
                    "maxLength": MAX_SELECTOR_BYTES,
                    "description": "Optional CSS selector to wait for."
                },
                "text": {
                    "type": "string",
                    "description": "Optional visible text to wait for."
                },
                "timeout_ms": {
                    "type": "integer",
                    "minimum": 100,
                    "maximum": 25_000,
                    "description": "Maximum wait time (default 5000 ms)."
                }
            },
            "additionalProperties": false
        })
    }

    fn risk(&self, _args: &Value) -> RiskLevel {
        RiskLevel::R0
    }

    async fn start(&self, _ctx: ToolContext, args: Value) -> Result<ToolStart, ToolError> {
        let args: WaitSelectorArgs = parse_args(WAIT_NAME, args)?;
        let selector = validate_selector(WAIT_NAME, args.selector.as_deref())?;
        let text = args
            .text
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        if selector.is_none() && text.is_none() {
            return Err(ToolError::invalid(
                WAIT_NAME,
                "selector or text is required",
            ));
        }
        let timeout_ms = args
            .timeout_ms
            .unwrap_or(DEFAULT_WAIT_SELECTOR_MS)
            .clamp(100, 25_000);
        let mut conditions = Vec::new();
        if let Some(selector) = selector.as_deref() {
            conditions.push(format!(
                "!!document.querySelector({})",
                json_string(WAIT_NAME, selector)?
            ));
        }
        if let Some(text) = text {
            conditions.push(format!(
                "document.body ? document.body.innerText.includes({}) : false",
                json_string(WAIT_NAME, text)?
            ));
        }
        let condition = conditions.join(" && ");
        let expression = format!(
            "new Promise((resolve) => {{ const deadline = Date.now() + {timeout_ms}; \
             const check = () => {{ if ({condition}) {{ resolve({{ found: true }}); return; }} \
             if (Date.now() >= deadline) {{ resolve({{ found: false }}); return; }} \
             setTimeout(check, 100); }}; check(); }})"
        );
        let value = evaluate_page(WAIT_NAME, &self.endpoint.resolve(), expression, true).await?;
        let found = value.get("found").and_then(Value::as_bool).unwrap_or(false);
        Ok(ToolStart::Completed(ToolOutput {
            content: serde_json::to_string_pretty(&json!({
                "found": found,
                "selector": selector,
                "text": text,
                "timeout_ms": timeout_ms,
            }))
            .map_err(|err| ToolError::Internal(format!("serialize wait result: {err}")))?,
            metadata: json!({
                "status": if found { "found" } else { "timeout" },
                "timeout_ms": timeout_ms,
            }),
            affected: None,
            preview: None,
            reversible: false,
            compensator: None,
            cost_micros: 0,
        }))
    }
}

// ---------------------------------------------------------------------------
// browser.scroll
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct BrowserScrollTool {
    endpoint: Endpoint,
}

impl BrowserScrollTool {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_endpoint(endpoint: impl Into<String>) -> Self {
        Self {
            endpoint: Endpoint::with_url(endpoint),
        }
    }
}

#[derive(Debug, Deserialize)]
struct ScrollArgs {
    #[serde(default)]
    selector: Option<String>,
    #[serde(default)]
    x: Option<f64>,
    #[serde(default)]
    y: Option<f64>,
    #[serde(default)]
    to_top: Option<bool>,
    #[serde(default)]
    to_bottom: Option<bool>,
}

#[async_trait::async_trait]
impl Tool for BrowserScrollTool {
    fn name(&self) -> &str {
        SCROLL_NAME
    }

    fn description(&self) -> &str {
        "Scroll the current page: to an element, to the top or bottom, or by an offset. Without arguments it scrolls down one viewport."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "selector": {
                    "type": "string",
                    "maxLength": MAX_SELECTOR_BYTES,
                    "description": "Optional CSS selector to scroll into view."
                },
                "x": { "type": "number", "description": "Horizontal offset in pixels." },
                "y": { "type": "number", "description": "Vertical offset in pixels." },
                "to_top": { "type": "boolean", "description": "Scroll to the top of the document." },
                "to_bottom": { "type": "boolean", "description": "Scroll to the bottom of the document." }
            },
            "additionalProperties": false
        })
    }

    fn risk(&self, _args: &Value) -> RiskLevel {
        RiskLevel::R1
    }

    async fn start(&self, _ctx: ToolContext, args: Value) -> Result<ToolStart, ToolError> {
        let args: ScrollArgs = parse_args(SCROLL_NAME, args)?;
        let selector = validate_selector(SCROLL_NAME, args.selector.as_deref())?;
        let (action, mode) = if let Some(selector) = selector.as_deref() {
            (
                format!(
                    "document.querySelector({})?.scrollIntoView({{ block: 'center', inline: 'center' }});",
                    json_string(SCROLL_NAME, selector)?
                ),
                "element",
            )
        } else if args.to_top.unwrap_or(false) {
            ("window.scrollTo(0, 0);".to_owned(), "top")
        } else if args.to_bottom.unwrap_or(false) {
            (
                "window.scrollTo(0, document.body ? document.body.scrollHeight : 0);".to_owned(),
                "bottom",
            )
        } else {
            (
                format!(
                    "window.scrollBy({}, {});",
                    args.x.unwrap_or(0.0),
                    args.y.unwrap_or(0.0)
                ),
                "offset",
            )
        };
        let expression = format!(
            "(() => {{ {action} return {{ x: window.scrollX, y: window.scrollY, mode: '{mode}' }}; }})()"
        );
        let value = evaluate_page(SCROLL_NAME, &self.endpoint.resolve(), expression, false).await?;
        Ok(ToolStart::Completed(ToolOutput {
            content: serde_json::to_string_pretty(&json!({
                "scrolled": true,
                "mode": value.get("mode").and_then(Value::as_str).unwrap_or(mode),
                "x": value.get("x").and_then(Value::as_f64).unwrap_or(0.0),
                "y": value.get("y").and_then(Value::as_f64).unwrap_or(0.0),
            }))
            .map_err(|err| ToolError::Internal(format!("serialize scroll result: {err}")))?,
            metadata: json!({ "status": "scrolled", "mode": mode }),
            affected: None,
            preview: None,
            reversible: false,
            compensator: None,
            cost_micros: 0,
        }))
    }
}

// ---------------------------------------------------------------------------
// browser.evaluate
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct BrowserEvaluateTool {
    endpoint: Endpoint,
}

impl BrowserEvaluateTool {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_endpoint(endpoint: impl Into<String>) -> Self {
        Self {
            endpoint: Endpoint::with_url(endpoint),
        }
    }
}

#[derive(Debug, Deserialize)]
struct EvaluateArgs {
    expression: String,
    #[serde(default)]
    await_promise: Option<bool>,
}

#[async_trait::async_trait]
impl Tool for BrowserEvaluateTool {
    fn name(&self) -> &str {
        EVALUATE_NAME
    }

    fn description(&self) -> &str {
        "Evaluate a JavaScript expression in the current page and return its JSON value. Powerful: every call requires approval."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "expression": {
                    "type": "string",
                    "maxLength": MAX_EVALUATE_EXPRESSION_BYTES,
                    "description": "JavaScript expression to evaluate in the page."
                },
                "await_promise": {
                    "type": "boolean",
                    "description": "Wait for a returned Promise to settle (default false)."
                }
            },
            "required": ["expression"],
            "additionalProperties": false
        })
    }

    fn risk(&self, _args: &Value) -> RiskLevel {
        RiskLevel::R2
    }

    async fn start(&self, _ctx: ToolContext, args: Value) -> Result<ToolStart, ToolError> {
        let args: EvaluateArgs = parse_args(EVALUATE_NAME, args)?;
        if args.expression.trim().is_empty() {
            return Err(ToolError::invalid(
                EVALUATE_NAME,
                "expression must not be empty",
            ));
        }
        if args.expression.len() > MAX_EVALUATE_EXPRESSION_BYTES {
            return Err(ToolError::invalid(
                EVALUATE_NAME,
                format!("expression exceeds {MAX_EVALUATE_EXPRESSION_BYTES} bytes"),
            ));
        }
        let value = evaluate_page(
            EVALUATE_NAME,
            &self.endpoint.resolve(),
            args.expression.clone(),
            args.await_promise.unwrap_or(false),
        )
        .await?;
        let serialized = serde_json::to_string_pretty(&json!({ "result": value }))
            .map_err(|err| ToolError::Internal(format!("serialize evaluate result: {err}")))?;
        let (content, truncated) = truncate_utf8(&serialized, MAX_EVALUATE_RESULT_CHARS);
        let mut content = content.to_owned();
        if truncated {
            content.push_str("\n[truncated]");
        }
        Ok(ToolStart::Completed(ToolOutput {
            content,
            metadata: json!({ "status": "evaluated", "truncated": truncated }),
            affected: None,
            preview: None,
            reversible: false,
            compensator: None,
            cost_micros: 0,
        }))
    }
}

/// Evaluate one expression against the current page and return its JSON value.
///
/// Page content is never echoed into errors; exception details stay in the
/// browser and only a generic failure is returned.
async fn evaluate_page(
    tool: &'static str,
    endpoint: &str,
    expression: String,
    await_promise: bool,
) -> Result<Value, ToolError> {
    let mut session = CdpSession::connect(tool, endpoint).await?;
    let result = async {
        let evaluation = session
            .call(
                "Runtime.evaluate",
                json!({
                    "expression": expression,
                    "returnByValue": true,
                    "awaitPromise": await_promise,
                }),
            )
            .await?;
        if evaluation.get("exceptionDetails").is_some() {
            return Err(ToolError::Internal(format!(
                "{tool} failed: expression raised an exception"
            )));
        }
        Ok(evaluation
            .get("result")
            .and_then(|result| result.get("value"))
            .cloned()
            .unwrap_or(Value::Null))
    }
    .await;
    session.close().await;
    result
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}

// ---------------------------------------------------------------------------
// CDP endpoint resolution
// ---------------------------------------------------------------------------

async fn resolve_websocket_url(endpoint: &str) -> Result<String, ToolError> {
    let endpoint = endpoint.trim();
    if endpoint.is_empty() {
        return Err(unreachable(endpoint, "the CDP URL is empty"));
    }
    let parsed = Url::parse(endpoint)
        .map_err(|_| unreachable(endpoint, "the CDP URL is not a valid URL"))?;
    match parsed.scheme() {
        "ws" | "wss" => return Ok(parsed.to_string()),
        "http" | "https" => {}
        scheme => {
            return Err(ToolError::Internal(format!(
                "unsupported CDP URL scheme: {scheme}"
            )));
        }
    }

    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(RESOLVE_TIMEOUT)
        .build()
        .map_err(|_| ToolError::Internal("failed to build the CDP HTTP client".to_owned()))?;
    let base = endpoint.trim_end_matches('/');

    let version_url = format!("{base}/json/version");
    let response = client
        .get(&version_url)
        .send()
        .await
        .map_err(|err| unreachable(endpoint, describe_request_error(&err)))?;
    if !response.status().is_success() {
        return Err(unreachable(
            endpoint,
            &format!("HTTP {}", response.status().as_u16()),
        ));
    }
    let bytes = response
        .bytes()
        .await
        .map_err(|err| unreachable(endpoint, describe_request_error(&err)))?;
    if bytes.len() > MAX_JSON_BYTES {
        return Err(unreachable(
            endpoint,
            "the /json/version response is too large",
        ));
    }
    let version: Value = serde_json::from_slice(&bytes)
        .map_err(|_| ToolError::Internal("CDP /json/version returned invalid JSON".to_owned()))?;
    let ws_url = version
        .get("webSocketDebuggerUrl")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            ToolError::Internal("CDP /json/version is missing webSocketDebuggerUrl".to_owned())
        })?;
    let ws_url = normalize_websocket_url(ws_url)?;

    // Chrome's browser-level socket does not expose Page/Runtime directly;
    // prefer a page target when /json/list is available.
    if let Some(page_url) = fetch_page_target(&client, base).await
        && let Ok(page_url) = normalize_websocket_url(&page_url)
    {
        return Ok(page_url);
    }
    Ok(ws_url)
}

fn normalize_websocket_url(raw: &str) -> Result<String, ToolError> {
    let url = Url::parse(raw).map_err(|_| {
        ToolError::Internal("CDP returned an invalid WebSocket debugger URL".to_owned())
    })?;
    if !matches!(url.scheme(), "ws" | "wss") {
        return Err(ToolError::Internal(
            "CDP returned a non-WebSocket debugger URL".to_owned(),
        ));
    }
    Ok(url.to_string())
}

/// Best-effort page target discovery; failures fall back to `/json/version`.
async fn fetch_page_target(client: &reqwest::Client, base: &str) -> Option<String> {
    let response = client
        .get(format!("{base}/json/list"))
        .timeout(TARGET_LIST_TIMEOUT)
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let bytes = response.bytes().await.ok()?;
    if bytes.len() > MAX_JSON_BYTES {
        return None;
    }
    let targets: Vec<Value> = serde_json::from_slice(&bytes).ok()?;
    targets.into_iter().find_map(|target| {
        let kind = target.get("type").and_then(Value::as_str).unwrap_or("page");
        if kind != "page" {
            return None;
        }
        target
            .get("webSocketDebuggerUrl")
            .and_then(Value::as_str)
            .map(str::to_owned)
    })
}

fn describe_request_error(err: &reqwest::Error) -> &'static str {
    if err.is_timeout() {
        "connection timed out"
    } else if err.is_connect() {
        "connection failed"
    } else {
        "HTTP request failed"
    }
}

fn unreachable(endpoint: &str, detail: &str) -> ToolError {
    ToolError::Internal(format!(
        "cannot reach CDP endpoint {}: {detail}; start Chrome/Chromium with \
         --remote-debugging-port=9222 and point {CDP_URL_ENV} at it",
        endpoint_origin(endpoint)
    ))
}

/// Scheme, host and port only: never echoes URL credentials or paths.
fn endpoint_origin(endpoint: &str) -> String {
    Url::parse(endpoint)
        .map(|url| url.origin().ascii_serialization())
        .unwrap_or_else(|_| "<invalid>".to_owned())
}

// ---------------------------------------------------------------------------
// CDP JSON-RPC session
// ---------------------------------------------------------------------------

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

struct CdpSession {
    socket: Socket,
    next_id: u64,
    queued_events: VecDeque<Value>,
    tool: &'static str,
}

impl CdpSession {
    async fn connect(tool: &'static str, endpoint: &str) -> Result<Self, ToolError> {
        let ws_url = resolve_websocket_url(endpoint).await?;
        let request = ws_url.as_str().into_client_request().map_err(|_| {
            ToolError::Internal("CDP WebSocket URL is not a valid request target".to_owned())
        })?;
        let config = WebSocketConfig::default()
            .max_message_size(Some(MAX_CDP_MESSAGE_BYTES))
            .max_frame_size(Some(MAX_CDP_MESSAGE_BYTES));
        let (socket, _) = tokio::time::timeout(
            CDP_TIMEOUT,
            connect_async_with_config(request, Some(config), true),
        )
        .await
        .map_err(|_| ToolError::Timeout {
            tool: tool.to_owned(),
            timeout_ms: millis(CDP_TIMEOUT),
        })?
        .map_err(|_| {
            unreachable(
                endpoint,
                "the DevTools WebSocket connection failed or was rejected",
            )
        })?;

        Ok(Self {
            socket,
            next_id: 1,
            queued_events: VecDeque::new(),
            tool,
        })
    }

    async fn call(&mut self, method: &str, params: Value) -> Result<Value, ToolError> {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        let payload = json!({
            "id": id,
            "method": method,
            "params": params,
        });
        let text = serde_json::to_string(&payload)
            .map_err(|_| ToolError::Internal(format!("failed to serialize CDP {method}")))?;
        if text.len() > MAX_CDP_MESSAGE_BYTES {
            return Err(ToolError::Internal(format!(
                "CDP {method} request exceeds the message size limit"
            )));
        }
        let send = self.socket.send(Message::Text(text.into()));
        tokio::time::timeout(CDP_TIMEOUT, send)
            .await
            .map_err(|_| self.timeout_error())?
            .map_err(|_| self.transport_error(method))?;

        loop {
            let message = self
                .next_message(method, CDP_TIMEOUT)
                .await?
                .ok_or_else(|| self.timeout_error())?;
            match message {
                Message::Text(text) => {
                    let value = parse_cdp_text(&text, method)?;
                    if value.get("id").and_then(Value::as_u64) == Some(id) {
                        if let Some(error) = value.get("error") {
                            let code = error.get("code").and_then(Value::as_i64).unwrap_or(0);
                            return Err(ToolError::Internal(format!(
                                "CDP {method} failed with error code {code}"
                            )));
                        }
                        return Ok(value.get("result").cloned().unwrap_or(Value::Null));
                    }
                    if value.get("method").is_some() {
                        self.queue_event(value);
                    }
                }
                Message::Close(_) => return Err(self.closed_error(method)),
                Message::Binary(_) => {
                    return Err(ToolError::Internal(format!(
                        "CDP {method} failed: unexpected binary message"
                    )));
                }
                _ => {}
            }
        }
    }

    /// Wait up to `wait` for an event; other events are queued for later.
    async fn wait_for_event(&mut self, event: &str, wait: Duration) -> Result<bool, ToolError> {
        if self.take_event(event).is_some() {
            return Ok(true);
        }
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Ok(false);
            }
            let Some(message) = self.next_message(event, remaining).await? else {
                return Ok(false);
            };
            match message {
                Message::Text(text) => {
                    let value = parse_cdp_text(&text, event)?;
                    if value.get("method").and_then(Value::as_str) == Some(event) {
                        return Ok(true);
                    }
                    if value.get("method").is_some() {
                        self.queue_event(value);
                    }
                }
                Message::Close(_) => return Err(self.closed_error(event)),
                _ => {}
            }
        }
    }

    /// Read one message, returning `None` on timeout; `Err` on transport loss.
    async fn next_message(
        &mut self,
        method: &str,
        limit: Duration,
    ) -> Result<Option<Message>, ToolError> {
        match tokio::time::timeout(limit, self.socket.next()).await {
            Err(_) => Ok(None),
            Ok(None) => Err(self.closed_error(method)),
            Ok(Some(Err(_))) => Err(self.transport_error(method)),
            Ok(Some(Ok(message))) => Ok(Some(message)),
        }
    }

    fn queue_event(&mut self, event: Value) {
        if self.queued_events.len() >= MAX_QUEUED_EVENTS {
            self.queued_events.pop_front();
        }
        self.queued_events.push_back(event);
    }

    fn take_event(&mut self, event: &str) -> Option<Value> {
        let position = self
            .queued_events
            .iter()
            .position(|value| value.get("method").and_then(Value::as_str) == Some(event))?;
        self.queued_events.remove(position)
    }

    fn timeout_error(&self) -> ToolError {
        ToolError::Timeout {
            tool: self.tool.to_owned(),
            timeout_ms: millis(CDP_TIMEOUT),
        }
    }

    fn transport_error(&self, method: &str) -> ToolError {
        ToolError::Internal(format!("CDP {method} failed: websocket transport error"))
    }

    fn closed_error(&self, method: &str) -> ToolError {
        ToolError::Internal(format!("CDP {method} failed: websocket closed"))
    }

    async fn close(mut self) {
        let _ = tokio::time::timeout(Duration::from_secs(1), self.socket.close(None)).await;
    }
}

fn parse_cdp_text(text: &str, method: &str) -> Result<Value, ToolError> {
    if text.len() > MAX_CDP_MESSAGE_BYTES {
        return Err(ToolError::Internal(format!(
            "CDP {method} response exceeds the message size limit"
        )));
    }
    serde_json::from_str(text)
        .map_err(|_| ToolError::Internal(format!("CDP {method} returned malformed JSON")))
}
