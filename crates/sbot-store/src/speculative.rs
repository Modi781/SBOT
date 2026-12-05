//! Speculative task side table: delivery verdict and value score.

use chrono::{DateTime, Utc};
use rusqlite::params;

use sbot_domain::TaskId;

use crate::codec;
use crate::{Store, StoreError};

#[derive(Debug, Clone, PartialEq)]
pub struct SpeculativeTask {
    pub task_id: TaskId,
    pub delivered: bool,
    pub score: Option<f32>,
    pub verdict: Option<String>,
    pub reason: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Store {
    /// Mark a task as speculative. Called in the same setup path as task
    /// creation, before its first run starts.
    pub async fn mark_speculative(
        &self,
        task_id: TaskId,
        now: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        let now = codec::truncate(now);
        self.with_write(move |conn| {
            conn.execute(
                "INSERT OR IGNORE INTO speculative_tasks
                     (task_id, delivered, created_at, updated_at)
                 VALUES (?1, 0, ?2, ?2)",
                params![task_id.as_str(), codec::millis(now)],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn is_speculative(&self, task_id: TaskId) -> Result<bool, StoreError> {
        self.with_read(move |conn| {
            let count: i64 = conn.query_row(
                "SELECT COUNT(*) FROM speculative_tasks WHERE task_id = ?1",
                params![task_id.as_str()],
                |row| row.get(0),
            )?;
            Ok(count > 0)
        })
        .await
    }

    pub async fn speculative_task(
        &self,
        task_id: TaskId,
    ) -> Result<Option<SpeculativeTask>, StoreError> {
        self.with_read(move |conn| {
            codec::query_opt(
                conn,
                "SELECT task_id, delivered, score, verdict, reason, created_at, updated_at
                 FROM speculative_tasks WHERE task_id = ?1",
                params![task_id.as_str()],
                |row| {
                    let task_id: String = row.get(0)?;
                    Ok(SpeculativeTask {
                        task_id: codec::parse_id(&task_id, "task")?,
                        delivered: row.get::<_, i64>(1)? != 0,
                        score: row.get::<_, Option<f64>>(2)?.map(|value| value as f32),
                        verdict: row.get(3)?,
                        reason: row.get(4)?,
                        created_at: codec::time(row.get(5)?),
                        updated_at: codec::time(row.get(6)?),
                    })
                },
            )
        })
        .await
    }

    /// Record the value verdict for a speculative task.
    pub async fn finish_speculative(
        &self,
        task_id: TaskId,
        delivered: bool,
        score: f32,
        verdict: &str,
        reason: Option<&str>,
        now: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        let now = codec::truncate(now);
        let verdict = verdict.to_owned();
        let reason = reason.map(str::to_owned);
        self.with_write(move |conn| {
            conn.execute(
                "UPDATE speculative_tasks
                 SET delivered = ?2, score = ?3, verdict = ?4, reason = ?5, updated_at = ?6
                 WHERE task_id = ?1",
                params![
                    task_id.as_str(),
                    i64::from(delivered),
                    f64::from(score),
                    &verdict,
                    &reason,
                    codec::millis(now),
                ],
            )?;
            Ok(())
        })
        .await
    }
}
