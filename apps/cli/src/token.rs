//! Local token discovery.
//!
//! Resolution order is: `--token` (or `SBOT_TOKEN`, handled by clap), then
//! `$SBOT_DATA_DIR/local.token`, then `~/.sbot/local.token`. Tokens are trimmed
//! and empty values are ignored. The token is never printed by the CLI.

use std::env;
use std::fs;
use std::net::IpAddr;
use std::path::{Path, PathBuf};

/// Resolve a token from an explicit value, the environment, or a token file.
pub fn resolve(explicit: Option<String>) -> Option<String> {
    resolve_from(
        explicit,
        env::var_os("SBOT_DATA_DIR").map(PathBuf::from),
        env::var_os("HOME")
            .or_else(|| env::var_os("USERPROFILE"))
            .map(PathBuf::from),
    )
}

/// Testable token resolution with explicit directories.
pub fn resolve_from(
    explicit: Option<String>,
    data_dir: Option<PathBuf>,
    home: Option<PathBuf>,
) -> Option<String> {
    if let Some(token) = explicit.and_then(clean) {
        return Some(token);
    }

    let path = data_dir
        .map(|dir| dir.join("local.token"))
        .or_else(|| home.map(|home| home.join(".sbot").join("local.token")))?;
    read_token_file(&path)
}

fn read_token_file(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok().and_then(clean)
}

fn clean(raw: String) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

/// Whether a base URL points at a loopback host.
///
/// A loopback server may accept requests without a token, so the CLI must not
/// fail early when no token file exists.
pub fn is_loopback_url(raw: &str) -> bool {
    url::Url::parse(raw)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned))
        .is_some_and(|host| is_loopback_host(&host))
}

fn is_loopback_host(host: &str) -> bool {
    let host = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_ascii_lowercase();
    host == "localhost"
        || host.ends_with(".localhost")
        || host
            .parse::<IpAddr>()
            .is_ok_and(|address| address.is_loopback())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn write_token(path: &Path, contents: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, contents).unwrap();
    }

    #[test]
    fn explicit_token_wins_and_is_trimmed() {
        let dir = tempfile::tempdir().unwrap();
        write_token(&dir.path().join("local.token"), "from-file");

        let token = resolve_from(
            Some("  explicit  ".to_owned()),
            Some(dir.path().to_path_buf()),
            None,
        );
        assert_eq!(token.as_deref(), Some("explicit"));
    }

    #[test]
    fn reads_and_trims_data_dir_token_file() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        write_token(&data_dir.join("local.token"), "\n  tok_123 \n");

        let token = resolve_from(None, Some(data_dir), Some(dir.path().to_path_buf()));
        assert_eq!(token.as_deref(), Some("tok_123"));
    }

    #[test]
    fn falls_back_to_home_dot_sbot_token_file() {
        let dir = tempfile::tempdir().unwrap();
        write_token(&dir.path().join(".sbot/local.token"), "home-token");

        let token = resolve_from(None, None, Some(dir.path().to_path_buf()));
        assert_eq!(token.as_deref(), Some("home-token"));
    }

    #[test]
    fn empty_values_are_ignored() {
        let dir = tempfile::tempdir().unwrap();
        write_token(&dir.path().join("local.token"), "   \n");

        assert_eq!(
            resolve_from(Some("  ".to_owned()), Some(dir.path().to_path_buf()), None),
            None
        );
        assert_eq!(
            resolve_from(None, Some(dir.path().to_path_buf()), None),
            None
        );
        assert_eq!(resolve_from(None, None, None), None);
    }

    #[test]
    fn detects_loopback_hosts() {
        assert!(is_loopback_url("http://127.0.0.1:8787"));
        assert!(is_loopback_url("http://127.9.8.7:8787"));
        assert!(is_loopback_url("http://localhost:8787"));
        assert!(is_loopback_url("http://[::1]:8787"));
        assert!(!is_loopback_url("http://192.168.1.5:8787"));
        assert!(!is_loopback_url("https://sbot.example.com"));
    }
}
