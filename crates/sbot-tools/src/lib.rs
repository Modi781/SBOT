//! Tool runtime: async tool trait, registry, workspace path sandbox and the
//! built-in tool set (`fs.*`, `shell.exec`, `http.request`, the `browser.*`
//! CDP tools, and the `docx/xlsx/pptx/pdf` document tools).
//!
//! Risk classification is intentionally deterministic and colocated with each
//! tool's [`Tool::risk`] implementation. The policy layer consumes the returned
//! [`sbot_domain::RiskLevel`] and decides whether approval is required.
//!
//! ```text
//! registry ──execute──> Tool::start(ctx, args) ──> ToolStart::Completed | Started
//!     │                        │
//!     └── timeout/cancel ──────┘
//! ```

pub mod builtin;
pub mod context;
pub mod error;
pub mod mcp;
pub mod path;
pub mod registry;
pub mod remote;
pub mod sandbox;
pub mod tool;
pub mod types;

pub use builtin::{
    BrowserClickTool, BrowserExtractTool, BrowserNavigateTool, BrowserScreenshotTool, BrowserTools,
    CDP_URL_ENV, CalendarDeleteTool, CalendarEvent, CalendarReadTool, CalendarReminder,
    CalendarUpcomingTool, CalendarWriteTool, CaptureRegion, ClipboardBackend, ClipboardReadResult,
    ClipboardReadTool, ClipboardWriteTool, CommandClipboardBackend, CommandScreenshotBackend,
    CommandSpec, DEFAULT_CALENDAR_PATH, DEFAULT_CDP_URL, DeviceTools, DocxReadTool, DocxWriteTool,
    FsListTool, FsReadTool, FsRestoreTool, FsWriteTool, GitAddTool, GitCommitTool, GitDiffTool,
    GitLogTool, GitShowTool, GitStatusTool, HttpRequestTool, MAX_CLIPBOARD_BYTES,
    MAX_SCREENSHOT_BYTES, MAX_TIMERS, PdfReadTool, PdfWriteTool, PptxReadTool, PptxWriteTool,
    PtyExecTool, RESTORE_TOOL, ScreenshotBackend, ScreenshotCaptureTool, ShellExecTool, TIMER_FILE,
    Timer, TimerCancelTool, TimerCreateTool, TimerListTool, TimerStore, XlsxReadTool,
    XlsxWriteTool, classify_shell_command, due_calendar_reminders, due_timers, mark_fired,
    parse_ics, read_calendar_file, upcoming_events,
};
pub use context::{
    DEFAULT_TOOL_TIMEOUT, ToolCompletion, ToolContext, ToolContextBuilder, ToolReporter,
};
pub use error::ToolError;
pub use mcp::{
    McpCallResult, McpClient, McpError, McpServerConfig, McpServerInfo, McpToolAdapter,
    McpToolSpec, McpTransport, McpTransportConfig, McpTransportFactory, PROTOCOL_VERSION,
};
pub use path::{WorkspacePath, resolve_workspace_path};
pub use registry::ToolRegistry;
pub use remote::{RemoteInvoke, RemoteMaterialization, RemoteToolDispatcher};
pub use sandbox::{
    NetworkPolicy, Sandbox, SandboxLimitsMetadata, SandboxMetadata, SandboxPolicy, SandboxStatus,
    default_read_roots, default_write_roots, seatbelt_profile, system_read_roots,
};
pub use tool::Tool;
pub use types::{ToolHandle, ToolOutput, ToolStart};
