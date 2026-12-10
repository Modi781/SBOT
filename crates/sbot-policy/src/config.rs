//! Versioned policy configuration and its embedded default.

use std::collections::HashSet;

use globset::Glob;
use sbot_domain::{AutonomyLevel, RiskLevel};
use serde::{Deserialize, Serialize};

use crate::PolicyError;

/// Default TTL for R2 approvals: 30 minutes.
pub const DEFAULT_TTL_R2_SECS: u64 = 30 * 60;
/// Default TTL for R3 approvals: 10 minutes.
pub const DEFAULT_TTL_R3_SECS: u64 = 10 * 60;

/// Documented default policy. Embedded into the binary; also usable as a
/// starting point for workspace overrides.
pub const DEFAULT_CONFIG_TOML: &str = include_str!("default_policy.toml");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PolicyEffect {
    Allow,
    Ask,
    Deny,
}

impl PolicyEffect {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Ask => "ask",
            Self::Deny => "deny",
        }
    }
}

impl std::fmt::Display for PolicyEffect {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Globs match tool names, workspace-relative paths, domains and commands.
/// Channel and user matchers are exact strings. Every present field must
/// match (logical AND); absent fields are wildcards.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MatchSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// HTTP method (uppercase), when the tool targets a remote endpoint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PolicyRule {
    pub id: String,
    pub effect: PolicyEffect,
    /// Highest action risk this rule covers. Higher-risk actions fall
    /// through to the next rule or to the engine defaults.
    pub risk: RiskLevel,
    /// Lowest action risk this rule covers; defaults to R0. Set this to keep
    /// a broad rule (for example `ask` on every shell command) from also
    /// matching lower-risk actions handled by a narrower allow rule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_risk: Option<RiskLevel>,
    #[serde(rename = "match")]
    pub r#match: MatchSpec,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub approvers: Vec<String>,
    /// Required for `ask` and `deny` rules so every approval or denial can
    /// explain itself in the audit log.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PolicyDefaults {
    pub autonomy: AutonomyLevel,
    pub risk_ceiling: RiskLevel,
    /// Approval TTL for R2 (and lower-risk asks).
    pub ttl_r2_secs: u64,
    /// Approval TTL for R3.
    pub ttl_r3_secs: u64,
}

impl Default for PolicyDefaults {
    fn default() -> Self {
        Self {
            autonomy: AutonomyLevel::L2,
            risk_ceiling: RiskLevel::R2,
            ttl_r2_secs: DEFAULT_TTL_R2_SECS,
            ttl_r3_secs: DEFAULT_TTL_R3_SECS,
        }
    }
}

/// Versioned policy document. Every change must produce a new version so
/// approvals and capability tokens can be bound to the version that was
/// evaluated.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PolicyConfig {
    pub version: u64,
    #[serde(default)]
    pub defaults: PolicyDefaults,
    #[serde(default)]
    pub rules: Vec<PolicyRule>,
}

impl Default for PolicyConfig {
    fn default() -> Self {
        // The embedded config is covered by tests. If it is ever corrupted,
        // fail closed to the conservative defaults rather than panicking in a
        // production binary.
        Self::from_toml_str(DEFAULT_CONFIG_TOML).unwrap_or_else(|_| Self {
            version: 1,
            defaults: PolicyDefaults::default(),
            rules: Vec::new(),
        })
    }
}

impl PolicyConfig {
    pub fn from_toml_str(input: &str) -> Result<Self, PolicyError> {
        let config: Self =
            toml::from_str(input).map_err(|error| PolicyError::Config(error.to_string()))?;
        config.validate()?;
        Ok(config)
    }

    pub fn from_json_str(input: &str) -> Result<Self, PolicyError> {
        let config: Self =
            serde_json::from_str(input).map_err(|error| PolicyError::Config(error.to_string()))?;
        config.validate()?;
        Ok(config)
    }

    /// Policy version, for approval and capability-token binding.
    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn ttl_secs_for(&self, risk: RiskLevel) -> u64 {
        match risk {
            RiskLevel::R3 => self.defaults.ttl_r3_secs,
            RiskLevel::R0 | RiskLevel::R1 | RiskLevel::R2 => self.defaults.ttl_r2_secs,
        }
    }

    /// Validate identifiers, required reasons and glob syntax.
    pub fn validate(&self) -> Result<(), PolicyError> {
        if self.version == 0 {
            return Err(PolicyError::Config(
                "version must be a non-zero policy version".to_owned(),
            ));
        }

        let mut ids = HashSet::new();
        for rule in &self.rules {
            if rule.id.trim().is_empty() {
                return Err(PolicyError::Config("rule id must not be empty".to_owned()));
            }
            if !ids.insert(rule.id.as_str()) {
                return Err(PolicyError::Config(format!(
                    "duplicate rule id `{}`",
                    rule.id
                )));
            }
            let requires_reason = matches!(rule.effect, PolicyEffect::Ask | PolicyEffect::Deny);
            let has_reason = rule
                .reason
                .as_deref()
                .is_some_and(|reason| !reason.trim().is_empty());
            if requires_reason && !has_reason {
                return Err(PolicyError::Config(format!(
                    "rule `{}` of effect `{}` must carry a reason",
                    rule.id, rule.effect
                )));
            }
            if rule.min_risk.is_some_and(|min| min > rule.risk) {
                return Err(PolicyError::Config(format!(
                    "rule `{}` has min_risk above risk",
                    rule.id
                )));
            }

            validate_glob(rule, "tool", rule.r#match.tool.as_deref())?;
            validate_glob(rule, "path", rule.r#match.path.as_deref())?;
            validate_glob(rule, "domain", rule.r#match.domain.as_deref())?;
            validate_glob(rule, "command", rule.r#match.command.as_deref())?;
        }
        Ok(())
    }
}

fn validate_glob(
    rule: &PolicyRule,
    field: &'static str,
    pattern: Option<&str>,
) -> Result<(), PolicyError> {
    if let Some(pattern) = pattern {
        Glob::new(pattern).map_err(|_| PolicyError::InvalidGlob {
            rule: rule.id.clone(),
            field,
            pattern: pattern.to_owned(),
        })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sbot_domain::RiskLevel;

    #[test]
    fn embedded_default_loads_with_expected_metadata() {
        let config = PolicyConfig::from_toml_str(DEFAULT_CONFIG_TOML).unwrap();
        assert_eq!(config.version(), 1);
        assert_eq!(config.defaults.autonomy, AutonomyLevel::L2);
        assert_eq!(config.defaults.risk_ceiling, RiskLevel::R2);
        assert_eq!(config.defaults.ttl_r2_secs, 1800);
        assert_eq!(config.defaults.ttl_r3_secs, 600);
        assert!(config.rules.iter().any(|rule| rule.id == "allow-fs-read"));
        assert!(config.rules.iter().any(|rule| rule.id == "deny-shell-sudo"));
        assert_eq!(PolicyConfig::default(), config);
    }

    #[test]
    fn json_and_toml_loading_agree() {
        let json = r#"{
            "version": 7,
            "defaults": { "autonomy": "L3", "risk_ceiling": "R3", "ttl_r2_secs": 90, "ttl_r3_secs": 15 },
            "rules": [{
                "id": "allow-read",
                "effect": "allow",
                "risk": "R0",
                "match": { "tool": "fs.read" }
            }]
        }"#;
        let config = PolicyConfig::from_json_str(json).unwrap();
        assert_eq!(config.version(), 7);
        assert_eq!(config.defaults.autonomy, AutonomyLevel::L3);
        assert_eq!(config.ttl_secs_for(RiskLevel::R2), 90);
        assert_eq!(config.ttl_secs_for(RiskLevel::R3), 15);
        assert_eq!(config.rules.len(), 1);
        assert_eq!(config.rules[0].r#match.tool.as_deref(), Some("fs.read"));

        let toml = r#"
            version = 7
            [defaults]
            autonomy = "L3"
            risk_ceiling = "R3"
            ttl_r2_secs = 90
            ttl_r3_secs = 15
            [[rules]]
            id = "allow-read"
            effect = "allow"
            risk = "R0"
            match = { tool = "fs.read" }
        "#;
        let from_toml = PolicyConfig::from_toml_str(toml).unwrap();
        assert_eq!(from_toml, config);
    }

    #[test]
    fn validation_rejects_missing_reason_bad_glob_and_duplicate_ids() {
        let missing_reason = r#"
            version = 1
            [[rules]]
            id = "ask-send"
            effect = "ask"
            risk = "R2"
            match = { tool = "email.send" }
        "#;
        assert!(PolicyConfig::from_toml_str(missing_reason).is_err());

        let bad_glob = r#"
            version = 1
            [[rules]]
            id = "allow-read"
            effect = "allow"
            risk = "R0"
            match = { tool = "fs.[read" }
        "#;
        assert!(matches!(
            PolicyConfig::from_toml_str(bad_glob),
            Err(PolicyError::InvalidGlob { .. })
        ));

        let duplicate = r#"
            version = 1
            [[rules]]
            id = "same"
            effect = "allow"
            risk = "R0"
            match = { tool = "fs.read" }
            [[rules]]
            id = "same"
            effect = "allow"
            risk = "R0"
            match = { tool = "fs.list" }
        "#;
        assert!(PolicyConfig::from_toml_str(duplicate).is_err());
    }

    #[test]
    fn zero_version_is_rejected() {
        let config = r#"
            version = 0
        "#;
        assert!(PolicyConfig::from_toml_str(config).is_err());
    }
}
