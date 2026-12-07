//! Built-in tools and shared helpers.

mod browser;
mod calendar;
mod context;
mod device;
mod documents;
mod fs;
mod git;
mod http;
mod pty;
mod shell;
mod timer;

use std::time::Duration;

use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::error::ToolError;

pub use browser::{
    BrowserClickTool, BrowserExtractTool, BrowserNavigateTool, BrowserScreenshotTool, BrowserTools,
    CDP_URL_ENV, DEFAULT_CDP_URL, RESTORE_TOOL,
};
pub use calendar::{
    CalendarDeleteTool, CalendarEvent, CalendarReadTool, CalendarReminder, CalendarUpcomingTool,
    CalendarWriteTool, DEFAULT_CALENDAR_PATH, due_calendar_reminders, parse_ics,
    read_calendar_file, upcoming_events,
};
pub use context::ReadObjectTool;
pub use device::{
    CaptureRegion, ClipboardBackend, ClipboardReadResult, ClipboardReadTool, ClipboardWriteTool,
    CommandClipboardBackend, CommandScreenshotBackend, CommandSpec, DeviceTools,
    MAX_CLIPBOARD_BYTES, MAX_SCREENSHOT_BYTES, ScreenshotBackend, ScreenshotCaptureTool,
};
pub use documents::{
    DocxReadTool, DocxWriteTool, PdfReadTool, PdfWriteTool, PptxReadTool, PptxWriteTool,
    XlsxReadTool, XlsxWriteTool,
};
pub use fs::{FsListTool, FsReadManyTool, FsReadTool, FsRestoreTool, FsWriteTool};
pub use git::{GitAddTool, GitCommitTool, GitDiffTool, GitLogTool, GitShowTool, GitStatusTool};
pub use http::HttpRequestTool;
pub use pty::PtyExecTool;
pub use shell::{ShellExecTool, classify_shell_command};
pub use timer::{
    MAX_TIMERS, TIMER_FILE, Timer, TimerCancelTool, TimerCreateTool, TimerListTool, TimerStore,
    due_timers, mark_fired,
};

/// Parse a JSON argument object into a typed struct, reporting the tool name.
pub(crate) fn parse_args<T: DeserializeOwned>(tool: &str, args: Value) -> Result<T, ToolError> {
    serde_json::from_value(args)
        .map_err(|err| ToolError::invalid(tool, format!("invalid arguments: {err}")))
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(bytes))
}

/// Returns `("utf8", text)` for text-like bytes and `("base64", encoded)`
/// otherwise. NUL bytes mark content as binary even when it is valid UTF-8.
pub(crate) fn encode_bytes(bytes: &[u8]) -> (&'static str, String) {
    use base64::Engine as _;
    match std::str::from_utf8(bytes) {
        Ok(text) if !bytes.contains(&0) => ("utf8", text.to_owned()),
        _ => (
            "base64",
            base64::engine::general_purpose::STANDARD.encode(bytes),
        ),
    }
}

/// Truncate a string at a UTF-8 boundary, returning whether it was cut.
pub(crate) fn truncate_utf8(text: &str, max_bytes: usize) -> (&str, bool) {
    if text.len() <= max_bytes {
        return (text, false);
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    (&text[..end], true)
}

pub(crate) fn millis(duration: Duration) -> u64 {
    crate::registry::duration_millis(duration)
}
