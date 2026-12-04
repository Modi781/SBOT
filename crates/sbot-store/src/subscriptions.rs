//! Generic user subscriptions (threads, PRs, mail threads, group topics).
//!
//! Subscriptions are anchors, not pollers: external activity arrives through
//! triggers and the engine touches `last_activity_at` for linked threads. No
//! provider API is called from this module.

use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, params};
use sbot_domain::{
    EventKind, Subscription, SubscriptionId, SubscriptionState, ThreadId, WorkspaceId,
};

use crate::codec;
use crate::{Store, StoreError, append_event_tx};

const COLUMNS: &str = "id, workspace_id, kind, target, thread_id, label, state, created_by, \
                       created_at, updated_at, last_activity_at";

/// Maximum rows returned by `subscriptions.list`, regardless of the request.
pub const SUBSCRIPTION_LIST_MAX: usize = 500;

fn row(row: &rusqlite::Row<'_>) -> Result<Subscription, StoreError> {
    let id: String = row.get("id")?;
    let workspace_id: String = row.get("workspace_id")?;
    let thread_id: Option<String> = row.get("thread_id")?;
    let kind: String = row.get("kind")?;
    let state: String = row.get("state")?;
    Ok(Subscription {
        id: codec::parse_id(&id, "subscription")?,
        workspace_id: codec::parse_id(&workspace_id, "workspace")?,
        kind: codec::decode_wire(&kind, "subscription.kind")?,
        target: row.get("target")?,
        thread_id: codec::parse_opt_id(thread_id, "thread")?,
        label: row.get("label")?,
        state: codec::decode_wire(&state, "subscription.state")?,
        created_by: row.get("created_by")?,
        created_at: codec::time(row.get("created_at")?),
        updated_at: codec::time(row.get("updated_at")?),
        last_activity_at: codec::opt_time(row.get("last_activity_at")?),
    })
}

fn fetch(conn: &rusqlite::Connection, id: SubscriptionId) -> Result<Subscription, StoreError> {
    codec::query_opt(
        conn,
        &format!("SELECT {COLUMNS} FROM subscriptions WHERE id = ?1"),
        params![id.as_str()],
        row,
    )?
    .ok_or_else(|| StoreError::NotFound {
        kind: "subscription",
        id: id.to_string(),
    })
}

impl Store {
    /// Insert a subscription and emit `subscription_created`.
    ///
    /// `(workspace_id, kind, target)` is unique. When `thread_id` is set it must
    /// exist and belong to the same workspace, so a subscription can never
    /// bridge two workspaces.
    pub async fn create_subscription(
        &self,
        subscription: Subscription,
    ) -> Result<Subscription, StoreError> {
        let target = subscription.target.trim().to_owned();
        if target.is_empty() {
            return Err(StoreError::Validation(
                "subscription.target must not be empty".to_owned(),
            ));
        }
        if subscription.created_by.trim().is_empty() {
            return Err(StoreError::Validation(
                "subscription.created_by must not be empty".to_owned(),
            ));
        }
        let label = subscription
            .label
            .map(|text| text.trim().to_owned())
            .filter(|text| !text.is_empty());
        let subscription = Subscription {
            target,
            label,
            created_at: codec::truncate(subscription.created_at),
            updated_at: codec::truncate(subscription.updated_at),
            last_activity_at: codec::opt_truncate(subscription.last_activity_at),
            ..subscription
        };
        self.with_write(move |conn| {
            let workspace_exists: i64 = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM workspaces WHERE id = ?1)",
                params![subscription.workspace_id.as_str()],
                |row| row.get(0),
            )?;
            if workspace_exists == 0 {
                return Err(StoreError::NotFound {
                    kind: "workspace",
                    id: subscription.workspace_id.to_string(),
                });
            }
            if let Some(thread_id) = subscription.thread_id {
                ensure_thread_in_workspace(conn, thread_id, subscription.workspace_id)?;
            }

            conn.execute(
                "INSERT INTO subscriptions
                     (id, workspace_id, kind, target, thread_id, label, state, created_by,
                      created_at, updated_at, last_activity_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    subscription.id.as_str(),
                    subscription.workspace_id.as_str(),
                    codec::wire(&subscription.kind)?,
                    &subscription.target,
                    subscription.thread_id.map(|id| id.as_str()),
                    subscription.label.as_deref(),
                    codec::wire(&subscription.state)?,
                    &subscription.created_by,
                    codec::millis(subscription.created_at),
                    codec::millis(subscription.updated_at),
                    codec::opt_millis(subscription.last_activity_at),
                ],
            )
            .map_err(|error| {
                codec::conflict(
                    error,
                    format!(
                        "subscription already exists for {} target {}",
                        subscription.kind.as_str(),
                        subscription.target
                    ),
                )
            })?;
            append_event_tx(
                conn,
                subscription.workspace_id,
                EventKind::SubscriptionCreated,
                subscription.id.as_str(),
                codec::to_value(&subscription, "subscription")?,
            )?;
            Ok(subscription)
        })
        .await
    }

    /// List subscriptions in a workspace, most recently active first.
    ///
    /// Rows without activity sort after rows with activity because SQLite puts
    /// NULL last in a `DESC` order. The result is capped at
    /// [`SUBSCRIPTION_LIST_MAX`] rows.
    pub async fn list_subscriptions(
        &self,
        workspace_id: WorkspaceId,
        state: Option<SubscriptionState>,
        limit: usize,
    ) -> Result<Vec<Subscription>, StoreError> {
        let limit = codec::sql_limit(limit.min(SUBSCRIPTION_LIST_MAX));
        self.with_read(|conn| match state {
            Some(state) => codec::query_vec(
                conn,
                &format!(
                    "SELECT {COLUMNS} FROM subscriptions
                     WHERE workspace_id = ?1 AND state = ?2
                     ORDER BY last_activity_at DESC, updated_at DESC, id DESC LIMIT ?3"
                ),
                params![workspace_id.as_str(), codec::wire(&state)?, limit],
                row,
            ),
            None => codec::query_vec(
                conn,
                &format!(
                    "SELECT {COLUMNS} FROM subscriptions
                     WHERE workspace_id = ?1
                     ORDER BY last_activity_at DESC, updated_at DESC, id DESC LIMIT ?2"
                ),
                params![workspace_id.as_str(), limit],
                row,
            ),
        })
        .await
    }

    /// List subscriptions bound to one thread, most recently active first.
    ///
    /// The result is capped at [`SUBSCRIPTION_LIST_MAX`] rows. Threads are
    /// workspace-scoped at creation, so a thread filter cannot cross
    /// workspaces; the RPC handler still validates the thread's workspace.
    pub async fn list_subscriptions_for_thread(
        &self,
        thread_id: ThreadId,
        limit: usize,
    ) -> Result<Vec<Subscription>, StoreError> {
        let limit = codec::sql_limit(limit.min(SUBSCRIPTION_LIST_MAX));
        self.with_read(|conn| {
            codec::query_vec(
                conn,
                &format!(
                    "SELECT {COLUMNS} FROM subscriptions
                     WHERE thread_id = ?1
                     ORDER BY last_activity_at DESC, updated_at DESC, id DESC LIMIT ?2"
                ),
                params![thread_id.as_str(), limit],
                row,
            )
        })
        .await
    }

    /// Fetch one subscription regardless of state.
    pub async fn get_subscription(
        &self,
        id: SubscriptionId,
    ) -> Result<Option<Subscription>, StoreError> {
        self.with_read(|conn| {
            codec::query_opt(
                conn,
                &format!("SELECT {COLUMNS} FROM subscriptions WHERE id = ?1"),
                params![id.as_str()],
                row,
            )
        })
        .await
    }

    /// Set the subscription state and emit `subscription_updated`.
    pub async fn update_subscription_state(
        &self,
        id: SubscriptionId,
        state: SubscriptionState,
    ) -> Result<Subscription, StoreError> {
        self.with_write(move |conn| {
            let subscription = fetch(conn, id)?;
            let updated_at = codec::now_millis();
            conn.execute(
                "UPDATE subscriptions SET state = ?2, updated_at = ?3 WHERE id = ?1",
                params![id.as_str(), codec::wire(&state)?, codec::millis(updated_at)],
            )?;
            let updated = Subscription {
                state,
                updated_at,
                ..subscription
            };
            append_event_tx(
                conn,
                updated.workspace_id,
                EventKind::SubscriptionUpdated,
                updated.id.as_str(),
                codec::to_value(&updated, "subscription")?,
            )?;
            Ok(updated)
        })
        .await
    }

    /// Delete a subscription and emit `subscription_deleted`.
    ///
    /// The removed row is returned so callers can audit the target that was
    /// unsubscribed.
    pub async fn delete_subscription(
        &self,
        id: SubscriptionId,
    ) -> Result<Subscription, StoreError> {
        self.with_write(move |conn| {
            let subscription = fetch(conn, id)?;
            conn.execute(
                "DELETE FROM subscriptions WHERE id = ?1",
                params![id.as_str()],
            )?;
            append_event_tx(
                conn,
                subscription.workspace_id,
                EventKind::SubscriptionDeleted,
                subscription.id.as_str(),
                codec::to_value(&subscription, "subscription")?,
            )?;
            Ok(subscription)
        })
        .await
    }

    /// Record inbound activity for active subscriptions bound to `thread_id`.
    ///
    /// The write is monotonic: an older timestamp never overwrites a newer one,
    /// so concurrent triggers cannot rewind the activity clock. Returns the
    /// number of rows touched. Muted and archived subscriptions are ignored.
    pub async fn touch_subscription_activity(
        &self,
        workspace_id: WorkspaceId,
        thread_id: ThreadId,
        at: DateTime<Utc>,
    ) -> Result<usize, StoreError> {
        let at = codec::truncate(at);
        self.with_write(move |conn| {
            let touched = conn.execute(
                "UPDATE subscriptions SET last_activity_at = ?3
                 WHERE workspace_id = ?1
                   AND thread_id = ?2
                   AND state = 'active'
                   AND (last_activity_at IS NULL OR last_activity_at < ?3)",
                params![workspace_id.as_str(), thread_id.as_str(), codec::millis(at),],
            )?;
            Ok(touched)
        })
        .await
    }
}

fn ensure_thread_in_workspace(
    conn: &rusqlite::Connection,
    thread_id: ThreadId,
    workspace_id: WorkspaceId,
) -> Result<(), StoreError> {
    let thread_workspace: Option<String> = conn
        .query_row(
            "SELECT workspace_id FROM threads WHERE id = ?1",
            params![thread_id.as_str()],
            |row| row.get(0),
        )
        .optional()?;
    match thread_workspace {
        None => Err(StoreError::NotFound {
            kind: "thread",
            id: thread_id.to_string(),
        }),
        Some(found) if found != workspace_id.as_str() => Err(StoreError::Conflict(format!(
            "thread {thread_id} does not belong to workspace {workspace_id}"
        ))),
        Some(_) => Ok(()),
    }
}
