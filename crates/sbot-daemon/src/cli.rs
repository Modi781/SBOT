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
    /// Write an online backup of the database, print a JSON summary and exit.
    #[arg(long, value_name = "PATH")]
    pub backup_to: Option<PathBuf>,
    /// Restore the database from a backup; requires --force.
    #[arg(long, value_name = "PATH")]
    pub restore_from: Option<PathBuf>,
    /// Allow --restore-from to replace the current database.
    #[arg(long)]
    pub force: bool,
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

#[cfg(test)]
mod tests {
    use super::*;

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
    fn default_arguments_keep_normal_daemon_behavior() {
        let args = Args::try_parse_from(["sbotd"]).expect("parse defaults");
        assert!(args.backup_to.is_none());
        assert!(args.restore_from.is_none());
        assert!(!args.force);
        assert!(!args.mock);
    }
}
