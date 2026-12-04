//! Skill aggregate: a reviewable, versioned trajectory extracted from a task.
//!
//! A skill records the tool steps a successful task executed, the arguments
//! (already redacted and clipped by the extractor), the derived risk and
//! whether the step went through an approval. Skills are inert descriptions:
//! K1/K2 never execute or replay them. Users review a draft, edit it, then
//! activate it; activation archives the previous active version of the same
//! `skill_key` lineage.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ids::{SkillId, TaskId, WorkspaceId};
use crate::risk::RiskLevel;

/// Lifecycle of one skill version. Only drafts are editable.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillState {
    #[default]
    Draft,
    Active,
    Archived,
}

impl SkillState {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Active => "active",
            Self::Archived => "archived",
        }
    }

    pub fn from_wire(value: &str) -> Option<Self> {
        Some(match value {
            "draft" => Self::Draft,
            "active" => Self::Active,
            "archived" => Self::Archived,
            _ => return None,
        })
    }

    pub fn is_draft(&self) -> bool {
        matches!(self, Self::Draft)
    }
}

/// One tool invocation in a skill trajectory.
///
/// `arguments` is the redacted, clipped JSON document persisted by the
/// extractor; it never contains raw credential values. `approved` is `None`
/// when the step needed no approval, `Some(true)` when a matching approval was
/// approved, and `Some(false)` when a matching approval was rejected. Sensitive
/// steps keep their risk and approval marker: activating a skill never turns an
/// approval-required step into an auto-approved one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SkillStep {
    pub tool: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub risk: Option<RiskLevel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved: Option<bool>,
    #[serde(default)]
    pub arguments: Value,
    pub summary: String,
}

impl SkillStep {
    pub fn new(tool: impl Into<String>, arguments: Value, summary: impl Into<String>) -> Self {
        Self {
            tool: tool.into(),
            risk: None,
            approved: None,
            arguments,
            summary: summary.into(),
        }
    }
}

/// Capability envelope declared by a skill version.
///
/// `requires_approval` is sticky: it is true when any step needed (or would
/// need) approval, so a later executor (K3) must still route those steps
/// through the approval flow.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillPermissions {
    #[serde(default)]
    pub tools: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_risk: Option<RiskLevel>,
    #[serde(default)]
    pub requires_approval: bool,
}

/// One immutable skill version row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Skill {
    pub id: SkillId,
    /// Logical lineage shared by every reviewed version of the same skill.
    pub skill_key: String,
    pub workspace_id: WorkspaceId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<crate::ids::ProjectId>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub version: u32,
    #[serde(default)]
    pub state: SkillState,
    #[serde(default)]
    pub steps: Vec<SkillStep>,
    #[serde(default)]
    pub permissions: SkillPermissions,
    /// Task whose successful trajectory produced this draft.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_task_id: Option<TaskId>,
    pub created_by: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skill() -> Skill {
        Skill {
            id: SkillId::new(),
            skill_key: SkillId::new().as_str(),
            workspace_id: WorkspaceId::new(),
            project_id: None,
            name: "Release checklist".to_owned(),
            description: Some("Verified release steps".to_owned()),
            version: 2,
            state: SkillState::Draft,
            steps: vec![
                SkillStep {
                    tool: "shell.exec".to_owned(),
                    risk: Some(RiskLevel::R2),
                    approved: Some(true),
                    arguments: serde_json::json!({"command": "cargo test"}),
                    summary: "tool shell.exec".to_owned(),
                },
                SkillStep::new(
                    "fs.read",
                    serde_json::json!({"path": "README.md"}),
                    "tool fs.read",
                ),
            ],
            permissions: SkillPermissions {
                tools: vec!["shell.exec".to_owned(), "fs.read".to_owned()],
                max_risk: Some(RiskLevel::R2),
                requires_approval: true,
            },
            source_task_id: Some(TaskId::new()),
            created_by: "extractor".to_owned(),
            created_at: crate::now(),
            updated_at: crate::now(),
        }
    }

    #[test]
    fn skill_round_trips_with_wire_state_and_risk() {
        let skill = skill();
        assert!(skill.id.to_string().starts_with("skl_"));
        let encoded = serde_json::to_value(&skill).unwrap();
        assert_eq!(encoded["state"], "draft");
        assert_eq!(encoded["steps"][0]["risk"], "R2");
        assert_eq!(encoded["steps"][0]["approved"], true);
        assert_eq!(encoded["permissions"]["max_risk"], "R2");
        assert_eq!(encoded["permissions"]["requires_approval"], true);
        let decoded: Skill = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded, skill);
    }

    #[test]
    fn skill_defaults_optional_step_and_permission_fields() {
        let decoded: Skill = serde_json::from_value(serde_json::json!({
            "id": SkillId::new(),
            "skill_key": "skl_01J8Z9V6R6A0M2N4P6Q8S0T2V0",
            "workspace_id": WorkspaceId::new(),
            "name": "Bare",
            "version": 1,
            "created_by": "extractor",
            "created_at": crate::now(),
            "updated_at": crate::now(),
            "steps": [
                {"tool": "fs.read", "summary": "tool fs.read"}
            ]
        }))
        .unwrap();
        assert_eq!(decoded.state, SkillState::Draft);
        assert!(decoded.description.is_none());
        assert!(decoded.project_id.is_none());
        assert!(decoded.source_task_id.is_none());
        assert!(decoded.permissions.tools.is_empty());
        assert!(decoded.permissions.max_risk.is_none());
        assert!(!decoded.permissions.requires_approval);
        assert_eq!(decoded.steps.len(), 1);
        assert!(decoded.steps[0].risk.is_none());
        assert!(decoded.steps[0].approved.is_none());
        assert_eq!(decoded.steps[0].arguments, Value::Null);
    }

    #[test]
    fn skill_state_wire_names_round_trip() {
        for state in [SkillState::Draft, SkillState::Active, SkillState::Archived] {
            assert_eq!(SkillState::from_wire(state.as_str()), Some(state));
            assert_eq!(
                serde_json::to_string(&state).unwrap(),
                format!("\"{}\"", state.as_str())
            );
        }
        assert_eq!(SkillState::from_wire("deleted"), None);
        assert!(SkillState::Draft.is_draft());
        assert!(!SkillState::Active.is_draft());
    }

    #[test]
    fn step_constructor_starts_unclassified() {
        let step = SkillStep::new("fs.read", serde_json::json!({"path": "a"}), "tool fs.read");
        assert_eq!(step.tool, "fs.read");
        assert!(step.risk.is_none());
        assert!(step.approved.is_none());
    }
}
