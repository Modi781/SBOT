//! HTTP/WebSocket control-plane server.
//!
//! The server exposes the embedded web console, a JSON-RPC endpoint, a
//! WebSocket event stream and a health probe. Local loopback clients obtain the
//! daemon token from `/api/session`; remote clients must present a capability
//! token obtained through pairing. The local token is never returned outside a
//! loopback connection.

use std::collections::{HashMap, VecDeque};
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use axum::extract::ws::{Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, DefaultBodyLimit, Path as AxumPath, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Utc;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::json;
use tokio::sync::broadcast;

use sbot_engine::{AttentionConfig, EngineApi};
use sbot_executor::ExecutorHub;
use sbot_protocol::methods;
use sbot_protocol::rpc::{
    PARSE_ERROR, Request as RpcRequest, RequestId, Response as RpcResponse, RpcError, app_codes,
};
use sbot_store::Store;

use crate::auth::{AuthContext, AuthError, Authorizer, is_loopback};
use crate::rpc::dispatch;
use crate::webhooks::{self, WebhookAdapterCache, WebhookIngressConfig};

/// Embedded console assets. These are served exactly as built; the server
/// never writes to the web directory.
const INDEX_HTML: &str = include_str!("../web/index.html");
const APP_JS: &str = include_str!("../web/app.js");
const LOGIC_MJS: &str = include_str!("../web/logic.mjs");
const STYLES_CSS: &str = include_str!("../web/styles.css");
const TOKENS_CSS: &str = include_str!("../web/tokens.css");

const CONTENT_SECURITY_POLICY: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self' ws: wss:; frame-ancestors 'none'";
/// The NSH web runtime loads a wasm module and starts it from inline scripts.
const MOBILE_CONTENT_SECURITY_POLICY: &str = "default-src 'self'; script-src 'self' 'wasm-unsafe-eval' blob: 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' blob: data:; font-src 'self' data:; connect-src 'self'; worker-src 'self' blob:; frame-ancestors 'none'";
const MOBILE_BUILD_HINT: &str = "移动端 Web 包未构建：运行 scripts/build-mobile-web.sh，或用 --mobile-web-dir / SBOT_MOBILE_WEB_DIR 指定目录。";
const MAX_BODY_BYTES: usize = 1024 * 1024;
// The desktop/mobile clients poll several read-only RPCs per screen, so a
// limit sized for a single request stream rejects normal cockpit use. Keep a
// hard ceiling but leave enough headroom for a 5s dashboard poll plus one
// active task screen.
const REQUEST_LIMIT_PER_MINUTE: usize = 600;
const RATE_WINDOW: Duration = Duration::from_secs(60);
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(25);

type AppState = Arc<ServerState>;

/// TLS configuration for the control-plane listener.
#[derive(Debug, Clone)]
pub struct TlsSettings {
    /// PEM certificate path. Must be paired with `key_path`.
    pub cert_path: Option<PathBuf>,
    /// PEM private key path. Must be paired with `cert_path`.
    pub key_path: Option<PathBuf>,
    /// Generate an in-memory self-signed certificate when no paths are set.
    pub self_signed: bool,
}

impl Default for TlsSettings {
    fn default() -> Self {
        Self {
            cert_path: None,
            key_path: None,
            self_signed: true,
        }
    }
}

/// Static configuration for a [`Server`] instance.
#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub bind: SocketAddr,
    pub local_token: String,
    pub allow_loopback_without_token: bool,
    pub workspace_root: PathBuf,
    /// Daemon data directory. Used by the health center for diagnostics.
    pub data_dir: Option<PathBuf>,
    /// Actual SQLite database path reported by the daemon. The health center
    /// stats this path directly instead of assuming a filename.
    pub database_path: Option<PathBuf>,
    /// Directory holding the built NSH mobile web app (`/m`). When unset the
    /// daemon falls back to `<data_dir>/mobile-web`.
    pub mobile_web_dir: Option<PathBuf>,
    pub model_name: Option<String>,
    pub tls: Option<TlsSettings>,
    /// Remote executor sessions; `None` disables executor RPCs.
    pub executors: Option<Arc<ExecutorHub>>,
    pub public_endpoint: Option<String>,
    /// Selected tunnel mode: `"off"`, `"quick"` or `"named"`.
    pub tunnel_mode: Option<String>,
    /// Whether the selected tunnel mode is demo-only (Quick Tunnel).
    pub tunnel_demo_only: bool,
    pub attention: AttentionConfig,
    pub started_at: Instant,
}

impl ServerConfig {
    /// The directory the mobile web app is served from: the explicit setting,
    /// else `<data_dir>/mobile-web` when a data directory is known.
    pub fn resolved_mobile_web_dir(&self) -> Option<PathBuf> {
        self.mobile_web_dir
            .clone()
            .or_else(|| self.data_dir.as_ref().map(|dir| dir.join("mobile-web")))
    }

    pub fn new(bind: SocketAddr, local_token: impl Into<String>) -> Self {
        Self {
            bind,
            local_token: local_token.into(),
            allow_loopback_without_token: false,
            workspace_root: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
            data_dir: None,
            database_path: None,
            mobile_web_dir: None,
            model_name: None,
            tls: None,
            executors: None,
            public_endpoint: None,
            tunnel_mode: None,
            tunnel_demo_only: false,
            attention: AttentionConfig::default(),
            started_at: Instant::now(),
        }
    }
}

/// Runtime state shared by HTTP, WebSocket and RPC handlers.
pub struct ServerState {
    pub store: Arc<Store>,
    pub engine: Arc<dyn EngineApi>,
    pub authorizer: Arc<Authorizer>,
    pub attention: AttentionConfig,
    pub model_name: Option<String>,
    pub workspace_root: PathBuf,
    /// Daemon data directory when known; used by the health center.
    pub data_dir: Option<PathBuf>,
    /// Actual SQLite database path when known; zero-filename assumptions.
    pub database_path: Option<PathBuf>,
    /// Resolved directory for the built NSH mobile web app (`/m`).
    pub mobile_web_dir: Option<PathBuf>,
    pub tls: bool,
    /// Connected executor sessions, shared with the executor listener.
    pub executors: Option<Arc<ExecutorHub>>,
    pub bind: SocketAddr,
    pub public_endpoint: Option<String>,
    /// Selected tunnel mode: `"off"`, `"quick"` or `"named"`.
    pub tunnel_mode: Option<String>,
    /// Whether the selected tunnel mode is demo-only (Quick Tunnel).
    pub tunnel_demo_only: bool,
    pub started_at: Instant,
    pub rate_limiter: RateLimiter,
    /// Per-source-IP budget for the public webhook ingress routes.
    pub webhook_rate_limiter: RateLimiter,
    webhook_config: Arc<RwLock<WebhookIngressConfig>>,
    pub(crate) webhook_adapters: WebhookAdapterCache,
}

impl ServerState {
    pub fn new(
        store: Arc<Store>,
        engine: Arc<dyn EngineApi>,
        authorizer: Arc<Authorizer>,
        attention: AttentionConfig,
    ) -> Self {
        Self {
            store,
            engine,
            authorizer,
            attention,
            model_name: None,
            workspace_root: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
            data_dir: None,
            database_path: None,
            mobile_web_dir: None,
            tls: false,
            executors: None,
            bind: SocketAddr::from(([127, 0, 0, 1], 8787)),
            public_endpoint: None,
            tunnel_mode: None,
            tunnel_demo_only: false,
            started_at: Instant::now(),
            rate_limiter: RateLimiter::default(),
            webhook_rate_limiter: RateLimiter::new(
                webhooks::WEBHOOK_RATE_LIMIT_PER_MINUTE,
                RATE_WINDOW,
            ),
            webhook_config: Arc::new(RwLock::new(WebhookIngressConfig::from_env())),
            webhook_adapters: WebhookAdapterCache::default(),
        }
    }

    /// Build state from a config, constructing the authorizer from its token.
    pub fn from_config(
        store: Arc<Store>,
        engine: Arc<dyn EngineApi>,
        config: &ServerConfig,
    ) -> Self {
        Self {
            store,
            engine,
            authorizer: Arc::new(Authorizer::new(
                config.local_token.clone(),
                config.allow_loopback_without_token,
            )),
            attention: config.attention.clone(),
            model_name: config.model_name.clone(),
            workspace_root: config.workspace_root.clone(),
            data_dir: config.data_dir.clone(),
            database_path: config.database_path.clone(),
            mobile_web_dir: config.resolved_mobile_web_dir(),
            tls: config.tls.is_some(),
            executors: config.executors.clone(),
            bind: config.bind,
            public_endpoint: config.public_endpoint.clone(),
            tunnel_mode: config.tunnel_mode.clone(),
            tunnel_demo_only: config.tunnel_demo_only,
            started_at: config.started_at,
            rate_limiter: RateLimiter::default(),
            webhook_rate_limiter: RateLimiter::new(
                webhooks::WEBHOOK_RATE_LIMIT_PER_MINUTE,
                RATE_WINDOW,
            ),
            webhook_config: Arc::new(RwLock::new(WebhookIngressConfig::from_env())),
            webhook_adapters: WebhookAdapterCache::default(),
        }
    }

    pub fn with_model_name(mut self, model_name: Option<String>) -> Self {
        self.model_name = model_name;
        self
    }

    pub fn with_data_dir(mut self, data_dir: Option<PathBuf>) -> Self {
        self.data_dir = data_dir;
        self
    }

    pub fn with_database_path(mut self, database_path: Option<PathBuf>) -> Self {
        self.database_path = database_path;
        self
    }

    pub fn with_tls(mut self, tls: bool) -> Self {
        self.tls = tls;
        self
    }

    pub fn with_bind(mut self, bind: SocketAddr) -> Self {
        self.bind = bind;
        self
    }

    pub fn with_public_endpoint(mut self, endpoint: Option<String>) -> Self {
        self.public_endpoint = endpoint;
        self
    }

    /// Refresh the listener-derived fields from a server config.
    pub fn apply_config(&mut self, config: &ServerConfig) {
        self.bind = config.bind;
        self.public_endpoint = config.public_endpoint.clone();
        self.tunnel_mode = config.tunnel_mode.clone();
        self.tunnel_demo_only = config.tunnel_demo_only;
        self.tls = config.tls.is_some();
        self.executors = config.executors.clone();
        self.model_name = config.model_name.clone();
        self.workspace_root = config.workspace_root.clone();
        self.data_dir = config.data_dir.clone();
        self.database_path = config.database_path.clone();
        self.mobile_web_dir = config.resolved_mobile_web_dir();
        self.attention = config.attention.clone();
        self.started_at = config.started_at;
    }

    /// Current inbound webhook configuration.
    pub fn webhook_config(&self) -> WebhookIngressConfig {
        match self.webhook_config.read() {
            Ok(config) => config.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }

    /// Replace the inbound webhook configuration.
    ///
    /// Intended for tests and local configuration overrides. Adapter caches
    /// invalidate themselves when the token or secret differs.
    pub fn set_webhook_config(&self, config: WebhookIngressConfig) {
        match self.webhook_config.write() {
            Ok(mut current) => *current = config,
            Err(poisoned) => *poisoned.into_inner() = config,
        }
    }
}

/// Sliding-window rate limiter keyed by token hash or remote IP.
#[derive(Debug)]
pub struct RateLimiter {
    limit: usize,
    window: Duration,
    entries: Mutex<HashMap<String, VecDeque<Instant>>>,
}

impl RateLimiter {
    pub fn new(limit: usize, window: Duration) -> Self {
        Self {
            limit,
            window,
            entries: Mutex::new(HashMap::new()),
        }
    }

    /// Record a request and return `true` when it may proceed.
    pub fn check(&self, key: &str) -> bool {
        let now = Instant::now();
        let mut entries = match self.entries.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        if entries.len() > 4096 {
            entries.retain(|_, timestamps| {
                timestamps
                    .back()
                    .is_some_and(|last| now.duration_since(*last) < self.window)
            });
        }
        let timestamps = entries.entry(key.to_owned()).or_default();
        while timestamps
            .front()
            .is_some_and(|at| now.duration_since(*at) >= self.window)
        {
            timestamps.pop_front();
        }
        if timestamps.len() >= self.limit {
            return false;
        }
        timestamps.push_back(now);
        true
    }
}

impl Default for RateLimiter {
    fn default() -> Self {
        Self::new(REQUEST_LIMIT_PER_MINUTE, RATE_WINDOW)
    }
}

/// Control-plane server: owns the router and listener configuration.
pub struct Server {
    state: AppState,
    config: ServerConfig,
}

impl Server {
    /// Create a server. When `state` is uniquely owned, listener-derived
    /// fields (bind address, TLS flag, endpoint, model) are refreshed from the
    /// config. Shared state is left untouched; prefer [`Server::from_config`].
    pub fn new(mut state: AppState, config: ServerConfig) -> Self {
        if let Some(state) = Arc::get_mut(&mut state) {
            state.apply_config(&config);
        }
        Self { state, config }
    }

    /// Build a server from its parts, deriving state from `config`.
    pub fn from_config(
        store: Arc<Store>,
        engine: Arc<dyn EngineApi>,
        config: ServerConfig,
    ) -> Self {
        let state = Arc::new(ServerState::from_config(store, engine, &config));
        Self::new(state, config)
    }

    pub fn state(&self) -> &Arc<ServerState> {
        &self.state
    }

    pub fn config(&self) -> &ServerConfig {
        &self.config
    }

    /// Construct the axum router. This is also used by tests through
    /// `tower::ServiceExt::oneshot`.
    pub fn build_router(&self) -> Router {
        Router::new()
            .route("/", get(index_html))
            .route("/index.html", get(index_html))
            .route("/app.js", get(app_js))
            .route("/logic.mjs", get(logic_mjs))
            .route("/styles.css", get(styles_css))
            .route("/tokens.css", get(tokens_css))
            .route("/m", get(mobile_index))
            .route("/m/", get(mobile_index))
            .route("/m/{*path}", get(mobile_asset))
            .route("/api/session", get(api_session))
            .route("/api/pairing/{sid}/qr.svg", get(pairing_qr))
            .route("/rpc", post(rpc_handler))
            .route("/webhook/feishu", post(webhooks::feishu_webhook))
            .route("/webhook/generic", post(webhooks::generic_webhook))
            .route("/ws", get(ws_handler))
            .route("/health", get(health_handler))
            .route("/metrics", get(metrics_handler))
            .fallback(not_found)
            .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
            .layer(middleware::from_fn(secure_headers))
            .with_state(self.state.clone())
    }

    /// Run until the listener fails or the process is stopped.
    pub async fn run(self) -> anyhow::Result<()> {
        let router = self.build_router();
        let bind = self.config.bind;
        tracing::info!(
            addr = %bind,
            tls = self.config.tls.is_some(),
            "sbot control-plane listening"
        );

        match &self.config.tls {
            None => {
                axum_server::bind(bind)
                    .serve(router.into_make_service_with_connect_info::<SocketAddr>())
                    .await?;
            }
            Some(tls) => {
                let rustls = rustls_config(tls).await?;
                axum_server::bind_rustls(bind, rustls)
                    .serve(router.into_make_service_with_connect_info::<SocketAddr>())
                    .await?;
            }
        }
        Ok(())
    }
}

async fn rustls_config(
    settings: &TlsSettings,
) -> anyhow::Result<axum_server::tls_rustls::RustlsConfig> {
    // reqwest and axum-server may pull in both aws-lc-rs and ring. Installing
    // an explicit process-level provider avoids rustls' ambiguous-provider
    // panic at the first handshake.
    static INSTALL_PROVIDER: std::sync::Once = std::sync::Once::new();
    INSTALL_PROVIDER.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
    match (&settings.cert_path, &settings.key_path) {
        (Some(cert), Some(key)) => {
            Ok(axum_server::tls_rustls::RustlsConfig::from_pem_file(cert, key).await?)
        }
        (None, None) if settings.self_signed => {
            let certified = rcgen::generate_simple_self_signed(vec![
                "localhost".to_owned(),
                "127.0.0.1".to_owned(),
                "::1".to_owned(),
            ])?;
            let cert_pem = certified.cert.pem();
            let key_pem = certified.signing_key.serialize_pem();
            Ok(axum_server::tls_rustls::RustlsConfig::from_pem(
                cert_pem.into_bytes(),
                key_pem.into_bytes(),
            )
            .await?)
        }
        _ => anyhow::bail!("TLS requires both cert_path and key_path, or self_signed generation"),
    }
}

/// The local token is available only to loopback callers.
pub fn session_token_for(state: &ServerState, remote: IpAddr) -> Option<&str> {
    if is_loopback(remote) {
        Some(state.authorizer.local_token())
    } else {
        None
    }
}

async fn index_html() -> Response {
    static_response(INDEX_HTML, "text/html; charset=utf-8")
}

async fn app_js() -> Response {
    static_response(APP_JS, "text/javascript; charset=utf-8")
}

async fn logic_mjs() -> Response {
    static_response(LOGIC_MJS, "text/javascript; charset=utf-8")
}

async fn styles_css() -> Response {
    static_response(STYLES_CSS, "text/css; charset=utf-8")
}

async fn tokens_css() -> Response {
    static_response(TOKENS_CSS, "text/css; charset=utf-8")
}

fn static_response(body: &'static str, content_type: &'static str) -> Response {
    (
        [
            (header::CONTENT_TYPE, content_type),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        body,
    )
        .into_response()
}

async fn not_found() -> Response {
    (StatusCode::NOT_FOUND, "not found").into_response()
}

async fn mobile_index(State(state): State<AppState>) -> Response {
    serve_mobile_asset(&state, "").await
}

async fn mobile_asset(State(state): State<AppState>, AxumPath(path): AxumPath<String>) -> Response {
    serve_mobile_asset(&state, &path).await
}

/// Serve the built NSH web app from `mobile_web_dir` under `/m/`.
///
/// Paths are decoded by axum, split on `/`, and rejected when any segment is
/// `..`, empty components are ignored. The final canonical path must still be
/// inside the canonical root, so symlinks cannot escape it. Missing assets
/// with an extension are 404; extensionless app routes fall back to
/// `index.html`; a missing root is 503 with the build command.
async fn serve_mobile_asset(state: &ServerState, relative: &str) -> Response {
    let Some(configured) = state.mobile_web_dir.as_deref() else {
        return mobile_web_unavailable();
    };
    let root = match tokio::fs::canonicalize(configured).await {
        Ok(root) if root.is_dir() => root,
        _ => return mobile_web_unavailable(),
    };
    let Some(relative_path) = sanitize_mobile_path(relative) else {
        return (StatusCode::BAD_REQUEST, "invalid path").into_response();
    };

    let mut target = root.join(&relative_path);
    if relative.is_empty() || relative.ends_with('/') {
        target.push("index.html");
    }
    if matches!(tokio::fs::metadata(&target).await, Ok(meta) if meta.is_dir()) {
        target.push("index.html");
    }

    match tokio::fs::canonicalize(&target).await {
        Ok(path) if path.starts_with(&root) && path.is_file() => {
            match tokio::fs::read(&path).await {
                Ok(bytes) => mobile_file_response(&path, bytes),
                Err(error) => {
                    tracing::warn!(path = %path.display(), error = %error, "failed to read mobile web asset");
                    (StatusCode::INTERNAL_SERVER_ERROR, "failed to read asset").into_response()
                }
            }
        }
        _ => {
            if mobile_app_route(relative) {
                let index = root.join("index.html");
                match tokio::fs::read(&index).await {
                    Ok(bytes) => mobile_file_response(&index, bytes),
                    Err(_) => mobile_web_unavailable(),
                }
            } else {
                (StatusCode::NOT_FOUND, "not found").into_response()
            }
        }
    }
}

fn mobile_web_unavailable() -> Response {
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    (StatusCode::SERVICE_UNAVAILABLE, headers, MOBILE_BUILD_HINT).into_response()
}

/// A relative path with no parent, root or Windows separator components.
fn sanitize_mobile_path(raw: &str) -> Option<PathBuf> {
    if raw.contains('\0') || raw.contains('\\') {
        return None;
    }
    let mut path = PathBuf::new();
    for segment in raw.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." || segment.contains(':') {
            return None;
        }
        path.push(segment);
    }
    Some(path)
}

/// Extensionless paths are client-side routes and get the app shell.
fn mobile_app_route(raw: &str) -> bool {
    if raw.is_empty() || raw.ends_with('/') {
        return true;
    }
    let last = raw.rsplit('/').next().unwrap_or(raw);
    !last.contains('.')
}

fn mobile_file_response(path: &std::path::Path, bytes: Vec<u8>) -> Response {
    let content_type = mobile_content_type(path);
    let is_index = path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name == "index.html");
    let cache = if is_index {
        "no-cache"
    } else {
        "public, max-age=31536000, immutable"
    };
    let mut response = bytes.into_response();
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    response
}

fn mobile_content_type(path: &std::path::Path) -> &'static str {
    match path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("html") | Some("htm") => "text/html; charset=utf-8",
        Some("js") | Some("mjs") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("wasm") => "application/wasm",
        Some("bin") => "application/octet-stream",
        Some("webmanifest") => "application/manifest+json",
        Some("json") | Some("map") => "application/json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        Some("txt") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// Pairing QR code for the desktop cockpit. The QR carries the phone URL
/// with the session id; the 6-digit code stays on the desktop and is typed on
/// the phone, so a leaked screenshot of the QR alone is not enough.
///
/// Unauthenticated on purpose: the desktop renders it through an `<Image>`
/// request that cannot attach the local token. The sid is an unguessable
/// ULID, the URL reveals nothing beyond the already-public endpoint, and the
/// response stops existing once the session is claimed or expires.
async fn pairing_qr(State(state): State<AppState>, AxumPath(sid): AxumPath<String>) -> Response {
    let session = match state.authorizer.pairing().session(&sid) {
        Ok(session) => session,
        Err(_) => return not_found().await,
    };
    if session.claimed || session.revoked || session.expires_at <= Utc::now() {
        return not_found().await;
    }
    let base = session.endpoint.trim_end_matches('/');
    let uri = format!(
        "{base}/m/?sid={}&v={}",
        session.sid, session.protocol_version
    );
    let code = match qrcode::QrCode::new(uri.as_bytes()) {
        Ok(code) => code,
        Err(error) => {
            tracing::error!(%error, "cannot encode pairing QR");
            return (StatusCode::INTERNAL_SERVER_ERROR, "qr error").into_response();
        }
    };
    let svg = code
        .render::<qrcode::render::svg::Color>()
        .min_dimensions(220, 220)
        .dark_color(qrcode::render::svg::Color("#0B0C0E"))
        .light_color(qrcode::render::svg::Color("#FFFFFF"))
        .build();
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "image/svg+xml; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        svg,
    )
        .into_response()
}

async fn api_session(State(state): State<AppState>, request: Request) -> Response {
    let remote = trusted_remote(&request);
    let token = remote.and_then(|remote| session_token_for(&state, remote));
    match token {
        Some(token) => (StatusCode::OK, Json(json!({ "token": token }))).into_response(),
        None => (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "unauthenticated", "code": app_codes::UNAUTHENTICATED })),
        )
            .into_response(),
    }
}

async fn health_handler(
    State(state): State<AppState>,
) -> Json<sbot_protocol::params::ServerHealthResult> {
    Json(sbot_protocol::params::ServerHealthResult {
        ok: true,
        version: env!("CARGO_PKG_VERSION").to_owned(),
        protocol_version: sbot_protocol::PROTOCOL_VERSION,
        uptime_secs: state.started_at.elapsed().as_secs(),
    })
}

async fn metrics_handler(State(state): State<AppState>, request: Request) -> Response {
    if let Err(error) = authorize_metrics(&state, &request) {
        let (status, code, message) = match error {
            AuthError::Capability(_) => (
                StatusCode::FORBIDDEN,
                app_codes::POLICY_DENIED,
                "capability_denied",
            ),
            _ => (
                StatusCode::UNAUTHORIZED,
                app_codes::UNAUTHENTICATED,
                "unauthenticated",
            ),
        };
        return (status, Json(json!({ "error": message, "code": code }))).into_response();
    }

    match crate::metrics::render(&state).await {
        Ok(body) => (
            [
                (header::CONTENT_TYPE, crate::metrics::CONTENT_TYPE),
                (header::CACHE_CONTROL, "no-store"),
            ],
            body,
        )
            .into_response(),
        Err(error) => {
            tracing::warn!(error = %error, "metrics collection failed");
            (StatusCode::INTERNAL_SERVER_ERROR, "metrics unavailable\n").into_response()
        }
    }
}

/// Metrics are readable with the local token, from loopback, or with a paired
/// token that carries `task.read`. Everything else is rejected.
fn authorize_metrics(state: &ServerState, request: &Request) -> Result<(), AuthError> {
    let remote = trusted_remote(request);
    let token = extract_token(request.headers(), request.uri().query());
    match state.authorizer.authorize(token.as_deref(), remote) {
        Ok(context) => {
            if !context.local {
                context.require("task.read")?;
            }
            Ok(())
        }
        Err(AuthError::Missing) if token.is_none() && remote.is_some_and(is_loopback) => Ok(()),
        Err(error) => Err(error),
    }
}

async fn rpc_handler(State(state): State<AppState>, request: Request) -> Response {
    let remote = trusted_remote(&request);
    let rate_ip = request_ip(&request);
    let headers = request.headers().clone();
    let query = request.uri().query().map(str::to_owned);
    let body = match axum::body::to_bytes(request.into_body(), MAX_BODY_BYTES).await {
        Ok(body) => body,
        Err(_) => {
            return (
                StatusCode::PAYLOAD_TOO_LARGE,
                Json(RpcResponse::failure(
                    RequestId::Null,
                    RpcError::new(app_codes::BAD_PARAMS, "request_too_large"),
                )),
            )
                .into_response();
        }
    };

    let request: RpcRequest = match serde_json::from_slice(&body) {
        Ok(request) => request,
        Err(_) => {
            return Json(RpcResponse::failure(
                RequestId::Null,
                RpcError::new(PARSE_ERROR, "parse_error"),
            ))
            .into_response();
        }
    };

    let token = extract_token(&headers, query.as_deref());
    if !state
        .rate_limiter
        .check(&rate_key(token.as_deref(), rate_ip))
    {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(RpcResponse::failure(
                request.id,
                RpcError::new(app_codes::RATE_LIMITED, "rate_limited"),
            )),
        )
            .into_response();
    }

    let context = match authenticate(&state, token.as_deref(), remote) {
        Ok(context) => context,
        Err(error) => {
            // Pairing claim is the only public method; it is still protected by
            // the sid + one-time code and the per-session attempt cap.
            if request.method == methods::PAIRING_CLAIM
                && token.is_none()
                && matches!(error, AuthError::Missing)
            {
                AuthContext::public()
            } else {
                return (
                    StatusCode::UNAUTHORIZED,
                    Json(RpcResponse::failure(request.id, auth_error(error))),
                )
                    .into_response();
            }
        }
    };

    let response = dispatch(&state, context, request).await;
    (StatusCode::OK, Json(response)).into_response()
}

#[derive(Debug, Deserialize, Default)]
struct WsQuery {
    #[serde(default)]
    token: Option<String>,
}

async fn ws_handler(
    State(state): State<AppState>,
    ws: WebSocketUpgrade,
    Query(query): Query<WsQuery>,
    headers: HeaderMap,
    request: Request,
) -> Response {
    let remote = trusted_remote(&request);
    let rate_ip = request_ip(&request);
    let token = query.token.or_else(|| extract_token(&headers, None));

    if !state
        .rate_limiter
        .check(&rate_key(token.as_deref(), rate_ip))
    {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({
                "error": "rate_limited",
                "code": app_codes::RATE_LIMITED,
            })),
        )
            .into_response();
    }

    match authenticate(&state, token.as_deref(), remote) {
        Ok(context) => ws.on_upgrade(move |socket| websocket_session(state, socket, context)),
        Err(error) => (
            StatusCode::UNAUTHORIZED,
            Json(json!({
                "error": auth_error(error).message,
                "code": app_codes::UNAUTHENTICATED,
            })),
        )
            .into_response(),
    }
}

async fn websocket_session(state: AppState, socket: WebSocket, context: AuthContext) {
    let (mut sender, mut receiver) = socket.split();
    let mut events = state.engine.subscribe();
    let mut heartbeat = tokio::time::interval(HEARTBEAT_INTERVAL);
    heartbeat.tick().await;

    loop {
        tokio::select! {
            incoming = receiver.next() => {
                match incoming {
                    Some(Ok(WsMessage::Text(text))) => {
                        let response = inbound_response(&state, &context, text.as_str()).await;
                        if !send_json(&mut sender, &response).await {
                            break;
                        }
                    }
                    Some(Ok(WsMessage::Ping(payload))) => {
                        if sender.send(WsMessage::Pong(payload)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(WsMessage::Close(_))) | None => break,
                    Some(Ok(_)) => {}
                    Some(Err(_)) => break,
                }
            }
            event = events.recv() => {
                match event {
                    Ok(envelope) => {
                        if !sbot_protocol::is_client_visible(envelope.kind) {
                            continue;
                        }
                        let push = sbot_protocol::event_push(&envelope);
                        if !send_json(&mut sender, &push).await {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        let seq = latest_seq(&state).await;
                        if !send_json(&mut sender, &sbot_protocol::heartbeat(seq)).await {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
            _ = heartbeat.tick() => {
                let seq = latest_seq(&state).await;
                if !send_json(&mut sender, &sbot_protocol::heartbeat(seq)).await {
                    break;
                }
            }
        }
    }

    let _ = sender.close().await;
}

async fn inbound_response(state: &ServerState, context: &AuthContext, text: &str) -> RpcResponse {
    let request: RpcRequest = match serde_json::from_str(text) {
        Ok(request) => request,
        Err(_) => {
            return RpcResponse::failure(
                RequestId::Null,
                RpcError::new(PARSE_ERROR, "parse_error"),
            );
        }
    };
    if request.method == methods::HEARTBEAT {
        let seq = latest_seq(state).await;
        return RpcResponse::success(request.id, json!({ "latest_seq": seq }));
    }
    dispatch(state, context.clone(), request).await
}

async fn send_json<S>(sender: &mut S, value: &impl serde::Serialize) -> bool
where
    S: SinkExt<WsMessage> + Unpin,
{
    match serde_json::to_string(value) {
        Ok(payload) => sender.send(WsMessage::Text(payload.into())).await.is_ok(),
        Err(_) => false,
    }
}

async fn latest_seq(state: &ServerState) -> u64 {
    let Ok(workspace) = state.store.get_or_create_default_workspace().await else {
        return 0;
    };
    state.store.latest_seq(workspace.id).await.unwrap_or(0)
}

fn remote_ip(request: &Request) -> Option<IpAddr> {
    request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|info| info.0.ip())
}

/// Whether the request traversed a reverse proxy or tunnel.
///
/// A local `cloudflared` connects from loopback, so trusting connect-info alone
/// would hand the local admin token to remote tunnel users. Proxy headers
/// always force remote (untrusted) classification for authentication, while
/// still allowing explicit bearer tokens.
fn is_proxied(headers: &HeaderMap) -> bool {
    [
        "cf-connecting-ip",
        "cf-ray",
        "x-forwarded-for",
        "forwarded",
        "x-real-ip",
    ]
    .iter()
    .any(|name| headers.contains_key(*name))
}

fn trusted_remote(request: &Request) -> Option<IpAddr> {
    if is_proxied(request.headers()) {
        None
    } else {
        remote_ip(request)
    }
}

/// Best-effort client address for rate limiting. Proxy headers are not trusted
/// for authorization, only used to avoid one shared bucket for all tunnel users.
pub(crate) fn request_ip(request: &Request) -> Option<IpAddr> {
    let headers = request.headers();
    for name in ["cf-connecting-ip", "x-real-ip"] {
        if let Some(ip) = headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.trim().parse::<IpAddr>().ok())
        {
            return Some(ip);
        }
    }
    if let Some(ip) = headers
        .get("x-forwarded-for")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(',').next())
        .and_then(|value| value.trim().parse::<IpAddr>().ok())
    {
        return Some(ip);
    }
    remote_ip(request)
}

fn authenticate(
    state: &ServerState,
    token: Option<&str>,
    remote: Option<IpAddr>,
) -> Result<AuthContext, AuthError> {
    state.authorizer.authorize(token, remote)
}

pub(crate) fn auth_error(error: AuthError) -> RpcError {
    match error {
        AuthError::Missing => RpcError::new(app_codes::UNAUTHENTICATED, "unauthenticated"),
        AuthError::Invalid => RpcError::new(app_codes::UNAUTHENTICATED, "invalid_token"),
        AuthError::ReauthRequired => RpcError::new(app_codes::TOKEN_EXPIRED, "reauth_required"),
        AuthError::Capability(_) => RpcError::new(app_codes::POLICY_DENIED, "capability_denied"),
        AuthError::LocalOnly => RpcError::new(app_codes::POLICY_DENIED, "local_only"),
    }
}

fn rate_key(token: Option<&str>, remote: Option<IpAddr>) -> String {
    match token {
        Some(token) => format!("token:{}", crate::pairing::hash_token(token)),
        None => match remote {
            Some(remote) => format!("ip:{remote}"),
            None => "anonymous".to_owned(),
        },
    }
}

fn extract_token(headers: &HeaderMap, query: Option<&str>) -> Option<String> {
    if let Some(value) = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
    {
        let value = value.trim();
        let token = value
            .strip_prefix("Bearer ")
            .or_else(|| value.strip_prefix("bearer "))
            .map(str::trim);
        if let Some(token) = token.filter(|token| !token.is_empty()) {
            return Some(token.to_owned());
        }
    }
    if let Some(token) = headers
        .get("x-sbot-token")
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|token| !token.is_empty())
    {
        return Some(token.to_owned());
    }
    if let Some(query) = query {
        for pair in query.split('&') {
            let Some((key, value)) = pair.split_once('=') else {
                continue;
            };
            if key == "token" && !value.is_empty() {
                return Some(percent_decode(value));
            }
        }
    }
    None
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut decoded = String::with_capacity(value.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' if index + 2 < bytes.len()
                && bytes[index + 1].is_ascii_hexdigit()
                && bytes[index + 2].is_ascii_hexdigit() =>
            {
                let hex = &value[index + 1..index + 3];
                if let Ok(byte) = u8::from_str_radix(hex, 16) {
                    decoded.push(byte as char);
                    index += 3;
                } else {
                    decoded.push('%');
                    index += 1;
                }
            }
            b'+' => {
                decoded.push(' ');
                index += 1;
            }
            _ => {
                let Some(character) = value[index..].chars().next() else {
                    break;
                };
                decoded.push(character);
                index += character.len_utf8();
            }
        }
    }
    decoded
}

async fn secure_headers(request: Request, next: Next) -> Response {
    let path = request.uri().path().to_owned();
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    let csp = if path == "/m" || path.starts_with("/m/") {
        MOBILE_CONTENT_SECURITY_POLICY
    } else {
        CONTENT_SECURITY_POLICY
    };
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(csp),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        header::HeaderName::from_static("permissions-policy"),
        HeaderValue::from_static("camera=(), microphone=(), geolocation=()"),
    );
    if path.starts_with("/api") || path == "/rpc" {
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    response
}

#[cfg(test)]
mod tls_tests {
    use super::*;

    #[tokio::test]
    async fn self_signed_rustls_config_builds_with_explicit_provider() {
        let settings = TlsSettings {
            cert_path: None,
            key_path: None,
            self_signed: true,
        };
        let config = rustls_config(&settings).await;
        assert!(
            config.is_ok(),
            "self-signed rustls config failed: {config:?}"
        );
    }
}
