//! Optional Cloudflare Tunnel management.
//!
//! The M1 product supports an outbound `cloudflared` Quick Tunnel for demos and
//! a Named Tunnel for everyday remote access. Starting a tunnel is always an
//! explicit operator action: this module never spawns a process on its own.
//! Tokens and cloudflared credentials are never logged, never placed in argv,
//! and never stored in status values.

use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::Serialize;
use thiserror::Error;
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::process::{Child, Command};
use tokio_util::sync::CancellationToken;

use crate::tunnel_token::{ResolvedToken, TunnelTokenStore};

const START_TIMEOUT: Duration = Duration::from_secs(15);
const START_POLL: Duration = Duration::from_millis(500);

/// Maximum time a single Named Tunnel health probe may take.
const HEALTH_PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// Restart backoff is capped at one minute even with many attempts.
const MAX_RESTART_BACKOFF: Duration = Duration::from_secs(60);

/// Clamp on the exponential backoff shift so the calculation cannot overflow.
const MAX_BACKOFF_EXPONENT: u32 = 16;

/// Environment variable used to hand the tunnel token to cloudflared.
///
/// The token is passed through the child environment instead of argv so it is
/// not visible in process listings.
const TUNNEL_TOKEN_ENV: &str = "TUNNEL_TOKEN";

/// Default environment variable consulted for a Named Tunnel token.
pub const DEFAULT_TOKEN_ENV: &str = "CLOUDFLARED_TOKEN";

/// Guardrail note attached to every Quick Tunnel status.
///
/// Quick Tunnels use a random `trycloudflare.com` URL provided without an SLA or
/// uptime guarantee. The product must label them as demo-only wherever tunnel
/// status is displayed.
pub const QUICK_TUNNEL_DEMO_NOTE: &str =
    "Quick Tunnel is for demos only: random URL, no SLA, and no uptime guarantee.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TunnelState {
    /// No tunnel has been requested.
    Disabled,
    /// `cloudflared` is not installed or not executable.
    Unsupported,
    /// The process is running but the public URL has not been seen yet.
    Starting,
    /// The process is running and the public URL is known.
    Running,
    /// The process exited or failed to start.
    Failed,
    /// The tunnel was stopped by the operator.
    Stopped,
}

#[derive(Debug, Clone, Serialize)]
pub struct TunnelStatus {
    pub state: TunnelState,
    pub url: Option<String>,
    pub message: Option<String>,
    pub binary: Option<String>,
    /// Quick Tunnels are always demo-only: random URL, no SLA, no uptime guarantee.
    pub demo_only: bool,
    /// Operator-facing guardrail note; `Some` for every Quick Tunnel status.
    pub note: Option<String>,
}

impl TunnelStatus {
    pub fn is_running(&self) -> bool {
        matches!(self.state, TunnelState::Starting | TunnelState::Running)
    }
}

/// Configuration for a Cloudflare Named Tunnel.
///
/// The token itself is never stored here: it is read from `token_env` only when
/// the tunnel is started.
///
/// A running Named Tunnel is supervised: `cloudflared` exits are detected by
/// [`TunnelManager::named_status`] and restarted with exponential backoff, and
/// (when health checks are enabled) repeated health probe failures also trigger
/// a restart. Health checks are enabled when `auto_restart` is true and either
/// `health_url` is set or `health_path` is non-empty. Setting `health_path` to
/// an empty string while leaving `health_url` unset disables health probing.
#[derive(Debug, Clone)]
pub struct NamedTunnelConfig {
    /// Public hostname, for example `sbot.example.com`. No scheme or path.
    pub hostname: String,
    /// Environment variable holding the tunnel token.
    pub token_env: String,
    /// Optional file holding the tunnel token.
    ///
    /// Used when the environment variable is unset and the keychain has no
    /// entry.
    pub token_file: Option<PathBuf>,
    /// Try the OS keychain before the token file.
    pub use_keychain: bool,
    /// Optional explicit `cloudflared` binary path.
    pub cloudflared_path: Option<PathBuf>,
    /// Additional `cloudflared` arguments, validated to reject token options.
    pub extra_args: Vec<String>,
    /// Restart `cloudflared` after it exits or fails health checks.
    pub auto_restart: bool,
    /// Explicit health check URL; overrides `health_path` derivation when set.
    pub health_url: Option<String>,
    /// Path appended to `https://{hostname}` when `health_url` is `None`.
    ///
    /// The default is `/health`. An empty path disables derived health checks.
    pub health_path: String,
    /// Delay between health probes while the tunnel is running.
    pub health_interval: Duration,
    /// Consecutive failed probes required before restarting `cloudflared`.
    pub health_failures_before_restart: u32,
    /// Maximum number of automatic restarts before giving up.
    pub max_restarts: u32,
    /// Base restart delay; doubled per attempt and capped at 60 seconds.
    pub restart_backoff: Duration,
}

impl Default for NamedTunnelConfig {
    fn default() -> Self {
        Self {
            hostname: String::new(),
            token_env: DEFAULT_TOKEN_ENV.to_owned(),
            token_file: None,
            use_keychain: false,
            cloudflared_path: None,
            extra_args: Vec::new(),
            auto_restart: true,
            health_url: None,
            health_path: "/health".to_owned(),
            health_interval: Duration::from_secs(30),
            health_failures_before_restart: 3,
            max_restarts: 5,
            restart_backoff: Duration::from_secs(1),
        }
    }
}

impl NamedTunnelConfig {
    pub fn new(hostname: impl Into<String>) -> Self {
        Self {
            hostname: hostname.into(),
            ..Self::default()
        }
    }

    pub fn with_token_env(mut self, token_env: impl Into<String>) -> Self {
        self.token_env = token_env.into();
        self
    }

    pub fn with_token_file(mut self, path: impl Into<PathBuf>) -> Self {
        self.token_file = Some(path.into());
        self
    }

    pub fn with_keychain(mut self, use_keychain: bool) -> Self {
        self.use_keychain = use_keychain;
        self
    }

    pub fn with_cloudflared_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.cloudflared_path = Some(path.into());
        self
    }

    pub fn with_extra_args<I, S>(mut self, extra_args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.extra_args = extra_args.into_iter().map(Into::into).collect();
        self
    }

    pub fn with_auto_restart(mut self, auto_restart: bool) -> Self {
        self.auto_restart = auto_restart;
        self
    }

    pub fn with_health_url(mut self, health_url: impl Into<String>) -> Self {
        self.health_url = Some(health_url.into());
        self
    }

    pub fn with_health_path(mut self, health_path: impl Into<String>) -> Self {
        self.health_path = health_path.into();
        self
    }

    pub fn with_health_interval(mut self, health_interval: Duration) -> Self {
        self.health_interval = health_interval;
        self
    }

    pub fn with_health_failures(mut self, failures: u32) -> Self {
        self.health_failures_before_restart = failures;
        self
    }

    pub fn with_max_restarts(mut self, max_restarts: u32) -> Self {
        self.max_restarts = max_restarts;
        self
    }

    pub fn with_restart_backoff(mut self, restart_backoff: Duration) -> Self {
        self.restart_backoff = restart_backoff;
        self
    }

    /// Resolve the health check URL, deriving it from the hostname when needed.
    ///
    /// Returns `None` when health checks are disabled (`health_url` is unset and
    /// `health_path` is empty).
    pub fn health_check_url(&self) -> Option<String> {
        if let Some(health_url) = &self.health_url {
            return Some(health_url.clone());
        }
        if self.health_path.is_empty() {
            return None;
        }
        Some(format!("https://{}{}", self.hostname, self.health_path))
    }

    /// Whether health probing is active (`auto_restart` plus a usable URL).
    fn health_probing_enabled(&self) -> bool {
        self.auto_restart && self.health_check_url().is_some()
    }

    /// Validate the hostname, token variable name, supervisor settings and
    /// extra arguments.
    pub fn validate(&self) -> Result<(), TunnelError> {
        validate_named_hostname(&self.hostname)?;
        if self.token_env.trim().is_empty() {
            return Err(TunnelError::Config(
                "token environment variable name must not be empty".to_owned(),
            ));
        }
        if self.token_env.contains('=') || self.token_env.contains('\0') {
            return Err(TunnelError::Config(
                "token environment variable name is invalid".to_owned(),
            ));
        }
        if let Some(token_file) = &self.token_file
            && token_file.as_os_str().is_empty()
        {
            return Err(TunnelError::Config(
                "token file path must not be empty".to_owned(),
            ));
        }
        if self.health_interval.is_zero() {
            return Err(TunnelError::Config(
                "health check interval must be greater than zero".to_owned(),
            ));
        }
        if self.health_failures_before_restart == 0 {
            return Err(TunnelError::Config(
                "health failure threshold must be at least 1".to_owned(),
            ));
        }
        match &self.health_url {
            Some(health_url) => validate_health_url(health_url)?,
            // An empty path disables derived health checks rather than failing.
            None if !self.health_path.is_empty() => validate_health_path(&self.health_path)?,
            None => {}
        }
        validate_extra_args(&self.extra_args)
    }
}

impl From<&NamedTunnelConfig> for NamedTunnelConfig {
    fn from(config: &NamedTunnelConfig) -> Self {
        config.clone()
    }
}

/// Status of a Named Tunnel, safe to serialize and display.
#[derive(Debug, Clone, Serialize)]
pub struct NamedTunnelStatus {
    pub state: TunnelState,
    pub url: Option<String>,
    pub hostname: String,
    pub message: Option<String>,
    pub binary: Option<String>,
    /// Named Tunnels are not demo-only: the hostname is stable and operator-owned.
    pub demo_only: bool,
    /// Optional availability note; `None` for Named Tunnels.
    pub note: Option<String>,
    /// Number of automatic restarts performed in this supervision run.
    pub restarts: u32,
    /// When the most recent automatic restart was attempted.
    pub last_restart_at: Option<DateTime<Utc>>,
    /// Last supervisor or process error, safe to display (never the token).
    pub last_error: Option<String>,
    /// True while the process is alive and the latest health probe passed (or
    /// health probing is disabled).
    pub healthy: bool,
}

impl NamedTunnelStatus {
    pub fn is_running(&self) -> bool {
        matches!(self.state, TunnelState::Starting | TunnelState::Running)
    }
}

#[derive(Debug, Error)]
pub enum TunnelError {
    #[error("cloudflared is not installed or not executable: {0}")]
    Unsupported(String),
    #[error("a tunnel process is already running")]
    AlreadyRunning,
    #[error("failed to start cloudflared: {0}")]
    Spawn(String),
    #[error("invalid tunnel configuration: {0}")]
    Config(String),
    #[error("tunnel token storage I/O failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("tunnel manager lock is poisoned")]
    Lock,
}

/// Token wrapper whose `Debug` and `Display` output is always redacted.
#[derive(Clone)]
pub struct RedactedToken(String);

impl RedactedToken {
    pub(crate) fn new(value: String) -> Self {
        Self(value)
    }

    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for RedactedToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("RedactedToken([redacted])")
    }
}

impl fmt::Display for RedactedToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("[redacted]")
    }
}

#[derive(Debug)]
struct Inner {
    child: Option<Child>,
    state: TunnelState,
    url: Option<String>,
    hostname: Option<String>,
    message: Option<String>,
    binary: Option<PathBuf>,
    /// Configuration of the supervised Named Tunnel, retained across restarts.
    named_config: Option<NamedTunnelConfig>,
    /// Token used to respawn `cloudflared`; cleared when the tunnel is stopped.
    token: Option<RedactedToken>,
    /// Cancellation handle for the supervisor task.
    supervisor: Option<CancellationToken>,
    /// Restarts performed in the current supervision run.
    restarts: u32,
    /// Timestamp of the most recent restart attempt.
    last_restart_at: Option<DateTime<Utc>>,
    /// Most recent supervisor or process error.
    last_error: Option<String>,
    /// Whether the process is alive and the latest health probe passed.
    healthy: bool,
}

impl Default for Inner {
    fn default() -> Self {
        Self {
            child: None,
            state: TunnelState::Disabled,
            url: None,
            hostname: None,
            message: None,
            binary: None,
            named_config: None,
            token: None,
            supervisor: None,
            restarts: 0,
            last_restart_at: None,
            last_error: None,
            healthy: false,
        }
    }
}

/// Manages a single Quick Tunnel process for a local control-plane port.
#[derive(Debug, Clone)]
pub struct TunnelManager {
    port: u16,
    configured_path: Option<PathBuf>,
    inner: Arc<Mutex<Inner>>,
}

impl TunnelManager {
    pub fn new(port: u16) -> Self {
        Self {
            port,
            configured_path: None,
            inner: Arc::new(Mutex::new(Inner::default())),
        }
    }

    pub fn with_cloudflared_path(port: u16, path: impl Into<PathBuf>) -> Self {
        Self {
            port,
            configured_path: Some(path.into()),
            inner: Arc::new(Mutex::new(Inner::default())),
        }
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Locate `cloudflared` from the configured path or `PATH`.
    pub fn detect_cloudflared(&self) -> Option<PathBuf> {
        if let Some(path) = &self.configured_path {
            return executable(path).then(|| path.clone());
        }
        let paths = std::env::var_os("PATH")?;
        detect_in_directories(std::env::split_paths(&paths))
    }

    /// Resolve `cloudflared`, preferring a per-start explicit path over the
    /// manager's configured path, then `PATH`.
    fn resolve_cloudflared(&self, configured: Option<&Path>) -> Option<PathBuf> {
        match configured {
            Some(path) => executable(path).then(|| path.to_path_buf()),
            None => self.detect_cloudflared(),
        }
    }

    /// Current state, reaping an exited process if necessary.
    pub fn status(&self) -> TunnelStatus {
        let mut inner = match self.inner.lock() {
            Ok(inner) => inner,
            Err(poisoned) => poisoned.into_inner(),
        };
        reap_locked(&mut inner);
        TunnelStatus {
            state: inner.state,
            url: inner.url.clone(),
            message: inner.message.clone(),
            binary: inner.binary.as_ref().map(|path| path.display().to_string()),
            demo_only: true,
            note: Some(QUICK_TUNNEL_DEMO_NOTE.to_owned()),
        }
    }

    /// Current Named Tunnel status, reaping an exited process if necessary.
    pub fn named_status(&self) -> NamedTunnelStatus {
        let mut inner = match self.inner.lock() {
            Ok(inner) => inner,
            Err(poisoned) => poisoned.into_inner(),
        };
        reap_locked(&mut inner);
        named_snapshot(&inner)
    }

    /// Alias for [`TunnelManager::named_status`].
    pub fn status_named(&self) -> NamedTunnelStatus {
        self.named_status()
    }

    /// Start `cloudflared tunnel --url http://127.0.0.1:<port>`.
    ///
    /// Returns once the `https://*.trycloudflare.com` URL is observed or the
    /// startup deadline elapses. The process keeps running until [`stop`].
    pub async fn start_quick(&self) -> Result<TunnelStatus, TunnelError> {
        if self.status().is_running() {
            return Err(TunnelError::AlreadyRunning);
        }
        let binary = match self.detect_cloudflared() {
            Some(binary) => binary,
            None => {
                let message =
                    "cloudflared is not installed; remote tunneling is unavailable".to_owned();
                let mut inner = self.lock()?;
                inner.state = TunnelState::Unsupported;
                inner.message = Some(message.clone());
                return Err(TunnelError::Unsupported(message));
            }
        };

        self.begin_start(None, Some(binary.clone()))?;

        let mut command = Command::new(&binary);
        command
            .arg("tunnel")
            .arg("--url")
            .arg(format!("http://127.0.0.1:{}", self.port))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let mut child = command
            .spawn()
            .map_err(|error| TunnelError::Spawn(error.to_string()))?;
        let stderr = child.stderr.take();
        let stdout = child.stdout.take();

        {
            let mut inner = self.lock()?;
            inner.child = Some(child);
        }
        if let Some(stderr) = stderr {
            spawn_reader(stderr, self.inner.clone());
        }
        if let Some(stdout) = stdout {
            spawn_reader(stdout, self.inner.clone());
        }

        let deadline = tokio::time::Instant::now() + START_TIMEOUT;
        loop {
            let status = self.status();
            if status.url.is_some() || matches!(status.state, TunnelState::Failed) {
                return Ok(status);
            }
            if tokio::time::Instant::now() >= deadline {
                return Ok(status);
            }
            tokio::time::sleep(START_POLL).await;
        }
    }

    /// Start a Cloudflare Named Tunnel.
    ///
    /// The token is resolved in this order: the configured environment
    /// variable, the OS keychain (when enabled), then the configured token
    /// file. It is passed to the child through the `TUNNEL_TOKEN` environment
    /// variable, never through argv. The public URL is `https://{hostname}`
    /// once the process is alive.
    ///
    /// A supervisor task watches the child process and, when enabled, probes
    /// the health endpoint. It restarts `cloudflared` with exponential backoff
    /// until `max_restarts` is reached or [`TunnelManager::stop`] cancels it.
    pub async fn start_named(
        &self,
        config: impl Into<NamedTunnelConfig>,
    ) -> Result<NamedTunnelStatus, TunnelError> {
        let config = config.into();
        config.validate()?;

        if self.status().is_running() {
            return Err(TunnelError::AlreadyRunning);
        }

        let resolved = resolve_token(&config)?;
        tracing::debug!(
            hostname = %config.hostname,
            source = %resolved.source,
            "Named Tunnel token resolved"
        );
        self.launch_named(config, resolved.token).await
    }

    /// Replace the stored Named Tunnel token and restart the tunnel.
    ///
    /// The current tunnel is stopped first, the new token is saved through the
    /// configured store (keychain or file), and `cloudflared` is started with
    /// the explicit token so a stale environment value cannot win. Restart
    /// counters describe the new run and start at zero.
    pub async fn rotate_named_token(
        &self,
        config: impl Into<NamedTunnelConfig>,
        new_token: impl Into<String>,
    ) -> Result<NamedTunnelStatus, TunnelError> {
        let config = config.into();
        config.validate()?;
        let new_token = new_token.into();
        let new_token = new_token.trim().to_owned();

        // Stop unconditionally: this cancels a supervisor that may be in its
        // restart backoff, so it cannot relaunch with the old token while the
        // new one is being saved.
        self.stop()?;
        let store = TunnelTokenStore::from_named_config(&config);
        let source = store.save(&new_token)?;
        tracing::info!(
            hostname = %config.hostname,
            source = %source,
            "Named Tunnel token rotated"
        );
        self.launch_named(config, RedactedToken::new(new_token))
            .await
    }

    /// Revoke the stored Named Tunnel token and stop the tunnel.
    ///
    /// Restart counters are retained for diagnostics.
    pub async fn revoke_named_token(
        &self,
        config: impl Into<NamedTunnelConfig>,
    ) -> Result<NamedTunnelStatus, TunnelError> {
        let config = config.into();
        config.validate()?;
        self.stop()?;
        let store = TunnelTokenStore::from_named_config(&config);
        let removed = store.delete()?;
        tracing::info!(
            hostname = %config.hostname,
            removed,
            "Named Tunnel token revoked"
        );
        Ok(self.named_status())
    }

    /// Start `cloudflared` with an already resolved token.
    async fn launch_named(
        &self,
        config: NamedTunnelConfig,
        token: RedactedToken,
    ) -> Result<NamedTunnelStatus, TunnelError> {
        config.validate()?;

        if self.status().is_running() {
            return Err(TunnelError::AlreadyRunning);
        }

        let binary = match self.resolve_cloudflared(config.cloudflared_path.as_deref()) {
            Some(binary) => binary,
            None => {
                let message = format!(
                    "cloudflared is not installed; named tunnel for {} is unavailable",
                    config.hostname
                );
                if let Ok(mut inner) = self.inner.lock() {
                    inner.state = TunnelState::Unsupported;
                    inner.url = None;
                    inner.hostname = Some(config.hostname.clone());
                    inner.message = Some(message.clone());
                    inner.binary = None;
                    inner.healthy = false;
                }
                return Err(TunnelError::Unsupported(message));
            }
        };

        self.begin_start(Some(config.hostname.clone()), Some(binary.clone()))?;

        {
            let mut inner = self.lock()?;
            // An explicit operator start begins a fresh supervision run.
            // Supervisor restarts never call `begin_start`, so the counters are
            // only reset here.
            inner.restarts = 0;
            inner.last_restart_at = None;
            inner.last_error = None;
            inner.healthy = false;
            inner.named_config = Some(config.clone());
            inner.token = Some(token.clone());
            if let Err(error) = spawn_named_child_locked(&mut inner, &config, &token, &binary) {
                // Do not retain the token when the tunnel never came up.
                inner.token = None;
                return Err(error);
            }
            let status = named_snapshot(&inner);
            drop(inner);
            spawn_named_supervisor(self.clone(), config, token, binary);
            Ok(status)
        }
    }

    /// Stop the tunnel process and mark the manager stopped.
    ///
    /// Cancels any supervisor task before killing the child so no automatic
    /// restart can race with the operator's stop request.
    pub fn stop(&self) -> Result<TunnelStatus, TunnelError> {
        let mut inner = self.lock()?;
        if let Some(supervisor) = inner.supervisor.take() {
            supervisor.cancel();
        }
        if let Some(mut child) = inner.child.take() {
            let _ = child.start_kill();
            let _ = child.try_wait();
        }
        inner.state = TunnelState::Stopped;
        inner.url = None;
        inner.message = Some("tunnel stopped".to_owned());
        // Drop the token immediately on stop; keep restart counters for
        // diagnostics because they describe the run that just ended.
        inner.token = None;
        inner.healthy = false;
        Ok(TunnelStatus {
            state: inner.state,
            url: None,
            message: inner.message.clone(),
            binary: inner.binary.as_ref().map(|path| path.display().to_string()),
            demo_only: true,
            note: Some(QUICK_TUNNEL_DEMO_NOTE.to_owned()),
        })
    }

    /// Atomically claim the single tunnel slot and mark it starting.
    fn begin_start(
        &self,
        hostname: Option<String>,
        binary: Option<PathBuf>,
    ) -> Result<(), TunnelError> {
        let mut inner = self.lock()?;
        reap_locked(&mut inner);
        if inner.child.is_some()
            || matches!(inner.state, TunnelState::Starting | TunnelState::Running)
        {
            return Err(TunnelError::AlreadyRunning);
        }
        if let Some(supervisor) = inner.supervisor.take() {
            supervisor.cancel();
        }
        inner.state = TunnelState::Starting;
        inner.url = None;
        inner.hostname = hostname;
        inner.message = None;
        inner.binary = binary;
        inner.named_config = None;
        inner.token = None;
        inner.healthy = false;
        Ok(())
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Inner>, TunnelError> {
        self.inner.lock().map_err(|_| TunnelError::Lock)
    }
}

/// Reap an exited child and surface it as failed unless stopped by the operator.
fn reap_locked(inner: &mut Inner) {
    let exited = inner
        .child
        .as_mut()
        .and_then(|child| child.try_wait().ok())
        .flatten();
    if let Some(exit) = exited {
        inner.child = None;
        inner.healthy = false;
        if !matches!(inner.state, TunnelState::Stopped) {
            inner.state = TunnelState::Failed;
            let message = format!("cloudflared exited: {exit}");
            inner.message = Some(message.clone());
            inner.last_error = Some(message);
        }
    }
}

fn named_snapshot(inner: &Inner) -> NamedTunnelStatus {
    NamedTunnelStatus {
        state: inner.state,
        url: inner.url.clone(),
        hostname: inner.hostname.clone().unwrap_or_default(),
        message: inner.message.clone(),
        binary: inner.binary.as_ref().map(|path| path.display().to_string()),
        demo_only: false,
        note: None,
        restarts: inner.restarts,
        last_restart_at: inner.last_restart_at,
        last_error: inner.last_error.clone(),
        healthy: inner.healthy,
    }
}

/// Spawn `cloudflared run` for a Named Tunnel while the caller holds the lock.
///
/// The single tunnel slot must already be claimed. On success the child, URL
/// and liveness flag are recorded in `inner`; on failure the slot is marked
/// `Failed` and the token stays untouched so a supervisor may retry.
fn spawn_named_child_locked(
    inner: &mut Inner,
    config: &NamedTunnelConfig,
    token: &RedactedToken,
    binary: &Path,
) -> Result<(), TunnelError> {
    let mut command = Command::new(binary);
    command
        .arg("tunnel")
        .arg("--no-autoupdate")
        .arg("run")
        .env(TUNNEL_TOKEN_ENV, token.expose())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for argument in &config.extra_args {
        command.arg(argument);
    }

    match spawn_with_etxtbsy_retry(&mut command) {
        Ok(mut child) => {
            let stdout = child.stdout.take();
            let stderr = child.stderr.take();
            inner.child = Some(child);
            inner.state = TunnelState::Running;
            inner.url = Some(format!("https://{}", config.hostname));
            inner.message = None;
            // With probing disabled, a live process is the only health signal.
            inner.healthy = !config.health_probing_enabled();
            if let Some(stderr) = stderr {
                spawn_drain(stderr);
            }
            if let Some(stdout) = stdout {
                spawn_drain(stdout);
            }
            Ok(())
        }
        Err(error) => {
            inner.child = None;
            inner.state = TunnelState::Failed;
            inner.url = None;
            let message = format!("failed to start cloudflared: {error}");
            inner.message = Some(message.clone());
            inner.last_error = Some(message);
            inner.healthy = false;
            Err(TunnelError::Spawn(error.to_string()))
        }
    }
}

/// Spawn a child, retrying briefly on Linux `ETXTBSY`.
///
/// A concurrent fork/exec can transiently inherit a writable descriptor for an
/// executable that another thread is installing. The race is rare and short;
/// cloudflared is a long-lived process, so a bounded retry is safer than
/// surfacing a spurious failure to the supervisor.
fn spawn_with_etxtbsy_retry(command: &mut Command) -> std::io::Result<Child> {
    const ETXTBSY: i32 = 26;
    let mut attempt = 0_u32;
    loop {
        match command.spawn() {
            Ok(child) => return Ok(child),
            Err(error) if error.raw_os_error() == Some(ETXTBSY) && attempt < 3 => {
                attempt += 1;
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => return Err(error),
        }
    }
}

/// Register and spawn the Named Tunnel supervisor task.
///
/// The cancellation token is stored synchronously before the task starts so an
/// operator [`TunnelManager::stop`] can always cancel it.
fn spawn_named_supervisor(
    manager: TunnelManager,
    config: NamedTunnelConfig,
    token: RedactedToken,
    binary: PathBuf,
) {
    let cancel = CancellationToken::new();
    {
        let mut inner = match manager.inner.lock() {
            Ok(inner) => inner,
            Err(poisoned) => poisoned.into_inner(),
        };
        inner.supervisor = Some(cancel.clone());
        if matches!(inner.state, TunnelState::Stopped | TunnelState::Disabled) {
            cancel.cancel();
        }
    }
    tokio::spawn(run_named_supervisor(manager, config, token, binary, cancel));
}

/// Supervise a Named Tunnel child: health checks, restart backoff and limits.
///
/// The task never holds the manager lock across an await and never logs the
/// tunnel token.
async fn run_named_supervisor(
    manager: TunnelManager,
    config: NamedTunnelConfig,
    token: RedactedToken,
    binary: PathBuf,
    cancel: CancellationToken,
) {
    let health = if config.health_probing_enabled() {
        // `health_probing_enabled` guarantees a URL is available.
        let url = config
            .health_check_url()
            .expect("health probing requires a URL");
        match reqwest::Client::builder()
            .timeout(HEALTH_PROBE_TIMEOUT)
            .build()
        {
            Ok(client) => Some((url, client)),
            Err(error) => {
                tracing::warn!(
                    hostname = %config.hostname,
                    error = %error,
                    "Named Tunnel health checks disabled: HTTP client unavailable"
                );
                None
            }
        }
    } else {
        None
    };

    let mut consecutive_failures: u32 = 0;
    loop {
        tokio::select! {
            _ = cancel.cancelled() => break,
            _ = tokio::time::sleep(config.health_interval) => {}
        }

        // Reap and snapshot briefly under the lock.
        let (state, child_alive, restarts, last_error, message) = {
            let mut inner = match manager.inner.lock() {
                Ok(inner) => inner,
                Err(poisoned) => poisoned.into_inner(),
            };
            reap_locked(&mut inner);
            (
                inner.state,
                inner.child.is_some(),
                inner.restarts,
                inner.last_error.clone(),
                inner.message.clone(),
            )
        };

        if matches!(state, TunnelState::Stopped | TunnelState::Disabled) {
            break;
        }

        let mut reason = if state == TunnelState::Failed || !child_alive {
            Some(
                last_error
                    .or(message)
                    .unwrap_or_else(|| "cloudflared is not running".to_owned()),
            )
        } else {
            None
        };

        if reason.is_none()
            && let Some((url, client)) = &health
        {
            match tokio::select! {
                _ = cancel.cancelled() => break,
                result = probe_health(client, url) => result,
            } {
                Ok(()) => {
                    consecutive_failures = 0;
                    set_named_healthy(&manager, true);
                }
                Err(error) => {
                    consecutive_failures = consecutive_failures.saturating_add(1);
                    set_named_healthy(&manager, false);
                    if consecutive_failures >= config.health_failures_before_restart {
                        consecutive_failures = 0;
                        reason = Some(format!("health check failed: {error}"));
                    }
                }
            }
        }

        let Some(reason) = reason else {
            continue;
        };

        if !config.auto_restart {
            tracing::warn!(
                hostname = %config.hostname,
                reason = %reason,
                "Named Tunnel stopped: auto restart is disabled"
            );
            break;
        }

        if restarts >= config.max_restarts {
            let message = format!("restart limit reached: {reason}");
            {
                let mut inner = match manager.inner.lock() {
                    Ok(inner) => inner,
                    Err(poisoned) => poisoned.into_inner(),
                };
                if !matches!(inner.state, TunnelState::Stopped | TunnelState::Disabled) {
                    if let Some(mut child) = inner.child.take() {
                        let _ = child.start_kill();
                        let _ = child.try_wait();
                    }
                    inner.state = TunnelState::Failed;
                    inner.url = None;
                    inner.message = Some(message.clone());
                    inner.last_error = Some(message);
                    inner.healthy = false;
                }
            }
            tracing::warn!(
                hostname = %config.hostname,
                restarts,
                max_restarts = config.max_restarts,
                reason = %reason,
                "Named Tunnel supervisor gave up after reaching the restart limit"
            );
            break;
        }

        let delay = restart_delay(config.restart_backoff, restarts);
        tracing::warn!(
            hostname = %config.hostname,
            attempt = restarts.saturating_add(1),
            max_restarts = config.max_restarts,
            delay_ms = delay.as_millis(),
            reason = %reason,
            "Named Tunnel restarting cloudflared"
        );
        tokio::select! {
            _ = cancel.cancelled() => break,
            _ = tokio::time::sleep(delay) => {}
        }

        let mut inner = match manager.inner.lock() {
            Ok(inner) => inner,
            Err(poisoned) => poisoned.into_inner(),
        };
        if matches!(inner.state, TunnelState::Stopped | TunnelState::Disabled) {
            break;
        }
        if let Some(mut child) = inner.child.take() {
            let _ = child.start_kill();
            let _ = child.try_wait();
        }
        inner.url = None;
        inner.restarts = inner.restarts.saturating_add(1);
        inner.last_restart_at = Some(Utc::now());
        inner.last_error = Some(reason.clone());
        inner.healthy = false;
        if let Err(error) = spawn_named_child_locked(&mut inner, &config, &token, &binary) {
            let message = format!("failed to restart cloudflared: {error}");
            inner.state = TunnelState::Failed;
            inner.url = None;
            inner.message = Some(message.clone());
            inner.last_error = Some(message);
            inner.healthy = false;
        }
    }
}

/// Exponential backoff: `base * 2^attempt`, capped at [`MAX_RESTART_BACKOFF`].
fn restart_delay(base: Duration, attempt: u32) -> Duration {
    let factor = 1u32
        .checked_shl(attempt.min(MAX_BACKOFF_EXPONENT))
        .unwrap_or(u32::MAX);
    base.saturating_mul(factor).min(MAX_RESTART_BACKOFF)
}

/// Probe one health URL. Only the status code matters; bodies are never read.
async fn probe_health(client: &reqwest::Client, url: &str) -> Result<(), String> {
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|error| truncate(&error.without_url().to_string(), 200))?;
    let status = response.status();
    if status.is_success() {
        Ok(())
    } else {
        Err(format!("unexpected HTTP status {status}"))
    }
}

/// Update the health flag without overwriting a stopped or failed state.
fn set_named_healthy(manager: &TunnelManager, healthy: bool) {
    let mut inner = match manager.inner.lock() {
        Ok(inner) => inner,
        Err(poisoned) => poisoned.into_inner(),
    };
    if matches!(inner.state, TunnelState::Starting | TunnelState::Running) {
        inner.healthy = healthy;
    }
}

fn validate_health_url(value: &str) -> Result<(), TunnelError> {
    let parsed = url::Url::parse(value)
        .map_err(|error| TunnelError::Config(format!("health URL is invalid: {error}")))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(TunnelError::Config(
            "health URL must use http or https".to_owned(),
        ));
    }
    if parsed.host_str().is_none() {
        return Err(TunnelError::Config(
            "health URL must include a host".to_owned(),
        ));
    }
    Ok(())
}

fn validate_health_path(path: &str) -> Result<(), TunnelError> {
    if !path.starts_with('/') {
        return Err(TunnelError::Config(
            "health path must start with '/'".to_owned(),
        ));
    }
    if path
        .chars()
        .any(|character| character.is_whitespace() || character.is_control())
    {
        return Err(TunnelError::Config(
            "health path must not contain whitespace or control characters".to_owned(),
        ));
    }
    Ok(())
}

/// Resolve the token from the environment, keychain or file.
///
/// The error message names the environment variable and the configured file so
/// the operator can act; it never contains a token value.
fn resolve_token(config: &NamedTunnelConfig) -> Result<ResolvedToken, TunnelError> {
    let store = TunnelTokenStore::from_named_config(config);
    match store.resolve()? {
        Some(resolved) => Ok(resolved),
        None => {
            let file_hint = match &config.token_file {
                Some(path) => format!("write it to {}", path.display()),
                None => "configure token_file or enable use_keychain".to_owned(),
            };
            Err(TunnelError::Config(format!(
                "Named Tunnel token not found: set {}, store it in the OS keychain, or {file_hint}",
                config.token_env
            )))
        }
    }
}

/// Validate a Named Tunnel hostname using DNS label rules.
///
/// The value must be a lowercase, fully qualified DNS name: no scheme, path,
/// port, whitespace or IP address.
pub fn validate_named_hostname(hostname: &str) -> Result<(), TunnelError> {
    fn invalid(message: &str) -> TunnelError {
        TunnelError::Config(message.to_owned())
    }

    if hostname.is_empty() {
        return Err(invalid("hostname must not be empty"));
    }
    if hostname.len() > 253 {
        return Err(invalid("hostname must be at most 253 bytes"));
    }
    if hostname
        .chars()
        .any(|character| character.is_ascii_whitespace())
    {
        return Err(invalid("hostname must not contain whitespace"));
    }
    if hostname.contains("://") || hostname.contains('/') || hostname.contains('\\') {
        return Err(invalid("hostname must not include a scheme or path"));
    }
    if hostname.contains(':')
        || hostname.contains('?')
        || hostname.contains('#')
        || hostname.contains('@')
    {
        return Err(invalid(
            "hostname must be a bare DNS name without a port, query or userinfo",
        ));
    }
    if hostname.parse::<std::net::IpAddr>().is_ok() {
        return Err(invalid("hostname must not be an IP address"));
    }
    if hostname != hostname.to_ascii_lowercase() {
        return Err(invalid("hostname must be lowercase"));
    }

    let labels: Vec<&str> = hostname.split('.').collect();
    if labels.len() < 2 {
        return Err(invalid("hostname must be a fully qualified domain name"));
    }
    for label in &labels {
        if label.is_empty() {
            return Err(invalid("hostname must not contain empty labels"));
        }
        if label.len() > 63 {
            return Err(invalid("hostname labels must be at most 63 bytes"));
        }
        if label.starts_with('-') || label.ends_with('-') {
            return Err(invalid(
                "hostname labels must not start or end with a hyphen",
            ));
        }
        if !label
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        {
            return Err(invalid(
                "hostname labels may only contain lowercase letters, digits and hyphens",
            ));
        }
    }
    let top_level = labels.last().expect("labels is non-empty");
    if !top_level.bytes().any(|byte| byte.is_ascii_alphabetic()) {
        return Err(invalid(
            "hostname must end with an alphabetic top-level domain",
        ));
    }
    Ok(())
}

/// Reject extra arguments that could bypass environment-only token handling.
fn validate_extra_args(extra_args: &[String]) -> Result<(), TunnelError> {
    for argument in extra_args {
        if argument.is_empty() {
            return Err(TunnelError::Config(
                "extra cloudflared arguments must not be empty".to_owned(),
            ));
        }
        if argument.contains('\0') || argument.contains('\n') || argument.contains('\r') {
            return Err(TunnelError::Config(
                "extra cloudflared arguments must not contain control characters".to_owned(),
            ));
        }
        let lower = argument.to_ascii_lowercase();
        let flag = lower
            .split_once('=')
            .map(|(flag, _)| flag)
            .unwrap_or(&lower);
        let rejected = matches!(
            flag,
            "--token"
                | "--token-file"
                | "--origincert"
                | "--config"
                | "-c"
                | "--credentials-file"
                | "--credentials-contents"
        ) || lower == "token"
            || lower.starts_with("token=")
            || lower.starts_with("-token");
        if rejected {
            // Only echo the flag name: the value may contain a token.
            return Err(TunnelError::Config(format!(
                "extra cloudflared argument {flag} is not allowed"
            )));
        }
    }
    Ok(())
}

#[cfg(unix)]
fn executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.is_file()
        && path
            .metadata()
            .map(|metadata| metadata.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
}

#[cfg(not(unix))]
fn executable(path: &Path) -> bool {
    path.is_file()
}

/// Executable names to try in each `PATH` directory. Windows installers ship
/// `cloudflared.exe`, and `Path::join` does not append the executable suffix.
#[cfg(windows)]
const CLOUDFLARED_BINARIES: &[&str] = &["cloudflared.exe", "cloudflared"];
#[cfg(not(windows))]
const CLOUDFLARED_BINARIES: &[&str] = &["cloudflared"];

/// Search pre-split `PATH` directories for a callable `cloudflared`.
fn detect_in_directories(directories: impl IntoIterator<Item = PathBuf>) -> Option<PathBuf> {
    for directory in directories {
        for name in CLOUDFLARED_BINARIES {
            let candidate = directory.join(name);
            if executable(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

fn spawn_reader<R>(reader: R, inner: Arc<Mutex<Inner>>)
where
    R: AsyncRead + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let mut lines = BufReader::new(reader).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if let Some(url) = extract_quick_tunnel_url(&line) {
                match inner.lock() {
                    Ok(mut guard) if guard.state != TunnelState::Stopped => {
                        guard.url = Some(url);
                        guard.state = TunnelState::Running;
                        guard.message = None;
                    }
                    Ok(_) => {}
                    Err(_) => {}
                }
                continue;
            }
            let lower = line.to_ascii_lowercase();
            if lower.contains("error") || lower.contains("failed") {
                match inner.lock() {
                    Ok(mut guard) if guard.state == TunnelState::Starting => {
                        guard.state = TunnelState::Failed;
                        guard.message = Some(truncate(&line, 240));
                    }
                    Ok(_) => {}
                    Err(_) => {}
                }
            }
        }
    });
}

/// Drain a Named Tunnel output stream without logging it.
///
/// Cloudflared output is intentionally discarded: it may contain diagnostic
/// material, and the token must never be copied into logs or status values.
fn spawn_drain<R>(reader: R)
where
    R: AsyncRead + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let mut lines = BufReader::new(reader).lines();
        while let Ok(Some(_line)) = lines.next_line().await {}
    });
}

/// Extract the first `https://*.trycloudflare.com` token from a log line.
pub fn extract_quick_tunnel_url(line: &str) -> Option<String> {
    for token in line.split_whitespace() {
        let candidate = token.trim_matches(|character: char| {
            !character.is_ascii_graphic()
                || matches!(character, '"' | '\'' | ',' | ')' | '>' | ']' | '}')
        });
        if candidate.starts_with("https://") && candidate.ends_with(".trycloudflare.com") {
            return Some(candidate.to_owned());
        }
    }
    None
}

fn truncate(value: &str, limit: usize) -> String {
    let mut truncated: String = value.chars().take(limit).collect();
    if value.chars().count() > limit {
        truncated.push('…');
    }
    truncated
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_quick_tunnel_url_from_cloudflared_output() {
        let line = "2026-12-03T10:00:00Z INF |  https://silver-river-1234.trycloudflare.com  |";
        assert_eq!(
            extract_quick_tunnel_url(line).as_deref(),
            Some("https://silver-river-1234.trycloudflare.com")
        );
    }

    #[test]
    fn ignores_other_urls_and_empty_lines() {
        assert!(extract_quick_tunnel_url("https://example.com").is_none());
        assert!(extract_quick_tunnel_url("").is_none());
    }

    #[test]
    fn detects_cloudflared_with_the_platform_binary_name() {
        let dir = tempfile::tempdir().expect("temp dir");
        let binary = dir.path().join(CLOUDFLARED_BINARIES[0]);
        std::fs::write(&binary, b"").expect("write fake cloudflared");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755))
                .expect("make fake cloudflared executable");
        }
        assert_eq!(
            detect_in_directories([dir.path().to_path_buf()]),
            Some(binary)
        );
    }

    #[test]
    fn token_wrapper_redacts_debug_and_display() {
        let token = RedactedToken::new("super-secret-token".to_owned());
        assert_eq!(format!("{token:?}"), "RedactedToken([redacted])");
        assert_eq!(format!("{token}"), "[redacted]");
        assert_eq!(token.expose(), "super-secret-token");
    }

    #[test]
    fn quick_status_is_marked_demo_only() {
        let manager = TunnelManager::new(8787);
        let status = manager.status();
        assert_eq!(status.state, TunnelState::Disabled);
        assert!(status.demo_only);
        assert_eq!(status.note.as_deref(), Some(QUICK_TUNNEL_DEMO_NOTE));

        let stopped = manager.stop().expect("stop quick tunnel");
        assert_eq!(stopped.state, TunnelState::Stopped);
        assert!(stopped.demo_only);
        assert_eq!(stopped.note.as_deref(), Some(QUICK_TUNNEL_DEMO_NOTE));
    }

    #[test]
    fn named_status_is_not_marked_demo_only() {
        let manager = TunnelManager::new(8787);
        let status = manager.named_status();
        assert_eq!(status.state, TunnelState::Disabled);
        assert!(!status.demo_only);
        assert!(status.note.is_none());
        assert_eq!(status.restarts, 0);
        assert_eq!(status.last_restart_at, None);
        assert_eq!(status.last_error, None);
        assert!(!status.healthy);
    }

    #[test]
    fn named_health_url_is_derived_or_overridden() {
        let config = NamedTunnelConfig::new("sbot.example.com");
        assert_eq!(
            config.health_check_url().as_deref(),
            Some("https://sbot.example.com/health")
        );

        let config = NamedTunnelConfig::new("sbot.example.com").with_health_path("/ready");
        assert_eq!(
            config.health_check_url().as_deref(),
            Some("https://sbot.example.com/ready")
        );

        let config = NamedTunnelConfig::new("sbot.example.com").with_health_path("");
        assert_eq!(config.health_check_url(), None);
        assert!(config.validate().is_ok());

        let config = NamedTunnelConfig::new("sbot.example.com")
            .with_health_url("http://127.0.0.1:8787/health");
        assert_eq!(
            config.health_check_url().as_deref(),
            Some("http://127.0.0.1:8787/health")
        );
        assert!(config.validate().is_ok());
    }

    #[test]
    fn named_supervisor_config_is_validated() {
        for bad_url in ["ftp://example.com/health", "not a url", "https://"] {
            let config = NamedTunnelConfig::new("sbot.example.com").with_health_url(bad_url);
            assert!(
                matches!(config.validate(), Err(TunnelError::Config(_))),
                "{bad_url:?} should be rejected"
            );
        }

        for bad_path in ["health", "/he alth", "/he\talth"] {
            let config = NamedTunnelConfig::new("sbot.example.com").with_health_path(bad_path);
            assert!(
                matches!(config.validate(), Err(TunnelError::Config(_))),
                "{bad_path:?} should be rejected"
            );
        }

        let config =
            NamedTunnelConfig::new("sbot.example.com").with_health_interval(Duration::ZERO);
        assert!(matches!(config.validate(), Err(TunnelError::Config(_))));

        let config = NamedTunnelConfig::new("sbot.example.com").with_health_failures(0);
        assert!(matches!(config.validate(), Err(TunnelError::Config(_))));
    }

    #[test]
    fn restart_backoff_is_exponential_and_capped() {
        assert_eq!(
            restart_delay(Duration::from_millis(10), 0),
            Duration::from_millis(10)
        );
        assert_eq!(
            restart_delay(Duration::from_millis(10), 1),
            Duration::from_millis(20)
        );
        assert_eq!(
            restart_delay(Duration::from_millis(10), 3),
            Duration::from_millis(80)
        );
        assert_eq!(
            restart_delay(Duration::from_secs(1), 5),
            Duration::from_secs(32)
        );
        assert_eq!(
            restart_delay(Duration::from_secs(1), 10),
            MAX_RESTART_BACKOFF
        );
        assert_eq!(
            restart_delay(Duration::from_secs(1), u32::MAX),
            MAX_RESTART_BACKOFF
        );
    }
}
