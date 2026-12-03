//! Cost aggregation over receipt actions.
//!
//! Receipt actions store their cost in `receipts.actions_json` rather than in a
//! dedicated column, so these queries expand the JSON array with `json_each`.
//! Action timestamps are RFC3339 strings written by serde; comparisons go
//! through `julianday` so a `Z`-suffixed value, an explicit `+00:00` offset and
//! millisecond precision all compare correctly.
//!
//! All queries are workspace-scoped. The day grouping uses SQLite `date()`,
//! which normalizes RFC3339 offsets to UTC.

use chrono::{DateTime, SecondsFormat, Utc};
use rusqlite::params;
use sbot_domain::{TaskId, WorkspaceId};

use crate::codec;
use crate::{Store, StoreError};

/// Cost and action counts for a workspace since a UTC cutoff.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CostTotals {
    pub micros: u64,
    pub calls: u64,
}

/// Per-task cost aggregation, ordered by cost descending.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CostTaskBucket {
    pub task_id: TaskId,
    /// Task title, or the task id when the task row is missing.
    pub name: String,
    pub micros: u64,
    pub calls: u64,
}

/// Per-UTC-day cost aggregation (`date` is `YYYY-MM-DD`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CostDayTotal {
    pub date: String,
    pub micros: u64,
    pub calls: u64,
}

/// RFC3339 at millisecond precision, matching persisted receipt actions.
fn since_param(since: DateTime<Utc>) -> String {
    since.to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// Workspace and cutoff predicate shared by the cost queries.
const COST_FILTER: &str = "r.workspace_id = ?1
       AND json_extract(action.value, '$.at') IS NOT NULL
       AND julianday(json_extract(action.value, '$.at')) >= julianday(?2)";

impl Store {
    /// Sum receipt-action cost for a workspace at or after `since`.
    ///
    /// Returns `0` when the workspace has no receipts or no action falls inside
    /// the window. Negative or non-numeric stored costs are treated as `0` by
    /// `CAST`; the store never writes such values itself.
    pub async fn cost_since(
        &self,
        workspace_id: WorkspaceId,
        since: DateTime<Utc>,
    ) -> Result<u64, StoreError> {
        Ok(self.cost_totals(workspace_id, since).await?.micros)
    }

    /// Cost and action count for a workspace at or after `since`.
    pub async fn cost_totals(
        &self,
        workspace_id: WorkspaceId,
        since: DateTime<Utc>,
    ) -> Result<CostTotals, StoreError> {
        let since = since_param(since);
        self.with_read(move |conn| {
            let (micros, calls): (i64, i64) = conn.query_row(
                &format!(
                    "SELECT CAST(COALESCE(SUM(CAST(json_extract(action.value, '$.cost_micros') AS INTEGER)), 0) AS INTEGER),
                            COUNT(*)
                     FROM receipts r, json_each(r.actions_json) AS action
                     WHERE {COST_FILTER}"
                ),
                params![workspace_id.as_str(), since],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            Ok(CostTotals {
                micros: codec::to_u64(micros, "cost micros")?,
                calls: codec::to_u64(calls, "cost calls")?,
            })
        })
        .await
    }

    /// Aggregate receipt-action cost per task for a workspace.
    ///
    /// Only tasks with receipt actions appear. Results are ordered by cost
    /// descending and bounded by `limit`.
    pub async fn cost_by_task(
        &self,
        workspace_id: WorkspaceId,
        limit: usize,
    ) -> Result<Vec<CostTaskBucket>, StoreError> {
        let limit = codec::sql_limit(limit);
        self.with_read(move |conn| {
            codec::query_vec(
                conn,
                "SELECT r.task_id,
                        COALESCE(t.title, r.task_id) AS name,
                        CAST(COALESCE(SUM(CAST(json_extract(action.value, '$.cost_micros') AS INTEGER)), 0) AS INTEGER) AS micros,
                        COUNT(*) AS calls
                 FROM receipts r, json_each(r.actions_json) AS action
                 LEFT JOIN tasks t ON t.id = r.task_id
                 WHERE r.workspace_id = ?1
                 GROUP BY r.task_id, name
                 ORDER BY micros DESC, calls DESC, name ASC
                 LIMIT ?2",
                params![workspace_id.as_str(), limit],
                |row| {
                    Ok(CostTaskBucket {
                        task_id: codec::parse_id(&row.get::<_, String>(0)?, "task")?,
                        name: row.get(1)?,
                        micros: codec::to_u64(row.get(2)?, "cost micros")?,
                        calls: codec::to_u64(row.get(3)?, "cost calls")?,
                    })
                },
            )
        })
        .await
    }

    /// Aggregate receipt-action cost per UTC day at or after `since`.
    ///
    /// Only days with actions appear, ordered ascending. The RPC layer fills
    /// missing days when it needs a contiguous window.
    pub async fn cost_by_day(
        &self,
        workspace_id: WorkspaceId,
        since: DateTime<Utc>,
    ) -> Result<Vec<CostDayTotal>, StoreError> {
        let since = since_param(since);
        self.with_read(move |conn| {
            codec::query_vec(
                conn,
                &format!(
                    "SELECT date(json_extract(action.value, '$.at')) AS day,
                            CAST(COALESCE(SUM(CAST(json_extract(action.value, '$.cost_micros') AS INTEGER)), 0) AS INTEGER) AS micros,
                            COUNT(*) AS calls
                     FROM receipts r, json_each(r.actions_json) AS action
                     WHERE {COST_FILTER}
                     GROUP BY day
                     ORDER BY day ASC"
                ),
                params![workspace_id.as_str(), since],
                |row| {
                    Ok(CostDayTotal {
                        date: row.get(0)?,
                        micros: codec::to_u64(row.get(1)?, "cost micros")?,
                        calls: codec::to_u64(row.get(2)?, "cost calls")?,
                    })
                },
            )
        })
        .await
    }
}
