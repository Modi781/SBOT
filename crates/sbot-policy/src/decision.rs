//! Policy evaluation inputs and results.

use sbot_domain::{AutonomyLevel, RiskLevel};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Inputs for one policy evaluation. Tools, paths, domains and commands are
/// already resolved by the caller; the policy crate performs no I/O.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PolicyContext {
    /// Tool name, e.g. `fs.read`, `shell.exec`, `http.request`.
    pub tool: String,
    /// Tool arguments, retained for audit and argument digests.
    #[serde(default)]
    pub arguments: Value,
    /// Risk classification of the concrete call.
    pub risk: RiskLevel,
    /// Workspace-relative path, when the tool operates on a path.
    #[serde(default)]
    pub path: Option<String>,
    /// Network domain, when the tool targets a remote endpoint.
    #[serde(default)]
    pub domain: Option<String>,
    /// Shell command, when the tool executes a command.
    #[serde(default)]
    pub command: Option<String>,
    /// HTTP method (uppercase), when the tool targets a remote endpoint.
    #[serde(default)]
    pub method: Option<String>,
    /// Channel that originated the action, when known.
    #[serde(default)]
    pub channel: Option<String>,
    /// User the action is attributed to, when known.
    #[serde(default)]
    pub user: Option<String>,
    /// Effective autonomy level for this scope.
    pub autonomy: AutonomyLevel,
    /// Maximum risk the workspace accepts. Higher risk is always denied.
    pub workspace_risk_ceiling: RiskLevel,
}

/// Result of evaluating a [`PolicyContext`] against a policy config.
///
/// Precedence is `deny > ask > allow > default`. An `allow` can never
/// override an `ask`; `exemption` is set when an explicit allow bypasses an
/// approval that would otherwise be required, which must be audited.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum PolicyDecision {
    Allow {
        rule_id: String,
        exemption: bool,
    },
    Ask {
        rule_id: String,
        reason: String,
        ttl_secs: u64,
    },
    Deny {
        rule_id: String,
        reason: String,
    },
}

impl PolicyDecision {
    /// Rule that produced the decision, or a `default*` identifier.
    pub fn rule_id(&self) -> &str {
        match self {
            Self::Allow { rule_id, .. }
            | Self::Ask { rule_id, .. }
            | Self::Deny { rule_id, .. } => rule_id,
        }
    }

    /// Human-readable reason. Every non-allow decision carries one.
    pub fn reason(&self) -> Option<&str> {
        match self {
            Self::Allow { .. } => None,
            Self::Ask { reason, .. } | Self::Deny { reason, .. } => Some(reason),
        }
    }

    pub fn is_allow(&self) -> bool {
        matches!(self, Self::Allow { .. })
    }

    pub fn is_ask(&self) -> bool {
        matches!(self, Self::Ask { .. })
    }

    pub fn is_deny(&self) -> bool {
        matches!(self, Self::Deny { .. })
    }
}
