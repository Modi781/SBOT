//! Email draft persistence and the draft approval state machine.

use chrono::{DateTime, Utc};
use rusqlite::{Row, params};
use sbot_domain::{EmailDraft, EmailDraftId, EmailDraftState, EventKind, WorkspaceId, now};

use crate::{Store, StoreError, append_event_tx, codec};

const COLUMNS: &str = "id, workspace_id, to_address, subject, body, in_reply_to, \
                       references_json, state, created_by, created_at, updated_at, \
                       approved_at, rejected_at, error";

fn row(row: &Row<'_>) -> Result<EmailDraft, StoreError> {
    let id: String = row.get("id")?;
    let workspace_id: String = row.get("workspace_id")?;
    let in_reply_to: Option<String> = row.get("in_reply_to")?;
    let references_json: String = row.get("references_json")?;
    let state: String = row.get("state")?;
    Ok(EmailDraft {
        id: codec::parse_id(&id, "email draft")?,
        workspace_id: codec::parse_id(&workspace_id, "workspace")?,
        to_address: row.get("to_address")?,
        subject: row.get("subject")?,
        body: row.get("body")?,
        in_reply_to,
        references: codec::from_json(&references_json, "email draft references")?,
        state: codec::decode_wire(&state, "email_draft.state")?,
        created_by: row.get("created_by")?,
        created_at: codec::time(row.get("created_at")?),
        updated_at: codec::time(row.get("updated_at")?),
        approved_at: codec::opt_time(row.get("approved_at")?),
        rejected_at: codec::opt_time(row.get("rejected_at")?),
        error: row.get("error")?,
    })
}

fn fetch(conn: &rusqlite::Connection, id: EmailDraftId) -> Result<EmailDraft, StoreError> {
    codec::query_opt(
        conn,
        &format!("SELECT {COLUMNS} FROM email_drafts WHERE id = ?1"),
        params![id.as_str()],
        row,
    )?
    .ok_or_else(|| StoreError::NotFound {
        kind: "email draft",
        id: id.to_string(),
    })
}

impl Store {
    /// Persist a new draft (always starts in `Draft`).
    pub async fn create_email_draft(&self, draft: EmailDraft) -> Result<EmailDraft, StoreError> {
        let draft = EmailDraft {
            created_at: codec::truncate(draft.created_at),
            updated_at: codec::truncate(draft.updated_at),
            approved_at: codec::opt_truncate(draft.approved_at),
            rejected_at: codec::opt_truncate(draft.rejected_at),
            ..draft
        };
        self.with_write(|conn| {
            let references_json = codec::to_json(&draft.references, "email draft references")?;
            conn.execute(
                "INSERT INTO email_drafts
                     (id, workspace_id, to_address, subject, body, in_reply_to,
                      references_json, state, created_by, created_at, updated_at,
                      approved_at, rejected_at, error)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                params![
                    draft.id.as_str(),
                    draft.workspace_id.as_str(),
                    &draft.to_address,
                    &draft.subject,
                    &draft.body,
                    draft.in_reply_to.as_deref(),
                    references_json,
                    codec::wire(&draft.state)?,
                    &draft.created_by,
                    codec::millis(draft.created_at),
                    codec::millis(draft.updated_at),
                    codec::opt_millis(draft.approved_at),
                    codec::opt_millis(draft.rejected_at),
                    draft.error.as_deref(),
                ],
            )
            .map_err(|error| codec::conflict(error, format!("email draft exists: {}", draft.id)))?;
            append_event_tx(
                conn,
                draft.workspace_id,
                EventKind::EmailDraftUpdated,
                draft.id.as_str(),
                codec::to_value(&draft, "email draft")?,
            )?;
            Ok(draft)
        })
        .await
    }

    pub async fn get_email_draft(
        &self,
        id: EmailDraftId,
    ) -> Result<Option<EmailDraft>, StoreError> {
        self.with_read(|conn| {
            fetch(conn, id).map(Some).or_else(|error| match error {
                StoreError::NotFound { .. } => Ok(None),
                other => Err(other),
            })
        })
        .await
    }

    pub async fn list_email_drafts(
        &self,
        workspace_id: WorkspaceId,
        state: Option<EmailDraftState>,
        limit: usize,
    ) -> Result<Vec<EmailDraft>, StoreError> {
        let limit = codec::sql_limit(limit);
        self.with_read(|conn| match state {
            Some(state) => codec::query_vec(
                conn,
                &format!(
                    "SELECT {COLUMNS} FROM email_drafts
                     WHERE workspace_id = ?1 AND state = ?2
                     ORDER BY created_at ASC, id ASC LIMIT ?3"
                ),
                params![workspace_id.as_str(), codec::wire(&state)?, limit],
                row,
            ),
            None => codec::query_vec(
                conn,
                &format!(
                    "SELECT {COLUMNS} FROM email_drafts
                     WHERE workspace_id = ?1
                     ORDER BY created_at ASC, id ASC LIMIT ?2"
                ),
                params![workspace_id.as_str(), limit],
                row,
            ),
        })
        .await
    }

    /// Apply a validated draft transition and emit `email_draft_updated`.
    pub async fn transition_email_draft(
        &self,
        id: EmailDraftId,
        next: EmailDraftState,
        now: DateTime<Utc>,
        error: Option<String>,
    ) -> Result<EmailDraft, StoreError> {
        let now = codec::truncate(now);
        self.with_write(|conn| {
            let draft = fetch(conn, id)?;
            if !draft.state.can_transition_to(next) {
                return Err(StoreError::InvalidTransition {
                    from: format!("{:?}", draft.state),
                    to: format!("{next:?}"),
                });
            }
            let approved_at = (next == EmailDraftState::Approved)
                .then_some(now)
                .or(draft.approved_at);
            let rejected_at = (next == EmailDraftState::Rejected)
                .then_some(now)
                .or(draft.rejected_at);
            conn.execute(
                "UPDATE email_drafts
                 SET state = ?2, updated_at = ?3, approved_at = ?4,
                     rejected_at = ?5, error = ?6
                 WHERE id = ?1",
                params![
                    id.as_str(),
                    codec::wire(&next)?,
                    codec::millis(now),
                    codec::opt_millis(approved_at),
                    codec::opt_millis(rejected_at),
                    error.as_deref(),
                ],
            )?;
            let updated = EmailDraft {
                state: next,
                updated_at: now,
                approved_at,
                rejected_at,
                error,
                ..draft
            };
            append_event_tx(
                conn,
                updated.workspace_id,
                EventKind::EmailDraftUpdated,
                updated.id.as_str(),
                codec::to_value(&updated, "email draft")?,
            )?;
            Ok(updated)
        })
        .await
    }

    /// Cancel a draft by moving it to `Rejected`.
    ///
    /// Cancellation is allowed from every non-terminal state (`Draft`,
    /// `PendingApproval`, `Approved`, `Queued`), which the generic
    /// [`EmailDraftState::can_transition_to`] table deliberately does not
    /// express. Calling it on an already rejected draft returns that draft
    /// unchanged, so retries are idempotent.
    pub async fn cancel_email_draft(
        &self,
        id: EmailDraftId,
        reason: Option<&str>,
    ) -> Result<EmailDraft, StoreError> {
        let now = codec::truncate(now());
        self.with_write(|conn| {
            let draft = fetch(conn, id)?;
            if draft.state == EmailDraftState::Rejected {
                return Ok(draft);
            }
            if !matches!(
                draft.state,
                EmailDraftState::Draft
                    | EmailDraftState::PendingApproval
                    | EmailDraftState::Approved
                    | EmailDraftState::Queued
            ) {
                return Err(StoreError::InvalidTransition {
                    from: format!("{:?}", draft.state),
                    to: format!("{:?}", EmailDraftState::Rejected),
                });
            }
            let error = Some(reason.unwrap_or("cancelled").to_owned());
            conn.execute(
                "UPDATE email_drafts
                 SET state = 'rejected', updated_at = ?2, rejected_at = ?3, error = ?4
                 WHERE id = ?1",
                params![
                    id.as_str(),
                    codec::millis(now),
                    codec::millis(now),
                    error.as_deref(),
                ],
            )?;
            let updated = EmailDraft {
                state: EmailDraftState::Rejected,
                updated_at: now,
                rejected_at: Some(now),
                error,
                ..draft
            };
            append_event_tx(
                conn,
                updated.workspace_id,
                EventKind::EmailDraftUpdated,
                updated.id.as_str(),
                codec::to_value(&updated, "email draft")?,
            )?;
            Ok(updated)
        })
        .await
    }
}
