//! Command-line arguments for `sbotd`.
//!
//! Parsing lives in the library so flag contracts can be tested without
//! starting the daemon.

use std::path::PathBuf;

use clap::Parser;

#[derive(Debug, Parser)]
#[command(name = "sbotd", version, about = "SBOT resident agent daemon")]
pub struct Args {
    /// TOML config file (also SBOT_CONFIG).
    #[arg(long, env = "SBOT_CONFIG")]
    pub config: Option<PathBuf>,
    /// Listen address, e.g. 127.0.0.1:8787.
    #[arg(long)]
    pub bind: Option<String>,
    /// Data directory for SQLite, token and backups.
    #[arg(long)]
    pub data_dir: Option<PathBuf>,
    /// Directory tools are allowed to read/write.
    #[arg(long)]
    pub workspace_root: Option<PathBuf>,
    /// Directory of the built NSH mobile web app served at /m
    /// (env SBOT_MOBILE_WEB_DIR; default: <data_dir>/mobile-web).
    #[arg(long, env = "SBOT_MOBILE_WEB_DIR")]
    pub mobile_web_dir: Option<PathBuf>,
    /// Model reference provider/model (overrides config).
    #[arg(long)]
    pub model: Option<String>,
    /// Force the offline deterministic mock provider.
    #[arg(long)]
    pub mock: bool,
    /// Enable TLS with a self-signed certificate (or configured cert/key).
    #[arg(long)]
    pub tls: bool,
    /// Start a Cloudflare Quick Tunnel after binding.
    #[arg(long)]
    pub tunnel: bool,
    /// Read a new Named Tunnel token from PATH, save it, print JSON and exit.
    #[arg(long, value_name = "PATH")]
    pub tunnel_rotate_from: Option<PathBuf>,
    /// Delete the stored Named Tunnel token, print JSON and exit.
    #[arg(long)]
    pub tunnel_revoke: bool,
    /// Print Named Tunnel status JSON (no token value) and exit.
    #[arg(long)]
    pub tunnel_status: bool,
    /// Guided Named Tunnel setup: save an optional token, print JSON and exit.
    #[arg(long)]
    pub tunnel_setup: bool,
    /// Hostname for --tunnel-setup, e.g. sbot.example.com.
    #[arg(long = "hostname", value_name = "HOST")]
    pub tunnel_hostname: Option<String>,
    /// Read the setup token from PATH instead of stdin.
    #[arg(long, value_name = "PATH")]
    pub tunnel_token_file: Option<PathBuf>,
    /// Write an online backup of the database, print a JSON summary and exit.
    #[arg(long, value_name = "PATH")]
    pub backup_to: Option<PathBuf>,
    /// Restore the database from a backup; requires --force.
    #[arg(long, value_name = "PATH")]
    pub restore_from: Option<PathBuf>,
    /// Allow --restore-from to replace the current database.
    #[arg(long)]
    pub force: bool,
    /// Remove old spills, undo backups, logs and temp files, print JSON and exit.
    #[arg(long)]
    pub clean: bool,
    /// Run local self-diagnosis, print a JSON report and exit.
    #[arg(long)]
    pub doctor: bool,
    /// Retention window in days for --clean and scheduled cleanup.
    #[arg(long, default_value_t = 30)]
    pub clean_days: u64,
    /// Report what --clean would remove without deleting anything.
    #[arg(long)]
    pub clean_dry_run: bool,
    /// Unix socket for local JSON-RPC (default: <data_dir>/sbotd.sock).
    #[arg(long, value_name = "PATH")]
    pub unix_socket: Option<PathBuf>,
    /// Disable the local Unix-socket listener.
    #[arg(long)]
    pub no_unix_socket: bool,
    /// Enable debug logging.
    #[arg(long)]
    pub verbose: bool,
}

impl Args {
    /// Whether the process should run a one-shot command instead of the daemon.
    pub fn has_one_shot_action(&self) -> bool {
        self.clean
            || self.doctor
            || self.backup_to.is_some()
            || self.restore_from.is_some()
            || self.tunnel_rotate_from.is_some()
            || self.tunnel_revoke
            || self.tunnel_status
            || self.tunnel_setup
    }

    /// Number of mutually exclusive one-shot actions requested.
    pub fn one_shot_action_count(&self) -> usize {
        [
            self.clean,
            self.doctor,
            self.backup_to.is_some(),
            self.restore_from.is_some(),
            self.tunnel_rotate_from.is_some(),
            self.tunnel_revoke,
            self.tunnel_status,
            self.tunnel_setup,
        ]
        .into_iter()
        .filter(|requested| *requested)
        .count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mobile_web_dir_flag_parses() {
        let args = Args::try_parse_from(["sbotd", "--mobile-web-dir", "/tmp/sbot-mobile"])
            .expect("parse mobile web dir");
        assert_eq!(
            args.mobile_web_dir.as_deref(),
            Some(std::path::Path::new("/tmp/sbot-mobile"))
        );
    }

    #[test]
    fn backup_flag_parses() {
        let args = Args::try_parse_from(["sbotd", "--backup-to", "/tmp/sbot-backup.db"])
            .expect("parse backup flag");
        assert_eq!(
            args.backup_to.as_deref(),
            Some(std::path::Path::new("/tmp/sbot-backup.db"))
        );
        assert!(args.restore_from.is_none());
        assert!(!args.force);
    }

    #[test]
    fn unix_socket_flags_parse() {
        let args = Args::try_parse_from(["sbotd", "--unix-socket", "/tmp/sbotd.sock"])
            .expect("parse unix socket");
        assert_eq!(
            args.unix_socket.as_deref(),
            Some(std::path::Path::new("/tmp/sbotd.sock"))
        );
        assert!(!args.no_unix_socket);

        let args = Args::try_parse_from(["sbotd", "--no-unix-socket"]).expect("parse disable");
        assert!(args.no_unix_socket);
        assert!(args.unix_socket.is_none());
    }

    #[test]
    fn restore_flags_parse() {
        let args =
            Args::try_parse_from(["sbotd", "--restore-from", "/tmp/sbot-backup.db", "--force"])
                .expect("parse restore flags");
        assert_eq!(
            args.restore_from.as_deref(),
            Some(std::path::Path::new("/tmp/sbot-backup.db"))
        );
        assert!(args.force);
        assert!(args.backup_to.is_none());
    }

    #[test]
    fn restore_accepts_missing_force_at_parse_time() {
        let args = Args::try_parse_from(["sbotd", "--restore-from", "backup.db"]).expect("parse");
        assert!(!args.force);
    }

    #[test]
    fn clean_flags_parse() {
        let args =
            Args::try_parse_from(["sbotd", "--clean", "--clean-days", "7", "--clean-dry-run"])
                .expect("parse clean flags");
        assert!(args.clean);
        assert_eq!(args.clean_days, 7);
        assert!(args.clean_dry_run);
        assert!(args.backup_to.is_none());
        assert!(args.restore_from.is_none());

        let defaults = Args::try_parse_from(["sbotd", "--clean"]).expect("parse clean defaults");
        assert_eq!(defaults.clean_days, 30);
        assert!(!defaults.clean_dry_run);
    }

    #[test]
    fn tunnel_lifecycle_flags_parse() {
        let args = Args::try_parse_from([
            "sbotd",
            "--tunnel-rotate-from",
            "/tmp/new-token.txt",
            "--tunnel-status",
        ])
        .expect("parse tunnel lifecycle flags");
        assert_eq!(
            args.tunnel_rotate_from.as_deref(),
            Some(std::path::Path::new("/tmp/new-token.txt"))
        );
        assert!(args.tunnel_status);
        assert!(!args.tunnel_revoke);
        assert!(!args.tunnel_setup);
        assert!(args.has_one_shot_action());
        assert_eq!(args.one_shot_action_count(), 2);

        let revoke = Args::try_parse_from(["sbotd", "--tunnel-revoke"]).expect("parse revoke");
        assert!(revoke.tunnel_revoke);
        assert_eq!(revoke.one_shot_action_count(), 1);

        let setup = Args::try_parse_from([
            "sbotd",
            "--tunnel-setup",
            "--hostname",
            "sbot.example.com",
            "--tunnel-token-file",
            "/tmp/token.txt",
        ])
        .expect("parse setup");
        assert!(setup.tunnel_setup);
        assert_eq!(setup.tunnel_hostname.as_deref(), Some("sbot.example.com"));
        assert_eq!(
            setup.tunnel_token_file.as_deref(),
            Some(std::path::Path::new("/tmp/token.txt"))
        );
        assert!(!setup.tunnel);
    }

    #[test]
    fn doctor_flag_parses_and_conflicts_with_other_actions() {
        let args = Args::try_parse_from(["sbotd", "--doctor"]).expect("parse doctor");
        assert!(args.doctor);
        assert!(args.has_one_shot_action());
        assert_eq!(args.one_shot_action_count(), 1);

        let conflict =
            Args::try_parse_from(["sbotd", "--doctor", "--clean"]).expect("parse conflict");
        assert_eq!(conflict.one_shot_action_count(), 2);
        assert_eq!(
            Args::try_parse_from(["sbotd", "--doctor", "--backup-to", "backup.db"])
                .expect("parse backup conflict")
                .one_shot_action_count(),
            2
        );
    }

    #[test]
    fn default_arguments_keep_normal_daemon_behavior() {
        let args = Args::try_parse_from(["sbotd"]).expect("parse defaults");
        assert!(args.backup_to.is_none());
        assert!(args.restore_from.is_none());
        assert!(!args.force);
        assert!(!args.clean);
        assert!(!args.doctor);
        assert!(!args.clean_dry_run);
        assert!(!args.mock);
        assert!(!args.has_one_shot_action());
        assert_eq!(args.one_shot_action_count(), 0);
        assert!(args.tunnel_rotate_from.is_none());
        assert!(!args.tunnel_revoke);
        assert!(!args.tunnel_status);
        assert!(!args.tunnel_setup);
        assert!(args.tunnel_hostname.is_none());
        assert!(args.tunnel_token_file.is_none());
    }
}
