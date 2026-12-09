//! Risk, autonomy and attention classification shared by policy and UI.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum RiskLevel {
    #[serde(rename = "R0")]
    R0,
    #[serde(rename = "R1")]
    R1,
    #[serde(rename = "R2")]
    R2,
    #[serde(rename = "R3")]
    R3,
}

impl RiskLevel {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::R0 => "R0",
            Self::R1 => "R1",
            Self::R2 => "R2",
            Self::R3 => "R3",
        }
    }

    pub fn requires_approval_by_default(&self) -> bool {
        matches!(self, Self::R2 | Self::R3)
    }

    pub fn requires_second_confirmation(&self) -> bool {
        matches!(self, Self::R3)
    }
}

impl std::fmt::Display for RiskLevel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Default)]
pub enum AutonomyLevel {
    #[serde(rename = "L0")]
    L0,
    #[serde(rename = "L1")]
    L1,
    #[default]
    #[serde(rename = "L2")]
    L2,
    #[serde(rename = "L3")]
    L3,
    #[serde(rename = "L4")]
    L4,
}

impl AutonomyLevel {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::L0 => "L0",
            Self::L1 => "L1",
            Self::L2 => "L2",
            Self::L3 => "L3",
            Self::L4 => "L4",
        }
    }
}

impl std::fmt::Display for AutonomyLevel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// How much a main agent asks before letting its workers change things.
///
/// This is a user-facing preset over the policy engine. Deny rules and the
/// workspace risk ceiling always win; `FullAccess` only skips approvals below
/// R3, which keeps the second-confirmation path for destructive actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalMode {
    /// Ask before every action with a side effect (R1 and above).
    Confirm,
    /// Follow the policy: low-risk work runs, risky work asks.
    #[default]
    Autonomous,
    /// Run everything inside the ceiling; only hard R3 actions still ask.
    FullAccess,
}

impl ApprovalMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Confirm => "confirm",
            Self::Autonomous => "autonomous",
            Self::FullAccess => "full_access",
        }
    }

    pub fn from_wire(value: &str) -> Option<Self> {
        Some(match value {
            "confirm" => Self::Confirm,
            "autonomous" => Self::Autonomous,
            "full_access" => Self::FullAccess,
            _ => return None,
        })
    }
}

impl std::fmt::Display for ApprovalMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Requested model reasoning effort for one completion.
///
/// Providers that have no effort knob ignore it; adapters that do map it to
/// their own field (for example `reasoning_effort` or a thinking budget).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasoningEffort {
    #[serde(alias = "none")]
    Off,
    Minimal,
    Low,
    Medium,
    High,
    #[serde(rename = "xhigh", alias = "x_high")]
    XHigh,
    Max,
}

impl ReasoningEffort {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Minimal => "minimal",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::XHigh => "xhigh",
            Self::Max => "max",
        }
    }

    pub fn from_wire(value: &str) -> Option<Self> {
        Some(match value {
            "off" | "none" => Self::Off,
            "minimal" => Self::Minimal,
            "low" => Self::Low,
            "medium" => Self::Medium,
            "high" => Self::High,
            "xhigh" | "x_high" => Self::XHigh,
            "max" => Self::Max,
            _ => return None,
        })
    }

    /// Position on the shared effort ladder, used to clamp across models.
    pub fn rank(self) -> u8 {
        match self {
            Self::Off => 0,
            Self::Minimal => 1,
            Self::Low => 2,
            Self::Medium => 3,
            Self::High => 4,
            Self::XHigh => 5,
            Self::Max => 6,
        }
    }

    /// Closest supported level. Ties prefer the higher level because losing
    /// reasoning depth is more surprising than gaining it.
    pub fn nearest(self, candidates: &[Self]) -> Option<Self> {
        candidates.iter().copied().min_by_key(|candidate| {
            (
                candidate.rank().abs_diff(self.rank()),
                std::cmp::Reverse(candidate.rank()),
            )
        })
    }
}

impl std::fmt::Display for ReasoningEffort {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Priority {
    Low,
    #[default]
    Normal,
    High,
    Urgent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationCategory {
    NeedsDecision,
    NeedsInput,
    PendingApproval,
    Silenced,
    Completed,
    Anomaly,
}

impl NotificationCategory {
    pub fn label(&self) -> &'static str {
        match self {
            Self::NeedsDecision => "Needs your decision",
            Self::NeedsInput => "Needs your input",
            Self::PendingApproval => "Pending approval",
            Self::Silenced => "Silenced",
            Self::Completed => "Completed",
            Self::Anomaly => "Anomaly",
        }
    }

    pub fn priority(&self) -> Priority {
        match self {
            Self::NeedsDecision | Self::Anomaly => Priority::High,
            Self::NeedsInput => Priority::High,
            Self::PendingApproval => Priority::Normal,
            Self::Silenced | Self::Completed => Priority::Low,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn risk_ordering_and_requirements() {
        assert!(RiskLevel::R0 < RiskLevel::R3);
        assert!(!RiskLevel::R0.requires_approval_by_default());
        assert!(RiskLevel::R2.requires_approval_by_default());
        assert!(RiskLevel::R3.requires_second_confirmation());
    }

    #[test]
    fn risk_serde_matches_wire_labels() {
        assert_eq!(serde_json::to_string(&RiskLevel::R2).unwrap(), "\"R2\"");
    }

    #[test]
    fn reasoning_effort_uses_stable_wire_names() {
        assert_eq!(ReasoningEffort::Off.as_str(), "off");
        assert_eq!(ReasoningEffort::XHigh.as_str(), "xhigh");
        assert_eq!(
            serde_json::to_string(&ReasoningEffort::XHigh).unwrap(),
            "\"xhigh\""
        );
        assert_eq!(
            serde_json::from_str::<ReasoningEffort>("\"none\"").unwrap(),
            ReasoningEffort::Off
        );
        assert_eq!(
            ReasoningEffort::from_wire("none"),
            Some(ReasoningEffort::Off)
        );
        assert_eq!(ReasoningEffort::from_wire("nope"), None);
    }

    #[test]
    fn reasoning_effort_nearest_prefers_the_closest_higher_level() {
        use ReasoningEffort::{High, Low, Max, Medium};
        assert_eq!(
            Medium.nearest(&[Low, High, Max]),
            Some(High),
            "ties must prefer the higher level"
        );
        assert_eq!(Low.nearest(&[High, Max]), Some(High));
        assert_eq!(High.nearest(&[Low, Medium]), Some(Medium));
        assert_eq!(High.nearest(&[]), None);
    }
}
