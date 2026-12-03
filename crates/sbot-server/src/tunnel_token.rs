//! Named Tunnel token storage: environment, OS keychain and a 0600 file.
//!
//! Resolution order is fixed: a non-empty environment variable wins, then the
//! OS keychain (when enabled), then the token file. The token is never logged,
//! never serialized into status values and never passed through the daemon
//! command line.
//!
//! The keychain is accessed through the platform command-line tools rather
//! than a native library dependency: the `secret-service` backend of the
//! `keyring` crate requires `libdbus-1` development headers, which are not
//! universally present. When no keychain tool is available, [`TunnelTokenStore`]
//! falls back to the file and reports the backend it actually used.

use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
#[cfg(any(target_os = "macos", target_os = "linux"))]
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};

use crate::tunnel::{NamedTunnelConfig, RedactedToken, TunnelError};

/// Maximum accepted token size. Cloudflare tunnel tokens are far smaller; the
/// limit rejects accidental blobs and pathological files.
pub const TOKEN_FILE_MAX_BYTES: usize = 8 * 1024;

/// Keychain service name shared by every SBOT install.
#[cfg(any(target_os = "macos", target_os = "linux"))]
const KEYCHAIN_SERVICE: &str = "sbot-cloudflared";

/// Keychain account name (macOS generic passwords).
#[cfg(target_os = "macos")]
const KEYCHAIN_USER: &str = "sbotd";

/// Where a resolved token came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TokenSource {
    Environment,
    Keychain,
    File,
}

impl fmt::Display for TokenSource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Environment => formatter.write_str("environment"),
            Self::Keychain => formatter.write_str("keychain"),
            Self::File => formatter.write_str("file"),
        }
    }
}

/// A token together with the source it was read from.
///
/// The token stays redacted in `Debug` output.
#[derive(Clone)]
pub struct ResolvedToken {
    pub token: RedactedToken,
    pub source: TokenSource,
}

impl fmt::Debug for ResolvedToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ResolvedToken")
            .field("token", &self.token)
            .field("source", &self.source)
            .finish()
    }
}

/// Displayable token-store status; never contains the token value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TokenStatus {
    /// Source that currently resolves to a token, if any.
    pub source: Option<TokenSource>,
    /// Configured token file path, if any.
    pub file: Option<String>,
}

/// Stores and resolves a Named Tunnel token.
#[derive(Debug, Clone)]
pub struct TunnelTokenStore {
    env_var: String,
    file: Option<PathBuf>,
    use_keychain: bool,
}

impl TunnelTokenStore {
    pub fn new(env_var: impl Into<String>, file: Option<PathBuf>, use_keychain: bool) -> Self {
        Self {
            env_var: env_var.into(),
            file,
            use_keychain,
        }
    }

    /// Build a store from a Named Tunnel configuration.
    pub fn from_named_config(config: &NamedTunnelConfig) -> Self {
        Self::new(
            config.token_env.clone(),
            config.token_file.clone(),
            config.use_keychain,
        )
    }

    /// Resolve the token: environment, then keychain, then file.
    ///
    /// A missing or unavailable keychain is not an error; resolution continues
    /// with the file. Empty or oversized file/keychain values are configuration
    /// errors.
    pub fn resolve(&self) -> Result<Option<ResolvedToken>, TunnelError> {
        if let Ok(value) = std::env::var(&self.env_var) {
            let value = value.trim();
            if !value.is_empty() {
                check_token_size(value, "token environment variable")?;
                return Ok(Some(ResolvedToken {
                    token: RedactedToken::new(value.to_owned()),
                    source: TokenSource::Environment,
                }));
            }
        }

        if self.use_keychain {
            // Not found, no backend or a backend failure falls through to the
            // file. Never log the backend output, which may be a token.
            if let Ok(Some(value)) = keychain_get() {
                let value = value.trim();
                if !value.is_empty() {
                    check_token_size(value, "keychain token")?;
                    return Ok(Some(ResolvedToken {
                        token: RedactedToken::new(value.to_owned()),
                        source: TokenSource::Keychain,
                    }));
                }
            }
        }

        let Some(path) = &self.file else {
            return Ok(None);
        };
        let metadata = match fs::metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(TunnelError::Io(error)),
        };
        if metadata.len() > TOKEN_FILE_MAX_BYTES as u64 {
            return Err(TunnelError::Config(format!(
                "token file {} is larger than {TOKEN_FILE_MAX_BYTES} bytes",
                path.display()
            )));
        }
        let bytes = fs::read(path).map_err(TunnelError::Io)?;
        if bytes.len() > TOKEN_FILE_MAX_BYTES {
            return Err(TunnelError::Config(format!(
                "token file {} is larger than {TOKEN_FILE_MAX_BYTES} bytes",
                path.display()
            )));
        }
        let raw = String::from_utf8(bytes).map_err(|_| {
            TunnelError::Config(format!("token file {} is not valid UTF-8", path.display()))
        })?;
        let token = raw.trim();
        if token.is_empty() {
            return Err(TunnelError::Config(format!(
                "token file {} is empty",
                path.display()
            )));
        }
        check_token_size(token, "token file")?;
        Ok(Some(ResolvedToken {
            token: RedactedToken::new(token.to_owned()),
            source: TokenSource::File,
        }))
    }

    /// Save a token, preferring the keychain when enabled.
    ///
    /// Returns the backend that actually stored the token. When the keychain is
    /// unavailable the file is written atomically with mode 0600 on Unix.
    pub fn save(&self, token: &str) -> Result<TokenSource, TunnelError> {
        let token = token.trim();
        if token.is_empty() {
            return Err(TunnelError::Config(
                "tunnel token must not be empty".to_owned(),
            ));
        }
        check_token_size(token, "tunnel token")?;

        if self.use_keychain && keychain_set(token).is_ok() {
            return Ok(TokenSource::Keychain);
        }

        let Some(path) = &self.file else {
            return Err(TunnelError::Config(
                "cannot save tunnel token: no token file is configured and the OS keychain is unavailable"
                    .to_owned(),
            ));
        };
        write_token_file(path, token)?;
        Ok(TokenSource::File)
    }

    /// Delete stored keychain and file tokens.
    ///
    /// Returns whether anything was removed. A missing keychain tool or entry is
    /// not an error.
    pub fn delete(&self) -> Result<bool, TunnelError> {
        let mut removed = false;
        if self.use_keychain && matches!(keychain_delete(), Ok(true)) {
            removed = true;
        }
        if let Some(path) = &self.file {
            match fs::remove_file(path) {
                Ok(()) => removed = true,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(TunnelError::Io(error)),
            }
        }
        Ok(removed)
    }

    /// Best-effort status without resolving or exposing the token value.
    pub fn status(&self) -> TokenStatus {
        let source = match self.resolve() {
            Ok(Some(resolved)) => Some(resolved.source),
            Ok(None) | Err(_) => None,
        };
        TokenStatus {
            source,
            file: self.file.as_ref().map(|path| path.display().to_string()),
        }
    }

    /// Configured token file path.
    pub fn file(&self) -> Option<&Path> {
        self.file.as_deref()
    }
}

fn check_token_size(token: &str, origin: &str) -> Result<(), TunnelError> {
    if token.len() > TOKEN_FILE_MAX_BYTES {
        return Err(TunnelError::Config(format!(
            "{origin} is larger than {TOKEN_FILE_MAX_BYTES} bytes"
        )));
    }
    if token.contains('\0') {
        return Err(TunnelError::Config(format!(
            "{origin} must not contain NUL bytes"
        )));
    }
    Ok(())
}

/// Atomically write `token` to `path` with owner-only permissions on Unix.
fn write_token_file(path: &Path, token: &str) -> Result<(), TunnelError> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(TunnelError::Io)?;
    let file_name = path.file_name().ok_or_else(|| {
        TunnelError::Config(format!(
            "token file path {} has no file name",
            path.display()
        ))
    })?;
    let temp = parent.join(format!(
        ".{}.{}.tmp",
        file_name.to_string_lossy(),
        ulid::Ulid::new()
    ));

    let result = (|| -> io::Result<()> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temp)?;
        file.write_all(token.as_bytes())?;
        file.sync_all()?;
        drop(file);

        #[cfg(windows)]
        {
            if fs::rename(&temp, path).is_err() {
                if path.exists() {
                    fs::remove_file(path)?;
                }
                fs::rename(&temp, path)?;
            }
        }
        #[cfg(not(windows))]
        fs::rename(&temp, path)?;
        Ok(())
    })();

    if let Err(error) = result {
        let _ = fs::remove_file(&temp);
        return Err(TunnelError::Io(error));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // The temp file was created 0600; repeat the mode on the final path so
        // a platform ignoring OpenOptions mode still ends up owner-only.
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeychainError {
    /// The backend command is missing or failed unexpectedly.
    Unavailable,
    /// The backend returned data that cannot be a token.
    #[cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code))]
    InvalidData,
}

/// Read the keychain token. `Ok(None)` means "not found or no backend".
fn keychain_get() -> Result<Option<String>, KeychainError> {
    #[cfg(target_os = "macos")]
    {
        security_get()
    }
    #[cfg(target_os = "linux")]
    {
        secret_tool_get()
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        Ok(None)
    }
}

fn keychain_set(token: &str) -> Result<(), KeychainError> {
    #[cfg(target_os = "macos")]
    {
        security_set(token)
    }
    #[cfg(target_os = "linux")]
    {
        secret_tool_set(token)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = token;
        Err(KeychainError::Unavailable)
    }
}

fn keychain_delete() -> Result<bool, KeychainError> {
    #[cfg(target_os = "macos")]
    {
        security_delete()
    }
    #[cfg(target_os = "linux")]
    {
        secret_tool_delete()
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        Ok(false)
    }
}

#[cfg(target_os = "macos")]
fn security_get() -> Result<Option<String>, KeychainError> {
    let output = Command::new("security")
        .args([
            "find-generic-password",
            "-s",
            KEYCHAIN_SERVICE,
            "-a",
            KEYCHAIN_USER,
            "-w",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|_| KeychainError::Unavailable)?;
    if !output.status.success() {
        // A missing item is the common failure; treat it as not found.
        return Ok(None);
    }
    let value = String::from_utf8(output.stdout).map_err(|_| KeychainError::InvalidData)?;
    let value = value.trim();
    if value.is_empty() {
        Ok(None)
    } else {
        Ok(Some(value.to_owned()))
    }
}

#[cfg(target_os = "macos")]
fn security_set(token: &str) -> Result<(), KeychainError> {
    let status = Command::new("security")
        .args([
            "add-generic-password",
            "-U",
            "-s",
            KEYCHAIN_SERVICE,
            "-a",
            KEYCHAIN_USER,
            "-w",
        ])
        .arg(token)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|_| KeychainError::Unavailable)?;
    if status.success() {
        Ok(())
    } else {
        Err(KeychainError::Unavailable)
    }
}

#[cfg(target_os = "macos")]
fn security_delete() -> Result<bool, KeychainError> {
    let status = Command::new("security")
        .args([
            "delete-generic-password",
            "-s",
            KEYCHAIN_SERVICE,
            "-a",
            KEYCHAIN_USER,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|_| KeychainError::Unavailable)?;
    Ok(status.success())
}

#[cfg(target_os = "linux")]
fn secret_tool_get() -> Result<Option<String>, KeychainError> {
    let output = Command::new("secret-tool")
        .args(["lookup", "service", KEYCHAIN_SERVICE])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|_| KeychainError::Unavailable)?;
    if !output.status.success() {
        return Ok(None);
    }
    let value = String::from_utf8(output.stdout).map_err(|_| KeychainError::InvalidData)?;
    let value = value.trim();
    if value.is_empty() {
        Ok(None)
    } else {
        Ok(Some(value.to_owned()))
    }
}

#[cfg(target_os = "linux")]
fn secret_tool_set(token: &str) -> Result<(), KeychainError> {
    let mut child = Command::new("secret-tool")
        .args([
            "store",
            "--label=SBOT-cloudflared",
            "service",
            KEYCHAIN_SERVICE,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| KeychainError::Unavailable)?;
    {
        let mut stdin = child.stdin.take().ok_or(KeychainError::Unavailable)?;
        stdin
            .write_all(token.as_bytes())
            .map_err(|_| KeychainError::Unavailable)?;
    }
    let status = child.wait().map_err(|_| KeychainError::Unavailable)?;
    if status.success() {
        Ok(())
    } else {
        Err(KeychainError::Unavailable)
    }
}

#[cfg(target_os = "linux")]
fn secret_tool_delete() -> Result<bool, KeychainError> {
    let status = Command::new("secret-tool")
        .args(["clear", "service", KEYCHAIN_SERVICE])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|_| KeychainError::Unavailable)?;
    Ok(status.success())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    /// Unique environment variable removed when the guard is dropped.
    struct EnvGuard {
        name: String,
    }

    impl EnvGuard {
        fn set(value: &str) -> Self {
            let name = unique_name();
            // Edition 2024 marks process-environment mutation unsafe.
            unsafe { std::env::set_var(&name, value) };
            Self { name }
        }

        fn unset() -> Self {
            let name = unique_name();
            unsafe { std::env::remove_var(&name) };
            Self { name }
        }

        fn name(&self) -> &str {
            &self.name
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            unsafe { std::env::remove_var(&self.name) };
        }
    }

    fn unique_name() -> String {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        format!(
            "SBOT_TEST_TOKEN_STORE_{}_{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        )
    }

    #[test]
    fn env_token_takes_precedence_over_file() {
        let directory = tempfile::tempdir().expect("tempdir");
        let file = directory.path().join("cloudflared-token");
        std::fs::write(&file, "file-token").expect("write file");
        let env = EnvGuard::set("env-token");

        let store = TunnelTokenStore::new(env.name(), Some(file), false);
        let resolved = store.resolve().expect("resolve").expect("token");
        assert_eq!(resolved.source, TokenSource::Environment);
        assert_eq!(resolved.token.expose(), "env-token");
    }

    #[test]
    fn file_roundtrip_sets_owner_only_mode_and_deletes() {
        let directory = tempfile::tempdir().expect("tempdir");
        let file = directory.path().join("data/cloudflared-token");
        let env = EnvGuard::unset();
        let store = TunnelTokenStore::new(env.name(), Some(file.clone()), false);

        assert!(store.resolve().expect("resolve empty").is_none());
        let source = store.save("  file-token  ").expect("save");
        assert_eq!(source, TokenSource::File);
        assert_eq!(
            std::fs::read_to_string(&file).expect("read file"),
            "file-token"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&file)
                .expect("metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }

        let resolved = store.resolve().expect("resolve").expect("token");
        assert_eq!(resolved.source, TokenSource::File);
        assert_eq!(resolved.token.expose(), "file-token");

        assert!(store.delete().expect("delete"));
        assert!(!file.exists());
        assert!(!store.delete().expect("delete again"));
    }

    #[test]
    fn missing_file_is_not_an_error() {
        let directory = tempfile::tempdir().expect("tempdir");
        let env = EnvGuard::unset();
        let store = TunnelTokenStore::new(
            env.name(),
            Some(directory.path().join("missing-token")),
            false,
        );
        assert!(store.resolve().expect("resolve").is_none());
    }

    #[test]
    fn empty_and_oversized_values_are_rejected() {
        let directory = tempfile::tempdir().expect("tempdir");
        let file = directory.path().join("cloudflared-token");
        let env = EnvGuard::unset();
        let store = TunnelTokenStore::new(env.name(), Some(file.clone()), false);

        assert!(matches!(store.save("   \n"), Err(TunnelError::Config(_))));
        assert!(!file.exists(), "rejected tokens must not be written");

        let oversized = "x".repeat(TOKEN_FILE_MAX_BYTES + 1);
        assert!(matches!(
            store.save(&oversized),
            Err(TunnelError::Config(_))
        ));
        assert!(!file.exists());

        std::fs::write(&file, "").expect("write empty file");
        assert!(matches!(store.resolve(), Err(TunnelError::Config(_))));

        std::fs::write(&file, oversized).expect("write oversized file");
        assert!(matches!(store.resolve(), Err(TunnelError::Config(_))));
    }

    #[test]
    fn resolved_token_debug_never_contains_the_token() {
        let secret = "sbot-token-store-secret-2f7a";
        let resolved = ResolvedToken {
            token: RedactedToken::new(secret.to_owned()),
            source: TokenSource::Keychain,
        };
        let rendered = format!("{resolved:?}");
        assert!(!rendered.contains(secret));
        assert!(rendered.contains("redacted"));
        assert!(rendered.contains("Keychain"));

        let directory = tempfile::tempdir().expect("tempdir");
        let store = TunnelTokenStore::new("SOME_ENV", Some(directory.path().join("t")), true);
        assert!(!format!("{store:?}").contains(secret));
    }

    #[test]
    fn status_reports_source_and_path_without_token() {
        let directory = tempfile::tempdir().expect("tempdir");
        let file = directory.path().join("cloudflared-token");
        let env = EnvGuard::unset();
        std::fs::write(&file, "status-secret-token").expect("write file");
        let store = TunnelTokenStore::new(env.name(), Some(file.clone()), false);

        let status = store.status();
        assert_eq!(status.source, Some(TokenSource::File));
        assert_eq!(
            status.file.as_deref(),
            Some(file.to_string_lossy().as_ref())
        );
        let json = serde_json::to_string(&status).expect("status JSON");
        assert!(!json.contains("status-secret-token"));
    }
}
