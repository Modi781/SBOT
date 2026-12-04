//! Main-agent (bot) and conversation persistence.
//!
//! A bot owns a durable chat transcript. Worker lifecycle reports are appended
//! to the same transcript with their task id and triggering state, which makes
//! replaying the event log idempotent. Bot mutations append their own events so
//! connected clients reload on the normal sync path.

use rusqlite::params;
use sbot_domain::{Bot, BotId, BotMessage, EventKind, Task, TaskId, TaskState, WorkspaceId};

use crate::codec;
use crate::rows;
use crate::{Store, StoreError, append_event_tx};

const BOT_COLUMNS: &str = "id, workspace_id, name, instructions, model, created_at, updated_at";
const BOT_MESSAGE_COLUMNS: &str = "id, bot_id, workspace_id, role, content, task_id, task_state, \
                                  metadata_json, created_at";
const TASK_COLUMNS: &str = "id, workspace_id, thread_id, title, state, mandate_json, \
                            policy_version, device_id, project_id, skill_id, bot_id, \
                            memory_mode, created_at, ended_at";

/// Upper bound for one bot transcript read.
pub const BOT_MESSAGE_LIMIT_MAX: usize = 500;

impl Store {
    /// Insert a bot and emit `bot_created`.
    pub async fn create_bot(&self, bot: Bot) -> Result<Bot, StoreError> {
        let bot = Bot {
            created_at: codec::truncate(bot.created_at),
            updated_at: codec::truncate(bot.updated_at),
            ..bot
        };
        self.with_write(|conn| {
            conn.execute(
                "INSERT INTO bots
                     (id, workspace_id, name, instructions, model, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    bot.id.as_str(),
                    bot.workspace_id.as_str(),
                    &bot.name,
                    &bot.instructions,
                    &bot.model,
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
    pub async fn insert_bot_message(&self, message: BotMessage) -> Result<BotMessage, StoreError> {
        let message = BotMessage {
            created_at: codec::truncate(message.created_at),
            ..message
        };
        self.with_write(|conn| {
            let metadata_json = codec::to_json(&message.metadata, "bot_message.metadata")?;
            conn.execute(
                "INSERT INTO bot_messages
                     (id, bot_id, workspace_id, role, content, task_id, task_state,
                      metadata_json, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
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
                    metadata_json,
                    codec::millis(message.created_at),
                ],
            )
            .map_err(|err| codec::conflict(err, format!("bot message exists: {}", message.id)))?;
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
