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

use serde::Serialize;
use thiserror::Error;
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::process::{Child, Command};

const START_TIMEOUT: Duration = Duration::from_secs(15);
const START_POLL: Duration = Duration::from_millis(500);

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
#[derive(Debug, Clone)]
pub struct NamedTunnelConfig {
    /// Public hostname, for example `sbot.example.com`. No scheme or path.
    pub hostname: String,
    /// Environment variable holding the tunnel token.
    pub token_env: String,
    /// Optional explicit `cloudflared` binary path.
    pub cloudflared_path: Option<PathBuf>,
    /// Additional `cloudflared` arguments, validated to reject token options.
    pub extra_args: Vec<String>,
}

impl Default for NamedTunnelConfig {
    fn default() -> Self {
        Self {
            hostname: String::new(),
            token_env: DEFAULT_TOKEN_ENV.to_owned(),
            cloudflared_path: None,
            extra_args: Vec::new(),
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

    /// Validate the hostname, token variable name and extra arguments.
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
    #[error("tunnel manager lock is poisoned")]
    Lock,
}

/// Token wrapper whose `Debug` and `Display` output is always redacted.
struct RedactedToken(String);

impl RedactedToken {
    fn new(value: String) -> Self {
        Self(value)
    }

    fn expose(&self) -> &str {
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
        for directory in std::env::split_paths(&paths) {
            let candidate = directory.join("cloudflared");
            if executable(&candidate) {
                return Some(candidate);
            }
        }
        None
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
    /// The token is read only from `config.token_env` and passed to the child
    /// through the `TUNNEL_TOKEN` environment variable, never through argv.
    /// The public URL is `https://{hostname}` once the process is alive.
    pub async fn start_named(
        &self,
        config: impl Into<NamedTunnelConfig>,
    ) -> Result<NamedTunnelStatus, TunnelError> {
        let config = config.into();
        config.validate()?;

        if self.status().is_running() {
            return Err(TunnelError::AlreadyRunning);
        }

        let token = resolve_token(&config)?;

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
                }
                return Err(TunnelError::Unsupported(message));
            }
        };

        self.begin_start(Some(config.hostname.clone()), Some(binary.clone()))?;

        let mut command = Command::new(&binary);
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

        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                if let Ok(mut inner) = self.inner.lock() {
                    inner.state = TunnelState::Failed;
                    inner.url = None;
                    inner.message = Some(format!("failed to start cloudflared: {error}"));
                }
                return Err(TunnelError::Spawn(error.to_string()));
            }
        };
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();

        let url = format!("https://{}", config.hostname);
        {
            let mut inner = match self.inner.lock() {
                Ok(inner) => inner,
                Err(poisoned) => poisoned.into_inner(),
            };
            inner.child = Some(child);
            inner.state = TunnelState::Running;
            inner.url = Some(url.clone());
            inner.message = None;
        }

        if let Some(stderr) = stderr {
            spawn_drain(stderr);
        }
        if let Some(stdout) = stdout {
            spawn_drain(stdout);
        }
        drop(token);

        Ok(NamedTunnelStatus {
            state: TunnelState::Running,
            url: Some(url),
            hostname: config.hostname,
            message: None,
            binary: Some(binary.display().to_string()),
            demo_only: false,
            note: None,
        })
    }

    /// Stop the tunnel process and mark the manager stopped.
    pub fn stop(&self) -> Result<TunnelStatus, TunnelError> {
        let mut inner = self.lock()?;
        if let Some(mut child) = inner.child.take() {
            let _ = child.start_kill();
            let _ = child.try_wait();
        }
        inner.state = TunnelState::Stopped;
        inner.url = None;
        inner.message = Some("tunnel stopped".to_owned());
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
        inner.state = TunnelState::Starting;
        inner.url = None;
        inner.hostname = hostname;
        inner.message = None;
        inner.binary = binary;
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
        if !matches!(inner.state, TunnelState::Stopped) {
            inner.state = TunnelState::Failed;
            inner.message = Some(format!("cloudflared exited: {exit}"));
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
    }
}

/// Read the token from the configured environment variable only.
fn resolve_token(config: &NamedTunnelConfig) -> Result<RedactedToken, TunnelError> {
    match std::env::var(&config.token_env) {
        Ok(token) if !token.trim().is_empty() => Ok(RedactedToken::new(token)),
        Ok(_) => Err(TunnelError::Config(format!(
            "token environment variable {} is empty",
            config.token_env
        ))),
        Err(std::env::VarError::NotPresent) => Err(TunnelError::Config(format!(
            "token environment variable {} is not set",
            config.token_env
        ))),
        Err(std::env::VarError::NotUnicode(_)) => Err(TunnelError::Config(format!(
            "token environment variable {} is not valid Unicode",
            config.token_env
        ))),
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
    }
}
