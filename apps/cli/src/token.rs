//! Local token discovery.
//!
//! Resolution order is: `--token` (or `SBOT_TOKEN`, handled by clap), then
//! `$SBOT_DATA_DIR/local.token`, `~/.sbot/local.token`, and
//! `$XDG_DATA_HOME/sbot/local.token` (falling back to
//! `~/.local/share/sbot/local.token`). The first readable token file wins.
//! Tokens are trimmed and empty values are ignored. The token is never printed
//! by the CLI.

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
        env::var_os("XDG_DATA_HOME").map(PathBuf::from),
    )
}

/// Testable token resolution with explicit directories.
pub fn resolve_from(
    explicit: Option<String>,
    data_dir: Option<PathBuf>,
    home: Option<PathBuf>,
    xdg_data_home: Option<PathBuf>,
) -> Option<String> {
    if let Some(token) = explicit.and_then(clean) {
        return Some(token);
    }

    let candidates = candidate_paths(
        data_dir.as_deref(),
        home.as_deref(),
        xdg_data_home.as_deref(),
    );
    for path in &candidates {
        // The first readable file wins, even when it holds an empty token:
        // falling through could silently use a stale token from a lower
        // priority location. Unreadable entries are skipped.
        if let Ok(raw) = fs::read_to_string(path) {
            return clean(raw);
        }
    }
    None
}

/// Token file candidates in priority order.
///
/// Pure so tests can exercise precedence without mutating process environment.
fn candidate_paths(
    data_dir: Option<&Path>,
    home: Option<&Path>,
    xdg_data_home: Option<&Path>,
) -> Vec<PathBuf> {
    let data_dir = data_dir.filter(|dir| !dir.as_os_str().is_empty());
    let home = home.filter(|dir| !dir.as_os_str().is_empty());
    let xdg_data_home = xdg_data_home.filter(|dir| !dir.as_os_str().is_empty());

    let mut candidates = Vec::with_capacity(3);

    if let Some(dir) = data_dir {
        candidates.push(dir.join("local.token"));
    }
    if let Some(home) = home {
        candidates.push(home.join(".sbot").join("local.token"));
    }

    let data_root = xdg_data_home
        .map(Path::to_path_buf)
        .or_else(|| home.map(|home| home.join(".local").join("share")));
    if let Some(root) = data_root {
        candidates.push(root.join("sbot").join("local.token"));
    }

    candidates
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
            None,
        );
        assert_eq!(token.as_deref(), Some("explicit"));
    }

    #[test]
    fn candidate_paths_are_ordered_by_priority() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let home = dir.path().join("home");
        let xdg_data_home = dir.path().join("xdg");

        let candidates = candidate_paths(Some(&data_dir), Some(&home), Some(&xdg_data_home));

        assert_eq!(
            candidates,
            vec![
                data_dir.join("local.token"),
                home.join(".sbot").join("local.token"),
                xdg_data_home.join("sbot").join("local.token"),
            ]
        );
    }

    #[test]
    fn empty_directory_values_produce_no_candidates() {
        assert!(candidate_paths(Some(Path::new("")), None, None).is_empty());
        assert!(candidate_paths(None, Some(Path::new("")), None).is_empty());
        assert!(candidate_paths(None, None, Some(Path::new(""))).is_empty());
    }

    #[test]
    fn explicit_data_dir_wins_over_fallbacks() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let home = dir.path().join("home");
        let xdg_data_home = dir.path().join("xdg");
        write_token(&data_dir.join("local.token"), "data-token");
        write_token(&home.join(".sbot/local.token"), "home-token");
        write_token(&xdg_data_home.join("sbot/local.token"), "xdg-token");

        let token = resolve_from(None, Some(data_dir), Some(home), Some(xdg_data_home));
        assert_eq!(token.as_deref(), Some("data-token"));
    }

    #[test]
    fn reads_and_trims_data_dir_token_file() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        write_token(&data_dir.join("local.token"), "\n  tok_123 \n");

        let token = resolve_from(None, Some(data_dir), Some(dir.path().to_path_buf()), None);
        assert_eq!(token.as_deref(), Some("tok_123"));
    }

    #[test]
    fn falls_back_to_home_dot_sbot_token_file() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let xdg_data_home = dir.path().join("xdg");
        write_token(&home.join(".sbot/local.token"), "home-token");

        let token = resolve_from(None, None, Some(home), Some(xdg_data_home));
        assert_eq!(token.as_deref(), Some("home-token"));
    }

    #[test]
    fn falls_back_to_xdg_data_home_token_file() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let xdg_data_home = dir.path().join("xdg");
        write_token(&xdg_data_home.join("sbot/local.token"), "xdg-token");

        let token = resolve_from(None, None, Some(home), Some(xdg_data_home));
        assert_eq!(token.as_deref(), Some("xdg-token"));
    }

    #[test]
    fn falls_back_to_default_xdg_data_home() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        write_token(&home.join(".local/share/sbot/local.token"), "default-token");

        let token = resolve_from(None, None, Some(home.clone()), None);
        assert_eq!(token.as_deref(), Some("default-token"));

        // An empty XDG_DATA_HOME is treated as unset.
        let token = resolve_from(None, None, Some(home), Some(PathBuf::new()));
        assert_eq!(token.as_deref(), Some("default-token"));
    }

    #[test]
    fn no_token_file_returns_none() {
        let dir = tempfile::tempdir().unwrap();

        let token = resolve_from(
            None,
            Some(dir.path().join("data")),
            Some(dir.path().join("home")),
            Some(dir.path().join("xdg")),
        );
        assert_eq!(token, None);
    }

    #[test]
    fn empty_values_are_ignored() {
        let dir = tempfile::tempdir().unwrap();
        write_token(&dir.path().join("local.token"), "   \n");

        assert_eq!(
            resolve_from(
                Some("  ".to_owned()),
                Some(dir.path().to_path_buf()),
                None,
                None
            ),
            None
        );
        assert_eq!(
            resolve_from(None, Some(dir.path().to_path_buf()), None, None),
            None
        );
        assert_eq!(resolve_from(None, None, None, None), None);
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
