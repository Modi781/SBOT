//! Daemon configuration: TOML file + environment overrides.
//!
//! Defaults are chosen so `sbotd` starts on a fresh machine without a config
//! file: loopback bind, `~/.sbot` data dir, current directory as workspace and
//! the mock model unless a provider key is configured.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DaemonConfig {
    pub bind: String,
    pub data_dir: PathBuf,
    pub workspace_root: PathBuf,
    /// Directory of the built NSH mobile web app served at `/m`. Defaults to
    /// `<data_dir>/mobile-web` at runtime when unset.
    pub mobile_web_dir: Option<PathBuf>,
    pub log: LogConfig,
    pub tls: TlsConfig,
    pub tunnel: TunnelConfig,
    pub model: ModelConfig,
    pub engine: EngineConfig,
    pub attention: AttentionConfig,
    pub executor: ExecutorConfig,
    /// External MCP servers whose tools are registered on the worker registry.
    pub mcp: Vec<McpServerDecl>,
}

impl Default for DaemonConfig {
    fn default() -> Self {
        Self {
            bind: "127.0.0.1:8787".to_owned(),
            data_dir: default_data_dir(),
            workspace_root: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
            mobile_web_dir: None,
            log: LogConfig::default(),
            tls: TlsConfig::default(),
            tunnel: TunnelConfig::default(),
            model: ModelConfig::default(),
            engine: EngineConfig::default(),
            attention: AttentionConfig::default(),
            executor: ExecutorConfig::default(),
            mcp: Vec::new(),
        }
    }
}

impl DaemonConfig {
    pub fn load(path: impl AsRef<Path>) -> Result<Self, ConfigError> {
        let raw = fs::read_to_string(path.as_ref()).map_err(|source| ConfigError::Io {
            path: path.as_ref().to_path_buf(),
            source,
        })?;
        let mut config: Self = toml::from_str(&raw).map_err(ConfigError::Toml)?;
        config.apply_env();
        config.normalize();
        Ok(config)
    }

    pub fn from_toml(raw: &str) -> Result<Self, ConfigError> {
        let mut config: Self = toml::from_str(raw).map_err(ConfigError::Toml)?;
        config.apply_env();
        config.normalize();
        Ok(config)
    }

    pub fn apply_env(&mut self) {
        if let Ok(value) = std::env::var("SBOT_BIND") {
            self.bind = value;
        }
        if let Ok(value) = std::env::var("SBOT_DATA_DIR") {
            self.data_dir = PathBuf::from(value);
        }
        if let Ok(value) = std::env::var("SBOT_WORKSPACE_ROOT") {
            self.workspace_root = PathBuf::from(value);
        }
        if let Ok(value) = std::env::var("SBOT_MOBILE_WEB_DIR") {
            self.mobile_web_dir = Some(PathBuf::from(value));
        }
        if let Ok(value) = std::env::var("SBOT_MODEL") {
            self.model.default_model = value;
        }
        if let Ok(value) = std::env::var("SBOT_TUNNEL_MODE") {
            self.tunnel.mode = value;
        }
        if let Ok(value) = std::env::var("SBOT_TLS").and_then(|v| {
            v.parse::<bool>()
                .map_err(|_| std::env::VarError::NotPresent)
        }) {
            self.tls.enabled = value;
        }
        if let Ok(value) = std::env::var("SBOT_EXECUTOR_ENABLED").and_then(|v| {
            v.parse::<bool>()
                .map_err(|_| std::env::VarError::NotPresent)
        }) {
            self.executor.enabled = value;
        }
        if let Ok(value) = std::env::var("SBOT_EXECUTOR_BIND") {
            self.executor.bind = value;
        }
    }

    pub fn normalize(&mut self) {
        self.data_dir = expand_tilde(&self.data_dir);
        self.workspace_root = expand_tilde(&self.workspace_root);
        if let Some(path) = self.mobile_web_dir.clone() {
            self.mobile_web_dir = Some(expand_tilde(&path));
        }
        if let Some(token_file) = &self.tunnel.token_file {
            self.tunnel.token_file = Some(expand_tilde(token_file));
        }
        if let Some(path) = self.executor.pki_dir.clone() {
            self.executor.pki_dir = Some(expand_tilde(&path));
        }
        if self.data_dir.as_os_str().is_empty() {
            self.data_dir = default_data_dir();
        }
        if self.bind.trim().is_empty() {
            self.bind = "127.0.0.1:8787".to_owned();
        }
        if self.engine.concurrency == 0 {
            self.engine.concurrency = 4;
        }
        if self.engine.max_steps == 0 {
            self.engine.max_steps = 64;
        }
        if self.executor.bind.trim().is_empty() {
            self.executor.bind = "127.0.0.1:8788".to_owned();
        }
    }

    pub fn database_path(&self) -> PathBuf {
        self.data_dir.join("sbot.db")
    }

    pub fn local_token_path(&self) -> PathBuf {
        self.data_dir.join("local.token")
    }

    /// Create the data directory and load or create the local admin token.
    pub fn ensure_data_dir(&self) -> Result<String, ConfigError> {
        fs::create_dir_all(&self.data_dir).map_err(|source| ConfigError::Io {
            path: self.data_dir.clone(),
            source,
        })?;
        let token_path = self.local_token_path();
        if token_path.exists() {
            let token = fs::read_to_string(&token_path).map_err(|source| ConfigError::Io {
                path: token_path.clone(),
                source,
            })?;
            let token = token.trim().to_owned();
            if !token.is_empty() {
                return Ok(token);
            }
        }
        let token = generate_local_token();
        fs::write(&token_path, &token).map_err(|source| ConfigError::Io {
            path: token_path.clone(),
            source,
        })?;
        restrict_permissions(&token_path).map_err(|source| ConfigError::Io {
            path: token_path,
            source,
        })?;
        Ok(token)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LogConfig {
    pub level: String,
    pub json: bool,
    /// Redact credential-looking values before writing a log line.
    #[serde(default = "default_true")]
    pub redact: bool,
}

impl Default for LogConfig {
    fn default() -> Self {
        Self {
            level: "info".to_owned(),
            json: false,
            redact: true,
        }
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TlsConfig {
    pub enabled: bool,
    pub cert_path: Option<PathBuf>,
    pub key_path: Option<PathBuf>,
    /// Generate a self-signed certificate when no paths are configured.
    pub self_signed: bool,
}

impl Default for TlsConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            cert_path: None,
            key_path: None,
            self_signed: true,
        }
    }
}

/// Dedicated remote-executor listener. Disabled by default; enabling it
/// generates a Core CA and server certificate under the data directory.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ExecutorConfig {
    pub enabled: bool,
    pub bind: String,
    /// PKI directory; defaults to `<data_dir>/executor`.
    pub pki_dir: Option<PathBuf>,
}

impl Default for ExecutorConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            bind: "127.0.0.1:8788".to_owned(),
            pki_dir: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TunnelConfig {
    /// off | quick | named
    pub mode: String,
    pub cloudflared_path: Option<PathBuf>,
    pub hostname: Option<String>,
    pub token_env: String,
    /// Optional token file; named mode defaults to `<data_dir>/cloudflared-token`.
    #[serde(default)]
    pub token_file: Option<PathBuf>,
    /// Try the OS keychain before the token file.
    #[serde(default = "default_true")]
    pub use_keychain: bool,
    pub auto_start: bool,
}

impl TunnelConfig {
    /// Token file for named mode, falling back to `<data_dir>/cloudflared-token`.
    ///
    /// Other modes keep an explicit `token_file` but do not invent a default.
    pub fn token_file_path(&self, data_dir: &Path) -> Option<PathBuf> {
        if let Some(path) = &self.token_file {
            return Some(path.clone());
        }
        self.mode
            .eq_ignore_ascii_case("named")
            .then(|| data_dir.join("cloudflared-token"))
    }

    /// Token file used by the setup wizard, which always targets named mode.
    pub fn setup_token_file(&self, data_dir: &Path) -> PathBuf {
        self.token_file
            .clone()
            .unwrap_or_else(|| data_dir.join("cloudflared-token"))
    }
}

impl Default for TunnelConfig {
    fn default() -> Self {
        Self {
            mode: "off".to_owned(),
            cloudflared_path: None,
            hostname: None,
            token_env: "CLOUDFLARED_TOKEN".to_owned(),
            token_file: None,
            use_keychain: true,
            auto_start: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelConfig {
    pub default_model: String,
    pub config_path: Option<PathBuf>,
    /// Use the deterministic mock provider when no API key is present.
    pub mock_if_missing: bool,
    pub router_model: Option<String>,
    pub worker_model: Option<String>,
    pub utility_model: Option<String>,
}

impl Default for ModelConfig {
    fn default() -> Self {
        Self {
            default_model: "mock/echo".to_owned(),
            config_path: None,
            mock_if_missing: true,
            router_model: None,
            worker_model: None,
            utility_model: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct EngineConfig {
    pub concurrency: usize,
    pub max_steps: usize,
    pub task_timeout_secs: u64,
    pub run_timeout_secs: u64,
    pub approval_ttl_r2_secs: u64,
    pub approval_ttl_r3_secs: u64,
    pub watchdog_interval_secs: u64,
    pub workspace_root: Option<PathBuf>,
    /// Per-run token ceiling; unset disables the check.
    pub max_tokens_per_task: Option<u64>,
    /// Per-run model cost ceiling in micros; unset disables the check.
    pub max_cost_micros_per_task: Option<u64>,
    /// Per-run tool-call ceiling; unset disables the check.
    pub max_tool_calls_per_task: Option<u32>,
    /// Domains `http.request` may reach. Empty allows any public host.
    pub network_allowlist: Vec<String>,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            concurrency: 4,
            max_steps: 64,
            task_timeout_secs: 30 * 60,
            run_timeout_secs: 10 * 60,
            approval_ttl_r2_secs: 30 * 60,
            approval_ttl_r3_secs: 10 * 60,
            watchdog_interval_secs: 60,
            workspace_root: None,
            max_tokens_per_task: None,
            max_cost_micros_per_task: None,
            max_tool_calls_per_task: None,
            network_allowlist: Vec::new(),
        }
    }
}

/// One external MCP server. `url` selects HTTP transport; otherwise
/// `command`/`args` spawn a stdio child (argv only, never a shell).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct McpServerDecl {
    pub name: String,
    pub command: Option<String>,
    pub args: Vec<String>,
    /// Passed to the child process and never logged.
    pub env: BTreeMap<String, String>,
    pub cwd: Option<PathBuf>,
    pub url: Option<String>,
    /// HTTP headers such as `Authorization`; never logged.
    pub headers: BTreeMap<String, String>,
    pub call_timeout_secs: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AttentionConfig {
    pub interruption_budget_per_day: usize,
    pub dnd_start: Option<String>,
    pub dnd_end: Option<String>,
    pub snooze_hours: Vec<u64>,
}

impl Default for AttentionConfig {
    fn default() -> Self {
        Self {
            interruption_budget_per_day: 5,
            dnd_start: None,
            dnd_end: None,
            snooze_hours: vec![1, 12, 24],
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("config io error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("invalid config: {0}")]
    Toml(#[from] toml::de::Error),
}

pub fn default_data_dir() -> PathBuf {
    if let Ok(value) = std::env::var("SBOT_DATA_DIR") {
        return PathBuf::from(value);
    }
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .unwrap_or_else(|_| ".".to_owned());
    PathBuf::from(home).join(".sbot")
}

/// Conventional `sbotd` config paths, in priority order.
///
/// The installer writes `<config-dir>/sbot.toml` (XDG config home by default);
/// `~/.sbot/config.toml` is the long-standing manual location. Only the first
/// existing file is loaded.
pub fn daemon_config_candidates() -> Vec<PathBuf> {
    let home = expand_tilde(Path::new("~"));
    let xdg = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    daemon_config_candidates_in(xdg.as_deref(), &home)
}

fn daemon_config_candidates_in(xdg_config_home: Option<&Path>, home: &Path) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(xdg) = xdg_config_home {
        candidates.push(xdg.join("sbot").join("sbot.toml"));
    }
    let conventional = home.join(".config").join("sbot").join("sbot.toml");
    if !candidates.contains(&conventional) {
        candidates.push(conventional);
    }
    candidates.push(home.join(".sbot").join("config.toml"));
    candidates
}

/// Discover the daemon config when neither `--config` nor `SBOT_CONFIG` was
/// given. Returns the first existing conventional path.
pub fn discover_config_path() -> Option<PathBuf> {
    daemon_config_candidates()
        .into_iter()
        .find(|path| path.is_file())
}

pub fn expand_tilde(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    if raw == "~" {
        return default_home();
    }
    if let Some(rest) = raw.strip_prefix("~/") {
        return default_home().join(rest);
    }
    path.to_path_buf()
}

fn default_home() -> PathBuf {
    PathBuf::from(
        std::env::var("HOME")
            .or_else(|_| std::env::var("USERPROFILE"))
            .unwrap_or_else(|_| ".".to_owned()),
    )
}

fn generate_local_token() -> String {
    let mut bytes = [0u8; 32];
    rand::Rng::fill(&mut rand::rng(), &mut bytes);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

#[cfg(unix)]
fn restrict_permissions(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mut permissions = fs::metadata(path)?.permissions();
    permissions.set_mode(0o600);
    fs::set_permissions(path, permissions)
}

#[cfg(not(unix))]
fn restrict_permissions(_path: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_runnable() {
        let config = DaemonConfig::default();
        assert_eq!(config.bind, "127.0.0.1:8787");
        assert_eq!(config.engine.concurrency, 4);
        assert_eq!(config.attention.interruption_budget_per_day, 5);
        assert!(config.model.default_model.contains('/'));
        assert!(config.log.redact);
    }

    #[test]
    fn log_redaction_defaults_on_and_can_be_disabled() {
        assert!(LogConfig::default().redact);
        let defaults = DaemonConfig::from_toml("[log]\nlevel = \"debug\"\n").unwrap();
        assert!(defaults.log.redact);
        let disabled = DaemonConfig::from_toml("[log]\nredact = false\n").unwrap();
        assert!(!disabled.log.redact);
    }

    #[test]
    fn toml_overrides_and_normalizes() {
        let config = DaemonConfig::from_toml(
            r#"
            bind = "0.0.0.0:9000"
            [engine]
            concurrency = 8
            max_steps = 12
            [tunnel]
            mode = "quick"
            "#,
        )
        .unwrap();
        assert_eq!(config.bind, "0.0.0.0:9000");
        assert_eq!(config.engine.concurrency, 8);
        assert_eq!(config.engine.max_steps, 12);
        assert_eq!(config.tunnel.mode, "quick");
    }

    #[test]
    fn mcp_servers_parse_stdio_and_http_declarations() {
        let config = DaemonConfig::from_toml(
            r#"
            [[mcp]]
            name = "local"
            command = "npx"
            args = ["-y", "server"]
            env = { TOKEN = "secret" }

            [[mcp]]
            name = "remote"
            url = "https://mcp.example.com"
            headers = { Authorization = "Bearer secret" }
            call_timeout_secs = 30
            "#,
        )
        .unwrap();
        assert_eq!(config.mcp.len(), 2);
        assert_eq!(config.mcp[0].command.as_deref(), Some("npx"));
        assert_eq!(config.mcp[0].args, vec!["-y", "server"]);
        assert_eq!(
            config.mcp[1].url.as_deref(),
            Some("https://mcp.example.com")
        );
        assert_eq!(config.mcp[1].call_timeout_secs, Some(30));
    }

    #[test]
    fn tunnel_token_file_resolution_and_keychain_default() {
        let data_dir = Path::new("/var/lib/sbot");
        let mut tunnel = TunnelConfig {
            mode: "named".to_owned(),
            ..TunnelConfig::default()
        };
        assert!(tunnel.use_keychain, "keychain is enabled by default");
        assert_eq!(
            tunnel.token_file_path(data_dir),
            Some(data_dir.join("cloudflared-token"))
        );

        tunnel.mode = "off".to_owned();
        assert_eq!(tunnel.token_file_path(data_dir), None);
        assert_eq!(
            tunnel.setup_token_file(data_dir),
            data_dir.join("cloudflared-token")
        );

        let custom = data_dir.join("custom-token");
        tunnel.token_file = Some(custom.clone());
        assert_eq!(tunnel.token_file_path(data_dir), Some(custom.clone()));
        assert_eq!(tunnel.setup_token_file(data_dir), custom);

        let parsed = DaemonConfig::from_toml(
            r#"
            [tunnel]
            mode = "named"
            token_file = "~/cloudflared-token"
            use_keychain = false
            "#,
        )
        .unwrap();
        assert!(!parsed.tunnel.use_keychain);
        assert_eq!(
            parsed.tunnel.token_file,
            Some(default_home().join("cloudflared-token"))
        );
    }

    #[test]
    fn tilde_expands() {
        let home = default_home();
        assert_eq!(expand_tilde(Path::new("~/x")), home.join("x"));
        assert_eq!(expand_tilde(Path::new("~")), home);
    }

    #[test]
    fn daemon_config_discovery_respects_xdg_then_legacy_paths() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let xdg = dir.path().join("xdg");
        let installer = xdg.join("sbot").join("sbot.toml");
        let conventional = home.join(".config").join("sbot").join("sbot.toml");
        let legacy = home.join(".sbot").join("config.toml");
        std::fs::create_dir_all(installer.parent().unwrap()).unwrap();
        std::fs::create_dir_all(conventional.parent().unwrap()).unwrap();
        std::fs::create_dir_all(legacy.parent().unwrap()).unwrap();

        let candidates = daemon_config_candidates_in(Some(&xdg), &home);
        assert_eq!(
            candidates,
            vec![installer.clone(), conventional.clone(), legacy.clone()]
        );
        assert_eq!(
            daemon_config_candidates_in(Some(&home.join(".config")), &home),
            vec![conventional.clone(), legacy.clone()]
        );
        assert_eq!(
            daemon_config_candidates_in(None, &home),
            vec![conventional.clone(), legacy.clone()]
        );

        // Only existing files are discovered, in priority order.
        std::fs::write(&legacy, "[log]\nlevel = \"debug\"\n").unwrap();
        let found = candidates.iter().find(|path| path.is_file()).cloned();
        assert_eq!(found, Some(legacy.clone()));

        std::fs::write(&conventional, "[log]\nlevel = \"info\"\n").unwrap();
        let found = candidates.iter().find(|path| path.is_file()).cloned();
        assert_eq!(found, Some(conventional.clone()));

        std::fs::write(&installer, "[log]\nlevel = \"warn\"\n").unwrap();
        let found = candidates.iter().find(|path| path.is_file()).cloned();
        assert_eq!(found, Some(installer.clone()));
    }

    #[test]
    fn creates_data_dir_and_persists_token() {
        let dir = tempfile::tempdir().unwrap();
        let config = DaemonConfig {
            data_dir: dir.path().join("data"),
            ..Default::default()
        };
        let first = config.ensure_data_dir().unwrap();
        let second = config.ensure_data_dir().unwrap();
        assert_eq!(first, second);
        assert!(config.local_token_path().exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(config.local_token_path())
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }
    }
}
