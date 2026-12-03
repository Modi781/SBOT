//! Calendar tools backed by a workspace-local iCalendar (`.ics`) file.
//!
//! Risk map:
//! - `calendar.read` / `calendar.upcoming`: R0, read-only.
//! - `calendar.write` / `calendar.delete`: R1, reversible local writes. Each
//!   mutation keeps an `fs.write`-compatible backup under `.sbot/undo`, so
//!   `fs.restore` can undo it.
//!
//! The parser intentionally covers the subset the tools write: VCALENDAR and
//! VEVENT components with DTSTART/DTEND/SUMMARY/DESCRIPTION/LOCATION/UID/
//! DTSTAMP plus a single VALARM `TRIGGER:-PT{n}M`. All-day (`VALUE=DATE`) and
//! UTC (`Z`) values are supported; floating local times are interpreted as UTC
//! because the daemon has no per-calendar timezone setting. Other components
//! (for example VTIMEZONE) and unknown VEVENT properties are preserved verbatim
//! when the calendar is rewritten.

use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Mutex;

use sbot_domain::RiskLevel;

use super::documents::write_reversible;
use super::parse_args;
use crate::context::ToolContext;
use crate::error::ToolError;
use crate::path::{WorkspacePath, resolve_workspace_path};
use crate::tool::Tool;
use crate::types::{ToolOutput, ToolStart};

/// Default workspace-relative calendar path.
pub const DEFAULT_CALENDAR_PATH: &str = ".sbot/calendar.ics";
/// Maximum events returned by a read/upcoming call.
const MAX_EVENTS: usize = 2_000;
const MAX_SUMMARY_BYTES: usize = 1_024;
const MAX_DESCRIPTION_BYTES: usize = 64 * 1024;
const MAX_LOCATION_BYTES: usize = 1_024;
const MAX_UID_BYTES: usize = 255;
/// Maximum accepted alarm offset: one year in minutes.
const MAX_ALARM_MINUTES: i64 = 525_600;
const MAX_WINDOW_MINUTES: i64 = 525_600;
const MAX_UNFOLDED_LINE_BYTES: usize = 75;
const RESTORE_NAME: &str = "fs.restore";

const READ_NAME: &str = "calendar.read";
const WRITE_NAME: &str = "calendar.write";
const DELETE_NAME: &str = "calendar.delete";
const UPCOMING_NAME: &str = "calendar.upcoming";

static CALENDAR_LOCK: Mutex<()> = Mutex::const_new(());

// ---------------------------------------------------------------------------
// Public data types and pure helpers
// ---------------------------------------------------------------------------

/// One parsed VEVENT.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalendarEvent {
    pub uid: String,
    pub summary: String,
    pub start: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<DateTime<Utc>>,
    #[serde(default)]
    pub all_day: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
    /// Minutes before DTSTART at which the VALARM fires, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alarm_minutes: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dtstamp: Option<DateTime<Utc>>,
}

/// A due calendar reminder ready to be submitted to the engine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalendarReminder {
    pub uid: String,
    /// Stable occurrence key (DTSTART as Unix seconds).
    pub occurrence: i64,
    pub summary: String,
    pub start: DateTime<Utc>,
    pub reminder_at: DateTime<Utc>,
    /// `calendar:<uid>:<occurrence>`; also used as the inbound external id.
    pub external_id: String,
    pub prompt: String,
}

/// Instant at which an event should remind the user.
fn reminder_at(event: &CalendarEvent) -> DateTime<Utc> {
    match event.alarm_minutes {
        Some(minutes) => event.start - chrono::Duration::minutes(minutes),
        None => event.start,
    }
}

/// Events whose start or alarm fires inside `[now, now + within]`.
pub fn upcoming_events(
    events: &[CalendarEvent],
    now: DateTime<Utc>,
    within: Duration,
) -> Vec<CalendarEvent> {
    let window = chrono::Duration::from_std(within).unwrap_or(chrono::Duration::MAX);
    let cutoff = now + window;
    let mut due: Vec<CalendarEvent> = events
        .iter()
        .filter(|event| {
            let start_in_window = event.start >= now && event.start <= cutoff;
            let alarm = reminder_at(event);
            let alarm_in_window = event.alarm_minutes.is_some() && alarm >= now && alarm <= cutoff;
            start_in_window || alarm_in_window
        })
        .cloned()
        .collect();
    due.sort_by(|left, right| {
        left.start
            .cmp(&right.start)
            .then_with(|| left.uid.cmp(&right.uid))
    });
    due
}

/// Reminders due in `[now - window, now]` that have not already fired.
pub fn due_calendar_reminders(
    events: &[CalendarEvent],
    fired: &HashSet<String>,
    now: DateTime<Utc>,
    window: Duration,
) -> Vec<CalendarReminder> {
    let span = chrono::Duration::from_std(window).unwrap_or(chrono::Duration::MAX);
    let earliest = now - span;
    let mut due: Vec<CalendarReminder> = events
        .iter()
        .filter_map(|event| {
            let occurrence = event.start.timestamp();
            let external_id = format!("calendar:{}:{occurrence}", event.uid);
            if fired.contains(&external_id) {
                return None;
            }
            let at = reminder_at(event);
            if at < earliest || at > now {
                return None;
            }
            Some(CalendarReminder {
                uid: event.uid.clone(),
                occurrence,
                summary: event.summary.clone(),
                start: event.start,
                reminder_at: at,
                external_id,
                prompt: format!(
                    "Calendar reminder: {} at {}",
                    event.summary,
                    event.start.to_rfc3339()
                ),
            })
        })
        .collect();
    due.sort_by(|left, right| {
        left.reminder_at
            .cmp(&right.reminder_at)
            .then_with(|| left.external_id.cmp(&right.external_id))
    });
    due
}

/// Parse an ICS document into events sorted by start time.
pub fn parse_ics(text: &str) -> Result<Vec<CalendarEvent>, ToolError> {
    let document = parse_document(text)?;
    let mut events = Vec::with_capacity(document.events.len());
    for block in &document.events {
        events.push(parse_event(&block.lines)?);
    }
    events.sort_by(|left, right| {
        left.start
            .cmp(&right.start)
            .then_with(|| left.uid.cmp(&right.uid))
    });
    Ok(events)
}

/// Read and parse an ICS file; a missing file is an empty calendar.
pub async fn read_calendar_file(path: impl AsRef<Path>) -> Result<Vec<CalendarEvent>, ToolError> {
    let path = path.as_ref();
    match tokio::fs::read_to_string(path).await {
        Ok(text) => parse_ics(&text),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(err) => Err(ToolError::io(path.display().to_string(), err)),
    }
}

// ---------------------------------------------------------------------------
// calendar.read
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Clone, Copy)]
pub struct CalendarReadTool;

impl CalendarReadTool {
    pub const fn new() -> Self {
        Self
    }
}

#[derive(Debug, Deserialize)]
struct ReadArgs {
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    from: Option<String>,
    #[serde(default)]
    to: Option<String>,
}

#[async_trait::async_trait]
impl Tool for CalendarReadTool {
    fn name(&self) -> &str {
        READ_NAME
    }

    fn description(&self) -> &str {
        "Read events from a workspace-local iCalendar (.ics) file, optionally limited to an RFC3339 range."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "Workspace-relative .ics path; defaults to .sbot/calendar.ics."
                },
                "from": {
                    "type": "string",
                    "description": "Optional inclusive RFC3339 lower bound on event start."
                },
                "to": {
                    "type": "string",
                    "description": "Optional inclusive RFC3339 upper bound on event start."
                }
            },
            "additionalProperties": false
        })
    }

    fn risk(&self, _args: &Value) -> RiskLevel {
        RiskLevel::R0
    }

    async fn start(&self, ctx: ToolContext, args: Value) -> Result<ToolStart, ToolError> {
        let args: ReadArgs = parse_args(READ_NAME, args)?;
        let path = args.path.as_deref().unwrap_or(DEFAULT_CALENDAR_PATH);
        let ws = resolve_workspace_path(&ctx.workspace_root, path)?;

        let (exists, text) = match tokio::fs::read_to_string(&ws.absolute).await {
            Ok(text) => (true, text),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => (false, String::new()),
            Err(err) if err.kind() == std::io::ErrorKind::InvalidData => {
                return Err(ToolError::invalid(
                    READ_NAME,
                    format!("calendar is not valid UTF-8: {}", ws.relative),
                ));
            }
            Err(err) => return Err(ToolError::io(ws.relative.clone(), err)),
        };
        let mut events = if exists {
            parse_ics(&text)?
        } else {
            Vec::new()
        };

        let from = parse_range_bound(READ_NAME, args.from.as_deref(), "from")?;
        let to = parse_range_bound(READ_NAME, args.to.as_deref(), "to")?;
        if let (Some(from), Some(to)) = (from, to)
            && from > to
        {
            return Err(ToolError::invalid(
                READ_NAME,
                "from must not be later than to",
            ));
        }
        events.retain(|event| {
            from.is_none_or(|from| event.start >= from) && to.is_none_or(|to| event.start <= to)
        });

        let total = events.len();
        let truncated = total > MAX_EVENTS;
        if truncated {
            events.truncate(MAX_EVENTS);
        }
        let content = serde_json::to_string_pretty(&events)
            .map_err(|err| ToolError::Internal(format!("serialize calendar events: {err}")))?;

        Ok(ToolStart::Completed(ToolOutput {
            content,
            metadata: json!({
                "path": ws.relative,
                "exists": exists,
                "count": events.len(),
                "total": total,
                "truncated": truncated,
                "from": from.map(|value| value.to_rfc3339()),
                "to": to.map(|value| value.to_rfc3339()),
            }),
            affected: None,
            preview: None,
            reversible: false,
            compensator: None,
            cost_micros: 0,
        }))
    }
}

fn parse_range_bound(
    tool: &str,
    raw: Option<&str>,
    field: &str,
) -> Result<Option<DateTime<Utc>>, ToolError> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    DateTime::parse_from_rfc3339(raw.trim())
        .map(|value| Some(value.with_timezone(&Utc)))
        .map_err(|err| {
            ToolError::invalid(tool, format!("invalid {field} RFC3339 timestamp: {err}"))
        })
}

// ---------------------------------------------------------------------------
// calendar.write
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Clone, Copy)]
pub struct CalendarWriteTool;

impl CalendarWriteTool {
    pub const fn new() -> Self {
        Self
    }
}

#[derive(Debug, Deserialize)]
struct WriteArgs {
    event: EventInput,
    #[serde(default)]
    path: Option<String>,
}

#[derive(Debug, Deserialize)]
struct EventInput {
    summary: String,
    start: String,
    #[serde(default)]
    end: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    location: Option<String>,
    #[serde(default)]
    alarm_minutes: Option<i64>,
    #[serde(default)]
    uid: Option<String>,
}

#[async_trait::async_trait]
impl Tool for CalendarWriteTool {
    fn name(&self) -> &str {
        WRITE_NAME
    }

    fn description(&self) -> &str {
        "Create or update a calendar event by UID in a workspace-local .ics file. The previous file is backed up for fs.restore."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "event": {
                    "type": "object",
                    "properties": {
                        "uid": {
                            "type": "string",
                            "description": "Optional event UID; generated when absent and used to update an existing event."
                        },
                        "summary": {
                            "type": "string",
                            "description": "Event title (non-empty)."
                        },
                        "start": {
                            "type": "string",
                            "description": "RFC3339 start time, or YYYY-MM-DD for an all-day event."
                        },
                        "end": {
                            "type": "string",
                            "description": "Optional RFC3339/date end. All-day events default to one day after start."
                        },
                        "description": {
                            "type": "string",
                            "description": "Optional event notes."
                        },
                        "location": {
                            "type": "string",
                            "description": "Optional location."
                        },
                        "alarm_minutes": {
                            "type": "integer",
                            "minimum": 0,
                            "maximum": MAX_ALARM_MINUTES,
                            "description": "Optional reminder offset in minutes before start; adds a VALARM."
                        }
                    },
                    "required": ["summary", "start"],
                    "additionalProperties": false
                },
                "path": {
                    "type": "string",
                    "description": "Workspace-relative .ics path; defaults to .sbot/calendar.ics."
                }
            },
            "required": ["event"],
            "additionalProperties": false
        })
    }

    fn risk(&self, _args: &Value) -> RiskLevel {
        RiskLevel::R1
    }

    async fn start(&self, ctx: ToolContext, args: Value) -> Result<ToolStart, ToolError> {
        let args: WriteArgs = parse_args(WRITE_NAME, args)?;
        let event = build_event(&args.event)?;
        let path = args.path.as_deref().unwrap_or(DEFAULT_CALENDAR_PATH);

        let _guard = CALENDAR_LOCK.lock().await;
        let (ws, mut document) = read_document(&ctx, path, WRITE_NAME).await?;

        let block = render_event(&event);
        let mut updated = false;
        let mut replaced = false;
        for existing in &mut document.events {
            if existing.uid.as_deref() == Some(event.uid.as_str()) {
                existing.lines = block.clone();
                updated = true;
                replaced = true;
                break;
            }
        }
        if !replaced {
            document.events.push(RawEvent {
                uid: Some(event.uid.clone()),
                lines: block,
            });
        }
        let event_count = document.events.len();
        let bytes = render_document(&document);
        let outcome = write_reversible(&ctx, &ws, &bytes, WRITE_NAME).await?;

        let content = serde_json::to_string_pretty(&event)
            .map_err(|err| ToolError::Internal(format!("serialize event: {err}")))?;
        Ok(ToolStart::Completed(ToolOutput {
            content,
            metadata: json!({
                "path": ws.relative,
                "uid": event.uid,
                "event_created": !updated,
                "event_updated": updated,
                "event_count": event_count,
                "bytes_written": outcome.bytes_written,
                "created": outcome.created,
                "previous_sha256": outcome.previous_sha256,
                "previous_size": outcome.previous_size,
                "backup_path": outcome.backup_path,
            }),
            affected: Some(ws.relative),
            preview: Some(format!(
                "{} event {} ({})",
                if updated { "updated" } else { "created" },
                event.uid,
                event.summary
            )),
            reversible: true,
            compensator: Some(RESTORE_NAME.to_owned()),
            cost_micros: 0,
        }))
    }
}

fn build_event(input: &EventInput) -> Result<CalendarEvent, ToolError> {
    let summary = input.summary.trim();
    if summary.is_empty() {
        return Err(ToolError::invalid(
            WRITE_NAME,
            "event.summary must not be empty",
        ));
    }
    if summary.len() > MAX_SUMMARY_BYTES {
        return Err(ToolError::invalid(
            WRITE_NAME,
            format!("event.summary exceeds {MAX_SUMMARY_BYTES} bytes"),
        ));
    }
    let description = input
        .description
        .as_ref()
        .map(|value| value.trim_end().to_owned())
        .filter(|value| !value.is_empty());
    if description
        .as_ref()
        .is_some_and(|value| value.len() > MAX_DESCRIPTION_BYTES)
    {
        return Err(ToolError::invalid(
            WRITE_NAME,
            format!("event.description exceeds {MAX_DESCRIPTION_BYTES} bytes"),
        ));
    }
    let location = input
        .location
        .as_ref()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    if location
        .as_ref()
        .is_some_and(|value| value.len() > MAX_LOCATION_BYTES)
    {
        return Err(ToolError::invalid(
            WRITE_NAME,
            format!("event.location exceeds {MAX_LOCATION_BYTES} bytes"),
        ));
    }

    let (start, all_day) = parse_input_datetime(WRITE_NAME, &input.start, "event.start")?;
    let end = match input.end.as_deref() {
        Some(raw) => {
            let (end, end_is_date) = parse_input_datetime(WRITE_NAME, raw, "event.end")?;
            if all_day != end_is_date {
                return Err(ToolError::invalid(
                    WRITE_NAME,
                    "event.start and event.end must both be dates or both be timestamps",
                ));
            }
            Some(end)
        }
        None if all_day => Some(start + chrono::Duration::days(1)),
        None => None,
    };
    if let Some(end) = end
        && (end < start || (all_day && end == start))
    {
        return Err(ToolError::invalid(
            WRITE_NAME,
            "event.end must be after event.start",
        ));
    }

    let alarm_minutes = match input.alarm_minutes {
        Some(minutes) if !(0..=MAX_ALARM_MINUTES).contains(&minutes) => {
            return Err(ToolError::invalid(
                WRITE_NAME,
                format!("event.alarm_minutes must be between 0 and {MAX_ALARM_MINUTES}"),
            ));
        }
        Some(0) => None,
        other => other,
    };
    let uid = match input.uid.as_deref().map(str::trim) {
        Some("") => {
            return Err(ToolError::invalid(
                WRITE_NAME,
                "event.uid must not be empty when provided",
            ));
        }
        Some(uid) => {
            if uid.len() > MAX_UID_BYTES {
                return Err(ToolError::invalid(
                    WRITE_NAME,
                    format!("event.uid exceeds {MAX_UID_BYTES} bytes"),
                ));
            }
            if uid.chars().any(char::is_control) {
                return Err(ToolError::invalid(
                    WRITE_NAME,
                    "event.uid must not contain control characters",
                ));
            }
            uid.to_owned()
        }
        None => ulid::Ulid::new().to_string(),
    };

    Ok(CalendarEvent {
        uid,
        summary: summary.to_owned(),
        start,
        end,
        all_day,
        description,
        location,
        alarm_minutes,
        dtstamp: Some(Utc::now()),
    })
}

fn parse_input_datetime(
    tool: &str,
    raw: &str,
    field: &str,
) -> Result<(DateTime<Utc>, bool), ToolError> {
    let raw = raw.trim();
    if raw.len() == 10 && raw.as_bytes().get(4) == Some(&b'-') {
        let date = NaiveDate::parse_from_str(raw, "%Y-%m-%d").map_err(|err| {
            ToolError::invalid(tool, format!("invalid {field} date {raw:?}: {err}"))
        })?;
        let midnight = date
            .and_hms_opt(0, 0, 0)
            .ok_or_else(|| ToolError::invalid(tool, format!("invalid {field} date {raw:?}")))?;
        return Ok((midnight.and_utc(), true));
    }
    if let Ok(value) = DateTime::parse_from_rfc3339(raw) {
        return Ok((value.with_timezone(&Utc), false));
    }
    // Be permissive about a missing offset: treat the value as UTC.
    for format in ["%Y-%m-%dT%H:%M:%S", "%Y-%m-%dT%H:%M"] {
        if let Ok(value) = NaiveDateTime::parse_from_str(raw, format) {
            return Ok((value.and_utc(), false));
        }
    }
    Err(ToolError::invalid(
        tool,
        format!("invalid {field} timestamp {raw:?}; expected RFC3339 or YYYY-MM-DD"),
    ))
}

// ---------------------------------------------------------------------------
// calendar.delete
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Clone, Copy)]
pub struct CalendarDeleteTool;

impl CalendarDeleteTool {
    pub const fn new() -> Self {
        Self
    }
}

#[derive(Debug, Deserialize)]
struct DeleteArgs {
    uid: String,
    #[serde(default)]
    path: Option<String>,
}

#[async_trait::async_trait]
impl Tool for CalendarDeleteTool {
    fn name(&self) -> &str {
        DELETE_NAME
    }

    fn description(&self) -> &str {
        "Delete a calendar event by UID. The previous .ics file is backed up for fs.restore."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "uid": {
                    "type": "string",
                    "description": "UID of the event to remove."
                },
                "path": {
                    "type": "string",
                    "description": "Workspace-relative .ics path; defaults to .sbot/calendar.ics."
                }
            },
            "required": ["uid"],
            "additionalProperties": false
        })
    }

    fn risk(&self, _args: &Value) -> RiskLevel {
        RiskLevel::R1
    }

    async fn start(&self, ctx: ToolContext, args: Value) -> Result<ToolStart, ToolError> {
        let args: DeleteArgs = parse_args(DELETE_NAME, args)?;
        let uid = args.uid.trim();
        if uid.is_empty() {
            return Err(ToolError::invalid(DELETE_NAME, "uid must not be empty"));
        }
        let path = args.path.as_deref().unwrap_or(DEFAULT_CALENDAR_PATH);

        let _guard = CALENDAR_LOCK.lock().await;
        let (ws, mut document) = read_document(&ctx, path, DELETE_NAME).await?;
        let before = document.events.len();
        document
            .events
            .retain(|event| event.uid.as_deref() != Some(uid));
        if document.events.len() == before {
            return Err(ToolError::NotFound(format!("calendar event {uid}")));
        }
        let event_count = document.events.len();
        let bytes = render_document(&document);
        let outcome = write_reversible(&ctx, &ws, &bytes, DELETE_NAME).await?;

        Ok(ToolStart::Completed(ToolOutput {
            content: format!("deleted calendar event {uid} ({} remaining)", event_count),
            metadata: json!({
                "path": ws.relative,
                "uid": uid,
                "removed": true,
                "event_count": event_count,
                "bytes_written": outcome.bytes_written,
                "created": outcome.created,
                "previous_sha256": outcome.previous_sha256,
                "previous_size": outcome.previous_size,
                "backup_path": outcome.backup_path,
            }),
            affected: Some(ws.relative),
            preview: Some(format!("deleted event {uid}")),
            reversible: true,
            compensator: Some(RESTORE_NAME.to_owned()),
            cost_micros: 0,
        }))
    }
}

// ---------------------------------------------------------------------------
// calendar.upcoming
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Clone, Copy)]
pub struct CalendarUpcomingTool;

impl CalendarUpcomingTool {
    pub const fn new() -> Self {
        Self
    }
}

#[derive(Debug, Deserialize)]
struct UpcomingArgs {
    #[serde(default)]
    within_minutes: Option<i64>,
    #[serde(default)]
    path: Option<String>,
}

#[async_trait::async_trait]
impl Tool for CalendarUpcomingTool {
    fn name(&self) -> &str {
        UPCOMING_NAME
    }

    fn description(&self) -> &str {
        "List calendar events whose start or alarm falls within the next N minutes."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "within_minutes": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": MAX_WINDOW_MINUTES,
                    "description": "Look-ahead window in minutes (default 60)."
                },
                "path": {
                    "type": "string",
                    "description": "Workspace-relative .ics path; defaults to .sbot/calendar.ics."
                }
            },
            "additionalProperties": false
        })
    }

    fn risk(&self, _args: &Value) -> RiskLevel {
        RiskLevel::R0
    }

    async fn start(&self, ctx: ToolContext, args: Value) -> Result<ToolStart, ToolError> {
        let args: UpcomingArgs = parse_args(UPCOMING_NAME, args)?;
        let within_minutes = args.within_minutes.unwrap_or(60);
        if !(1..=MAX_WINDOW_MINUTES).contains(&within_minutes) {
            return Err(ToolError::invalid(
                UPCOMING_NAME,
                format!("within_minutes must be between 1 and {MAX_WINDOW_MINUTES}"),
            ));
        }
        let path = args.path.as_deref().unwrap_or(DEFAULT_CALENDAR_PATH);
        let ws = resolve_workspace_path(&ctx.workspace_root, path)?;
        let events = read_calendar_file(&ws.absolute).await?;
        let now = Utc::now();
        let mut upcoming = upcoming_events(
            &events,
            now,
            Duration::from_secs(within_minutes as u64 * 60),
        );
        let truncated = upcoming.len() > MAX_EVENTS;
        if truncated {
            upcoming.truncate(MAX_EVENTS);
        }
        let content = serde_json::to_string_pretty(&upcoming)
            .map_err(|err| ToolError::Internal(format!("serialize upcoming events: {err}")))?;

        Ok(ToolStart::Completed(ToolOutput {
            content,
            metadata: json!({
                "path": ws.relative,
                "count": upcoming.len(),
                "truncated": truncated,
                "within_minutes": within_minutes,
                "now": now.to_rfc3339(),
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
// ICS parsing
// ---------------------------------------------------------------------------

#[derive(Debug, Default)]
struct CalendarDocument {
    events: Vec<RawEvent>,
    others: Vec<Vec<String>>,
}

#[derive(Debug)]
struct RawEvent {
    uid: Option<String>,
    lines: Vec<String>,
}

#[derive(Debug)]
struct Property<'a> {
    name: &'a str,
    params: &'a str,
    value: &'a str,
}

fn unfold_lines(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for raw in text.lines() {
        if let Some(rest) = raw.strip_prefix(' ').or_else(|| raw.strip_prefix('\t')) {
            if let Some(last) = lines.last_mut() {
                last.push_str(rest);
            }
            continue;
        }
        if raw.is_empty() {
            continue;
        }
        lines.push(raw.to_owned());
    }
    lines
}

fn parse_property(line: &str) -> Option<Property<'_>> {
    let mut in_quotes = false;
    let mut colon = None;
    for (index, ch) in line.char_indices() {
        match ch {
            '"' => in_quotes = !in_quotes,
            ':' if !in_quotes => {
                colon = Some(index);
                break;
            }
            _ => {}
        }
    }
    let colon = colon?;
    let (head, rest) = line.split_at(colon);
    let value = &rest[1..];
    let (name, params) = match head.find(';') {
        Some(index) => (&head[..index], &head[index + 1..]),
        None => (head, ""),
    };
    let name = name.rsplit('.').next().unwrap_or(name).trim();
    if name.is_empty() {
        return None;
    }
    Some(Property {
        name,
        params,
        value,
    })
}

fn component_name<'a>(line: &'a str, keyword: &str) -> Option<&'a str> {
    let (head, value) = line.split_once(':')?;
    let base = head.split_once(';').map_or(head, |(base, _)| base);
    if base.eq_ignore_ascii_case(keyword) {
        Some(value.trim())
    } else {
        None
    }
}

fn has_value_date(params: &str) -> bool {
    params.split(';').any(|part| {
        let mut pair = part.splitn(2, '=');
        let key = pair.next().unwrap_or_default().trim();
        let value = pair.next().unwrap_or_default().trim();
        key.eq_ignore_ascii_case("VALUE") && value.eq_ignore_ascii_case("DATE")
    })
}

fn unescape_text(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('n' | 'N') => out.push('\n'),
            Some(',') => out.push(','),
            Some(';') => out.push(';'),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

fn escape_text(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' | '\r' => out.push_str("\\n"),
            ',' => out.push_str("\\,"),
            ';' => out.push_str("\\;"),
            other => out.push(other),
        }
    }
    out
}

fn parse_ics_datetime(value: &str, date_hint: bool) -> Result<(DateTime<Utc>, bool), ToolError> {
    let raw = value.trim();
    if raw.is_empty() {
        return Err(ToolError::invalid("calendar", "empty date-time value"));
    }
    let date_only = date_hint || (raw.len() == 8 && raw.chars().all(|ch| ch.is_ascii_digit()));
    if date_only {
        let date = NaiveDate::parse_from_str(raw, "%Y%m%d").map_err(|err| {
            ToolError::invalid("calendar", format!("invalid all-day date {raw:?}: {err}"))
        })?;
        let midnight = date
            .and_hms_opt(0, 0, 0)
            .ok_or_else(|| ToolError::invalid("calendar", format!("invalid date {raw:?}")))?;
        return Ok((midnight.and_utc(), true));
    }
    if let Some(stripped) = raw.strip_suffix('Z').or_else(|| raw.strip_suffix('z')) {
        let naive = parse_naive_datetime(raw, stripped)?;
        return Ok((naive.and_utc(), false));
    }
    if let Ok(parsed) = DateTime::parse_from_str(raw, "%Y%m%dT%H%M%S%z") {
        return Ok((parsed.with_timezone(&Utc), false));
    }
    let naive = parse_naive_datetime(raw, raw)?;
    Ok((naive.and_utc(), false))
}

fn parse_naive_datetime(original: &str, value: &str) -> Result<NaiveDateTime, ToolError> {
    for format in ["%Y%m%dT%H%M%S", "%Y%m%dT%H%M"] {
        if let Ok(parsed) = NaiveDateTime::parse_from_str(value, format) {
            return Ok(parsed);
        }
    }
    Err(ToolError::invalid(
        "calendar",
        format!("invalid ICS date-time {original:?}"),
    ))
}

fn parse_trigger_minutes(value: &str) -> Option<i64> {
    let raw = value.trim();
    if raw.is_empty() {
        return None;
    }
    let (sign, rest) = match raw.as_bytes().first()? {
        b'-' => (-1_i64, &raw[1..]),
        b'+' => (1_i64, &raw[1..]),
        _ => (1_i64, raw),
    };
    let rest = rest.strip_prefix('P').or_else(|| rest.strip_prefix('p'))?;
    let mut total = 0_i64;
    let mut number = 0_i64;
    let mut digits = false;
    for ch in rest.chars() {
        if ch.is_ascii_digit() {
            let digit = i64::from(ch as u8 - b'0');
            number = number.checked_mul(10)?.checked_add(digit)?;
            digits = true;
            continue;
        }
        if ch == 'T' || ch == 't' {
            continue;
        }
        if !digits {
            return None;
        }
        let factor = match ch.to_ascii_uppercase() {
            'W' => 7 * 24 * 60,
            'D' => 24 * 60,
            'H' => 60,
            'M' => 1,
            'S' => 0,
            _ => return None,
        };
        total = total.checked_add(number.checked_mul(factor)?)?;
        number = 0;
        digits = false;
    }
    if digits {
        return None;
    }
    Some(-sign * total)
}

fn parse_document(text: &str) -> Result<CalendarDocument, ToolError> {
    let lines = unfold_lines(text);
    if lines.is_empty() {
        return Ok(CalendarDocument::default());
    }
    let mut document = CalendarDocument::default();
    let mut in_calendar = false;
    let mut saw_calendar = false;
    let mut index = 0;
    while index < lines.len() {
        let line = &lines[index];
        if let Some(name) = component_name(line, "BEGIN") {
            if name.eq_ignore_ascii_case("VCALENDAR") {
                in_calendar = true;
                saw_calendar = true;
                index += 1;
                continue;
            }
            if in_calendar {
                let (block, next) = collect_component(&lines, index);
                if name.eq_ignore_ascii_case("VEVENT") {
                    let uid = raw_event_uid(&block);
                    document.events.push(RawEvent { uid, lines: block });
                } else {
                    document.others.push(block);
                }
                index = next;
                continue;
            }
        }
        if component_name(line, "END").is_some_and(|name| name.eq_ignore_ascii_case("VCALENDAR")) {
            in_calendar = false;
        }
        index += 1;
    }
    if !saw_calendar {
        return Err(ToolError::invalid("calendar", "missing BEGIN:VCALENDAR"));
    }
    Ok(document)
}

fn collect_component(lines: &[String], start: usize) -> (Vec<String>, usize) {
    let mut block = Vec::new();
    let mut depth = 0_usize;
    for (offset, line) in lines[start..].iter().enumerate() {
        block.push(line.clone());
        if component_name(line, "BEGIN").is_some() {
            depth += 1;
        } else if component_name(line, "END").is_some() {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return (block, start + offset + 1);
            }
        }
    }
    (block, lines.len())
}

fn raw_event_uid(lines: &[String]) -> Option<String> {
    lines.iter().find_map(|line| {
        let property = parse_property(line)?;
        if !property.name.eq_ignore_ascii_case("UID") {
            return None;
        }
        let uid = unescape_text(property.value).trim().to_owned();
        (!uid.is_empty()).then_some(uid)
    })
}

fn parse_event(lines: &[String]) -> Result<CalendarEvent, ToolError> {
    let mut uid = None;
    let mut summary = None;
    let mut description = None;
    let mut location = None;
    let mut start = None;
    let mut end = None;
    let mut dtstamp = None;
    let mut alarm_minutes = None;
    let mut in_alarm = false;

    for line in lines {
        if let Some(name) = component_name(line, "BEGIN") {
            if name.eq_ignore_ascii_case("VALARM") {
                in_alarm = true;
            }
            continue;
        }
        if let Some(name) = component_name(line, "END") {
            if name.eq_ignore_ascii_case("VALARM") {
                in_alarm = false;
            }
            continue;
        }
        let Some(property) = parse_property(line) else {
            continue;
        };
        if in_alarm {
            if property.name.eq_ignore_ascii_case("TRIGGER") && alarm_minutes.is_none() {
                alarm_minutes = parse_trigger_minutes(property.value);
            }
            continue;
        }
        if property.name.eq_ignore_ascii_case("UID") {
            let value = unescape_text(property.value).trim().to_owned();
            if !value.is_empty() {
                uid = Some(value);
            }
        } else if property.name.eq_ignore_ascii_case("SUMMARY") {
            summary = Some(unescape_text(property.value));
        } else if property.name.eq_ignore_ascii_case("DESCRIPTION") {
            description = Some(unescape_text(property.value));
        } else if property.name.eq_ignore_ascii_case("LOCATION") {
            location = Some(unescape_text(property.value));
        } else if property.name.eq_ignore_ascii_case("DTSTART") {
            start = Some((
                property.value.trim().to_owned(),
                has_value_date(property.params),
            ));
        } else if property.name.eq_ignore_ascii_case("DTEND") {
            end = Some((
                property.value.trim().to_owned(),
                has_value_date(property.params),
            ));
        } else if property.name.eq_ignore_ascii_case("DTSTAMP") {
            let (parsed, _) = parse_ics_datetime(property.value, false)?;
            dtstamp = Some(parsed);
        }
    }

    let (start_raw, start_date) = start.ok_or_else(|| {
        ToolError::invalid(
            "calendar",
            format!(
                "VEVENT is missing DTSTART: {}",
                uid.as_deref().unwrap_or("<no uid>")
            ),
        )
    })?;
    let (start, all_day) = parse_ics_datetime(&start_raw, start_date)?;
    let end = match end {
        Some((raw, date_hint)) => Some(parse_ics_datetime(&raw, date_hint)?.0),
        None => None,
    };
    if end.is_some_and(|end| end < start) {
        return Err(ToolError::invalid(
            "calendar",
            format!(
                "VEVENT DTEND precedes DTSTART: {}",
                uid.as_deref().unwrap_or("<no uid>")
            ),
        ));
    }

    let summary = summary.unwrap_or_default();
    let uid = uid.unwrap_or_else(|| synthetic_uid(&summary, start, end));
    Ok(CalendarEvent {
        uid,
        summary,
        start,
        end,
        all_day,
        description,
        location,
        alarm_minutes,
        dtstamp,
    })
}

fn synthetic_uid(summary: &str, start: DateTime<Utc>, end: Option<DateTime<Utc>>) -> String {
    let material = format!(
        "{summary}|{}|{}",
        start.to_rfc3339(),
        end.map(|value| value.to_rfc3339()).unwrap_or_default()
    );
    let digest = super::sha256_hex(material.as_bytes());
    format!("sbot-{}", &digest[..16])
}

// ---------------------------------------------------------------------------
// ICS rendering
// ---------------------------------------------------------------------------

fn format_utc(value: DateTime<Utc>) -> String {
    value.format("%Y%m%dT%H%M%SZ").to_string()
}

fn render_event(event: &CalendarEvent) -> Vec<String> {
    let mut lines = vec!["BEGIN:VEVENT".to_owned()];
    lines.push(format!("UID:{}", escape_text(&event.uid)));
    lines.push(format!(
        "DTSTAMP:{}",
        format_utc(event.dtstamp.unwrap_or_else(Utc::now))
    ));
    if event.all_day {
        lines.push(format!(
            "DTSTART;VALUE=DATE:{}",
            event.start.format("%Y%m%d")
        ));
        if let Some(end) = event.end {
            lines.push(format!("DTEND;VALUE=DATE:{}", end.format("%Y%m%d")));
        }
    } else {
        lines.push(format!("DTSTART:{}", format_utc(event.start)));
        if let Some(end) = event.end {
            lines.push(format!("DTEND:{}", format_utc(end)));
        }
    }
    lines.push(format!("SUMMARY:{}", escape_text(&event.summary)));
    if let Some(description) = &event.description {
        lines.push(format!("DESCRIPTION:{}", escape_text(description)));
    }
    if let Some(location) = &event.location {
        lines.push(format!("LOCATION:{}", escape_text(location)));
    }
    if let Some(minutes) = event.alarm_minutes.filter(|minutes| *minutes > 0) {
        lines.push("BEGIN:VALARM".to_owned());
        lines.push("ACTION:DISPLAY".to_owned());
        lines.push(format!("DESCRIPTION:{}", escape_text(&event.summary)));
        lines.push(format!("TRIGGER:-PT{minutes}M"));
        lines.push("END:VALARM".to_owned());
    }
    lines.push("END:VEVENT".to_owned());
    lines
}

fn fold_content_line(line: &str) -> String {
    let mut folded = String::with_capacity(line.len() + 8);
    let mut remaining = MAX_UNFOLDED_LINE_BYTES;
    for ch in line.chars() {
        let len = ch.len_utf8();
        if len > remaining {
            folded.push_str("\r\n ");
            remaining = MAX_UNFOLDED_LINE_BYTES - 1;
        }
        folded.push(ch);
        remaining -= len;
    }
    folded
}

fn render_document(document: &CalendarDocument) -> Vec<u8> {
    let mut out = String::new();
    out.push_str("BEGIN:VCALENDAR\r\n");
    out.push_str("VERSION:2.0\r\n");
    out.push_str("PRODID:-//SBOT//Calendar 0.1//EN\r\n");
    out.push_str("CALSCALE:GREGORIAN\r\n");
    for component in &document.others {
        for line in component {
            out.push_str(&fold_content_line(line));
            out.push_str("\r\n");
        }
    }
    for event in &document.events {
        for line in &event.lines {
            out.push_str(&fold_content_line(line));
            out.push_str("\r\n");
        }
    }
    out.push_str("END:VCALENDAR\r\n");
    out.into_bytes()
}

async fn read_document(
    ctx: &ToolContext,
    path: &str,
    tool: &str,
) -> Result<(WorkspacePath, CalendarDocument), ToolError> {
    let ws = resolve_workspace_path(&ctx.workspace_root, path)?;
    match tokio::fs::read_to_string(&ws.absolute).await {
        Ok(text) => Ok((ws, parse_document(&text)?)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            Ok((ws, CalendarDocument::default()))
        }
        Err(err) if err.kind() == std::io::ErrorKind::InvalidData => Err(ToolError::invalid(
            tool,
            format!("calendar is not valid UTF-8: {}", ws.relative),
        )),
        Err(err) => Err(ToolError::io(ws.relative.clone(), err)),
    }
}
