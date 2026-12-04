//! Watch rules: declarative filters over inbound triggers and their actions.
//!
//! A watch is intentionally small and deterministic. It never calls a model:
//! channel/actor/keyword filters either match or do not, which makes every
//! decision reproducible from the stored watch plus the trigger and `watch_hits`
//! evaluation log.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ids::{TaskId, TriggerId, WatchHitId, WatchId, WorkspaceId};
use crate::{ChannelKind, DomainError, validate_text};

/// Maximum number of entries in one watch filter list.
pub const WATCH_FILTER_MAX_ITEMS: usize = 32;
/// Maximum length of one actor or keyword filter.
pub const WATCH_FILTER_MAX_CHARS: usize = 200;
/// Maximum length of a watch name or creator id.
pub const WATCH_TEXT_MAX_CHARS: usize = 200;
/// Largest hourly hit cap accepted by a watch (0 still means unlimited).
pub const WATCH_MAX_HITS_PER_HOUR_LIMIT: u32 = 1_000;

fn default_true() -> bool {
    true
}

fn default_payload() -> Value {
    Value::Object(Default::default())
}

/// What a matching watch does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WatchAction {
    /// Persist a `NeedsDecision` notification; normal routing continues.
    #[default]
    Notify,
    /// Create a task and bypass router/thread-direct routing.
    AutoTask,
    /// Record the hit and drop the trigger before routing.
    Ignore,
}

impl WatchAction {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Notify => "notify",
            Self::AutoTask => "auto_task",
            Self::Ignore => "ignore",
        }
    }

    pub fn from_wire(value: &str) -> Option<Self> {
        Some(match value {
            "notify" => Self::Notify,
            "auto_task" => Self::AutoTask,
            "ignore" => Self::Ignore,
            _ => return None,
        })
    }
}

/// Result recorded for one watch evaluation in `watch_hits.outcome`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WatchOutcome {
    /// A notification was created (Notify action).
    Notified,
    /// A task was created (AutoTask action).
    TaskCreated,
    /// The trigger was dropped (Ignore action).
    Ignored,
    /// The watch matched but the cooldown, a higher-priority action, the
    /// notification cap or the hourly hit cap prevented its side effect.
    Suppressed,
}

impl WatchOutcome {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Notified => "notified",
            Self::TaskCreated => "task_created",
            Self::Ignored => "ignored",
            Self::Suppressed => "suppressed",
        }
    }

    pub fn from_wire(value: &str) -> Option<Self> {
        Some(match value {
            "notified" => Self::Notified,
            "task_created" => Self::TaskCreated,
            "ignored" => Self::Ignored,
            "suppressed" => Self::Suppressed,
            _ => return None,
        })
    }
}

/// Operator verdict on one recorded watch hit.
///
/// Feedback is advisory: it is stored and audited but never mutates the rule.
/// Candidate suppression changes remain an explicit local decision (L2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WatchFeedback {
    /// The hit was a real match and the action was appropriate.
    Useful,
    /// The hit should not have matched (rule too broad, stale condition, ...).
    FalsePositive,
}

impl WatchFeedback {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Useful => "useful",
            Self::FalsePositive => "false_positive",
        }
    }

    pub fn from_wire(value: &str) -> Option<Self> {
        Some(match value {
            "useful" => Self::Useful,
            "false_positive" => Self::FalsePositive,
            _ => return None,
        })
    }
}

/// Deterministic filter set for a watch.
///
/// Semantics are AND across fields and OR inside list fields:
/// - empty `channel_kinds` / `actors` means "any";
/// - every `keywords_all` term must be a substring of the trigger text;
/// - at least one `keywords_any` term must be present when the list is set;
/// - actor comparison is always exact and case-insensitive;
/// - keyword comparison obeys `case_insensitive` (true by default).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchCondition {
    #[serde(default)]
    pub channel_kinds: Vec<ChannelKind>,
    #[serde(default)]
    pub actors: Vec<String>,
    #[serde(default)]
    pub keywords_all: Vec<String>,
    #[serde(default)]
    pub keywords_any: Vec<String>,
    #[serde(default = "default_true")]
    pub case_insensitive: bool,
}

impl Default for WatchCondition {
    fn default() -> Self {
        Self {
            channel_kinds: Vec::new(),
            actors: Vec::new(),
            keywords_all: Vec::new(),
            keywords_any: Vec::new(),
            case_insensitive: true,
        }
    }
}

impl WatchCondition {
    /// Trim filter entries, reject empty/oversized entries and de-duplicate
    /// exact repeats while preserving order.
    pub fn normalized(&self) -> Result<Self, DomainError> {
        Ok(Self {
            channel_kinds: self.channel_kinds.clone(),
            actors: normalize_terms("watch.actors", &self.actors)?,
            keywords_all: normalize_terms("watch.keywords_all", &self.keywords_all)?,
            keywords_any: normalize_terms("watch.keywords_any", &self.keywords_any)?,
            case_insensitive: self.case_insensitive,
        })
    }

    pub fn validate(&self) -> Result<(), DomainError> {
        if self.channel_kinds.len() > WATCH_FILTER_MAX_ITEMS {
            return Err(DomainError::Validation(format!(
                "watch.channel_kinds exceeds {WATCH_FILTER_MAX_ITEMS} entries"
            )));
        }
        for values in [&self.actors, &self.keywords_all, &self.keywords_any] {
            validate_terms(values)?;
        }
        Ok(())
    }

    /// Evaluate the condition. A missing actor fails an actor filter; a
    /// missing channel skips the channel filter so `watches.test` can exercise
    /// keyword/actor rules without inventing a channel.
    pub fn evaluate(
        &self,
        channel: Option<ChannelKind>,
        actor: Option<&str>,
        text: &str,
    ) -> WatchConditionEvaluation {
        if let Some(kind) = channel
            && !self.channel_kinds.is_empty()
            && !self.channel_kinds.contains(&kind)
        {
            return WatchConditionEvaluation::no(format!(
                "channel `{}` is not watched",
                kind.as_str()
            ));
        }

        if !self.actors.is_empty() {
            let Some(actor) = actor else {
                return WatchConditionEvaluation::no("actor is missing".to_owned());
            };
            let actor_lower = actor.to_lowercase();
            if !self
                .actors
                .iter()
                .any(|candidate| candidate.to_lowercase() == actor_lower)
            {
                return WatchConditionEvaluation::no(format!("actor `{actor}` is not watched"));
            }
        }

        let lowered;
        let haystack = if self.case_insensitive {
            lowered = text.to_lowercase();
            lowered.as_str()
        } else {
            text
        };

        for term in &self.keywords_all {
            if !contains_keyword(haystack, term, self.case_insensitive) {
                return WatchConditionEvaluation::no(format!("missing required keyword `{term}`"));
            }
        }
        if !self.keywords_any.is_empty()
            && !self
                .keywords_any
                .iter()
                .any(|term| contains_keyword(haystack, term, self.case_insensitive))
        {
            return WatchConditionEvaluation::no("none of the any-keywords matched".to_owned());
        }

        WatchConditionEvaluation::yes("condition matched")
    }

    pub fn matches(&self, channel: ChannelKind, actor: Option<&str>, text: &str) -> bool {
        self.evaluate(Some(channel), actor, text).matched
    }
}

fn contains_keyword(haystack: &str, term: &str, case_insensitive: bool) -> bool {
    if case_insensitive {
        haystack.contains(&term.to_lowercase())
    } else {
        haystack.contains(term)
    }
}

/// Deterministic result of one condition evaluation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchConditionEvaluation {
    pub matched: bool,
    pub reason: String,
}

impl WatchConditionEvaluation {
    fn yes(reason: impl Into<String>) -> Self {
        Self {
            matched: true,
            reason: reason.into(),
        }
    }

    fn no(reason: impl Into<String>) -> Self {
        Self {
            matched: false,
            reason: reason.into(),
        }
    }
}

fn normalize_terms(field: &str, values: &[String]) -> Result<Vec<String>, DomainError> {
    validate_terms_with_field(field, values)?;
    let mut out: Vec<String> = Vec::with_capacity(values.len());
    for raw in values {
        let term = raw.trim().to_owned();
        if !out.contains(&term) {
            out.push(term);
        }
    }
    Ok(out)
}

fn validate_terms(values: &[String]) -> Result<(), DomainError> {
    validate_terms_with_field("watch.term", values)
}

fn validate_terms_with_field(field: &str, values: &[String]) -> Result<(), DomainError> {
    if values.len() > WATCH_FILTER_MAX_ITEMS {
        return Err(DomainError::Validation(format!(
            "{field} exceeds {WATCH_FILTER_MAX_ITEMS} entries"
        )));
    }
    for raw in values {
        let term = raw.trim();
        if term.is_empty() {
            return Err(DomainError::Validation(format!(
                "{field} must not contain empty entries"
            )));
        }
        if term.chars().count() > WATCH_FILTER_MAX_CHARS {
            return Err(DomainError::Validation(format!(
                "{field} entries exceed {WATCH_FILTER_MAX_CHARS} characters"
            )));
        }
    }
    Ok(())
}

/// One persisted watch rule (`watches`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Watch {
    pub id: WatchId,
    pub workspace_id: WorkspaceId,
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub condition: WatchCondition,
    pub action: WatchAction,
    #[serde(default)]
    pub cooldown_secs: u64,
    /// Maximum actionable hits per rolling hour; 0 means unlimited.
    ///
    /// Suppressed hits never consume the quota, so a cooldown or priority
    /// suppression cannot extend the cap window.
    #[serde(default)]
    pub max_hits_per_hour: u32,
    pub created_by: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Watch {
    /// Validate the rule, including the name, creator and condition filters.
    pub fn validate(&self) -> Result<(), DomainError> {
        validate_text("watch.name", &self.name, WATCH_TEXT_MAX_CHARS)?;
        validate_text("watch.created_by", &self.created_by, WATCH_TEXT_MAX_CHARS)?;
        if self.max_hits_per_hour > WATCH_MAX_HITS_PER_HOUR_LIMIT {
            return Err(DomainError::Validation(format!(
                "watch.max_hits_per_hour exceeds {WATCH_MAX_HITS_PER_HOUR_LIMIT}"
            )));
        }
        self.condition.validate()
    }

    /// Trim and validate the mutable text fields. Returns a new value so the
    /// store can persist the canonical form.
    pub fn normalized(mut self) -> Result<Self, DomainError> {
        self.name = self.name.trim().to_owned();
        self.created_by = self.created_by.trim().to_owned();
        self.condition = self.condition.normalized()?;
        self.validate()?;
        Ok(self)
    }
}

/// One evaluation of a watch against a persisted trigger (`watch_hits`).
///
/// The table is append-only: suppressed and shadowed matches are recorded so a
/// later replay can explain every decision without re-running side effects.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchHit {
    pub id: WatchHitId,
    pub watch_id: WatchId,
    pub workspace_id: WorkspaceId,
    pub trigger_id: TriggerId,
    pub matched_at: DateTime<Utc>,
    pub action: WatchAction,
    pub outcome: WatchOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<TaskId>,
    /// Operator verdict, set after the fact through `watches.hit_feedback`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feedback: Option<WatchFeedback>,
    #[serde(default = "default_payload")]
    pub payload: Value,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn condition() -> WatchCondition {
        WatchCondition {
            channel_kinds: vec![ChannelKind::Cli],
            actors: vec!["Alice".to_owned()],
            keywords_all: vec!["deploy".to_owned()],
            keywords_any: vec!["failed".to_owned(), "error".to_owned()],
            case_insensitive: true,
        }
    }

    #[test]
    fn action_and_outcome_round_trip_wire_names() {
        for action in [
            WatchAction::Notify,
            WatchAction::AutoTask,
            WatchAction::Ignore,
        ] {
            assert_eq!(WatchAction::from_wire(action.as_str()), Some(action));
            let json = serde_json::to_string(&action).unwrap();
            assert_eq!(json, format!("\"{}\"", action.as_str()));
        }
        for outcome in [
            WatchOutcome::Notified,
            WatchOutcome::TaskCreated,
            WatchOutcome::Ignored,
            WatchOutcome::Suppressed,
        ] {
            assert_eq!(WatchOutcome::from_wire(outcome.as_str()), Some(outcome));
            let json = serde_json::to_string(&outcome).unwrap();
            assert_eq!(json, format!("\"{}\"", outcome.as_str()));
        }
        for feedback in [WatchFeedback::Useful, WatchFeedback::FalsePositive] {
            assert_eq!(WatchFeedback::from_wire(feedback.as_str()), Some(feedback));
            let json = serde_json::to_string(&feedback).unwrap();
            assert_eq!(json, format!("\"{}\"", feedback.as_str()));
        }
        assert_eq!(WatchFeedback::from_wire("maybe"), None);
    }

    #[test]
    fn condition_defaults_to_case_insensitive_and_any_channel() {
        let decoded: WatchCondition = serde_json::from_str("{}").unwrap();
        assert!(decoded.case_insensitive);
        assert!(decoded.matches(ChannelKind::Email, None, "anything"));
        let encoded = serde_json::to_value(WatchCondition::default()).unwrap();
        assert_eq!(encoded["case_insensitive"], serde_json::json!(true));
    }

    #[test]
    fn condition_matches_all_fields_and_keyword_groups() {
        let condition = condition();
        assert!(
            condition
                .evaluate(
                    Some(ChannelKind::Cli),
                    Some("alice"),
                    "Deploy failed on prod"
                )
                .matched
        );
        assert!(
            condition
                .evaluate(Some(ChannelKind::Cli), Some("ALICE"), "deploy ERROR")
                .matched
        );
        assert!(!condition.matches(ChannelKind::Email, Some("alice"), "deploy failed"));
        assert!(
            condition
                .evaluate(None, Some("alice"), "deploy failed")
                .matched,
            "an omitted channel skips the channel filter for watches.test"
        );
        assert!(!condition.matches(ChannelKind::Cli, Some("bob"), "deploy failed"));
        assert!(!condition.matches(ChannelKind::Cli, Some("alice"), "deploy ok"));
        assert!(!condition.matches(ChannelKind::Cli, Some("alice"), "rollback failed"));
    }

    #[test]
    fn condition_without_filters_matches_everything() {
        let condition = WatchCondition::default();
        assert!(condition.matches(ChannelKind::Webhook, None, ""));
        assert!(condition.matches(ChannelKind::Cli, Some("anyone"), "hello"));
    }

    #[test]
    fn case_sensitivity_can_be_toggled() {
        let mut condition = WatchCondition {
            keywords_all: vec!["Deploy".to_owned()],
            case_insensitive: false,
            ..Default::default()
        };
        assert!(!condition.matches(ChannelKind::Cli, None, "deploy now"));
        assert!(condition.matches(ChannelKind::Cli, None, "Deploy now"));
        condition.case_insensitive = true;
        assert!(condition.matches(ChannelKind::Cli, None, "deploy now"));
    }

    #[test]
    fn evaluate_explains_the_first_failed_filter() {
        let condition = condition();
        let result = condition.evaluate(Some(ChannelKind::Email), None, "deploy failed");
        assert!(!result.matched);
        assert_eq!(result.reason, "channel `email` is not watched");
        let result = condition.evaluate(Some(ChannelKind::Cli), None, "deploy failed");
        assert!(!result.matched);
        assert_eq!(result.reason, "actor is missing");
        let result = condition.evaluate(Some(ChannelKind::Cli), Some("alice"), "deploy now");
        assert!(!result.matched);
        assert_eq!(result.reason, "none of the any-keywords matched");
        let result = condition.evaluate(Some(ChannelKind::Cli), Some("alice"), "deploy failed");
        assert!(result.matched);
        assert_eq!(result.reason, "condition matched");
    }

    #[test]
    fn condition_validation_rejects_empty_and_oversized_terms() {
        let empty = WatchCondition {
            keywords_all: vec!["  ".to_owned()],
            ..Default::default()
        };
        assert!(empty.normalized().is_err());
        let oversized = WatchCondition {
            actors: vec!["a".repeat(WATCH_FILTER_MAX_CHARS + 1)],
            ..Default::default()
        };
        assert!(oversized.normalized().is_err());
        let too_many = WatchCondition {
            keywords_any: (0..=WATCH_FILTER_MAX_ITEMS)
                .map(|index| format!("term-{index}"))
                .collect(),
            ..Default::default()
        };
        assert!(too_many.validate().is_err());
    }

    #[test]
    fn normalized_trims_and_deduplicates_without_changing_semantics() {
        let condition = WatchCondition {
            actors: vec![" alice ".to_owned(), "alice".to_owned()],
            keywords_all: vec![" deploy ".to_owned()],
            ..Default::default()
        };
        let normalized = condition.normalized().unwrap();
        assert_eq!(normalized.actors, vec!["alice".to_owned()]);
        assert_eq!(normalized.keywords_all, vec!["deploy".to_owned()]);
    }

    #[test]
    fn watch_and_hit_serde_round_trip() {
        let now = Utc::now();
        let watch = Watch {
            id: WatchId::new(),
            workspace_id: WorkspaceId::new(),
            name: "Deploy failures".to_owned(),
            enabled: true,
            condition: condition(),
            action: WatchAction::AutoTask,
            cooldown_secs: 60,
            max_hits_per_hour: 12,
            created_by: "alice".to_owned(),
            created_at: now,
            updated_at: now,
        };
        assert!(watch.id.as_str().starts_with("wh_"));
        let encoded = serde_json::to_value(&watch).unwrap();
        assert_eq!(encoded["action"], "auto_task");
        assert_eq!(encoded["max_hits_per_hour"], 12);
        assert_eq!(encoded["condition"]["keywords_all"][0], "deploy");
        let decoded: Watch = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded, watch);

        let hit = WatchHit {
            id: WatchHitId::new(),
            watch_id: watch.id,
            workspace_id: watch.workspace_id,
            trigger_id: TriggerId::new(),
            matched_at: now,
            action: WatchAction::Notify,
            outcome: WatchOutcome::Suppressed,
            task_id: Some(TaskId::new()),
            feedback: Some(WatchFeedback::FalsePositive),
            payload: serde_json::json!({"reason": "cooldown"}),
        };
        assert!(hit.id.as_str().starts_with("whh_"));
        let encoded = serde_json::to_value(&hit).unwrap();
        assert_eq!(encoded["outcome"], "suppressed");
        assert_eq!(encoded["feedback"], "false_positive");
        let decoded: WatchHit = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded, hit);

        // Missing newer fields decode to their backwards-compatible defaults.
        let legacy: WatchHit = serde_json::from_value(serde_json::json!({
            "id": hit.id,
            "watch_id": hit.watch_id,
            "workspace_id": hit.workspace_id,
            "trigger_id": hit.trigger_id,
            "matched_at": now,
            "action": "notify",
            "outcome": "suppressed",
            "payload": {},
        }))
        .unwrap();
        assert_eq!(legacy.feedback, None);
    }

    #[test]
    fn watch_validates_hourly_hit_cap() {
        let now = Utc::now();
        let mut watch = Watch {
            id: WatchId::new(),
            workspace_id: WorkspaceId::new(),
            name: "cap".to_owned(),
            enabled: true,
            condition: WatchCondition::default(),
            action: WatchAction::Notify,
            cooldown_secs: 0,
            max_hits_per_hour: WATCH_MAX_HITS_PER_HOUR_LIMIT,
            created_by: "alice".to_owned(),
            created_at: now,
            updated_at: now,
        };
        assert!(watch.validate().is_ok());
        watch.max_hits_per_hour = WATCH_MAX_HITS_PER_HOUR_LIMIT + 1;
        assert!(watch.validate().is_err());

        // Omitted and explicit zero both mean unlimited.
        let encoded = serde_json::to_value(watch).unwrap();
        let mut legacy = encoded.clone();
        legacy.as_object_mut().unwrap().remove("max_hits_per_hour");
        let decoded: Watch = serde_json::from_value(legacy).unwrap();
        assert_eq!(decoded.max_hits_per_hour, 0);
    }
}
