//! Local self-diagnosis used by `sbotd --doctor`.
//!
//! Every check is read-only with respect to the database. The only writes are
//! short-lived probe files used to prove that the data directory and workspace
//! are writable; they are removed immediately. The doctor never fixes anything:
//! it reports an `action` the operator can run, so a diagnostic pass cannot
//! change data or configuration behind the user's back.
//!
//! Reports never contain token values, provider keys or file contents. Tunnel
//! checks report only the token source (`environment`, `keychain` or `file`)
//! and configured paths.

use std::fs;
use std::io;
use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use sbot_server::tunnel::validate_named_hostname;
use sbot_server::{TunnelManager, TunnelTokenStore};
use sbot_store::{IntegrityReport, LATEST_SCHEMA_VERSION, Store};

use crate::config::DaemonConfig;

/// Check passed.
pub const STATUS_OK: &str = "ok";
/// Check passed but needs operator attention.
pub const STATUS_WARN: &str = "warn";
/// Check failed; the daemon is unlikely to work until it is fixed.
pub const STATUS_FAIL: &str = "fail";

/// One diagnostic check in a [`DoctorReport`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoctorCheck {
    /// Stable identifier, e.g. `database`.
    pub id: String,
    /// One of `ok`, `warn` or `fail`.
    pub status: String,
    /// What was observed. Never contains a secret value.
    pub detail: String,
    /// Suggested operator action; empty when nothing needs doing.
    pub action: String,
}

/// Result of one `sbotd --doctor` run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoctorReport {
    /// True when no check has status `fail`. Warnings do not fail the report.
    pub ok: bool,
    pub checks: Vec<DoctorCheck>,
    pub generated_at: DateTime<Utc>,
}

/// Run every local check and return a JSON-serializable report.
///
/// The function is synchronous because all checks are local filesystem or
/// read-only SQLite operations; `--doctor` runs before the daemon and engine
/// are constructed, so blocking briefly is fine.
pub fn diagnose(config: &DaemonConfig) -> DoctorReport {
    let mut checks = Vec::new();

    checks.push(check_config(config));

    let (data_dir_check, data_dir_writable) = check_data_dir(&config.data_dir);
    checks.push(data_dir_check);

    checks.push(check_database(&config.database_path()));
    checks.push(check_local_token(&config.local_token_path()));
    checks.push(check_workspace(&config.workspace_root));
    checks.push(check_model(&config.model.default_model));
    checks.push(check_bind(&config.bind));
    checks.push(check_unix_socket(&config.data_dir, data_dir_writable));
    checks.push(check_tls(config));
    checks.push(check_cloudflared(config));
    checks.push(check_tunnel(config));

    let ok = checks
        .iter()
        .all(|check| check.status.as_str() != STATUS_FAIL);
    DoctorReport {
        ok,
        checks,
        generated_at: Utc::now(),
    }
}

fn check(
    id: &str,
    status: &str,
    detail: impl Into<String>,
    action: impl Into<String>,
) -> DoctorCheck {
    DoctorCheck {
        id: id.to_owned(),
        status: status.to_owned(),
        detail: detail.into(),
        action: action.into(),
    }
}

fn ok(id: &str, detail: impl Into<String>) -> DoctorCheck {
    check(id, STATUS_OK, detail, "")
}

fn warn(id: &str, detail: impl Into<String>, action: impl Into<String>) -> DoctorCheck {
    check(id, STATUS_WARN, detail, action)
}

fn fail(id: &str, detail: impl Into<String>, action: impl Into<String>) -> DoctorCheck {
    check(id, STATUS_FAIL, detail, action)
}

fn check_config(config: &DaemonConfig) -> DoctorCheck {
    let mut problems = Vec::new();
    if let Err(error) = config.bind.parse::<SocketAddr>() {
        problems.push(format!(
            "bind {:?} is not a socket address: {error}",
            config.bind
        ));
    }
    if config.data_dir.as_os_str().is_empty() {
        problems.push("data_dir is empty".to_owned());
    }
    if config.workspace_root.as_os_str().is_empty() {
        problems.push("workspace_root is empty".to_owned());
    } else if !config.workspace_root.exists() {
        problems.push(format!(
            "workspace_root {} does not exist",
            config.workspace_root.display()
        ));
    }
    if problems.is_empty() {
        ok(
            "config",
            format!(
                "bind={}; data_dir={}; workspace_root={}",
                config.bind,
                config.data_dir.display(),
                config.workspace_root.display()
            ),
        )
    } else {
        fail(
            "config",
            problems.join("; "),
            "fix the TOML config or pass --bind/--data-dir/--workspace-root; see `sbotd --help`",
        )
    }
}

fn check_data_dir(path: &Path) -> (DoctorCheck, bool) {
    match fs::metadata(path) {
        Ok(metadata) if !metadata.is_dir() => (
            fail(
                "data_dir",
                format!("{} exists but is not a directory", path.display()),
                "move the file aside or set --data-dir to a directory path",
            ),
            false,
        ),
        Ok(_) => match probe_writable_dir(path) {
            Ok(()) => (
                ok("data_dir", format!("{} is writable", path.display())),
                true,
            ),
            Err(error) => (
                fail(
                    "data_dir",
                    format!("{} is not writable: {error}", path.display()),
                    format!(
                        "fix permissions (for example `chmod u+rwx {}`) or set --data-dir to a writable path",
                        path.display()
                    ),
                ),
                false,
            ),
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => (
            warn(
                "data_dir",
                format!(
                    "{} does not exist; sbotd creates it on first start",
                    path.display()
                ),
                format!(
                    "start `sbotd` once or create the directory (`mkdir -p {}`)",
                    path.display()
                ),
            ),
            false,
        ),
        Err(error) => (
            fail(
                "data_dir",
                format!("cannot inspect {}: {error}", path.display()),
                "fix the directory permissions or set --data-dir to an accessible path",
            ),
            false,
        ),
    }
}

fn probe_writable_dir(path: &Path) -> io::Result<()> {
    let probe = path.join(format!(".sbot-doctor-{}.tmp", ulid::Ulid::new()));
    let result = fs::write(&probe, b"sbot doctor writability probe");
    let _ = fs::remove_file(&probe);
    result
}

fn check_database(path: &Path) -> DoctorCheck {
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return ok(
                "database",
                format!(
                    "{} does not exist; sbotd creates and migrates it on first start",
                    path.display()
                ),
            );
        }
        Err(error) => {
            return fail(
                "database",
                format!("cannot inspect {}: {error}", path.display()),
                "fix the file permissions or point --data-dir at an accessible directory",
            );
        }
    };
    if !metadata.is_file() {
        return fail(
            "database",
            format!("{} exists but is not a regular file", path.display()),
            "move the entry aside or restore a verified backup with `sbotd --restore-from <backup> --force`",
        );
    }
    match Store::check_database(path) {
        Ok(report) => database_report_check(path, &report),
        Err(error) => fail(
            "database",
            format!("cannot check {}: {error}", path.display()),
            "stop sbotd, keep a copy of the file, then restore a verified backup with `sbotd --restore-from <backup> --force`",
        ),
    }
}

fn database_report_check(path: &Path, report: &IntegrityReport) -> DoctorCheck {
    if !report.ok {
        return fail(
            "database",
            format!(
                "{}: quick_check={}; foreign_key_violations={}",
                path.display(),
                report.quick_check,
                report.foreign_key_violations
            ),
            "restore a verified backup with `sbotd --restore-from <backup> --force`; keep the damaged file for inspection",
        );
    }
    if report.schema_version < LATEST_SCHEMA_VERSION {
        return warn(
            "database",
            format!(
                "{} uses schema version {}; this binary expects {} and migrates on start",
                path.display(),
                report.schema_version,
                LATEST_SCHEMA_VERSION
            ),
            "take a backup first (`sbotd --backup-to <backup>`), then start sbotd to migrate",
        );
    }
    if report.schema_version > LATEST_SCHEMA_VERSION {
        return warn(
            "database",
            format!(
                "{} uses schema version {}, newer than this binary ({})",
                path.display(),
                report.schema_version,
                LATEST_SCHEMA_VERSION
            ),
            "upgrade sbotd to the version that wrote this database",
        );
    }
    ok(
        "database",
        format!(
            "{}: quick_check=ok; foreign_key_violations=0; schema_version={}",
            path.display(),
            report.schema_version
        ),
    )
}

fn check_local_token(path: &Path) -> DoctorCheck {
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return warn(
                "local_token",
                format!(
                    "{} does not exist; first start will create it",
                    path.display()
                ),
                "start `sbotd` once; keep the token private and never commit it",
            );
        }
        Err(error) => {
            return fail(
                "local_token",
                format!("cannot inspect {}: {error}", path.display()),
                "fix the file permissions or remove the unreadable token so first start can recreate it",
            );
        }
    };
    if !metadata.is_file() {
        return fail(
            "local_token",
            format!("{} is not a regular file", path.display()),
            "remove it and start sbotd once to recreate the token",
        );
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = metadata.permissions().mode() & 0o777;
        if mode != 0o600 {
            return warn(
                "local_token",
                format!("{} has mode {mode:o}; expected 0600", path.display()),
                format!(
                    "restrict it with `chmod 600 {}`; rotate by deleting it and restarting sbotd",
                    path.display()
                ),
            );
        }
    }
    ok(
        "local_token",
        format!("{} exists with owner-only permissions", path.display()),
    )
}

fn check_workspace(path: &Path) -> DoctorCheck {
    match fs::metadata(path) {
        Ok(metadata) if !metadata.is_dir() => fail(
            "workspace_root",
            format!("{} exists but is not a directory", path.display()),
            "set --workspace-root to a directory path tools may read and write",
        ),
        Ok(_) => match probe_writable_dir(path) {
            Ok(()) => ok(
                "workspace_root",
                format!("{} exists and is writable", path.display()),
            ),
            Err(error) => fail(
                "workspace_root",
                format!("{} is not writable: {error}", path.display()),
                format!(
                    "fix permissions (for example `chmod u+rwx {}`) or set --workspace-root to a writable directory",
                    path.display()
                ),
            ),
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => fail(
            "workspace_root",
            format!("{} does not exist", path.display()),
            format!(
                "create it (`mkdir -p {}`) or pass --workspace-root <existing-dir>",
                path.display()
            ),
        ),
        Err(error) => fail(
            "workspace_root",
            format!("cannot inspect {}: {error}", path.display()),
            "fix the directory permissions or set --workspace-root to an accessible directory",
        ),
    }
}

fn check_model(model: &str) -> DoctorCheck {
    let model = model.trim();
    if model.is_empty() {
        return fail(
            "model",
            "no model configured",
            "set SBOT_MODEL, pass --model <provider/model>, edit [model] default_model, or start `sbotd --mock` for offline use",
        );
    }
    if model.to_ascii_lowercase().contains("mock") {
        return warn(
            "model",
            format!("offline mock model: {model}"),
            "configure a real provider with SBOT_MODEL or --model before relying on task quality",
        );
    }
    ok("model", format!("model: {model}"))
}

fn check_bind(bind: &str) -> DoctorCheck {
    if let Err(error) = bind.parse::<SocketAddr>() {
        return fail(
            "bind",
            format!("{bind} is not a socket address: {error}"),
            "use a host:port address such as 127.0.0.1:8787",
        );
    }
    match TcpListener::bind(bind) {
        Ok(listener) => {
            drop(listener);
            ok("bind", format!("{bind} is available to bind"))
        }
        Err(error) => warn(
            "bind",
            format!("could not bind {bind}: {error} (a daemon may already be running)"),
            "stop the other process or choose another --bind address",
        ),
    }
}

fn check_unix_socket(data_dir: &Path, data_dir_writable: bool) -> DoctorCheck {
    let socket = data_dir.join("sbotd.sock");
    if socket.exists() {
        return warn(
            "unix_socket",
            format!(
                "{} exists; sbotd may be running or the socket is stale",
                socket.display()
            ),
            "stop sbotd; remove the socket file only when no daemon is running",
        );
    }
    if !data_dir.exists() {
        return warn(
            "unix_socket",
            format!(
                "{} cannot be created yet because {} does not exist",
                socket.display(),
                data_dir.display()
            ),
            "the socket is created automatically after the data directory exists",
        );
    }
    if !data_dir_writable {
        return fail(
            "unix_socket",
            format!(
                "parent directory {} is not writable, so {} cannot be created",
                data_dir.display(),
                socket.display()
            ),
            format!(
                "fix permissions on {} or disable the socket with --no-unix-socket",
                data_dir.display()
            ),
        );
    }
    ok(
        "unix_socket",
        format!("{} will be created on start", socket.display()),
    )
}

fn check_tls(config: &DaemonConfig) -> DoctorCheck {
    let tls = &config.tls;
    match (&tls.cert_path, &tls.key_path) {
        (Some(cert), Some(key)) => {
            for (label, path) in [("cert_path", cert), ("key_path", key)] {
                if let Err(error) = readable_file(path) {
                    return fail(
                        "tls",
                        format!("[tls] {label} {} is not readable: {error}", path.display()),
                        "fix [tls] cert_path/key_path or provision a readable certificate pair",
                    );
                }
            }
            if tls.enabled {
                ok(
                    "tls",
                    format!("TLS uses cert {} and key {}", cert.display(), key.display()),
                )
            } else {
                warn(
                    "tls",
                    format!(
                        "certificate pair configured but TLS is disabled: {} / {}",
                        cert.display(),
                        key.display()
                    ),
                    "set tls.enabled = true (or pass --tls), or remove the unused paths",
                )
            }
        }
        (None, None) => {
            if !tls.enabled {
                ok("tls", "TLS disabled")
            } else if tls.self_signed {
                warn(
                    "tls",
                    "TLS enabled with a generated self-signed certificate",
                    "pair clients explicitly by fingerprint, or configure a trusted cert_path/key_path",
                )
            } else {
                fail(
                    "tls",
                    "TLS enabled without cert_path/key_path and self_signed=false",
                    "set tls.cert_path/key_path or tls.self_signed = true",
                )
            }
        }
        _ => fail(
            "tls",
            "only one of cert_path/key_path is configured",
            "set both tls.cert_path and tls.key_path, or neither for a self-signed certificate",
        ),
    }
}

fn readable_file(path: &Path) -> io::Result<()> {
    let metadata = fs::metadata(path)?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    fs::File::open(path).map(|_| ())
}

fn detect_cloudflared(config: &DaemonConfig) -> Option<PathBuf> {
    match &config.tunnel.cloudflared_path {
        Some(path) => TunnelManager::with_cloudflared_path(0, path).detect_cloudflared(),
        None => TunnelManager::new(0).detect_cloudflared(),
    }
}

fn cloudflared_missing_detail(config: &DaemonConfig) -> String {
    match &config.tunnel.cloudflared_path {
        Some(path) => format!(
            "configured [tunnel] cloudflared_path {} is not an executable file",
            path.display()
        ),
        None => "cloudflared was not found on PATH".to_owned(),
    }
}

const CLOUDFLARED_ACTION: &str = "install cloudflared (https://developers.cloudflare.com/cloudflare-one/connections/connect-networks/downloads/) or set [tunnel] cloudflared_path";

fn check_cloudflared(config: &DaemonConfig) -> DoctorCheck {
    let mode = config.tunnel.mode.trim().to_ascii_lowercase();
    match detect_cloudflared(config) {
        Some(path) => ok("cloudflared", format!("found at {}", path.display())),
        None if matches!(mode.as_str(), "quick" | "named") => fail(
            "cloudflared",
            cloudflared_missing_detail(config),
            CLOUDFLARED_ACTION,
        ),
        None => ok(
            "cloudflared",
            format!(
                "not found; not required while tunnel mode is {}",
                config.tunnel.mode
            ),
        ),
    }
}

fn check_tunnel(config: &DaemonConfig) -> DoctorCheck {
    let mode = config.tunnel.mode.trim();
    match mode.to_ascii_lowercase().as_str() {
        "off" => ok("tunnel", "local only (tunnel mode off)"),
        "quick" => match detect_cloudflared(config) {
            Some(path) => ok(
                "tunnel",
                format!(
                    "Quick Tunnel via {} is demo-only: random URL, no SLA, no uptime guarantee",
                    path.display()
                ),
            ),
            None => fail(
                "tunnel",
                "Quick Tunnel requested but cloudflared is not installed",
                CLOUDFLARED_ACTION,
            ),
        },
        "named" => check_named_tunnel(config),
        _ => warn(
            "tunnel",
            format!("unknown tunnel mode: {mode}"),
            "set [tunnel] mode to off, quick, or named",
        ),
    }
}

fn check_named_tunnel(config: &DaemonConfig) -> DoctorCheck {
    let mut problems = Vec::new();
    let mut actions = Vec::new();

    if detect_cloudflared(config).is_none() {
        problems.push(cloudflared_missing_detail(config));
        actions.push(CLOUDFLARED_ACTION.to_owned());
    }

    let hostname = config
        .tunnel
        .hostname
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    match hostname {
        Some(hostname) => {
            if let Err(error) = validate_named_hostname(hostname) {
                problems.push(format!("hostname {hostname:?} is invalid: {error}"));
                actions.push(
                    "set a lowercase fully qualified hostname such as sbot.example.com".to_owned(),
                );
            }
        }
        None => {
            problems.push("tunnel.hostname is not set".to_owned());
            actions.push(
                "run `sbotd --tunnel-setup --hostname <host>` to configure a Named Tunnel"
                    .to_owned(),
            );
        }
    }

    let token_file = config.tunnel.token_file_path(&config.data_dir);
    let store = TunnelTokenStore::new(
        config.tunnel.token_env.clone(),
        token_file.clone(),
        config.tunnel.use_keychain,
    );
    let token_file_label = token_file
        .as_deref()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| "<data_dir>/cloudflared-token".to_owned());

    let token_source = match store.resolve() {
        Ok(Some(resolved)) => Some(resolved.source),
        Ok(None) => {
            problems.push(format!(
                "no token found in {} / keychain / {}",
                config.tunnel.token_env, token_file_label
            ));
            actions.push(format!(
                "run `sbotd --tunnel-setup --hostname <host> --tunnel-token-file <path>`, set {}, or write the token to {}",
                config.tunnel.token_env, token_file_label
            ));
            None
        }
        Err(error) => {
            problems.push(format!("token store is unusable: {error}"));
            actions.push(
                "re-save the token with `sbotd --tunnel-setup --hostname <host> --tunnel-token-file <path>` or rotate it with `sbotd --tunnel-rotate-from <path>`"
                    .to_owned(),
            );
            None
        }
    };

    #[cfg(unix)]
    let permission_warning: Option<(String, u32)> = {
        let mut warning = None;
        if token_source.is_some()
            && let Some(path) = &token_file
            && let Ok(metadata) = fs::metadata(path)
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = metadata.permissions().mode() & 0o777;
            if mode != 0o600 {
                warning = Some((path.display().to_string(), mode));
            }
        }
        warning
    };
    #[cfg(not(unix))]
    let permission_warning: Option<(String, u32)> = None;

    let hostname_label = hostname.unwrap_or("<unset>");
    if !problems.is_empty() {
        return fail(
            "tunnel",
            format!("named tunnel {hostname_label}: {}", problems.join("; ")),
            actions.join("; "),
        );
    }
    if let Some((path, mode)) = permission_warning {
        return warn(
            "tunnel",
            format!(
                "named tunnel {hostname_label} is configured; token file {path} has mode {mode:o}, expected 0600"
            ),
            format!(
                "restrict the token file with `chmod 600 {path}` or rotate it with `sbotd --tunnel-rotate-from <path>`"
            ),
        );
    }
    ok(
        "tunnel",
        format!(
            "named tunnel {hostname_label} is configured (token source: {})",
            token_source
                .map(|source| source.to_string())
                .unwrap_or_else(|| "none".to_owned())
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn test_config(root: &Path) -> DaemonConfig {
        let data_dir = root.join("data");
        let workspace_root = root.join("workspace");
        fs::create_dir_all(&data_dir).expect("data dir");
        fs::create_dir_all(&workspace_root).expect("workspace");
        DaemonConfig {
            bind: "127.0.0.1:0".to_owned(),
            data_dir,
            workspace_root,
            ..DaemonConfig::default()
        }
    }

    fn by_id(report: &DoctorReport) -> HashMap<&str, &DoctorCheck> {
        report
            .checks
            .iter()
            .map(|check| (check.id.as_str(), check))
            .collect()
    }

    #[test]
    fn temp_config_reports_no_failures() {
        let directory = tempfile::tempdir().expect("tempdir");
        let config = test_config(directory.path());

        let report = diagnose(&config);
        assert!(report.ok, "unexpected failures: {report:#?}");
        assert!(
            report
                .checks
                .iter()
                .all(|check| check.status != STATUS_FAIL),
            "unexpected failures: {report:#?}"
        );

        let checks = by_id(&report);
        for id in [
            "config",
            "data_dir",
            "database",
            "local_token",
            "workspace_root",
            "model",
            "bind",
            "unix_socket",
            "tls",
            "cloudflared",
            "tunnel",
        ] {
            assert!(checks.contains_key(id), "missing check {id}");
        }
        assert_eq!(checks["data_dir"].status, STATUS_OK);
        assert_eq!(checks["database"].status, STATUS_OK);
        assert_eq!(checks["workspace_root"].status, STATUS_OK);
        assert_eq!(checks["bind"].status, STATUS_OK);
        assert_eq!(checks["tunnel"].status, STATUS_OK);
        assert_eq!(checks["model"].status, STATUS_WARN);
        assert_eq!(checks["local_token"].status, STATUS_WARN);
    }

    #[test]
    fn missing_data_dir_warns_without_creating_it() {
        let directory = tempfile::tempdir().expect("tempdir");
        let workspace_root = directory.path().join("workspace");
        fs::create_dir_all(&workspace_root).expect("workspace");
        let data_dir = directory.path().join("missing-data");
        let config = DaemonConfig {
            bind: "127.0.0.1:0".to_owned(),
            data_dir: data_dir.clone(),
            workspace_root,
            ..DaemonConfig::default()
        };

        let report = diagnose(&config);
        assert!(report.ok, "warnings must not fail the report: {report:#?}");
        assert!(!data_dir.exists(), "doctor must not create the data dir");

        let checks = by_id(&report);
        assert_eq!(checks["data_dir"].status, STATUS_WARN);
        assert!(checks["data_dir"].action.contains("start `sbotd`"));
        assert_eq!(checks["local_token"].status, STATUS_WARN);
        assert_eq!(checks["unix_socket"].status, STATUS_WARN);
    }

    #[test]
    fn corrupt_database_fails_with_a_restore_action() {
        let directory = tempfile::tempdir().expect("tempdir");
        let config = test_config(directory.path());
        fs::write(config.database_path(), b"this is not a sqlite database").expect("corrupt db");

        let report = diagnose(&config);
        assert!(!report.ok);
        let checks = by_id(&report);
        assert_eq!(checks["database"].status, STATUS_FAIL);
        assert!(checks["database"].action.contains("--restore-from"));
    }

    #[test]
    fn schema_version_drift_warns_with_actions() {
        let path = Path::new("/tmp/sbot.db");
        let older = IntegrityReport {
            quick_check: "ok".to_owned(),
            foreign_key_violations: 0,
            schema_version: LATEST_SCHEMA_VERSION - 1,
            ok: true,
        };
        let check = database_report_check(path, &older);
        assert_eq!(check.status, STATUS_WARN);
        assert!(check.action.contains("--backup-to"));
        assert!(check.action.contains("migrate"));

        let newer = IntegrityReport {
            schema_version: LATEST_SCHEMA_VERSION + 1,
            ..older.clone()
        };
        let check = database_report_check(path, &newer);
        assert_eq!(check.status, STATUS_WARN);
        assert!(check.action.contains("upgrade sbotd"));

        let current = IntegrityReport {
            schema_version: LATEST_SCHEMA_VERSION,
            ..older
        };
        assert_eq!(database_report_check(path, &current).status, STATUS_OK);
    }

    #[test]
    fn named_tunnel_missing_configuration_fails_with_actionable_paths() {
        let directory = tempfile::tempdir().expect("tempdir");
        let mut config = test_config(directory.path());
        config.tunnel.mode = "named".to_owned();
        config.tunnel.hostname = None;
        config.tunnel.token_file = Some(directory.path().join("missing-token"));
        config.tunnel.use_keychain = false;
        config.tunnel.cloudflared_path = Some(directory.path().join("missing-cloudflared"));

        let report = diagnose(&config);
        assert!(!report.ok);
        let checks = by_id(&report);
        let tunnel = checks["tunnel"];
        assert_eq!(tunnel.status, STATUS_FAIL);
        assert!(tunnel.detail.contains("hostname"), "{tunnel:#?}");
        assert!(tunnel.detail.contains("token"), "{tunnel:#?}");
        assert!(tunnel.action.contains("--tunnel-setup"), "{tunnel:#?}");
        assert!(tunnel.detail.contains("missing-cloudflared"), "{tunnel:#?}");

        let cloudflared = checks["cloudflared"];
        assert_eq!(cloudflared.status, STATUS_FAIL);
        assert!(cloudflared.action.contains("install cloudflared"));
    }

    #[test]
    fn tls_self_signed_warns_about_pairing() {
        let directory = tempfile::tempdir().expect("tempdir");
        let mut config = test_config(directory.path());
        config.tls.enabled = true;
        config.tls.self_signed = true;

        let report = diagnose(&config);
        let checks = by_id(&report);
        assert_eq!(checks["tls"].status, STATUS_WARN);
        assert!(checks["tls"].action.contains("fingerprint"));
    }

    #[test]
    fn tunnel_mode_off_is_local_only() {
        let check = check_tunnel(&DaemonConfig::default());
        assert_eq!(check.status, STATUS_OK);
        assert!(check.detail.contains("local only"));
    }

    #[test]
    fn report_serializes_without_secret_placeholders() {
        let directory = tempfile::tempdir().expect("tempdir");
        let config = test_config(directory.path());
        let report = diagnose(&config);
        let json = serde_json::to_string(&report).expect("serialize report");
        assert!(json.contains("\"generated_at\""));
        assert!(json.contains("\"checks\""));
        assert!(json.contains("\"model\""));
        assert!(!json.contains("token-value"));
    }
}
