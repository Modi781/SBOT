//! Device-local tools: OS clipboard access and screen capture.
//!
//! Risk map:
//! - `clipboard.read`: R0, read-only.
//! - `clipboard.write`: R1, modifies the user's clipboard.
//! - `screenshot.capture`: R1, writes a workspace PNG with an `fs.restore`
//!   backup.
//!
//! Backends are external commands discovered on `PATH` (never through a
//! shell). The commands are injectable through [`DeviceTools`] so tests and
//! headless CI do not need a display or a real clipboard. Auto-detection
//! prefers, in order:
//!
//! - clipboard read: `pbpaste` (macOS) / `Get-Clipboard -Raw` (Windows) /
//!   `wl-paste --no-newline` -> `xclip -selection clipboard -o` ->
//!   `xsel --clipboard --output` (Linux).
//! - clipboard write: `pbcopy` / `Set-Clipboard` / `wl-copy` ->
//!   `xclip -selection clipboard -i` -> `xsel --clipboard --input`.
//! - screenshot: `screencapture` (macOS) / PowerShell `CopyFromScreen`
//!   (Windows) / `grim` -> `gnome-screenshot` -> `import` (Linux).
//!
//! Safety:
//! - Clipboard text is passed to write backends on stdin, never in argv, and
//!   is redacted from command-failure messages.
//! - Clipboard content is never logged.
//! - Screenshot destinations must be workspace-relative `.png` paths; region
//!   and display values are validated before any user-controlled value is
//!   embedded into a backend command.
//! - Backend output is verified to be a PNG and the final file is written
//!   atomically after an undo backup is recorded.

use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use sbot_domain::RiskLevel;

use super::fs::write_backup;
use super::{millis, parse_args, sha256_hex, truncate_utf8};
use crate::context::ToolContext;
use crate::error::ToolError;
use crate::path::{WorkspacePath, resolve_workspace_path};
use crate::tool::Tool;
use crate::types::{ToolOutput, ToolStart};

/// Maximum clipboard payload in either direction (1 MiB, UTF-8 bytes).
pub const MAX_CLIPBOARD_BYTES: usize = 1024 * 1024;
/// Maximum captured PNG size (16 MiB).
pub const MAX_SCREENSHOT_BYTES: usize = 16 * 1024 * 1024;

const MAX_BACKUP_BYTES: u64 = 64 * 1024 * 1024;
const MAX_REGION_VALUE: i64 = 10_000;
const MAX_DISPLAY_VALUE: i64 = 65_535;
const MAX_STDERR_BYTES: usize = 8 * 1024;
const MAX_COMMAND_OUTPUT: usize = 64 * 1024;
const MAX_ERROR_CHARS: usize = 1024;
const RESTORE_TOOL: &str = "fs.restore";
const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

const CLIPBOARD_READ: &str = "clipboard.read";
const CLIPBOARD_WRITE: &str = "clipboard.write";
const SCREENSHOT_CAPTURE: &str = "screenshot.capture";

static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

// ---------------------------------------------------------------------------
// Injectable backends
// ---------------------------------------------------------------------------

/// An external command. Arguments are passed as argv, never through a shell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandSpec {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    /// Short backend name reported in metadata and errors.
    pub label: String,
}

impl CommandSpec {
    pub fn new(program: impl Into<PathBuf>) -> Self {
        let program = program.into();
        let label = program
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| program.display().to_string());
        Self {
            program,
            args: Vec::new(),
            label,
        }
    }

    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        self.label = label.into();
        self
    }

    pub fn arg(mut self, arg: impl Into<OsString>) -> Self {
        self.args.push(arg.into());
        self
    }

    pub fn args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<OsString>,
    {
        self.args.extend(args.into_iter().map(Into::into));
        self
    }
}

/// Result of a clipboard read backend.
#[derive(Debug, Clone, Default)]
pub struct ClipboardReadResult {
    pub bytes: Vec<u8>,
    /// True when the backend had to stop at [`MAX_CLIPBOARD_BYTES`].
    pub truncated: bool,
}

/// Clipboard backend used by `clipboard.read` and `clipboard.write`.
#[async_trait::async_trait]
pub trait ClipboardBackend: Send + Sync + fmt::Debug {
    fn read_label(&self) -> &str;
    fn write_label(&self) -> &str;
    async fn read(&self, ctx: &ToolContext) -> Result<ClipboardReadResult, ToolError>;
    async fn write(&self, ctx: &ToolContext, text: &str) -> Result<(), ToolError>;
}

/// Clipboard backend backed by two external commands (read/write).
#[derive(Debug, Clone)]
pub struct CommandClipboardBackend {
    read: CommandSpec,
    write: CommandSpec,
}

impl CommandClipboardBackend {
    pub fn new(read: CommandSpec, write: CommandSpec) -> Self {
        Self { read, write }
    }
}

#[async_trait::async_trait]
impl ClipboardBackend for CommandClipboardBackend {
    fn read_label(&self) -> &str {
        &self.read.label
    }

    fn write_label(&self) -> &str {
        &self.write.label
    }

    async fn read(&self, ctx: &ToolContext) -> Result<ClipboardReadResult, ToolError> {
        let run = run_command(ctx, CLIPBOARD_READ, &self.read, None, MAX_CLIPBOARD_BYTES).await?;
        ensure_success(CLIPBOARD_READ, &self.read.label, &run, None)?;
        Ok(ClipboardReadResult {
            bytes: run.stdout,
            truncated: run.stdout_truncated,
        })
    }

    async fn write(&self, ctx: &ToolContext, text: &str) -> Result<(), ToolError> {
        let run = run_command(
            ctx,
            CLIPBOARD_WRITE,
            &self.write,
            Some(text.as_bytes()),
            MAX_COMMAND_OUTPUT,
        )
        .await?;
        ensure_success(CLIPBOARD_WRITE, &self.write.label, &run, Some(text))
    }
}

/// A requested capture area in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaptureRegion {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// Screenshot backend used by `screenshot.capture`.
#[async_trait::async_trait]
pub trait ScreenshotBackend: Send + Sync + fmt::Debug {
    fn label(&self) -> &str;
    async fn capture(
        &self,
        ctx: &ToolContext,
        destination: &Path,
        region: Option<CaptureRegion>,
        display: Option<u32>,
    ) -> Result<(), ToolError>;
}

/// Screenshot backend backed by one command.
///
/// The destination path is appended as the last argument; callers that need
/// extra arguments place them before the destination.
#[derive(Debug, Clone)]
pub struct CommandScreenshotBackend {
    spec: CommandSpec,
}

impl CommandScreenshotBackend {
    pub fn new(spec: CommandSpec) -> Self {
        Self { spec }
    }
}

#[async_trait::async_trait]
impl ScreenshotBackend for CommandScreenshotBackend {
    fn label(&self) -> &str {
        &self.spec.label
    }

    async fn capture(
        &self,
        ctx: &ToolContext,
        destination: &Path,
        _region: Option<CaptureRegion>,
        _display: Option<u32>,
    ) -> Result<(), ToolError> {
        let mut spec = self.spec.clone();
        spec.args.push(destination.as_os_str().to_owned());
        let run = run_command(ctx, SCREENSHOT_CAPTURE, &spec, None, MAX_COMMAND_OUTPUT).await?;
        ensure_success(SCREENSHOT_CAPTURE, &spec.label, &run, None)
    }
}

/// Bundles the injectable device backends used by the three tools.
///
/// `DeviceTools::new()` auto-detects at call time; tests replace the backend
/// without touching `PATH`:
///
/// ```ignore
/// let tools = DeviceTools::new()
///     .with_clipboard_backend(Arc::new(CommandClipboardBackend::new(read, write)));
/// ```
#[derive(Clone, Default)]
pub struct DeviceTools {
    clipboard: BackendSlot<dyn ClipboardBackend>,
    screenshot: BackendSlot<dyn ScreenshotBackend>,
}

impl fmt::Debug for DeviceTools {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DeviceTools")
            .field("clipboard", &self.clipboard)
            .field("screenshot", &self.screenshot)
            .finish()
    }
}

impl DeviceTools {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_clipboard_backend(mut self, backend: Arc<dyn ClipboardBackend>) -> Self {
        self.clipboard = BackendSlot::Custom(backend);
        self
    }

    pub fn with_screenshot_backend(mut self, backend: Arc<dyn ScreenshotBackend>) -> Self {
        self.screenshot = BackendSlot::Custom(backend);
        self
    }

    /// Force "no clipboard backend" (useful for tests and degraded devices).
    pub fn without_clipboard_backend(mut self) -> Self {
        self.clipboard = BackendSlot::Missing;
        self
    }

    /// Force "no screenshot backend".
    pub fn without_screenshot_backend(mut self) -> Self {
        self.screenshot = BackendSlot::Missing;
        self
    }

    pub fn clipboard_read(&self) -> ClipboardReadTool {
        ClipboardReadTool {
            backend: self.clipboard.clone(),
        }
    }

    pub fn clipboard_write(&self) -> ClipboardWriteTool {
        ClipboardWriteTool {
            backend: self.clipboard.clone(),
        }
    }

    pub fn screenshot_capture(&self) -> ScreenshotCaptureTool {
        ScreenshotCaptureTool {
            backend: self.screenshot.clone(),
        }
    }
}

#[derive(Default)]
enum BackendSlot<T: ?Sized> {
    #[default]
    Auto,
    Custom(Arc<T>),
    Missing,
}

impl<T: ?Sized> Clone for BackendSlot<T> {
    fn clone(&self) -> Self {
        match self {
            Self::Auto => Self::Auto,
            Self::Custom(backend) => Self::Custom(Arc::clone(backend)),
            Self::Missing => Self::Missing,
        }
    }
}

impl<T: ?Sized> fmt::Debug for BackendSlot<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Auto => f.write_str("Auto"),
            Self::Custom(_) => f.write_str("Custom(..)"),
            Self::Missing => f.write_str("Missing"),
        }
    }
}

// ---------------------------------------------------------------------------
// clipboard.read
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct ClipboardReadTool {
    backend: BackendSlot<dyn ClipboardBackend>,
}

impl ClipboardReadTool {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_backend(backend: Arc<dyn ClipboardBackend>) -> Self {
        Self {
            backend: BackendSlot::Custom(backend),
        }
    }

    pub fn unavailable() -> Self {
        Self {
            backend: BackendSlot::Missing,
        }
    }

    fn resolve_backend(&self) -> Result<Arc<dyn ClipboardBackend>, ToolError> {
        match &self.backend {
            BackendSlot::Auto => detect_clipboard_backend(),
            BackendSlot::Custom(backend) => Ok(Arc::clone(backend)),
            BackendSlot::Missing => Err(unsupported_clipboard()),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ClipboardReadArgs {}

#[async_trait::async_trait]
impl Tool for ClipboardReadTool {
    fn name(&self) -> &str {
        CLIPBOARD_READ
    }

    fn description(&self) -> &str {
        "Read UTF-8 text from the OS clipboard (up to 1 MiB). Read-only."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {},
            "required": [],
            "additionalProperties": false
        })
    }

    fn risk(&self, _args: &Value) -> RiskLevel {
        RiskLevel::R0
    }

    async fn start(&self, ctx: ToolContext, args: Value) -> Result<ToolStart, ToolError> {
        let _: ClipboardReadArgs = parse_args(CLIPBOARD_READ, args)?;
        let backend = self.resolve_backend()?;
        let result = backend.read(&ctx).await?;

        let mut bytes = result.bytes;
        let mut truncated = result.truncated;
        if bytes.len() > MAX_CLIPBOARD_BYTES {
            bytes.truncate(MAX_CLIPBOARD_BYTES);
            truncated = true;
        }
        let length = bytes.len();
        let content = String::from_utf8_lossy(&bytes).into_owned();

        Ok(ToolStart::Completed(ToolOutput {
            content,
            metadata: json!({
                "length": length,
                "truncated": truncated,
                "backend": backend.read_label(),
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
// clipboard.write
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct ClipboardWriteTool {
    backend: BackendSlot<dyn ClipboardBackend>,
}

impl ClipboardWriteTool {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_backend(backend: Arc<dyn ClipboardBackend>) -> Self {
        Self {
            backend: BackendSlot::Custom(backend),
        }
    }

    pub fn unavailable() -> Self {
        Self {
            backend: BackendSlot::Missing,
        }
    }

    fn resolve_backend(&self) -> Result<Arc<dyn ClipboardBackend>, ToolError> {
        match &self.backend {
            BackendSlot::Auto => detect_clipboard_backend(),
            BackendSlot::Custom(backend) => Ok(Arc::clone(backend)),
            BackendSlot::Missing => Err(unsupported_clipboard()),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ClipboardWriteArgs {
    text: String,
}

#[async_trait::async_trait]
impl Tool for ClipboardWriteTool {
    fn name(&self) -> &str {
        CLIPBOARD_WRITE
    }

    fn description(&self) -> &str {
        "Copy UTF-8 text (up to 1 MiB) to the OS clipboard. The text is passed on stdin and never logged."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "text": {
                    "type": "string",
                    "maxLength": MAX_CLIPBOARD_BYTES,
                    "description": "Text to place on the clipboard (at most 1 MiB of UTF-8 bytes)."
                }
            },
            "required": ["text"],
            "additionalProperties": false
        })
    }

    fn risk(&self, _args: &Value) -> RiskLevel {
        RiskLevel::R1
    }

    async fn start(&self, ctx: ToolContext, args: Value) -> Result<ToolStart, ToolError> {
        let args: ClipboardWriteArgs = parse_args(CLIPBOARD_WRITE, args)?;
        if args.text.len() > MAX_CLIPBOARD_BYTES {
            return Err(ToolError::invalid(
                CLIPBOARD_WRITE,
                format!(
                    "text is {} bytes; limit is {MAX_CLIPBOARD_BYTES}",
                    args.text.len()
                ),
            ));
        }

        let backend = self.resolve_backend()?;
        backend.write(&ctx, &args.text).await?;

        Ok(ToolStart::Completed(ToolOutput {
            content: format!("copied {} bytes to the clipboard", args.text.len()),
            metadata: json!({
                "length": args.text.len(),
                "backend": backend.write_label(),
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
// screenshot.capture
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct ScreenshotCaptureTool {
    backend: BackendSlot<dyn ScreenshotBackend>,
}

impl ScreenshotCaptureTool {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_backend(backend: Arc<dyn ScreenshotBackend>) -> Self {
        Self {
            backend: BackendSlot::Custom(backend),
        }
    }

    pub fn unavailable() -> Self {
        Self {
            backend: BackendSlot::Missing,
        }
    }

    fn resolve_backend(&self) -> Result<Arc<dyn ScreenshotBackend>, ToolError> {
        match &self.backend {
            BackendSlot::Auto => detect_screenshot_backend(),
            BackendSlot::Custom(backend) => Ok(Arc::clone(backend)),
            BackendSlot::Missing => Err(unsupported_screenshot()),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RegionArgs {
    x: i64,
    y: i64,
    width: i64,
    height: i64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CaptureArgs {
    path: String,
    #[serde(default)]
    region: Option<RegionArgs>,
    #[serde(default)]
    display: Option<i64>,
}

#[async_trait::async_trait]
impl Tool for ScreenshotCaptureTool {
    fn name(&self) -> &str {
        SCREENSHOT_CAPTURE
    }

    fn description(&self) -> &str {
        "Capture the screen (or a region) to a workspace PNG, keeping an fs.restore backup for undo."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "Workspace-relative destination ending in .png; parent directories are created."
                },
                "region": {
                    "type": "object",
                    "description": "Optional capture rectangle in physical pixels.",
                    "properties": {
                        "x": { "type": "integer", "minimum": 0, "maximum": MAX_REGION_VALUE },
                        "y": { "type": "integer", "minimum": 0, "maximum": MAX_REGION_VALUE },
                        "width": { "type": "integer", "minimum": 1, "maximum": MAX_REGION_VALUE },
                        "height": { "type": "integer", "minimum": 1, "maximum": MAX_REGION_VALUE }
                    },
                    "required": ["x", "y", "width", "height"],
                    "additionalProperties": false
                },
                "display": {
                    "type": "integer",
                    "minimum": 0,
                    "maximum": MAX_DISPLAY_VALUE,
                    "description": "Display index, where the platform supports it (macOS -D)."
                }
            },
            "required": ["path"],
            "additionalProperties": false
        })
    }

    fn risk(&self, _args: &Value) -> RiskLevel {
        RiskLevel::R1
    }

    async fn start(&self, ctx: ToolContext, args: Value) -> Result<ToolStart, ToolError> {
        let args: CaptureArgs = parse_args(SCREENSHOT_CAPTURE, args)?;
        let target = resolve_workspace_path(&ctx.workspace_root, &args.path)?;
        ensure_png_path(&target)?;
        let region = args.region.map(validate_region).transpose()?;
        let display = validate_display(args.display)?;
        let backend = self.resolve_backend()?;

        let temp = temp_capture_path(&ctx);
        let result = match backend.capture(&ctx, &temp, region, display).await {
            Ok(()) => finish_capture(&ctx, &target, &temp, region, display, backend.label()).await,
            Err(err) => Err(err),
        };
        let _ = tokio::fs::remove_file(&temp).await;
        result.map(ToolStart::Completed)
    }
}

fn ensure_png_path(target: &WorkspacePath) -> Result<(), ToolError> {
    match target.absolute.extension().and_then(|ext| ext.to_str()) {
        Some(ext) if ext.eq_ignore_ascii_case("png") => Ok(()),
        _ => Err(ToolError::invalid(
            SCREENSHOT_CAPTURE,
            "path must end with .png",
        )),
    }
}

fn validate_region(region: RegionArgs) -> Result<CaptureRegion, ToolError> {
    let values = [
        ("x", region.x),
        ("y", region.y),
        ("width", region.width),
        ("height", region.height),
    ];
    for (name, value) in values {
        if value < 0 {
            return Err(ToolError::invalid(
                SCREENSHOT_CAPTURE,
                format!("region.{name} must be >= 0, got {value}"),
            ));
        }
        if value > MAX_REGION_VALUE {
            return Err(ToolError::invalid(
                SCREENSHOT_CAPTURE,
                format!("region.{name} must be <= {MAX_REGION_VALUE}, got {value}"),
            ));
        }
    }
    if region.width == 0 || region.height == 0 {
        return Err(ToolError::invalid(
            SCREENSHOT_CAPTURE,
            "region.width and region.height must be > 0",
        ));
    }
    Ok(CaptureRegion {
        x: region.x as u32,
        y: region.y as u32,
        width: region.width as u32,
        height: region.height as u32,
    })
}

fn validate_display(display: Option<i64>) -> Result<Option<u32>, ToolError> {
    match display {
        None => Ok(None),
        Some(value) if (0..=MAX_DISPLAY_VALUE).contains(&value) => Ok(Some(value as u32)),
        Some(value) => Err(ToolError::invalid(
            SCREENSHOT_CAPTURE,
            format!("display must be between 0 and {MAX_DISPLAY_VALUE}, got {value}"),
        )),
    }
}

fn temp_capture_path(ctx: &ToolContext) -> PathBuf {
    let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "sbot-screenshot-{}-{sequence}.png",
        ctx.run_id.as_str()
    ))
}

async fn finish_capture(
    ctx: &ToolContext,
    target: &WorkspacePath,
    temp: &Path,
    region: Option<CaptureRegion>,
    display: Option<u32>,
    backend: &str,
) -> Result<ToolOutput, ToolError> {
    let metadata = match tokio::fs::metadata(temp).await {
        Ok(metadata) => metadata,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(ToolError::Internal(format!(
                "{SCREENSHOT_CAPTURE}: backend produced no screenshot file"
            )));
        }
        Err(err) => return Err(ToolError::io(temp.display().to_string(), err)),
    };
    if !metadata.is_file() {
        return Err(ToolError::Internal(format!(
            "{SCREENSHOT_CAPTURE}: backend output is not a regular file"
        )));
    }
    if metadata.len() > MAX_SCREENSHOT_BYTES as u64 {
        return Err(ToolError::invalid(
            SCREENSHOT_CAPTURE,
            format!(
                "screenshot is {} bytes; limit is {MAX_SCREENSHOT_BYTES}",
                metadata.len()
            ),
        ));
    }
    let bytes = tokio::fs::read(temp)
        .await
        .map_err(|err| ToolError::io(temp.display().to_string(), err))?;
    let (width, height) = png_dimensions(&bytes).ok_or_else(|| {
        ToolError::Internal(format!(
            "{SCREENSHOT_CAPTURE}: backend did not produce a valid PNG"
        ))
    })?;

    let previous = read_previous_screenshot(target).await?;
    let backup_path = write_backup(ctx, target, previous.as_deref()).await?;
    write_atomic(ctx, target, &bytes).await?;

    let region_json = region.map(|region| {
        json!({
            "x": region.x,
            "y": region.y,
            "width": region.width,
            "height": region.height,
        })
    });

    Ok(ToolOutput {
        content: format!(
            "captured {width}x{height} PNG ({} bytes) to {}",
            bytes.len(),
            target.relative
        ),
        metadata: json!({
            "path": target.relative,
            "bytes": bytes.len(),
            "sha256": sha256_hex(&bytes),
            "backend": backend,
            "width": width,
            "height": height,
            "region": region_json,
            "display": display,
            "backup_path": backup_path,
        }),
        affected: Some(target.relative.clone()),
        preview: Some(format!(
            "PNG {width}x{height} ({} bytes) -> {}",
            bytes.len(),
            target.relative
        )),
        reversible: true,
        compensator: Some(RESTORE_TOOL.to_owned()),
        cost_micros: 0,
    })
}

async fn read_previous_screenshot(target: &WorkspacePath) -> Result<Option<Vec<u8>>, ToolError> {
    match tokio::fs::metadata(&target.absolute).await {
        Ok(metadata) => {
            if !metadata.is_file() {
                return Err(ToolError::invalid(
                    SCREENSHOT_CAPTURE,
                    format!("destination is not a regular file: {}", target.relative),
                ));
            }
            if metadata.len() > MAX_BACKUP_BYTES {
                return Err(ToolError::invalid(
                    SCREENSHOT_CAPTURE,
                    format!(
                        "existing file is {} bytes; backup limit is {MAX_BACKUP_BYTES}",
                        metadata.len()
                    ),
                ));
            }
            let bytes = tokio::fs::read(&target.absolute)
                .await
                .map_err(|err| ToolError::io(target.relative.clone(), err))?;
            Ok(Some(bytes))
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(ToolError::io(target.relative.clone(), err)),
    }
}

/// Write to a sibling temp file, then rename over the destination.
async fn write_atomic(
    ctx: &ToolContext,
    target: &WorkspacePath,
    bytes: &[u8],
) -> Result<(), ToolError> {
    if let Some(parent) = target.absolute.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|err| ToolError::io(target.relative.clone(), err))?;
    }
    let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let temp = target.absolute.with_file_name(format!(
        ".sbot-device-{}-{sequence}.tmp",
        ctx.run_id.as_str()
    ));
    tokio::fs::write(&temp, bytes)
        .await
        .map_err(|err| ToolError::io(temp.display().to_string(), err))?;
    if let Err(err) = tokio::fs::rename(&temp, &target.absolute).await {
        let _ = tokio::fs::remove_file(&temp).await;
        return Err(ToolError::io(target.relative.clone(), err));
    }
    Ok(())
}

/// Parse PNG signature and IHDR dimensions; reject anything else.
fn png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 33 || !bytes.starts_with(&PNG_SIGNATURE) {
        return None;
    }
    let chunk_len = u32::from_be_bytes(bytes[8..12].try_into().ok()?);
    if chunk_len != 13 || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
    let height = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
    if width == 0 || height == 0 {
        return None;
    }
    Some((width, height))
}

// ---------------------------------------------------------------------------
// Backend discovery and execution
// ---------------------------------------------------------------------------

struct SystemClipboard {
    read: Option<CommandSpec>,
    write: Option<CommandSpec>,
}

impl fmt::Debug for SystemClipboard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SystemClipboard")
            .field("read", &self.read)
            .field("write", &self.write)
            .finish()
    }
}

#[async_trait::async_trait]
impl ClipboardBackend for SystemClipboard {
    fn read_label(&self) -> &str {
        self.read
            .as_ref()
            .map_or("clipboard", |spec| spec.label.as_str())
    }

    fn write_label(&self) -> &str {
        self.write
            .as_ref()
            .map_or("clipboard", |spec| spec.label.as_str())
    }

    async fn read(&self, ctx: &ToolContext) -> Result<ClipboardReadResult, ToolError> {
        let spec = self.read.as_ref().ok_or_else(unsupported_clipboard)?;
        let run = run_command(ctx, CLIPBOARD_READ, spec, None, MAX_CLIPBOARD_BYTES).await?;
        ensure_success(CLIPBOARD_READ, &spec.label, &run, None)?;
        Ok(ClipboardReadResult {
            bytes: run.stdout,
            truncated: run.stdout_truncated,
        })
    }

    async fn write(&self, ctx: &ToolContext, text: &str) -> Result<(), ToolError> {
        let spec = self.write.as_ref().ok_or_else(unsupported_clipboard)?;
        let run = run_command(
            ctx,
            CLIPBOARD_WRITE,
            spec,
            Some(text.as_bytes()),
            MAX_COMMAND_OUTPUT,
        )
        .await?;
        ensure_success(CLIPBOARD_WRITE, &spec.label, &run, Some(text))
    }
}

fn system_clipboard(
    read: Option<CommandSpec>,
    write: Option<CommandSpec>,
) -> Result<Arc<dyn ClipboardBackend>, ToolError> {
    if read.is_none() && write.is_none() {
        return Err(unsupported_clipboard());
    }
    Ok(Arc::new(SystemClipboard { read, write }))
}

/// Find the first executable with any of `names` along `PATH` (no shell).
fn find_program(names: &[&str]) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for name in names {
        for dir in std::env::split_paths(&path) {
            if dir.as_os_str().is_empty() {
                continue;
            }
            let candidate = dir.join(name);
            if is_executable(&candidate) {
                return Some(candidate);
            }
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

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    std::fs::metadata(path)
        .map(|metadata| metadata.is_file())
        .unwrap_or(false)
}

#[cfg(target_os = "macos")]
fn detect_clipboard_backend() -> Result<Arc<dyn ClipboardBackend>, ToolError> {
    system_clipboard(
        find_program(&["pbpaste"]).map(|path| CommandSpec::new(path).with_label("pbpaste")),
        find_program(&["pbcopy"]).map(|path| CommandSpec::new(path).with_label("pbcopy")),
    )
}

#[cfg(windows)]
fn detect_clipboard_backend() -> Result<Arc<dyn ClipboardBackend>, ToolError> {
    let Some(powershell) = find_program(&["powershell.exe", "pwsh.exe"]) else {
        return Err(unsupported_clipboard());
    };
    system_clipboard(
        Some(
            CommandSpec::new(&powershell)
                .with_label("powershell")
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-Command",
                    "Get-Clipboard -Raw",
                ]),
        ),
        Some(
            CommandSpec::new(&powershell)
                .with_label("powershell")
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-Command",
                    "[Console]::In.ReadToEnd() | Set-Clipboard",
                ]),
        ),
    )
}

#[cfg(all(unix, not(target_os = "macos")))]
fn detect_clipboard_backend() -> Result<Arc<dyn ClipboardBackend>, ToolError> {
    let read = if let Some(path) = find_program(&["wl-paste"]) {
        Some(
            CommandSpec::new(path)
                .with_label("wl-paste")
                .arg("--no-newline"),
        )
    } else if let Some(path) = find_program(&["xclip"]) {
        Some(
            CommandSpec::new(path)
                .with_label("xclip")
                .args(["-selection", "clipboard", "-o"]),
        )
    } else {
        find_program(&["xsel"]).map(|path| {
            CommandSpec::new(path)
                .with_label("xsel")
                .args(["--clipboard", "--output"])
        })
    };

    let write = if let Some(path) = find_program(&["wl-copy"]) {
        Some(CommandSpec::new(path).with_label("wl-copy"))
    } else if let Some(path) = find_program(&["xclip"]) {
        Some(
            CommandSpec::new(path)
                .with_label("xclip")
                .args(["-selection", "clipboard", "-i"]),
        )
    } else {
        find_program(&["xsel"]).map(|path| {
            CommandSpec::new(path)
                .with_label("xsel")
                .args(["--clipboard", "--input"])
        })
    };

    system_clipboard(read, write)
}

#[cfg(not(any(unix, windows)))]
fn detect_clipboard_backend() -> Result<Arc<dyn ClipboardBackend>, ToolError> {
    Err(unsupported_clipboard())
}

#[cfg(target_os = "macos")]
fn detect_screenshot_backend() -> Result<Arc<dyn ScreenshotBackend>, ToolError> {
    find_program(&["screencapture"])
        .map(|program| Arc::new(MacScreenshot { program }) as Arc<dyn ScreenshotBackend>)
        .ok_or_else(unsupported_screenshot)
}

#[cfg(windows)]
fn detect_screenshot_backend() -> Result<Arc<dyn ScreenshotBackend>, ToolError> {
    find_program(&["powershell.exe", "pwsh.exe"])
        .map(|program| Arc::new(WindowsScreenshot { program }) as Arc<dyn ScreenshotBackend>)
        .ok_or_else(unsupported_screenshot)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn detect_screenshot_backend() -> Result<Arc<dyn ScreenshotBackend>, ToolError> {
    if let Some(program) = find_program(&["grim"]) {
        return Ok(Arc::new(GrimScreenshot { program }));
    }
    if let Some(program) = find_program(&["gnome-screenshot"]) {
        return Ok(Arc::new(GnomeScreenshot { program }));
    }
    if let Some(program) = find_program(&["import"]) {
        return Ok(Arc::new(ImageMagickScreenshot { program }));
    }
    Err(unsupported_screenshot())
}

#[cfg(not(any(unix, windows)))]
fn detect_screenshot_backend() -> Result<Arc<dyn ScreenshotBackend>, ToolError> {
    Err(unsupported_screenshot())
}

#[cfg(target_os = "macos")]
#[derive(Debug)]
struct MacScreenshot {
    program: PathBuf,
}

#[cfg(target_os = "macos")]
#[async_trait::async_trait]
impl ScreenshotBackend for MacScreenshot {
    fn label(&self) -> &str {
        "screencapture"
    }

    async fn capture(
        &self,
        ctx: &ToolContext,
        destination: &Path,
        region: Option<CaptureRegion>,
        display: Option<u32>,
    ) -> Result<(), ToolError> {
        let mut spec = CommandSpec::new(&self.program)
            .with_label("screencapture")
            .args(["-x", "-t", "png"]);
        if let Some(display) = display {
            spec = spec.arg("-D").arg(display.to_string());
        }
        if let Some(region) = region {
            spec = spec.arg("-R").arg(format!(
                "{},{},{},{}",
                region.x, region.y, region.width, region.height
            ));
        }
        spec = spec.arg(destination.as_os_str().to_owned());
        let run = run_command(ctx, SCREENSHOT_CAPTURE, &spec, None, MAX_COMMAND_OUTPUT).await?;
        ensure_success(SCREENSHOT_CAPTURE, &spec.label, &run, None)
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
#[derive(Debug)]
struct GrimScreenshot {
    program: PathBuf,
}

#[cfg(all(unix, not(target_os = "macos")))]
#[async_trait::async_trait]
impl ScreenshotBackend for GrimScreenshot {
    fn label(&self) -> &str {
        "grim"
    }

    async fn capture(
        &self,
        ctx: &ToolContext,
        destination: &Path,
        region: Option<CaptureRegion>,
        _display: Option<u32>,
    ) -> Result<(), ToolError> {
        let mut spec = CommandSpec::new(&self.program).with_label("grim");
        if let Some(region) = region {
            spec = spec.arg("-g").arg(format!(
                "{},{} {}x{}",
                region.x, region.y, region.width, region.height
            ));
        }
        spec = spec.arg(destination.as_os_str().to_owned());
        let run = run_command(ctx, SCREENSHOT_CAPTURE, &spec, None, MAX_COMMAND_OUTPUT).await?;
        ensure_success(SCREENSHOT_CAPTURE, &spec.label, &run, None)
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
#[derive(Debug)]
struct GnomeScreenshot {
    program: PathBuf,
}

#[cfg(all(unix, not(target_os = "macos")))]
#[async_trait::async_trait]
impl ScreenshotBackend for GnomeScreenshot {
    fn label(&self) -> &str {
        "gnome-screenshot"
    }

    async fn capture(
        &self,
        ctx: &ToolContext,
        destination: &Path,
        region: Option<CaptureRegion>,
        _display: Option<u32>,
    ) -> Result<(), ToolError> {
        if region.is_some() {
            return Err(ToolError::Unsupported(
                "region capture requires grim on this platform".to_owned(),
            ));
        }
        let spec = CommandSpec::new(&self.program)
            .with_label("gnome-screenshot")
            .arg("-f")
            .arg(destination.as_os_str().to_owned());
        let run = run_command(ctx, SCREENSHOT_CAPTURE, &spec, None, MAX_COMMAND_OUTPUT).await?;
        ensure_success(SCREENSHOT_CAPTURE, &spec.label, &run, None)
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
#[derive(Debug)]
struct ImageMagickScreenshot {
    program: PathBuf,
}

#[cfg(all(unix, not(target_os = "macos")))]
#[async_trait::async_trait]
impl ScreenshotBackend for ImageMagickScreenshot {
    fn label(&self) -> &str {
        "import"
    }

    async fn capture(
        &self,
        ctx: &ToolContext,
        destination: &Path,
        region: Option<CaptureRegion>,
        _display: Option<u32>,
    ) -> Result<(), ToolError> {
        if region.is_some() {
            return Err(ToolError::Unsupported(
                "region capture requires grim on this platform".to_owned(),
            ));
        }
        let spec = CommandSpec::new(&self.program)
            .with_label("import")
            .args(["-window", "root"])
            .arg(destination.as_os_str().to_owned());
        let run = run_command(ctx, SCREENSHOT_CAPTURE, &spec, None, MAX_COMMAND_OUTPUT).await?;
        ensure_success(SCREENSHOT_CAPTURE, &spec.label, &run, None)
    }
}

#[cfg(windows)]
#[derive(Debug)]
struct WindowsScreenshot {
    program: PathBuf,
}

#[cfg(windows)]
#[async_trait::async_trait]
impl ScreenshotBackend for WindowsScreenshot {
    fn label(&self) -> &str {
        "powershell"
    }

    async fn capture(
        &self,
        ctx: &ToolContext,
        destination: &Path,
        region: Option<CaptureRegion>,
        _display: Option<u32>,
    ) -> Result<(), ToolError> {
        let script = windows_capture_script(destination, region);
        let spec = CommandSpec::new(&self.program)
            .with_label("powershell")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-Command",
            ])
            .arg(script);
        let run = run_command(ctx, SCREENSHOT_CAPTURE, &spec, None, MAX_COMMAND_OUTPUT).await?;
        ensure_success(SCREENSHOT_CAPTURE, &spec.label, &run, None)
    }
}

#[cfg(windows)]
fn windows_capture_script(destination: &Path, region: Option<CaptureRegion>) -> String {
    let path = destination.display().to_string().replace('\'', "''");
    let (x, y, width, height, bounds) = match region {
        Some(region) => (
            region.x as i64,
            region.y as i64,
            region.width as i64,
            region.height as i64,
            String::new(),
        ),
        None => (
            0,
            0,
            0,
            0,
            "Add-Type -AssemblyName System.Windows.Forms; \
             $b=[System.Windows.Forms.SystemInformation]::VirtualScreen; \
             $x=$b.X; $y=$b.Y; $w=$b.Width; $h=$b.Height; "
                .to_owned(),
        ),
    };
    format!(
        "$ErrorActionPreference='Stop'; \
         Add-Type -AssemblyName System.Drawing; \
         $x={x}; $y={y}; $w={width}; $h={height}; \
         {bounds}\
         $bmp=New-Object System.Drawing.Bitmap $w,$h; \
         $g=[System.Drawing.Graphics]::FromImage($bmp); \
         $g.CopyFromScreen($x,$y,0,0,(New-Object System.Drawing.Size $w,$h)); \
         $bmp.Save('{path}',[System.Drawing.Imaging.ImageFormat]::Png); \
         $g.Dispose(); $bmp.Dispose()"
    )
}

fn unsupported_clipboard() -> ToolError {
    #[cfg(target_os = "macos")]
    let message =
        "no clipboard backend found; pbpaste/pbcopy are unavailable; run a desktop session";
    #[cfg(windows)]
    let message = "no clipboard backend found; PowerShell is unavailable; run a desktop session";
    #[cfg(all(unix, not(target_os = "macos")))]
    let message =
        "no clipboard backend found; install wl-clipboard or xclip, or run a desktop session";
    #[cfg(not(any(unix, windows)))]
    let message = "no clipboard backend is available on this platform";
    ToolError::Unsupported(message.to_owned())
}

fn unsupported_screenshot() -> ToolError {
    #[cfg(target_os = "macos")]
    let message =
        "no screenshot backend found; screencapture is unavailable; run a desktop session";
    #[cfg(windows)]
    let message = "no screenshot backend found; PowerShell is unavailable";
    #[cfg(all(unix, not(target_os = "macos")))]
    let message = "no screenshot backend found; install grim, gnome-screenshot or ImageMagick import, or run a desktop session";
    #[cfg(not(any(unix, windows)))]
    let message = "no screenshot backend is available on this platform";
    ToolError::Unsupported(message.to_owned())
}

struct CommandRun {
    status: ExitStatus,
    stdout: Vec<u8>,
    stdout_truncated: bool,
    stderr: Vec<u8>,
    stderr_truncated: bool,
}

/// Run a backend command with stdin optionally carrying clipboard text.
async fn run_command(
    ctx: &ToolContext,
    tool: &str,
    spec: &CommandSpec,
    stdin_data: Option<&[u8]>,
    max_stdout: usize,
) -> Result<CommandRun, ToolError> {
    let mut command = tokio::process::Command::new(&spec.program);
    command
        .args(&spec.args)
        .stdin(if stdin_data.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let mut child = command.spawn().map_err(|err| {
        ToolError::Spawn(format!(
            "{tool}: failed to start {} ({}): {err}",
            spec.label,
            spec.program.display()
        ))
    })?;

    let stdout_task = tokio::spawn(read_capped(child.stdout.take(), max_stdout));
    let stderr_task = tokio::spawn(read_capped(child.stderr.take(), MAX_STDERR_BYTES));
    let stdin_task = stdin_data.map(|data| {
        let mut stdin = child.stdin.take().expect("stdin is piped");
        let data = data.to_vec();
        tokio::spawn(async move {
            if stdin.write_all(&data).await.is_ok() {
                let _ = stdin.shutdown().await;
            }
        })
    });

    let outcome = {
        let wait = child.wait();
        tokio::pin!(wait);
        tokio::select! {
            biased;
            _ = ctx.cancel.cancelled() => WaitOutcome::Cancelled,
            result = tokio::time::timeout(ctx.timeout, &mut wait) => match result {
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
            if let Some(task) = stdin_task {
                let _ = task.await;
            }
            Ok(CommandRun {
                status,
                stdout,
                stdout_truncated,
                stderr,
                stderr_truncated,
            })
        }
        WaitOutcome::TimedOut => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            let _ = join_output(stdout_task).await;
            let _ = join_output(stderr_task).await;
            if let Some(task) = stdin_task {
                let _ = task.await;
            }
            Err(ToolError::Timeout {
                tool: tool.to_owned(),
                timeout_ms: millis(ctx.timeout),
            })
        }
        WaitOutcome::Cancelled => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            let _ = join_output(stdout_task).await;
            let _ = join_output(stderr_task).await;
            if let Some(task) = stdin_task {
                let _ = task.await;
            }
            Err(ToolError::Cancelled {
                tool: tool.to_owned(),
            })
        }
        WaitOutcome::Failed(err) => {
            let _ = child.kill().await;
            let _ = join_output(stdout_task).await;
            let _ = join_output(stderr_task).await;
            if let Some(task) = stdin_task {
                let _ = task.await;
            }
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

async fn read_capped<R: tokio::io::AsyncRead + Unpin>(
    reader: Option<R>,
    limit: usize,
) -> (Vec<u8>, bool) {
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

fn ensure_success(
    tool: &str,
    label: &str,
    run: &CommandRun,
    secret: Option<&str>,
) -> Result<(), ToolError> {
    if run.status.success() {
        return Ok(());
    }
    let mut detail = String::from_utf8_lossy(&run.stderr).trim().to_owned();
    if let Some(secret) = secret.filter(|secret| !secret.is_empty()) {
        detail = detail.replace(secret, "[redacted]");
    }
    if detail.is_empty() {
        detail = "no error output".to_owned();
    }
    if run.stderr_truncated {
        detail.push_str(" [stderr truncated]");
    }
    let (detail, _) = truncate_utf8(&detail, MAX_ERROR_CHARS);
    let status = match run.status.code() {
        Some(code) => format!("code {code}"),
        None => "a signal".to_owned(),
    };
    Err(ToolError::Internal(format!(
        "{tool}: {label} exited with {status}: {detail}"
    )))
}
