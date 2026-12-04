//! `.sbotmem` archive export and import (M1-H11).
//!
//! An archive is a ZIP package made of:
//!
//! - `manifest.json`: format tag, schema version, counts and SHA-256 checksums
//! - `memories.jsonl`: one JSON object per memory (newline delimited)
//! - `settings.json`: optional workspace settings object
//!
//! Import verifies every checksum and rejects unsupported schema versions
//! before touching the store. Imported content is untrusted data: it is never
//! executed, and entries are quarantined as `candidate` unless the caller asks
//! to preserve their archived state. Secret entries never become active.
//!
//! Archive errors and import summaries never contain memory bodies or source
//! references, so they are safe to log and surface in the UI.

use std::collections::{BTreeMap, HashSet};
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use sbot_domain::{
    Memory, MemoryId, MemoryKind, MemoryScope, MemorySource, MemoryState, MemoryTier, Sensitivity,
    WorkspaceId,
};
use sbot_store::{Store, StoreError};

/// Archive format tag written to `manifest.json`.
pub const ARCHIVE_FORMAT: &str = "sbotmem";
/// Highest archive schema version this module can read and write.
pub const ARCHIVE_SCHEMA_VERSION: u32 = 1;

const MANIFEST_FILE: &str = "manifest.json";
const MEMORIES_FILE: &str = "memories.jsonl";
const SETTINGS_FILE: &str = "settings.json";

const MAX_ARCHIVE_ENTRIES: usize = 64;
const MAX_ARCHIVE_FILE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
const MAX_MEMORY_LINE_CHARS: usize = 20_000;
const MAX_TITLE_CHARS: usize = 200;
const MAX_MEMORY_RECORDS: usize = 100_000;
const MAX_LINE_BYTES: usize = 1024 * 1024;

/// Errors surfaced by archive export, inspection and import.
#[derive(Debug, Error)]
pub enum ArchiveError {
    #[error("archive io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("archive json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("invalid archive: {0}")]
    Invalid(String),
    #[error("archive is missing required file: {0}")]
    MissingFile(String),
    #[error("unsupported archive schema_version {found}; this build supports up to {max}")]
    UnsupportedVersion { found: u32, max: u32 },
    #[error("checksum mismatch for archive file: {file}")]
    ChecksumMismatch { file: String },
    #[error("store error: {0}")]
    Store(#[from] StoreError),
    #[error("replace_scope import requires confirm=<workspace id>")]
    ConfirmationRequired,
    #[error("replace_scope confirm value does not match the target workspace id")]
    ConfirmationMismatch,
}

impl From<zip::result::ZipError> for ArchiveError {
    fn from(err: zip::result::ZipError) -> Self {
        match err {
            zip::result::ZipError::Io(err) => Self::Io(err),
            other => Self::Invalid(other.to_string()),
        }
    }
}

/// Entry counts stored in the manifest. `turns` and `skills` are reserved for
/// future archive contents and are always zero in this version.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchiveCounts {
    pub memories: usize,
    pub turns: usize,
    pub skills: usize,
}

/// Parsed `manifest.json` of a `.sbotmem` archive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchiveManifest {
    pub format: String,
    pub schema_version: u32,
    pub exported_at: DateTime<Utc>,
    pub source: String,
    pub workspace_id: String,
    #[serde(default)]
    pub counts: ArchiveCounts,
    #[serde(default)]
    pub checksums: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encrypted: Option<bool>,
}

/// What to include when exporting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExportOptions {
    pub include_archived: bool,
    pub include_secret: bool,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            include_archived: true,
            include_secret: false,
        }
    }
}

/// Import behaviour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportMode {
    /// Validate and preview only; writes nothing.
    DryRun,
    /// De-duplicate by content hash and scope, then insert new local rows.
    Merge,
    /// Hard-delete non-secret memories in the workspace, then import.
    ReplaceScope,
}

/// Options controlling import.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportOptions {
    pub mode: ImportMode,
    pub include_secret: bool,
    pub promote_imported: bool,
    /// Second confirmation for [`ImportMode::ReplaceScope`]; must equal the
    /// target workspace id.
    pub confirm: Option<String>,
}

impl Default for ImportOptions {
    fn default() -> Self {
        Self {
            mode: ImportMode::Merge,
            include_secret: false,
            promote_imported: false,
            confirm: None,
        }
    }
}

/// Result of a successful export.
#[derive(Debug, Clone)]
pub struct ExportSummary {
    pub path: PathBuf,
    pub memories: usize,
    pub skipped_secret: usize,
    pub manifest: ArchiveManifest,
}

/// Result of a validated import (including dry runs).
#[derive(Debug, Clone)]
pub struct ImportSummary {
    pub mode: ImportMode,
    /// Valid memory records considered for import (after the secret filter).
    pub read: usize,
    /// Rows inserted, or that would be inserted during a dry run.
    pub inserted: usize,
    /// Records skipped because an equal content hash + scope already exists.
    pub duplicates: usize,
    /// Inserted rows left (or that would be left) in `candidate` state.
    pub quarantined: usize,
    /// Non-secret rows deleted by [`ImportMode::ReplaceScope`] (0 otherwise).
    pub replaced: usize,
    /// Recoverable per-entry errors; import continues past these.
    pub errors: Vec<String>,
}

/// Export/import service bound to one SQLite store.
pub struct MemoryArchiveService {
    store: Arc<Store>,
}

impl MemoryArchiveService {
    pub fn new(store: Arc<Store>) -> Self {
        Self { store }
    }

    /// Export the workspace memories and settings into a `.sbotmem` ZIP.
    ///
    /// Deleted memories are never exported. Archived memories are exported by
    /// default and secret memories are excluded by default.
    pub async fn export(
        &self,
        workspace_id: WorkspaceId,
        path: impl AsRef<Path>,
        options: ExportOptions,
    ) -> Result<ExportSummary, ArchiveError> {
        let path = path.as_ref().to_path_buf();
        let memories = self.store.list_memories(workspace_id, None).await?;

        let mut skipped_secret = 0usize;
        let mut exported = 0usize;
        let mut jsonl = String::new();
        for memory in memories {
            if memory.state == MemoryState::Deleted {
                continue;
            }
            if memory.state == MemoryState::Archived && !options.include_archived {
                continue;
            }
            if memory.sensitivity == Sensitivity::Secret && !options.include_secret {
                skipped_secret += 1;
                continue;
            }
            let record = ArchivedMemory {
                origin_id: memory.id.to_string(),
                title: memory.title.clone(),
                content: memory.content.clone(),
                kind: memory.kind,
                tier: memory.tier,
                scope: memory.scope,
                scope_id: memory.scope_id.clone(),
                confidence: memory.confidence,
                sensitivity: memory.sensitivity,
                state: memory.state,
                pinned: memory.pinned,
                source: memory.source,
                source_ref: memory.source_ref.clone(),
                created_at: memory.created_at,
                updated_at: memory.updated_at,
                content_hash: sha256_hex(memory.content.as_bytes()),
            };
            jsonl.push_str(&serde_json::to_string(&record)?);
            jsonl.push('\n');
            exported += 1;
        }

        let mut files: BTreeMap<&'static str, Vec<u8>> = BTreeMap::new();
        files.insert(MEMORIES_FILE, jsonl.into_bytes());

        let settings = self.store.get_settings(workspace_id).await?;
        if settings
            .as_object()
            .is_some_and(|object| !object.is_empty())
        {
            files.insert(SETTINGS_FILE, serde_json::to_vec(&settings)?);
        }

        let checksums = files
            .iter()
            .map(|(name, bytes)| ((*name).to_owned(), sha256_hex(bytes)))
            .collect();

        let manifest = ArchiveManifest {
            format: ARCHIVE_FORMAT.to_owned(),
            schema_version: ARCHIVE_SCHEMA_VERSION,
            exported_at: Utc::now(),
            source: env!("CARGO_PKG_NAME").to_owned(),
            workspace_id: workspace_id.to_string(),
            counts: ArchiveCounts {
                memories: exported,
                turns: 0,
                skills: 0,
            },
            checksums,
            encrypted: Some(false),
        };

        let mut entries: Vec<(&str, Vec<u8>)> =
            vec![(MANIFEST_FILE, serde_json::to_vec_pretty(&manifest)?)];
        entries.extend(files);
        write_zip(&path, &entries)?;

        tracing::debug!(memories = exported, "exported memory archive");
        Ok(ExportSummary {
            path,
            memories: exported,
            skipped_secret,
            manifest,
        })
    }

    /// Import a `.sbotmem` ZIP into `workspace_id`.
    ///
    /// The archive's checksums and schema version are verified before any
    /// store write. Recoverable per-entry problems are reported in
    /// [`ImportSummary::errors`] and do not abort the remaining entries.
    pub async fn import(
        &self,
        workspace_id: WorkspaceId,
        path: impl AsRef<Path>,
        options: ImportOptions,
    ) -> Result<ImportSummary, ArchiveError> {
        let archive = read_archive(path.as_ref())?;

        if options.mode == ImportMode::ReplaceScope {
            let expected = workspace_id.to_string();
            match options.confirm.as_deref() {
                None => return Err(ArchiveError::ConfirmationRequired),
                Some(value) if value != expected => return Err(ArchiveError::ConfirmationMismatch),
                Some(_) => {}
            }
        }

        let mut errors = Vec::new();
        let records = parse_memories(&archive.memories, options.include_secret, &mut errors);
        let read = records.len();
        let dry_run = options.mode == ImportMode::DryRun;
        let existing = self.store.list_memories(workspace_id, None).await?;

        let mut dedupe: HashSet<(String, String, String)> = HashSet::new();
        let mut replaced = 0usize;
        if options.mode == ImportMode::ReplaceScope && !dry_run {
            for memory in existing
                .iter()
                .filter(|memory| memory.sensitivity != Sensitivity::Secret)
            {
                self.store.delete_memory(memory.id).await?;
                replaced += 1;
            }
        } else if options.mode != ImportMode::ReplaceScope {
            for memory in &existing {
                dedupe.insert((
                    memory.scope.as_str().to_owned(),
                    memory.scope_id.clone(),
                    sha256_hex(memory.content.as_bytes()),
                ));
            }
        }

        let mut inserted = 0usize;
        let mut duplicates = 0usize;
        let mut quarantined = 0usize;

        for record in records {
            let key = (
                record.record.scope.as_str().to_owned(),
                record.record.scope_id.clone(),
                sha256_hex(record.record.content.as_bytes()),
            );
            if dedupe.contains(&key) {
                duplicates += 1;
                continue;
            }

            // Secrets are quarantined unconditionally; otherwise the archived
            // state is preserved only when the caller opted into promotion.
            let state =
                if record.record.sensitivity == Sensitivity::Secret || !options.promote_imported {
                    MemoryState::Candidate
                } else {
                    record.record.state
                };
            let memory = build_memory(workspace_id, &record.record, state);

            if dry_run {
                dedupe.insert(key);
                inserted += 1;
                if state == MemoryState::Candidate {
                    quarantined += 1;
                }
                continue;
            }

            match self.store.insert_memory(memory).await {
                Ok(_) => {
                    dedupe.insert(key);
                    inserted += 1;
                    if state == MemoryState::Candidate {
                        quarantined += 1;
                    }
                }
                Err(err) => errors.push(format!(
                    "memories.jsonl line {}: insert failed: {err}",
                    record.line
                )),
            }
        }

        tracing::debug!(
            read,
            inserted,
            duplicates,
            quarantined,
            replaced,
            "imported memory archive"
        );

        Ok(ImportSummary {
            mode: options.mode,
            read,
            inserted,
            duplicates,
            quarantined,
            replaced,
            errors,
        })
    }

    /// Read and verify an archive's manifest without importing it.
    pub fn inspect(&self, path: impl AsRef<Path>) -> Result<ArchiveManifest, ArchiveError> {
        Ok(read_archive(path.as_ref())?.manifest)
    }
}

/// One memory line in `memories.jsonl`.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct ArchivedMemory {
    origin_id: String,
    title: String,
    content: String,
    kind: MemoryKind,
    tier: MemoryTier,
    scope: MemoryScope,
    scope_id: String,
    confidence: f32,
    sensitivity: Sensitivity,
    state: MemoryState,
    #[serde(default)]
    pinned: bool,
    source: MemorySource,
    #[serde(default)]
    source_ref: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    content_hash: String,
}

struct ParsedMemory {
    record: ArchivedMemory,
    line: usize,
}

struct VerifiedArchive {
    manifest: ArchiveManifest,
    memories: Vec<u8>,
}

fn read_archive(path: &Path) -> Result<VerifiedArchive, ArchiveError> {
    let file = File::open(path)?;
    let mut zip = ZipArchive::new(file)?;
    if zip.len() > MAX_ARCHIVE_ENTRIES {
        return Err(ArchiveError::Invalid(format!(
            "archive contains more than {MAX_ARCHIVE_ENTRIES} entries"
        )));
    }

    let mut names = Vec::with_capacity(zip.len());
    for index in 0..zip.len() {
        let name = zip.by_index(index)?.name()?.to_string();
        if name.is_empty() || name.contains('/') || name.contains('\\') || name == ".." {
            return Err(ArchiveError::Invalid(format!(
                "unsafe archive entry name: {name}"
            )));
        }
        if names.contains(&name) {
            return Err(ArchiveError::Invalid(format!(
                "duplicate archive entry: {name}"
            )));
        }
        names.push(name);
    }

    let manifest_bytes = read_entry(&mut zip, MANIFEST_FILE, MAX_MANIFEST_BYTES)?
        .ok_or_else(|| ArchiveError::MissingFile(MANIFEST_FILE.to_owned()))?;
    let manifest: ArchiveManifest = serde_json::from_slice(&manifest_bytes)
        .map_err(|_| ArchiveError::Invalid("manifest.json is not valid JSON".to_owned()))?;

    if manifest.format != ARCHIVE_FORMAT {
        return Err(ArchiveError::Invalid(format!(
            "manifest format is `{}`, expected `{ARCHIVE_FORMAT}`",
            manifest.format
        )));
    }
    if manifest.schema_version > ARCHIVE_SCHEMA_VERSION {
        return Err(ArchiveError::UnsupportedVersion {
            found: manifest.schema_version,
            max: ARCHIVE_SCHEMA_VERSION,
        });
    }
    if manifest.schema_version == 0 {
        return Err(ArchiveError::Invalid(
            "manifest schema_version must be at least 1".to_owned(),
        ));
    }
    if manifest.workspace_id.trim().is_empty() {
        return Err(ArchiveError::Invalid(
            "manifest workspace_id is required".to_owned(),
        ));
    }

    // Every archive entry except the manifest itself must carry a checksum.
    for name in &names {
        if name != MANIFEST_FILE && !manifest.checksums.contains_key(name) {
            return Err(ArchiveError::Invalid(format!(
                "archive entry `{name}` is not covered by manifest checksums"
            )));
        }
    }
    if !manifest.checksums.contains_key(MEMORIES_FILE) {
        return Err(ArchiveError::Invalid(format!(
            "manifest checksums are missing `{MEMORIES_FILE}`"
        )));
    }

    let mut verified: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for (name, expected) in &manifest.checksums {
        if name == MANIFEST_FILE {
            return Err(ArchiveError::Invalid(
                "manifest.json cannot checksum itself".to_owned(),
            ));
        }
        let bytes = read_entry(&mut zip, name, MAX_ARCHIVE_FILE_BYTES)?
            .ok_or_else(|| ArchiveError::MissingFile(name.clone()))?;
        if !sha256_hex(&bytes).eq_ignore_ascii_case(expected) {
            return Err(ArchiveError::ChecksumMismatch { file: name.clone() });
        }
        verified.insert(name.clone(), bytes);
    }

    let memories = verified
        .remove(MEMORIES_FILE)
        .ok_or_else(|| ArchiveError::MissingFile(MEMORIES_FILE.to_owned()))?;
    if let Some(settings) = verified.remove(SETTINGS_FILE) {
        let value: serde_json::Value = serde_json::from_slice(&settings)
            .map_err(|_| ArchiveError::Invalid("settings.json is not valid JSON".to_owned()))?;
        if !value.is_object() {
            return Err(ArchiveError::Invalid(
                "settings.json must be a JSON object".to_owned(),
            ));
        }
    }

    Ok(VerifiedArchive { manifest, memories })
}

fn read_entry(
    zip: &mut ZipArchive<File>,
    name: &str,
    limit: u64,
) -> Result<Option<Vec<u8>>, ArchiveError> {
    let mut entry = match zip.by_name(name) {
        Ok(entry) => entry,
        Err(zip::result::ZipError::FileNotFound) => return Ok(None),
        Err(err) => return Err(err.into()),
    };
    if entry.size() > limit {
        return Err(ArchiveError::Invalid(format!(
            "archive entry `{name}` exceeds the size limit"
        )));
    }
    let mut bytes = Vec::new();
    entry
        .by_ref()
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(ArchiveError::Invalid(format!(
            "archive entry `{name}` exceeds the size limit"
        )));
    }
    Ok(Some(bytes))
}

fn parse_memories(
    bytes: &[u8],
    include_secret: bool,
    errors: &mut Vec<String>,
) -> Vec<ParsedMemory> {
    let text = match std::str::from_utf8(bytes) {
        Ok(text) => text,
        Err(_) => {
            errors.push("memories.jsonl is not valid UTF-8".to_owned());
            return Vec::new();
        }
    };

    let mut parsed = Vec::new();
    let mut seen = 0usize;
    for (index, line) in text.lines().enumerate() {
        let line_number = index + 1;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if seen >= MAX_MEMORY_RECORDS {
            errors.push(format!(
                "memories.jsonl line {line_number}: archive contains more than {MAX_MEMORY_RECORDS} memory entries"
            ));
            break;
        }
        seen += 1;
        if trimmed.len() > MAX_LINE_BYTES {
            errors.push(format!(
                "memories.jsonl line {line_number}: entry exceeds the size limit"
            ));
            continue;
        }
        let record: ArchivedMemory = match serde_json::from_str(trimmed) {
            Ok(record) => record,
            Err(_) => {
                errors.push(format!(
                    "memories.jsonl line {line_number}: invalid JSON memory entry"
                ));
                continue;
            }
        };
        if let Err(reason) = validate_record(&record) {
            errors.push(format!("memories.jsonl line {line_number}: {reason}"));
            continue;
        }
        if record.sensitivity == Sensitivity::Secret && !include_secret {
            continue;
        }
        parsed.push(ParsedMemory {
            record,
            line: line_number,
        });
    }
    parsed
}

fn validate_record(record: &ArchivedMemory) -> Result<(), String> {
    if record.origin_id.trim().is_empty() {
        return Err("origin_id is required".to_owned());
    }
    if record.origin_id.chars().count() > 256 {
        return Err("origin_id exceeds 256 characters".to_owned());
    }
    if record.title.trim().is_empty() {
        return Err("title is required".to_owned());
    }
    if record.title.chars().count() > MAX_TITLE_CHARS {
        return Err(format!("title exceeds {MAX_TITLE_CHARS} characters"));
    }
    if record.content.trim().is_empty() {
        return Err("content is required".to_owned());
    }
    if record.content.chars().count() > MAX_MEMORY_LINE_CHARS {
        return Err(format!(
            "content exceeds {MAX_MEMORY_LINE_CHARS} characters"
        ));
    }
    if record.scope_id.trim().is_empty() {
        return Err("scope_id is required".to_owned());
    }
    if !record.confidence.is_finite() || !(0.0..=1.0).contains(&record.confidence) {
        return Err("confidence must be between 0 and 1".to_owned());
    }
    if record.state == MemoryState::Deleted {
        return Err("deleted memories cannot be imported".to_owned());
    }
    if record
        .source_ref
        .as_deref()
        .is_some_and(|value| value.chars().count() > 2_048)
    {
        return Err("source_ref exceeds 2048 characters".to_owned());
    }
    if !record
        .content_hash
        .eq_ignore_ascii_case(&sha256_hex(record.content.as_bytes()))
    {
        return Err("content_hash does not match content".to_owned());
    }
    if looks_like_executable(&record.content) {
        return Err("content looks like executable code".to_owned());
    }
    Ok(())
}

/// Conservative reject-list for imported text. Imports are data, never code:
/// NUL/control characters and shebang lines are refused rather than executed.
fn looks_like_executable(content: &str) -> bool {
    if content
        .chars()
        .any(|ch| ch == '\0' || (ch.is_control() && !matches!(ch, '\n' | '\r' | '\t')))
    {
        return true;
    }
    content
        .lines()
        .any(|line| line.trim_start().starts_with("#!"))
}

fn build_memory(workspace_id: WorkspaceId, record: &ArchivedMemory, state: MemoryState) -> Memory {
    let source_ref = record
        .source_ref
        .clone()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| format!("import:{}", record.origin_id));
    Memory {
        id: MemoryId::new(),
        workspace_id,
        project_id: None,
        scope: record.scope,
        scope_id: record.scope_id.clone(),
        tier: record.tier,
        kind: record.kind,
        title: record.title.clone(),
        content: record.content.clone(),
        source: MemorySource::Import,
        source_ref: Some(source_ref),
        confidence: record.confidence,
        sensitivity: record.sensitivity,
        state,
        pinned: record.pinned,
        superseded_by: None,
        valid_from: None,
        valid_to: None,
        created_at: record.created_at,
        updated_at: record.updated_at,
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn write_zip(path: &Path, entries: &[(&str, Vec<u8>)]) -> Result<(), ArchiveError> {
    let file_name = path
        .file_name()
        .ok_or_else(|| ArchiveError::Invalid("archive path has no file name".to_owned()))?
        .to_string_lossy()
        .into_owned();
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    let temp_path = parent.join(format!(".{file_name}.{unique}.tmp"));

    let file = File::create(&temp_path)?;
    let mut writer = ZipWriter::new(file);
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

    let mut result = Ok(());
    for (name, bytes) in entries {
        if let Err(err) = writer.start_file(*name, options) {
            result = Err(err.into());
            break;
        }
        if let Err(err) = writer.write_all(bytes) {
            result = Err(err.into());
            break;
        }
    }
    if result.is_ok()
        && let Err(err) = writer.finish()
    {
        result = Err(err.into());
    }
    if result.is_err() {
        let _ = std::fs::remove_file(&temp_path);
        return result;
    }
    if let Err(err) = std::fs::rename(&temp_path, path) {
        let _ = std::fs::remove_file(&temp_path);
        return Err(err.into());
    }
    Ok(())
}
