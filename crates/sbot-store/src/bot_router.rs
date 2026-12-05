//! Bot routing state: channel/thread bindings and the durable inbound queue.
//!
//! Bindings decide which bot is the single orchestrator for an inbound
//! channel or thread. The inbound queue stores every event before a model
//! call, so a restart can resume undecided events and webhook handlers never
//! wait on a planning turn.

use chrono::{DateTime, Utc};
use rusqlite::params;
use sbot_domain::{
    Bot, BotBinding, BotBindingId, BotId, BotKind, ChannelId, EventKind, ThreadId, TriggerId,
    WorkspaceId,
};

use crate::bots::BOT_COLUMNS;
use crate::codec;
use crate::rows;
use crate::{Store, StoreError, append_event_tx};

/// Most pending jobs one batch may claim.
pub const INBOUND_BATCH_MAX: usize = 20;
/// Attempts before a job is parked as failed.
pub const INBOUND_JOB_MAX_ATTEMPTS: u32 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InboundJobState {
    Pending,
    Claimed,
    Done,
    Failed,
}

impl InboundJobState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Claimed => "claimed",
            Self::Done => "done",
            Self::Failed => "failed",
        }
    }

    pub fn from_wire(value: &str) -> Option<Self> {
        Some(match value {
            "pending" => Self::Pending,
            "claimed" => Self::Claimed,
            "done" => Self::Done,
            "failed" => Self::Failed,
            _ => return None,
        })
    }
}

/// One claimed inbound job returned to the per-bot batch worker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboundJob {
    pub id: String,
    pub workspace_id: WorkspaceId,
    pub bot_id: BotId,
    pub trigger_id: TriggerId,
    pub attempts: u32,
    pub created_at: DateTime<Utc>,
}

impl Store {
    /// Resolve the bot for an inbound event: thread binding first, then the
    /// channel binding. `None` means the caller must fall back to the default
    /// bot.
    pub async fn resolve_bot_binding(
        &self,
        workspace_id: WorkspaceId,
        channel_id: ChannelId,
        thread_id: ThreadId,
    ) -> Result<Option<BotId>, StoreError> {
        self.with_read(|conn| {
            let thread: Option<String> = conn
                .query_row(
                    "SELECT bot_id FROM bot_bindings
                     WHERE workspace_id = ?1 AND thread_id = ?2",
                    params![workspace_id.as_str(), thread_id.as_str()],
                    |row| row.get(0),
                )
                .ok();
            if let Some(bot_id) = thread {
                return Ok(Some(codec::parse_id(&bot_id, "bot")?));
            }
            let channel: Option<String> = conn
                .query_row(
                    "SELECT bot_id FROM bot_bindings
                     WHERE workspace_id = ?1 AND channel_id = ?2",
                    params![workspace_id.as_str(), channel_id.as_str()],
                    |row| row.get(0),
                )
                .ok();
            channel
                .map(|bot_id| codec::parse_id(&bot_id, "bot"))
                .transpose()
        })
        .await
    }

    /// The workspace default bot, if one was assigned.
    pub async fn get_default_bot(
        &self,
        workspace_id: WorkspaceId,
    ) -> Result<Option<Bot>, StoreError> {
        self.with_read(|conn| {
            codec::query_opt(
                conn,
                &format!(
                    "SELECT {BOT_COLUMNS} FROM bots
                     WHERE workspace_id = ?1 AND is_default = 1"
                ),
                params![workspace_id.as_str()],
                rows::bot,
            )
        })
        .await
    }

    /// Make `bot_id` the workspace default, clearing the previous default.
    pub async fn set_default_bot(
        &self,
        workspace_id: WorkspaceId,
        bot_id: BotId,
    ) -> Result<Bot, StoreError> {
        self.with_write(|conn| {
            let exists: Option<String> = conn
                .query_row(
                    "SELECT id FROM bots WHERE id = ?1 AND workspace_id = ?2",
                    params![bot_id.as_str(), workspace_id.as_str()],
                    |row| row.get(0),
                )
                .ok();
            if exists.is_none() {
                return Err(StoreError::NotFound {
                    kind: "bot",
                    id: bot_id.to_string(),
                });
            }
            conn.execute(
                "UPDATE bots SET is_default = 0
                 WHERE workspace_id = ?1 AND is_default = 1",
                params![workspace_id.as_str()],
            )?;
            conn.execute(
                "UPDATE bots SET is_default = 1, updated_at = ?2
                 WHERE id = ?1 AND workspace_id = ?3",
                params![
                    bot_id.as_str(),
                    codec::millis(codec::now_millis()),
                    workspace_id.as_str(),
                ],
            )?;
            let bot = codec::query_opt(
                conn,
                &format!("SELECT {BOT_COLUMNS} FROM bots WHERE id = ?1"),
                params![bot_id.as_str()],
                rows::bot,
            )?
            .ok_or_else(|| StoreError::NotFound {
                kind: "bot",
                id: bot_id.to_string(),
            })?;
            append_event_tx(
                conn,
                workspace_id,
                EventKind::BotUpdated,
                bot.id.as_str(),
                codec::to_value(&bot, "bot")?,
            )?;
            Ok(bot)
        })
        .await
    }

    /// Create a channel or thread binding. Exactly one scope must be set.
    pub async fn create_bot_binding(&self, binding: BotBinding) -> Result<BotBinding, StoreError> {
        if binding.channel_id.is_some() == binding.thread_id.is_some() {
            return Err(StoreError::Validation(
                "bot binding needs exactly one of channel_id/thread_id".to_owned(),
            ));
        }
        let binding = BotBinding {
            created_at: codec::truncate(binding.created_at),
            ..binding
        };
        self.with_write(|conn| {
            let bot: String = conn
                .query_row(
                    "SELECT kind FROM bots WHERE id = ?1 AND workspace_id = ?2",
                    params![binding.bot_id.as_str(), binding.workspace_id.as_str()],
                    |row| row.get(0),
                )
                .map_err(|_| StoreError::NotFound {
                    kind: "bot",
                    id: binding.bot_id.to_string(),
                })?;
            let kind: BotKind = codec::decode_wire(&bot, "bot.kind")?;
            if kind != BotKind::User {
                return Err(StoreError::Validation(
                    "system bots cannot be bound to channels or threads".to_owned(),
                ));
            }
            if let Some(channel_id) = binding.channel_id {
                let workspace: Option<String> = conn
                    .query_row(
                        "SELECT workspace_id FROM channels WHERE id = ?1",
                        params![channel_id.as_str()],
                        |row| row.get(0),
                    )
                    .ok();
                if workspace != Some(binding.workspace_id.as_str()) {
                    return Err(StoreError::Validation(
                        "binding channel belongs to another workspace".to_owned(),
                    ));
                }
            }
            if let Some(thread_id) = binding.thread_id {
                let workspace: Option<String> = conn
                    .query_row(
                        "SELECT workspace_id FROM threads WHERE id = ?1",
                        params![thread_id.as_str()],
                        |row| row.get(0),
                    )
                    .ok();
                if workspace != Some(binding.workspace_id.as_str()) {
                    return Err(StoreError::Validation(
                        "binding thread belongs to another workspace".to_owned(),
                    ));
                }
            }
            conn.execute(
                "INSERT INTO bot_bindings
                     (id, workspace_id, bot_id, channel_id, thread_id, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    binding.id.as_str(),
                    binding.workspace_id.as_str(),
                    binding.bot_id.as_str(),
                    binding.channel_id.map(|id| id.as_str()),
                    binding.thread_id.map(|id| id.as_str()),
                    codec::millis(binding.created_at),
                ],
            )
            .map_err(|err| codec::conflict(err, "bot binding already exists".to_owned()))?;
            append_event_tx(
                conn,
                binding.workspace_id,
                EventKind::BotBindingChanged,
                binding.id.as_str(),
                codec::to_value(&binding, "bot_binding")?,
            )?;
            Ok(binding)
        })
        .await
    }

    /// List bindings in a workspace, optionally for one bot.
    pub async fn list_bot_bindings(
        &self,
        workspace_id: WorkspaceId,
        bot_id: Option<BotId>,
    ) -> Result<Vec<BotBinding>, StoreError> {
        self.with_read(|conn| {
            if let Some(bot_id) = bot_id {
                codec::query_vec(
                    conn,
                    "SELECT id, workspace_id, bot_id, channel_id, thread_id, created_at
                     FROM bot_bindings
                     WHERE workspace_id = ?1 AND bot_id = ?2
                     ORDER BY created_at ASC, id ASC",
                    params![workspace_id.as_str(), bot_id.as_str()],
                    bot_binding_row,
                )
            } else {
                codec::query_vec(
                    conn,
                    "SELECT id, workspace_id, bot_id, channel_id, thread_id, created_at
                     FROM bot_bindings
                     WHERE workspace_id = ?1
                     ORDER BY created_at ASC, id ASC",
                    params![workspace_id.as_str()],
                    bot_binding_row,
                )
            }
        })
        .await
    }

    /// Remove one binding and emit the change event.
    pub async fn delete_bot_binding(
        &self,
        workspace_id: WorkspaceId,
        binding_id: BotBindingId,
    ) -> Result<BotBinding, StoreError> {
        self.with_write(|conn| {
            let binding = codec::query_opt(
                conn,
                "SELECT id, workspace_id, bot_id, channel_id, thread_id, created_at
                 FROM bot_bindings WHERE id = ?1 AND workspace_id = ?2",
                params![binding_id.as_str(), workspace_id.as_str()],
                bot_binding_row,
            )?
            .ok_or_else(|| StoreError::NotFound {
                kind: "bot binding",
                id: binding_id.to_string(),
            })?;
            conn.execute(
                "DELETE FROM bot_bindings WHERE id = ?1 AND workspace_id = ?2",
                params![binding_id.as_str(), workspace_id.as_str()],
            )?;
            append_event_tx(
                conn,
                workspace_id,
                EventKind::BotBindingChanged,
                binding.id.as_str(),
                serde_json::json!({
                    "id": binding.id,
                    "bot_id": binding.bot_id,
                    "action": "deleted",
                }),
            )?;
            Ok(binding)
        })
        .await
    }

    /// Remove one binding without a pre-resolved workspace.
    pub async fn delete_bot_binding_by_id(
        &self,
        binding_id: BotBindingId,
    ) -> Result<BotBinding, StoreError> {
        let workspace_id = self
            .with_read(|conn| {
                conn.query_row(
                    "SELECT workspace_id FROM bot_bindings WHERE id = ?1",
                    params![binding_id.as_str()],
                    |row| row.get::<_, String>(0),
                )
                .map_err(|_| StoreError::NotFound {
                    kind: "bot binding",
                    id: binding_id.to_string(),
                })
            })
            .await?;
        let workspace_id = codec::parse_id(&workspace_id, "workspace")?;
        self.delete_bot_binding(workspace_id, binding_id).await
    }

    /// Insert one pending job for a trigger.
    pub async fn enqueue_inbound_job(
        &self,
        workspace_id: WorkspaceId,
        bot_id: BotId,
        trigger_id: TriggerId,
        now: DateTime<Utc>,
    ) -> Result<InboundJob, StoreError> {
        let now = codec::truncate(now);
        let id = format!("injob_{}", ulid::Ulid::new());
        self.with_write(|conn| {
            conn.execute(
                "INSERT INTO inbound_jobs
                     (id, workspace_id, bot_id, trigger_id, state, attempts,
                      available_at, created_at)
                 VALUES (?1, ?2, ?3, ?4, 'pending', 0, ?5, ?5)",
                params![
                    &id,
                    workspace_id.as_str(),
                    bot_id.as_str(),
                    trigger_id.as_str(),
                    codec::millis(now),
                ],
            )
            .map_err(|err| codec::conflict(err, format!("inbound job exists: {trigger_id}")))?;
            Ok(InboundJob {
                id,
                workspace_id,
                bot_id,
                trigger_id,
                attempts: 0,
                created_at: now,
            })
        })
        .await
    }

    /// Claim up to `limit` pending jobs for one bot.
    pub async fn claim_inbound_jobs(
        &self,
        bot_id: BotId,
        limit: usize,
        now: DateTime<Utc>,
    ) -> Result<Vec<InboundJob>, StoreError> {
        let limit = codec::sql_limit(limit.clamp(1, INBOUND_BATCH_MAX));
        let now = codec::truncate(now);
        self.with_write(move |conn| {
            let jobs = codec::query_vec(
                conn,
                "SELECT id, workspace_id, bot_id, trigger_id, attempts, created_at
                 FROM inbound_jobs
                 WHERE bot_id = ?1 AND state = 'pending' AND available_at <= ?2
                 ORDER BY created_at ASC, id ASC
                 LIMIT ?3",
                params![bot_id.as_str(), codec::millis(now), limit],
                |row| {
                    let id: String = row.get(0)?;
                    let workspace_id: String = row.get(1)?;
                    let bot_id: String = row.get(2)?;
                    let trigger_id: String = row.get(3)?;
                    let attempts: i64 = row.get(4)?;
                    let created_at: i64 = row.get(5)?;
                    Ok(InboundJob {
                        id,
                        workspace_id: codec::parse_id(&workspace_id, "workspace")?,
                        bot_id: codec::parse_id(&bot_id, "bot")?,
                        trigger_id: codec::parse_id(&trigger_id, "trigger")?,
                        attempts: codec::to_u32(attempts, "inbound_job.attempts")?,
                        created_at: codec::time(created_at),
                    })
                },
            )?;
            for job in &jobs {
                conn.execute(
                    "UPDATE inbound_jobs
                     SET state = 'claimed', claimed_at = ?2, attempts = attempts + 1
                     WHERE id = ?1 AND state = 'pending'",
                    params![&job.id, codec::millis(now)],
                )?;
            }
            Ok(jobs)
        })
        .await
    }

    /// Settle a claimed job after the bot applied its decision.
    pub async fn settle_inbound_job(
        &self,
        id: &str,
        state: InboundJobState,
        last_error: Option<&str>,
    ) -> Result<(), StoreError> {
        if !matches!(state, InboundJobState::Done | InboundJobState::Failed) {
            return Err(StoreError::Validation(
                "inbound job can only settle as done or failed".to_owned(),
            ));
        }
        let id = id.to_owned();
        let last_error = last_error.map(str::to_owned);
        self.with_write(move |conn| {
            conn.execute(
                "UPDATE inbound_jobs
                 SET state = ?2, last_error = ?3
                 WHERE id = ?1 AND state = 'claimed'",
                params![id, state.as_str(), last_error],
            )?;
            Ok(())
        })
        .await
    }

    /// Return a claimed job to the queue, or park it after the attempt limit.
    pub async fn retry_inbound_job(
        &self,
        id: &str,
        error: &str,
        available_at: DateTime<Utc>,
    ) -> Result<InboundJobState, StoreError> {
        let id = id.to_owned();
        let error = error.to_owned();
        let available_at = codec::truncate(available_at);
        self.with_write(move |conn| {
            let attempts: i64 = conn
                .query_row(
                    "SELECT attempts FROM inbound_jobs WHERE id = ?1 AND state = 'claimed'",
                    params![&id],
                    |row| row.get(0),
                )
                .map_err(|_| StoreError::NotFound {
                    kind: "inbound job",
                    id: id.clone(),
                })?;
            let attempts = codec::to_u32(attempts, "inbound_job.attempts")?;
            let next = if attempts >= INBOUND_JOB_MAX_ATTEMPTS {
                InboundJobState::Failed
            } else {
                InboundJobState::Pending
            };
            conn.execute(
                "UPDATE inbound_jobs
                 SET state = ?2, last_error = ?3, available_at = ?4, claimed_at = NULL
                 WHERE id = ?1",
                params![&id, next.as_str(), &error, codec::millis(available_at)],
            )?;
            Ok(next)
        })
        .await
    }

    /// Requeue claims left behind by a crashed process.
    pub async fn requeue_stale_inbound_jobs(
        &self,
        claimed_before: DateTime<Utc>,
        available_at: DateTime<Utc>,
    ) -> Result<usize, StoreError> {
        let claimed_before = codec::truncate(claimed_before);
        let available_at = codec::truncate(available_at);
        self.with_write(move |conn| {
            let updated = conn.execute(
                "UPDATE inbound_jobs
                 SET state = 'pending', claimed_at = NULL, available_at = ?2
                 WHERE state = 'claimed' AND (claimed_at IS NULL OR claimed_at < ?1)",
                params![codec::millis(claimed_before), codec::millis(available_at)],
            )?;
            Ok(updated)
        })
        .await
    }

    /// Number of pending jobs for one bot, used by metrics and health.
    pub async fn pending_inbound_count(&self, bot_id: BotId) -> Result<u64, StoreError> {
        self.with_read(move |conn| {
            let count: i64 = conn.query_row(
                "SELECT COUNT(*) FROM inbound_jobs WHERE bot_id = ?1 AND state = 'pending'",
                params![bot_id.as_str()],
                |row| row.get(0),
            )?;
            codec::to_u64(count, "inbound_jobs.count")
        })
        .await
    }
}

fn bot_binding_row(row: &rusqlite::Row<'_>) -> Result<BotBinding, StoreError> {
    let id: String = row.get("id")?;
    let workspace_id: String = row.get("workspace_id")?;
    let bot_id: String = row.get("bot_id")?;
    let channel_id: Option<String> = row.get("channel_id")?;
    let thread_id: Option<String> = row.get("thread_id")?;
    Ok(BotBinding {
        id: codec::parse_id(&id, "bot binding")?,
        workspace_id: codec::parse_id(&workspace_id, "workspace")?,
        bot_id: codec::parse_id(&bot_id, "bot")?,
        channel_id: codec::parse_opt_id(channel_id, "channel")?,
        thread_id: codec::parse_opt_id(thread_id, "thread")?,
        created_at: codec::time(row.get("created_at")?),
    })
}
