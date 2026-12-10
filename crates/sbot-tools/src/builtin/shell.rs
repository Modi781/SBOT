//! `shell.exec`: scrubbed-environment command execution with timeout, output
//! caps, cancellation and deterministic risk classification.
//!
//! Risk classification (documented, deterministic):
//! - Base risk is **R2** because arbitrary commands can modify the workspace.
//! - **R0** for a narrow read-only git inspection grammar (`git status`,
//!   `git diff`, `git log`, `git show`) without shell operators, quoting
//!   tricks, `-C`/`--git-dir`, config overrides or external diff/textconv
//!   options. Environment overrides and backgrounding force R2.
//! - Escalated to **R3** when the command matches any destructive pattern:
//!   `rm -rf` (recursive + force in any flag spelling), `sudo`, `mkfs*`,
//!   `dd if=`, `git push --force`/`-f`, `curl|wget ... | sh` (and bash/zsh/
//!   dash/ksh), `chmod 777`, `shutdown`, `reboot` (plus `poweroff`/`halt`).
//!   Matching is case-insensitive on a lightly tokenized form: quotes,
//!   backticks, parentheses and `;`/`&` separators are treated as whitespace,
//!   so trivial shell quoting does not hide a pattern.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::process::ExitStatus;
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::{Child, Command};

use sbot_domain::RiskLevel;

use super::{millis, parse_args, truncate_utf8};
use crate::context::ToolContext;
use crate::error::ToolError;
use crate::sandbox::{Sandbox, SandboxMetadata};
use crate::tool::Tool;
use crate::types::{ToolHandle, ToolOutput, ToolStart};

const NAME: &str = "shell.exec";
/// Combined stdout+stderr content cap returned to the model.
const MAX_OUTPUT_BYTES: usize = 256 * 1024;
/// Bytes reserved for the truncation marker and exit-code trailer.
const TRAILER_RESERVE: usize = 64;
/// Per-stream cap held in memory while draining pipes.
const MAX_STREAM_BYTES: usize = 256 * 1024;

#[derive(Debug, Default, Clone, Copy)]
pub struct ShellExecTool;

impl ShellExecTool {
    pub const fn new() -> Self {
        Self
    }
}

#[derive(Debug, Deserialize)]
struct ShellArgs {
    #[serde(alias = "cmd")]
    command: String,
    #[serde(default)]
    env: BTreeMap<String, String>,
    #[serde(default)]
    timeout_ms: Option<u64>,
    /// Return a `Started` handle immediately and report completion later.
    #[serde(default)]
    background: bool,
}

#[async_trait::async_trait]
impl Tool for ShellExecTool {
    fn name(&self) -> &str {
        NAME
    }

    fn description(&self) -> &str {
        "Run a shell command in the workspace with a scrubbed environment. Returns output, exit code and truncation metadata."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "command": {
                    "type": "string",
                    "description": "Command passed to `sh -c` (or `cmd /C` on Windows)."
                },
                "env": {
                    "type": "object",
                    "additionalProperties": { "type": "string" },
                    "description": "Extra environment variables; the inherited environment is scrubbed to PATH/HOME/LANG."
                },
                "timeout_ms": {
                    "type": "integer",
                    "minimum": 1,
                    "description": "Optional per-command timeout, capped by the context timeout."
                },
                "background": {
                    "type": "boolean",
                    "description": "Return immediately with a handle and deliver completion as a later tool event. Use tool.status/tool.stop to manage it."
                }
            },
            "required": ["command"],
            "additionalProperties": false
        })
    }

    fn risk(&self, args: &Value) -> RiskLevel {
        let command = args
            .get("command")
            .and_then(Value::as_str)
            .or_else(|| args.get("cmd").and_then(Value::as_str))
            .unwrap_or_default();
        let risk = classify_shell_command(command);
        if risk == RiskLevel::R0
            && (args
                .get("background")
                .and_then(Value::as_bool)
                .unwrap_or(false)
                || args
                    .get("env")
                    .and_then(Value::as_object)
                    .is_some_and(|env| !env.is_empty()))
        {
            // A read-only command with environment overrides or backgrounding
            // is no longer a plain inspection.
            return RiskLevel::R2;
        }
        risk
    }

    async fn start(&self, ctx: ToolContext, args: Value) -> Result<ToolStart, ToolError> {
        let args: ShellArgs = parse_args(NAME, args)?;
        let timeout = args
            .timeout_ms
            .map(Duration::from_millis)
            .unwrap_or(ctx.timeout)
            .min(ctx.timeout);
        validate_env(&args.env)?;

        let sandbox = Sandbox::build(ctx.sandbox.clone(), &ctx.workspace_root);
        if let Some(err) = sandbox.policy_error() {
            return Err(ToolError::invalid(
                NAME,
                format!("sandbox policy invalid: {err}"),
            ));
        }
        let mut sandbox_meta = sandbox.metadata();
        let sandboxed = sandbox.enabled();

        let mut command = build_command(&ctx, &args, &sandbox, sandboxed);
        if sandboxed {
            sandbox.configure_std(command.as_std_mut()).map_err(|err| {
                ToolError::Internal(format!("{NAME}: sandbox setup failed: {err}"))
            })?;
        }

        let started = Instant::now();
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(err)
                if sandboxed
                    && sandbox.uses_argv_wrapper()
                    && err.kind() == std::io::ErrorKind::NotFound =>
            {
                // macOS sandbox-exec disappeared between detection and spawn.
                // Fall back explicitly and record the reason in metadata.
                sandbox_meta.mark_fallback(format!(
                    "sandbox-exec could not be started ({err}); command ran without Seatbelt"
                ));
                build_command(&ctx, &args, &sandbox, false)
                    .spawn()
                    .map_err(|err| ToolError::Spawn(format!("{NAME}: {err}")))?
            }
            Err(err) => return Err(ToolError::Spawn(format!("{NAME}: {err}"))),
        };
        let stdout_task = tokio::spawn(read_capped(child.stdout.take(), MAX_STREAM_BYTES));
        let stderr_task = tokio::spawn(read_capped(child.stderr.take(), MAX_STREAM_BYTES));

        if args.background {
            let Some(reporter) = ctx.reporter.clone() else {
                let _ = child.kill().await;
                return Err(ToolError::invalid(
                    NAME,
                    "background execution requires an async tool runtime",
                ));
            };
            let cancel = tokio_util::sync::CancellationToken::new();
            let handle = ToolHandle::new(format!("tool_{}", ulid::Ulid::new()), cancel.clone());
            let eta_ms = millis(timeout);
            tokio::spawn(run_background(
                child,
                stdout_task,
                stderr_task,
                timeout,
                cancel,
                ctx,
                reporter,
                started,
                sandbox_meta,
            ));
            return Ok(ToolStart::Started { handle, eta_ms });
        }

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
                let stdout = join_output(stdout_task).await;
                let stderr = join_output(stderr_task).await;
                Ok(ToolStart::Completed(build_output(
                    &ctx,
                    status,
                    stdout,
                    stderr,
                    started.elapsed(),
                    sandbox_meta,
                )))
            }
            WaitOutcome::TimedOut => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                let _ = join_output(stdout_task).await;
                let _ = join_output(stderr_task).await;
                Err(ToolError::Timeout {
                    tool: NAME.to_owned(),
                    timeout_ms: millis(timeout),
                })
            }
            WaitOutcome::Cancelled => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                let _ = join_output(stdout_task).await;
                let _ = join_output(stderr_task).await;
                Err(ToolError::Cancelled {
                    tool: NAME.to_owned(),
                })
            }
            WaitOutcome::Failed(err) => {
                let _ = child.kill().await;
                let _ = join_output(stdout_task).await;
                let _ = join_output(stderr_task).await;
                Err(ToolError::io(NAME, err))
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_background(
    mut child: Child,
    stdout_task: tokio::task::JoinHandle<(Vec<u8>, bool)>,
    stderr_task: tokio::task::JoinHandle<(Vec<u8>, bool)>,
    timeout: Duration,
    cancel: tokio_util::sync::CancellationToken,
    ctx: ToolContext,
    reporter: crate::context::ToolReporter,
    started: Instant,
    sandbox_meta: SandboxMetadata,
) {
    let outcome = {
        let wait = child.wait();
        tokio::pin!(wait);
        tokio::select! {
            biased;
            _ = cancel.cancelled() => WaitOutcome::Cancelled,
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
            let stdout = join_output(stdout_task).await;
            let stderr = join_output(stderr_task).await;
            reporter.completed(build_output(
                &ctx,
                status,
                stdout,
                stderr,
                started.elapsed(),
                sandbox_meta,
            ));
        }
        WaitOutcome::TimedOut => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            let _ = join_output(stdout_task).await;
            let _ = join_output(stderr_task).await;
            reporter.failed(ToolError::Timeout {
                tool: NAME.to_owned(),
                timeout_ms: millis(timeout),
            });
        }
        WaitOutcome::Cancelled => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            let _ = join_output(stdout_task).await;
            let _ = join_output(stderr_task).await;
            reporter.failed(ToolError::Cancelled {
                tool: NAME.to_owned(),
            });
        }
        WaitOutcome::Failed(err) => {
            let _ = join_output(stdout_task).await;
            let _ = join_output(stderr_task).await;
            reporter.failed(ToolError::Spawn(format!(
                "{NAME}: background wait failed: {err}"
            )));
        }
    }
}

enum WaitOutcome {
    Exited(ExitStatus),
    TimedOut,
    Cancelled,
    Failed(std::io::Error),
}

fn validate_env(env: &BTreeMap<String, String>) -> Result<(), ToolError> {
    for (key, value) in env {
        if key.is_empty() || key.contains('=') || key.contains('\0') || value.contains('\0') {
            return Err(ToolError::invalid(
                NAME,
                format!("invalid environment entry: {key:?}"),
            ));
        }
    }
    Ok(())
}

/// Build the base `sh -c`/`cmd /C` invocation, optionally wrapped by the
/// platform sandbox. The command string is always a single argv element.
fn build_command(
    ctx: &ToolContext,
    args: &ShellArgs,
    sandbox: &Sandbox,
    with_sandbox: bool,
) -> Command {
    #[cfg(windows)]
    let (program, argv) = (
        OsString::from("cmd"),
        vec![OsString::from("/C"), OsString::from(&args.command)],
    );
    #[cfg(not(windows))]
    let (program, argv) = (
        OsString::from("sh"),
        vec![OsString::from("-c"), OsString::from(&args.command)],
    );
    let (program, argv) = if with_sandbox {
        sandbox.wrap_invocation(program, argv)
    } else {
        (program, argv)
    };

    let mut command = Command::new(program);
    command
        .args(argv)
        .current_dir(&ctx.workspace_root)
        .env_clear()
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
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
    for (key, value) in &args.env {
        command.env(key, value);
    }
    command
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

fn build_output(
    ctx: &ToolContext,
    status: ExitStatus,
    stdout: (Vec<u8>, bool),
    stderr: (Vec<u8>, bool),
    elapsed: Duration,
    sandbox_meta: SandboxMetadata,
) -> ToolOutput {
    let exit_code = status.code();
    #[cfg(unix)]
    let signal = {
        use std::os::unix::process::ExitStatusExt;
        status.signal()
    };
    #[cfg(not(unix))]
    let signal: Option<i32> = None;

    let stdout_text = String::from_utf8_lossy(&stdout.0);
    let stderr_text = String::from_utf8_lossy(&stderr.0);
    let mut stderr_block = String::new();
    if !stderr_text.is_empty() {
        stderr_block.push_str("[stderr]\n");
        stderr_block.push_str(&stderr_text);
    }

    // Reserve room for the truncation marker and exit-code trailer so the
    // returned content never exceeds MAX_OUTPUT_BYTES. When both streams are
    // present, stderr keeps its space so a non-zero exit always reports it.
    let budget = MAX_OUTPUT_BYTES.saturating_sub(TRAILER_RESERVE);
    let mut truncated = stdout.1 || stderr.1;
    let mut body = String::new();
    if stderr_block.is_empty() {
        let (stdout_kept, stdout_cut) = truncate_utf8(&stdout_text, budget);
        body.push_str(stdout_kept);
        truncated |= stdout_cut;
    } else {
        let (stderr_kept, stderr_cut) =
            truncate_utf8(&stderr_block, budget.min(stderr_block.len()));
        let stdout_budget = budget.saturating_sub(stderr_kept.len() + 1);
        let (stdout_kept, stdout_cut) = truncate_utf8(&stdout_text, stdout_budget);
        body.push_str(stdout_kept);
        if !body.is_empty() && !body.ends_with('\n') {
            body.push('\n');
        }
        body.push_str(stderr_kept);
        truncated |= stdout_cut || stderr_cut;
    }

    let mut content = body;
    if !content.is_empty() && !content.ends_with('\n') {
        content.push('\n');
    }
    if truncated {
        content.push_str("[output truncated]\n");
    }
    match exit_code {
        Some(code) => content.push_str(&format!("[exit_code: {code}]\n")),
        None => content.push_str("[exit_code: signal]\n"),
    }

    ToolOutput {
        content,
        metadata: json!({
            "exit_code": exit_code,
            "signal": signal,
            "cancelled": ctx.cancel.is_cancelled() || exit_code.is_none(),
            "timed_out": false,
            "stdout_bytes": stdout.0.len(),
            "stderr_bytes": stderr.0.len(),
            "stdout_truncated": stdout.1,
            "stderr_truncated": stderr.1,
            "truncated": truncated || stdout.1 || stderr.1,
            "duration_ms": millis(elapsed),
            "sandbox": serde_json::to_value(&sandbox_meta).unwrap_or(Value::Null),
        }),
        affected: None,
        preview: None,
        reversible: false,
        compensator: None,
        cost_micros: 0,
    }
}

/// Deterministic shell risk classification; see the module docs for rules.
pub fn classify_shell_command(command: &str) -> RiskLevel {
    if is_destructive_shell(command) {
        RiskLevel::R3
    } else if is_readonly_git_command(command) {
        RiskLevel::R0
    } else {
        RiskLevel::R2
    }
}

/// Whether the command is a single, plain read-only git inspection.
///
/// This intentionally accepts only a narrow grammar: no shell operators,
/// quotes, variable expansion, `-C`/`--git-dir`/`--work-tree` redirection or
/// options that can execute external diff/textconv programs. Anything else
/// stays R2 and needs approval.
fn is_readonly_git_command(command: &str) -> bool {
    let command = command.trim();
    if command.is_empty()
        || command.len() > 2_048
        || command.chars().any(|ch| {
            matches!(
                ch,
                '\'' | '"'
                    | '`'
                    | ';'
                    | '|'
                    | '&'
                    | '<'
                    | '>'
                    | '$'
                    | '('
                    | ')'
                    | '{'
                    | '}'
                    | '\\'
                    | '\n'
                    | '\r'
                    | '#'
            )
        })
    {
        return false;
    }
    let tokens = command.split_whitespace().collect::<Vec<_>>();
    if tokens.len() < 2 || tokens[0] != "git" {
        return false;
    }
    if !matches!(tokens[1], "status" | "diff" | "log" | "show") {
        return false;
    }
    const BLOCKED_FLAGS: [&str; 15] = [
        "--git-dir",
        "--work-tree",
        "--exec-path",
        "--config-env",
        "--config",
        "--no-index",
        "--output",
        "--ext-diff",
        "--textconv",
        "--open-files-in-pager",
        "--paginate",
        "--upload-pack",
        "--receive-pack",
        "--super-prefix",
        "--exec",
    ];
    !tokens.iter().skip(2).any(|token| {
        (token.starts_with("-c") || token.starts_with("-C")) && !token.starts_with("--")
            || BLOCKED_FLAGS.iter().any(|flag| {
                token
                    .strip_prefix(flag)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('='))
            })
    })
}

fn is_destructive_shell(command: &str) -> bool {
    let scan = normalize_for_scan(command);
    let tokens: Vec<&str> = scan.split_whitespace().collect();

    for (index, token) in tokens.iter().enumerate() {
        let word = command_word(token);

        if word == "sudo"
            || word == "shutdown"
            || word == "reboot"
            || word == "poweroff"
            || word == "halt"
            || word.starts_with("mkfs")
        {
            return true;
        }

        if word == "rm" && rm_is_recursive_force(&tokens, index) {
            return true;
        }

        if word == "chmod" && chmod_is_world_writable(&tokens, index) {
            return true;
        }
    }

    // `dd if=...` overwrites raw devices/files.
    let has_dd = tokens.iter().any(|token| command_word(token) == "dd");
    if has_dd
        && tokens
            .iter()
            .any(|token| clean_token(token).starts_with("if="))
    {
        return true;
    }

    // `git push --force` (or -f / --force-with-lease).
    let has_git = tokens.iter().any(|token| command_word(token) == "git");
    let has_push = tokens.iter().any(|token| command_word(token) == "push");
    if has_git
        && has_push
        && tokens.iter().any(|token| {
            let word = clean_token(token);
            word == "--force" || word == "-f" || word == "--force-with-lease"
        })
    {
        return true;
    }

    pipes_download_to_shell(&scan)
}

fn normalize_for_scan(command: &str) -> String {
    let mut out = String::with_capacity(command.len());
    for ch in command.chars() {
        match ch {
            '\'' | '"' | '`' | '(' | ')' | '{' | '}' | ';' | '&' | '\n' | '\r' | '\t' | '\\' => {
                out.push(' ');
            }
            _ => out.push(ch.to_ascii_lowercase()),
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn clean_token(token: &str) -> &str {
    token.trim_matches(|ch: char| {
        !ch.is_ascii_alphanumeric() && ch != '-' && ch != '_' && ch != '.' && ch != '='
    })
}

/// Like [`clean_token`], but also returns the last path component so commands
/// invoked as `/bin/rm` or `/usr/bin/sudo` are recognized.
fn command_word(token: &str) -> &str {
    let cleaned = clean_token(token);
    cleaned.rsplit('/').next().unwrap_or(cleaned)
}

fn rm_is_recursive_force(tokens: &[&str], index: usize) -> bool {
    let mut recursive = false;
    let mut force = false;
    for raw in &tokens[index + 1..] {
        let token = clean_token(raw);
        if token.is_empty() {
            continue;
        }
        if token == "--" {
            break;
        }
        if let Some(long) = token.strip_prefix("--") {
            if long == "recursive" {
                recursive = true;
            } else if long == "force" {
                force = true;
            }
            continue;
        }
        if let Some(flags) = token.strip_prefix('-').filter(|flags| !flags.is_empty()) {
            if flags.contains('r') {
                recursive = true;
            }
            if flags.contains('f') {
                force = true;
            }
            continue;
        }
        break;
    }
    recursive && force
}

fn chmod_is_world_writable(tokens: &[&str], index: usize) -> bool {
    for raw in &tokens[index + 1..] {
        let token = clean_token(raw);
        if token.is_empty() {
            continue;
        }
        if token.starts_with('-') {
            continue;
        }
        return token == "777" || token == "0777" || token == "a+rwx";
    }
    false
}

fn pipes_download_to_shell(scan: &str) -> bool {
    let has_downloader = scan
        .split_whitespace()
        .any(|token| matches!(command_word(token), "curl" | "wget" | "fetch"));
    if !has_downloader {
        return false;
    }
    // Inspect every command after a pipe so `curl url|sh` and
    // `curl url | /bin/sh` are both recognized.
    scan.split('|').skip(1).any(|segment| {
        segment.split_whitespace().next().is_some_and(|token| {
            ["sh", "bash", "zsh", "dash", "ksh"].contains(&command_word(token))
        })
    })
}
