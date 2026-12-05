//! Bounded, best-effort disk cleanup for daemon-managed files.
//!
//! Cleanup is deliberately conservative: it only visits the exact directories
//! and file-name patterns listed in [`cleanup`], never recurses into the
//! workspace, never follows symlinks and never touches the SQLite database,
//! WAL/SHM sidecars, configuration, tokens, memories or task files.
//!
//! Temporary files have a shorter retention (one day) because a partially
//! written spill or atomic-write scratch file is always safe to discard once
//! its writer can no longer be running.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

/// Environment variable that controls scheduled cleanup retention in days.
pub const ENV_CLEANUP_DAYS: &str = "SBOT_CLEANUP_DAYS";
/// Default retention for spilled context, undo backups, logs and backups.
pub const DEFAULT_CLEANUP_DAYS: u64 = 30;
/// Temporary files are always safe to remove after this age.
pub const TEMP_FILE_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);
/// Interval between scheduled cleanup runs in a long-lived daemon.
pub const CLEANUP_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);

/// Retention and execution mode for one cleanup pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CleanupPolicy {
    /// Delete managed files whose modification time is older than this.
    pub older_than: Duration,
    /// Report what would be removed without deleting anything.
    pub dry_run: bool,
}

impl CleanupPolicy {
    /// Build a policy from a retention expressed in whole days.
    pub fn from_days(days: u64, dry_run: bool) -> Self {
        Self {
            older_than: Duration::from_secs(days.saturating_mul(24 * 60 * 60)),
            dry_run,
        }
    }
}

/// Result of one cleanup pass.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleanupSummary {
    /// Files matching a cleanup target and inspected.
    pub scanned: u64,
    /// Files removed (or that would be removed in a dry run).
    pub removed: u64,
    /// Bytes removed (or that would be removed in a dry run).
    pub freed_bytes: u64,
    /// Matching files left in place (too new, not regular, or a symlink).
    pub skipped: u64,
    /// Redacted file-name/message pairs for I/O failures.
    pub errors: Vec<String>,
    /// Whether this pass was a dry run.
    pub dry_run: bool,
}

impl CleanupSummary {
    fn new(dry_run: bool) -> Self {
        Self {
            scanned: 0,
            removed: 0,
            freed_bytes: 0,
            skipped: 0,
            errors: Vec::new(),
            dry_run,
        }
    }
}

/// Read `SBOT_CLEANUP_DAYS` (default [`DEFAULT_CLEANUP_DAYS`]).
///
/// `0` disables scheduled cleanup; invalid values fall back to the default.
pub fn cleanup_days_from_env() -> u64 {
    std::env::var(ENV_CLEANUP_DAYS)
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_CLEANUP_DAYS)
}

/// Remove old daemon-managed artifacts below `data_dir` and the workspace
/// `.sbot` directory.
///
/// Only these locations are considered:
///
/// - `<workspace_root>/.sbot/context/*.txt`, `*.json` and `*.tmp`
/// - `<workspace_root>/.sbot/undo/*` and `*.tmp`
/// - `<workspace_root>/.sbot/*.tmp`
/// - `<data_dir>/*.bak`, `*.pre-restore-*`, `*.pre-migrate-*` and `*.tmp`
/// - `<data_dir>/logs/*.log` and `*.log.*` (when the directory exists)
///
/// Non-regular files and symlinks are skipped and never followed. A symlinked
/// directory is not entered. Individual failures are collected in
/// [`CleanupSummary::errors`] so startup and scheduled runs never abort.
pub fn cleanup(data_dir: &Path, workspace_root: &Path, policy: &CleanupPolicy) -> CleanupSummary {
    let sbot_dir = workspace_root.join(".sbot");
    let mut collector = Collector::default();

    collector.collect_dir(&sbot_dir.join("context"), |name| {
        if name.ends_with(".txt") || name.ends_with(".json") {
            Some(Retention::Policy)
        } else if name.ends_with(".tmp") {
            Some(Retention::Temp)
        } else {
            None
        }
    });
    collector.collect_dir(&sbot_dir.join("undo"), |name| {
        if name.ends_with(".tmp") {
            Some(Retention::Temp)
        } else {
            Some(Retention::Policy)
        }
    });
    collector.collect_dir(&sbot_dir, |name| {
        name.ends_with(".tmp").then_some(Retention::Temp)
    });
    collector.collect_dir(data_dir, |name| {
        if name.ends_with(".tmp") {
            Some(Retention::Temp)
        } else if name.ends_with(".bak")
            || name.contains(".pre-restore-")
            || name.contains(".pre-migrate-")
        {
            Some(Retention::Policy)
        } else {
            None
        }
    });
    collector.collect_dir(&data_dir.join("logs"), |name| {
        (name.ends_with(".log") || name.contains(".log.")).then_some(Retention::Policy)
    });

    let mut summary = CleanupSummary::new(policy.dry_run);
    summary.skipped = collector.skipped;
    summary.errors = collector.errors;

    for candidate in collector.candidates {
        summary.scanned += 1;
        let metadata = match fs::symlink_metadata(&candidate.path) {
            Ok(metadata) => metadata,
            Err(error) => {
                summary.skipped += 1;
                if error.kind() != std::io::ErrorKind::NotFound {
                    summary
                        .errors
                        .push(format!("{}: {error}", redacted_name(&candidate.path)));
                }
                continue;
            }
        };
        let file_type = metadata.file_type();
        if file_type.is_symlink() || !file_type.is_file() {
            summary.skipped += 1;
            continue;
        }

        let retention = match candidate.retention {
            Retention::Policy => policy.older_than,
            // A scratch/temp file is safe to discard after a day even when the
            // general retention window is longer. Never extend it past the
            // caller's requested window when that is shorter.
            Retention::Temp => policy.older_than.min(TEMP_FILE_MAX_AGE),
        };
        let Ok(modified) = metadata.modified() else {
            summary.skipped += 1;
            continue;
        };
        let cutoff = SystemTime::now()
            .checked_sub(retention)
            .unwrap_or(SystemTime::UNIX_EPOCH);
        if modified > cutoff {
            summary.skipped += 1;
            continue;
        }

        if policy.dry_run {
            summary.removed += 1;
            summary.freed_bytes = summary.freed_bytes.saturating_add(metadata.len());
            continue;
        }

        match fs::remove_file(&candidate.path) {
            Ok(()) => {
                summary.removed += 1;
                summary.freed_bytes = summary.freed_bytes.saturating_add(metadata.len());
            }
            Err(error) => {
                summary
                    .errors
                    .push(format!("{}: {error}", redacted_name(&candidate.path)));
            }
        }
    }

    summary
}

/// Delete a file name from error strings. Full paths may contain a user name or
/// other local detail and are not needed to diagnose cleanup failures.
fn redacted_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "<unknown>".to_owned())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Retention {
    Policy,
    Temp,
}

struct Candidate {
    path: PathBuf,
    retention: Retention,
}

#[derive(Default)]
struct Collector {
    candidates: Vec<Candidate>,
    seen: HashSet<PathBuf>,
    skipped: u64,
    errors: Vec<String>,
}

impl Collector {
    /// Collect matching regular names from one managed directory.
    ///
    /// The directory itself is stat-checked first so a symlinked `logs` or
    /// `.sbot/undo` cannot redirect cleanup into user files.
    fn collect_dir(&mut self, dir: &Path, classify: impl Fn(&str) -> Option<Retention>) {
        match fs::symlink_metadata(dir) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                self.skipped += 1;
                return;
            }
            Ok(metadata) if !metadata.is_dir() => {
                self.skipped += 1;
                return;
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
            Err(error) => {
                self.errors.push(format!("{}: {error}", redacted_name(dir)));
                return;
            }
        }

        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(error) => {
                self.errors.push(format!("{}: {error}", redacted_name(dir)));
                return;
            }
        };
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    self.errors.push(format!("{}: {error}", redacted_name(dir)));
                    continue;
                }
            };
            let file_name = entry.file_name();
            let Some(name) = file_name.to_str() else {
                continue;
            };
            let Some(retention) = classify(name) else {
                continue;
            };
            let path = entry.path();
            if self.seen.insert(path.clone()) {
                self.candidates.push(Candidate { path, retention });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{File, FileTimes};

    const DAY: Duration = Duration::from_secs(24 * 60 * 60);

    fn write_aged(path: &Path, contents: &str, age: Duration) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(path, contents).expect("write file");
        let when = SystemTime::now().checked_sub(age).expect("age before now");
        let times = FileTimes::new().set_accessed(when).set_modified(when);
        File::options()
            .write(true)
            .open(path)
            .expect("open file")
            .set_times(times)
            .expect("set file times");
    }

    fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().expect("tempdir");
        let data_dir = dir.path().join("data");
        let workspace_root = dir.path().join("workspace");
        (dir, data_dir, workspace_root)
    }

    #[test]
    fn removes_only_old_managed_files() {
        let (_dir, data_dir, workspace_root) = fixture();
        let sbot = workspace_root.join(".sbot");

        write_aged(&sbot.join("context/old-spill.txt"), "old spill", 40 * DAY);
        write_aged(&sbot.join("context/new-spill.txt"), "new spill", DAY);
        write_aged(&sbot.join("undo/old-backup"), "old undo", 40 * DAY);
        write_aged(&sbot.join("undo/new-backup"), "new undo", DAY);
        write_aged(&data_dir.join("logs/sbotd.out.log"), "old log", 40 * DAY);
        write_aged(&data_dir.join("logs/sbotd.err.log.1"), "rotated", 40 * DAY);
        write_aged(&data_dir.join("sbot.db.bak"), "old backup", 40 * DAY);
        write_aged(
            &data_dir.join("sbot.db.pre-restore-01JTEST"),
            "old restore",
            40 * DAY,
        );
        write_aged(
            &data_dir.join("sbot.db.pre-migrate-0001"),
            "old migration",
            40 * DAY,
        );
        write_aged(&data_dir.join("state.tmp"), "old temp", 40 * DAY);
        write_aged(&sbot.join("scratch.tmp"), "old temp", 40 * DAY);
        write_aged(&sbot.join("context/spill.tmp"), "old temp", 40 * DAY);
        write_aged(&sbot.join("undo/restore.tmp"), "old temp", 40 * DAY);

        // New managed files and files outside the target set must survive.
        write_aged(&data_dir.join("sbot.db"), "database", 40 * DAY);
        write_aged(&data_dir.join("sbot.db-wal"), "wal", 40 * DAY);
        write_aged(&data_dir.join("local.token"), "token", 40 * DAY);
        write_aged(
            &data_dir.join("fresh.tmp"),
            "new temp",
            Duration::from_secs(3600),
        );
        write_aged(&data_dir.join("logs/new.log"), "new log", DAY);
        write_aged(&sbot.join("context/note.md"), "user note", 40 * DAY);
        write_aged(&sbot.join("memory.sbotmem"), "memory", 40 * DAY);
        write_aged(&workspace_root.join("user.txt"), "user file", 40 * DAY);

        let summary = cleanup(
            &data_dir,
            &workspace_root,
            &CleanupPolicy::from_days(30, false),
        );

        assert!(summary.errors.is_empty(), "{:?}", summary.errors);
        assert_eq!(summary.removed, 11);
        assert_eq!(summary.scanned, 15);
        assert_eq!(summary.skipped, 4);
        assert!(!summary.dry_run);
        assert!(summary.freed_bytes > 0);

        assert!(!sbot.join("context/old-spill.txt").exists());
        assert!(!sbot.join("undo/old-backup").exists());
        assert!(!data_dir.join("logs/sbotd.out.log").exists());
        assert!(!data_dir.join("logs/sbotd.err.log.1").exists());
        assert!(!data_dir.join("sbot.db.bak").exists());
        assert!(!data_dir.join("sbot.db.pre-restore-01JTEST").exists());
        assert!(!data_dir.join("sbot.db.pre-migrate-0001").exists());
        assert!(!data_dir.join("state.tmp").exists());
        assert!(!sbot.join("scratch.tmp").exists());
        assert!(!sbot.join("context/spill.tmp").exists());
        assert!(!sbot.join("undo/restore.tmp").exists());

        assert!(sbot.join("context/new-spill.txt").exists());
        assert!(sbot.join("undo/new-backup").exists());
        assert!(data_dir.join("logs/new.log").exists());
        assert!(data_dir.join("fresh.tmp").exists());
        assert!(data_dir.join("sbot.db").exists());
        assert!(data_dir.join("sbot.db-wal").exists());
        assert!(data_dir.join("local.token").exists());
        assert!(sbot.join("context/note.md").exists());
        assert!(sbot.join("memory.sbotmem").exists());
        assert!(workspace_root.join("user.txt").exists());
    }

    #[test]
    fn dry_run_counts_but_deletes_nothing() {
        let (_dir, data_dir, workspace_root) = fixture();
        let sbot = workspace_root.join(".sbot");
        write_aged(&sbot.join("context/old-spill.txt"), "12345", 40 * DAY);
        write_aged(&sbot.join("undo/old-backup"), "1234567", 40 * DAY);
        write_aged(&data_dir.join("logs/sbotd.out.log"), "123", 40 * DAY);

        let summary = cleanup(
            &data_dir,
            &workspace_root,
            &CleanupPolicy::from_days(30, true),
        );

        assert!(summary.dry_run);
        assert!(summary.errors.is_empty(), "{:?}", summary.errors);
        assert_eq!(summary.scanned, 3);
        assert_eq!(summary.removed, 3);
        assert_eq!(summary.freed_bytes, 15);
        assert!(sbot.join("context/old-spill.txt").exists());
        assert!(sbot.join("undo/old-backup").exists());
        assert!(data_dir.join("logs/sbotd.out.log").exists());
    }

    #[cfg(unix)]
    #[test]
    fn skips_symlinks_without_following_them() {
        use std::os::unix::fs::symlink;

        let (dir, data_dir, workspace_root) = fixture();
        let outside = dir.path().join("outside.txt");
        write_aged(&outside, "do not delete", 40 * DAY);
        let undo = workspace_root.join(".sbot/undo");
        fs::create_dir_all(&undo).expect("undo dir");
        symlink(&outside, undo.join("escape")).expect("symlink");

        let summary = cleanup(
            &data_dir,
            &workspace_root,
            &CleanupPolicy::from_days(30, false),
        );

        assert!(summary.errors.is_empty(), "{:?}", summary.errors);
        assert_eq!(summary.removed, 0);
        assert_eq!(summary.skipped, 1);
        assert!(outside.exists());
        assert!(undo.join("escape").symlink_metadata().is_ok());
    }

    #[test]
    fn temp_files_use_a_one_day_retention() {
        let (_dir, data_dir, workspace_root) = fixture();
        let sbot = workspace_root.join(".sbot");

        write_aged(&data_dir.join("ancient.tmp"), "old", 30 * DAY);
        write_aged(
            &data_dir.join("recent.tmp"),
            "new",
            Duration::from_secs(3600),
        );
        write_aged(&sbot.join("cache.tmp"), "old", 2 * DAY);
        write_aged(&sbot.join("context/scratch.tmp"), "old", 2 * DAY);
        write_aged(&sbot.join("undo/backup.tmp"), "old", 2 * DAY);
        write_aged(
            &sbot.join("undo/fresh.tmp"),
            "new",
            Duration::from_secs(3600),
        );

        let summary = cleanup(
            &data_dir,
            &workspace_root,
            &CleanupPolicy::from_days(30, false),
        );

        assert!(summary.errors.is_empty(), "{:?}", summary.errors);
        assert_eq!(summary.removed, 4);
        assert_eq!(summary.skipped, 2);
        assert!(!data_dir.join("ancient.tmp").exists());
        assert!(!sbot.join("cache.tmp").exists());
        assert!(!sbot.join("context/scratch.tmp").exists());
        assert!(!sbot.join("undo/backup.tmp").exists());
        assert!(data_dir.join("recent.tmp").exists());
        assert!(sbot.join("undo/fresh.tmp").exists());
    }

    #[cfg(unix)]
    #[test]
    fn does_not_enter_a_symlinked_managed_directory() {
        use std::os::unix::fs::symlink;

        let (dir, data_dir, workspace_root) = fixture();
        let victim = dir.path().join("victim");
        write_aged(&victim.join("old.txt"), "user file", 40 * DAY);
        fs::create_dir_all(workspace_root.join(".sbot")).expect("sbot dir");
        symlink(&victim, workspace_root.join(".sbot/context")).expect("symlinked context");

        let summary = cleanup(
            &data_dir,
            &workspace_root,
            &CleanupPolicy::from_days(30, false),
        );

        assert_eq!(summary.removed, 0);
        assert_eq!(summary.skipped, 1);
        assert!(victim.join("old.txt").exists());
    }
}
