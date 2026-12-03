//! Minimal M1 workspace members and approval delegations.
//!
//! Mutations append `audit_recorded` events with a `change` marker so the
//! append-only event log remains the source of truth without introducing new
//! event kinds. Full team roles are deferred to P1-07.

use chrono::{DateTime, Utc};
use rusqlite::{Connection, params};
use sbot_domain::{
    ApprovalDelegation, DelegationId, DelegationScope, DelegationState, EventKind, MemberRole,
    MemberStatus, WorkspaceId, WorkspaceMember, now,
};
use serde_json::json;

use crate::codec;
use crate::rows;
use crate::{Store, StoreError, append_event_tx};

const MEMBER_COLUMNS: &str = "workspace_id, user_id, role, status, created_at";
const DELEGATION_COLUMNS: &str = "id, workspace_id, from_user, to_user, scope, scope_ref, state,
     expires_at, created_at";

fn member_by(
    conn: &Connection,
    workspace_id: WorkspaceId,
    user_id: &str,
) -> Result<Option<WorkspaceMember>, StoreError> {
    codec::query_opt(
        conn,
        &format!(
            "SELECT {MEMBER_COLUMNS} FROM workspace_members
             WHERE workspace_id = ?1 AND user_id = ?2"
        ),
        params![workspace_id.as_str(), user_id],
        rows::workspace_member,
    )
}

fn fetch_member(
    conn: &Connection,
    workspace_id: WorkspaceId,
    user_id: &str,
) -> Result<WorkspaceMember, StoreError> {
    member_by(conn, workspace_id, user_id)?.ok_or_else(|| StoreError::NotFound {
        kind: "member",
        id: format!("{workspace_id}/{user_id}"),
    })
}

fn fetch_delegation(conn: &Connection, id: DelegationId) -> Result<ApprovalDelegation, StoreError> {
    codec::query_opt(
        conn,
        &format!("SELECT {DELEGATION_COLUMNS} FROM approval_delegations WHERE id = ?1"),
        params![id.as_str()],
        rows::approval_delegation,
    )?
    .ok_or_else(|| StoreError::NotFound {
        kind: "delegation",
        id: id.to_string(),
    })
}

/// Whether a stored delegation covers the requested scope/reference.
///
/// Approval delegations with no `scope_ref` are global approvers and match any
/// approval. Rule and Channel delegations must name their target.
fn delegation_matches(
    delegation: &ApprovalDelegation,
    scope: DelegationScope,
    scope_ref: Option<&str>,
) -> bool {
    if delegation.scope != scope {
        return false;
    }
    match scope {
        DelegationScope::Approval => {
            delegation.scope_ref.is_none()
                || scope_ref.is_some_and(|value| delegation.scope_ref.as_deref() == Some(value))
        }
        DelegationScope::Rule | DelegationScope::Channel => {
            scope_ref.is_some_and(|value| delegation.scope_ref.as_deref() == Some(value))
        }
    }
}

impl Store {
    /// Insert a member or replace an existing member's role and status.
    ///
    /// A workspace has at most one non-revoked owner. Re-upserting the same
    /// user keeps the original `created_at` and replaces role/status.
    pub async fn upsert_member(
        &self,
        member: WorkspaceMember,
    ) -> Result<WorkspaceMember, StoreError> {
        let user_id = member.user_id.trim().to_owned();
        if user_id.is_empty() {
            return Err(StoreError::Validation(
                "member user_id must not be empty".to_owned(),
            ));
        }
        let member = WorkspaceMember {
            user_id,
            created_at: codec::truncate(member.created_at),
            ..member
        };
        self.with_write(move |conn| {
            if member.role == MemberRole::Owner && member.status != MemberStatus::Revoked {
                let owners: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM workspace_members
                     WHERE workspace_id = ?1 AND role = 'owner' AND status <> 'revoked'
                       AND user_id <> ?2",
                    params![member.workspace_id.as_str(), &member.user_id],
                    |row| row.get(0),
                )?;
                if owners > 0 {
                    return Err(StoreError::Conflict(
                        "workspace already has an owner".to_owned(),
                    ));
                }
            }

            let stored = match member_by(conn, member.workspace_id, &member.user_id)? {
                Some(existing) => WorkspaceMember {
                    role: member.role,
                    status: member.status,
                    ..existing
                },
                None => member,
            };
            conn.execute(
                "INSERT INTO workspace_members (workspace_id, user_id, role, status, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (workspace_id, user_id)
                 DO UPDATE SET role = excluded.role, status = excluded.status",
                params![
                    stored.workspace_id.as_str(),
                    &stored.user_id,
                    codec::wire(&stored.role)?,
                    codec::wire(&stored.status)?,
                    codec::millis(stored.created_at),
                ],
            )?;
            append_event_tx(
                conn,
                stored.workspace_id,
                EventKind::AuditRecorded,
                format!("member:{}", stored.user_id),
                json!({
                    "change": "member_upserted",
                    "member": &stored,
                }),
            )?;
            Ok(stored)
        })
        .await
    }

    /// Fetch one member by workspace and user.
    pub async fn get_member(
        &self,
        workspace_id: WorkspaceId,
        user_id: &str,
    ) -> Result<Option<WorkspaceMember>, StoreError> {
        let user_id = user_id.trim().to_owned();
        self.with_read(move |conn| member_by(conn, workspace_id, &user_id))
            .await
    }

    /// List members in a workspace, oldest first.
    pub async fn list_members(
        &self,
        workspace_id: WorkspaceId,
    ) -> Result<Vec<WorkspaceMember>, StoreError> {
        self.with_read(|conn| {
            codec::query_vec(
                conn,
                &format!(
                    "SELECT {MEMBER_COLUMNS} FROM workspace_members
                     WHERE workspace_id = ?1
                     ORDER BY created_at ASC, user_id ASC"
                ),
                params![workspace_id.as_str()],
                rows::workspace_member,
            )
        })
        .await
    }

    /// Change a member's status (`active` / `invited` / `revoked`).
    pub async fn set_member_status(
        &self,
        workspace_id: WorkspaceId,
        user_id: &str,
        status: MemberStatus,
    ) -> Result<WorkspaceMember, StoreError> {
        let user_id = user_id.trim().to_owned();
        if user_id.is_empty() {
            return Err(StoreError::Validation(
                "member user_id must not be empty".to_owned(),
            ));
        }
        self.with_write(move |conn| {
            let member = fetch_member(conn, workspace_id, &user_id)?;
            conn.execute(
                "UPDATE workspace_members SET status = ?3
                 WHERE workspace_id = ?1 AND user_id = ?2",
                params![workspace_id.as_str(), &user_id, codec::wire(&status)?,],
            )?;
            let updated = WorkspaceMember { status, ..member };
            append_event_tx(
                conn,
                workspace_id,
                EventKind::AuditRecorded,
                format!("member:{user_id}"),
                json!({
                    "change": "member_status_changed",
                    "member": &updated,
                }),
            )?;
            Ok(updated)
        })
        .await
    }

    /// Create an active delegation.
    ///
    /// Rejects empty participants, self-delegation and a non-future expiry.
    pub async fn create_delegation(
        &self,
        delegation: ApprovalDelegation,
    ) -> Result<ApprovalDelegation, StoreError> {
        let mut delegation = delegation;
        delegation.from_user = delegation.from_user.trim().to_owned();
        delegation.to_user = delegation.to_user.trim().to_owned();
        if delegation.from_user.is_empty() {
            return Err(StoreError::Validation(
                "delegation from_user must not be empty".to_owned(),
            ));
        }
        if delegation.to_user.is_empty() {
            return Err(StoreError::Validation(
                "delegation to_user must not be empty".to_owned(),
            ));
        }
        if delegation.from_user == delegation.to_user {
            return Err(StoreError::Validation(
                "delegation cannot target the same user".to_owned(),
            ));
        }
        delegation.scope_ref = delegation
            .scope_ref
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
        delegation.state = DelegationState::Active;
        delegation.created_at = codec::truncate(delegation.created_at);
        delegation.expires_at = codec::opt_truncate(delegation.expires_at);
        if let Some(expires_at) = delegation.expires_at
            && expires_at <= codec::now_millis()
        {
            return Err(StoreError::Validation(
                "delegation expires_at must be in the future".to_owned(),
            ));
        }
        self.with_write(move |conn| {
            conn.execute(
                "INSERT INTO approval_delegations
                     (id, workspace_id, from_user, to_user, scope, scope_ref, state,
                      expires_at, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    delegation.id.as_str(),
                    delegation.workspace_id.as_str(),
                    &delegation.from_user,
                    &delegation.to_user,
                    codec::wire(&delegation.scope)?,
                    &delegation.scope_ref,
                    codec::wire(&delegation.state)?,
                    codec::opt_millis(delegation.expires_at),
                    codec::millis(delegation.created_at),
                ],
            )
            .map_err(|err| {
                codec::conflict(err, format!("delegation already exists: {}", delegation.id))
            })?;
            append_event_tx(
                conn,
                delegation.workspace_id,
                EventKind::AuditRecorded,
                delegation.id.as_str(),
                json!({
                    "change": "delegation_created",
                    "delegation": &delegation,
                }),
            )?;
            Ok(delegation)
        })
        .await
    }

    /// Fetch a delegation by id.
    pub async fn get_delegation(
        &self,
        id: DelegationId,
    ) -> Result<Option<ApprovalDelegation>, StoreError> {
        self.with_read(|conn| {
            codec::query_opt(
                conn,
                &format!("SELECT {DELEGATION_COLUMNS} FROM approval_delegations WHERE id = ?1"),
                params![id.as_str()],
                rows::approval_delegation,
            )
        })
        .await
    }

    /// List delegations, newest first. Inactive means revoked or expired.
    pub async fn list_delegations(
        &self,
        workspace_id: WorkspaceId,
        include_inactive: bool,
    ) -> Result<Vec<ApprovalDelegation>, StoreError> {
        let now_millis = codec::millis(now());
        self.with_read(move |conn| {
            if include_inactive {
                return codec::query_vec(
                    conn,
                    &format!(
                        "SELECT {DELEGATION_COLUMNS} FROM approval_delegations
                         WHERE workspace_id = ?1
                         ORDER BY created_at DESC, id DESC"
                    ),
                    params![workspace_id.as_str()],
                    rows::approval_delegation,
                );
            }
            codec::query_vec(
                conn,
                &format!(
                    "SELECT {DELEGATION_COLUMNS} FROM approval_delegations
                     WHERE workspace_id = ?1 AND state = 'active'
                       AND (expires_at IS NULL OR expires_at > ?2)
                     ORDER BY created_at DESC, id DESC"
                ),
                params![workspace_id.as_str(), now_millis],
                rows::approval_delegation,
            )
        })
        .await
    }

    /// Revoke a delegation. Revoking an already-revoked row is a no-op.
    pub async fn revoke_delegation(
        &self,
        id: DelegationId,
    ) -> Result<ApprovalDelegation, StoreError> {
        self.with_write(move |conn| {
            let delegation = fetch_delegation(conn, id)?;
            if delegation.state == DelegationState::Revoked {
                return Ok(delegation);
            }
            conn.execute(
                "UPDATE approval_delegations SET state = 'revoked' WHERE id = ?1",
                params![id.as_str()],
            )?;
            let updated = ApprovalDelegation {
                state: DelegationState::Revoked,
                ..delegation
            };
            append_event_tx(
                conn,
                updated.workspace_id,
                EventKind::AuditRecorded,
                updated.id.as_str(),
                json!({
                    "change": "delegation_revoked",
                    "delegation": &updated,
                }),
            )?;
            Ok(updated)
        })
        .await
    }

    /// Find the newest active, unexpired delegation matching a scope reference.
    ///
    /// `scope_ref` for `Approval` is an approval id; a delegation with no
    /// `scope_ref` is a global approver and matches any approval. `Rule` matches
    /// an exact policy rule id. `Channel` is reserved for a later milestone.
    pub async fn active_delegation_for(
        &self,
        workspace_id: WorkspaceId,
        to_user: &str,
        scope: DelegationScope,
        scope_ref: Option<&str>,
        now: DateTime<Utc>,
    ) -> Result<Option<ApprovalDelegation>, StoreError> {
        let to_user = to_user.trim().to_owned();
        let scope_ref = scope_ref.map(str::to_owned);
        let now_millis = codec::millis(codec::truncate(now));
        self.with_read(move |conn| {
            let candidates = codec::query_vec(
                conn,
                &format!(
                    "SELECT {DELEGATION_COLUMNS} FROM approval_delegations
                     WHERE workspace_id = ?1 AND to_user = ?2 AND state = 'active'
                       AND (expires_at IS NULL OR expires_at > ?3)
                     ORDER BY created_at DESC, id DESC"
                ),
                params![workspace_id.as_str(), &to_user, now_millis],
                rows::approval_delegation,
            )?;
            Ok(candidates
                .into_iter()
                .find(|delegation| delegation_matches(delegation, scope, scope_ref.as_deref())))
        })
        .await
    }
}
