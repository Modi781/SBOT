//! Durable SQLite event store for SBOT.
//!
//! `Store` owns a single write connection behind an async mutex. Every mutating
//! method runs in one transaction and appends an [`EventEnvelope`] with a
//! workspace-monotonic `seq` in that same transaction. Projection tables and
//! the append-only event log therefore cannot drift apart.
//!
//! The schema lives at `migrations/sqlite/0001_init.sql` in the repository root
//! and is embedded into the binary. SQLite runs in WAL mode with foreign keys
//! enabled and a busy timeout for multi-process readers.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use sbot_domain::{DomainError, EventEnvelope, EventKind, WorkspaceId, epoch_millis, now};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;
use tokio::sync::Mutex;

mod bot_router;
mod bots;
mod codec;
mod conflicts;
mod context_packs;
mod costs;
mod email_drafts;
mod feedback;
mod maintenance;
mod members;
mod memories;
mod memory_events;
mod ops;
mod projects;
mod purge;
mod rows;
mod skills;
mod speculative;
mod subscriptions;
mod tasks;
mod triggers;
mod vectors;
mod watches;
mod workspaces;

#[cfg(test)]
mod tests;

pub use bot_router::{INBOUND_BATCH_MAX, INBOUND_JOB_MAX_ATTEMPTS, InboundJob, InboundJobState};
pub use bots::{BOT_MESSAGE_LIMIT_MAX, DeletedBot};
pub use maintenance::{IntegrityReport, ProjectionRebuildReport};
pub use speculative::SpeculativeTask;
pub use tasks::{SubscribedTask, ThreadTaskSubscription};

const MIGRATION_0001: &str = include_str!("../../../migrations/sqlite/0001_init.sql");
const MIGRATION_0002: &str = include_str!("../../../migrations/sqlite/0002_memory_vectors.sql");
const MIGRATION_0003: &str = include_str!("../../../migrations/sqlite/0003_context_packs.sql");
const MIGRATION_0004: &str = include_str!("../../../migrations/sqlite/0004_memory_versions.sql");
const MIGRATION_0005: &str = include_str!("../../../migrations/sqlite/0005_audit_anchors.sql");
const MIGRATION_0006: &str = include_str!("../../../migrations/sqlite/0006_memory_supersede.sql");
const MIGRATION_0007: &str = include_str!("../../../migrations/sqlite/0007_device_tasks.sql");
const MIGRATION_0008: &str = include_str!("../../../migrations/sqlite/0008_email_drafts.sql");
const MIGRATION_0009: &str = include_str!("../../../migrations/sqlite/0009_memory_mode.sql");
const MIGRATION_0010: &str = include_str!("../../../migrations/sqlite/0010_feedback.sql");
const MIGRATION_0011: &str = include_str!("../../../migrations/sqlite/0011_subscriptions.sql");
const MIGRATION_0012: &str = include_str!("../../../migrations/sqlite/0012_watches.sql");
const MIGRATION_0013: &str = include_str!("../../../migrations/sqlite/0013_projects.sql");
const MIGRATION_0014: &str = include_str!("../../../migrations/sqlite/0014_skills.sql");
const MIGRATION_0015: &str = include_str!("../../../migrations/sqlite/0015_skill_tasks.sql");
const MIGRATION_0016: &str = include_str!("../../../migrations/sqlite/0016_device_quotas.sql");
const MIGRATION_0017: &str = include_str!("../../../migrations/sqlite/0017_watch_suppression.sql");
const MIGRATION_0018: &str = include_str!("../../../migrations/sqlite/0018_bots.sql");
const MIGRATION_0019: &str = include_str!("../../../migrations/sqlite/0019_bot_router.sql");
const MIGRATION_0020: &str = include_str!("../../../migrations/sqlite/0020_speculative.sql");
const MIGRATION_0021: &str = include_str!("../../../migrations/sqlite/0021_app_settings.sql");
const MIGRATION_0022: &str =
    include_str!("../../../migrations/sqlite/0022_device_certificates.sql");
const MIGRATION_0023: &str = include_str!("../../../migrations/sqlite/0023_bot_cockpit.sql");
const MIGRATION_0024: &str = include_str!("../../../migrations/sqlite/0024_bot_worker_model.sql");
const MIGRATION_0025: &str = include_str!("../../../migrations/sqlite/0025_memory_events.sql");

/// Highest SQLite migration version embedded in this build.
///
/// Bump this whenever a new `migrations/sqlite/NNNN_*.sql` file is added. The
/// migration table below uses it as its array length, so adding an entry
/// without updating this constant is a compile error.
pub const LATEST_SCHEMA_VERSION: i64 = 25;

const MIGRATIONS: [(i64, &str); LATEST_SCHEMA_VERSION as usize] = [
    (1, MIGRATION_0001),
    (2, MIGRATION_0002),
    (3, MIGRATION_0003),
    (4, MIGRATION_0004),
    (5, MIGRATION_0005),
    (6, MIGRATION_0006),
    (7, MIGRATION_0007),
    (8, MIGRATION_0008),
    (9, MIGRATION_0009),
    (10, MIGRATION_0010),
    (11, MIGRATION_0011),
    (12, MIGRATION_0012),
    (13, MIGRATION_0013),
    (14, MIGRATION_0014),
    (15, MIGRATION_0015),
    (16, MIGRATION_0016),
    (17, MIGRATION_0017),
    (18, MIGRATION_0018),
    (19, MIGRATION_0019),
    (20, MIGRATION_0020),
    (21, MIGRATION_0021),
    (22, MIGRATION_0022),
    (23, MIGRATION_0023),
    (24, MIGRATION_0024),
    (25, MIGRATION_0025),
];

/// Upper bound for embedding dimensions accepted by the store.
///
/// The limit is deliberately conservative: it catches corrupt BLOBs and
/// runaway allocations while leaving room for current and near-future local
/// embedding models (384/512/1024 dimensions).
pub const MAX_VECTOR_DIM: usize = 8_192;

pub use conflicts::{CONFLICT_THRESHOLD, conflict_score};
pub use costs::{CostDayTotal, CostTaskBucket, CostTotals};
pub use memories::MemoryVersion;
pub use memory_events::MemoryBackfillReport;
pub use ops::{
    AUDIT_QUERY_LIMIT_MAX, OutboxCancelOutcome, RevokedCertificate, redact_audit_detail,
};
pub use purge::{TaskPurgeReport, WorkspacePurgeReport};
pub use sbot_domain::MemoryConflict;
pub use vectors::{VectorRecord, decode_embedding, encode_embedding};

/// Errors surfaced by the store.
#[derive(Debug, Error)]
pub enum StoreError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("domain error: {0}")]
    Domain(#[from] DomainError),
    #[error("{kind} not found: {id}")]
    NotFound { kind: &'static str, id: String },
    #[error("invalid state transition: {from} -> {to}")]
    InvalidTransition { from: String, to: String },
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("validation failed: {0}")]
    Validation(String),
    #[error("stored data is corrupt: {0}")]
    Corrupt(String),
}

/// Aggregate counters used by dashboards and health checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreStats {
    pub tasks: u64,
    pub events: u64,
    pub approvals: u64,
    pub pending_notifications: u64,
}

/// One entry of the tamper-evident workspace audit chain.
///
/// `hash` is SHA-256 over canonical serialized fields plus `prev_hash`, which
/// chains each entry to its predecessor in the same workspace.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuditEntry {
    pub id: String,
    pub workspace_id: WorkspaceId,
    pub ts: DateTime<Utc>,
    pub actor: String,
    pub action: String,
    pub target: String,
    pub detail: Value,
    pub prev_hash: String,
    pub hash: String,
}

/// Retention anchor for a pruned audit chain.
///
/// `head_hash` is the hash of the last pruned entry. The oldest retained entry
/// must chain to it, so pruning a prefix does not reset the tamper-evident
/// chain. `entries_pruned` is cumulative across prune operations.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuditAnchor {
    pub workspace_id: WorkspaceId,
    pub pruned_through_ts: Option<DateTime<Utc>>,
    pub head_hash: String,
    pub entries_pruned: u64,
    pub created_at: DateTime<Utc>,
}

/// Outcome of one audit retention prune.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PruneReport {
    /// Entries deleted by this operation (0 when nothing was eligible).
    pub entries_pruned: u64,
    /// Anchor head after the operation, or the current anchor head when
    /// nothing was pruned. Empty when no anchor exists.
    pub head_hash: String,
}

/// SQLite-backed event store. Cloning shares the same connection.
#[derive(Clone)]
pub struct Store {
    conn: Arc<Mutex<Connection>>,
}

impl std::fmt::Debug for Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Store").finish_non_exhaustive()
    }
}

impl Store {
    /// Open (or create) a store at `path`, creating parent directories.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        let path = path.as_ref();
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            std::fs::create_dir_all(parent)?;
        }
        Self::from_connection(Connection::open(path)?)
    }

    /// Open an ephemeral in-memory store. Useful for tests and dry runs.
    pub fn open_in_memory() -> Result<Self, StoreError> {
        Self::from_connection(Connection::open_in_memory()?)
    }

    /// Open a file-backed store with a caller-supplied busy timeout.
    ///
    /// Production code always uses the 5s timeout in [`Store::open`]; this
    /// constructor lets fault-injection tests hold a real SQLite write lock
    /// without waiting five seconds for the busy error.
    #[cfg(test)]
    pub(crate) fn open_with_busy_timeout(
        path: impl AsRef<Path>,
        busy_timeout: Duration,
    ) -> Result<Self, StoreError> {
        let path = path.as_ref();
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            std::fs::create_dir_all(parent)?;
        }
        Self::from_connection_with_timeout(Connection::open(path)?, busy_timeout)
    }

    fn from_connection(conn: Connection) -> Result<Self, StoreError> {
        Self::from_connection_with_timeout(conn, Duration::from_secs(5))
    }

    fn from_connection_with_timeout(
        conn: Connection,
        busy_timeout: Duration,
    ) -> Result<Self, StoreError> {
        conn.busy_timeout(busy_timeout)?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;
             PRAGMA temp_store = MEMORY;",
        )?;
        migrate(&conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    /// Run `f` inside a single write transaction. The transaction commits only
    /// when `f` succeeds; errors roll back automatically on drop.
    pub(crate) async fn with_write<T, F>(&self, f: F) -> Result<T, StoreError>
    where
        F: FnOnce(&Connection) -> Result<T, StoreError>,
    {
        let mut guard = self.conn.lock().await;
        let tx = guard.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let value = f(&tx)?;
        tx.commit()?;
        Ok(value)
    }

    /// Run `f` against the connection while holding the read/write lock.
    pub(crate) async fn with_read<T, F>(&self, f: F) -> Result<T, StoreError>
    where
        F: FnOnce(&Connection) -> Result<T, StoreError>,
    {
        let guard = self.conn.lock().await;
        f(&guard)
    }

    /// Append an event supplied by a caller (engine, watchdog, migrations).
    ///
    /// The store allocates the workspace `seq`; callers never supply it.
    pub async fn append_event(
        &self,
        workspace_id: WorkspaceId,
        kind: EventKind,
        aggregate_id: impl Into<String>,
        payload: Value,
    ) -> Result<EventEnvelope, StoreError> {
        let aggregate_id = aggregate_id.into();
        self.with_write(|conn| append_event_tx(conn, workspace_id, kind, aggregate_id, payload))
            .await
    }

    /// Read events with `seq > after_seq`, ordered by ascending `seq`.
    pub async fn events_since(
        &self,
        workspace_id: WorkspaceId,
        after_seq: u64,
        limit: usize,
    ) -> Result<Vec<EventEnvelope>, StoreError> {
        let after = codec::to_i64(after_seq, "after_seq")?;
        let limit = codec::sql_limit(limit);
        self.with_read(|conn| {
            codec::query_vec(
                conn,
                "SELECT id, v, workspace_id, seq, kind, aggregate_id, causation_id,
                        correlation_id, payload_json, created_at
                 FROM events
                 WHERE workspace_id = ?1 AND seq > ?2
                 ORDER BY seq ASC
                 LIMIT ?3",
                params![workspace_id.as_str(), after, limit],
                rows::event,
            )
        })
        .await
    }

    /// Read events related to any of `aggregate_ids`, ordered by ascending
    /// `seq` and bounded by `limit`.
    ///
    /// An event belongs to an aggregate when its `aggregate_id` is one of the
    /// ids, or when its payload references one of them through `task_id` or
    /// `run_id`. The payload join is required because tool-call events are
    /// aggregated by `call_id` while still naming the owning task and run.
    /// Duplicate ids are ignored and an empty id list returns no events.
    pub async fn list_aggregate_events(
        &self,
        workspace_id: WorkspaceId,
        aggregate_ids: &[String],
        limit: usize,
    ) -> Result<Vec<EventEnvelope>, StoreError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let mut seen = std::collections::HashSet::new();
        let ids: Vec<&str> = aggregate_ids
            .iter()
            .map(String::as_str)
            .filter(|id| !id.is_empty())
            .filter(|id| seen.insert(*id))
            .collect();
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let ids_json = serde_json::to_string(&ids)?;
        let limit = codec::sql_limit(limit);
        self.with_read(|conn| {
            codec::query_vec(
                conn,
                "SELECT id, v, workspace_id, seq, kind, aggregate_id, causation_id,
                        correlation_id, payload_json, created_at
                 FROM events
                 WHERE workspace_id = ?1
                   AND (
                       aggregate_id IN (SELECT value FROM json_each(?2))
                       OR json_extract(payload_json, '$.task_id')
                          IN (SELECT value FROM json_each(?2))
                       OR json_extract(payload_json, '$.run_id')
                          IN (SELECT value FROM json_each(?2))
                   )
                 ORDER BY seq ASC
                 LIMIT ?3",
                params![workspace_id.as_str(), ids_json, limit],
                rows::event,
            )
        })
        .await
    }

    /// Highest event sequence for a workspace, or 0 when no events exist.
    pub async fn latest_seq(&self, workspace_id: WorkspaceId) -> Result<u64, StoreError> {
        self.with_read(|conn| {
            let seq: i64 = conn.query_row(
                "SELECT COALESCE(MAX(seq), 0) FROM events WHERE workspace_id = ?1",
                params![workspace_id.as_str()],
                |row| row.get(0),
            )?;
            codec::to_u64(seq, "event seq")
        })
        .await
    }

    /// Execute a PRAGMA or other schema-level statement on the store
    /// connection. Test-only: production SQL stays inside the store methods.
    #[cfg(test)]
    pub(crate) async fn execute_pragma(&self, sql: &str) -> Result<(), StoreError> {
        self.with_read(|conn| {
            conn.execute_batch(sql)?;
            Ok(())
        })
        .await
    }

    /// Read a single-integer PRAGMA on the store connection. Test-only.
    #[cfg(test)]
    pub(crate) async fn query_pragma_i64(&self, sql: &str) -> Result<i64, StoreError> {
        self.with_read(|conn| Ok(conn.query_row(sql, [], |row| row.get(0))?))
            .await
    }
}

fn migrate(conn: &Connection) -> Result<(), StoreError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
             version    INTEGER PRIMARY KEY,
             applied_at INTEGER NOT NULL
         );",
    )?;
    for (version, sql) in MIGRATIONS {
        let applied = conn
            .query_row(
                "SELECT version FROM schema_migrations WHERE version = ?1",
                params![version],
                |_| Ok(()),
            )
            .optional()?;
        if applied.is_some() {
            continue;
        }

        let tx = conn.unchecked_transaction()?;
        tx.execute_batch(sql)?;
        tx.execute(
            "INSERT OR IGNORE INTO schema_migrations (version, applied_at) VALUES (?1, ?2)",
            params![version, epoch_millis(now())],
        )?;
        tx.commit()?;
    }
    Ok(())
}

pub(crate) fn append_event_tx(
    conn: &Connection,
    workspace_id: WorkspaceId,
    kind: EventKind,
    aggregate_id: String,
    payload: Value,
) -> Result<EventEnvelope, StoreError> {
    let seq = next_seq(conn, workspace_id)?;
    let mut event = EventEnvelope::new(workspace_id, seq, kind, aggregate_id, payload);
    event.ts = codec::truncate(event.ts);
    insert_event(conn, &event)?;
    Ok(event)
}

pub(crate) fn next_seq(conn: &Connection, workspace_id: WorkspaceId) -> Result<u64, StoreError> {
    let seq: i64 = conn.query_row(
        "SELECT COALESCE(MAX(seq), 0) + 1 FROM events WHERE workspace_id = ?1",
        params![workspace_id.as_str()],
        |row| row.get(0),
    )?;
    codec::to_u64(seq, "event seq")
}

fn insert_event(conn: &Connection, event: &EventEnvelope) -> Result<(), StoreError> {
    let id = event.id.as_str();
    let workspace_id = event.workspace_id.as_str();
    let causation_id = event.causation_id.as_ref().map(|id| id.as_str());
    let payload_json = codec::to_json(&event.payload, "event.payload")?;
    let seq = codec::to_i64(event.seq, "event seq")?;
    conn.execute(
        "INSERT INTO events (id, v, workspace_id, seq, kind, aggregate_id, causation_id,
                             correlation_id, payload_json, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            id,
            event.v,
            workspace_id,
            seq,
            event.kind.as_str(),
            &event.aggregate_id,
            causation_id,
            event.correlation_id.as_deref(),
            payload_json,
            codec::millis(event.ts),
        ],
    )?;
    Ok(())
}
