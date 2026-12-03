//! Credential broker: opaque `cred://provider/name` handles resolved from the
//! environment, a permissions-checked TOML file, or an in-memory test map.
//!
//! Secrets never appear in `Debug`/`Display`, are never serialized, and can
//! only be read through [`SecretString::expose`]. Tool output is scrubbed with
//! [`redact_secrets`] before it is persisted or shown to the model.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::Value;
use thiserror::Error;

/// Scheme prefix for credential handles.
pub const CREDENTIAL_SCHEME: &str = "cred://";
/// Replacement written whenever a credential value is scrubbed.
pub const REDACTED_CREDENTIAL: &str = "[REDACTED:cred]";
/// Maximum size of text returned by [`redact_secrets`].
pub const MAX_REDACTED_BYTES: usize = 1024 * 1024;

const TRUNCATED_MARKER: &str = "\n[truncated:redaction bound]";

/// A secret value with redacted formatting and no serialization support.
///
/// Values are only available through the explicit [`Self::expose`] method so a
/// secret cannot leak accidentally through `{:?}`, `{}` or JSON output.
#[derive(Clone, PartialEq, Eq)]
pub struct SecretString(String);

/// Alias for callers that prefer the shorter name.
pub type Secret = SecretString;

impl SecretString {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// Explicit, greppable access to the secret material.
    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SecretString([REDACTED])")
    }
}

impl fmt::Display for SecretString {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("[REDACTED]")
    }
}

impl From<String> for SecretString {
    fn from(value: String) -> Self {
        Self::new(value)
    }
}

impl From<&str> for SecretString {
    fn from(value: &str) -> Self {
        Self::new(value)
    }
}

/// Errors produced while parsing or resolving credentials.
///
/// Messages only ever echo the (non-secret) handle or the file path; they never
/// contain secret values or credentials-file contents.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum CredentialError {
    #[error("malformed credential handle: {0}")]
    Malformed(String),
    #[error("credential not found: {0}")]
    NotFound(String),
    #[error("credentials file is readable by group or others: {0}")]
    Permission(String),
    #[error("failed to read credentials file: {0}")]
    Io(String),
    #[error("failed to parse credentials file: {0}")]
    Parse(String),
}

/// A parsed `cred://provider/name` handle.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CredentialHandle {
    pub provider: String,
    pub name: String,
}

impl CredentialHandle {
    pub fn parse(raw: &str) -> Result<Self, CredentialError> {
        let rest = raw
            .strip_prefix(CREDENTIAL_SCHEME)
            .ok_or_else(|| CredentialError::Malformed(raw.to_owned()))?;
        let mut parts = rest.split('/');
        let provider = parts.next().unwrap_or_default();
        let name = parts.next().unwrap_or_default();
        if provider.is_empty()
            || name.is_empty()
            || parts.next().is_some()
            || !valid_segment(provider)
            || !valid_segment(name)
        {
            return Err(CredentialError::Malformed(raw.to_owned()));
        }
        Ok(Self {
            provider: provider.to_owned(),
            name: name.to_owned(),
        })
    }

    /// Environment variable name: `SBOT_CRED_<PROVIDER>_<NAME>`, uppercased,
    /// with every non-alphanumeric character replaced by `_`.
    pub fn env_key(&self) -> String {
        format!("SBOT_CRED_{}_{}", self.provider, self.name)
            .chars()
            .map(|character| {
                if character.is_ascii_alphanumeric() {
                    character.to_ascii_uppercase()
                } else {
                    '_'
                }
            })
            .collect()
    }

    pub fn handle(&self) -> String {
        format!("{CREDENTIAL_SCHEME}{}/{}", self.provider, self.name)
    }
}

impl std::str::FromStr for CredentialHandle {
    type Err = CredentialError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        Self::parse(raw)
    }
}

fn valid_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | '-')
        })
}

/// Handle resolution order: environment, credentials file, custom test map.
pub struct CredentialBroker {
    env_enabled: bool,
    files: Vec<PathBuf>,
    custom: HashMap<String, String>,
    resolve_count: AtomicUsize,
}

impl Default for CredentialBroker {
    fn default() -> Self {
        Self::from_env()
    }
}

impl fmt::Debug for CredentialBroker {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CredentialBroker")
            .field("files", &self.files)
            .field("custom_entries", &self.custom.len())
            .finish_non_exhaustive()
    }
}

impl CredentialBroker {
    /// Broker with environment/file auto-detection.
    pub fn new() -> Self {
        Self::from_env()
    }

    /// Broker with environment/file auto-detection. Never fails: a missing or
    /// unreadable file only surfaces when a handle is resolved.
    pub fn from_env() -> Self {
        Self {
            env_enabled: true,
            files: env_candidate_files(),
            custom: HashMap::new(),
            resolve_count: AtomicUsize::new(0),
        }
    }

    /// Broker backed by an explicit credentials file (environment variables
    /// still take precedence). Used by tests and `Engine` overrides.
    pub fn from_file(path: impl Into<PathBuf>) -> Self {
        Self {
            env_enabled: true,
            files: vec![path.into()],
            custom: HashMap::new(),
            resolve_count: AtomicUsize::new(0),
        }
    }

    /// Broker backed only by an in-memory map of `cred://provider/name` to
    /// secret. Intended for tests; production callers should use
    /// [`Self::from_env`].
    pub fn from_map<I, K, V>(entries: I) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        Self {
            env_enabled: false,
            files: Vec::new(),
            custom: entries
                .into_iter()
                .map(|(handle, secret)| (handle.into(), secret.into()))
                .collect(),
            resolve_count: AtomicUsize::new(0),
        }
    }

    /// Disable environment lookup, keeping file/custom sources. Useful for
    /// hermetic tests.
    pub fn without_env(mut self) -> Self {
        self.env_enabled = false;
        self
    }

    /// Replace the credentials-file candidates while keeping environment
    /// resolution enabled.
    pub fn with_file(mut self, path: impl Into<PathBuf>) -> Self {
        self.files = vec![path.into()];
        self
    }

    /// Add or replace the custom in-memory source.
    pub fn with_custom<I, K, V>(mut self, entries: I) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        self.custom = entries
            .into_iter()
            .map(|(handle, secret)| (handle.into(), secret.into()))
            .collect();
        self
    }

    /// Resolve a handle to its secret.
    pub fn resolve(&self, handle: &str) -> Result<SecretString, CredentialError> {
        self.resolve_count.fetch_add(1, Ordering::Relaxed);
        match self.lookup(handle)? {
            Some(secret) => Ok(SecretString::new(secret)),
            None => Err(CredentialError::NotFound(handle.to_owned())),
        }
    }

    /// Validate a handle and check that it has a value without returning it.
    /// This is used to fail fast before policy/approval; the value itself is
    /// only fetched by [`Self::resolve`].
    pub fn check(&self, handle: &str) -> Result<(), CredentialError> {
        match self.lookup(handle)? {
            Some(_) => Ok(()),
            None => Err(CredentialError::NotFound(handle.to_owned())),
        }
    }

    /// Whether a well-formed handle currently resolves.
    pub fn has(&self, handle: &str) -> bool {
        self.check(handle).is_ok()
    }

    /// Number of [`Self::resolve`] calls, including failures. Intended for
    /// tests that assert secrets are not fetched before approval.
    pub fn resolve_count(&self) -> usize {
        self.resolve_count.load(Ordering::Relaxed)
    }

    fn lookup(&self, handle: &str) -> Result<Option<String>, CredentialError> {
        let parsed = CredentialHandle::parse(handle)?;

        if self.env_enabled {
            let env_key = parsed.env_key();
            if let Ok(value) = std::env::var(&env_key)
                && !value.is_empty()
            {
                return Ok(Some(value));
            }
        }

        for path in &self.files {
            if let Some(value) = read_file_value(path, &parsed)? {
                return Ok(Some(value));
            }
        }

        let short_key = format!("{}/{}", parsed.provider, parsed.name);
        if let Some(value) = self
            .custom
            .get(handle)
            .or_else(|| self.custom.get(&short_key))
            && !value.is_empty()
        {
            return Ok(Some(value.clone()));
        }

        Ok(None)
    }
}

fn env_candidate_files() -> Vec<PathBuf> {
    let mut files = Vec::new();
    if let Some(path) = std::env::var_os("SBOT_CREDENTIALS_FILE") {
        let path = PathBuf::from(path);
        if !path.as_os_str().is_empty() {
            files.push(path);
        }
    }
    if let Some(directory) = std::env::var_os("SBOT_DATA_DIR") {
        let directory = PathBuf::from(directory);
        if !directory.as_os_str().is_empty() {
            let path = directory.join("credentials.toml");
            if !files.contains(&path) {
                files.push(path);
            }
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        let home = PathBuf::from(home);
        if !home.as_os_str().is_empty() {
            let fallback = home.join(".sbot").join("credentials.toml");
            if !files.contains(&fallback) {
                files.push(fallback);
            }
        }
    }
    files
}

fn read_file_value(
    path: &Path,
    handle: &CredentialHandle,
) -> Result<Option<String>, CredentialError> {
    let metadata = match std::fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(CredentialError::Io(format!("{}: {error}", path.display())));
        }
    };
    check_file_permissions(path, &metadata)?;

    let contents = match std::fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) => {
            return Err(CredentialError::Io(format!("{}: {error}", path.display())));
        }
    };
    let parsed: toml::Table = contents.parse().map_err(|_| {
        // Never include the parser diagnostic: it can quote the offending
        // line, including secret values.
        CredentialError::Parse(format!("{}: invalid TOML", path.display()))
    })?;

    let Some(toml::Value::Table(provider)) = parsed.get(&handle.provider) else {
        return Ok(None);
    };
    match provider.get(&handle.name) {
        Some(toml::Value::String(value)) if !value.is_empty() => Ok(Some(value.clone())),
        Some(toml::Value::String(_)) => Ok(None),
        Some(_) => Err(CredentialError::Parse(format!(
            "{}: credential values must be strings",
            path.display()
        ))),
        None => Ok(None),
    }
}

#[cfg(unix)]
fn check_file_permissions(
    path: &Path,
    metadata: &std::fs::Metadata,
) -> Result<(), CredentialError> {
    use std::os::unix::fs::PermissionsExt;

    if metadata.permissions().mode() & 0o077 != 0 {
        return Err(CredentialError::Permission(path.display().to_string()));
    }
    Ok(())
}

#[cfg(not(unix))]
fn check_file_permissions(
    _path: &Path,
    _metadata: &std::fs::Metadata,
) -> Result<(), CredentialError> {
    Ok(())
}

/// Recursively collect string values that start with `cred://`, deduplicated
/// and sorted so approval/audit output is deterministic.
pub fn collect_handles(value: &Value) -> Vec<String> {
    fn walk(value: &Value, seen: &mut HashSet<String>) {
        match value {
            Value::String(text) if text.starts_with(CREDENTIAL_SCHEME) => {
                seen.insert(text.clone());
            }
            Value::Array(items) => {
                for item in items {
                    walk(item, seen);
                }
            }
            Value::Object(map) => {
                for item in map.values() {
                    walk(item, seen);
                }
            }
            _ => {}
        }
    }

    let mut seen = HashSet::new();
    walk(value, &mut seen);
    let mut handles: Vec<String> = seen.into_iter().collect();
    handles.sort();
    handles
}

/// Copy `value`, replacing every exact handle string with its secret.
pub fn substitute_handles(value: &Value, resolved: &[(String, SecretString)]) -> Value {
    let secrets: HashMap<&str, &str> = resolved
        .iter()
        .map(|(handle, secret)| (handle.as_str(), secret.expose()))
        .collect();

    fn walk(value: &Value, secrets: &HashMap<&str, &str>) -> Value {
        match value {
            Value::String(text) => match secrets.get(text.as_str()) {
                Some(secret) => Value::String((*secret).to_owned()),
                None => Value::String(text.clone()),
            },
            Value::Array(items) => {
                Value::Array(items.iter().map(|item| walk(item, secrets)).collect())
            }
            Value::Object(map) => Value::Object(
                map.iter()
                    .map(|(key, item)| (key.clone(), walk(item, secrets)))
                    .collect(),
            ),
            other => other.clone(),
        }
    }

    walk(value, &secrets)
}

/// Recursively redact credential values from every string in a JSON value.
pub fn redact_value(value: &mut Value, secrets: &[SecretString]) {
    match value {
        Value::String(text) => *text = redact_secrets(text, secrets),
        Value::Array(items) => {
            for item in items {
                redact_value(item, secrets);
            }
        }
        Value::Object(map) => {
            for item in map.values_mut() {
                redact_value(item, secrets);
            }
        }
        _ => {}
    }
}

/// Replace known secret values and common token shapes with
/// [`REDACTED_CREDENTIAL`]. The returned text is bounded to
/// [`MAX_REDACTED_BYTES`].
pub fn redact_secrets(text: &str, secrets: &[SecretString]) -> String {
    if text.is_empty() {
        return String::new();
    }

    let mut redacted = text.to_owned();
    let mut ordered: Vec<&SecretString> =
        secrets.iter().filter(|secret| !secret.is_empty()).collect();
    // Longest first so a shorter secret can never partially rewrite a longer
    // occurrence.
    ordered.sort_by_key(|secret| std::cmp::Reverse(secret.expose().len()));
    for secret in ordered {
        if redacted.contains(secret.expose()) {
            redacted = redacted.replace(secret.expose(), REDACTED_CREDENTIAL);
            redacted = bound_redaction(redacted);
        }
    }

    bound_redaction(redact_token_patterns(&redacted))
}

fn bound_redaction(mut text: String) -> String {
    if text.len() <= MAX_REDACTED_BYTES {
        return text;
    }
    let mut end = MAX_REDACTED_BYTES;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    text.push_str(TRUNCATED_MARKER);
    text
}

/// `key=value` markers; matching is ASCII case-insensitive.
const EQUALS_MARKERS: &[&str] = &["token=", "password=", "secret=", "api_key=", "apikey="];

fn redact_token_patterns(input: &str) -> String {
    if !input.contains("sk-")
        && !input.contains("ghp_")
        && !input.contains("AKIA")
        && !input.contains("-----BEGIN")
        && !contains_equals_marker(input)
    {
        return input.to_owned();
    }

    let mut output = String::with_capacity(input.len());
    let mut index = 0;
    while index < input.len() {
        if let Some((marker_len, end)) = equals_marker_end(input, index) {
            // Preserve the marker and redact only its value, so log and
            // diagnostic text stays readable.
            output.push_str(&input[index..index + marker_len]);
            output.push_str(REDACTED_CREDENTIAL);
            index = end;
            continue;
        }
        if let Some(end) = token_end(input, index) {
            output.push_str(REDACTED_CREDENTIAL);
            index = end;
            continue;
        }
        let character = input[index..]
            .chars()
            .next()
            .expect("index always points at a character boundary");
        output.push(character);
        index += character.len_utf8();
    }
    output
}

fn contains_equals_marker(input: &str) -> bool {
    let bytes = input.as_bytes();
    EQUALS_MARKERS.iter().any(|marker| {
        bytes
            .windows(marker.len())
            .any(|window| window.eq_ignore_ascii_case(marker.as_bytes()))
    })
}

/// End of a `key=value` assignment: `(marker_len, value_end)` when `start`
/// points at a case-insensitive marker with a non-empty value.
fn equals_marker_end(input: &str, start: usize) -> Option<(usize, usize)> {
    let rest = &input[start..];
    for marker in EQUALS_MARKERS {
        let Some(head) = rest.get(..marker.len()) else {
            continue;
        };
        if !head.eq_ignore_ascii_case(marker) {
            continue;
        }
        let value_start = start + marker.len();
        let value = &input[value_start..];
        let value_len = value
            .bytes()
            .take_while(|byte| {
                !byte.is_ascii_whitespace()
                    && !matches!(
                        byte,
                        b'"' | b'\'' | b',' | b';' | b'}' | b']' | b')' | b'&' | b'#'
                    )
            })
            .count();
        if value_len == 0 {
            return None;
        }
        return Some((marker.len(), value_start + value_len));
    }
    None
}

fn token_end(input: &str, start: usize) -> Option<usize> {
    let rest = &input[start..];

    if rest.starts_with("-----BEGIN") {
        return Some(start + pem_block_len(rest));
    }
    // Thresholds are deliberately low: these prefixes are rare in ordinary
    // prose, and a false positive is cheaper than leaking a short token.
    if let Some(tail) = rest.strip_prefix("sk-") {
        let length = token_run_len(tail);
        if length >= 6 {
            return Some(start + 3 + length);
        }
    }
    if let Some(tail) = rest.strip_prefix("ghp_") {
        let length = token_run_len(tail);
        if length >= 6 {
            return Some(start + 4 + length);
        }
    }
    if let Some(tail) = rest.strip_prefix("AKIA") {
        let length = upper_alnum_run_len(tail);
        if length >= 4 {
            return Some(start + 4 + length);
        }
    }
    None
}

fn token_run_len(text: &str) -> usize {
    text.bytes()
        .take_while(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
        .count()
}

fn upper_alnum_run_len(text: &str) -> usize {
    text.bytes()
        .take_while(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
        .count()
}

fn pem_block_len(text: &str) -> usize {
    let Some(end_offset) = text.find("-----END") else {
        return text.len();
    };
    let after_end = end_offset + "-----END".len();
    text[after_end..]
        .find('\n')
        .map_or(text.len(), |line_end| after_end + line_end + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handle_parsing_accepts_well_formed_handles() {
        let handle = CredentialHandle::parse("cred://github/work").expect("valid");
        assert_eq!(handle.provider, "github");
        assert_eq!(handle.name, "work");
        assert_eq!(handle.handle(), "cred://github/work");
        assert_eq!(handle.env_key(), "SBOT_CRED_GITHUB_WORK");

        let dotted = CredentialHandle::parse("cred://my.provider/token-v1_2").expect("valid");
        assert_eq!(dotted.env_key(), "SBOT_CRED_MY_PROVIDER_TOKEN_V1_2");
    }

    #[test]
    fn handle_parsing_rejects_malformed_input() {
        for raw in [
            "cred://",
            "cred://github",
            "cred://github/",
            "cred://github/work/extra",
            "cred://git hub/work",
            "vault://github/work",
            "cred:/github/work",
        ] {
            let error = CredentialHandle::parse(raw).expect_err(raw);
            assert!(matches!(error, CredentialError::Malformed(_)));
            let message = error.to_string();
            assert!(message.contains(raw), "message should echo the handle");
        }
    }

    #[test]
    fn secret_formatting_is_redacted() {
        let secret = SecretString::new("very-secret-value");
        assert!(!format!("{secret:?}").contains("very-secret-value"));
        assert!(!format!("{secret}").contains("very-secret-value"));
        assert!(format!("{secret:?}").contains("REDACTED"));
        assert_eq!(secret.expose(), "very-secret-value");
    }

    #[test]
    fn redact_secrets_replaces_exact_values_and_patterns() {
        let first = SecretString::new("s3cr3t-value");
        let second = SecretString::new("another-secret");
        let text = format!(
            "a={} b={} openai=sk-abcdefghijklmnopqrstuvwxyz \
             github=ghp_abcdefghijklmnopqrstuvwxyz0123456789 \
             aws=AKIAABCDEFGHIJKLMNOP pem=-----BEGIN PRIVATE KEY-----\nMIIE\n-----END PRIVATE KEY-----",
            first.expose(),
            second.expose()
        );
        let redacted = redact_secrets(&text, &[first.clone(), second.clone()]);
        assert!(!redacted.contains(first.expose()));
        assert!(!redacted.contains(second.expose()));
        assert!(!redacted.contains("sk-abcdefghijklmnopqrstuvwxyz"));
        assert!(!redacted.contains("ghp_abcdefghijklmnopqrstuvwxyz0123456789"));
        assert!(!redacted.contains("AKIAABCDEFGHIJKLMNOP"));
        assert!(!redacted.contains("MIIE"));
        assert!(redacted.contains(REDACTED_CREDENTIAL));
    }

    #[test]
    fn redact_secrets_redacts_equals_assignments() {
        let redacted = redact_secrets(
            "next token=plain-token-value; access token=sk-abcdefghijklmnopqrstuvwxyz \
             password=hunter2 secret=topsecret api_key=key-1234",
            &[],
        );
        for leaked in [
            "plain-token-value",
            "sk-abcdefghijklmnopqrstuvwxyz",
            "hunter2",
            "topsecret",
            "key-1234",
        ] {
            assert!(!redacted.contains(leaked), "leaked {leaked}: {redacted}");
        }
        assert!(redacted.contains("token=[REDACTED:cred]"));
        assert!(redacted.contains("password=[REDACTED:cred]"));
    }

    #[test]
    fn redact_secrets_is_bounded() {
        let secret = SecretString::new("bound-secret");
        let text = format!(
            "{}{}",
            secret.expose(),
            "a".repeat(MAX_REDACTED_BYTES + 100)
        );
        let redacted = redact_secrets(&text, &[secret]);
        assert!(redacted.len() <= MAX_REDACTED_BYTES + TRUNCATED_MARKER.len());
        assert!(!redacted.contains("bound-secret"));
    }

    #[test]
    fn custom_map_resolves_and_tracks_resolution() {
        let broker =
            CredentialBroker::from_map([("cred://test/api".to_owned(), "value".to_owned())]);
        assert!(broker.has("cred://test/api"));
        assert!(!broker.has("cred://test/missing"));
        assert_eq!(broker.resolve_count(), 0);
        broker.check("cred://test/api").expect("present");
        assert_eq!(broker.resolve_count(), 0);
        let secret = broker.resolve("cred://test/api").expect("resolve");
        assert_eq!(secret.expose(), "value");
        assert_eq!(broker.resolve_count(), 1);
        let error = broker.resolve("cred://test/missing").expect_err("missing");
        assert!(matches!(error, CredentialError::NotFound(_)));
        assert_eq!(broker.resolve_count(), 2);
    }

    #[test]
    fn collect_handles_is_recursive_and_deduplicated() {
        let value = serde_json::json!({
            "token": "cred://test/api",
            "nested": { "other": "cred://test/api", "list": ["cred://test/other", "plain"] },
        });
        let handles = collect_handles(&value);
        assert_eq!(
            handles,
            vec!["cred://test/api".to_owned(), "cred://test/other".to_owned()]
        );
    }

    #[test]
    fn substitute_handles_replaces_exact_strings_only() {
        let value = serde_json::json!({
            "token": "cred://test/api",
            "note": "use cred://test/api here",
            "nested": ["cred://test/api", 1],
        });
        let resolved = vec![("cred://test/api".to_owned(), SecretString::new("resolved"))];
        let substituted = substitute_handles(&value, &resolved);
        assert_eq!(substituted["token"], "resolved");
        assert_eq!(substituted["note"], "use cred://test/api here");
        assert_eq!(substituted["nested"][0], "resolved");
        assert_eq!(substituted["nested"][1], 1);
        assert_eq!(value["token"], "cred://test/api");
    }
}
