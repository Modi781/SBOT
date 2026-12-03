//! Acceptance coverage for M1-I7 attention governance: the default daily
//! interruption budget, DND and snooze behavior, and a readable, actionable
//! daily brief.

use chrono::{DateTime, Duration, Utc};

use sbot_domain::{
    Notification, NotificationCategory, NotificationId, NotificationState, WorkspaceId,
};
use sbot_engine::attention::{is_due, snooze_until};
use sbot_engine::{
    AttentionConfig, AttentionGate, DeliveryDecision, InterruptionRequest, SnoozeOption,
    build_brief,
};

fn at(rfc3339: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(rfc3339)
        .expect("valid timestamp")
        .with_timezone(&Utc)
}

fn notification(category: NotificationCategory, created_at: DateTime<Utc>) -> Notification {
    Notification {
        id: NotificationId::new(),
        workspace_id: WorkspaceId::new(),
        user_id: "local".to_owned(),
        category,
        priority: category.priority(),
        state: NotificationState::Queued,
        title: "Acceptance notification".to_owned(),
        body: "Body".to_owned(),
        why: "Because the acceptance suite says so".to_owned(),
        payload: serde_json::json!({}),
        created_at,
        read_at: None,
        snoozed_until: None,
        batch_id: None,
    }
}

#[test]
fn default_daily_budget_allows_five_interruptions_then_digests() {
    let mut gate = AttentionGate::new(AttentionConfig::default());
    let now = Utc::now();

    for index in 0..5 {
        let request = InterruptionRequest::new(NotificationCategory::NeedsInput);
        assert_eq!(
            gate.decide(&request, now),
            DeliveryDecision::Deliver,
            "interruption {} should be delivered",
            index + 1
        );
        gate.record_delivered(now);
    }
    assert_eq!(gate.delivered_today(), 5);
    assert_eq!(gate.remaining_today(), 0);

    let sixth = InterruptionRequest::new(NotificationCategory::NeedsInput);
    assert_eq!(gate.decide(&sixth, now), DeliveryDecision::Digest);

    // Completed work and deliberately silenced items never interrupt.
    assert_eq!(
        gate.decide(
            &InterruptionRequest::new(NotificationCategory::Completed),
            now
        ),
        DeliveryDecision::Digest
    );
    assert_eq!(
        gate.decide(
            &InterruptionRequest::new(NotificationCategory::Silenced),
            now
        ),
        DeliveryDecision::Silenced
    );
}

#[test]
fn dnd_suppresses_and_snooze_requeues() {
    let mut gate = AttentionGate::new(AttentionConfig {
        dnd_start: Some("22:00".to_owned()),
        dnd_end: Some("08:00".to_owned()),
        utc_offset_minutes: 0,
        ..AttentionConfig::default()
    });
    let late = at("2026-12-03T23:00:00Z");
    let midday = at("2026-12-03T12:00:00Z");
    let request = InterruptionRequest::new(NotificationCategory::NeedsDecision);

    assert!(gate.in_dnd(late));
    assert_eq!(gate.decide(&request, late), DeliveryDecision::Digest);
    assert!(!gate.in_dnd(midday));
    assert_eq!(gate.decide(&request, midday), DeliveryDecision::Deliver);

    // A snoozed notification is not due until the snooze expires.
    let mut snoozed = notification(NotificationCategory::NeedsInput, midday);
    snoozed.snoozed_until = Some(midday + Duration::hours(1));
    assert!(!is_due(&snoozed, midday));
    assert!(!is_due(&snoozed, midday + Duration::minutes(59)));
    assert!(is_due(&snoozed, midday + Duration::hours(1)));
    assert!(is_due(&snoozed, midday + Duration::hours(2)));

    assert_eq!(
        snooze_until(midday, SnoozeOption::Hours(1)),
        midday + Duration::hours(1)
    );
}

#[test]
fn brief_is_readable_and_actionable() {
    let now = Utc::now();
    let notifications = vec![
        notification(NotificationCategory::Completed, now),
        notification(NotificationCategory::Completed, now),
        notification(NotificationCategory::NeedsDecision, now),
        notification(NotificationCategory::Anomaly, now),
        notification(NotificationCategory::PendingApproval, now),
    ];

    let brief = build_brief(&notifications, 1_234, now);
    assert_eq!(brief.completed, 2);
    assert_eq!(brief.pending_decisions, 2);
    assert!(brief.pending_decisions >= 1);
    assert_eq!(brief.anomalies, 1);
    assert!(brief.anomalies >= 1);
    assert_eq!(brief.cost_micros, 1_234);

    // The summary must carry the counts and cost, and tell the user where to
    // act on the brief.
    assert!(brief.summary.contains("2 completed"), "{}", brief.summary);
    assert!(
        brief.summary.contains("2 waiting for you"),
        "{}",
        brief.summary
    );
    assert!(brief.summary.contains("1 anomalies"), "{}", brief.summary);
    assert!(brief.summary.contains("1234 micros"), "{}", brief.summary);
    assert!(
        brief
            .summary
            .contains("Open the console to review and act."),
        "{}",
        brief.summary
    );
}
