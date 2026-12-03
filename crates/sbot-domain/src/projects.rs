//! Project aggregate: a workspace-scoped goal that groups tasks and items.
//!
//! Project memory partitioning, artifact collections, context packs and
//! decisions are M2-G2. M2-G1 only stores the aggregate, its policy defaults,
//! the simple user-id member list and generic item attribution rows.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use ulid::Ulid;

use crate::ids::{ProjectId, WorkspaceId};
use crate::risk::{AutonomyLevel, RiskLevel};

/// Lifecycle of a project. Archived projects are read-only: they stay visible
/// and keep their task history, but reject new tasks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectStatus {
    #[default]
    Active,
    Archived,
}

impl ProjectStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Archived => "archived",
        }
    }

    pub fn from_wire(value: &str) -> Option<Self> {
        Some(match value {
            "active" => Self::Active,
            "archived" => Self::Archived,
            _ => return None,
        })
    }

    pub fn is_active(&self) -> bool {
        matches!(self, Self::Active)
    }
}

/// Project-level policy defaults. Every field is optional and only fills a
/// request that omitted its own value; it never overrides an explicit task
/// autonomy or risk ceiling.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectPolicy {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autonomy: Option<AutonomyLevel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub risk_ceiling: Option<RiskLevel>,
    /// Reserved for M2-G2 memory partitioning (`workspace`/`project`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_scope: Option<String>,
}

impl ProjectPolicy {
    pub fn is_empty(&self) -> bool {
        self.autonomy.is_none() && self.risk_ceiling.is_none() && self.memory_scope.is_none()
    }
}

/// One project aggregate row.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Project {
    pub id: ProjectId,
    pub workspace_id: WorkspaceId,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<String>,
    #[serde(default)]
    pub status: ProjectStatus,
    #[serde(default)]
    pub policy: ProjectPolicy,
    #[serde(default)]
    pub members: Vec<String>,
    pub created_by: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Kind of item attributed to a project.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectItemKind {
    Task,
    Thread,
    Artifact,
    ContextPack,
    Decision,
}

impl ProjectItemKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Task => "task",
            Self::Thread => "thread",
            Self::Artifact => "artifact",
            Self::ContextPack => "context_pack",
            Self::Decision => "decision",
        }
    }

    pub fn from_wire(value: &str) -> Option<Self> {
        Some(match value {
            "task" => Self::Task,
            "thread" => Self::Thread,
            "artifact" => Self::Artifact,
            "context_pack" => Self::ContextPack,
            "decision" => Self::Decision,
            _ => return None,
        })
    }
}

/// One attribution row linking a project to a task, thread, artifact,
/// context pack or decision.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProjectItem {
    pub id: String,
    pub project_id: ProjectId,
    pub workspace_id: WorkspaceId,
    pub kind: ProjectItemKind,
    pub item_id: String,
    pub created_at: DateTime<Utc>,
}

impl ProjectItem {
    pub fn new(
        project_id: ProjectId,
        workspace_id: WorkspaceId,
        kind: ProjectItemKind,
        item_id: impl Into<String>,
    ) -> Self {
        Self {
            id: format!("pji_{}", Ulid::new()),
            project_id,
            workspace_id,
            kind,
            item_id: item_id.into(),
            created_at: crate::now(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project() -> Project {
        Project {
            id: ProjectId::new(),
            workspace_id: WorkspaceId::new(),
            name: "Release 2.0".to_owned(),
            goal: Some("ship the project aggregate".to_owned()),
            status: ProjectStatus::Active,
            policy: ProjectPolicy {
                autonomy: Some(AutonomyLevel::L2),
                risk_ceiling: Some(RiskLevel::R1),
                memory_scope: Some("project".to_owned()),
            },
            members: vec!["alice".to_owned(), "bob".to_owned()],
            created_by: "alice".to_owned(),
            created_at: crate::now(),
            updated_at: crate::now(),
        }
    }

    #[test]
    fn project_round_trips_with_snake_case_wire_values() {
        let project = project();
        assert!(project.id.to_string().starts_with("prj_"));
        let encoded = serde_json::to_value(&project).unwrap();
        assert_eq!(encoded["status"], "active");
        assert_eq!(encoded["policy"]["autonomy"], "L2");
        assert_eq!(encoded["policy"]["risk_ceiling"], "R1");
        assert_eq!(encoded["members"][1], "bob");
        let decoded: Project = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded, project);
    }

    #[test]
    fn project_serde_defaults_status_policy_and_members() {
        let decoded: Project = serde_json::from_value(serde_json::json!({
            "id": ProjectId::new(),
            "workspace_id": WorkspaceId::new(),
            "name": "Bare",
            "created_by": "alice",
            "created_at": crate::now(),
            "updated_at": crate::now(),
        }))
        .unwrap();
        assert_eq!(decoded.status, ProjectStatus::Active);
        assert!(decoded.policy.is_empty());
        assert!(decoded.members.is_empty());
        assert!(decoded.goal.is_none());
    }

    #[test]
    fn project_status_and_item_kind_wire_names_round_trip() {
        for status in [ProjectStatus::Active, ProjectStatus::Archived] {
            assert_eq!(ProjectStatus::from_wire(status.as_str()), Some(status));
            assert_eq!(
                serde_json::to_string(&status).unwrap(),
                format!("\"{}\"", status.as_str())
            );
        }
        for kind in [
            ProjectItemKind::Task,
            ProjectItemKind::Thread,
            ProjectItemKind::Artifact,
            ProjectItemKind::ContextPack,
            ProjectItemKind::Decision,
        ] {
            assert_eq!(ProjectItemKind::from_wire(kind.as_str()), Some(kind));
            assert_eq!(
                serde_json::to_string(&kind).unwrap(),
                format!("\"{}\"", kind.as_str())
            );
        }
        assert_eq!(ProjectStatus::from_wire("deleted"), None);
        assert_eq!(ProjectItemKind::from_wire("memory"), None);
    }

    #[test]
    fn project_item_constructor_prefixes_its_id() {
        let item = ProjectItem::new(
            ProjectId::new(),
            WorkspaceId::new(),
            ProjectItemKind::Task,
            "task_01J8Z9V6R6A0M2N4P6Q8S0T2V0",
        );
        assert!(item.id.starts_with("pji_"));
        assert_eq!(item.kind, ProjectItemKind::Task);
    }
}
