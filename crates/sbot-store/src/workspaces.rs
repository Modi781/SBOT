//! Workspace, channel and thread persistence.

use rusqlite::params;
use sbot_domain::{
    Channel, ChannelId, EventKind, Thread, ThreadId, ThreadState, Workspace, WorkspaceId,
};

use crate::codec;
use crate::rows;
use crate::{Store, StoreError, append_event_tx};

const WORKSPACE_COLUMNS: &str = "id, name, settings_json, created_at";
const CHANNEL_COLUMNS: &str =
    "id, workspace_id, kind, config_json, enabled, read_position, created_at";
const THREAD_COLUMNS: &str = "id, workspace_id, channel_id, external_id, title, state, created_at";

impl Store {
    /// Insert a workspace and emit `workspace_created`.
    pub async fn create_workspace(&self, workspace: Workspace) -> Result<Workspace, StoreError> {
        let workspace = Workspace {
            created_at: codec::truncate(workspace.created_at),
            ..workspace
        };
        self.with_write(|conn| {
            let settings_json = codec::to_json(&workspace.settings, "workspace.settings")?;
            conn.execute(
                "INSERT INTO workspaces (id, name, settings_json, created_at)
                 VALUES (?1, ?2, ?3, ?4)",
                params![
                    workspace.id.as_str(),
                    &workspace.name,
                    settings_json,
                    codec::millis(workspace.created_at),
                ],
            )
            .map_err(|err| {
                codec::conflict(err, format!("workspace already exists: {}", workspace.id))
            })?;
            append_event_tx(
                conn,
                workspace.id,
                EventKind::WorkspaceCreated,
                workspace.id.as_str(),
                codec::to_value(&workspace, "workspace")?,
            )?;
            Ok(workspace)
        })
        .await
    }

    /// Return the oldest workspace, creating a default one when none exist.
    pub async fn get_or_create_default_workspace(&self) -> Result<Workspace, StoreError> {
        self.with_write(|conn| {
            let existing = codec::query_opt(
                conn,
                &format!(
                    "SELECT {WORKSPACE_COLUMNS} FROM workspaces
                     ORDER BY created_at ASC, id ASC LIMIT 1"
                ),
                [],
                rows::workspace,
            )?;
            if let Some(workspace) = existing {
                return Ok(workspace);
            }

            let workspace = Workspace {
                id: WorkspaceId::new(),
                name: "Default".to_owned(),
                settings: serde_json::json!({}),
                created_at: codec::now_millis(),
            };
            let settings_json = codec::to_json(&workspace.settings, "workspace.settings")?;
            conn.execute(
                "INSERT INTO workspaces (id, name, settings_json, created_at)
                 VALUES (?1, ?2, ?3, ?4)",
                params![
                    workspace.id.as_str(),
                    &workspace.name,
                    settings_json,
                    codec::millis(workspace.created_at),
                ],
            )?;
            append_event_tx(
                conn,
                workspace.id,
                EventKind::WorkspaceCreated,
                workspace.id.as_str(),
                codec::to_value(&workspace, "workspace")?,
            )?;
            Ok(workspace)
        })
        .await
    }

    /// List workspaces in creation order.
    pub async fn list_workspaces(&self) -> Result<Vec<Workspace>, StoreError> {
        self.with_read(|conn| {
            codec::query_vec(
                conn,
                &format!(
                    "SELECT {WORKSPACE_COLUMNS} FROM workspaces ORDER BY created_at ASC, id ASC"
                ),
                [],
                rows::workspace,
            )
        })
        .await
    }

    /// Fetch one workspace.
    pub async fn get_workspace(&self, id: WorkspaceId) -> Result<Option<Workspace>, StoreError> {
        self.with_read(|conn| {
            codec::query_opt(
                conn,
                &format!("SELECT {WORKSPACE_COLUMNS} FROM workspaces WHERE id = ?1"),
                params![id.as_str()],
                rows::workspace,
            )
        })
        .await
    }

    /// Ensure a channel of the given kind exists in the workspace. When a
    /// channel of that kind already exists it is returned unchanged.
    pub async fn ensure_channel(&self, channel: Channel) -> Result<Channel, StoreError> {
        let channel = Channel {
            created_at: codec::truncate(channel.created_at),
            ..channel
        };
        let kind = codec::wire(&channel.kind)?;
        self.with_write(|conn| {
            let existing = codec::query_opt(
                conn,
                &format!(
                    "SELECT {CHANNEL_COLUMNS} FROM channels
                     WHERE workspace_id = ?1 AND kind = ?2 LIMIT 1"
                ),
                params![channel.workspace_id.as_str(), &kind],
                rows::channel,
            )?;
            if let Some(existing) = existing {
                return Ok(existing);
            }

            let config_json = codec::to_json(&channel.config, "channel.config")?;
            conn.execute(
                "INSERT INTO channels
                     (id, workspace_id, kind, config_json, enabled, read_position, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    channel.id.as_str(),
                    channel.workspace_id.as_str(),
                    &kind,
                    config_json,
                    i64::from(channel.enabled),
                    &channel.read_position,
                    codec::millis(channel.created_at),
                ],
            )
            .map_err(|err| {
                codec::conflict(err, format!("channel already exists: {}", channel.id))
            })?;
            append_event_tx(
                conn,
                channel.workspace_id,
                EventKind::ChannelCreated,
                channel.id.as_str(),
                codec::to_value(&channel, "channel")?,
            )?;
            Ok(channel)
        })
        .await
    }

    /// List channels in a workspace.
    pub async fn list_channels(
        &self,
        workspace_id: WorkspaceId,
    ) -> Result<Vec<Channel>, StoreError> {
        self.with_read(|conn| {
            codec::query_vec(
                conn,
                &format!(
                    "SELECT {CHANNEL_COLUMNS} FROM channels
                     WHERE workspace_id = ?1 ORDER BY created_at ASC, id ASC"
                ),
                params![workspace_id.as_str()],
                rows::channel,
            )
        })
        .await
    }

    /// Fetch one channel by id.
    pub async fn get_channel(&self, id: ChannelId) -> Result<Option<Channel>, StoreError> {
        self.with_read(|conn| {
            codec::query_opt(
                conn,
                &format!("SELECT {CHANNEL_COLUMNS} FROM channels WHERE id = ?1"),
                params![id.as_str()],
                rows::channel,
            )
        })
        .await
    }

    /// Fetch one thread by id.
    pub async fn get_thread(&self, id: ThreadId) -> Result<Option<Thread>, StoreError> {
        self.with_read(|conn| {
            codec::query_opt(
                conn,
                &format!("SELECT {THREAD_COLUMNS} FROM threads WHERE id = ?1"),
                params![id.as_str()],
                rows::thread,
            )
        })
        .await
    }

    /// Fetch a thread by its channel-native external id, creating it if needed.
    pub async fn get_or_create_thread(
        &self,
        channel_id: ChannelId,
        external_id: &str,
        title: Option<&str>,
    ) -> Result<Thread, StoreError> {
        let external_id = external_id.to_owned();
        let title = title.map(str::to_owned);
        self.with_write(move |conn| {
            let channel = codec::query_opt(
                conn,
                &format!("SELECT {CHANNEL_COLUMNS} FROM channels WHERE id = ?1"),
                params![channel_id.as_str()],
                rows::channel,
            )?
            .ok_or_else(|| StoreError::NotFound {
                kind: "channel",
                id: channel_id.to_string(),
            })?;

            let existing = codec::query_opt(
                conn,
                &format!(
                    "SELECT {THREAD_COLUMNS} FROM threads
                     WHERE channel_id = ?1 AND external_id = ?2"
                ),
                params![channel_id.as_str(), &external_id],
                rows::thread,
            )?;
            if let Some(existing) = existing {
                return Ok(existing);
            }

            let thread = Thread {
                id: ThreadId::new(),
                workspace_id: channel.workspace_id,
                channel_id,
                external_id,
                title,
                state: ThreadState::Active,
                created_at: codec::now_millis(),
            };
            conn.execute(
                "INSERT INTO threads
                     (id, workspace_id, channel_id, external_id, title, state, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    thread.id.as_str(),
                    thread.workspace_id.as_str(),
                    thread.channel_id.as_str(),
                    &thread.external_id,
                    &thread.title,
                    codec::wire(&thread.state)?,
                    codec::millis(thread.created_at),
                ],
            )
            .map_err(|err| {
                codec::conflict(
                    err,
                    format!("thread already exists: {}", thread.external_id),
                )
            })?;
            append_event_tx(
                conn,
                thread.workspace_id,
                EventKind::ThreadCreated,
                thread.id.as_str(),
                codec::to_value(&thread, "thread")?,
            )?;
            Ok(thread)
        })
        .await
    }

    /// List threads in a workspace.
    pub async fn list_threads(&self, workspace_id: WorkspaceId) -> Result<Vec<Thread>, StoreError> {
        self.with_read(|conn| {
            codec::query_vec(
                conn,
                &format!(
                    "SELECT {THREAD_COLUMNS} FROM threads
                     WHERE workspace_id = ?1 ORDER BY created_at ASC, id ASC"
                ),
                params![workspace_id.as_str()],
                rows::thread,
            )
        })
        .await
    }
}
