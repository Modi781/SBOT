//! Maintenance and one-shot lifecycle commands used by `sbotd`.
//!
//! All commands run before the engine or server is constructed and print a
//! single-line JSON summary on success. Restore is destructive by design and
//! therefore requires `--force`; the previous database is retained next to the
//! target as `<db>.pre-restore-<ulid>`.
//!
//! Named Tunnel commands never accept a token on argv: rotation reads it from
//! a file, setup reads it from a file or stdin, and status output never
//! contains the token.

use std::fs::{self, OpenOptions};
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use sbot_server::tunnel::validate_named_hostname;
use sbot_server::{
    TOKEN_FILE_MAX_BYTES, TokenSource, TunnelError, TunnelManager, TunnelTokenStore,
};
use sbot_store::{Store, StoreError};

use crate::cleanup::{CleanupPolicy, cleanup};
use crate::cli::Args;
use crate::config::DaemonConfig;

/// JSON summary printed by `sbotd --backup-to`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupSummary {
    pub ok: bool,
    pub backup: String,
    pub bytes: u64,
    pub quick_check: String,
}

/// JSON summary printed by `sbotd --restore-from`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreSummary {
    pub ok: bool,
    pub database: String,
    pub restored_from: String,
    /// Previous database copy, when a database file existed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pre_restore: Option<String>,
    pub quick_check: String,
}

/// JSON summary printed by `sbotd --tunnel-rotate-from`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RotateSummary {
    pub ok: bool,
    pub token_source: TokenSource,
    pub token_file: Option<String>,
}

/// JSON summary printed by `sbotd --tunnel-revoke`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevokeSummary {
    pub ok: bool,
    pub removed: bool,
}

/// JSON summary printed by `sbotd --tunnel-status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TunnelStatusSummary {
    pub ok: bool,
    pub mode: String,
    pub hostname: Option<String>,
    pub cloudflared: Option<String>,
    /// Source that currently provides a token, never the token itself.
    pub token_source: Option<TokenSource>,
    pub token_file: Option<String>,
    pub token_file_present: bool,
    pub dns_hint: String,
}

/// JSON summary printed by `sbotd --tunnel-setup`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetupSummary {
    pub ok: bool,
    pub hostname: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token_source: Option<TokenSource>,
    pub config_snippet: String,
    pub dns_hint: String,
    pub next_steps: Vec<String>,
}

#[derive(Debug, Error)]
pub enum MaintenanceError {
    #[error(
        "only one of --clean, --doctor, --backup-to, --restore-from, --tunnel-rotate-from, --tunnel-revoke, --tunnel-status and --tunnel-setup may be used"
    )]
    ConflictingActions,
    #[error("doctor reported {failed} failed check(s); inspect the JSON report")]
    DoctorFailed { failed: usize },
    #[error("--hostname and --tunnel-token-file require --tunnel-setup")]
    SetupFlagsRequireSetup,
    #[error("--tunnel-setup requires --hostname <HOST>")]
    MissingHostname,
    #[error("--restore-from requires --force to replace the current database")]
    ForceRequired,
    #[error("backup file not found: {0}")]
    MissingBackup(String),
    #[error("tunnel token file not found: {0}")]
    MissingTokenFile(String),
    #[error("invalid tunnel token input: {0}")]
    InvalidToken(String),
    #[error("source and destination are the same database: {0}")]
    SameDatabase(String),
    #[error("database integrity check failed: {0}")]
    Integrity(String),
    #[error(transparent)]
    Tunnel(#[from] TunnelError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

/// Dispatch every one-shot command for the daemon entry point.
pub async fn run_cli(args: &Args, config: &DaemonConfig) -> Result<(), MaintenanceError> {
    if args.one_shot_action_count() > 1 {
        return Err(MaintenanceError::ConflictingActions);
    }
    if !args.tunnel_setup && (args.tunnel_hostname.is_some() || args.tunnel_token_file.is_some()) {
        return Err(MaintenanceError::SetupFlagsRequireSetup);
    }

    if args.clean {
        let policy = CleanupPolicy::from_days(args.clean_days, args.clean_dry_run);
        let summary = cleanup(&config.data_dir, &config.workspace_root, &policy);
        println!("{}", serde_json::to_string(&summary)?);
        return Ok(());
    }
    if args.doctor {
        let report = crate::doctor::diagnose(config);
        println!("{}", serde_json::to_string(&report)?);
        if !report.ok {
            let failed = report
                .checks
                .iter()
                .filter(|check| check.status == crate::doctor::STATUS_FAIL)
                .count();
            return Err(MaintenanceError::DoctorFailed { failed });
        }
        return Ok(());
    }
    if let Some(destination) = &args.backup_to {
        let summary = backup(config.database_path(), destination).await?;
        println!("{}", serde_json::to_string(&summary)?);
        return Ok(());
    }
    if let Some(source) = &args.restore_from {
        let summary = restore(config.database_path(), source, args.force)?;
        println!("{}", serde_json::to_string(&summary)?);
        return Ok(());
    }
    if let Some(source) = &args.tunnel_rotate_from {
        let summary = rotate_token(config, source)?;
        println!("{}", serde_json::to_string(&summary)?);
        return Ok(());
    }
    if args.tunnel_revoke {
        let summary = revoke_token(config)?;
        println!("{}", serde_json::to_string(&summary)?);
        return Ok(());
    }
    if args.tunnel_status {
        let summary = tunnel_status(config);
        println!("{}", serde_json::to_string(&summary)?);
        return Ok(());
    }
    if args.tunnel_setup {
        let hostname = args
            .tunnel_hostname
            .as_deref()
            .ok_or(MaintenanceError::MissingHostname)?;
        let token = read_optional_token(args.tunnel_token_file.as_deref())?;
        let summary = setup_named_tunnel(config, hostname, token.as_deref())?;
        println!("{}", serde_json::to_string(&summary)?);
    }
    Ok(())
}

/// Build a token store from the daemon's tunnel configuration.
fn token_store(config: &DaemonConfig) -> TunnelTokenStore {
    TunnelTokenStore::new(
        config.tunnel.token_env.clone(),
        config.tunnel.token_file_path(&config.data_dir),
        config.tunnel.use_keychain,
    )
}

/// Read a token file, enforcing the 8 KiB limit before loading it.
fn read_token_file(path: &Path) -> Result<String, MaintenanceError> {
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(MaintenanceError::MissingTokenFile(
                path.display().to_string(),
            ));
        }
        Err(error) => return Err(MaintenanceError::Io(error)),
    };
    if metadata.len() > TOKEN_FILE_MAX_BYTES as u64 {
        return Err(MaintenanceError::InvalidToken(format!(
            "{} is larger than {TOKEN_FILE_MAX_BYTES} bytes",
            path.display()
        )));
    }
    let bytes = fs::read(path)?;
    if bytes.len() > TOKEN_FILE_MAX_BYTES {
        return Err(MaintenanceError::InvalidToken(format!(
            "{} is larger than {TOKEN_FILE_MAX_BYTES} bytes",
            path.display()
        )));
    }
    let raw = String::from_utf8(bytes)
        .map_err(|_| MaintenanceError::InvalidToken(format!("{} is not UTF-8", path.display())))?;
    let token = raw.trim();
    if token.is_empty() {
        return Err(MaintenanceError::InvalidToken(format!(
            "{} is empty",
            path.display()
        )));
    }
    Ok(token.to_owned())
}

/// Read an optional token from a file or stdin. Empty stdin means "no token".
fn read_optional_token(path: Option<&Path>) -> Result<Option<String>, MaintenanceError> {
    if let Some(path) = path {
        return read_token_file(path).map(Some);
    }
    let mut buffer = Vec::new();
    io::stdin()
        .take((TOKEN_FILE_MAX_BYTES + 1) as u64)
        .read_to_end(&mut buffer)?;
    if buffer.len() > TOKEN_FILE_MAX_BYTES {
        return Err(MaintenanceError::InvalidToken(format!(
            "stdin is larger than {TOKEN_FILE_MAX_BYTES} bytes"
        )));
    }
    let raw = String::from_utf8(buffer)
        .map_err(|_| MaintenanceError::InvalidToken("stdin is not UTF-8".to_owned()))?;
    let token = raw.trim();
    if token.is_empty() {
        Ok(None)
    } else {
        Ok(Some(token.to_owned()))
    }
}

/// Save a rotated token from a file.
fn rotate_token(config: &DaemonConfig, source: &Path) -> Result<RotateSummary, MaintenanceError> {
    let token = read_token_file(source)?;
    let store = token_store(config);
    let token_source = store.save(&token)?;
    Ok(RotateSummary {
        ok: true,
        token_source,
        token_file: store.file().map(|path| path.display().to_string()),
    })
}

/// Delete the stored token.
fn revoke_token(config: &DaemonConfig) -> Result<RevokeSummary, MaintenanceError> {
    let store = token_store(config);
    let removed = store.delete()?;
    Ok(RevokeSummary { ok: true, removed })
}

/// Report the configured tunnel surface without resolving the token value.
fn tunnel_status(config: &DaemonConfig) -> TunnelStatusSummary {
    let manager = match &config.tunnel.cloudflared_path {
        Some(path) => TunnelManager::with_cloudflared_path(0, path),
        None => TunnelManager::new(0),
    };
    let store = token_store(config);
    let status = store.status();
    let token_file_present = store.file().map(|path| path.exists()).unwrap_or(false);
    let hostname = config.tunnel.hostname.clone();
    TunnelStatusSummary {
        ok: true,
        mode: config.tunnel.mode.clone(),
        hostname: hostname.clone(),
        cloudflared: manager
            .detect_cloudflared()
            .map(|path| path.display().to_string()),
        token_source: status.source,
        token_file: status.file,
        token_file_present,
        dns_hint: dns_hint(hostname.as_deref().unwrap_or("<hostname>")),
    }
}

/// Validate a hostname, optionally save a token and build the guided plan.
fn setup_named_tunnel(
    config: &DaemonConfig,
    hostname: &str,
    token: Option<&str>,
) -> Result<SetupSummary, MaintenanceError> {
    validate_named_hostname(hostname)?;
    let token_file = config.tunnel.setup_token_file(&config.data_dir);
    let store = TunnelTokenStore::new(
        config.tunnel.token_env.clone(),
        Some(token_file.clone()),
        config.tunnel.use_keychain,
    );
    let token_source = match token {
        Some(token) => Some(store.save(token)?),
        None => None,
    };
    Ok(build_setup_summary(
        hostname,
        &config.tunnel.token_env,
        &token_file,
        config.tunnel.use_keychain,
        token_source,
    ))
}

/// Build the setup output. Kept separate so the JSON contract is testable
/// without touching the keychain or the token file.
fn build_setup_summary(
    hostname: &str,
    token_env: &str,
    token_file: &Path,
    use_keychain: bool,
    token_source: Option<TokenSource>,
) -> SetupSummary {
    let snippet = format!(
        "[tunnel]\nmode = \"named\"\nhostname = {}\ntoken_env = {}\ntoken_file = {}\nuse_keychain = {}\nauto_start = true\n",
        toml::Value::String(hostname.to_owned()),
        toml::Value::String(token_env.to_owned()),
        toml::Value::String(token_file.display().to_string()),
        use_keychain,
    );
    SetupSummary {
        ok: true,
        hostname: hostname.to_owned(),
        token_source,
        config_snippet: snippet,
        dns_hint: dns_hint(hostname),
        next_steps: vec![
            "Add the snippet to your sbotd config (or set SBOT_CONFIG)".to_owned(),
            "Start or restart sbotd".to_owned(),
            "Pair a phone from Devices".to_owned(),
        ],
    }
}

fn dns_hint(hostname: &str) -> String {
    format!(
        "In Cloudflare, create a CNAME for {hostname} pointing at the tunnel target shown in the dashboard/token; the token carries the tunnel route."
    )
}

/// Run an integrity check, then write and verify an online backup.
pub async fn backup(
    database: impl AsRef<Path>,
    destination: impl AsRef<Path>,
) -> Result<BackupSummary, MaintenanceError> {
    let database = database.as_ref();
    let destination = destination.as_ref();
    let store = Store::open(database)?;
    let current = store.integrity_check().await?;
    if !current.ok {
        return Err(MaintenanceError::Integrity(format!(
            "source database: {} (foreign key violations: {})",
            current.quick_check, current.foreign_key_violations
        )));
    }
    let bytes = store.backup_to(destination, false).await?;
    let verified = Store::check_database(destination)?;
    Ok(BackupSummary {
        ok: verified.ok,
        backup: destination.display().to_string(),
        bytes,
        quick_check: verified.quick_check,
    })
}

/// Validate `source`, preserve the current database, then atomically install
/// the backup at `database` and remove stale WAL/SHM sidecars.
pub fn restore(
    database: impl AsRef<Path>,
    source: impl AsRef<Path>,
    force: bool,
) -> Result<RestoreSummary, MaintenanceError> {
    let database = database.as_ref();
    let source = source.as_ref();
    if !force {
        return Err(MaintenanceError::ForceRequired);
    }
    if !source.is_file() {
        return Err(MaintenanceError::MissingBackup(
            source.display().to_string(),
        ));
    }
    if database.exists() && same_file(database, source)? {
        return Err(MaintenanceError::SameDatabase(
            database.display().to_string(),
        ));
    }

    let validation = Store::check_database(source)?;
    if !validation.ok {
        return Err(MaintenanceError::Integrity(format!(
            "backup {}: {} (foreign key violations: {})",
            source.display(),
            validation.quick_check,
            validation.foreign_key_violations
        )));
    }

    let parent = database
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)?;
    let file_name = database
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "sbot.db".to_owned());

    let pre_restore = if database.exists() {
        let target = parent.join(format!("{file_name}.pre-restore-{}", ulid::Ulid::new()));
        std::fs::copy(database, &target)?;
        Some(target)
    } else {
        None
    };

    let temp = parent.join(format!(".{file_name}.restore-{}.tmp", ulid::Ulid::new()));
    std::fs::copy(source, &temp)?;
    if let Ok(file) = OpenOptions::new().write(true).open(&temp) {
        // Best-effort durability before the rename makes the switch atomic.
        file.sync_all()?;
    }
    if let Err(err) = std::fs::rename(&temp, database) {
        // Unix replaces the destination atomically. Windows refuses to rename
        // over an existing file, so the daemon must be stopped and the old
        // database removed first.
        #[cfg(windows)]
        let renamed: std::io::Result<()> = if database.exists() {
            std::fs::remove_file(database).and_then(|()| std::fs::rename(&temp, database))
        } else {
            Err(err)
        };
        #[cfg(not(windows))]
        let renamed: std::io::Result<()> = Err(err);
        if let Err(err) = renamed {
            let _ = std::fs::remove_file(&temp);
            return Err(err.into());
        }
    }
    remove_sidecar(database, "-wal")?;
    remove_sidecar(database, "-shm")?;

    let installed = Store::check_database(database)?;
    if !installed.ok {
        return Err(MaintenanceError::Integrity(format!(
            "restored database {}: {} (foreign key violations: {})",
            database.display(),
            installed.quick_check,
            installed.foreign_key_violations
        )));
    }

    Ok(RestoreSummary {
        ok: true,
        database: database.display().to_string(),
        restored_from: source.display().to_string(),
        pre_restore: pre_restore.map(|path| path.display().to_string()),
        quick_check: installed.quick_check,
    })
}

fn same_file(left: &Path, right: &Path) -> Result<bool, io::Error> {
    Ok(std::fs::canonicalize(left)? == std::fs::canonicalize(right)?)
}

fn remove_sidecar(database: &Path, suffix: &str) -> Result<(), io::Error> {
    let mut raw = database.as_os_str().to_os_string();
    raw.push(suffix);
    match std::fs::remove_file(PathBuf::from(raw)) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser as _;
    use sbot_domain::EventKind;
    use serde_json::json;

    #[tokio::test]
    async fn clean_cannot_be_combined_with_database_actions() {
        let args = Args::try_parse_from(["sbotd", "--clean", "--backup-to", "sbot-backup.db"])
            .expect("parse clean + backup");
        let error = run_cli(&args, &DaemonConfig::default())
            .await
            .expect_err("conflicting actions");
        assert!(matches!(error, MaintenanceError::ConflictingActions));
    }

    #[tokio::test]
    async fn tunnel_actions_cannot_be_combined() {
        let directory = tempfile::tempdir().expect("tempdir");
        let token_file = directory.path().join("new-token.txt");
        std::fs::write(&token_file, "new-token").expect("write token");
        let source = token_file.display().to_string();
        let args =
            Args::try_parse_from(["sbotd", "--tunnel-rotate-from", &source, "--tunnel-status"])
                .expect("parse rotate + status");
        let error = run_cli(&args, &DaemonConfig::default())
            .await
            .expect_err("conflicting actions");
        assert!(matches!(error, MaintenanceError::ConflictingActions));
    }

    #[tokio::test]
    async fn doctor_cannot_be_combined_with_other_one_shot_actions() {
        let args =
            Args::try_parse_from(["sbotd", "--doctor", "--clean"]).expect("parse doctor + clean");
        let error = run_cli(&args, &DaemonConfig::default())
            .await
            .expect_err("conflicting actions");
        assert!(matches!(error, MaintenanceError::ConflictingActions));
    }

    #[tokio::test]
    async fn doctor_succeeds_with_temp_paths_and_mock_model() {
        let directory = tempfile::tempdir().expect("tempdir");
        let data_dir = directory.path().join("data");
        let workspace_root = directory.path().join("workspace");
        std::fs::create_dir_all(&data_dir).expect("data dir");
        std::fs::create_dir_all(&workspace_root).expect("workspace");
        let config = DaemonConfig {
            bind: "127.0.0.1:0".to_owned(),
            data_dir,
            workspace_root,
            ..DaemonConfig::default()
        };
        let args = Args::try_parse_from(["sbotd", "--doctor"]).expect("parse doctor");
        run_cli(&args, &config)
            .await
            .expect("doctor must not report failures");
    }

    #[tokio::test]
    async fn doctor_failures_return_a_nonzero_exit_signal() {
        let directory = tempfile::tempdir().expect("tempdir");
        let data_dir = directory.path().join("data");
        let workspace_root = directory.path().join("workspace");
        std::fs::create_dir_all(&data_dir).expect("data dir");
        std::fs::create_dir_all(&workspace_root).expect("workspace");
        std::fs::write(data_dir.join("sbot.db"), b"not a sqlite database").expect("corrupt db");
        let config = DaemonConfig {
            bind: "127.0.0.1:0".to_owned(),
            data_dir,
            workspace_root,
            ..DaemonConfig::default()
        };
        let args = Args::try_parse_from(["sbotd", "--doctor"]).expect("parse doctor");
        let error = run_cli(&args, &config)
            .await
            .expect_err("corrupt database must fail the doctor");
        match error {
            MaintenanceError::DoctorFailed { failed } => assert!(failed >= 1),
            other => panic!("unexpected error: {other}"),
        }
    }

    #[tokio::test]
    async fn setup_flags_require_setup() {
        let args = Args::try_parse_from(["sbotd", "--hostname", "sbot.example.com"])
            .expect("parse hostname");
        let error = run_cli(&args, &DaemonConfig::default())
            .await
            .expect_err("hostname without setup");
        assert!(matches!(error, MaintenanceError::SetupFlagsRequireSetup));
    }

    #[tokio::test]
    async fn tunnel_setup_requires_a_hostname() {
        let args = Args::try_parse_from(["sbotd", "--tunnel-setup"]).expect("parse setup");
        let error = run_cli(&args, &DaemonConfig::default())
            .await
            .expect_err("missing hostname");
        assert!(matches!(error, MaintenanceError::MissingHostname));
    }

    #[test]
    fn setup_plan_has_snippet_and_dns_hint_without_token() {
        let token_file = Path::new("/tmp/sbot-cloudflared-token");
        let summary = build_setup_summary(
            "sbot.example.com",
            "CLOUDFLARED_TOKEN",
            token_file,
            false,
            Some(TokenSource::File),
        );
        assert!(summary.ok);
        assert_eq!(summary.hostname, "sbot.example.com");
        assert_eq!(summary.token_source, Some(TokenSource::File));
        assert!(summary.config_snippet.contains("mode = \"named\""));
        assert!(
            summary
                .config_snippet
                .contains("hostname = \"sbot.example.com\"")
        );
        assert!(
            summary
                .config_snippet
                .contains("token_file = \"/tmp/sbot-cloudflared-token\"")
        );
        assert!(summary.config_snippet.contains("use_keychain = false"));
        assert!(summary.config_snippet.contains("auto_start = true"));
        assert!(summary.dns_hint.contains("CNAME"));
        assert!(summary.dns_hint.contains("sbot.example.com"));
        assert_eq!(summary.next_steps.len(), 3);

        let json = serde_json::to_string(&summary).expect("setup JSON");
        assert!(json.contains("sbot.example.com"));
        assert!(!json.contains("token-value-that-must-not-leak"));
    }

    #[test]
    fn rotate_reads_a_file_and_reports_the_store() {
        let directory = tempfile::tempdir().expect("tempdir");
        let data_dir = directory.path().join("data");
        let token_file = data_dir.join("cloudflared-token");
        let source = directory.path().join("new-token.txt");
        std::fs::write(&source, "  rotated-token\n").expect("write new token");

        let mut config = DaemonConfig {
            data_dir,
            ..DaemonConfig::default()
        };
        config.tunnel.mode = "named".to_owned();
        config.tunnel.token_file = Some(token_file.clone());
        config.tunnel.use_keychain = false;

        let summary = rotate_token(&config, &source).expect("rotate");
        assert!(summary.ok);
        assert_eq!(summary.token_source, TokenSource::File);
        assert_eq!(
            summary.token_file.as_deref(),
            Some(token_file.to_string_lossy().as_ref())
        );
        assert_eq!(
            std::fs::read_to_string(&token_file).expect("read saved token"),
            "rotated-token"
        );
        let json = serde_json::to_string(&summary).expect("rotate JSON");
        assert!(!json.contains("rotated-token"));

        let revoked = revoke_token(&config).expect("revoke");
        assert!(revoked.ok);
        assert!(revoked.removed);
        assert!(!token_file.exists());
        let second = revoke_token(&config).expect("revoke again");
        assert!(!second.removed);
    }

    #[test]
    fn token_file_input_rejects_empty_and_oversized_files() {
        let directory = tempfile::tempdir().expect("tempdir");
        let empty = directory.path().join("empty.txt");
        std::fs::write(&empty, "  \n").expect("write empty");
        assert!(matches!(
            read_token_file(&empty),
            Err(MaintenanceError::InvalidToken(_))
        ));

        let oversized = directory.path().join("large.txt");
        std::fs::write(&oversized, "x".repeat(TOKEN_FILE_MAX_BYTES + 1)).expect("write large");
        assert!(matches!(
            read_token_file(&oversized),
            Err(MaintenanceError::InvalidToken(_))
        ));

        assert!(matches!(
            read_token_file(&directory.path().join("missing.txt")),
            Err(MaintenanceError::MissingTokenFile(_))
        ));
    }

    #[tokio::test]
    async fn backup_helper_writes_a_verified_readable_copy() {
        let dir = tempfile::tempdir().expect("tempdir");
        let database = dir.path().join("data/sbot.db");
        let destination = dir.path().join("backups/sbot-backup.db");
        let store = Store::open(&database).expect("store");
        let workspace = store
            .get_or_create_default_workspace()
            .await
            .expect("workspace")
            .id;
        store
            .append_event(workspace, EventKind::TriggerFiltered, "test", json!({}))
            .await
            .expect("event");
        let latest = store.latest_seq(workspace).await.expect("seq");

        let summary = backup(&database, &destination).await.expect("backup");
        assert!(summary.ok);
        assert_eq!(summary.quick_check, "ok");
        assert!(summary.bytes > 0);
        assert!(destination.exists());

        let restored = Store::open(&destination).expect("open backup");
        assert_eq!(
            restored.latest_seq(workspace).await.expect("backup seq"),
            latest
        );
    }

    #[tokio::test]
    async fn restore_installs_backup_and_keeps_pre_restore_copy() {
        let dir = tempfile::tempdir().expect("tempdir");
        let database = dir.path().join("data/sbot.db");
        let destination = dir.path().join("sbot-backup.db");
        let store = Store::open(&database).expect("store");
        let workspace = store
            .get_or_create_default_workspace()
            .await
            .expect("workspace")
            .id;
        store
            .append_event(workspace, EventKind::TriggerFiltered, "test", json!({}))
            .await
            .expect("event");
        let backup_seq = store.latest_seq(workspace).await.expect("seq");
        let summary = backup(&database, &destination).await.expect("backup");
        assert!(summary.bytes > 0);
        store
            .append_event(workspace, EventKind::TriggerFiltered, "test", json!({}))
            .await
            .expect("second event");
        assert!(store.latest_seq(workspace).await.expect("seq") > backup_seq);
        drop(store);

        let restored = restore(&database, &destination, true).expect("restore");
        assert!(restored.ok);
        assert_eq!(restored.quick_check, "ok");
        let pre_restore = restored.pre_restore.expect("pre-restore copy");
        assert!(Path::new(&pre_restore).exists());

        let reopened = Store::open(&database).expect("reopen");
        assert_eq!(
            reopened.latest_seq(workspace).await.expect("restored seq"),
            backup_seq
        );
    }

    #[test]
    fn restore_without_force_is_refused() {
        let dir = tempfile::tempdir().expect("tempdir");
        let database = dir.path().join("sbot.db");
        let missing = dir.path().join("backup.db");
        let error = restore(&database, &missing, false).expect_err("must refuse");
        assert!(matches!(error, MaintenanceError::ForceRequired));
    }
}
