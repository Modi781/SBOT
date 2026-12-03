//! Optional Cloudflare Quick Tunnel management.
//!
//! The M1 product uses an outbound `cloudflared` Quick Tunnel for remote web
//! access. Starting a tunnel is always an explicit operator action: this module
//! never spawns a process on its own. Tokens and cloudflared credentials are
//! never logged.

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
}

impl TunnelStatus {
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
    #[error("tunnel manager lock is poisoned")]
    Lock,
}

#[derive(Debug)]
struct Inner {
    child: Option<Child>,
    state: TunnelState,
    url: Option<String>,
    message: Option<String>,
    binary: Option<PathBuf>,
}

impl Default for Inner {
    fn default() -> Self {
        Self {
            child: None,
            state: TunnelState::Disabled,
            url: None,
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

    /// Current state, reaping an exited process if necessary.
    pub fn status(&self) -> TunnelStatus {
        let mut inner = match self.inner.lock() {
            Ok(inner) => inner,
            Err(poisoned) => poisoned.into_inner(),
        };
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
        TunnelStatus {
            state: inner.state,
            url: inner.url.clone(),
            message: inner.message.clone(),
            binary: inner.binary.as_ref().map(|path| path.display().to_string()),
        }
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

        {
            let mut inner = self.lock()?;
            inner.state = TunnelState::Starting;
            inner.url = None;
            inner.message = None;
            inner.binary = Some(binary.clone());
        }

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
        })
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Inner>, TunnelError> {
        self.inner.lock().map_err(|_| TunnelError::Lock)
    }
}

fn executable(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .map(|metadata| metadata.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        true
    }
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
}
