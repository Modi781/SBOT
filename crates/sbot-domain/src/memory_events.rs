//! Entities and episodic memory events.
//!
//! A memory event is a compact projection over an interaction that already
//! lives in a source store (trigger, email draft, bot message, commit...).
//! It keeps a short summary and a stable `detail_ref`; the source row remains
//! the authoritative copy of the content. Entities give events a shared
//! identity across channels so recall can filter by person, project or topic
//! before ranking by text similarity.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::DomainError;
use crate::entities::Sensitivity;
use crate::ids::{EntityId, MemoryEventId, WorkspaceId};

/// What kind of thing an entity names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntityKind {
    Person,
    Group,
    Organization,
    Project,
    Repo,
    Service,
    Topic,
    Document,
}

impl EntityKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Person => "person",
            Self::Group => "group",
            Self::Organization => "organization",
            Self::Project => "project",
            Self::Repo => "repo",
            Self::Service => "service",
            Self::Topic => "topic",
            Self::Document => "document",
        }
    }

    pub fn from_wire(value: &str) -> Option<Self> {
        Some(match value {
            "person" => Self::Person,
            "group" => Self::Group,
            "organization" => Self::Organization,
            "project" => Self::Project,
            "repo" => Self::Repo,
            "service" => Self::Service,
            "topic" => Self::Topic,
            "document" => Self::Document,
            _ => return None,
        })
    }
}

/// How an alias identifies an entity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntityAliasKind {
    Email,
    Im,
    Handle,
    Domain,
    Path,
}

impl EntityAliasKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Email => "email",
            Self::Im => "im",
            Self::Handle => "handle",
            Self::Domain => "domain",
            Self::Path => "path",
        }
    }

    pub fn from_wire(value: &str) -> Option<Self> {
        Some(match value {
            "email" => Self::Email,
            "im" => Self::Im,
            "handle" => Self::Handle,
            "domain" => Self::Domain,
            "path" => Self::Path,
            _ => return None,
        })
    }
}

/// One canonical person, project, repository or topic.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entity {
    pub id: EntityId,
    pub workspace_id: WorkspaceId,
    pub kind: EntityKind,
    pub name: String,
    #[serde(default)]
    pub canonical_ref: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// One stable identifier for an entity (email address, IM handle, repo path).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntityAlias {
    pub workspace_id: WorkspaceId,
    pub entity_id: EntityId,
    pub kind: EntityAliasKind,
    pub value: String,
    pub created_at: DateTime<Utc>,
}

/// What happened in one memory event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryEventKind {
    EmailReceived,
    EmailSent,
    ChatMessage,
    Commit,
    PullRequest,
    Issue,
    DocumentUpdate,
    WebSave,
    TaskRun,
    Meeting,
}

impl MemoryEventKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::EmailReceived => "email_received",
            Self::EmailSent => "email_sent",
            Self::ChatMessage => "chat_message",
            Self::Commit => "commit",
            Self::PullRequest => "pull_request",
            Self::Issue => "issue",
            Self::DocumentUpdate => "document_update",
            Self::WebSave => "web_save",
            Self::TaskRun => "task_run",
            Self::Meeting => "meeting",
        }
    }

    pub fn from_wire(value: &str) -> Option<Self> {
        Some(match value {
            "email_received" => Self::EmailReceived,
            "email_sent" => Self::EmailSent,
            "chat_message" => Self::ChatMessage,
            "commit" => Self::Commit,
            "pull_request" => Self::PullRequest,
            "issue" => Self::Issue,
            "document_update" => Self::DocumentUpdate,
            "web_save" => Self::WebSave,
            "task_run" => Self::TaskRun,
            "meeting" => Self::Meeting,
            _ => return None,
        })
    }
}

/// Direction of an interaction relative to the workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryEventDirection {
    Inbound,
    Outbound,
    Internal,
}

impl MemoryEventDirection {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Inbound => "inbound",
            Self::Outbound => "outbound",
            Self::Internal => "internal",
        }
    }

    pub fn from_wire(value: &str) -> Option<Self> {
        Some(match value {
            "inbound" => Self::Inbound,
            "outbound" => Self::Outbound,
            "internal" => Self::Internal,
            _ => return None,
        })
    }
}

/// One compact record of an interaction that happened at a point in time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryEvent {
    pub id: MemoryEventId,
    pub workspace_id: WorkspaceId,
    pub kind: MemoryEventKind,
    pub occurred_at: DateTime<Utc>,
    pub observed_at: DateTime<Utc>,
    #[serde(default)]
    pub direction: Option<MemoryEventDirection>,
    #[serde(default)]
    pub channel: Option<String>,
    #[serde(default)]
    pub thread_ref: Option<String>,
    pub summary: String,
    #[serde(default)]
    pub excerpt: Option<String>,
    pub detail_ref: String,
    pub sensitivity: Sensitivity,
    /// Source-side stable identifier used to make backfills idempotent.
    pub dedupe_key: String,
    pub created_at: DateTime<Utc>,
}

impl MemoryEvent {
    /// Bound the fields that are copied out of the source row.
    pub fn validate(&self) -> Result<(), DomainError> {
        crate::validate_text("memory event summary", &self.summary, 2_000)?;
        crate::validate_text("memory event detail_ref", &self.detail_ref, 2_048)?;
        crate::validate_text("memory event dedupe_key", &self.dedupe_key, 512)?;
        if let Some(excerpt) = &self.excerpt
            && excerpt.chars().count() > 8_000
        {
            return Err(DomainError::Validation(
                "memory event excerpt exceeds 8000 characters".to_owned(),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_names_round_trip() {
        for kind in [
            EntityKind::Person,
            EntityKind::Group,
            EntityKind::Organization,
            EntityKind::Project,
            EntityKind::Repo,
            EntityKind::Service,
            EntityKind::Topic,
            EntityKind::Document,
        ] {
            assert_eq!(EntityKind::from_wire(kind.as_str()), Some(kind));
        }
        for kind in [
            EntityAliasKind::Email,
            EntityAliasKind::Im,
            EntityAliasKind::Handle,
            EntityAliasKind::Domain,
            EntityAliasKind::Path,
        ] {
            assert_eq!(EntityAliasKind::from_wire(kind.as_str()), Some(kind));
        }
        for kind in [
            MemoryEventKind::EmailReceived,
            MemoryEventKind::EmailSent,
            MemoryEventKind::ChatMessage,
            MemoryEventKind::Commit,
            MemoryEventKind::PullRequest,
            MemoryEventKind::Issue,
            MemoryEventKind::DocumentUpdate,
            MemoryEventKind::WebSave,
            MemoryEventKind::TaskRun,
            MemoryEventKind::Meeting,
        ] {
            assert_eq!(MemoryEventKind::from_wire(kind.as_str()), Some(kind));
        }
        for direction in [
            MemoryEventDirection::Inbound,
            MemoryEventDirection::Outbound,
            MemoryEventDirection::Internal,
        ] {
            assert_eq!(
                MemoryEventDirection::from_wire(direction.as_str()),
                Some(direction)
            );
        }
    }
}
