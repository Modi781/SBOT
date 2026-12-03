//! `pty.exec`: one-shot command execution attached to a pseudo-terminal.
//!
//! The command runs under the system `script(1)` utility, which allocates a
//! PTY, so programs that change behaviour on a TTY (progress bars, prompts,
//! pagers, `isatty` checks) see a terminal. This is deliberately a *one-shot*
//! PTY: stdin is written up front and closed, output is captured until the
//! command exits, and there is no interactive resize/resume API in M1.
//!
//! Platform invocation (argv only, never concatenated into a larger shell
//! string; the user command is always a single argv element):
//! - Linux: `script -q -e -c <command> /dev/null`
//! - macOS: `/usr/bin/script -q /dev/null /bin/sh -c <command>`
//! - Windows / other: [`ToolError::Unsupported`]; interactive ConPTY is not
//!   implemented in M1 and no unsandboxed PTY library is used.
//!
//! Confinement is identical to `shell.exec`: the process runs with a scrubbed
//! environment (`PATH`, `HOME`, `LANG`, `TERM=xterm-256color`, `NO_COLOR`,
//! plus `COLUMNS`/`LINES` hints), cwd = workspace root, the same
//! [`Sandbox`] Landlock/Seatbelt/`rlimit` configuration, a 256 KiB per-stream
//! capture cap, and a timeout that kills `script`. Because Landlock otherwise
//! denies PTY allocation, the effective policy additionally grants the
//! existing device nodes `/dev/ptmx`, `/dev/pts`, `/dev/tty` and `/dev/null`
//! (reported in sandbox metadata as `pty_device_roots`); workspace and temp
//! roots are unchanged.
//!
//! Stdin: when `input` is supplied it is written to a private `0600` temp file,
//! that file is added to the sandbox read roots, and the command's stdin is
//! redirected from it (`< file`). BSD `script(1)` does not forward piped stdin,
//! so file redirection makes delivery deterministic on both Linux and macOS;
//! the file is deleted when the invocation finishes. The user command is
//! passed to `sh -c` as a single value (via a fixed wrapper using environment
//! variables), never concatenated into wrapper text. With `input`, stdin is
//! not a TTY.
//!
//! Output handling: NUL bytes are dropped, CRLF is normalized to LF, remaining
//! carriage returns, ANSI escape sequences, and macOS `script(1)`'s
//! `^D`/backspace startup artifact are stripped so the model sees plain text.
//! `rows`/`cols` are best-effort metadata (`script(1)` has no portable resize
//! option); they are also exported as `LINES`/`COLUMNS`.
//!
//! Risk: base **R2** (arbitrary command with workspace side effects); escalated
//! to **R3** by the same deterministic classifier used by `shell.exec`.

use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};

use sbot_domain::RiskLevel;

use super::parse_args;
use super::shell::classify_shell_command;
#[cfg(unix)]
use super::{millis, truncate_utf8};
use crate::context::ToolContext;
use crate::error::ToolError;
use crate::tool::Tool;
#[cfg(unix)]
use crate::types::ToolOutput;
use crate::types::ToolStart;

#[cfg(unix)]
use std::ffi::OsString;
#[cfg(unix)]
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::process::Stdio;
#[cfg(unix)]
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(unix)]
use std::time::Instant;

#[cfg(unix)]
use tokio::io::{AsyncRead, AsyncReadExt};
#[cfg(unix)]
use tokio::process::Command;

#[cfg(unix)]
use crate::sandbox::{Sandbox, SandboxMetadata, SandboxPolicy};

pub const NAME: &str = "pty.exec";
/// Default per-command timeout when `timeout_secs` is omitted.
pub const DEFAULT_TIMEOUT_SECS: u64 = 60;
/// Upper bound accepted for `timeout_secs`.
pub const MAX_TIMEOUT_SECS: u64 = 600;
/// Maximum command length in UTF-8 bytes.
pub const MAX_COMMAND_BYTES: usize = 64 * 1024;
/// Maximum stdin payload in UTF-8 bytes.
pub const MAX_INPUT_BYTES: usize = 1024 * 1024;
/// Maximum accepted value for `rows` and `cols`.
pub const MAX_DIMENSION: u64 = 1000;
/// Terminal size reported when the caller does not specify one.
pub const DEFAULT_ROWS: u64 = 24;
pub const DEFAULT_COLS: u64 = 80;
/// Per-stream capture cap held in memory while draining the PTY.
#[cfg_attr(not(unix), allow(dead_code))]
pub const MAX_STREAM_BYTES: usize = 256 * 1024;
/// Model-facing content cap after sanitization.
#[cfg_attr(not(unix), allow(dead_code))]
pub const MAX_OUTPUT_BYTES: usize = 256 * 1024;

/// Environment variables carrying the command and temp stdin path to the
/// fixed wrapper shell used when `input` is supplied.
#[cfg(unix)]
const PTY_COMMAND_ENV: &str = "SBOT_PTY_COMMAND";
#[cfg(unix)]
const PTY_STDIN_ENV: &str = "SBOT_PTY_STDIN";
/// Fixed wrapper used when stdin is redirected from a file. The user command
/// arrives as an environment value expanded as one quoted word (never
/// concatenated into this text); the env vars are unset before the inner shell
/// starts so the command sees the same scrubbed environment as `shell.exec`.
#[cfg(unix)]
const PTY_STDIN_WRAPPER: &str = "cmd=$SBOT_PTY_COMMAND; stdin=$SBOT_PTY_STDIN; \
     unset SBOT_PTY_COMMAND SBOT_PTY_STDIN; exec /bin/sh -c \"$cmd\" < \"$stdin\"";

#[cfg(unix)]
static STDIN_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Default, Clone, Copy)]
pub struct PtyExecTool;

impl PtyExecTool {
    pub const fn new() -> Self {
        Self
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PtyArgs {
    command: String,
    #[serde(default)]
    timeout_secs: Option<u64>,
    #[serde(default)]
    input: Option<String>,
    #[serde(default)]
    rows: Option<u64>,
    #[serde(default)]
    cols: Option<u64>,
}

// Fields are resolved on every platform for identical validation, but only
// the Unix PTY runner consumes them.
#[derive(Debug, Clone, Copy)]
struct Plan {
    timeout: Duration,
    rows: u64,
    cols: u64,
}

#[async_trait::async_trait]
impl Tool for PtyExecTool {
    fn name(&self) -> &str {
        NAME
    }

    fn description(&self) -> &str {
        "Run one command attached to a pseudo-terminal (PTY) with a scrubbed environment. Writes optional stdin up front, captures output, and reports the exit code. Unix only."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "command": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": MAX_COMMAND_BYTES,
                    "description": "Command passed to `sh -c` under a `script(1)` PTY. Never concatenated into another shell string."
                },
                "timeout_secs": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": MAX_TIMEOUT_SECS,
                    "description": "Optional per-command timeout in seconds (default 60, max 600), capped by the context timeout."
                },
                "input": {
                    "type": "string",
                    "maxLength": MAX_INPUT_BYTES,
                    "description": "Optional stdin data, written to a private temp file and redirected into the command; stdin is not a TTY when set."
                },
                "rows": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": MAX_DIMENSION,
                    "description": "Best-effort terminal rows reported in metadata and exported as LINES."
                },
                "cols": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": MAX_DIMENSION,
                    "description": "Best-effort terminal columns reported in metadata and exported as COLUMNS."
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
            .unwrap_or_default();
        classify_shell_command(command)
    }

    async fn start(&self, ctx: ToolContext, args: Value) -> Result<ToolStart, ToolError> {
        let args: PtyArgs = parse_args(NAME, args)?;
        let plan = validate_request(&args, &ctx)?;

        #[cfg(not(unix))]
        {
            // Validation is shared across platforms; reading the resolved plan
            // keeps its fields live even though only the Unix runner uses them.
            let _ = (plan.timeout, plan.rows, plan.cols);
            Err(unsupported_pty())
        }
        #[cfg(unix)]
        {
            run_pty(ctx, args, plan).await
        }
    }
}

fn validate_request(args: &PtyArgs, ctx: &ToolContext) -> Result<Plan, ToolError> {
    if args.command.trim().is_empty() {
        return Err(ToolError::invalid(NAME, "command must not be empty"));
    }
    if args.command.len() > MAX_COMMAND_BYTES {
        return Err(ToolError::invalid(
            NAME,
            format!(
                "command is {} bytes; limit is {MAX_COMMAND_BYTES}",
                args.command.len()
            ),
        ));
    }
    if args.command.contains('\0') {
        return Err(ToolError::invalid(
            NAME,
            "command must not contain NUL bytes",
        ));
    }
    if let Some(input) = &args.input
        && input.len() > MAX_INPUT_BYTES
    {
        return Err(ToolError::invalid(
            NAME,
            format!("input is {} bytes; limit is {MAX_INPUT_BYTES}", input.len()),
        ));
    }

    let timeout = match args.timeout_secs {
        None => Duration::from_secs(DEFAULT_TIMEOUT_SECS),
        Some(0) => {
            return Err(ToolError::invalid(
                NAME,
                "timeout_secs must be between 1 and 600",
            ));
        }
        Some(secs) if secs > MAX_TIMEOUT_SECS => {
            return Err(ToolError::invalid(
                NAME,
                format!("timeout_secs must be at most {MAX_TIMEOUT_SECS}, got {secs}"),
            ));
        }
        Some(secs) => Duration::from_secs(secs),
    }
    .min(ctx.timeout);

    let rows = validate_dimension("rows", args.rows, DEFAULT_ROWS)?;
    let cols = validate_dimension("cols", args.cols, DEFAULT_COLS)?;

    Ok(Plan {
        timeout,
        rows,
        cols,
    })
}

fn validate_dimension(name: &str, value: Option<u64>, default: u64) -> Result<u64, ToolError> {
    match value {
        None => Ok(default),
        Some(value) if (1..=MAX_DIMENSION).contains(&value) => Ok(value),
        Some(value) => Err(ToolError::invalid(
            NAME,
            format!("{name} must be between 1 and {MAX_DIMENSION}, got {value}"),
        )),
    }
}

fn unsupported_pty() -> ToolError {
    #[cfg(not(unix))]
    let message =
        "one-shot PTY requires Unix script(1); interactive ConPTY is not implemented in M1";
    #[cfg(unix)]
    let message = "one-shot PTY requires Unix script(1), but `script` was not found on PATH";
    ToolError::Unsupported(message.to_owned())
}

/// Device nodes `/dev` required for PTY allocation and the `/dev/null`
/// typescript. Landlock otherwise confines the child to workspace/temp roots,
/// so `script(1)` fails with "failed to create pseudo-terminal". These entries
/// grant terminal/device access only; workspace data roots are unchanged.
#[cfg(unix)]
pub const PTY_DEVICE_ROOTS: &[&str] = &["/dev/ptmx", "/dev/pts", "/dev/tty", "/dev/null"];

/// Derive the sandbox policy used by a PTY invocation: the caller's policy
/// plus the PTY device nodes that exist on this system and the temp stdin file
/// (read-only) when one is used.
#[cfg(unix)]
fn pty_sandbox_policy(policy: &SandboxPolicy, stdin_path: Option<&Path>) -> SandboxPolicy {
    let mut policy = policy.clone();
    if let Some(path) = stdin_path
        && !policy.read_roots.iter().any(|root| root == path)
    {
        policy.read_roots.push(path.to_path_buf());
    }
    for root in PTY_DEVICE_ROOTS {
        let path = PathBuf::from(root);
        if !path.exists() {
            continue;
        }
        if !policy.read_roots.iter().any(|existing| existing == &path) {
            policy.read_roots.push(path.clone());
        }
        if !policy.write_roots.iter().any(|existing| existing == &path) {
            policy.write_roots.push(path);
        }
    }
    policy
}

/// Private stdin file for one invocation. The file is `0600`, created with
/// `create_new` (no symlink following), and removed on drop, including timeout,
/// cancellation and spawn-failure paths.
#[cfg(unix)]
struct StdinFile {
    path: PathBuf,
}

#[cfg(unix)]
impl StdinFile {
    fn create(ctx: &ToolContext, input: &str) -> Result<Self, ToolError> {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;

        let sequence = STDIN_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("sbot-pty-{}-{sequence}.stdin", ctx.run_id.as_str()));
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .map_err(|err| ToolError::io(path.display().to_string(), err))?;
        file.write_all(input.as_bytes())
            .map_err(|err| ToolError::io(path.display().to_string(), err))?;
        file.flush()
            .map_err(|err| ToolError::io(path.display().to_string(), err))?;
        Ok(Self { path })
    }
}

#[cfg(unix)]
impl Drop for StdinFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(unix)]
async fn run_pty(ctx: ToolContext, args: PtyArgs, plan: Plan) -> Result<ToolStart, ToolError> {
    // Create stdin before building the sandbox so the temp file can be added to
    // the sandbox read roots. The guard deletes it on every return path.
    let stdin_file = args
        .input
        .as_deref()
        .map(|input| StdinFile::create(&ctx, input))
        .transpose()?;
    let stdin_path = stdin_file.as_ref().map(|file| file.path.as_path());

    let sandbox = Sandbox::build(
        pty_sandbox_policy(&ctx.sandbox, stdin_path),
        &ctx.workspace_root,
    );
    if let Some(err) = sandbox.policy_error() {
        return Err(ToolError::invalid(
            NAME,
            format!("sandbox policy invalid: {err}"),
        ));
    }
    let mut sandbox_meta = sandbox.metadata();
    let sandboxed = sandbox.enabled();
    let script = find_script_program()?;

    let mut command = build_command(&ctx, &args, &plan, &script, &sandbox, sandboxed, stdin_path);
    if sandboxed {
        sandbox
            .configure_std(command.as_std_mut())
            .map_err(|err| ToolError::Internal(format!("{NAME}: sandbox setup failed: {err}")))?;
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
            build_command(&ctx, &args, &plan, &script, &sandbox, false, stdin_path)
                .spawn()
                .map_err(|err| ToolError::Spawn(format!("{NAME}: {err}")))?
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(unsupported_pty());
        }
        Err(err) => return Err(ToolError::Spawn(format!("{NAME}: {err}"))),
    };

    let stdout_task = tokio::spawn(read_capped(child.stdout.take(), MAX_STREAM_BYTES));
    let stderr_task = tokio::spawn(read_capped(child.stderr.take(), MAX_STREAM_BYTES));

    let outcome = {
        let wait = child.wait();
        tokio::pin!(wait);
        tokio::select! {
            biased;
            _ = ctx.cancel.cancelled() => WaitOutcome::Cancelled,
            result = tokio::time::timeout(plan.timeout, &mut wait) => match result {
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
                status,
                stdout,
                stderr,
                started.elapsed(),
                plan,
                sandbox_meta,
                args.input.as_ref().map_or(0, String::len),
            )))
        }
        WaitOutcome::TimedOut => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            let _ = join_output(stdout_task).await;
            let _ = join_output(stderr_task).await;
            Err(ToolError::Timeout {
                tool: NAME.to_owned(),
                timeout_ms: millis(plan.timeout),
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

#[cfg(unix)]
enum WaitOutcome {
    Exited(std::process::ExitStatus),
    TimedOut,
    Cancelled,
    Failed(std::io::Error),
}

/// Locate the platform `script(1)`. macOS prefers the system copy; Linux uses
/// `PATH` with a `/usr/bin/script` fallback so a scrubbed `PATH` still works.
#[cfg(unix)]
fn find_script_program() -> Result<PathBuf, ToolError> {
    #[cfg(target_os = "macos")]
    {
        let system = Path::new("/usr/bin/script");
        if is_executable(system) {
            return Ok(system.to_path_buf());
        }
    }
    if let Some(found) = find_program("script") {
        return Ok(found);
    }
    #[cfg(not(target_os = "macos"))]
    {
        let system = Path::new("/usr/bin/script");
        if is_executable(system) {
            return Ok(system.to_path_buf());
        }
    }
    Err(unsupported_pty())
}

/// Build the `script(1)` invocation, optionally wrapped by the platform
/// sandbox. The user command is always one argv element (or one environment
/// value expanded as a single word when stdin redirection is in use).
#[cfg(unix)]
fn build_command(
    ctx: &ToolContext,
    args: &PtyArgs,
    plan: &Plan,
    script: &Path,
    sandbox: &Sandbox,
    with_sandbox: bool,
    stdin_path: Option<&Path>,
) -> Command {
    // When stdin comes from a file, use a fixed wrapper that reads the command
    // and path from environment variables and redirects the inner shell's stdin
    // (`< "$SBOT_PTY_STDIN"`). The user command is never spliced into the
    // wrapper text, preserving argv-only semantics.
    let command_arg = if stdin_path.is_some() {
        OsString::from(PTY_STDIN_WRAPPER)
    } else {
        OsString::from(&args.command)
    };

    // `script -c` runs the command through `sh -c`; macOS script(1) takes the
    // command as positional arguments after the typescript file instead.
    #[cfg(target_os = "macos")]
    let argv: Vec<OsString> = vec![
        OsString::from("-q"),
        OsString::from("/dev/null"),
        OsString::from("/bin/sh"),
        OsString::from("-c"),
        command_arg,
    ];
    #[cfg(not(target_os = "macos"))]
    let argv: Vec<OsString> = vec![
        OsString::from("-q"),
        OsString::from("-e"),
        OsString::from("-c"),
        command_arg,
        OsString::from("/dev/null"),
    ];

    let (program, argv) = if with_sandbox {
        sandbox.wrap_invocation(script.as_os_str().to_owned(), argv)
    } else {
        (script.as_os_str().to_owned(), argv)
    };

    let mut command = Command::new(program);
    command
        .args(argv)
        .current_dir(&ctx.workspace_root)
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
    command.env("TERM", "xterm-256color");
    command.env("NO_COLOR", "1");
    command.env("LINES", plan.rows.to_string());
    command.env("COLUMNS", plan.cols.to_string());
    if let Some(path) = stdin_path {
        command.env(PTY_COMMAND_ENV, &args.command);
        command.env(PTY_STDIN_ENV, path.as_os_str());
    }
    command
}

#[cfg(unix)]
fn find_program(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let candidate = dir.join(name);
        if is_executable(&candidate) {
            return Some(candidate);
        }
    }
    None
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;

    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
}

#[cfg(unix)]
async fn join_output(task: tokio::task::JoinHandle<(Vec<u8>, bool)>) -> (Vec<u8>, bool) {
    task.await.unwrap_or_else(|_| (Vec::new(), true))
}

/// Read until EOF while retaining at most `limit` bytes. Draining past the cap
/// keeps the child from blocking on a full pipe when output is large.
#[cfg(unix)]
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
                if collected.len() >= limit {
                    truncated = true;
                    continue;
                }
                let keep = read.min(limit - collected.len());
                collected.extend_from_slice(&chunk[..keep]);
                if keep < read {
                    truncated = true;
                }
            }
            Err(_) => {
                truncated = true;
                break;
            }
        }
    }
    (collected, truncated)
}

#[cfg(unix)]
fn build_output(
    status: std::process::ExitStatus,
    stdout: (Vec<u8>, bool),
    stderr: (Vec<u8>, bool),
    elapsed: Duration,
    plan: Plan,
    sandbox_meta: SandboxMetadata,
    stdin_bytes: usize,
) -> ToolOutput {
    use std::os::unix::process::ExitStatusExt;

    let exit_code = status.code();
    let signal = status.signal();

    let mut body = sanitize_output(&stdout.0);
    let stderr_text = sanitize_output(&stderr.0);
    if !stderr_text.is_empty() {
        if !body.is_empty() && !body.ends_with('\n') {
            body.push('\n');
        }
        body.push_str("[stderr]\n");
        body.push_str(&stderr_text);
    }

    let (kept, content_cut) = truncate_utf8(&body, MAX_OUTPUT_BYTES);
    let content = kept.to_owned();
    let truncated = stdout.1 || stderr.1 || content_cut;

    // Report the PTY-specific device roots added to the caller's sandbox
    // policy so the widening is auditable.
    let mut sandbox_value = serde_json::to_value(&sandbox_meta).unwrap_or(Value::Null);
    if let Some(object) = sandbox_value.as_object_mut() {
        let device_roots: Vec<&str> = PTY_DEVICE_ROOTS
            .iter()
            .copied()
            .filter(|root| Path::new(root).exists())
            .collect();
        object.insert(
            "pty_device_roots".to_owned(),
            serde_json::to_value(device_roots).unwrap_or(Value::Null),
        );
    }

    ToolOutput {
        content,
        metadata: json!({
            "exit_code": exit_code,
            "signal": signal,
            "truncated": truncated,
            "backend": "script",
            "pty": true,
            "rows": plan.rows,
            "cols": plan.cols,
            "stdout_bytes": stdout.0.len(),
            "stderr_bytes": stderr.0.len(),
            "stdin_bytes": stdin_bytes,
            "duration_ms": millis(elapsed),
            "sandbox": sandbox_value,
        }),
        affected: None,
        preview: None,
        reversible: false,
        compensator: None,
        cost_micros: 0,
    }
}

/// Turn raw PTY bytes into model-facing text: drop NUL/EOT/backspace bytes,
/// normalize CRLF to LF, drop stray carriage returns, strip macOS `script(1)`'s
/// `^D`+backspace startup artifact and strip ANSI escape sequences.
#[cfg_attr(not(unix), allow(dead_code))]
fn sanitize_output(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let text = strip_caret_eot(&text);
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\0' | '\u{4}' | '\u{8}' => {}
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                    out.push('\n');
                }
            }
            '\u{1b}' | '\u{9b}' => strip_escape(ch, &mut chars),
            ch => out.push(ch),
        }
    }
    out
}

/// macOS `script(1)` echoes a literal `^D` followed by backspaces (`^D\b\b`)
/// while initializing the PTY. Remove that artifact, but keep a bare `^D` that
/// the command itself printed.
#[cfg_attr(not(unix), allow(dead_code))]
fn strip_caret_eot(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '^' && chars.peek() == Some(&'D') {
            let mut lookahead = chars.clone();
            lookahead.next();
            if lookahead.peek() == Some(&'\u{8}') {
                chars.next();
                while chars.peek() == Some(&'\u{8}') {
                    chars.next();
                }
                continue;
            }
        }
        out.push(ch);
    }
    out
}

#[cfg_attr(not(unix), allow(dead_code))]
fn strip_escape<I>(intro: char, chars: &mut std::iter::Peekable<I>)
where
    I: Iterator<Item = char>,
{
    // C1 CSI is already the introducer; ASCII ESC needs its next byte.
    if intro == '\u{1b}' {
        match chars.peek().copied() {
            Some('[') => {
                chars.next();
            }
            Some(']') => {
                chars.next();
                strip_osc(chars);
                return;
            }
            Some('(' | ')' | '#' | '%') => {
                // Charset/designator escape: ESC ( B and friends.
                chars.next();
                chars.next();
                return;
            }
            Some(_) => {
                // Two-byte escape such as ESC = or ESC >.
                chars.next();
                return;
            }
            None => return,
        }
    }

    // CSI: parameters/intermediates until a final byte in 0x40..=0x7e.
    for next in chars.by_ref() {
        if ('\u{40}'..='\u{7e}').contains(&next) {
            return;
        }
    }
}

#[cfg_attr(not(unix), allow(dead_code))]
fn strip_osc<I>(chars: &mut std::iter::Peekable<I>)
where
    I: Iterator<Item = char>,
{
    while let Some(next) = chars.next() {
        if next == '\u{7}' {
            return;
        }
        if next == '\u{1b}' {
            if chars.peek() == Some(&'\\') {
                chars.next();
            }
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_normalizes_crlf_and_strips_ansi() {
        let raw = b"plain\r\n\x1b[31mred\x1b[0m\rprogress\0tail\n";
        assert_eq!(sanitize_output(raw), "plain\nredprogresstail\n");
    }

    #[test]
    fn sanitize_strips_osc_titles() {
        let raw = b"\x1b]0;title\x07visible\n";
        assert_eq!(sanitize_output(raw), "visible\n");
    }

    #[test]
    fn sanitize_strips_macos_eot_backspace_artifacts() {
        // BSD script(1) emits a literal caret EOT plus backspaces at startup.
        assert_eq!(sanitize_output(b"^D\x08\x08hi\n"), "hi\n");
        // The raw control-byte spelling (EOT + backspaces) is also removed.
        assert_eq!(sanitize_output(b"\x04\x08\x08hi\n"), "hi\n");
        // Standalone backspaces and a bare ^D in real output are not corrupted.
        assert_eq!(sanitize_output(b"a\x08b ^D\n"), "ab ^D\n");
    }

    #[test]
    fn dimensions_are_validated() {
        assert_eq!(validate_dimension("rows", None, 24).unwrap(), 24);
        assert_eq!(validate_dimension("rows", Some(1), 24).unwrap(), 1);
        assert_eq!(validate_dimension("rows", Some(1000), 24).unwrap(), 1000);
        assert!(validate_dimension("rows", Some(0), 24).is_err());
        assert!(validate_dimension("cols", Some(1001), 80).is_err());
    }

    #[test]
    fn risk_comes_from_shell_classification() {
        assert_eq!(
            PtyExecTool.risk(&json!({ "command": "echo hi" })),
            RiskLevel::R2
        );
        assert_eq!(
            PtyExecTool.risk(&json!({ "command": "rm -rf build" })),
            RiskLevel::R3
        );
    }
}
