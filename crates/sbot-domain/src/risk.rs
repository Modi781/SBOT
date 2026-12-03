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
}
