//! Main-agent (bot) and conversation persistence.
//!
//! A bot owns a durable chat transcript. Worker lifecycle reports are appended
//! to the same transcript with their task id and triggering state, which makes
//! replaying the event log idempotent. Bot mutations append their own events so
//! connected clients reload on the normal sync path.

use rusqlite::params;
use sbot_domain::{
    Bot, BotConversationSummary, BotId, BotKind, BotMessage, BotMessageId, BotThreadSummary,
    EventKind, Task, TaskId, TaskState, ThreadId, WorkspaceId, now,
};

use crate::codec;
use crate::rows;
use crate::{Store, StoreError, append_event_tx};

pub(crate) const BOT_COLUMNS: &str = "id, workspace_id, name, instructions, model, worker_model, \
                           reasoning_effort, approval_mode, is_default, kind, created_at, updated_at";
const BOT_MESSAGE_COLUMNS: &str = "id, bot_id, workspace_id, role, content, task_id, task_state, \
                                  thread_id, channel_id, trigger_id, dedupe_key, \
                                  metadata_json, created_at";
const TASK_COLUMNS: &str = "id, workspace_id, thread_id, title, state, mandate_json, \
                            policy_version, device_id, project_id, skill_id, bot_id, \
                            memory_mode, created_at, ended_at";

/// Upper bound for one bot transcript read.
pub const BOT_MESSAGE_LIMIT_MAX: usize = 500;

/// Upper bound for one bot thread summary read.
pub const BOT_THREAD_LIMIT_MAX: usize = 100;

/// Result of deleting one bot.
pub struct DeletedBot {
    /// The removed row, returned so callers can audit its name and kind.
    pub bot: Bot,
    /// The user bot promoted to workspace default when a default was removed.
    pub promoted_default: Option<BotId>,
}

impl Store {
    /// Insert a bot and emit `bot_created`.
    ///
    /// The first user bot in a workspace becomes the default fallback for
    /// unbound inbound channels. Callers may pass `is_default = true`
    /// explicitly; the partial unique index keeps it single per workspace.
    pub async fn create_bot(&self, bot: Bot) -> Result<Bot, StoreError> {
        let mut bot = Bot {
            created_at: codec::truncate(bot.created_at),
            updated_at: codec::truncate(bot.updated_at),
            ..bot
        };
        self.with_write(|conn| {
            if !bot.is_default && bot.kind == BotKind::User {
                let defaults: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM bots WHERE workspace_id = ?1 AND is_default = 1",
                    params![bot.workspace_id.as_str()],
                    |row| row.get(0),
                )?;
                bot.is_default = defaults == 0;
            }
            conn.execute(
                "INSERT INTO bots
                     (id, workspace_id, name, instructions, model, worker_model,
                      reasoning_effort, approval_mode, is_default, kind, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                params![
                    bot.id.as_str(),
                    bot.workspace_id.as_str(),
                    &bot.name,
                    &bot.instructions,
                    &bot.model,
                    &bot.worker_model,
                    bot.reasoning_effort
                        .map(|effort| codec::wire(&effort))
                        .transpose()?,
                    codec::wire(&bot.approval_mode)?,
                    i64::from(bot.is_default),
                    codec::wire(&bot.kind)?,
                    codec::millis(bot.created_at),
                    codec::millis(bot.updated_at),
                ],
            )
            .map_err(|err| codec::conflict(err, format!("bot already exists: {}", bot.id)))?;
            append_event_tx(
                conn,
                bot.workspace_id,
                EventKind::BotCreated,
                bot.id.as_str(),
                codec::to_value(&bot, "bot")?,
            )?;
            Ok(bot)
        })
        .await
    }

    /// Replace one bot's user-editable configuration and emit `bot_updated`.
    ///
    /// Identity, workspace, default flag and kind are fixed by the caller's
    /// row; only the cockpit fields (name, instructions, router model, worker
    /// model, reasoning effort and approval mode) are written here.
    pub async fn update_bot(&self, bot: Bot) -> Result<Bot, StoreError> {
        let updated_at = codec::truncate(now());
        self.with_write(|conn| {
            let changed = conn.execute(
                "UPDATE bots
                 SET name = ?2, instructions = ?3, model = ?4, worker_model = ?5,
                     reasoning_effort = ?6, approval_mode = ?7, updated_at = ?8
                 WHERE id = ?1",
                params![
                    bot.id.as_str(),
                    &bot.name,
                    &bot.instructions,
                    &bot.model,
                    &bot.worker_model,
                    bot.reasoning_effort
                        .map(|effort| codec::wire(&effort))
                        .transpose()?,
                    codec::wire(&bot.approval_mode)?,
                    codec::millis(updated_at),
                ],
            )?;
            if changed == 0 {
                return Err(StoreError::NotFound {
                    kind: "bot",
                    id: bot.id.to_string(),
                });
            }
            let bot = Bot { updated_at, ..bot };
            append_event_tx(
                conn,
                bot.workspace_id,
                EventKind::BotUpdated,
                bot.id.as_str(),
                codec::to_value(&bot, "bot")?,
            )?;
            Ok(bot)
        })
        .await
    }

    /// Fetch one bot by id.
    pub async fn get_bot(&self, id: BotId) -> Result<Option<Bot>, StoreError> {
        self.with_read(|conn| {
            codec::query_opt(
                conn,
                &format!("SELECT {BOT_COLUMNS} FROM bots WHERE id = ?1"),
                params![id.as_str()],
                rows::bot,
            )
        })
        .await
    }

    /// List a workspace's bots, oldest first.
    pub async fn list_bots(&self, workspace_id: WorkspaceId) -> Result<Vec<Bot>, StoreError> {
        self.with_read(|conn| {
            codec::query_vec(
                conn,
                &format!(
                    "SELECT {BOT_COLUMNS} FROM bots
                     WHERE workspace_id = ?1
                     ORDER BY created_at ASC, id ASC"
                ),
                params![workspace_id.as_str()],
                rows::bot,
            )
        })
        .await
    }

    /// Append one conversation message and emit `bot_message_created`.
    ///
    /// A non-null `dedupe_key` makes the insert idempotent: replaying an event
    /// log returns the existing row instead of failing or duplicating it.
    pub async fn insert_bot_message(&self, message: BotMessage) -> Result<BotMessage, StoreError> {
        let message = BotMessage {
            created_at: codec::truncate(message.created_at),
            ..message
        };
        self.with_write(|conn| {
            let metadata_json = codec::to_json(&message.metadata, "bot_message.metadata")?;
            let sql = if message.dedupe_key.is_some() {
                "INSERT OR IGNORE INTO bot_messages"
            } else {
                "INSERT INTO bot_messages"
            };
            let inserted = conn
                .execute(
                    &format!(
                        "{sql}
                         (id, bot_id, workspace_id, role, content, task_id, task_state,
                          thread_id, channel_id, trigger_id, dedupe_key, metadata_json, created_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)"
                    ),
                    params![
                        message.id.as_str(),
                        message.bot_id.as_str(),
                        message.workspace_id.as_str(),
                        codec::wire(&message.role)?,
                        &message.content,
                        message.task_id.map(|id| id.as_str()),
                        message
                            .task_state
                            .map(|state| codec::wire(&state))
                            .transpose()?,
                        message.thread_id.map(|id| id.as_str()),
                        message.channel_id.map(|id| id.as_str()),
                        message.trigger_id.map(|id| id.as_str()),
                        &message.dedupe_key,
                        metadata_json,
                        codec::millis(message.created_at),
                    ],
                )
                .map_err(|err| {
                    codec::conflict(err, format!("bot message exists: {}", message.id))
                })?;
            if inserted == 0 {
                // `INSERT OR IGNORE` only runs when a dedupe key is present, so
                // the row can be resolved by that key.
                let existing = codec::query_opt(
                    conn,
                    &format!(
                        "SELECT {BOT_MESSAGE_COLUMNS} FROM bot_messages WHERE dedupe_key = ?1"
                    ),
                    params![message.dedupe_key.as_deref().unwrap_or_default()],
                    rows::bot_message,
                )?;
                return existing.ok_or_else(|| {
                    StoreError::Validation(format!(
                        "bot message insert was ignored but no dedupe row exists: {}",
                        message.id
                    ))
                });
            }
            append_event_tx(
                conn,
                message.workspace_id,
                EventKind::BotMessageCreated,
                message.id.as_str(),
                codec::to_value(&message, "bot_message")?,
            )?;
            Ok(message)
        })
        .await
    }

    /// Read the newest `limit` messages in chronological order.
    pub async fn list_bot_messages(
        &self,
        bot_id: BotId,
        limit: usize,
    ) -> Result<Vec<BotMessage>, StoreError> {
        let limit = codec::sql_limit(limit.min(BOT_MESSAGE_LIMIT_MAX));
        self.with_read(|conn| {
            codec::query_vec(
                conn,
                &format!(
                    "SELECT * FROM (
                         SELECT {BOT_MESSAGE_COLUMNS} FROM bot_messages
                         WHERE bot_id = ?1
                         ORDER BY created_at DESC, id DESC
                         LIMIT ?2
                     )
                     ORDER BY created_at ASC, id ASC"
                ),
                params![bot_id.as_str(), limit],
                rows::bot_message,
            )
        })
        .await
    }

    /// Read the newest `limit` messages for one bot thread.
    pub async fn list_bot_messages_for_thread(
        &self,
        bot_id: BotId,
        thread_id: ThreadId,
        limit: usize,
    ) -> Result<Vec<BotMessage>, StoreError> {
        let limit = codec::sql_limit(limit.min(BOT_MESSAGE_LIMIT_MAX));
        self.with_read(|conn| {
            codec::query_vec(
                conn,
                &format!(
                    "SELECT * FROM (
                         SELECT {BOT_MESSAGE_COLUMNS} FROM bot_messages
                         WHERE bot_id = ?1 AND thread_id = ?2
                         ORDER BY created_at DESC, id DESC
                         LIMIT ?3
                     )
                     ORDER BY created_at ASC, id ASC"
                ),
                params![bot_id.as_str(), thread_id.as_str(), limit],
                rows::bot_message,
            )
        })
        .await
    }

    /// One page of a bot transcript, newest page first.
    ///
    /// `before` is the oldest message the client already holds; the result is
    /// the `limit` messages immediately older than it, returned in
    /// chronological order. `has_more` reports whether even older messages
    /// exist, so the client can stop when it reaches the start of the thread.
    pub async fn list_bot_messages_page(
        &self,
        bot_id: BotId,
        thread_id: Option<ThreadId>,
        before: Option<BotMessageId>,
        limit: usize,
    ) -> Result<(Vec<BotMessage>, bool), StoreError> {
        let limit = codec::sql_limit(limit.min(BOT_MESSAGE_LIMIT_MAX));
        let before = before.map(|id| id.to_string());
        let thread_id = thread_id.map(|id| id.to_string());
        // Fetch one extra row to learn whether the transcript continues.
        let fetch = limit.saturating_add(1);
        let mut messages = self
            .with_read(|conn| {
                codec::query_vec(
                    conn,
                    &format!(
                        "WITH anchor AS (
                             SELECT created_at FROM bot_messages
                             WHERE id = ?2 AND bot_id = ?1
                         )
                         SELECT * FROM (
                             SELECT {BOT_MESSAGE_COLUMNS} FROM bot_messages
                             WHERE bot_id = ?1
                               AND (?3 IS NULL OR thread_id = ?3)
                               AND (
                                   ?2 IS NULL
                                   OR created_at < (SELECT created_at FROM anchor)
                                   OR (
                                       created_at = (SELECT created_at FROM anchor)
                                       AND id < ?2
                                   )
                               )
                             ORDER BY created_at DESC, id DESC
                             LIMIT ?4
                         )
                         ORDER BY created_at ASC, id ASC"
                    ),
                    params![bot_id.as_str(), before, thread_id, fetch],
                    rows::bot_message,
                )
            })
            .await?;
        let has_more = messages.len() > limit as usize;
        if has_more {
            // The extra oldest row only proves older history exists.
            messages.remove(0);
        }
        Ok((messages, has_more))
    }

    /// The newest message id in a bot transcript, if any.
    pub async fn latest_bot_message_id(
        &self,
        bot_id: BotId,
    ) -> Result<Option<BotMessageId>, StoreError> {
        self.with_read(|conn| {
            codec::query_opt(
                conn,
                "SELECT id FROM bot_messages
                 WHERE bot_id = ?1
                 ORDER BY created_at DESC, id DESC
                 LIMIT 1",
                params![bot_id.as_str()],
                |row| {
                    let id: String = row.get(0)?;
                    codec::parse_id(&id, "bot_message")
                },
            )
        })
        .await
    }

    /// Read the durable read watermark for one bot transcript.
    ///
    /// The returned id is the newest message the user has seen; `None` means
    /// nothing has been read yet.
    pub async fn bot_read_mark(&self, bot_id: BotId) -> Result<Option<BotMessageId>, StoreError> {
        self.with_read(|conn| {
            codec::query_opt(
                conn,
                "SELECT last_read_id FROM bot_reads
                 WHERE bot_id = ?1 AND last_read_id <> ''",
                params![bot_id.as_str()],
                |row| {
                    let id: String = row.get(0)?;
                    codec::parse_id(&id, "bot_message")
                },
            )
        })
        .await
    }

    /// Advance one bot's read mark and return the remaining unread count.
    ///
    /// `message_id = None` marks the whole transcript read. The update is
    /// monotonic: a stale or older mark never moves the watermark backwards.
    pub async fn mark_bot_read(
        &self,
        bot_id: BotId,
        message_id: Option<BotMessageId>,
    ) -> Result<u64, StoreError> {
        self.with_write(|conn| {
            let target = match message_id {
                Some(id) => codec::query_opt(
                    conn,
                    "SELECT created_at, id FROM bot_messages
                     WHERE id = ?1 AND bot_id = ?2",
                    params![id.as_str(), bot_id.as_str()],
                    |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
                )?,
                None => codec::query_opt(
                    conn,
                    "SELECT created_at, id FROM bot_messages
                     WHERE bot_id = ?1
                     ORDER BY created_at DESC, id DESC
                     LIMIT 1",
                    params![bot_id.as_str()],
                    |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
                )?,
            };
            if let Some((read_at, read_id)) = target {
                conn.execute(
                    "INSERT INTO bot_reads (bot_id, last_read_at, last_read_id, updated_at)
                     VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT (bot_id) DO UPDATE SET
                         last_read_at = excluded.last_read_at,
                         last_read_id = excluded.last_read_id,
                         updated_at = excluded.updated_at
                     WHERE excluded.last_read_at > bot_reads.last_read_at
                        OR (
                            excluded.last_read_at = bot_reads.last_read_at
                            AND excluded.last_read_id > bot_reads.last_read_id
                        )",
                    params![
                        bot_id.as_str(),
                        read_at,
                        read_id,
                        codec::millis(codec::truncate(now())),
                    ],
                )?;
            }
            bot_unread_count(conn, bot_id)
        })
        .await
    }

    /// Incoming messages after the read watermark for one bot.
    pub async fn bot_unread_count(&self, bot_id: BotId) -> Result<u64, StoreError> {
        self.with_read(|conn| bot_unread_count(conn, bot_id)).await
    }

    /// Conversation-list rows for one workspace, newest activity first.
    ///
    /// The preview and unread count come from indexed scalar subqueries; no
    /// transcript body is loaded and the result is bounded by the bot count.
    pub async fn list_bot_conversations(
        &self,
        workspace_id: WorkspaceId,
    ) -> Result<Vec<BotConversationSummary>, StoreError> {
        self.with_read(|conn| {
            let mut statement = conn.prepare(
                "SELECT b.id, m.created_at, m.role, m.content,
                        (SELECT COUNT(*) FROM bot_messages u
                         WHERE u.bot_id = b.id AND u.role <> 'user'
                           AND (
                               u.created_at > COALESCE(r.last_read_at, 0)
                               OR (
                                   u.created_at = COALESCE(r.last_read_at, 0)
                                   AND u.id > COALESCE(r.last_read_id, '')
                               )
                           )) AS unread
                 FROM bots b
                 LEFT JOIN bot_reads r ON r.bot_id = b.id
                 LEFT JOIN bot_messages m ON m.id = (
                     SELECT x.id FROM bot_messages x
                     WHERE x.bot_id = b.id
                     ORDER BY x.created_at DESC, x.id DESC
                     LIMIT 1
                 )
                 WHERE b.workspace_id = ?1 AND b.kind = ?2
                 ORDER BY m.created_at DESC, b.created_at ASC",
            )?;
            let rows = statement.query_map(
                params![workspace_id.as_str(), codec::wire(&BotKind::User)?],
                |row| {
                    let bot_id: String = row.get(0)?;
                    let last_at: Option<i64> = row.get(1)?;
                    let role: Option<String> = row.get(2)?;
                    let content: Option<String> = row.get(3)?;
                    let unread: i64 = row.get(4)?;
                    Ok((bot_id, last_at, role, content, unread.max(0) as u64))
                },
            )?;
            let mut summaries = Vec::new();
            for row in rows {
                let (bot_id, last_at, role, content, unread) = row?;
                summaries.push(BotConversationSummary {
                    bot_id: codec::parse_id(&bot_id, "bot")?,
                    last_message_at: last_at.map(codec::time),
                    last_role: role
                        .as_deref()
                        .map(|value| codec::decode_wire(value, "bot_message.role"))
                        .transpose()?,
                    preview: content
                        .map(|text| text.replace(['\n', '\r'], " ").trim().to_owned())
                        .unwrap_or_default(),
                    unread,
                });
            }
            Ok(summaries)
        })
        .await
    }

    /// One row per thread in a bot transcript, newest activity first.
    ///
    /// Window functions keep this a single indexed scan of
    /// `(bot_id, thread_id, created_at)` instead of loading every message.
    pub async fn list_bot_threads(
        &self,
        bot_id: BotId,
        limit: usize,
    ) -> Result<Vec<BotThreadSummary>, StoreError> {
        let limit = codec::sql_limit(limit.min(BOT_THREAD_LIMIT_MAX));
        self.with_read(|conn| {
            codec::query_vec(
                conn,
                "WITH ranked AS (
                     SELECT thread_id, channel_id, role, content, created_at,
                            COUNT(*) OVER (PARTITION BY thread_id) AS message_count,
                            ROW_NUMBER() OVER (
                                PARTITION BY thread_id ORDER BY created_at DESC, id DESC
                            ) AS rank
                     FROM bot_messages
                     WHERE bot_id = ?1 AND thread_id IS NOT NULL
                 )
                 SELECT thread_id, channel_id, role, content, created_at, message_count
                 FROM ranked
                 WHERE rank = 1
                 ORDER BY created_at DESC
                 LIMIT ?2",
                params![bot_id.as_str(), limit],
                |row| {
                    let thread_id: String = row.get(0)?;
                    let channel_id: Option<String> = row.get(1)?;
                    let role: String = row.get(2)?;
                    let preview: String = row.get(3)?;
                    let message_count: i64 = row.get(5)?;
                    Ok(BotThreadSummary {
                        thread_id: codec::parse_id(&thread_id, "thread")?,
                        channel_id: codec::parse_opt_id(channel_id, "channel")?,
                        message_count: message_count.max(0) as u64,
                        last_role: codec::decode_wire(&role, "bot_message.role")?,
                        preview,
                        last_at: codec::time(row.get(4)?),
                    })
                },
            )
        })
        .await
    }

    /// Whether a bot still owns a task that has not reached a terminal state.
    ///
    /// Deleting the bot would detach those tasks (`tasks.bot_id` is
    /// `ON DELETE SET NULL`), so callers reject the delete instead.
    pub async fn has_active_bot_tasks(&self, bot_id: BotId) -> Result<bool, StoreError> {
        self.with_read(|conn| {
            let count: i64 = conn.query_row(
                "SELECT COUNT(*) FROM tasks
                 WHERE bot_id = ?1
                   AND state NOT IN ('done', 'failed', 'cancelled', 'rejected', 'discarded')",
                params![bot_id.as_str()],
                |row| row.get(0),
            )?;
            Ok(count > 0)
        })
        .await
    }

    /// Delete one bot and its owned bindings, transcript and inbound jobs.
    ///
    /// Worker tasks keep their history and become unattached (`bot_id` null).
    /// When the removed bot was the workspace default, the oldest remaining
    /// user bot takes over so unbound inbound events still resolve.
    pub async fn delete_bot(&self, bot_id: BotId) -> Result<Option<DeletedBot>, StoreError> {
        self.with_write(|conn| {
            let Some(bot) = codec::query_opt(
                conn,
                &format!("SELECT {BOT_COLUMNS} FROM bots WHERE id = ?1"),
                params![bot_id.as_str()],
                rows::bot,
            )?
            else {
                return Ok(None);
            };
            let mut promoted_default = None;
            if bot.is_default {
                // The partial unique index allows only one default per
                // workspace, so clear the old flag before promoting.
                conn.execute(
                    "UPDATE bots SET is_default = 0 WHERE id = ?1",
                    params![bot.id.as_str()],
                )?;
                let next = codec::query_opt(
                    conn,
                    "SELECT id FROM bots
                     WHERE workspace_id = ?1 AND kind = ?2 AND id <> ?3
                     ORDER BY created_at ASC, id ASC
                     LIMIT 1",
                    params![
                        bot.workspace_id.as_str(),
                        codec::wire(&BotKind::User)?,
                        bot.id.as_str()
                    ],
                    |row| Ok(row.get::<_, String>(0)?),
                )?;
                if let Some(next_id) = next {
                    let next_id: BotId = codec::parse_id(&next_id, "bot")?;
                    conn.execute(
                        "UPDATE bots SET is_default = 1, updated_at = ?1 WHERE id = ?2",
                        params![codec::millis(codec::truncate(now())), next_id.as_str()],
                    )?;
                    promoted_default = Some(next_id);
                }
            }
            conn.execute("DELETE FROM bots WHERE id = ?1", params![bot.id.as_str()])?;
            append_event_tx(
                conn,
                bot.workspace_id,
                EventKind::BotDeleted,
                bot.id.as_str(),
                codec::to_value(&bot, "bot")?,
            )?;
            Ok(Some(DeletedBot {
                bot,
                promoted_default,
            }))
        })
        .await
    }

    /// Worker tasks dispatched by a bot, newest first.
    pub async fn list_bot_tasks(
        &self,
        bot_id: BotId,
        limit: usize,
    ) -> Result<Vec<Task>, StoreError> {
        let limit = codec::sql_limit(limit);
        self.with_read(|conn| {
            codec::query_vec(
                conn,
                &format!(
                    "SELECT {TASK_COLUMNS} FROM tasks
                     WHERE bot_id = ?1
                     ORDER BY created_at DESC, id DESC
                     LIMIT ?2"
                ),
                params![bot_id.as_str(), limit],
                rows::task,
            )
        })
        .await
    }

    /// Whether a worker report for this task/state is already in the transcript.
    ///
    /// The event listener uses this to stay idempotent when the daemon replays
    /// the durable event log after a restart.
    pub async fn has_bot_worker_report(
        &self,
        bot_id: BotId,
        task_id: TaskId,
        state: TaskState,
    ) -> Result<bool, StoreError> {
        self.with_read(|conn| {
            let count: i64 = conn.query_row(
                "SELECT COUNT(*) FROM bot_messages
                 WHERE bot_id = ?1 AND task_id = ?2 AND task_state = ?3 AND role = 'report'",
                params![bot_id.as_str(), task_id.as_str(), codec::wire(&state)?,],
                |row| row.get(0),
            )?;
            Ok(count > 0)
        })
        .await
    }
}

/// Count incoming messages newer than the bot's durable read watermark.
///
/// The caller's own user messages never count as unread, mirroring an IM
/// conversation: only messages the agent or a worker produced need attention.
fn bot_unread_count(conn: &rusqlite::Connection, bot_id: BotId) -> Result<u64, StoreError> {
    let mark = codec::query_opt(
        conn,
        "SELECT last_read_at, last_read_id FROM bot_reads WHERE bot_id = ?1",
        params![bot_id.as_str()],
        |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
    )?
    .unwrap_or((0, String::new()));
    let count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM bot_messages
         WHERE bot_id = ?1 AND role <> 'user'
           AND (created_at > ?2 OR (created_at = ?2 AND id > ?3))",
        params![bot_id.as_str(), mark.0, mark.1],
        |row| row.get(0),
    )?;
    Ok(count.max(0) as u64)
}
