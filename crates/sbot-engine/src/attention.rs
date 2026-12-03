//! Attention governance: interruption budget, DND, snooze windows and the
//! daily brief. This is pure logic so the engine and server can share it.

use chrono::{DateTime, Duration, FixedOffset, NaiveDate, Timelike, Utc};
use serde::{Deserialize, Serialize};

use sbot_domain::{Notification, NotificationCategory, Priority};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AttentionConfig {
    pub budget_per_day: usize,
    /// Local DND window, e.g. "22:00-08:00".
    pub dnd_start: Option<String>,
    pub dnd_end: Option<String>,
    /// Fixed local offset from UTC, in minutes (e.g. +480 for UTC+8).
    pub utc_offset_minutes: i32,
    pub snooze_hours: Vec<u64>,
}

impl Default for AttentionConfig {
    fn default() -> Self {
        Self {
            budget_per_day: 5,
            dnd_start: None,
            dnd_end: None,
            utc_offset_minutes: 0,
            snooze_hours: vec![1, 12, 24],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryDecision {
    /// Show immediately and count against the daily budget.
    Deliver,
    /// Fold into the daily brief without interrupting.
    Digest,
    /// Deliberately silent; do not count and do not brief unless asked.
    Silenced,
}

#[derive(Debug, Clone)]
pub struct InterruptionRequest {
    pub category: NotificationCategory,
    pub emergency: bool,
    pub reason: Option<String>,
}

impl InterruptionRequest {
    pub fn new(category: NotificationCategory) -> Self {
        Self {
            category,
            emergency: false,
            reason: None,
        }
    }

    pub fn emergency(category: NotificationCategory, reason: impl Into<String>) -> Self {
        Self {
            category,
            emergency: true,
            reason: Some(reason.into()),
        }
    }
}

#[derive(Debug, Clone)]
pub struct AttentionGate {
    config: AttentionConfig,
    day: NaiveDate,
    delivered_today: usize,
}

impl AttentionGate {
    pub fn new(config: AttentionConfig) -> Self {
        let now = Utc::now();
        let day = local_day(now, config.utc_offset_minutes);
        Self {
            config,
            day,
            delivered_today: 0,
        }
    }

    pub fn config(&self) -> &AttentionConfig {
        &self.config
    }

    pub fn delivered_today(&self) -> usize {
        self.delivered_today
    }

    pub fn remaining_today(&self) -> usize {
        self.config
            .budget_per_day
            .saturating_sub(self.delivered_today)
    }

    /// Decide whether a notification may interrupt now. The caller records a
    /// delivered interruption with `record_delivered` when it actually shows it.
    pub fn decide(
        &mut self,
        request: &InterruptionRequest,
        now: DateTime<Utc>,
    ) -> DeliveryDecision {
        self.roll_day(now);
        if request.category == NotificationCategory::Silenced {
            return DeliveryDecision::Silenced;
        }
        if request.category == NotificationCategory::Completed {
            // Completed work is informational; it belongs in the brief.
            return DeliveryDecision::Digest;
        }
        let emergency =
            request.emergency && request.reason.as_deref().is_some_and(|r| !r.is_empty());
        if emergency {
            return DeliveryDecision::Deliver;
        }
        if self.in_dnd(now) {
            return DeliveryDecision::Digest;
        }
        if self.delivered_today >= self.config.budget_per_day {
            return DeliveryDecision::Digest;
        }
        DeliveryDecision::Deliver
    }

    pub fn record_delivered(&mut self, now: DateTime<Utc>) {
        self.roll_day(now);
        self.delivered_today += 1;
    }

    pub fn in_dnd(&self, now: DateTime<Utc>) -> bool {
        match (&self.config.dnd_start, &self.config.dnd_end) {
            (Some(start), Some(end)) => {
                let (Some(start), Some(end)) = (parse_hhmm(start), parse_hhmm(end)) else {
                    return false;
                };
                let local = now + Duration::minutes(i64::from(self.config.utc_offset_minutes));
                let minute = local.hour() as u16 * 60 + local.minute() as u16;
                if start <= end {
                    minute >= start && minute < end
                } else {
                    // Overnight window, e.g. 22:00-08:00.
                    minute >= start || minute < end
                }
            }
            _ => false,
        }
    }

    fn roll_day(&mut self, now: DateTime<Utc>) {
        let day = local_day(now, self.config.utc_offset_minutes);
        if day != self.day {
            self.day = day;
            self.delivered_today = 0;
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InboxGroupCount {
    pub category: NotificationCategory,
    pub count: usize,
}

/// Group notifications in the fixed inbox order, excluding dismissed items.
pub fn group_inbox(notifications: &[Notification]) -> Vec<InboxGroupCount> {
    use NotificationCategory::*;
    let order = [
        NeedsDecision,
        NeedsInput,
        PendingApproval,
        Silenced,
        Completed,
        Anomaly,
    ];
    order
        .into_iter()
        .map(|category| InboxGroupCount {
            category,
            count: notifications
                .iter()
                .filter(|n| {
                    n.category == category && n.state != sbot_domain::NotificationState::Dismissed
                })
                .count(),
        })
        .collect()
}

/// Sort by "needs you": decision/anomaly first, then input/approval, then
/// informational items. Within a tier, newer items come first.
pub fn sort_by_need(notifications: &mut [Notification]) {
    fn rank(category: NotificationCategory) -> u8 {
        match category {
            NotificationCategory::NeedsDecision => 0,
            NotificationCategory::Anomaly => 1,
            NotificationCategory::NeedsInput => 2,
            NotificationCategory::PendingApproval => 3,
            NotificationCategory::Silenced => 4,
            NotificationCategory::Completed => 5,
        }
    }
    notifications.sort_by(|a, b| {
        rank(a.category)
            .cmp(&rank(b.category))
            .then_with(|| b.created_at.cmp(&a.created_at))
    });
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Brief {
    pub generated_at: DateTime<Utc>,
    pub completed: usize,
    pub pending_decisions: usize,
    pub anomalies: usize,
    pub cost_micros: u64,
    pub summary: String,
}

pub fn build_brief(
    notifications: &[Notification],
    cost_micros: u64,
    generated_at: DateTime<Utc>,
) -> Brief {
    let completed = notifications
        .iter()
        .filter(|n| n.category == NotificationCategory::Completed)
        .count();
    let pending_decisions = notifications
        .iter()
        .filter(|n| {
            matches!(
                n.category,
                NotificationCategory::NeedsDecision | NotificationCategory::PendingApproval
            )
        })
        .count();
    let anomalies = notifications
        .iter()
        .filter(|n| n.category == NotificationCategory::Anomaly)
        .count();
    let summary = format!(
        "{completed} completed, {pending_decisions} waiting for you, {anomalies} anomalies, \
         {cost_micros} micros spent. Open the console to review and act."
    );
    Brief {
        generated_at,
        completed,
        pending_decisions,
        anomalies,
        cost_micros,
        summary,
    }
}

/// Compute snooze-until for the documented options.
pub fn snooze_until(now: DateTime<Utc>, option: SnoozeOption) -> DateTime<Utc> {
    match option {
        SnoozeOption::Hours(hours) => now + Duration::hours(hours as i64),
        SnoozeOption::Tonight => {
            let local = now + Duration::hours(8);
            let date = local.date_naive();
            date.and_hms_opt(20, 0, 0)
                .map(|value| DateTime::from_naive_utc_and_offset(value, Utc))
                .filter(|value| *value > now)
                .unwrap_or_else(|| now + Duration::hours(12))
        }
        SnoozeOption::Tomorrow => {
            let date = (now + Duration::days(1)).date_naive();
            date.and_hms_opt(9, 0, 0)
                .map(|value| DateTime::from_naive_utc_and_offset(value, Utc))
                .unwrap_or_else(|| now + Duration::hours(24))
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnoozeOption {
    Hours(u64),
    Tonight,
    Tomorrow,
}

/// Whether a notification should surface now, considering snooze.
pub fn is_due(notification: &Notification, now: DateTime<Utc>) -> bool {
    if let Some(until) = notification.snoozed_until {
        return now >= until;
    }
    true
}

/// Priority ordering used by the inbox when two items share a category.
pub fn priority_rank(priority: Priority) -> u8 {
    match priority {
        Priority::Urgent => 0,
        Priority::High => 1,
        Priority::Normal => 2,
        Priority::Low => 3,
    }
}

fn local_day(now: DateTime<Utc>, offset_minutes: i32) -> NaiveDate {
    match FixedOffset::east_opt(offset_minutes.clamp(-1439, 1439) * 60) {
        Some(offset) => now.with_timezone(&offset).date_naive(),
        None => now.date_naive(),
    }
}

fn parse_hhmm(value: &str) -> Option<u16> {
    let (hour, minute) = value.trim().split_once(':')?;
    let hour: u16 = hour.parse().ok()?;
    let minute: u16 = minute.parse().ok()?;
    if hour > 23 || minute > 59 {
        return None;
    }
    Some(hour * 60 + minute)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sbot_domain::{NotificationId, NotificationState, WorkspaceId};

    fn notification(category: NotificationCategory, at: DateTime<Utc>) -> Notification {
        Notification {
            id: NotificationId::new(),
            workspace_id: WorkspaceId::new(),
            user_id: "local".to_owned(),
            category,
            priority: category.priority(),
            state: NotificationState::Queued,
            title: "test".to_owned(),
            body: "body".to_owned(),
            why: "because".to_owned(),
            payload: serde_json::json!({}),
            created_at: at,
            read_at: None,
            snoozed_until: None,
            batch_id: None,
        }
    }

    #[test]
    fn budget_allows_five_then_digests() {
        let mut gate = AttentionGate::new(AttentionConfig::default());
        let now = Utc::now();
        for _ in 0..5 {
            let request = InterruptionRequest::new(NotificationCategory::NeedsDecision);
            assert_eq!(gate.decide(&request, now), DeliveryDecision::Deliver);
            gate.record_delivered(now);
        }
        let request = InterruptionRequest::new(NotificationCategory::NeedsDecision);
        assert_eq!(gate.decide(&request, now), DeliveryDecision::Digest);
    }

    #[test]
    fn completed_and_silenced_do_not_interrupt() {
        let mut gate = AttentionGate::new(AttentionConfig::default());
        let now = Utc::now();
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
    fn emergency_overrides_budget_but_requires_reason() {
        let mut gate = AttentionGate::new(AttentionConfig {
            budget_per_day: 0,
            ..Default::default()
        });
        let now = Utc::now();
        assert_eq!(
            gate.decide(
                &InterruptionRequest::emergency(NotificationCategory::Anomaly, "security"),
                now
            ),
            DeliveryDecision::Deliver
        );
        assert_eq!(
            gate.decide(
                &InterruptionRequest {
                    category: NotificationCategory::Anomaly,
                    emergency: true,
                    reason: None,
                },
                now
            ),
            DeliveryDecision::Digest
        );
    }

    #[test]
    fn overnight_dnd_window_queues() {
        let mut gate = AttentionGate::new(AttentionConfig {
            dnd_start: Some("22:00".into()),
            dnd_end: Some("08:00".into()),
            ..Default::default()
        });
        let at_23 = DateTime::parse_from_rfc3339("2026-12-03T23:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let at_12 = DateTime::parse_from_rfc3339("2026-12-03T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        assert!(gate.in_dnd(at_23));
        assert!(!gate.in_dnd(at_12));
        let request = InterruptionRequest::new(NotificationCategory::NeedsDecision);
        assert_eq!(gate.decide(&request, at_23), DeliveryDecision::Digest);
        assert_eq!(gate.decide(&request, at_12), DeliveryDecision::Deliver);
    }

    #[test]
    fn groups_follow_fixed_order_and_hide_dismissed() {
        let now = Utc::now();
        let mut dismissed = notification(NotificationCategory::Anomaly, now);
        dismissed.state = NotificationState::Dismissed;
        let items = vec![
            notification(NotificationCategory::Completed, now),
            notification(NotificationCategory::Anomaly, now),
            dismissed,
        ];
        let groups = group_inbox(&items);
        assert_eq!(groups[0].category, NotificationCategory::NeedsDecision);
        assert_eq!(
            groups
                .iter()
                .find(|g| g.category == NotificationCategory::Anomaly)
                .unwrap()
                .count,
            1
        );
    }

    #[test]
    fn sort_puts_decisions_first() {
        let now = Utc::now();
        let mut items = vec![
            notification(NotificationCategory::Completed, now),
            notification(NotificationCategory::NeedsDecision, now),
        ];
        sort_by_need(&mut items);
        assert_eq!(items[0].category, NotificationCategory::NeedsDecision);
    }

    #[test]
    fn brief_counts_categories() {
        let now = Utc::now();
        let items = vec![
            notification(NotificationCategory::Completed, now),
            notification(NotificationCategory::NeedsDecision, now),
            notification(NotificationCategory::Anomaly, now),
        ];
        let brief = build_brief(&items, 1_500, now);
        assert_eq!(brief.completed, 1);
        assert_eq!(brief.pending_decisions, 1);
        assert_eq!(brief.anomalies, 1);
        assert_eq!(brief.cost_micros, 1_500);
    }

    #[test]
    fn snooze_windows_are_in_the_future() {
        let now = Utc::now();
        assert!(snooze_until(now, SnoozeOption::Hours(1)) > now);
        assert!(snooze_until(now, SnoozeOption::Tonight) > now);
        assert!(snooze_until(now, SnoozeOption::Tomorrow) > now);
    }

    #[test]
    fn snoozed_notification_is_not_due() {
        let now = Utc::now();
        let mut item = notification(NotificationCategory::NeedsInput, now);
        item.snoozed_until = Some(now + Duration::hours(1));
        assert!(!is_due(&item, now));
        assert!(is_due(&item, now + Duration::hours(2)));
    }
}
