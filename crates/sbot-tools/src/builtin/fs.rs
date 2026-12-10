//! Filesystem tools confined to the workspace root.
//!
//! Risk map:
//! - `fs.read` / `fs.read_many` / `fs.list` / `fs.search`: R0, read-only.
//! - `fs.write` / `fs.replace`: R1, reversible through the `fs.restore`
//!   compensator.
//! - `fs.restore`: R1, undo of an already-approved R1 write; accepts only
//!   backups under `.sbot/undo`, so it cannot be used to write arbitrary files.

use std::sync::atomic::{AtomicU64, Ordering};

use globset::Glob;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::AsyncReadExt;

use sbot_domain::RiskLevel;

use super::{encode_bytes, parse_args, sha256_hex};
use crate::context::ToolContext;
use crate::error::ToolError;
use crate::path::{WorkspacePath, resolve_workspace_path};
use crate::tool::Tool;
use crate::types::{ToolOutput, ToolStart};

const DEFAULT_READ_BYTES: usize = 64 * 1024;
const MAX_READ_BYTES: usize = 8 * 1024 * 1024;
const MAX_BACKUP_BYTES: u64 = 64 * 1024 * 1024;
const DEFAULT_LIST_ENTRIES: usize = 1_000;
const MAX_LIST_ENTRIES: usize = 5_000;
const MAX_LIST_DEPTH: u32 = 16;
const MAX_DIFF_LINES: usize = 40;
const MAX_DIFF_LINE_CHARS: usize = 300;

static UNDO_SEQUENCE: AtomicU64 = AtomicU64::new(0);

// ---------------------------------------------------------------------------
// fs.read
// ---------------------------------------------------------------------------

const READ_NAME: &str = "fs.read";
const READ_MANY_NAME: &str = "fs.read_many";
const MAX_READ_MANY_FILES: usize = 10;
const READ_MANY_DEFAULT_BYTES: usize = 16 * 1024;
const READ_MANY_MAX_BYTES: usize = 64 * 1024;

/// Read one workspace file, returning its relative path, on-disk size, bytes
/// (bounded by `limit`) and whether the file was cut.
async fn read_workspace_file(
    root: &std::path::Path,
    path: &str,
    limit: usize,
) -> Result<(String, u64, Vec<u8>, bool), ToolError> {
    let ws = resolve_workspace_path(root, path)?;
    let metadata = tokio::fs::metadata(&ws.absolute).await.map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            ToolError::NotFound(ws.relative.clone())
        } else {
            ToolError::io(ws.relative.clone(), err)
        }
    })?;
    if !metadata.is_file() {
        return Err(ToolError::invalid(
            READ_NAME,
            format!("not a regular file: {}", ws.relative),
        ));
    }
    let file = tokio::fs::File::open(&ws.absolute)
        .await
        .map_err(|err| ToolError::io(ws.relative.clone(), err))?;
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .await
        .map_err(|err| ToolError::io(ws.relative.clone(), err))?;
    let truncated = bytes.len() > limit;
    if truncated {
        bytes.truncate(limit);
    }
    Ok((ws.relative, metadata.len(), bytes, truncated))
}

#[derive(Debug, Default, Clone, Copy)]
pub struct FsReadTool;

impl FsReadTool {
    pub const fn new() -> Self {
        Self
    }
}

#[derive(Debug, Deserialize)]
struct ReadArgs {
    path: String,
    #[serde(default)]
    max_bytes: Option<usize>,
}

#[async_trait::async_trait]
impl Tool for FsReadTool {
    fn name(&self) -> &str {
        READ_NAME
    }

    fn description(&self) -> &str {
        "Read a UTF-8 or binary file inside the workspace. Binary content is returned as base64."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "Workspace-relative path (absolute paths inside the workspace are also accepted)."
                },
                "max_bytes": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": MAX_READ_BYTES,
                    "description": "Maximum bytes to read; defaults to 64 KiB."
                }
            },
            "required": ["path"],
            "additionalProperties": false
        })
    }

    fn risk(&self, _args: &Value) -> RiskLevel {
        RiskLevel::R0
    }

    async fn start(&self, ctx: ToolContext, args: Value) -> Result<ToolStart, ToolError> {
        let args: ReadArgs = parse_args(READ_NAME, args)?;
        let limit = args
            .max_bytes
            .unwrap_or(DEFAULT_READ_BYTES)
            .clamp(1, MAX_READ_BYTES);
        let (path, size, bytes, truncated) =
            read_workspace_file(&ctx.workspace_root, &args.path, limit).await?;
        let (encoding, content) = encode_bytes(&bytes);

        Ok(ToolStart::Completed(ToolOutput {
            content,
            metadata: json!({
                "path": path,
                "size": size,
                "bytes_read": bytes.len(),
                "sha256": sha256_hex(&bytes),
                "encoding": encoding,
                "truncated": truncated,
            }),
            affected: None,
            preview: None,
            reversible: false,
            compensator: None,
            cost_micros: 0,
        }))
    }
}

// ---------------------------------------------------------------------------
// fs.read_many
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Clone, Copy)]
pub struct FsReadManyTool;

impl FsReadManyTool {
    pub const fn new() -> Self {
        Self
    }
}

#[derive(Debug, Deserialize)]
struct ReadManyArgs {
    paths: Vec<String>,
    #[serde(default)]
    max_bytes: Option<usize>,
}

/// Read several workspace files in one tool call.
///
/// Models otherwise spend one full round per file. The result keeps a failed
/// path as an inline error so one bad file never hides the others.
#[async_trait::async_trait]
impl Tool for FsReadManyTool {
    fn name(&self) -> &str {
        READ_MANY_NAME
    }

    fn description(&self) -> &str {
        "Read several files inside the workspace in one call. Prefer this over repeated fs.read calls when you already know the paths."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "paths": {
                    "type": "array",
                    "items": { "type": "string" },
                    "minItems": 1,
                    "maxItems": MAX_READ_MANY_FILES,
                    "description": "Workspace-relative paths to read."
                },
                "max_bytes": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": READ_MANY_MAX_BYTES,
                    "description": "Maximum bytes per file; defaults to 16 KiB."
                }
            },
            "required": ["paths"],
            "additionalProperties": false
        })
    }

    fn risk(&self, _args: &Value) -> RiskLevel {
        RiskLevel::R0
    }

    async fn start(&self, ctx: ToolContext, args: Value) -> Result<ToolStart, ToolError> {
        let args: ReadManyArgs = parse_args(READ_MANY_NAME, args)?;
        if args.paths.is_empty() {
            return Err(ToolError::invalid(
                READ_MANY_NAME,
                "paths must not be empty",
            ));
        }
        if args.paths.len() > MAX_READ_MANY_FILES {
            return Err(ToolError::invalid(
                READ_MANY_NAME,
                format!("at most {MAX_READ_MANY_FILES} files per call"),
            ));
        }
        let limit = args
            .max_bytes
            .unwrap_or(READ_MANY_DEFAULT_BYTES)
            .clamp(1, READ_MANY_MAX_BYTES);
        // Reads are independent; issue them together instead of paying one
        // filesystem round-trip per path.
        let reads = args
            .paths
            .iter()
            .map(|path| read_workspace_file(&ctx.workspace_root, path, limit));
        let results = futures_util::future::join_all(reads).await;
        let mut files = Vec::with_capacity(results.len());
        for (path, result) in args.paths.iter().zip(results) {
            match result {
                Ok((relative, size, bytes, truncated)) => {
                    let (encoding, content) = encode_bytes(&bytes);
                    files.push(json!({
                        "path": relative,
                        "size": size,
                        "bytes_read": bytes.len(),
                        "encoding": encoding,
                        "truncated": truncated,
                        "content": content,
                    }));
                }
                Err(err) => files.push(json!({
                    "path": path,
                    "error": err.to_string(),
                })),
            }
        }
        let content = serde_json::to_string(&json!({ "files": files }))
            .map_err(|err| ToolError::Internal(err.to_string()))?;
        Ok(ToolStart::Completed(ToolOutput {
            content,
            metadata: json!({
                "count": files.len(),
                "max_bytes": limit,
            }),
            affected: None,
            preview: None,
            reversible: false,
            compensator: None,
            cost_micros: 0,
        }))
    }
}

// ---------------------------------------------------------------------------
// fs.write
// ---------------------------------------------------------------------------

const WRITE_NAME: &str = "fs.write";

#[derive(Debug, Default, Clone, Copy)]
pub struct FsWriteTool;

impl FsWriteTool {
    pub const fn new() -> Self {
        Self
    }
}

#[derive(Debug, Deserialize)]
struct WriteArgs {
    path: String,
    content: String,
}

#[async_trait::async_trait]
impl Tool for FsWriteTool {
    fn name(&self) -> &str {
        WRITE_NAME
    }

    fn description(&self) -> &str {
        "Create or overwrite a UTF-8 file inside the workspace. A backup of the previous content is kept for undo."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "Workspace-relative destination path; parent directories are created."
                },
                "content": {
                    "type": "string",
                    "description": "Full UTF-8 file content to write."
                }
            },
            "required": ["path", "content"],
            "additionalProperties": false
        })
    }

    fn risk(&self, _args: &Value) -> RiskLevel {
        RiskLevel::R1
    }

    async fn start(&self, ctx: ToolContext, args: Value) -> Result<ToolStart, ToolError> {
        let args: WriteArgs = parse_args(WRITE_NAME, args)?;
        let ws = resolve_workspace_path(&ctx.workspace_root, &args.path)?;

        let previous = match tokio::fs::metadata(&ws.absolute).await {
            Ok(metadata) => {
                if !metadata.is_file() {
                    return Err(ToolError::invalid(
                        WRITE_NAME,
                        format!("destination is not a regular file: {}", ws.relative),
                    ));
                }
                if metadata.len() > MAX_BACKUP_BYTES {
                    return Err(ToolError::invalid(
                        WRITE_NAME,
                        format!(
                            "existing file is {} bytes; backup limit is {MAX_BACKUP_BYTES}",
                            metadata.len()
                        ),
                    ));
                }
                Some(
                    tokio::fs::read(&ws.absolute)
                        .await
                        .map_err(|err| ToolError::io(ws.relative.clone(), err))?,
                )
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
            Err(err) => return Err(ToolError::io(ws.relative.clone(), err)),
        };

        let previous_sha256 = previous.as_ref().map(|bytes| sha256_hex(bytes));
        let backup_path = write_backup(&ctx, &ws, previous.as_deref()).await?;

        if let Some(parent) = ws.absolute.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|err| ToolError::io(ws.relative.clone(), err))?;
        }
        tokio::fs::write(&ws.absolute, args.content.as_bytes())
            .await
            .map_err(|err| ToolError::io(ws.relative.clone(), err))?;

        let bytes_written = args.content.len();
        let preview = diff_preview(&ws.relative, previous.as_deref(), args.content.as_bytes());
        let created = previous.is_none();

        Ok(ToolStart::Completed(ToolOutput {
            content: format!(
                "wrote {bytes_written} bytes to {} (undo backup: {backup_path})",
                ws.relative
            ),
            metadata: json!({
                "path": ws.relative,
                "bytes_written": bytes_written,
                "created": created,
                "previous_sha256": previous_sha256,
                "previous_size": previous.as_ref().map(|bytes| bytes.len()),
                "backup_path": backup_path,
            }),
            affected: Some(ws.relative.clone()),
            preview: Some(preview),
            reversible: true,
            compensator: Some(RESTORE_NAME.to_owned()),
            cost_micros: 0,
        }))
    }
}

pub(crate) async fn write_backup(
    ctx: &ToolContext,
    target: &WorkspacePath,
    previous: Option<&[u8]>,
) -> Result<String, ToolError> {
    let undo_dir = ctx.workspace_root.join(".sbot").join("undo");
    tokio::fs::create_dir_all(&undo_dir)
        .await
        .map_err(|err| ToolError::io(".sbot/undo", err))?;
    let canonical_undo = tokio::fs::canonicalize(&undo_dir)
        .await
        .map_err(|err| ToolError::io(".sbot/undo", err))?;
    if !canonical_undo.starts_with(&ctx.workspace_root) {
        return Err(ToolError::PathOutsideWorkspace {
            path: ".sbot/undo".to_owned(),
        });
    }

    let sequence = UNDO_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let id = format!("{}-{sequence}", ctx.run_id.as_str());
    let backup_absolute = canonical_undo.join(format!("{id}.bak"));
    let meta_absolute = canonical_undo.join(format!("{id}.json"));
    let backup_bytes = previous.unwrap_or(&[]);

    tokio::fs::write(&backup_absolute, backup_bytes)
        .await
        .map_err(|err| ToolError::io(backup_absolute.display().to_string(), err))?;

    let meta = json!({
        "id": id,
        "path": target.relative,
        "existed": previous.is_some(),
        "sha256": previous.map(sha256_hex),
        "size": previous.map(|bytes| bytes.len()),
    });
    let encoded = serde_json::to_vec_pretty(&meta)
        .map_err(|err| ToolError::Internal(format!("serialize undo metadata: {err}")))?;
    tokio::fs::write(&meta_absolute, encoded)
        .await
        .map_err(|err| ToolError::io(meta_absolute.display().to_string(), err))?;

    Ok(backup_absolute
        .strip_prefix(&ctx.workspace_root)
        .map_err(|_| ToolError::PathOutsideWorkspace {
            path: backup_absolute.display().to_string(),
        })?
        .to_string_lossy()
        .replace('\\', "/"))
}

// ---------------------------------------------------------------------------
// fs.list
// ---------------------------------------------------------------------------

const LIST_NAME: &str = "fs.list";

#[derive(Debug, Default, Clone, Copy)]
pub struct FsListTool;

impl FsListTool {
    pub const fn new() -> Self {
        Self
    }
}

#[derive(Debug, Deserialize)]
struct ListArgs {
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    depth: Option<u32>,
    #[serde(default)]
    max_entries: Option<usize>,
    #[serde(default)]
    pattern: Option<String>,
}

#[async_trait::async_trait]
impl Tool for FsListTool {
    fn name(&self) -> &str {
        LIST_NAME
    }

    fn description(&self) -> &str {
        "List files and directories inside the workspace with kind and size, optionally filtered by a glob."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "Directory to list; defaults to the workspace root."
                },
                "depth": {
                    "type": "integer",
                    "minimum": 0,
                    "maximum": MAX_LIST_DEPTH,
                    "description": "Levels below the directory to descend (default 1)."
                },
                "max_entries": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": MAX_LIST_ENTRIES,
                    "description": "Maximum entries returned (default 1000)."
                },
                "pattern": {
                    "type": "string",
                    "description": "Optional glob matched against workspace-relative paths (e.g. '**/*.rs')."
                }
            },
            "additionalProperties": false
        })
    }

    fn risk(&self, _args: &Value) -> RiskLevel {
        RiskLevel::R0
    }

    async fn start(&self, ctx: ToolContext, args: Value) -> Result<ToolStart, ToolError> {
        let args: ListArgs = parse_args(LIST_NAME, args)?;
        let ws = resolve_workspace_path(&ctx.workspace_root, args.path.as_deref().unwrap_or("."))?;
        let metadata = tokio::fs::metadata(&ws.absolute).await.map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                ToolError::NotFound(ws.relative.clone())
            } else {
                ToolError::io(ws.relative.clone(), err)
            }
        })?;
        if !metadata.is_dir() {
            return Err(ToolError::invalid(
                LIST_NAME,
                format!("not a directory: {}", ws.relative),
            ));
        }

        let depth = args.depth.unwrap_or(1).min(MAX_LIST_DEPTH);
        let max_entries = args
            .max_entries
            .unwrap_or(DEFAULT_LIST_ENTRIES)
            .clamp(1, MAX_LIST_ENTRIES);
        let matcher = match args.pattern.as_deref() {
            Some(pattern) => Some(
                globset::Glob::new(pattern)
                    .map_err(|err| ToolError::invalid(LIST_NAME, format!("invalid glob: {err}")))?
                    .compile_matcher(),
            ),
            None => None,
        };

        let mut entries: Vec<Value> = Vec::new();
        let mut truncated = false;
        let mut stack = vec![(ws.absolute.clone(), 0u32)];

        'outer: while let Some((dir, level)) = stack.pop() {
            if level >= depth {
                continue;
            }
            let mut reader = tokio::fs::read_dir(&dir)
                .await
                .map_err(|err| ToolError::io(dir.display().to_string(), err))?;
            let mut children = Vec::new();
            while let Some(entry) = reader
                .next_entry()
                .await
                .map_err(|err| ToolError::io(dir.display().to_string(), err))?
            {
                children.push(entry);
            }
            children.sort_by_key(|entry| entry.file_name());

            for entry in children {
                let path = entry.path();
                let relative = path
                    .strip_prefix(&ctx.workspace_root)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                let file_type = entry
                    .file_type()
                    .await
                    .map_err(|err| ToolError::io(relative.clone(), err))?;
                let kind = if file_type.is_symlink() {
                    "symlink"
                } else if file_type.is_dir() {
                    "dir"
                } else {
                    "file"
                };
                let size = entry.metadata().await.map(|meta| meta.len()).unwrap_or(0);
                let matched = matcher
                    .as_ref()
                    .is_none_or(|matcher| matcher.is_match(&relative));

                if matched {
                    if entries.len() >= max_entries {
                        truncated = true;
                        break 'outer;
                    }
                    entries.push(json!({
                        "path": relative,
                        "name": entry.file_name().to_string_lossy(),
                        "kind": kind,
                        "type": kind,
                        "size": size,
                        "depth": level + 1,
                    }));
                }
                if file_type.is_dir() && level + 1 < depth {
                    stack.push((path, level + 1));
                }
            }
        }

        let content = serde_json::to_string_pretty(&entries)
            .map_err(|err| ToolError::Internal(format!("serialize listing: {err}")))?;
        Ok(ToolStart::Completed(ToolOutput {
            content,
            metadata: json!({
                "path": ws.relative,
                "depth": depth,
                "pattern": args.pattern,
                "count": entries.len(),
                "truncated": truncated,
            }),
            affected: None,
            preview: None,
            reversible: false,
            compensator: None,
            cost_micros: 0,
        }))
    }
}

// ---------------------------------------------------------------------------
// fs.search
// ---------------------------------------------------------------------------

const SEARCH_NAME: &str = "fs.search";
const SEARCH_DEFAULT_RESULTS: usize = 50;
const SEARCH_MAX_RESULTS: usize = 200;
const SEARCH_MAX_FILES: usize = 2_000;
const SEARCH_MAX_FILE_BYTES: u64 = 1024 * 1024;
const SEARCH_MAX_TOTAL_BYTES: u64 = 64 * 1024 * 1024;
const SEARCH_MAX_LINE_CHARS: usize = 300;
/// Directories that are large, generated or private by default. Searching
/// them makes every code query slower without adding useful results.
const SEARCH_SKIP_DIRS: [&str; 8] = [
    ".git",
    "target",
    "node_modules",
    ".sbot",
    ".venv",
    "dist",
    "build",
    ".next",
];

#[derive(Debug, Default, Clone, Copy)]
pub struct FsSearchTool;

impl FsSearchTool {
    pub const fn new() -> Self {
        Self
    }
}

#[derive(Debug, Deserialize)]
struct SearchArgs {
    query: String,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    glob: Option<String>,
    #[serde(default)]
    max_results: Option<usize>,
    #[serde(default)]
    case_sensitive: Option<bool>,
}

#[async_trait::async_trait]
impl Tool for FsSearchTool {
    fn name(&self) -> &str {
        SEARCH_NAME
    }

    fn description(&self) -> &str {
        "Search file contents inside the workspace line by line. Returns path, line number and the matching line. Skips .git, target, node_modules and similar generated directories."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "description": "Literal text to find. Case-insensitive by default."
                },
                "path": {
                    "type": "string",
                    "description": "Optional workspace-relative directory to search; defaults to the workspace root."
                },
                "glob": {
                    "type": "string",
                    "description": "Optional file glob such as `*.rs` or `src/**/*.toml`."
                },
                "max_results": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": SEARCH_MAX_RESULTS,
                    "description": "Maximum matching lines to return (default 50)."
                },
                "case_sensitive": {
                    "type": "boolean",
                    "description": "Match case exactly (default false)."
                }
            },
            "required": ["query"],
            "additionalProperties": false
        })
    }

    fn risk(&self, _args: &Value) -> RiskLevel {
        RiskLevel::R0
    }

    async fn start(&self, ctx: ToolContext, args: Value) -> Result<ToolStart, ToolError> {
        let args: SearchArgs = parse_args(SEARCH_NAME, args)?;
        let query = args.query.trim();
        if query.is_empty() {
            return Err(ToolError::invalid(SEARCH_NAME, "query must not be empty"));
        }
        let root =
            resolve_workspace_path(&ctx.workspace_root, args.path.as_deref().unwrap_or("."))?;
        let metadata = tokio::fs::metadata(&root.absolute)
            .await
            .map_err(|err| ToolError::io(root.relative.clone(), err))?;
        if !metadata.is_dir() {
            return Err(ToolError::invalid(
                SEARCH_NAME,
                format!("not a directory: {}", root.relative),
            ));
        }
        let matcher = match args
            .glob
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            Some(pattern) => Some(
                Glob::new(pattern)
                    .map_err(|err| ToolError::invalid(SEARCH_NAME, format!("invalid glob: {err}")))?
                    .compile_matcher(),
            ),
            None => None,
        };
        let limit = args
            .max_results
            .unwrap_or(SEARCH_DEFAULT_RESULTS)
            .clamp(1, SEARCH_MAX_RESULTS);
        let case_sensitive = args.case_sensitive.unwrap_or(false);
        let needle = if case_sensitive {
            query.to_owned()
        } else {
            query.to_lowercase()
        };

        let mut stack = vec![(root.absolute.clone(), String::new())];
        let mut hits = Vec::new();
        let mut files_scanned = 0usize;
        let mut bytes_scanned = 0u64;
        let mut truncated = false;

        'walk: while let Some((dir, prefix)) = stack.pop() {
            let mut entries = match tokio::fs::read_dir(&dir).await {
                Ok(entries) => entries,
                // An unreadable subdirectory should not fail the whole search.
                Err(_) if !prefix.is_empty() => continue,
                Err(err) => return Err(ToolError::io(root.relative.clone(), err)),
            };
            while let Some(entry) = entries
                .next_entry()
                .await
                .map_err(|err| ToolError::io(dir.display().to_string(), err))?
            {
                let file_type = match entry.file_type().await {
                    Ok(file_type) => file_type,
                    Err(_) => continue,
                };
                let name = entry.file_name().to_string_lossy().to_string();
                let relative = if prefix.is_empty() {
                    name.clone()
                } else {
                    format!("{prefix}/{name}")
                };
                if file_type.is_dir() {
                    if !SEARCH_SKIP_DIRS.contains(&name.as_str()) {
                        stack.push((entry.path(), relative));
                    }
                    continue;
                }
                if !file_type.is_file() {
                    // Symlinks are skipped so the walk cannot escape the root.
                    continue;
                }
                if matcher
                    .as_ref()
                    .is_some_and(|matcher| !matcher.is_match(&relative))
                {
                    continue;
                }
                files_scanned += 1;
                if files_scanned > SEARCH_MAX_FILES {
                    truncated = true;
                    break 'walk;
                }
                let file = match tokio::fs::File::open(entry.path()).await {
                    Ok(file) => file,
                    Err(_) => continue,
                };
                let mut bytes = Vec::new();
                if file
                    .take(SEARCH_MAX_FILE_BYTES + 1)
                    .read_to_end(&mut bytes)
                    .await
                    .is_err()
                {
                    continue;
                }
                if bytes.len() as u64 > SEARCH_MAX_FILE_BYTES {
                    truncated = true;
                    bytes.truncate(SEARCH_MAX_FILE_BYTES as usize);
                }
                bytes_scanned = bytes_scanned.saturating_add(bytes.len() as u64);
                if bytes_scanned > SEARCH_MAX_TOTAL_BYTES {
                    truncated = true;
                    break 'walk;
                }
                // NUL bytes mark binary content; searching it is noise.
                if bytes.contains(&0) {
                    continue;
                }
                let text = String::from_utf8_lossy(&bytes);
                for (index, line) in text.lines().enumerate() {
                    let matched = if case_sensitive {
                        line.contains(&needle)
                    } else {
                        line.to_lowercase().contains(&needle)
                    };
                    if !matched {
                        continue;
                    }
                    let (text, _) = super::truncate_utf8(line.trim(), SEARCH_MAX_LINE_CHARS);
                    hits.push(json!({
                        "path": relative,
                        "line": index + 1,
                        "text": text,
                    }));
                    if hits.len() >= limit {
                        truncated = true;
                        break 'walk;
                    }
                }
            }
        }

        Ok(ToolStart::Completed(ToolOutput::new(
            json!({
                "matches": hits,
                "files_scanned": files_scanned,
                "truncated": truncated,
            })
            .to_string(),
        )))
    }
}

// ---------------------------------------------------------------------------
// fs.replace
// ---------------------------------------------------------------------------

const REPLACE_NAME: &str = "fs.replace";

#[derive(Debug, Default, Clone, Copy)]
pub struct FsReplaceTool;

impl FsReplaceTool {
    pub const fn new() -> Self {
        Self
    }
}

#[derive(Debug, Deserialize)]
struct ReplaceArgs {
    path: String,
    old: String,
    new: String,
    #[serde(default)]
    replace_all: bool,
}

#[async_trait::async_trait]
impl Tool for FsReplaceTool {
    fn name(&self) -> &str {
        REPLACE_NAME
    }

    fn description(&self) -> &str {
        "Replace one exact string in a UTF-8 file and keep a backup for undo. Prefer this over rewriting the whole file with fs.write."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "Workspace-relative file path."
                },
                "old": {
                    "type": "string",
                    "description": "Exact text to replace. It must appear exactly once unless replace_all is true."
                },
                "new": {
                    "type": "string",
                    "description": "Replacement text."
                },
                "replace_all": {
                    "type": "boolean",
                    "description": "Replace every occurrence instead of requiring a unique match (default false)."
                }
            },
            "required": ["path", "old", "new"],
            "additionalProperties": false
        })
    }

    fn risk(&self, _args: &Value) -> RiskLevel {
        RiskLevel::R1
    }

    async fn start(&self, ctx: ToolContext, args: Value) -> Result<ToolStart, ToolError> {
        let args: ReplaceArgs = parse_args(REPLACE_NAME, args)?;
        if args.old.is_empty() {
            return Err(ToolError::invalid(REPLACE_NAME, "old must not be empty"));
        }
        if args.old == args.new {
            return Err(ToolError::invalid(
                REPLACE_NAME,
                "old and new are identical",
            ));
        }
        let ws = resolve_workspace_path(&ctx.workspace_root, &args.path)?;
        let (relative, _, bytes, truncated) =
            read_workspace_file(&ctx.workspace_root, &args.path, MAX_READ_BYTES).await?;
        if truncated {
            return Err(ToolError::invalid(
                REPLACE_NAME,
                format!("{relative} is larger than {MAX_READ_BYTES} bytes"),
            ));
        }
        let content = String::from_utf8(bytes)
            .map_err(|_| ToolError::invalid(REPLACE_NAME, format!("not UTF-8: {relative}")))?;
        let occurrences = content.matches(&args.old).count();
        if occurrences == 0 {
            return Err(ToolError::invalid(
                REPLACE_NAME,
                format!("old text not found in {relative}"),
            ));
        }
        if occurrences > 1 && !args.replace_all {
            return Err(ToolError::invalid(
                REPLACE_NAME,
                format!(
                    "old text appears {occurrences} times in {relative}; add context or set replace_all"
                ),
            ));
        }
        let replacements = if args.replace_all { occurrences } else { 1 };
        let updated = if args.replace_all {
            content.replace(&args.old, &args.new)
        } else {
            content.replacen(&args.old, &args.new, 1)
        };
        let previous = content.as_bytes();
        let backup_path = write_backup(&ctx, &ws, Some(previous)).await?;
        tokio::fs::write(&ws.absolute, updated.as_bytes())
            .await
            .map_err(|err| ToolError::io(relative.clone(), err))?;
        let preview = diff_preview(&relative, Some(previous), updated.as_bytes());

        Ok(ToolStart::Completed(ToolOutput {
            content: format!(
                "replaced {replacements} occurrence(s) in {relative} (undo backup: {backup_path})"
            ),
            metadata: json!({
                "path": relative,
                "replacements": replacements,
                "bytes_written": updated.len(),
                "previous_sha256": sha256_hex(previous),
                "backup_path": backup_path,
            }),
            affected: Some(relative.clone()),
            preview: Some(preview),
            reversible: true,
            compensator: Some(RESTORE_NAME.to_owned()),
            cost_micros: 0,
        }))
    }
}

// ---------------------------------------------------------------------------
// fs.restore (compensator for fs.write)
// ---------------------------------------------------------------------------

const RESTORE_NAME: &str = "fs.restore";

#[derive(Debug, Default, Clone, Copy)]
pub struct FsRestoreTool;

impl FsRestoreTool {
    pub const fn new() -> Self {
        Self
    }
}

#[derive(Debug, Deserialize)]
struct RestoreArgs {
    #[serde(alias = "backup_path")]
    backup: String,
    #[serde(default, alias = "target")]
    path: Option<String>,
}

#[derive(Debug, Deserialize)]
struct BackupMeta {
    path: String,
    existed: bool,
}

#[async_trait::async_trait]
impl Tool for FsRestoreTool {
    fn name(&self) -> &str {
        RESTORE_NAME
    }

    fn description(&self) -> &str {
        "Restore a backup produced by fs.write. Idempotent; only backups under .sbot/undo are accepted."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "backup": {
                    "type": "string",
                    "description": "Backup path returned by fs.write (under .sbot/undo)."
                },
                "path": {
                    "type": "string",
                    "description": "Optional target override; defaults to the path recorded in the backup metadata."
                }
            },
            "required": ["backup"],
            "additionalProperties": false
        })
    }

    fn risk(&self, _args: &Value) -> RiskLevel {
        // Compensating an R1 write: the destination is constrained to the
        // workspace and the source to our own undo directory. Approval checks
        // already happened for the original write; no second confirmation.
        RiskLevel::R1
    }

    async fn start(&self, ctx: ToolContext, args: Value) -> Result<ToolStart, ToolError> {
        let args: RestoreArgs = parse_args(RESTORE_NAME, args)?;
        let backup = resolve_workspace_path(&ctx.workspace_root, &args.backup)?;

        let undo_root = tokio::fs::canonicalize(ctx.workspace_root.join(".sbot").join("undo"))
            .await
            .map_err(|err| {
                if err.kind() == std::io::ErrorKind::NotFound {
                    ToolError::NotFound(".sbot/undo".to_owned())
                } else {
                    ToolError::io(".sbot/undo", err)
                }
            })?;
        if !backup.absolute.starts_with(&undo_root) {
            return Err(ToolError::invalid(
                RESTORE_NAME,
                "backup must be inside .sbot/undo",
            ));
        }
        if backup.absolute.extension().and_then(|ext| ext.to_str()) != Some("bak") {
            return Err(ToolError::invalid(
                RESTORE_NAME,
                "backup must be a .bak file created by fs.write",
            ));
        }

        let meta_path = backup.absolute.with_extension("json");
        let meta = match tokio::fs::read(&meta_path).await {
            Ok(bytes) => Some(serde_json::from_slice::<BackupMeta>(&bytes).map_err(|err| {
                ToolError::invalid(RESTORE_NAME, format!("invalid backup metadata: {err}"))
            })?),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
            Err(err) => return Err(ToolError::io(meta_path.display().to_string(), err)),
        };

        let target_relative = args
            .path
            .or_else(|| meta.as_ref().map(|meta| meta.path.clone()))
            .ok_or_else(|| {
                ToolError::invalid(
                    RESTORE_NAME,
                    "path is required when the backup has no metadata",
                )
            })?;
        let target = resolve_workspace_path(&ctx.workspace_root, &target_relative)?;

        // Without metadata, assume the backup contained previous content.
        let existed = meta.as_ref().is_none_or(|meta| meta.existed);
        let mut restored = false;
        let mut removed = false;
        let mut already = false;

        if existed {
            let backup_bytes = tokio::fs::read(&backup.absolute)
                .await
                .map_err(|err| ToolError::io(backup.relative.clone(), err))?;
            match tokio::fs::read(&target.absolute).await {
                Ok(current) if current == backup_bytes => already = true,
                Ok(_) => {
                    write_target(&target, &backup_bytes).await?;
                    restored = true;
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    write_target(&target, &backup_bytes).await?;
                    restored = true;
                }
                Err(err) => return Err(ToolError::io(target.relative.clone(), err)),
            }
        } else {
            match tokio::fs::remove_file(&target.absolute).await {
                Ok(()) => removed = true,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => already = true,
                Err(err) => return Err(ToolError::io(target.relative.clone(), err)),
            }
        }

        let content = if removed {
            format!("removed {} (file created by fs.write)", target.relative)
        } else if restored {
            format!("restored {} from {}", target.relative, backup.relative)
        } else {
            format!(
                "{} already matches backup {}",
                target.relative, backup.relative
            )
        };

        Ok(ToolStart::Completed(ToolOutput {
            content,
            metadata: json!({
                "path": target.relative,
                "backup_path": backup.relative,
                "existed": existed,
                "restored": restored,
                "removed": removed,
                "already": already,
            }),
            affected: Some(target.relative),
            preview: None,
            reversible: false,
            compensator: None,
            cost_micros: 0,
        }))
    }
}

async fn write_target(target: &WorkspacePath, bytes: &[u8]) -> Result<(), ToolError> {
    if let Some(parent) = target.absolute.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|err| ToolError::io(target.relative.clone(), err))?;
    }
    tokio::fs::write(&target.absolute, bytes)
        .await
        .map_err(|err| ToolError::io(target.relative.clone(), err))
}

// ---------------------------------------------------------------------------
// Preview rendering
// ---------------------------------------------------------------------------

fn diff_preview(path: &str, previous: Option<&[u8]>, new: &[u8]) -> String {
    let mut out = String::new();
    out.push_str("--- a/");
    out.push_str(path);
    out.push('\n');
    out.push_str("+++ b/");
    out.push_str(path);
    out.push('\n');

    let Some(previous) = previous else {
        out.push_str("@@ new file @@\n");
        let text = String::from_utf8_lossy(new);
        let mut remaining = MAX_DIFF_LINES;
        for line in text.lines() {
            if remaining == 0 {
                out.push_str("... diff truncated ...\n");
                break;
            }
            push_diff_line(&mut out, '+', line);
            remaining -= 1;
        }
        out.push_str(&format!("(+{} bytes)\n", new.len()));
        return out;
    };

    let (Ok(old), Ok(new)) = (std::str::from_utf8(previous), std::str::from_utf8(new)) else {
        return format!(
            "{out}@@ binary change: {} -> {} bytes @@\n",
            previous.len(),
            new.len()
        );
    };

    let old_lines: Vec<&str> = old.lines().collect();
    let new_lines: Vec<&str> = new.lines().collect();
    if old_lines == new_lines {
        out.push_str("@@ unchanged @@\n");
        return out;
    }

    let mut prefix = 0;
    while prefix < old_lines.len()
        && prefix < new_lines.len()
        && old_lines[prefix] == new_lines[prefix]
    {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < old_lines.len() - prefix
        && suffix < new_lines.len() - prefix
        && old_lines[old_lines.len() - 1 - suffix] == new_lines[new_lines.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let removed = &old_lines[prefix..old_lines.len() - suffix];
    let added = &new_lines[prefix..new_lines.len() - suffix];
    out.push_str(&format!(
        "@@ -{},{} +{},{} @@\n",
        prefix + 1,
        removed.len(),
        prefix + 1,
        added.len()
    ));

    let truncated = removed.len() + added.len() > MAX_DIFF_LINES;
    let mut remaining = MAX_DIFF_LINES;
    for line in removed {
        if remaining == 0 {
            break;
        }
        push_diff_line(&mut out, '-', line);
        remaining -= 1;
    }
    for line in added {
        if remaining == 0 {
            break;
        }
        push_diff_line(&mut out, '+', line);
        remaining -= 1;
    }
    if truncated {
        out.push_str("... diff truncated ...\n");
    }
    out
}

fn push_diff_line(out: &mut String, sign: char, line: &str) {
    out.push(sign);
    let end = line
        .char_indices()
        .nth(MAX_DIFF_LINE_CHARS)
        .map_or(line.len(), |(index, _)| index);
    out.push_str(&line[..end]);
    if end < line.len() {
        out.push_str("...");
    }
    out.push('\n');
}
