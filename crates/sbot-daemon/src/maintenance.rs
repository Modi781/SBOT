//! Maintenance commands used by `sbotd --clean/--backup-to/--restore-from`.
//!
//! All commands run before the engine or server is constructed and print a
//! single-line JSON summary on success. Restore is destructive by design and
//! therefore requires `--force`; the previous database is retained next to the
//! target as `<db>.pre-restore-<ulid>`.

use std::fs::OpenOptions;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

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

#[derive(Debug, Error)]
pub enum MaintenanceError {
    #[error("--clean, --backup-to and --restore-from cannot be used together")]
    ConflictingActions,
    #[error("--restore-from requires --force to replace the current database")]
    ForceRequired,
    #[error("backup file not found: {0}")]
    MissingBackup(String),
    #[error("source and destination are the same database: {0}")]
    SameDatabase(String),
    #[error("database integrity check failed: {0}")]
    Integrity(String),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

/// Dispatch `--clean` / `--backup-to` / `--restore-from` for the daemon entry
/// point.
pub async fn run_cli(args: &Args, config: &DaemonConfig) -> Result<(), MaintenanceError> {
    if args.clean {
        if args.backup_to.is_some() || args.restore_from.is_some() {
            return Err(MaintenanceError::ConflictingActions);
        }
        let policy = CleanupPolicy::from_days(args.clean_days, args.clean_dry_run);
        let summary = cleanup(&config.data_dir, &config.workspace_root, &policy);
        println!("{}", serde_json::to_string(&summary)?);
        return Ok(());
    }
    match (&args.backup_to, &args.restore_from) {
        (Some(_), Some(_)) => Err(MaintenanceError::ConflictingActions),
        (Some(destination), None) => {
            let summary = backup(config.database_path(), destination).await?;
            println!("{}", serde_json::to_string(&summary)?);
            Ok(())
        }
        (None, Some(source)) => {
            let summary = restore(config.database_path(), source, args.force)?;
            println!("{}", serde_json::to_string(&summary)?);
            Ok(())
        }
        (None, None) => Ok(()),
    }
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
