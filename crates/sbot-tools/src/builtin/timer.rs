//! Timer/delay tools backed by a workspace-local JSON store
//! (`.sbot/timers.json`).
//!
//! Risk map:
//! - `timer.list`: R0, read-only.
//! - `timer.create` / `timer.cancel`: R1. Timer state is internal bookkeeping,
//!   not a user document: create/update operations are not backed up under
//!   `.sbot/undo`, and `timer.cancel` is the intended reversal. Mutations
//!   therefore report `reversible=false` with no compensator.
//!
//! Every write is a temp-file plus rename in the same directory, so readers
//! (including the daemon scheduler) never observe a partially written store.
//! The store is bounded to [`MAX_TIMERS`] entries.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Mutex;

use sbot_domain::RiskLevel;

use super::parse_args;
use crate::context::ToolContext;
use crate::error::ToolError;
use crate::path::resolve_workspace_path;
use crate::tool::Tool;
use crate::types::{ToolOutput, ToolStart};

/// Workspace-relative timer store path.
pub const TIMER_FILE: &str = ".sbot/timers.json";
/// Maximum number of entries kept in the timer store.
pub const MAX_TIMERS: usize = 10_000;

const MAX_PROMPT_BYTES: usize = 20_000;
const MAX_TITLE_CHARS: usize = 200;
const MAX_DELAY_SECONDS: i64 = 10 * 365 * 24 * 60 * 60;
const DEFAULT_TITLE_CHARS: usize = 60;

const CREATE_NAME: &str = "timer.create";
const LIST_NAME: &str = "timer.list";
const CANCEL_NAME: &str = "timer.cancel";

static TIMER_LOCK: Mutex<()> = Mutex::const_new(());
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// A persisted timer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Timer {
    pub id: String,
    pub title: String,
    pub prompt: String,
    pub due_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
    #[serde(default)]
    pub fired: bool,
}

/// Due, unfired timers in chronological order.
pub fn due_timers(timers: &[Timer], now: DateTime<Utc>) -> Vec<Timer> {
    let mut due: Vec<Timer> = timers
        .iter()
        .filter(|timer| !timer.fired && timer.due_at <= now)
        .cloned()
        .collect();
    due.sort_by(|left, right| {
        left.due_at
            .cmp(&right.due_at)
            .then_with(|| left.id.cmp(&right.id))
    });
    due
}

/// Mark timer ids fired in the store at `path`; returns how many changed.
pub async fn mark_fired(path: impl AsRef<Path>, ids: &[String]) -> Result<usize, ToolError> {
    TimerStore::new(path.as_ref().to_path_buf())
        .mark_fired(ids)
        .await
}

/// Workspace-local timer persistence.
#[derive(Debug, Clone)]
pub struct TimerStore {
    path: PathBuf,
}

impl TimerStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// Store rooted at `<workspace_root>/.sbot/timers.json`.
    pub fn workspace(workspace_root: impl AsRef<Path>) -> Self {
        Self::new(workspace_root.as_ref().join(TIMER_FILE))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Load timers. A missing file is an empty store; malformed JSON is a clear
    /// recoverable error that names the file (delete or fix it to recover).
    pub async fn load(&self) -> Result<Vec<Timer>, ToolError> {
        match tokio::fs::read(&self.path).await {
            Ok(bytes) => {
                let mut timers: Vec<Timer> = serde_json::from_slice(&bytes).map_err(|err| {
                    ToolError::invalid(
                        "timer.store",
                        format!(
                            "corrupt timer store {}: {err}; delete or fix the file to recover",
                            self.path.display()
                        ),
                    )
                })?;
                timers.truncate(MAX_TIMERS);
                Ok(timers)
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(err) => Err(ToolError::io(self.path.display().to_string(), err)),
        }
    }

    /// Replace the store atomically.
    pub async fn save(&self, timers: &[Timer]) -> Result<(), ToolError> {
        let _guard = TIMER_LOCK.lock().await;
        self.save_unlocked(timers).await
    }

    /// Append a timer, rejecting writes past [`MAX_TIMERS`].
    pub async fn create(&self, timer: Timer) -> Result<(), ToolError> {
        let _guard = TIMER_LOCK.lock().await;
        let mut timers = self.load().await?;
        if timers.len() >= MAX_TIMERS {
            return Err(ToolError::invalid(
                CREATE_NAME,
                format!(
                    "timer store is full ({MAX_TIMERS} entries); cancel timers before adding more"
                ),
            ));
        }
        timers.push(timer);
        self.save_unlocked(&timers).await
    }

    /// Remove a timer by id. Idempotent: returns whether an entry was removed.
    pub async fn cancel(&self, id: &str) -> Result<bool, ToolError> {
        let _guard = TIMER_LOCK.lock().await;
        let mut timers = self.load().await?;
        let before = timers.len();
        timers.retain(|timer| timer.id != id);
        let removed = timers.len() != before;
        if removed {
            self.save_unlocked(&timers).await?;
        }
        Ok(removed)
    }

    /// Mark ids fired. Returns the number of entries that changed state.
    pub async fn mark_fired(&self, ids: &[String]) -> Result<usize, ToolError> {
        if ids.is_empty() {
            return Ok(0);
        }
        let _guard = TIMER_LOCK.lock().await;
        let mut timers = self.load().await?;
        let wanted: HashSet<&str> = ids.iter().map(String::as_str).collect();
        let mut changed = 0;
        for timer in &mut timers {
            if !timer.fired && wanted.contains(timer.id.as_str()) {
                timer.fired = true;
                changed += 1;
            }
        }
        if changed > 0 {
            self.save_unlocked(&timers).await?;
        }
        Ok(changed)
    }

    async fn save_unlocked(&self, timers: &[Timer]) -> Result<(), ToolError> {
        if timers.len() > MAX_TIMERS {
            return Err(ToolError::invalid(
                "timer.store",
                format!("refusing to persist more than {MAX_TIMERS} timers"),
            ));
        }
        let encoded = serde_json::to_vec(timers)
            .map_err(|err| ToolError::Internal(format!("serialize timers: {err}")))?;
        write_atomic(&self.path, &encoded)
            .await
            .map_err(|err| ToolError::io(self.path.display().to_string(), err))
    }
}

async fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let parent = path.parent().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "timer store path has no parent directory",
        )
    })?;
    tokio::fs::create_dir_all(parent).await?;
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "timers.json".to_owned());
    let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let temp = parent.join(format!(
        ".{file_name}.sbot-tmp-{}-{sequence}",
        std::process::id()
    ));

    tokio::fs::write(&temp, bytes).await?;
    match tokio::fs::rename(&temp, path).await {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
            // Windows does not replace an existing destination on rename.
            tokio::fs::remove_file(path).await?;
            let result = tokio::fs::rename(&temp, path).await;
            if result.is_err() {
                let _ = tokio::fs::remove_file(&temp).await;
            }
            result
        }
        Err(err) => {
            let _ = tokio::fs::remove_file(&temp).await;
            Err(err)
        }
    }
}

fn store_for(ctx: &ToolContext) -> Result<TimerStore, ToolError> {
    let ws = resolve_workspace_path(&ctx.workspace_root, TIMER_FILE)?;
    Ok(TimerStore::new(ws.absolute))
}

// ---------------------------------------------------------------------------
// timer.create
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Clone, Copy)]
pub struct TimerCreateTool;

impl TimerCreateTool {
    pub const fn new() -> Self {
        Self
    }
}

#[derive(Debug, Deserialize)]
struct CreateArgs {
    #[serde(default)]
    delay_seconds: Option<i64>,
    #[serde(default)]
    at: Option<String>,
    prompt: String,
    #[serde(default)]
    title: Option<String>,
}

#[async_trait::async_trait]
impl Tool for TimerCreateTool {
    fn name(&self) -> &str {
        CREATE_NAME
    }

    fn description(&self) -> &str {
        "Create a one-shot timer that submits its prompt as an inbound timer event when due. Cancel it with timer.cancel."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "delay_seconds": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": MAX_DELAY_SECONDS,
                    "description": "Relative delay in seconds; mutually exclusive with at."
                },
                "at": {
                    "type": "string",
                    "description": "Absolute RFC3339 due time in the future; mutually exclusive with delay_seconds."
                },
                "prompt": {
                    "type": "string",
                    "description": "Text delivered to the agent when the timer fires (non-empty, at most 20000 bytes)."
                },
                "title": {
                    "type": "string",
                    "description": "Optional short label; defaults to the start of the prompt."
                }
            },
            "required": ["prompt"],
            "additionalProperties": false
        })
    }

    fn risk(&self, _args: &Value) -> RiskLevel {
        RiskLevel::R1
    }

    async fn start(&self, ctx: ToolContext, args: Value) -> Result<ToolStart, ToolError> {
        let args: CreateArgs = parse_args(CREATE_NAME, args)?;
        let now = Utc::now();
        let due_at = match (&args.delay_seconds, &args.at) {
            (Some(delay), None) => {
                if !(1..=MAX_DELAY_SECONDS).contains(delay) {
                    return Err(ToolError::invalid(
                        CREATE_NAME,
                        format!("delay_seconds must be between 1 and {MAX_DELAY_SECONDS}"),
                    ));
                }
                now + chrono::Duration::seconds(*delay)
            }
            (None, Some(at)) => {
                let parsed = DateTime::parse_from_rfc3339(at.trim())
                    .map(|value| value.with_timezone(&Utc))
                    .map_err(|err| {
                        ToolError::invalid(
                            CREATE_NAME,
                            format!("invalid at RFC3339 timestamp: {err}"),
                        )
                    })?;
                if parsed <= now {
                    return Err(ToolError::invalid(CREATE_NAME, "at must be in the future"));
                }
                parsed
            }
            (Some(_), Some(_)) => {
                return Err(ToolError::invalid(
                    CREATE_NAME,
                    "provide exactly one of delay_seconds or at",
                ));
            }
            (None, None) => {
                return Err(ToolError::invalid(
                    CREATE_NAME,
                    "provide exactly one of delay_seconds or at",
                ));
            }
        };

        if args.prompt.trim().is_empty() {
            return Err(ToolError::invalid(CREATE_NAME, "prompt must not be empty"));
        }
        if args.prompt.len() > MAX_PROMPT_BYTES {
            return Err(ToolError::invalid(
                CREATE_NAME,
                format!("prompt exceeds {MAX_PROMPT_BYTES} bytes"),
            ));
        }
        let title = match args.title.as_deref().map(str::trim) {
            Some(title) if !title.is_empty() => {
                if title.chars().count() > MAX_TITLE_CHARS {
                    return Err(ToolError::invalid(
                        CREATE_NAME,
                        format!("title exceeds {MAX_TITLE_CHARS} characters"),
                    ));
                }
                title.to_owned()
            }
            _ => args
                .prompt
                .trim()
                .chars()
                .take(DEFAULT_TITLE_CHARS)
                .collect(),
        };

        let timer = Timer {
            id: ulid::Ulid::new().to_string(),
            title,
            prompt: args.prompt,
            due_at,
            created_at: now,
            fired: false,
        };
        let store = store_for(&ctx)?;
        store.create(timer.clone()).await?;

        let content = serde_json::to_string_pretty(&timer)
            .map_err(|err| ToolError::Internal(format!("serialize timer: {err}")))?;
        Ok(ToolStart::Completed(ToolOutput {
            content,
            metadata: json!({
                "id": timer.id,
                "title": timer.title,
                "due_at": timer.due_at.to_rfc3339(),
                "created_at": timer.created_at.to_rfc3339(),
                "fired": false,
                "path": TIMER_FILE,
            }),
            affected: Some(TIMER_FILE.to_owned()),
            preview: None,
            reversible: false,
            compensator: None,
            cost_micros: 0,
        }))
    }
}

// ---------------------------------------------------------------------------
// timer.list
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Clone, Copy)]
pub struct TimerListTool;

impl TimerListTool {
    pub const fn new() -> Self {
        Self
    }
}

#[derive(Debug, Default, Deserialize)]
struct ListArgs {
    #[serde(default)]
    include_fired: bool,
}

#[async_trait::async_trait]
impl Tool for TimerListTool {
    fn name(&self) -> &str {
        LIST_NAME
    }

    fn description(&self) -> &str {
        "List persisted timers, pending only unless include_fired is set."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "include_fired": {
                    "type": "boolean",
                    "description": "Include timers that already fired (default false)."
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
        let store = store_for(&ctx)?;
        let mut timers = store.load().await?;
        let total = timers.len();
        let fired = timers.iter().filter(|timer| timer.fired).count();
        if !args.include_fired {
            timers.retain(|timer| !timer.fired);
        }
        timers.sort_by(|left, right| {
            left.due_at
                .cmp(&right.due_at)
                .then_with(|| left.id.cmp(&right.id))
        });
        let content = serde_json::to_string_pretty(&timers)
            .map_err(|err| ToolError::Internal(format!("serialize timers: {err}")))?;

        Ok(ToolStart::Completed(ToolOutput {
            content,
            metadata: json!({
                "path": TIMER_FILE,
                "count": timers.len(),
                "total": total,
                "fired": fired,
                "pending": total - fired,
                "include_fired": args.include_fired,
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
// timer.cancel
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Clone, Copy)]
pub struct TimerCancelTool;

impl TimerCancelTool {
    pub const fn new() -> Self {
        Self
    }
}

#[derive(Debug, Deserialize)]
struct CancelArgs {
    id: String,
}

#[async_trait::async_trait]
impl Tool for TimerCancelTool {
    fn name(&self) -> &str {
        CANCEL_NAME
    }

    fn description(&self) -> &str {
        "Cancel a pending timer by id. Idempotent; a missing id is not an error."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "id": {
                    "type": "string",
                    "description": "Timer id returned by timer.create."
                }
            },
            "required": ["id"],
            "additionalProperties": false
        })
    }

    fn risk(&self, _args: &Value) -> RiskLevel {
        RiskLevel::R1
    }

    async fn start(&self, ctx: ToolContext, args: Value) -> Result<ToolStart, ToolError> {
        let args: CancelArgs = parse_args(CANCEL_NAME, args)?;
        let id = args.id.trim();
        if id.is_empty() {
            return Err(ToolError::invalid(CANCEL_NAME, "id must not be empty"));
        }
        let store = store_for(&ctx)?;
        let removed = store.cancel(id).await?;
        let content = if removed {
            format!("cancelled timer {id}")
        } else {
            format!("timer {id} was not pending (already cancelled or unknown)")
        };

        Ok(ToolStart::Completed(ToolOutput {
            content,
            metadata: json!({
                "id": id,
                "removed": removed,
                "path": TIMER_FILE,
            }),
            affected: removed.then(|| TIMER_FILE.to_owned()),
            preview: None,
            reversible: false,
            compensator: None,
            cost_micros: 0,
        }))
    }
}
