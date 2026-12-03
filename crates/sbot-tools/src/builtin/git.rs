//! Git tools confined to repositories inside the workspace.
//!
//! Risk map:
//! - `git.status` / `git.diff` / `git.log` / `git.show`: R0, read-only.
//! - `git.add`: R1, stages workspace paths; the index can be inspected with
//!   `git.status` (no reset tool is exposed).
//! - `git.commit`: R2, creates a repository history entry.
//!
//! Commands are executed as argv (never through a shell) with a scrubbed
//! environment, `GIT_TERMINAL_PROMPT=0`, a bounded runtime and capped output.
//! The user's git configuration is preserved so commit identity works. No tool
//! can push, force, checkout or reset.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;

use sbot_domain::RiskLevel;

use super::{millis, parse_args, truncate_utf8};
use crate::context::ToolContext;
use crate::error::ToolError;
use crate::path::resolve_workspace_path;
use crate::tool::Tool;
use crate::types::{ToolOutput, ToolStart};

const GIT_TIMEOUT: Duration = Duration::from_secs(30);
const COMMIT_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_OUTPUT_BYTES: usize = 256 * 1024;
const MAX_STREAM_BYTES: usize = 256 * 1024;
const MAX_ERROR_BYTES: usize = 8 * 1024;
const MAX_COMMIT_MESSAGE_BYTES: usize = 10_000;
const DEFAULT_LOG_LIMIT: u32 = 20;
const MAX_LOG_LIMIT: u32 = 1_000;
const DEFAULT_REV: &str = "HEAD";
const TRUNCATION_MARKER: &str = "\n[output truncated]\n";
const LOG_PRETTY: &str = "--pretty=format:%H%x09%an%x09%aI%x09%s";

const STATUS_NAME: &str = "git.status";
const DIFF_NAME: &str = "git.diff";
const LOG_NAME: &str = "git.log";
const SHOW_NAME: &str = "git.show";
const ADD_NAME: &str = "git.add";
const COMMIT_NAME: &str = "git.commit";

// ---------------------------------------------------------------------------
// Argument types
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct RepoArgs {
    #[serde(default)]
    repo: Option<String>,
}

#[derive(Debug, Deserialize)]
struct DiffArgs {
    #[serde(default)]
    repo: Option<String>,
    #[serde(default)]
    staged: bool,
    #[serde(default)]
    path: Option<String>,
}

#[derive(Debug, Deserialize)]
struct LogArgs {
    #[serde(default)]
    repo: Option<String>,
    #[serde(default)]
    limit: Option<u32>,
    #[serde(default)]
    path: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ShowArgs {
    #[serde(default)]
    repo: Option<String>,
    #[serde(default = "default_rev")]
    rev: String,
}

fn default_rev() -> String {
    DEFAULT_REV.to_owned()
}

#[derive(Debug, Deserialize)]
struct AddArgs {
    #[serde(default)]
    repo: Option<String>,
    paths: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct CommitArgs {
    #[serde(default)]
    repo: Option<String>,
    message: String,
    #[serde(default)]
    paths: Option<Vec<String>>,
    #[serde(default)]
    all: bool,
}

// ---------------------------------------------------------------------------
// Repository resolution
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct Repo {
    /// Canonical work-tree root (git `--show-toplevel`), always inside the
    /// workspace.
    absolute: PathBuf,
    /// Workspace-relative repository root; `.` when it is the workspace.
    relative: String,
}

/// Resolve `repo` inside the workspace and prove it is a git work tree whose
/// root does not escape the workspace.
async fn resolve_repo(
    ctx: &ToolContext,
    tool: &str,
    repo: Option<&str>,
) -> Result<Repo, ToolError> {
    let requested = repo.unwrap_or(".");
    let ws = resolve_workspace_path(&ctx.workspace_root, requested)?;
    let metadata = tokio::fs::metadata(&ws.absolute).await.map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            ToolError::NotFound(ws.relative.clone())
        } else {
            ToolError::io(ws.relative.clone(), err)
        }
    })?;
    if !metadata.is_dir() {
        return Err(ToolError::invalid(
            tool,
            format!("repository path is not a directory: {}", ws.relative),
        ));
    }

    let timeout = GIT_TIMEOUT.min(ctx.timeout);
    let inside = run_git(
        ctx,
        tool,
        &ws.absolute,
        &["rev-parse", "--is-inside-work-tree"],
        timeout,
    )
    .await?;
    if !inside.status.success() {
        let detail = redact_secrets(&String::from_utf8_lossy(&inside.stderr));
        return Err(ToolError::invalid(
            tool,
            format!("not a git repository at {}: {}", ws.relative, detail.trim()),
        ));
    }
    if String::from_utf8_lossy(&inside.stdout).trim() != "true" {
        return Err(ToolError::invalid(
            tool,
            format!("not a git work tree: {}", ws.relative),
        ));
    }

    let top = run_git(
        ctx,
        tool,
        &ws.absolute,
        &["rev-parse", "--show-toplevel"],
        timeout,
    )
    .await?;
    ensure_success(tool, &top)?;
    let toplevel_text = String::from_utf8_lossy(&top.stdout);
    let toplevel = PathBuf::from(toplevel_text.trim());
    if !toplevel.is_absolute() {
        return Err(ToolError::Internal(format!(
            "{tool}: git returned a non-absolute toplevel: {}",
            toplevel.display()
        )));
    }
    let canonical = std::fs::canonicalize(&toplevel)
        .map_err(|err| ToolError::io(toplevel.display().to_string(), err))?;
    if !canonical.starts_with(&ctx.workspace_root) {
        return Err(ToolError::PathOutsideWorkspace {
            path: toplevel.display().to_string(),
        });
    }
    let relative = canonical.strip_prefix(&ctx.workspace_root).map_err(|_| {
        ToolError::PathOutsideWorkspace {
            path: canonical.display().to_string(),
        }
    })?;
    let relative = if relative.as_os_str().is_empty() {
        ".".to_owned()
    } else {
        relative.to_string_lossy().replace('\\', "/")
    };

    Ok(Repo {
        absolute: canonical,
        relative,
    })
}

/// Resolve a workspace-relative path and translate it to a path relative to
/// the repository root. Escapes are rejected by `resolve_workspace_path`.
fn resolve_repo_path(
    ctx: &ToolContext,
    repo: &Repo,
    tool: &str,
    input: &str,
) -> Result<String, ToolError> {
    if input.is_empty() {
        return Err(ToolError::invalid(tool, "path must not be empty"));
    }
    let ws = resolve_workspace_path(&ctx.workspace_root, input)?;
    strip_repo_prefix(repo, tool, &ws.absolute, input)
}

/// Like [`resolve_repo_path`], but also rejects absolute paths: `git.add`
/// accepts only workspace-relative paths.
fn resolve_add_path(
    ctx: &ToolContext,
    repo: &Repo,
    tool: &str,
    input: &str,
) -> Result<String, ToolError> {
    if input.is_empty() {
        return Err(ToolError::invalid(tool, "paths must not be empty"));
    }
    if Path::new(input).is_absolute() {
        return Err(ToolError::invalid(
            tool,
            format!("paths must be workspace-relative: {input}"),
        ));
    }
    resolve_repo_path(ctx, repo, tool, input)
}

fn strip_repo_prefix(
    repo: &Repo,
    tool: &str,
    absolute: &Path,
    original: &str,
) -> Result<String, ToolError> {
    let relative = absolute
        .strip_prefix(&repo.absolute)
        .map_err(|_| ToolError::invalid(tool, format!("path is outside repository: {original}")))?;
    if relative.as_os_str().is_empty() {
        Ok(".".to_owned())
    } else {
        Ok(relative.to_string_lossy().replace('\\', "/"))
    }
}

// ---------------------------------------------------------------------------
// git.status
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Clone, Copy)]
pub struct GitStatusTool;

impl GitStatusTool {
    pub const fn new() -> Self {
        Self
    }
}

#[async_trait::async_trait]
impl Tool for GitStatusTool {
    fn name(&self) -> &str {
        STATUS_NAME
    }

    fn description(&self) -> &str {
        "Show the current branch and porcelain status entries of a git repository inside the workspace."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "repo": {
                    "type": "string",
                    "description": "Workspace-relative repository path; defaults to the workspace root."
                }
            },
            "additionalProperties": false
        })
    }

    fn risk(&self, _args: &Value) -> RiskLevel {
        RiskLevel::R0
    }

    async fn start(&self, ctx: ToolContext, args: Value) -> Result<ToolStart, ToolError> {
        let args: RepoArgs = parse_args(STATUS_NAME, args)?;
        let repo = resolve_repo(&ctx, STATUS_NAME, args.repo.as_deref()).await?;
        let run = run_git(
            &ctx,
            STATUS_NAME,
            &repo.absolute,
            &["status", "--porcelain=v1", "-b"],
            GIT_TIMEOUT.min(ctx.timeout),
        )
        .await?;
        ensure_success(STATUS_NAME, &run)?;

        let text = String::from_utf8_lossy(&run.stdout);
        let summary = parse_status(&text, run.stdout_truncated);
        let body = json!({
            "branch": &summary.branch,
            "detached": summary.detached,
            "entries": &summary.entries,
        });
        let (content, capped) = cap_json(&body);
        let truncated = run.stdout_truncated || capped;

        Ok(completed(
            content,
            json!({
                "repo": repo.relative,
                "branch": &summary.branch,
                "detached": summary.detached,
                "count": summary.count,
                "clean": summary.count == 0,
                "exit_code": run.status.code(),
                "truncated": truncated,
                "duration_ms": run.duration_ms,
            }),
        ))
    }
}

#[derive(Debug)]
struct StatusSummary {
    branch: Option<String>,
    detached: bool,
    entries: Vec<Value>,
    count: usize,
}

fn parse_status(text: &str, truncated: bool) -> StatusSummary {
    let mut lines: Vec<&str> = text.lines().collect();
    // A capped stream may end mid-line; drop the incomplete tail.
    if truncated && !text.ends_with('\n') {
        lines.pop();
    }

    let mut branch = None;
    let mut detached = false;
    let mut entries = Vec::new();
    for line in lines {
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("## ") {
            let (name, is_detached) = parse_branch(rest);
            branch = name;
            detached = is_detached;
            continue;
        }
        if let Some(entry) = parse_status_entry(line) {
            entries.push(entry);
        }
    }

    let count = entries.len();
    StatusSummary {
        branch,
        detached,
        entries,
        count,
    }
}

fn parse_branch(rest: &str) -> (Option<String>, bool) {
    let rest = rest.trim();
    if rest.is_empty() {
        return (None, false);
    }
    if rest.starts_with("HEAD (no branch)") {
        return (None, true);
    }
    if let Some(name) = rest.strip_prefix("No commits yet on ") {
        return (Some(name.to_owned()), false);
    }
    let name = rest
        .split("...")
        .next()
        .unwrap_or(rest)
        .split_whitespace()
        .next()
        .unwrap_or(rest);
    (Some(name.to_owned()), false)
}

fn parse_status_entry(line: &str) -> Option<Value> {
    let x = line.get(0..1)?;
    let y = line.get(1..2)?;
    let path_part = line.get(3..)?;
    let (path, orig_path) = match path_part.split_once(" -> ") {
        Some((old, new)) => (new, Some(old)),
        None => (path_part, None),
    };
    let status = match format!("{x}{y}").as_str() {
        "??" => "untracked".to_owned(),
        "!!" => "ignored".to_owned(),
        code => code.trim().to_owned(),
    };
    Some(json!({
        "x": x,
        "y": y,
        "status": status,
        "path": path,
        "orig_path": orig_path,
    }))
}

// ---------------------------------------------------------------------------
// git.diff
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Clone, Copy)]
pub struct GitDiffTool;

impl GitDiffTool {
    pub const fn new() -> Self {
        Self
    }
}

#[async_trait::async_trait]
impl Tool for GitDiffTool {
    fn name(&self) -> &str {
        DIFF_NAME
    }

    fn description(&self) -> &str {
        "Show a color-free unified diff of working-tree or staged changes, optionally limited to one path."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "repo": {
                    "type": "string",
                    "description": "Workspace-relative repository path; defaults to the workspace root."
                },
                "staged": {
                    "type": "boolean",
                    "description": "Show staged changes (git diff --cached) instead of unstaged changes.",
                    "default": false
                },
                "path": {
                    "type": "string",
                    "description": "Optional workspace-relative path to limit the diff to."
                }
            },
            "additionalProperties": false
        })
    }

    fn risk(&self, _args: &Value) -> RiskLevel {
        RiskLevel::R0
    }

    async fn start(&self, ctx: ToolContext, args: Value) -> Result<ToolStart, ToolError> {
        let args: DiffArgs = parse_args(DIFF_NAME, args)?;
        let repo = resolve_repo(&ctx, DIFF_NAME, args.repo.as_deref()).await?;

        let mut argv: Vec<String> = vec!["diff".to_owned(), "--no-color".to_owned()];
        if args.staged {
            argv.push("--cached".to_owned());
        }
        let pathspec = match args.path.as_deref() {
            Some(path) => Some(resolve_repo_path(&ctx, &repo, DIFF_NAME, path)?),
            None => None,
        };
        if let Some(pathspec) = &pathspec {
            argv.push("--".to_owned());
            argv.push(pathspec.clone());
        }

        let run = run_git(
            &ctx,
            DIFF_NAME,
            &repo.absolute,
            &argv,
            GIT_TIMEOUT.min(ctx.timeout),
        )
        .await?;
        ensure_success(DIFF_NAME, &run)?;
        let (content, truncated) = capped_stdout(&run);
        let bytes = run.stdout.len();

        Ok(completed(
            content,
            json!({
                "repo": repo.relative,
                "staged": args.staged,
                "path": pathspec,
                "bytes": bytes,
                "exit_code": run.status.code(),
                "truncated": truncated,
                "duration_ms": run.duration_ms,
            }),
        ))
    }
}

// ---------------------------------------------------------------------------
// git.log
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Clone, Copy)]
pub struct GitLogTool;

impl GitLogTool {
    pub const fn new() -> Self {
        Self
    }
}

#[async_trait::async_trait]
impl Tool for GitLogTool {
    fn name(&self) -> &str {
        LOG_NAME
    }

    fn description(&self) -> &str {
        "List recent commits (hash, author, ISO date, subject), optionally limited to one path."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "repo": {
                    "type": "string",
                    "description": "Workspace-relative repository path; defaults to the workspace root."
                },
                "limit": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": MAX_LOG_LIMIT,
                    "default": DEFAULT_LOG_LIMIT,
                    "description": "Maximum number of commits to return (default 20)."
                },
                "path": {
                    "type": "string",
                    "description": "Optional workspace-relative path to limit history to."
                }
            },
            "additionalProperties": false
        })
    }

    fn risk(&self, _args: &Value) -> RiskLevel {
        RiskLevel::R0
    }

    async fn start(&self, ctx: ToolContext, args: Value) -> Result<ToolStart, ToolError> {
        let args: LogArgs = parse_args(LOG_NAME, args)?;
        let limit = args.limit.unwrap_or(DEFAULT_LOG_LIMIT);
        if limit == 0 || limit > MAX_LOG_LIMIT {
            return Err(ToolError::invalid(
                LOG_NAME,
                format!("limit must be between 1 and {MAX_LOG_LIMIT}"),
            ));
        }
        let repo = resolve_repo(&ctx, LOG_NAME, args.repo.as_deref()).await?;

        let mut argv: Vec<String> = vec![
            "log".to_owned(),
            "--no-color".to_owned(),
            "--date=iso-strict".to_owned(),
            LOG_PRETTY.to_owned(),
            "-n".to_owned(),
            limit.to_string(),
        ];
        let pathspec = match args.path.as_deref() {
            Some(path) => Some(resolve_repo_path(&ctx, &repo, LOG_NAME, path)?),
            None => None,
        };
        if let Some(pathspec) = &pathspec {
            argv.push("--".to_owned());
            argv.push(pathspec.clone());
        }

        let run = run_git(
            &ctx,
            LOG_NAME,
            &repo.absolute,
            &argv,
            GIT_TIMEOUT.min(ctx.timeout),
        )
        .await?;
        ensure_success(LOG_NAME, &run)?;

        let text = String::from_utf8_lossy(&run.stdout);
        let mut lines: Vec<&str> = text.lines().filter(|line| !line.is_empty()).collect();
        if run.stdout_truncated && !text.ends_with('\n') {
            lines.pop();
        }
        let entries: Vec<Value> = lines.into_iter().map(parse_log_entry).collect();
        let count = entries.len();
        let body = json!({ "entries": entries });
        let (content, capped) = cap_json(&body);
        let truncated = run.stdout_truncated || capped;

        Ok(completed(
            content,
            json!({
                "repo": repo.relative,
                "limit": limit,
                "path": pathspec,
                "count": count,
                "exit_code": run.status.code(),
                "truncated": truncated,
                "duration_ms": run.duration_ms,
            }),
        ))
    }
}

fn parse_log_entry(line: &str) -> Value {
    let mut fields = line.splitn(4, '\t');
    let hash = fields.next().unwrap_or_default();
    let author = fields.next().unwrap_or_default();
    let date = fields.next().unwrap_or_default();
    let subject = fields.next().unwrap_or_default();
    json!({
        "hash": hash,
        "author": author,
        "date": date,
        "subject": subject,
    })
}

// ---------------------------------------------------------------------------
// git.show
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Clone, Copy)]
pub struct GitShowTool;

impl GitShowTool {
    pub const fn new() -> Self {
        Self
    }
}

#[async_trait::async_trait]
impl Tool for GitShowTool {
    fn name(&self) -> &str {
        SHOW_NAME
    }

    fn description(&self) -> &str {
        "Show a commit's one-line header, diffstat and patch for a revision (default HEAD)."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "repo": {
                    "type": "string",
                    "description": "Workspace-relative repository path; defaults to the workspace root."
                },
                "rev": {
                    "type": "string",
                    "description": "Commit-ish to show; must not start with '-'.",
                    "default": DEFAULT_REV
                }
            },
            "additionalProperties": false
        })
    }

    fn risk(&self, _args: &Value) -> RiskLevel {
        RiskLevel::R0
    }

    async fn start(&self, ctx: ToolContext, args: Value) -> Result<ToolStart, ToolError> {
        let args: ShowArgs = parse_args(SHOW_NAME, args)?;
        let rev = args.rev.trim();
        if rev.is_empty() {
            return Err(ToolError::invalid(SHOW_NAME, "rev must not be empty"));
        }
        if rev.starts_with('-') {
            return Err(ToolError::invalid(SHOW_NAME, "rev must not start with '-'"));
        }
        if rev.contains('\0') {
            return Err(ToolError::invalid(SHOW_NAME, "rev must not contain NUL"));
        }
        let repo = resolve_repo(&ctx, SHOW_NAME, args.repo.as_deref()).await?;

        let run = run_git(
            &ctx,
            SHOW_NAME,
            &repo.absolute,
            &["show", "--no-color", "--stat", "--oneline", rev],
            GIT_TIMEOUT.min(ctx.timeout),
        )
        .await?;
        ensure_success(SHOW_NAME, &run)?;
        let (content, truncated) = capped_stdout(&run);
        let bytes = run.stdout.len();

        Ok(completed(
            content,
            json!({
                "repo": repo.relative,
                "rev": rev,
                "bytes": bytes,
                "exit_code": run.status.code(),
                "truncated": truncated,
                "duration_ms": run.duration_ms,
            }),
        ))
    }
}

// ---------------------------------------------------------------------------
// git.add
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Clone, Copy)]
pub struct GitAddTool;

impl GitAddTool {
    pub const fn new() -> Self {
        Self
    }
}

#[async_trait::async_trait]
impl Tool for GitAddTool {
    fn name(&self) -> &str {
        ADD_NAME
    }

    fn description(&self) -> &str {
        "Stage workspace-relative paths in a repository, then return the resulting status."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "repo": {
                    "type": "string",
                    "description": "Workspace-relative repository path; defaults to the workspace root."
                },
                "paths": {
                    "type": "array",
                    "minItems": 1,
                    "items": { "type": "string" },
                    "description": "Workspace-relative paths to stage; '.' stages the repository root."
                }
            },
            "required": ["paths"],
            "additionalProperties": false
        })
    }

    fn risk(&self, _args: &Value) -> RiskLevel {
        RiskLevel::R1
    }

    async fn start(&self, ctx: ToolContext, args: Value) -> Result<ToolStart, ToolError> {
        let args: AddArgs = parse_args(ADD_NAME, args)?;
        if args.paths.is_empty() {
            return Err(ToolError::invalid(
                ADD_NAME,
                "paths must contain at least one entry",
            ));
        }
        let repo = resolve_repo(&ctx, ADD_NAME, args.repo.as_deref()).await?;

        let mut pathspecs = Vec::with_capacity(args.paths.len());
        for path in &args.paths {
            pathspecs.push(resolve_add_path(&ctx, &repo, ADD_NAME, path)?);
        }

        let mut argv: Vec<String> = vec!["add".to_owned(), "--".to_owned()];
        argv.extend(pathspecs.iter().cloned());
        let run = run_git(
            &ctx,
            ADD_NAME,
            &repo.absolute,
            &argv,
            GIT_TIMEOUT.min(ctx.timeout),
        )
        .await?;
        ensure_success(ADD_NAME, &run)?;

        let status = run_git(
            &ctx,
            ADD_NAME,
            &repo.absolute,
            &["status", "--porcelain=v1", "-b"],
            GIT_TIMEOUT.min(ctx.timeout),
        )
        .await?;
        ensure_success(ADD_NAME, &status)?;
        let text = String::from_utf8_lossy(&status.stdout);
        let summary = parse_status(&text, status.stdout_truncated);
        let body = json!({
            "branch": &summary.branch,
            "detached": summary.detached,
            "entries": &summary.entries,
        });
        let (content, capped) = cap_json(&body);
        let truncated = status.stdout_truncated || capped;

        Ok(completed(
            content,
            json!({
                "repo": repo.relative,
                "paths": args.paths,
                "repo_paths": pathspecs,
                "count": summary.count,
                "exit_code": run.status.code(),
                "truncated": truncated,
                "duration_ms": run.duration_ms,
            }),
        ))
    }
}

// ---------------------------------------------------------------------------
// git.commit
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Clone, Copy)]
pub struct GitCommitTool;

impl GitCommitTool {
    pub const fn new() -> Self {
        Self
    }
}

#[async_trait::async_trait]
impl Tool for GitCommitTool {
    fn name(&self) -> &str {
        COMMIT_NAME
    }

    fn description(&self) -> &str {
        "Stage paths (or all changes), create a commit, and return the commit hash and subject. Requires configured git user.name/user.email."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "repo": {
                    "type": "string",
                    "description": "Workspace-relative repository path; defaults to the workspace root."
                },
                "message": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": MAX_COMMIT_MESSAGE_BYTES,
                    "description": "Commit message (1..10000 bytes)."
                },
                "paths": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Optional workspace-relative paths to stage before committing."
                },
                "all": {
                    "type": "boolean",
                    "default": false,
                    "description": "Stage all changes (git add -A) before committing."
                }
            },
            "required": ["message"],
            "additionalProperties": false
        })
    }

    fn risk(&self, _args: &Value) -> RiskLevel {
        RiskLevel::R2
    }

    async fn start(&self, ctx: ToolContext, args: Value) -> Result<ToolStart, ToolError> {
        let args: CommitArgs = parse_args(COMMIT_NAME, args)?;
        if args.message.trim().is_empty() {
            return Err(ToolError::invalid(COMMIT_NAME, "message must not be empty"));
        }
        if args.message.len() > MAX_COMMIT_MESSAGE_BYTES {
            return Err(ToolError::invalid(
                COMMIT_NAME,
                format!("message must be at most {MAX_COMMIT_MESSAGE_BYTES} bytes"),
            ));
        }
        if args.message.contains('\0') {
            return Err(ToolError::invalid(
                COMMIT_NAME,
                "message must not contain NUL",
            ));
        }

        let repo = resolve_repo(&ctx, COMMIT_NAME, args.repo.as_deref()).await?;
        let timeout = GIT_TIMEOUT.min(ctx.timeout);

        let mut staged_paths = Vec::new();
        if args.all {
            let run = run_git(&ctx, COMMIT_NAME, &repo.absolute, &["add", "-A"], timeout).await?;
            ensure_success(COMMIT_NAME, &run)?;
        } else if let Some(paths) = args.paths.as_ref().filter(|paths| !paths.is_empty()) {
            for path in paths {
                staged_paths.push(resolve_add_path(&ctx, &repo, COMMIT_NAME, path)?);
            }
            let mut argv: Vec<String> = vec!["add".to_owned(), "--".to_owned()];
            argv.extend(staged_paths.iter().cloned());
            let run = run_git(&ctx, COMMIT_NAME, &repo.absolute, &argv, timeout).await?;
            ensure_success(COMMIT_NAME, &run)?;
        }

        let commit = run_git(
            &ctx,
            COMMIT_NAME,
            &repo.absolute,
            &["commit", "-m", args.message.as_str()],
            COMMIT_TIMEOUT.min(ctx.timeout),
        )
        .await?;
        ensure_success(COMMIT_NAME, &commit)?;

        let hash = run_git(
            &ctx,
            COMMIT_NAME,
            &repo.absolute,
            &["rev-parse", "HEAD"],
            timeout,
        )
        .await?;
        ensure_success(COMMIT_NAME, &hash)?;
        let hash = String::from_utf8_lossy(&hash.stdout).trim().to_owned();
        if hash.is_empty() {
            return Err(ToolError::Internal(format!(
                "{COMMIT_NAME}: git rev-parse HEAD returned no hash"
            )));
        }

        let summary = run_git(
            &ctx,
            COMMIT_NAME,
            &repo.absolute,
            &["log", "-1", "--pretty=format:%h%x09%s", "HEAD"],
            timeout,
        )
        .await?;
        ensure_success(COMMIT_NAME, &summary)?;
        let summary_text = String::from_utf8_lossy(&summary.stdout);
        let (short_hash, subject) = summary_text
            .trim_end()
            .split_once('\t')
            .unwrap_or((summary_text.trim(), ""));
        let short_hash = short_hash.to_owned();
        let subject = subject.to_owned();

        let body = json!({
            "hash": hash,
            "short_hash": short_hash,
            "summary": subject,
            "repo": repo.relative,
            "all": args.all,
            "paths": staged_paths,
        });
        let (content, capped) = cap_json(&body);

        Ok(ToolStart::Completed(ToolOutput {
            content,
            metadata: json!({
                "repo": repo.relative,
                "hash": hash,
                "short_hash": short_hash,
                "summary": subject,
                "all": args.all,
                "paths": staged_paths,
                "truncated": capped,
                "exit_code": commit.status.code(),
                "duration_ms": commit.duration_ms,
            }),
            affected: Some(repo.relative),
            preview: None,
            reversible: false,
            compensator: None,
            cost_micros: 0,
        }))
    }
}

// ---------------------------------------------------------------------------
// Process execution
// ---------------------------------------------------------------------------

struct GitRun {
    status: ExitStatus,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    stdout_truncated: bool,
    stderr_truncated: bool,
    duration_ms: u64,
}

/// Run `git` with `args` in `cwd` using a scrubbed environment. Arguments are
/// passed as argv, never through a shell.
async fn run_git<S: AsRef<OsStr>>(
    ctx: &ToolContext,
    tool: &str,
    cwd: &Path,
    args: &[S],
    timeout: Duration,
) -> Result<GitRun, ToolError> {
    let mut command = Command::new("git");
    command
        .args(args.iter().map(|arg| arg.as_ref()))
        .current_dir(cwd)
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    command.env(
        "PATH",
        std::env::var_os("PATH").unwrap_or_else(|| "/usr/local/bin:/usr/bin:/bin".into()),
    );
    if let Some(home) = std::env::var_os("HOME") {
        command.env("HOME", home);
    }
    command.env(
        "LANG",
        std::env::var_os("LANG").unwrap_or_else(|| "C.UTF-8".into()),
    );
    // Never prompt for credentials and never spawn a pager. User git config is
    // kept so commit identity can be resolved.
    command.env("GIT_TERMINAL_PROMPT", "0");
    command.env("GIT_PAGER", "cat");
    command.env("PAGER", "cat");

    let started = Instant::now();
    let mut child = command
        .spawn()
        .map_err(|err| ToolError::Spawn(format!("{tool}: {err}")))?;
    let stdout_task = tokio::spawn(read_capped(child.stdout.take(), MAX_STREAM_BYTES));
    let stderr_task = tokio::spawn(read_capped(child.stderr.take(), MAX_STREAM_BYTES));

    let outcome = {
        let wait = child.wait();
        tokio::pin!(wait);
        tokio::select! {
            biased;
            _ = ctx.cancel.cancelled() => WaitOutcome::Cancelled,
            result = tokio::time::timeout(timeout, &mut wait) => match result {
                Ok(Ok(status)) => WaitOutcome::Exited(status),
                Ok(Err(err)) => WaitOutcome::Failed(err),
                Err(_) => WaitOutcome::TimedOut,
            },
        }
    };

    match outcome {
        WaitOutcome::Exited(status) => {
            let (stdout, stdout_truncated) = join_output(stdout_task).await;
            let (stderr, stderr_truncated) = join_output(stderr_task).await;
            Ok(GitRun {
                status,
                stdout,
                stderr,
                stdout_truncated,
                stderr_truncated,
                duration_ms: millis(started.elapsed()),
            })
        }
        WaitOutcome::TimedOut => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            let _ = join_output(stdout_task).await;
            let _ = join_output(stderr_task).await;
            Err(ToolError::Timeout {
                tool: tool.to_owned(),
                timeout_ms: millis(timeout),
            })
        }
        WaitOutcome::Cancelled => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            let _ = join_output(stdout_task).await;
            let _ = join_output(stderr_task).await;
            Err(ToolError::Cancelled {
                tool: tool.to_owned(),
            })
        }
        WaitOutcome::Failed(err) => {
            let _ = child.kill().await;
            let _ = join_output(stdout_task).await;
            let _ = join_output(stderr_task).await;
            Err(ToolError::io(tool, err))
        }
    }
}

enum WaitOutcome {
    Exited(ExitStatus),
    TimedOut,
    Cancelled,
    Failed(std::io::Error),
}

async fn join_output(task: tokio::task::JoinHandle<(Vec<u8>, bool)>) -> (Vec<u8>, bool) {
    task.await.unwrap_or_else(|_| (Vec::new(), true))
}

async fn read_capped<R: AsyncRead + Unpin>(reader: Option<R>, limit: usize) -> (Vec<u8>, bool) {
    let Some(mut reader) = reader else {
        return (Vec::new(), false);
    };
    let mut collected = Vec::new();
    let mut truncated = false;
    let mut chunk = [0u8; 8192];
    loop {
        match reader.read(&mut chunk).await {
            Ok(0) => break,
            Ok(read) => {
                let remaining = limit.saturating_sub(collected.len());
                if read > remaining {
                    collected.extend_from_slice(&chunk[..remaining]);
                    truncated = true;
                    break;
                }
                collected.extend_from_slice(&chunk[..read]);
            }
            Err(_) => {
                truncated = true;
                break;
            }
        }
    }
    (collected, truncated)
}

fn ensure_success(tool: &str, run: &GitRun) -> Result<(), ToolError> {
    if run.status.success() {
        Ok(())
    } else {
        Err(command_failed(tool, run))
    }
}

fn command_failed(tool: &str, run: &GitRun) -> ToolError {
    let stderr = String::from_utf8_lossy(&run.stderr);
    let stdout = String::from_utf8_lossy(&run.stdout);
    let mut detail = if stderr.trim().is_empty() {
        stdout.into_owned()
    } else {
        stderr.into_owned()
    };
    if run.stdout_truncated || run.stderr_truncated {
        detail.push_str("\n[output truncated]");
    }
    let detail = redact_secrets(&detail);
    let (detail, _) = truncate_utf8(&detail, MAX_ERROR_BYTES);
    let status = match run.status.code() {
        Some(code) => format!("code {code}"),
        None => "a signal".to_owned(),
    };
    ToolError::invalid(tool, format!("git exited with {status}: {}", detail.trim()))
}

/// Best-effort redaction of credential-like values before they reach the model
/// or logs. Commit hashes and ordinary paths are left untouched.
fn redact_secrets(text: &str) -> String {
    let mut out = Vec::new();
    let mut redact_next = false;
    for word in text.split_whitespace() {
        if redact_next {
            out.push("[redacted]".to_owned());
            redact_next = false;
            continue;
        }
        let lower = word.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "authorization:" | "authorization" | "bearer" | "basic"
        ) {
            out.push(word.to_owned());
            redact_next = true;
            continue;
        }
        out.push(redact_word(word));
    }
    out.join(" ")
}

fn redact_word(word: &str) -> String {
    const TOKEN_MARKERS: [&str; 15] = [
        "ghp_",
        "gho_",
        "ghu_",
        "ghs_",
        "ghr_",
        "github_pat_",
        "glpat-",
        "xoxa-",
        "xoxb-",
        "xoxp-",
        "npm_",
        "sk-",
        "akia",
        "aiza",
        "asia",
    ];
    let lower = word.to_ascii_lowercase();
    if TOKEN_MARKERS.iter().any(|marker| lower.contains(marker)) {
        return "[redacted]".to_owned();
    }

    for key in [
        "access_token=",
        "refresh_token=",
        "token=",
        "password=",
        "passwd=",
        "secret=",
    ] {
        if let Some(index) = lower.find(key) {
            let value_start = index + key.len();
            let value_end = word[value_start..]
                .find('&')
                .map_or(word.len(), |offset| value_start + offset);
            if value_start < value_end {
                return format!("{}[redacted]{}", &word[..value_start], &word[value_end..]);
            }
        }
    }

    // `https://user:token@host/...` -> `https://[redacted]@host/...`.
    if let Some(scheme_end) = word.find("://") {
        let after = &word[scheme_end + 3..];
        if let Some(at) = after.find('@')
            && after[..at].contains(':')
        {
            return format!("{}://[redacted]@{}", &word[..scheme_end], &after[at + 1..]);
        }
    }

    word.to_owned()
}

// ---------------------------------------------------------------------------
// Output helpers
// ---------------------------------------------------------------------------

fn completed(content: String, metadata: Value) -> ToolStart {
    ToolStart::Completed(ToolOutput {
        content,
        metadata,
        affected: None,
        preview: None,
        reversible: false,
        compensator: None,
        cost_micros: 0,
    })
}

fn cap_json(value: &Value) -> (String, bool) {
    let content = serde_json::to_string_pretty(value).unwrap_or_else(|_| "{}".to_owned());
    cap_content(content)
}

fn cap_content(content: String) -> (String, bool) {
    if content.len() <= MAX_OUTPUT_BYTES {
        return (content, false);
    }
    let (kept, _) = truncate_utf8(
        &content,
        MAX_OUTPUT_BYTES.saturating_sub(TRUNCATION_MARKER.len()),
    );
    (format!("{kept}{TRUNCATION_MARKER}"), true)
}

fn capped_stdout(run: &GitRun) -> (String, bool) {
    let text = String::from_utf8_lossy(&run.stdout);
    let (kept, cut) = truncate_utf8(
        &text,
        MAX_OUTPUT_BYTES.saturating_sub(TRUNCATION_MARKER.len()),
    );
    let truncated = run.stdout_truncated || cut;
    if truncated {
        (format!("{kept}{TRUNCATION_MARKER}"), true)
    } else {
        (kept.to_owned(), false)
    }
}
