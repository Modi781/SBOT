//! Calendar (.ics) and timer store tools: parsing, reversibility, bounds and
//! registry contracts.

use std::path::Path;
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde_json::{Value, json};

use sbot_domain::RiskLevel;
use sbot_tools::{
    MAX_TIMERS, Timer, TimerStore, ToolContext, ToolError, ToolOutput, ToolRegistry, due_timers,
    mark_fired, parse_ics,
};

fn context(root: &Path) -> ToolContext {
    ToolContext::builder(root)
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap()
}

async fn write_event(
    registry: &ToolRegistry,
    ctx: &ToolContext,
    path: &str,
    event: Value,
) -> ToolOutput {
    registry
        .execute(
            "calendar.write",
            ctx.clone(),
            json!({ "path": path, "event": event }),
        )
        .await
        .unwrap()
}

async fn read_events(
    registry: &ToolRegistry,
    ctx: &ToolContext,
    path: &str,
) -> (Vec<Value>, Value) {
    let output = registry
        .execute("calendar.read", ctx.clone(), json!({ "path": path }))
        .await
        .unwrap();
    let events = serde_json::from_str(&output.content).unwrap();
    (events, output.metadata)
}

async fn read_timers(registry: &ToolRegistry, ctx: &ToolContext, args: Value) -> Vec<Timer> {
    let output = registry
        .execute("timer.list", ctx.clone(), args)
        .await
        .unwrap();
    serde_json::from_str(&output.content).unwrap()
}

fn timer(id: &str, due_at: DateTime<Utc>, fired: bool) -> Timer {
    Timer {
        id: id.to_owned(),
        title: id.to_owned(),
        prompt: format!("prompt for {id}"),
        due_at,
        created_at: due_at - chrono::Duration::minutes(1),
        fired,
    }
}

// ---------------------------------------------------------------------------
// Calendar
// ---------------------------------------------------------------------------

#[tokio::test]
async fn calendar_ics_roundtrip_cjk_escapes_all_day_and_alarm() {
    let dir = tempfile::tempdir().unwrap();
    let registry = ToolRegistry::builtin();
    let ctx = context(dir.path());
    let long_description = format!(
        "第一行\n第二行, 逗号; 分号 \\ 反斜杠 {}",
        "长描述".repeat(40)
    );

    let created = write_event(
        &registry,
        &ctx,
        "calendar.ics",
        json!({
            "uid": "event-1",
            "summary": "设计评审 & 发布会",
            "start": "2026-12-04T09:30:00Z",
            "end": "2026-12-04T10:30:00Z",
            "description": long_description,
            "location": "会议室 A, 3F",
            "alarm_minutes": 15,
        }),
    )
    .await;
    assert!(created.reversible);
    assert_eq!(created.compensator.as_deref(), Some("fs.restore"));
    assert_eq!(created.affected.as_deref(), Some("calendar.ics"));
    assert_eq!(created.metadata["event_created"].as_bool(), Some(true));
    assert_eq!(created.metadata["event_updated"].as_bool(), Some(false));
    let backup = created.metadata["backup_path"].as_str().unwrap();
    assert!(backup.starts_with(".sbot/undo/"));
    assert!(dir.path().join(backup).is_file());

    write_event(
        &registry,
        &ctx,
        "calendar.ics",
        json!({
            "uid": "allday-1",
            "summary": "全天休息",
            "start": "2026-12-05",
        }),
    )
    .await;

    let (events, metadata) = read_events(&registry, &ctx, "calendar.ics").await;
    assert_eq!(events.len(), 2);
    assert_eq!(metadata["count"].as_u64(), Some(2));
    assert_eq!(metadata["total"].as_u64(), Some(2));
    assert_eq!(metadata["truncated"].as_bool(), Some(false));

    let first = &events[0];
    assert_eq!(first["uid"], "event-1");
    assert_eq!(first["summary"], "设计评审 & 发布会");
    assert_eq!(first["description"], long_description);
    assert_eq!(first["location"], "会议室 A, 3F");
    assert_eq!(first["alarm_minutes"], 15);
    assert_eq!(first["all_day"], false);
    assert_eq!(first["start"], "2026-12-04T09:30:00Z");
    assert_eq!(first["end"], "2026-12-04T10:30:00Z");

    let second = &events[1];
    assert_eq!(second["uid"], "allday-1");
    assert_eq!(second["summary"], "全天休息");
    assert_eq!(second["all_day"], true);
    assert_eq!(second["start"], "2026-12-05T00:00:00Z");
    assert_eq!(second["end"], "2026-12-06T00:00:00Z");

    // RFC 5545 folding: no content line may exceed 75 octets.
    let raw = std::fs::read_to_string(dir.path().join("calendar.ics")).unwrap();
    for line in raw.lines() {
        assert!(
            line.len() <= 75,
            "unfolded line is {} bytes: {line}",
            line.len()
        );
    }
    assert!(raw.contains("BEGIN:VALARM"));
    assert!(raw.contains("TRIGGER:-PT15M"));
}

#[tokio::test]
async fn calendar_update_by_uid_delete_and_fs_restore() {
    let dir = tempfile::tempdir().unwrap();
    let registry = ToolRegistry::builtin();
    let ctx = context(dir.path());

    write_event(
        &registry,
        &ctx,
        "calendar.ics",
        json!({
            "uid": "keep-me",
            "summary": "Old title",
            "start": "2026-12-10T10:00:00Z",
        }),
    )
    .await;
    let updated = write_event(
        &registry,
        &ctx,
        "calendar.ics",
        json!({
            "uid": "keep-me",
            "summary": "New title",
            "start": "2026-12-10T11:00:00Z",
        }),
    )
    .await;
    assert_eq!(updated.metadata["event_updated"].as_bool(), Some(true));
    assert_eq!(updated.metadata["event_created"].as_bool(), Some(false));
    assert_eq!(updated.metadata["event_count"].as_u64(), Some(1));

    let (events, _) = read_events(&registry, &ctx, "calendar.ics").await;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["summary"], "New title");
    assert_eq!(events[0]["start"], "2026-12-10T11:00:00Z");

    // The update's backup restores the previous event.
    let backup = updated.metadata["backup_path"].as_str().unwrap().to_owned();
    let restored = registry
        .execute(
            "fs.restore",
            ctx.clone(),
            json!({ "backup": backup, "path": "calendar.ics" }),
        )
        .await
        .unwrap();
    assert_eq!(restored.metadata["restored"].as_bool(), Some(true));
    let (events, _) = read_events(&registry, &ctx, "calendar.ics").await;
    assert_eq!(events[0]["summary"], "Old title");

    // Delete removes the event and keeps a backup.
    let deleted = registry
        .execute(
            "calendar.delete",
            ctx.clone(),
            json!({ "uid": "keep-me", "path": "calendar.ics" }),
        )
        .await
        .unwrap();
    assert!(deleted.reversible);
    assert_eq!(deleted.compensator.as_deref(), Some("fs.restore"));
    assert_eq!(deleted.metadata["removed"].as_bool(), Some(true));
    assert_eq!(deleted.metadata["event_count"].as_u64(), Some(0));
    let delete_backup = deleted.metadata["backup_path"].as_str().unwrap().to_owned();
    let (events, _) = read_events(&registry, &ctx, "calendar.ics").await;
    assert!(events.is_empty());

    let err = registry
        .execute(
            "calendar.delete",
            ctx.clone(),
            json!({ "uid": "keep-me", "path": "calendar.ics" }),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, ToolError::NotFound(_)));

    // Restoring the delete backup brings the event back.
    registry
        .execute(
            "fs.restore",
            ctx.clone(),
            json!({ "backup": delete_backup, "path": "calendar.ics" }),
        )
        .await
        .unwrap();
    let (events, _) = read_events(&registry, &ctx, "calendar.ics").await;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["summary"], "Old title");
}

#[tokio::test]
async fn calendar_first_write_backup_deletes_file_on_restore() {
    let dir = tempfile::tempdir().unwrap();
    let registry = ToolRegistry::builtin();
    let ctx = context(dir.path());

    let created = write_event(
        &registry,
        &ctx,
        "fresh.ics",
        json!({
            "uid": "fresh",
            "summary": "Fresh",
            "start": "2026-12-11T08:00:00Z",
        }),
    )
    .await;
    assert_eq!(created.metadata["created"].as_bool(), Some(true));
    let backup = created.metadata["backup_path"].as_str().unwrap().to_owned();
    assert!(dir.path().join("fresh.ics").is_file());

    let restored = registry
        .execute(
            "fs.restore",
            ctx.clone(),
            json!({ "backup": backup, "path": "fresh.ics" }),
        )
        .await
        .unwrap();
    assert_eq!(restored.metadata["removed"].as_bool(), Some(true));
    assert!(!dir.path().join("fresh.ics").exists());
}

#[tokio::test]
async fn calendar_rejects_path_escape() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path().join("ws");
    std::fs::create_dir(&workspace).unwrap();
    let registry = ToolRegistry::builtin();
    let ctx = context(&workspace);

    let cases = [
        ("calendar.read", json!({ "path": "../outside.ics" })),
        (
            "calendar.write",
            json!({
                "path": "../outside.ics",
                "event": { "summary": "x", "start": "2026-12-04T09:00:00Z" }
            }),
        ),
        (
            "calendar.delete",
            json!({ "uid": "x", "path": "../outside.ics" }),
        ),
        ("calendar.upcoming", json!({ "path": "../outside.ics" })),
    ];
    for (tool, args) in cases {
        let err = registry.execute(tool, ctx.clone(), args).await.unwrap_err();
        assert!(
            matches!(err, ToolError::PathOutsideWorkspace { .. }),
            "{tool}: {err:?}"
        );
    }
    assert!(!dir.path().join("outside.ics").exists());
}

#[tokio::test]
async fn calendar_upcoming_filters_start_or_alarm_window() {
    let dir = tempfile::tempdir().unwrap();
    let registry = ToolRegistry::builtin();
    let ctx = context(dir.path());
    let now = Utc::now();
    let at = |minutes: i64| (now + chrono::Duration::minutes(minutes)).to_rfc3339();

    write_event(
        &registry,
        &ctx,
        "calendar.ics",
        json!({
            "uid": "alarm-soon",
            "summary": "Alarm soon",
            "start": at(10),
            "alarm_minutes": 5,
        }),
    )
    .await;
    write_event(
        &registry,
        &ctx,
        "calendar.ics",
        json!({
            "uid": "start-soon",
            "summary": "Start soon",
            "start": at(30),
        }),
    )
    .await;
    write_event(
        &registry,
        &ctx,
        "calendar.ics",
        json!({
            "uid": "alarm-late",
            "summary": "Alarm later",
            "start": at(120),
            "alarm_minutes": 10,
        }),
    )
    .await;
    write_event(
        &registry,
        &ctx,
        "calendar.ics",
        json!({
            "uid": "far",
            "summary": "Far away",
            "start": at(180),
        }),
    )
    .await;

    let output = registry
        .execute(
            "calendar.upcoming",
            ctx.clone(),
            json!({ "path": "calendar.ics", "within_minutes": 60 }),
        )
        .await
        .unwrap();
    let events: Vec<Value> = serde_json::from_str(&output.content).unwrap();
    let uids: Vec<&str> = events
        .iter()
        .map(|event| event["uid"].as_str().unwrap())
        .collect();
    assert_eq!(uids, vec!["alarm-soon", "start-soon"]);

    let output = registry
        .execute(
            "calendar.upcoming",
            ctx,
            json!({ "path": "calendar.ics", "within_minutes": 20 }),
        )
        .await
        .unwrap();
    let events: Vec<Value> = serde_json::from_str(&output.content).unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["uid"], "alarm-soon");
}

#[test]
fn parse_ics_handles_folding_floating_time_and_offsets() {
    let text = concat!(
        "BEGIN:VCALENDAR\r\n",
        "VERSION:2.0\r\n",
        "BEGIN:VEVENT\r\n",
        "UID:floating\r\n",
        "DTSTART:20261204T093000\r\n",
        "SUMMARY:折行\r\n",
        " 文本\r\n",
        "END:VEVENT\r\n",
        "BEGIN:VEVENT\r\n",
        "UID:offset\r\n",
        "DTSTART:20261204T093000+0800\r\n",
        "SUMMARY:Offset\r\n",
        "END:VEVENT\r\n",
        "END:VCALENDAR\r\n",
    );
    let events = parse_ics(text).unwrap();
    assert_eq!(events.len(), 2);
    let offset = events.iter().find(|event| event.uid == "offset").unwrap();
    let floating = events.iter().find(|event| event.uid == "floating").unwrap();
    assert_eq!(offset.start.to_rfc3339(), "2026-12-04T01:30:00+00:00");
    assert_eq!(floating.start.to_rfc3339(), "2026-12-04T09:30:00+00:00");
    assert_eq!(floating.summary, "折行文本");
}

// ---------------------------------------------------------------------------
// Timers
// ---------------------------------------------------------------------------

#[test]
fn due_timers_selects_unfired_due_in_order() {
    let now = DateTime::parse_from_rfc3339("2026-12-03T12:00:00Z")
        .unwrap()
        .with_timezone(&Utc);
    let timers = vec![
        timer("future", now + chrono::Duration::seconds(1), false),
        timer("late", now - chrono::Duration::seconds(60), false),
        timer("exact", now, false),
        timer("fired", now - chrono::Duration::seconds(120), true),
    ];

    let due = due_timers(&timers, now);
    let ids: Vec<&str> = due.iter().map(|timer| timer.id.as_str()).collect();
    assert_eq!(ids, vec!["late", "exact"]);

    // Moving the clock back before every due time selects nothing.
    let earlier = now - chrono::Duration::seconds(180);
    assert!(due_timers(&timers, earlier).is_empty());
}

#[tokio::test]
async fn timer_create_list_cancel_are_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let registry = ToolRegistry::builtin();
    let ctx = context(dir.path());
    let before = Utc::now();

    let created = registry
        .execute(
            "timer.create",
            ctx.clone(),
            json!({
                "delay_seconds": 60,
                "prompt": "提醒我喝水",
                "title": "喝水",
            }),
        )
        .await
        .unwrap();
    assert!(!created.reversible);
    assert_eq!(created.affected.as_deref(), Some(".sbot/timers.json"));
    let id = created.metadata["id"].as_str().unwrap().to_owned();
    assert_eq!(created.metadata["fired"].as_bool(), Some(false));

    let timers = read_timers(&registry, &ctx, json!({})).await;
    assert_eq!(timers.len(), 1);
    assert_eq!(timers[0].id, id);
    assert_eq!(timers[0].title, "喝水");
    assert_eq!(timers[0].prompt, "提醒我喝水");
    assert!(!timers[0].fired);
    let due_at = DateTime::parse_from_rfc3339(created.metadata["due_at"].as_str().unwrap())
        .unwrap()
        .with_timezone(&Utc);
    assert!(due_at >= before + chrono::Duration::seconds(59));

    // The store is valid JSON and no temporary files are left behind.
    let raw = std::fs::read_to_string(dir.path().join(".sbot/timers.json")).unwrap();
    let persisted: Vec<Timer> = serde_json::from_str(&raw).unwrap();
    assert_eq!(persisted.len(), 1);
    let leftovers: Vec<String> = std::fs::read_dir(dir.path().join(".sbot"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains(".sbot-tmp-"))
        .collect();
    assert!(
        leftovers.is_empty(),
        "temp files left behind: {leftovers:?}"
    );

    let cancelled = registry
        .execute("timer.cancel", ctx.clone(), json!({ "id": id }))
        .await
        .unwrap();
    assert_eq!(cancelled.metadata["removed"].as_bool(), Some(true));
    assert_eq!(cancelled.affected.as_deref(), Some(".sbot/timers.json"));

    let again = registry
        .execute("timer.cancel", ctx.clone(), json!({ "id": id }))
        .await
        .unwrap();
    assert_eq!(again.metadata["removed"].as_bool(), Some(false));
    assert!(again.affected.is_none());
    assert!(read_timers(&registry, &ctx, json!({})).await.is_empty());
}

#[tokio::test]
async fn timer_create_validates_arguments() {
    let dir = tempfile::tempdir().unwrap();
    let registry = ToolRegistry::builtin();
    let ctx = context(dir.path());

    let cases = [
        json!({ "prompt": "x" }),
        json!({
            "delay_seconds": 60,
            "at": "2030-01-01T00:00:00Z",
            "prompt": "x"
        }),
        json!({ "delay_seconds": 0, "prompt": "x" }),
        json!({ "delay_seconds": 60, "prompt": "   " }),
        json!({ "delay_seconds": 60, "prompt": "x".repeat(20_001) }),
        json!({ "at": "2000-01-01T00:00:00Z", "prompt": "x" }),
        json!({ "at": "not-a-time", "prompt": "x" }),
    ];
    for args in cases {
        let err = registry
            .execute("timer.create", ctx.clone(), args.clone())
            .await
            .unwrap_err();
        assert!(
            matches!(err, ToolError::InvalidArguments { .. }),
            "{args}: {err:?}"
        );
    }
}

#[tokio::test]
async fn timer_mark_fired_via_helper_and_list_include_fired() {
    let dir = tempfile::tempdir().unwrap();
    let registry = ToolRegistry::builtin();
    let ctx = context(dir.path());
    let store = TimerStore::workspace(dir.path());
    let pending = timer(
        "timer-fired",
        Utc::now() - chrono::Duration::seconds(1),
        false,
    );
    store.create(pending.clone()).await.unwrap();

    let due = due_timers(&store.load().await.unwrap(), Utc::now());
    assert_eq!(due.len(), 1);
    let changed = mark_fired(
        dir.path().join(".sbot/timers.json"),
        std::slice::from_ref(&pending.id),
    )
    .await
    .unwrap();
    assert_eq!(changed, 1);
    assert!(due_timers(&store.load().await.unwrap(), Utc::now()).is_empty());

    let all = read_timers(&registry, &ctx, json!({ "include_fired": true })).await;
    assert_eq!(all.len(), 1);
    assert!(all[0].fired);
    assert!(read_timers(&registry, &ctx, json!({})).await.is_empty());
}

#[tokio::test]
async fn timer_store_corruption_is_a_clear_recoverable_error() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join(".sbot")).unwrap();
    std::fs::write(dir.path().join(".sbot/timers.json"), "{not json").unwrap();
    let registry = ToolRegistry::builtin();
    let ctx = context(dir.path());

    for (tool, args) in [
        ("timer.list", json!({})),
        (
            "timer.create",
            json!({ "delay_seconds": 60, "prompt": "x" }),
        ),
        ("timer.cancel", json!({ "id": "anything" })),
    ] {
        let err = registry.execute(tool, ctx.clone(), args).await.unwrap_err();
        match err {
            ToolError::InvalidArguments { message, .. } => {
                assert!(message.contains("corrupt"), "{tool}: {message}");
                assert!(message.contains("timers.json"), "{tool}: {message}");
                assert!(message.contains("recover"), "{tool}: {message}");
            }
            other => panic!("{tool}: unexpected error {other:?}"),
        }
    }

    // Recovery: removing the corrupt file lets a fresh timer be created.
    std::fs::remove_file(dir.path().join(".sbot/timers.json")).unwrap();
    registry
        .execute(
            "timer.create",
            ctx,
            json!({ "delay_seconds": 60, "prompt": "recovered" }),
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn timer_store_is_bounded_to_ten_thousand_entries() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join(".sbot")).unwrap();
    let now = Utc::now();
    let timers: Vec<Timer> = (0..MAX_TIMERS)
        .map(|index| Timer {
            id: format!("t{index}"),
            title: format!("timer {index}"),
            prompt: "prompt".to_owned(),
            due_at: now + chrono::Duration::seconds(index as i64 + 1),
            created_at: now,
            fired: false,
        })
        .collect();
    let encoded = serde_json::to_vec(&timers).unwrap();
    std::fs::write(dir.path().join(".sbot/timers.json"), encoded).unwrap();

    let registry = ToolRegistry::builtin();
    let ctx = context(dir.path());
    let err = registry
        .execute(
            "timer.create",
            ctx,
            json!({ "delay_seconds": 60, "prompt": "one too many" }),
        )
        .await
        .unwrap_err();
    match err {
        ToolError::InvalidArguments { message, .. } => {
            assert!(message.contains("full"), "{message}");
            assert!(message.contains(&MAX_TIMERS.to_string()), "{message}");
        }
        other => panic!("unexpected error {other:?}"),
    }
    assert_eq!(
        TimerStore::workspace(dir.path())
            .load()
            .await
            .unwrap()
            .len(),
        MAX_TIMERS
    );
}

// ---------------------------------------------------------------------------
// Registry
// ---------------------------------------------------------------------------

#[test]
fn registry_exposes_calendar_and_timer_tools_with_risks() {
    let registry = ToolRegistry::builtin();
    for name in [
        "calendar.read",
        "calendar.write",
        "calendar.delete",
        "calendar.upcoming",
        "timer.create",
        "timer.list",
        "timer.cancel",
    ] {
        assert!(registry.contains(name), "missing {name}");
        let definition = registry.definition(name).unwrap();
        assert_eq!(definition["name"], name);
        assert_eq!(definition["parameters"]["type"], "object");
    }

    assert_eq!(registry.risk("calendar.read", &json!({})), RiskLevel::R0);
    assert_eq!(
        registry.risk("calendar.upcoming", &json!({})),
        RiskLevel::R0
    );
    assert_eq!(registry.risk("calendar.write", &json!({})), RiskLevel::R1);
    assert_eq!(registry.risk("calendar.delete", &json!({})), RiskLevel::R1);
    assert_eq!(registry.risk("timer.create", &json!({})), RiskLevel::R1);
    assert_eq!(registry.risk("timer.list", &json!({})), RiskLevel::R0);
    assert_eq!(registry.risk("timer.cancel", &json!({})), RiskLevel::R1);
}
