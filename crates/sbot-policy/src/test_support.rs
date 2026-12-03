//! Shared helpers for unit tests.

use sbot_domain::{AutonomyLevel, RiskLevel};
use serde_json::json;

use crate::{PolicyContext, PolicyEngine};

/// An L2 context with an R3 workspace ceiling, empty arguments and no
/// path/domain/command/channel/user.
pub fn context(tool: &str, risk: RiskLevel) -> PolicyContext {
    PolicyContext {
        tool: tool.to_owned(),
        arguments: json!({}),
        risk,
        path: None,
        domain: None,
        command: None,
        method: None,
        channel: None,
        user: None,
        autonomy: AutonomyLevel::L2,
        workspace_risk_ceiling: RiskLevel::R3,
    }
}

/// Build an engine from rule TOML with a standard L2/R3 header.
pub fn engine_with(rules: &str) -> PolicyEngine {
    let input = format!(
        r#"
        version = 1
        [defaults]
        autonomy = "L2"
        risk_ceiling = "R3"
        ttl_r2_secs = 1800
        ttl_r3_secs = 600
        {rules}
        "#
    );
    PolicyEngine::from_toml_str(&input).expect("test policy must be valid")
}
