//! Receipts, notifications, devices, outbox, settings, stats and audit.

use chrono::{DateTime, Duration, NaiveTime, Utc};
use rusqlite::{Connection, Row, params};
use sbot_domain::{
    Device, DeviceCertificate, DeviceId, DeviceStatus, EventKind, Notification, NotificationId,
    NotificationState, OutboxEntry, OutboxId, OutboxState, Receipt, ReceiptAction, Task, TaskId,
    UndoState, WorkspaceId, now, validate_device_quotas,
};
use serde::Serialize;
use serde_json::{Value, json};

use crate::codec;
use crate::rows;
use crate::{AuditEntry, Store, StoreError, StoreStats, append_event_tx};

const RECEIPT_COLUMNS: &str =
    "id, workspace_id, task_id, actions_json, state, undo_expires_at, undone_at, created_at";
const NOTIFICATION_COLUMNS: &str = "id, workspace_id, user_id, category, priority, state, title,
     body, why, payload_json, created_at, read_at, snoozed_until, batch_id";
const DEVICE_COLUMNS: &str = "id, workspace_id, name, platform, public_key, capabilities_json,
     status, last_seen_at, max_concurrent_tasks, max_daily_tasks";
const OUTBOX_COLUMNS: &str = "id, workspace_id, channel_id, idempotency_key, payload_json,
     state, attempts, next_attempt_at, created_at";
const AUDIT_COLUMNS: &str =
    "id, workspace_id, ts, actor, action, target, detail_json, prev_hash, hash";

/// One revoked certificate entry used to build the executor CRL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevokedCertificate {
    pub serial: String,
    pub revoked_at: DateTime<Utc>,
}

fn device_certificate(row: &Row<'_>) -> Result<DeviceCertificate, StoreError> {
    let id: String = row.get(0)?;
    let device_id: String = row.get(1)?;
    let workspace_id: String = row.get(2)?;
    let revoked_at: Option<i64> = row.get(8)?;
    Ok(DeviceCertificate {
        id: codec::parse_id(&id, "device_certificate")?,
        device_id: codec::parse_id(&device_id, "device")?,
        workspace_id: codec::parse_id(&workspace_id, "workspace")?,
        serial: row.get(3)?,
        fingerprint: row.get(4)?,
        certificate_pem: row.get(5)?,
        issued_at: codec::time(row.get(6)?),
        expires_at: codec::time(row.get(7)?),
        revoked_at: revoked_at.map(codec::time),
    })
}

fn receipt_by_task(conn: &Connection, task_id: TaskId) -> Result<Option<Receipt>, StoreError> {
    codec::query_opt(
        conn,
        &format!("SELECT {RECEIPT_COLUMNS} FROM receipts WHERE task_id = ?1"),
        params![task_id.as_str()],
        rows::receipt,
    )
}

fn normalize_action(action: ReceiptAction) -> ReceiptAction {
    ReceiptAction {
        at: codec::truncate(action.at),
        ..action
    }
}

fn fetch_receipt(conn: &Connection, task_id: TaskId) -> Result<Receipt, StoreError> {
    receipt_by_task(conn, task_id)?.ok_or_else(|| StoreError::NotFound {
        kind: "receipt",
        id: task_id.to_string(),
    })
}

fn fetch_notification(conn: &Connection, id: NotificationId) -> Result<Notification, StoreError> {
    codec::query_opt(
        conn,
        &format!("SELECT {NOTIFICATION_COLUMNS} FROM notifications WHERE id = ?1"),
        params![id.as_str()],
        rows::notification,
    )?
    .ok_or_else(|| StoreError::NotFound {
        kind: "notification",
        id: id.to_string(),
    })
}

fn fetch_device(conn: &Connection, id: DeviceId) -> Result<Device, StoreError> {
    codec::query_opt(
        conn,
        &format!("SELECT {DEVICE_COLUMNS} FROM devices WHERE id = ?1"),
        params![id.as_str()],
        rows::device,
    )?
    .ok_or_else(|| StoreError::NotFound {
        kind: "device",
        id: id.to_string(),
    })
}

fn fetch_outbox(conn: &Connection, id: OutboxId) -> Result<OutboxEntry, StoreError> {
    codec::query_opt(
        conn,
        &format!("SELECT {OUTBOX_COLUMNS} FROM outbox WHERE id = ?1"),
        params![id.as_str()],
        rows::outbox_entry,
    )?
    .ok_or_else(|| StoreError::NotFound {
        kind: "outbox",
        id: id.to_string(),
    })
}

fn count(conn: &Connection, sql: &str, params: &[&dyn rusqlite::ToSql]) -> Result<u64, StoreError> {
    let value: i64 = conn.query_row(sql, params, |row| row.get(0))?;
    codec::to_u64(value, "count")
}

fn read_settings(conn: &Connection, workspace_id: WorkspaceId) -> Result<Value, StoreError> {
    let raw: String = conn
        .query_row(
            "SELECT settings_json FROM workspaces WHERE id = ?1",
            params![workspace_id.as_str()],
            |row| row.get(0),
        )
        .map_err(|err| match err {
            rusqlite::Error::QueryReturnedNoRows => StoreError::NotFound {
                kind: "workspace",
                id: workspace_id.to_string(),
            },
            other => StoreError::Sqlite(other),
        })?;
    codec::from_json(&raw, "workspace.settings")
}

/// Result of cancelling an outbox entry by its idempotency key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutboxCancelOutcome {
    /// The entry was moved to the terminal `dead_lettered` state.
    Cancelled(OutboxEntry),
    /// No entry exists for the workspace/idempotency-key pair.
    NotFound,
    /// The entry was already delivered; cancellation is too late.
    AlreadySent,
    /// A delivery worker currently owns the entry; cancellation is unsafe.
    InFlight,
}

#[derive(Serialize)]
struct AuditCanonical<'a> {
    id: &'a str,
    workspace_id: &'a str,
    ts: i64,
    actor: &'a str,
    action: &'a str,
    target: &'a str,
    detail: &'a Value,
    prev_hash: &'a str,
}

fn audit_hash(entry: &AuditEntry) -> Result<String, StoreError> {
    let workspace_id = entry.workspace_id.as_str();
    let canonical = AuditCanonical {
        id: &entry.id,
        workspace_id: &workspace_id,
        ts: codec::millis(entry.ts),
        actor: &entry.actor,
        action: &entry.action,
        target: &entry.target,
        detail: &entry.detail,
        prev_hash: &entry.prev_hash,
    };
    let bytes = serde_json::to_vec(&canonical)
        .map_err(|err| StoreError::Corrupt(format!("failed to encode audit hash input: {err}")))?;
    Ok(codec::sha256_hex(&bytes))
}

/// Key fragments that mark an audit detail field as secret-bearing.
const AUDIT_SECRET_KEY_FRAGMENTS: [&str; 3] = ["token", "secret", "password"];

fn is_secret_key(key: &str) -> bool {
    let normalized = key
        .to_ascii_lowercase()
        .replace(['_', '-'], "")
        .replace(' ', "");
    normalized.contains("apikey")
        || AUDIT_SECRET_KEY_FRAGMENTS
            .iter()
            .any(|fragment| normalized.contains(fragment))
}

/// Recursively replace secret-bearing audit detail values with `[redacted]`.
///
/// Keys are matched case-insensitively after removing `_`, `-` and spaces, so
/// `access_token`, `apiKey`, `api_key` and `client-secret` are all covered.
/// Values are replaced as a whole; arrays are walked element-wise.
pub fn redact_audit_detail(detail: &Value) -> Value {
    fn walk(value: &Value) -> Value {
        match value {
            Value::Object(entries) => Value::Object(
                entries
                    .iter()
                    .map(|(key, value)| {
                        let value = if is_secret_key(key) {
                            Value::String("[redacted]".to_owned())
                        } else {
                            walk(value)
                        };
                        (key.clone(), value)
                    })
                    .collect(),
            ),
            Value::Array(items) => Value::Array(items.iter().map(walk).collect()),
            other => other.clone(),
        }
    }
    walk(detail)
}

fn audit_anchor_tx(
    conn: &Connection,
    workspace_id: WorkspaceId,
) -> Result<Option<crate::AuditAnchor>, StoreError> {
    codec::query_opt(
        conn,
        "SELECT workspace_id, pruned_through_ts, head_hash, entries_pruned, created_at
         FROM audit_anchors WHERE workspace_id = ?1",
        params![workspace_id.as_str()],
        |row| {
            let stored_workspace: String = row.get("workspace_id")?;
            Ok(crate::AuditAnchor {
                workspace_id: codec::parse_id(&stored_workspace, "workspace")?,
                pruned_through_ts: codec::opt_time(row.get("pruned_through_ts")?),
                head_hash: row.get("head_hash")?,
                entries_pruned: codec::to_u64(row.get("entries_pruned")?, "entries_pruned")?,
                created_at: codec::time(row.get("created_at")?),
            })
        },
    )
}

impl Store {
    /// Insert the receipt for a task or replace its mutable fields.
    pub async fn upsert_receipt(&self, receipt: Receipt) -> Result<Receipt, StoreError> {
        let receipt = Receipt {
            created_at: codec::truncate(receipt.created_at),
            undo_expires_at: codec::opt_truncate(receipt.undo_expires_at),
            undone_at: codec::opt_truncate(receipt.undone_at),
            actions: receipt.actions.into_iter().map(normalize_action).collect(),
            ..receipt
        };
        self.with_write(|conn| {
            if let Some(existing) = receipt_by_task(conn, receipt.task_id)? {
                if existing.workspace_id != receipt.workspace_id {
                    return Err(StoreError::Conflict(format!(
                        "receipt for task {} belongs to another workspace",
                        receipt.task_id
                    )));
                }
                let updated = Receipt {
                    actions: receipt.actions,
                    state: receipt.state,
                    undo_expires_at: receipt.undo_expires_at,
                    undone_at: receipt.undone_at,
                    ..existing
                };
                let actions_json = codec::to_json(&updated.actions, "receipt.actions")?;
                conn.execute(
                    "UPDATE receipts
                     SET actions_json = ?2, state = ?3, undo_expires_at = ?4, undone_at = ?5
                     WHERE task_id = ?1",
                    params![
                        updated.task_id.as_str(),
                        actions_json,
                        codec::wire(&updated.state)?,
                        codec::opt_millis(updated.undo_expires_at),
                        codec::opt_millis(updated.undone_at),
                    ],
                )?;
                append_event_tx(
                    conn,
                    updated.workspace_id,
                    EventKind::ReceiptUpdated,
                    updated.id.as_str(),
                    codec::to_value(&updated, "receipt")?,
                )?;
                return Ok(updated);
            }

            let actions_json = codec::to_json(&receipt.actions, "receipt.actions")?;
            conn.execute(
                "INSERT INTO receipts
                     (id, workspace_id, task_id, actions_json, state,
                      undo_expires_at, undone_at, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    receipt.id.as_str(),
                    receipt.workspace_id.as_str(),
                    receipt.task_id.as_str(),
                    actions_json,
                    codec::wire(&receipt.state)?,
                    codec::opt_millis(receipt.undo_expires_at),
                    codec::opt_millis(receipt.undone_at),
                    codec::millis(receipt.created_at),
                ],
            )
            .map_err(|err| {
                codec::conflict(err, format!("receipt already exists: {}", receipt.id))
            })?;
            append_event_tx(
                conn,
                receipt.workspace_id,
                EventKind::ReceiptCreated,
                receipt.id.as_str(),
                codec::to_value(&receipt, "receipt")?,
            )?;
            Ok(receipt)
        })
        .await
    }

    /// Fetch the receipt for a task.
    pub async fn get_receipt(&self, task_id: TaskId) -> Result<Option<Receipt>, StoreError> {
        self.with_read(|conn| receipt_by_task(conn, task_id)).await
    }

    /// Append an executed action to a task's receipt.
    pub async fn add_receipt_action(
        &self,
        task_id: TaskId,
        action: ReceiptAction,
    ) -> Result<Receipt, StoreError> {
        self.with_write(|conn| {
            let mut receipt = fetch_receipt(conn, task_id)?;
            receipt.actions.push(normalize_action(action));
            let actions_json = codec::to_json(&receipt.actions, "receipt.actions")?;
            conn.execute(
                "UPDATE receipts SET actions_json = ?2 WHERE task_id = ?1",
                params![task_id.as_str(), actions_json],
            )?;
            append_event_tx(
                conn,
                receipt.workspace_id,
                EventKind::ReceiptUpdated,
                receipt.id.as_str(),
                codec::to_value(&receipt, "receipt")?,
            )?;
            Ok(receipt)
        })
        .await
    }

    /// Update the undo state of a task's receipt.
    pub async fn set_receipt_undo(
        &self,
        task_id: TaskId,
        state: UndoState,
        undone_at: Option<DateTime<Utc>>,
    ) -> Result<Receipt, StoreError> {
        let undone_at = codec::opt_truncate(undone_at);
        self.with_write(|conn| {
            let receipt = fetch_receipt(conn, task_id)?;
            conn.execute(
                "UPDATE receipts SET state = ?2, undone_at = ?3 WHERE task_id = ?1",
                params![
                    task_id.as_str(),
                    codec::wire(&state)?,
                    codec::opt_millis(undone_at),
                ],
            )?;
            let updated = Receipt {
                state,
                undone_at,
                ..receipt
            };
            append_event_tx(
                conn,
                updated.workspace_id,
                EventKind::ReceiptUpdated,
                updated.id.as_str(),
                codec::to_value(&updated, "receipt")?,
            )?;
            Ok(updated)
        })
        .await
    }

    /// Insert a notification and emit `notification_created`.
    pub async fn create_notification(
        &self,
        notification: Notification,
    ) -> Result<Notification, StoreError> {
        let notification = Notification {
            created_at: codec::truncate(notification.created_at),
            read_at: codec::opt_truncate(notification.read_at),
            snoozed_until: codec::opt_truncate(notification.snoozed_until),
            ..notification
        };
        self.with_write(|conn| {
            let payload_json = codec::to_json(&notification.payload, "notification.payload")?;
            conn.execute(
                "INSERT INTO notifications
                     (id, workspace_id, user_id, category, priority, state, title, body, why,
                      payload_json, created_at, read_at, snoozed_until, batch_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                params![
                    notification.id.as_str(),
                    notification.workspace_id.as_str(),
                    &notification.user_id,
                    codec::wire(&notification.category)?,
                    codec::wire(&notification.priority)?,
                    codec::wire(&notification.state)?,
                    &notification.title,
                    &notification.body,
                    &notification.why,
                    payload_json,
                    codec::millis(notification.created_at),
                    codec::opt_millis(notification.read_at),
                    codec::opt_millis(notification.snoozed_until),
                    &notification.batch_id,
                ],
            )
            .map_err(|err| {
                codec::conflict(
                    err,
                    format!("notification already exists: {}", notification.id),
                )
            })?;
            append_event_tx(
                conn,
                notification.workspace_id,
                EventKind::NotificationCreated,
                notification.id.as_str(),
                codec::to_value(&notification, "notification")?,
            )?;
            Ok(notification)
        })
        .await
    }

    /// List notifications newest first. Dismissed rows are hidden unless asked.
    pub async fn list_notifications(
        &self,
        workspace_id: WorkspaceId,
        include_dismissed: bool,
    ) -> Result<Vec<Notification>, StoreError> {
        self.with_read(|conn| {
            let filter = if include_dismissed {
                ""
            } else {
                " AND state <> 'dismissed'"
            };
            codec::query_vec(
                conn,
                &format!(
                    "SELECT {NOTIFICATION_COLUMNS} FROM notifications
                     WHERE workspace_id = ?1{filter}
                     ORDER BY created_at DESC, id DESC"
                ),
                params![workspace_id.as_str()],
                rows::notification,
            )
        })
        .await
    }

    /// Move a notification to a new state (`read` stamps `read_at`).
    pub async fn update_notification_state(
        &self,
        id: NotificationId,
        state: NotificationState,
    ) -> Result<Notification, StoreError> {
        self.with_write(|conn| {
            let notification = fetch_notification(conn, id)?;
            let read_at = if matches!(state, NotificationState::Read) {
                notification.read_at.or_else(|| Some(codec::now_millis()))
            } else {
                notification.read_at
            };
            conn.execute(
                "UPDATE notifications SET state = ?2, read_at = ?3 WHERE id = ?1",
                params![
                    id.as_str(),
                    codec::wire(&state)?,
                    codec::opt_millis(read_at),
                ],
            )?;
            let updated = Notification {
                state,
                read_at,
                ..notification
            };
            append_event_tx(
                conn,
                updated.workspace_id,
                EventKind::NotificationUpdated,
                updated.id.as_str(),
                codec::to_value(&updated, "notification")?,
            )?;
            Ok(updated)
        })
        .await
    }

    /// Snooze a notification until a UTC instant.
    pub async fn snooze_notification(
        &self,
        id: NotificationId,
        until: DateTime<Utc>,
    ) -> Result<Notification, StoreError> {
        let until = codec::truncate(until);
        self.with_write(|conn| {
            let notification = fetch_notification(conn, id)?;
            conn.execute(
                "UPDATE notifications SET state = 'snoozed', snoozed_until = ?2 WHERE id = ?1",
                params![id.as_str(), codec::millis(until)],
            )?;
            let updated = Notification {
                state: NotificationState::Snoozed,
                snoozed_until: Some(until),
                ..notification
            };
            append_event_tx(
                conn,
                updated.workspace_id,
                EventKind::NotificationUpdated,
                updated.id.as_str(),
                codec::to_value(&updated, "notification")?,
            )?;
            Ok(updated)
        })
        .await
    }

    /// Count today's delivered interruptions for a user.
    ///
    /// Only actionable categories count, and notifications folded into the
    /// brief (`payload.digest = true`) or genuinely silenced are excluded.
    /// Rows created before attention metadata existed have no `digest` key and
    /// still count, preserving the previous behaviour.
    pub async fn count_interruptions_today(
        &self,
        workspace_id: WorkspaceId,
        user_id: &str,
    ) -> Result<u64, StoreError> {
        let start = now().date_naive().and_time(NaiveTime::MIN).and_utc();
        let end = start + Duration::days(1);
        self.with_read(|conn| {
            count(
                conn,
                "SELECT COUNT(*) FROM notifications
                 WHERE workspace_id = ?1 AND user_id = ?2
                   AND created_at >= ?3 AND created_at < ?4
                   AND category IN
                       ('needs_decision', 'needs_input', 'pending_approval', 'anomaly')
                   AND COALESCE(json_extract(payload_json, '$.digest'), 0) = 0",
                &[
                    &workspace_id.as_str(),
                    &user_id,
                    &codec::millis(start),
                    &codec::millis(end),
                ],
            )
        })
        .await
    }

    /// Register a device idempotently on its id, returning the stored row.
    pub async fn register_device(&self, device: Device) -> Result<Device, StoreError> {
        validate_device_quotas(device.max_concurrent_tasks, device.max_daily_tasks)?;
        let device = Device {
            last_seen_at: codec::opt_truncate(device.last_seen_at),
            ..device
        };
        self.with_write(|conn| {
            let capabilities_json = codec::to_json(&device.capabilities, "device.capabilities")?;
            let inserted = conn.execute(
                "INSERT OR IGNORE INTO devices
                     (id, workspace_id, name, platform, public_key, capabilities_json,
                      status, last_seen_at, max_concurrent_tasks, max_daily_tasks)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    device.id.as_str(),
                    device.workspace_id.as_str(),
                    &device.name,
                    &device.platform,
                    &device.public_key,
                    capabilities_json,
                    codec::wire(&device.status)?,
                    codec::opt_millis(device.last_seen_at),
                    i64::from(device.max_concurrent_tasks),
                    i64::from(device.max_daily_tasks),
                ],
            )?;
            if inserted == 0 {
                return fetch_device(conn, device.id);
            }
            append_event_tx(
                conn,
                device.workspace_id,
                EventKind::DeviceRegistered,
                device.id.as_str(),
                codec::to_value(&device, "device")?,
            )?;
            Ok(device)
        })
        .await
    }

    /// Insert a device enrolled through an executor certificate, or refresh
    /// the credentials of an existing row. Liveness and quotas are preserved
    /// for existing devices; the executor's hello marks it online.
    pub async fn upsert_enrolled_device(&self, device: Device) -> Result<Device, StoreError> {
        validate_device_quotas(device.max_concurrent_tasks, device.max_daily_tasks)?;
        self.with_write(|conn| {
            let capabilities_json = codec::to_json(&device.capabilities, "device.capabilities")?;
            let existing = codec::query_opt(
                conn,
                &format!("SELECT {DEVICE_COLUMNS} FROM devices WHERE id = ?1"),
                params![device.id.as_str()],
                rows::device,
            )?;
            if let Some(existing) = existing {
                conn.execute(
                    "UPDATE devices
                     SET name = ?2, platform = ?3, public_key = ?4, capabilities_json = ?5
                     WHERE id = ?1",
                    params![
                        device.id.as_str(),
                        &device.name,
                        &device.platform,
                        &device.public_key,
                        capabilities_json,
                    ],
                )?;
                let updated = Device {
                    name: device.name,
                    platform: device.platform,
                    public_key: device.public_key,
                    capabilities: device.capabilities,
                    ..existing
                };
                let mut payload = codec::to_value(&updated, "device")?;
                if let Value::Object(map) = &mut payload {
                    map.insert("transition".to_owned(), json!("enrolled"));
                }
                append_event_tx(
                    conn,
                    updated.workspace_id,
                    EventKind::DeviceStatusChanged,
                    updated.id.as_str(),
                    payload,
                )?;
                return Ok(updated);
            }
            conn.execute(
                "INSERT INTO devices
                     (id, workspace_id, name, platform, public_key, capabilities_json,
                      status, last_seen_at, max_concurrent_tasks, max_daily_tasks)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    device.id.as_str(),
                    device.workspace_id.as_str(),
                    &device.name,
                    &device.platform,
                    &device.public_key,
                    capabilities_json,
                    codec::wire(&device.status)?,
                    codec::opt_millis(device.last_seen_at),
                    i64::from(device.max_concurrent_tasks),
                    i64::from(device.max_daily_tasks),
                ],
            )?;
            append_event_tx(
                conn,
                device.workspace_id,
                EventKind::DeviceRegistered,
                device.id.as_str(),
                codec::to_value(&device, "device")?,
            )?;
            Ok(device)
        })
        .await
    }

    /// Record one issued executor certificate and revoke the device's previous
    /// active certificate (key rotation).
    pub async fn insert_device_certificate(
        &self,
        certificate: DeviceCertificate,
    ) -> Result<DeviceCertificate, StoreError> {
        let issued_at = codec::truncate(certificate.issued_at);
        let revoked_previous = issued_at;
        self.with_write(|conn| {
            conn.execute(
                "UPDATE device_certificates
                 SET revoked_at = ?2
                 WHERE device_id = ?1 AND revoked_at IS NULL",
                params![
                    certificate.device_id.as_str(),
                    codec::millis(revoked_previous)
                ],
            )?;
            conn.execute(
                "INSERT INTO device_certificates
                     (id, device_id, workspace_id, serial, fingerprint, certificate_pem,
                      issued_at, expires_at, revoked_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, NULL)",
                params![
                    certificate.id.as_str(),
                    certificate.device_id.as_str(),
                    certificate.workspace_id.as_str(),
                    &certificate.serial,
                    &certificate.fingerprint,
                    &certificate.certificate_pem,
                    codec::millis(issued_at),
                    codec::millis(codec::truncate(certificate.expires_at)),
                ],
            )
            .map_err(|err| {
                codec::conflict(
                    err,
                    format!("device certificate exists: {}", certificate.id),
                )
            })?;
            Ok(DeviceCertificate {
                issued_at,
                ..certificate
            })
        })
        .await
    }

    /// Mark every active certificate of a device as revoked.
    pub async fn revoke_device_certificates(
        &self,
        device_id: DeviceId,
        at: DateTime<Utc>,
    ) -> Result<u64, StoreError> {
        self.with_write(|conn| {
            let updated = conn.execute(
                "UPDATE device_certificates
                 SET revoked_at = ?2
                 WHERE device_id = ?1 AND revoked_at IS NULL",
                params![device_id.as_str(), codec::millis(codec::truncate(at))],
            )?;
            Ok(updated as u64)
        })
        .await
    }

    /// Certificates of one device, newest first.
    pub async fn list_device_certificates(
        &self,
        device_id: DeviceId,
        limit: usize,
    ) -> Result<Vec<DeviceCertificate>, StoreError> {
        let limit = codec::sql_limit(limit.min(100));
        self.with_read(|conn| {
            codec::query_vec(
                conn,
                "SELECT id, device_id, workspace_id, serial, fingerprint, certificate_pem,
                        issued_at, expires_at, revoked_at
                 FROM device_certificates
                 WHERE device_id = ?1
                 ORDER BY issued_at DESC, id DESC
                 LIMIT ?2",
                params![device_id.as_str(), limit],
                device_certificate,
            )
        })
        .await
    }

    /// Every revoked certificate, used to build the executor CRL.
    pub async fn list_revoked_certificates(&self) -> Result<Vec<RevokedCertificate>, StoreError> {
        self.with_read(|conn| {
            codec::query_vec(
                conn,
                "SELECT serial, revoked_at
                 FROM device_certificates
                 WHERE revoked_at IS NOT NULL
                 ORDER BY revoked_at ASC, serial ASC",
                [],
                |row| {
                    let serial: String = row.get(0)?;
                    let revoked_at: i64 = row.get(1)?;
                    Ok(RevokedCertificate {
                        serial,
                        revoked_at: codec::time(revoked_at),
                    })
                },
            )
        })
        .await
    }

    /// List devices in a workspace.
    pub async fn list_devices(&self, workspace_id: WorkspaceId) -> Result<Vec<Device>, StoreError> {
        self.with_read(|conn| {
            codec::query_vec(
                conn,
                &format!(
                    "SELECT {DEVICE_COLUMNS} FROM devices
                     WHERE workspace_id = ?1 ORDER BY name ASC, id ASC"
                ),
                params![workspace_id.as_str()],
                rows::device,
            )
        })
        .await
    }

    /// Update a device status and emit `device_status_changed`.
    pub async fn update_device_status(
        &self,
        id: DeviceId,
        status: DeviceStatus,
    ) -> Result<Device, StoreError> {
        self.with_write(|conn| {
            let device = fetch_device(conn, id)?;
            conn.execute(
                "UPDATE devices SET status = ?2 WHERE id = ?1",
                params![id.as_str(), codec::wire(&status)?],
            )?;
            let updated = Device { status, ..device };
            append_event_tx(
                conn,
                updated.workspace_id,
                EventKind::DeviceStatusChanged,
                updated.id.as_str(),
                codec::to_value(&updated, "device")?,
            )?;
            Ok(updated)
        })
        .await
    }

    /// Update a device's execution quotas and emit `device_status_changed`
    /// with `transition = "quotas_updated"`.
    pub async fn update_device_quotas(
        &self,
        id: DeviceId,
        max_concurrent_tasks: u32,
        max_daily_tasks: u32,
    ) -> Result<Device, StoreError> {
        validate_device_quotas(max_concurrent_tasks, max_daily_tasks)?;
        self.with_write(|conn| {
            let device = fetch_device(conn, id)?;
            conn.execute(
                "UPDATE devices
                 SET max_concurrent_tasks = ?2, max_daily_tasks = ?3
                 WHERE id = ?1",
                params![
                    id.as_str(),
                    i64::from(max_concurrent_tasks),
                    i64::from(max_daily_tasks),
                ],
            )?;
            let updated = Device {
                max_concurrent_tasks,
                max_daily_tasks,
                ..device
            };
            let mut payload = codec::to_value(&updated, "device")?;
            if let Value::Object(map) = &mut payload {
                map.insert("transition".to_owned(), json!("quotas_updated"));
            }
            append_event_tx(
                conn,
                updated.workspace_id,
                EventKind::DeviceStatusChanged,
                updated.id.as_str(),
                payload,
            )?;
            Ok(updated)
        })
        .await
    }

    /// Count tasks currently occupying a device execution slot.
    ///
    /// `Blocked` tasks are queued and do not consume concurrency; `Proposed`
    /// is a transient state inside task creation.
    pub async fn count_active_tasks_for_device(&self, id: DeviceId) -> Result<u64, StoreError> {
        self.with_read(|conn| {
            count(
                conn,
                "SELECT COUNT(*) FROM tasks
                 WHERE device_id = ?1
                   AND state IN ('running', 'paused', 'waiting_approval', 'waiting_input')",
                &[&id.as_str()],
            )
        })
        .await
    }

    /// Count tasks created for a device at or after `since`.
    pub async fn count_tasks_created_for_device_since(
        &self,
        id: DeviceId,
        since: DateTime<Utc>,
    ) -> Result<u64, StoreError> {
        let since = codec::millis(since);
        self.with_read(|conn| {
            count(
                conn,
                "SELECT COUNT(*) FROM tasks
                 WHERE device_id = ?1 AND created_at >= ?2",
                &[&id.as_str(), &since],
            )
        })
        .await
    }

    /// Fetch one device by id.
    pub async fn get_device(&self, id: DeviceId) -> Result<Option<Device>, StoreError> {
        self.with_read(|conn| {
            codec::query_opt(
                conn,
                &format!("SELECT {DEVICE_COLUMNS} FROM devices WHERE id = ?1"),
                params![id.as_str()],
                rows::device,
            )
        })
        .await
    }

    /// Refresh a device's liveness and optionally its capabilities.
    ///
    /// Emits `device_status_changed` only when the status actually changes, so
    /// frequent heartbeats do not spam the event log.
    pub async fn touch_device(
        &self,
        id: DeviceId,
        status: DeviceStatus,
        last_seen_at: DateTime<Utc>,
        capabilities: Option<Vec<String>>,
    ) -> Result<Device, StoreError> {
        let last_seen_at = codec::truncate(last_seen_at);
        self.with_write(|conn| {
            let device = fetch_device(conn, id)?;
            let capabilities = capabilities.unwrap_or_else(|| device.capabilities.clone());
            let capabilities_json = codec::to_json(&capabilities, "device.capabilities")?;
            conn.execute(
                "UPDATE devices
                 SET status = ?2, last_seen_at = ?3, capabilities_json = ?4
                 WHERE id = ?1",
                params![
                    id.as_str(),
                    codec::wire(&status)?,
                    codec::millis(last_seen_at),
                    capabilities_json,
                ],
            )?;
            let updated = Device {
                status,
                last_seen_at: Some(last_seen_at),
                capabilities,
                ..device
            };
            if updated.status != device.status {
                append_event_tx(
                    conn,
                    updated.workspace_id,
                    EventKind::DeviceStatusChanged,
                    updated.id.as_str(),
                    codec::to_value(&updated, "device")?,
                )?;
            }
            Ok(updated)
        })
        .await
    }

    /// Devices still marked online whose last heartbeat is older than `cutoff`.
    pub async fn list_devices_due_offline(
        &self,
        cutoff: DateTime<Utc>,
    ) -> Result<Vec<Device>, StoreError> {
        self.with_read(|conn| {
            codec::query_vec(
                conn,
                &format!(
                    "SELECT {DEVICE_COLUMNS} FROM devices
                     WHERE status = 'online'
                       AND (last_seen_at IS NULL OR last_seen_at < ?1)
                     ORDER BY id ASC"
                ),
                params![codec::millis(cutoff)],
                rows::device,
            )
        })
        .await
    }

    /// Tasks bound to a device, optionally only non-terminal ones.
    pub async fn list_tasks_for_device(
        &self,
        id: DeviceId,
        non_terminal_only: bool,
    ) -> Result<Vec<Task>, StoreError> {
        self.with_read(|conn| {
            let filter = if non_terminal_only {
                " AND state NOT IN ('done', 'failed', 'cancelled', 'rejected')"
            } else {
                ""
            };
            codec::query_vec(
                conn,
                &format!(
                    "SELECT id, workspace_id, thread_id, title, state, mandate_json,
                            policy_version, device_id, project_id, skill_id, bot_id,
                            memory_mode, created_at, ended_at
                     FROM tasks
                     WHERE device_id = ?1{filter}
                     ORDER BY created_at ASC, id ASC"
                ),
                params![id.as_str()],
                rows::task,
            )
        })
        .await
    }

    /// Enqueue an outbox entry, deduplicating on `(workspace_id, idempotency_key)`.
    ///
    /// Returns `(entry, inserted)`; duplicates return the stored entry with
    /// `inserted = false` and do not emit an event.
    pub async fn enqueue_outbox(
        &self,
        entry: OutboxEntry,
    ) -> Result<(OutboxEntry, bool), StoreError> {
        let entry = OutboxEntry {
            created_at: codec::truncate(entry.created_at),
            next_attempt_at: codec::opt_truncate(entry.next_attempt_at),
            ..entry
        };
        self.with_write(|conn| {
            let existing = codec::query_opt(
                conn,
                &format!(
                    "SELECT {OUTBOX_COLUMNS} FROM outbox
                     WHERE workspace_id = ?1 AND idempotency_key = ?2"
                ),
                params![entry.workspace_id.as_str(), &entry.idempotency_key],
                rows::outbox_entry,
            )?;
            if let Some(existing) = existing {
                return Ok((existing, false));
            }
            let payload_json = codec::to_json(&entry.payload, "outbox.payload")?;
            conn.execute(
                "INSERT INTO outbox
                     (id, workspace_id, channel_id, idempotency_key, payload_json,
                      state, attempts, next_attempt_at, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    entry.id.as_str(),
                    entry.workspace_id.as_str(),
                    entry.channel_id.map(|id| id.as_str()),
                    &entry.idempotency_key,
                    payload_json,
                    codec::wire(&entry.state)?,
                    i64::from(entry.attempts),
                    codec::opt_millis(entry.next_attempt_at),
                    codec::millis(entry.created_at),
                ],
            )
            .map_err(|err| codec::conflict(err, format!("outbox entry exists: {}", entry.id)))?;
            append_event_tx(
                conn,
                entry.workspace_id,
                EventKind::OutboxQueued,
                entry.id.as_str(),
                codec::to_value(&entry, "outbox")?,
            )?;
            Ok((entry, true))
        })
        .await
    }

    /// Cancel an outbox entry by `(workspace_id, idempotency_key)`.
    ///
    /// Cancellation dead-letters an entry that has not been delivered yet and
    /// deliberately leaves the attempt counter untouched: this is a user
    /// decision, not a failed delivery. It is idempotent — cancelling an
    /// already dead-lettered entry updates it again and emits a second event.
    /// Entries owned by a delivery worker (`sending`) and delivered entries
    /// (`sent`) cannot be cancelled.
    pub async fn cancel_outbox_by_key(
        &self,
        workspace_id: WorkspaceId,
        idempotency_key: &str,
    ) -> Result<OutboxCancelOutcome, StoreError> {
        self.with_write(|conn| {
            let entry = codec::query_opt(
                conn,
                &format!(
                    "SELECT {OUTBOX_COLUMNS} FROM outbox
                     WHERE workspace_id = ?1 AND idempotency_key = ?2"
                ),
                params![workspace_id.as_str(), idempotency_key],
                rows::outbox_entry,
            )?;
            let Some(entry) = entry else {
                return Ok(OutboxCancelOutcome::NotFound);
            };
            match entry.state {
                OutboxState::Sent => Ok(OutboxCancelOutcome::AlreadySent),
                OutboxState::Sending => Ok(OutboxCancelOutcome::InFlight),
                OutboxState::Pending | OutboxState::Failed | OutboxState::DeadLettered => {
                    conn.execute(
                        "UPDATE outbox SET state = 'dead_lettered', next_attempt_at = NULL
                         WHERE id = ?1",
                        params![entry.id.as_str()],
                    )?;
                    let updated = OutboxEntry {
                        state: OutboxState::DeadLettered,
                        next_attempt_at: None,
                        ..entry
                    };
                    append_event_tx(
                        conn,
                        updated.workspace_id,
                        EventKind::OutboxDeadLettered,
                        updated.id.as_str(),
                        json!({
                            "transition": "cancelled",
                            "reason": "cancelled before delivery",
                        }),
                    )?;
                    Ok(OutboxCancelOutcome::Cancelled(updated))
                }
            }
        })
        .await
    }

    /// List outbox entries ready for delivery, respecting `next_attempt_at`.
    pub async fn list_pending_outbox(
        &self,
        workspace_id: WorkspaceId,
        limit: usize,
    ) -> Result<Vec<OutboxEntry>, StoreError> {
        let limit = codec::sql_limit(limit);
        let now_millis = codec::millis(now());
        self.with_read(|conn| {
            codec::query_vec(
                conn,
                &format!(
                    "SELECT {OUTBOX_COLUMNS} FROM outbox
                     WHERE workspace_id = ?1 AND state = 'pending'
                       AND (next_attempt_at IS NULL OR next_attempt_at <= ?2)
                     ORDER BY created_at ASC, id ASC LIMIT ?3"
                ),
                params![workspace_id.as_str(), now_millis, limit],
                rows::outbox_entry,
            )
        })
        .await
    }

    /// Mark an outbox entry sent. Idempotent when already sent.
    pub async fn mark_outbox_sent(&self, id: OutboxId) -> Result<OutboxEntry, StoreError> {
        self.with_write(|conn| {
            let entry = fetch_outbox(conn, id)?;
            if matches!(entry.state, sbot_domain::OutboxState::Sent) {
                return Ok(entry);
            }
            conn.execute(
                "UPDATE outbox SET state = 'sent' WHERE id = ?1",
                params![id.as_str()],
            )?;
            let updated = OutboxEntry {
                state: sbot_domain::OutboxState::Sent,
                ..entry
            };
            append_event_tx(
                conn,
                updated.workspace_id,
                EventKind::OutboxSent,
                updated.id.as_str(),
                codec::to_value(&updated, "outbox")?,
            )?;
            Ok(updated)
        })
        .await
    }

    /// Mark an outbox entry failed and increment its attempt counter.
    pub async fn mark_outbox_failed(&self, id: OutboxId) -> Result<OutboxEntry, StoreError> {
        self.with_write(|conn| {
            let entry = fetch_outbox(conn, id)?;
            let attempts = entry.attempts.saturating_add(1);
            conn.execute(
                "UPDATE outbox SET state = 'failed', attempts = ?2 WHERE id = ?1",
                params![id.as_str(), i64::from(attempts)],
            )?;
            let updated = OutboxEntry {
                state: sbot_domain::OutboxState::Failed,
                attempts,
                ..entry
            };
            append_event_tx(
                conn,
                updated.workspace_id,
                EventKind::OutboxQueued,
                updated.id.as_str(),
                json!({
                    "transition": "failed",
                    "entry": &updated,
                }),
            )?;
            Ok(updated)
        })
        .await
    }

    /// Atomically claim a pending outbox entry for delivery.
    ///
    /// Returns `false` when the entry does not exist or is no longer pending;
    /// concurrent workers therefore never deliver the same row twice.
    pub async fn claim_outbox(&self, id: OutboxId) -> Result<bool, StoreError> {
        self.with_write(|conn| {
            let changed = conn.execute(
                "UPDATE outbox SET state = 'sending' WHERE id = ?1 AND state = 'pending'",
                params![id.as_str()],
            )?;
            Ok(changed > 0)
        })
        .await
    }

    /// Schedule a failed outbox entry for another attempt.
    ///
    /// Increments the attempt counter, returns the entry to `pending` and sets
    /// `next_attempt_at`. Emits `outbox_queued` with `transition = "retry"`.
    pub async fn mark_outbox_retry(
        &self,
        id: OutboxId,
        next_attempt_at: DateTime<Utc>,
        reason: &str,
    ) -> Result<OutboxEntry, StoreError> {
        let next_attempt_at = codec::truncate(next_attempt_at);
        self.with_write(|conn| {
            let entry = fetch_outbox(conn, id)?;
            let attempts = entry.attempts.saturating_add(1);
            conn.execute(
                "UPDATE outbox
                 SET state = 'pending', attempts = ?2, next_attempt_at = ?3
                 WHERE id = ?1",
                params![
                    id.as_str(),
                    i64::from(attempts),
                    codec::millis(next_attempt_at)
                ],
            )?;
            let updated = OutboxEntry {
                state: sbot_domain::OutboxState::Pending,
                attempts,
                next_attempt_at: Some(next_attempt_at),
                ..entry
            };
            append_event_tx(
                conn,
                updated.workspace_id,
                EventKind::OutboxQueued,
                updated.id.as_str(),
                json!({
                    "transition": "retry",
                    "reason": reason,
                }),
            )?;
            Ok(updated)
        })
        .await
    }

    /// Move an outbox entry to the terminal dead-letter state.
    ///
    /// Increments the attempt counter, clears `next_attempt_at` and emits
    /// `outbox_dead_lettered`.
    pub async fn mark_outbox_dead_lettered(
        &self,
        id: OutboxId,
        reason: &str,
    ) -> Result<OutboxEntry, StoreError> {
        self.with_write(|conn| {
            let entry = fetch_outbox(conn, id)?;
            let attempts = entry.attempts.saturating_add(1);
            conn.execute(
                "UPDATE outbox
                 SET state = 'dead_lettered', attempts = ?2, next_attempt_at = NULL
                 WHERE id = ?1",
                params![id.as_str(), i64::from(attempts)],
            )?;
            let updated = OutboxEntry {
                state: sbot_domain::OutboxState::DeadLettered,
                attempts,
                next_attempt_at: None,
                ..entry
            };
            append_event_tx(
                conn,
                updated.workspace_id,
                EventKind::OutboxDeadLettered,
                updated.id.as_str(),
                json!({
                    "transition": "dead_lettered",
                    "reason": reason,
                }),
            )?;
            Ok(updated)
        })
        .await
    }

    /// Recover entries left in `sending` by a crashed worker.
    ///
    /// Every in-flight row returns to `pending` and emits `outbox_queued` with
    /// `transition = "requeued"`. Returns the number of recovered rows.
    pub async fn requeue_inflight_outbox(&self) -> Result<usize, StoreError> {
        self.with_write(|conn| {
            let entries = codec::query_vec(
                conn,
                &format!(
                    "SELECT {OUTBOX_COLUMNS} FROM outbox
                     WHERE state = 'sending'
                     ORDER BY created_at ASC, id ASC"
                ),
                params![],
                rows::outbox_entry,
            )?;
            for entry in &entries {
                conn.execute(
                    "UPDATE outbox SET state = 'pending'
                     WHERE id = ?1 AND state = 'sending'",
                    params![entry.id.as_str()],
                )?;
                append_event_tx(
                    conn,
                    entry.workspace_id,
                    EventKind::OutboxQueued,
                    entry.id.as_str(),
                    json!({"transition": "requeued"}),
                )?;
            }
            Ok(entries.len())
        })
        .await
    }

    /// Read a process-wide JSON setting.
    pub async fn get_app_setting(&self, key: &str) -> Result<Option<Value>, StoreError> {
        let key = key.to_owned();
        self.with_read(move |conn| {
            let raw = codec::query_opt(
                conn,
                "SELECT value_json FROM app_settings WHERE key = ?1",
                params![key],
                |row| Ok(row.get::<_, String>(0)?),
            )?;
            raw.map(|raw| codec::from_json(&raw, "app_setting"))
                .transpose()
        })
        .await
    }

    /// Insert or replace a process-wide JSON setting.
    pub async fn set_app_setting(&self, key: &str, value: Value) -> Result<(), StoreError> {
        if key.trim().is_empty() {
            return Err(StoreError::Validation(
                "app setting key must not be empty".to_owned(),
            ));
        }
        let key = key.to_owned();
        self.with_write(move |conn| {
            let raw = codec::to_json(&value, "app_setting")?;
            conn.execute(
                "INSERT INTO app_settings (key, value_json, updated_at)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(key) DO UPDATE SET
                     value_json = excluded.value_json,
                     updated_at = excluded.updated_at",
                params![key, raw, codec::millis(now())],
            )?;
            Ok(())
        })
        .await
    }

    /// Read the workspace settings JSON object.
    pub async fn get_settings(&self, workspace_id: WorkspaceId) -> Result<Value, StoreError> {
        self.with_read(|conn| read_settings(conn, workspace_id))
            .await
    }

    /// Replace the workspace settings JSON object.
    pub async fn set_settings(
        &self,
        workspace_id: WorkspaceId,
        settings: Value,
    ) -> Result<Value, StoreError> {
        if !settings.is_object() {
            return Err(StoreError::Validation(
                "workspace settings must be a JSON object".to_owned(),
            ));
        }
        self.with_write(|conn| {
            let raw = codec::to_json(&settings, "workspace.settings")?;
            let changed = conn.execute(
                "UPDATE workspaces SET settings_json = ?2 WHERE id = ?1",
                params![workspace_id.as_str(), raw],
            )?;
            if changed == 0 {
                return Err(StoreError::NotFound {
                    kind: "workspace",
                    id: workspace_id.to_string(),
                });
            }
            append_event_tx(
                conn,
                workspace_id,
                EventKind::AuditRecorded,
                workspace_id.as_str(),
                json!({
                    "change": "settings_replaced",
                    "workspace_id": workspace_id,
                    "settings": &settings,
                }),
            )?;
            Ok(settings)
        })
        .await
    }

    /// Read one top-level settings key.
    pub async fn get_setting(
        &self,
        workspace_id: WorkspaceId,
        key: &str,
    ) -> Result<Option<Value>, StoreError> {
        let settings = self.get_settings(workspace_id).await?;
        Ok(settings
            .as_object()
            .and_then(|object| object.get(key).cloned()))
    }

    /// Write one top-level settings key.
    pub async fn set_setting(
        &self,
        workspace_id: WorkspaceId,
        key: &str,
        value: Value,
    ) -> Result<(), StoreError> {
        if key.is_empty() {
            return Err(StoreError::Validation(
                "settings key must not be empty".to_owned(),
            ));
        }
        let key = key.to_owned();
        self.with_write(move |conn| {
            let mut settings = read_settings(conn, workspace_id)?;
            let object = settings.as_object_mut().ok_or_else(|| {
                StoreError::Conflict("workspace settings is not a JSON object".to_owned())
            })?;
            object.insert(key.clone(), value.clone());
            let raw = codec::to_json(&settings, "workspace.settings")?;
            conn.execute(
                "UPDATE workspaces SET settings_json = ?2 WHERE id = ?1",
                params![workspace_id.as_str(), raw],
            )?;
            append_event_tx(
                conn,
                workspace_id,
                EventKind::AuditRecorded,
                workspace_id.as_str(),
                json!({
                    "change": "setting_set",
                    "workspace_id": workspace_id,
                    "key": key,
                    "value": value,
                }),
            )?;
            Ok(())
        })
        .await
    }

    /// Aggregate counters for a workspace.
    pub async fn stats(&self, workspace_id: WorkspaceId) -> Result<StoreStats, StoreError> {
        self.with_read(|conn| {
            let tasks = count(
                conn,
                "SELECT COUNT(*) FROM tasks WHERE workspace_id = ?1",
                &[&workspace_id.as_str()],
            )?;
            let events = count(
                conn,
                "SELECT COUNT(*) FROM events WHERE workspace_id = ?1",
                &[&workspace_id.as_str()],
            )?;
            let approvals = count(
                conn,
                "SELECT COUNT(*) FROM approvals WHERE workspace_id = ?1",
                &[&workspace_id.as_str()],
            )?;
            let pending_notifications = count(
                conn,
                "SELECT COUNT(*) FROM notifications
                 WHERE workspace_id = ?1 AND state = 'queued'",
                &[&workspace_id.as_str()],
            )?;
            Ok(StoreStats {
                tasks,
                events,
                approvals,
                pending_notifications,
            })
        })
        .await
    }

    /// Append a tamper-evident audit entry and emit `audit_recorded`.
    pub async fn append_audit(
        &self,
        workspace_id: WorkspaceId,
        actor: &str,
        action: &str,
        target: &str,
        detail: Value,
    ) -> Result<AuditEntry, StoreError> {
        if actor.trim().is_empty() {
            return Err(StoreError::Validation(
                "audit actor must not be empty".to_owned(),
            ));
        }
        if action.trim().is_empty() {
            return Err(StoreError::Validation(
                "audit action must not be empty".to_owned(),
            ));
        }
        let actor = actor.to_owned();
        let action = action.to_owned();
        let target = target.to_owned();
        self.with_write(move |conn| {
            let last_hash = codec::query_opt(
                conn,
                "SELECT hash FROM audit_log WHERE workspace_id = ?1
                 ORDER BY rowid DESC LIMIT 1",
                params![workspace_id.as_str()],
                |row| Ok(row.get::<_, String>(0)?),
            )?;
            // After a retention prune deletes every retained row, the next
            // entry continues from the anchor instead of restarting the chain.
            let prev_hash = match last_hash {
                Some(hash) => hash,
                None => audit_anchor_tx(conn, workspace_id)?
                    .map(|anchor| anchor.head_hash)
                    .unwrap_or_default(),
            };
            let mut entry = AuditEntry {
                id: ulid::Ulid::new().to_string(),
                workspace_id,
                ts: codec::now_millis(),
                actor,
                action,
                target,
                detail,
                prev_hash,
                hash: String::new(),
            };
            entry.hash = audit_hash(&entry)?;
            let detail_json = codec::to_json(&entry.detail, "audit.detail")?;
            conn.execute(
                "INSERT INTO audit_log
                     (id, workspace_id, ts, actor, action, target, detail_json, prev_hash, hash)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    &entry.id,
                    entry.workspace_id.as_str(),
                    codec::millis(entry.ts),
                    &entry.actor,
                    &entry.action,
                    &entry.target,
                    detail_json,
                    &entry.prev_hash,
                    &entry.hash,
                ],
            )?;
            append_event_tx(
                conn,
                entry.workspace_id,
                EventKind::AuditRecorded,
                entry.id.clone(),
                codec::to_value(&entry, "audit")?,
            )?;
            Ok(entry)
        })
        .await
    }

    /// List audit entries in chain order (oldest first).
    pub async fn list_audit(
        &self,
        workspace_id: WorkspaceId,
        limit: usize,
    ) -> Result<Vec<AuditEntry>, StoreError> {
        let limit = codec::sql_limit(limit);
        self.with_read(|conn| {
            codec::query_vec(
                conn,
                &format!(
                    "SELECT {AUDIT_COLUMNS} FROM audit_log
                     WHERE workspace_id = ?1 ORDER BY rowid ASC LIMIT ?2"
                ),
                params![workspace_id.as_str(), limit],
                rows::audit_entry,
            )
        })
        .await
    }

    /// List a bounded window of audit entries with optional filters.
    ///
    /// Results stay in chain order (oldest first). `since`/`until` are
    /// inclusive, `action` is a case-insensitive substring and `limit` is
    /// clamped to [`AUDIT_QUERY_LIMIT_MAX`].
    pub async fn list_audit_between(
        &self,
        workspace_id: WorkspaceId,
        since: Option<DateTime<Utc>>,
        until: Option<DateTime<Utc>>,
        action: Option<&str>,
        limit: usize,
    ) -> Result<Vec<AuditEntry>, StoreError> {
        let since = codec::opt_millis(since);
        let until = codec::opt_millis(until);
        let action = action
            .map(str::trim)
            .filter(|action| !action.is_empty())
            .map(str::to_owned);
        let limit = codec::sql_limit(limit.min(AUDIT_QUERY_LIMIT_MAX));
        self.with_read(move |conn| {
            codec::query_vec(
                conn,
                &format!(
                    "SELECT {AUDIT_COLUMNS} FROM audit_log
                     WHERE workspace_id = ?1
                       AND (?2 IS NULL OR ts >= ?2)
                       AND (?3 IS NULL OR ts <= ?3)
                       AND (?4 IS NULL OR instr(lower(action), lower(?4)) > 0)
                     ORDER BY rowid ASC LIMIT ?5"
                ),
                params![workspace_id.as_str(), since, until, action, limit],
                rows::audit_entry,
            )
        })
        .await
    }

    /// Export the retained audit chain as JSON Lines.
    ///
    /// Fields are emitted in struct order with one object per line. Detail
    /// values under secret-bearing keys are redacted. Hashes still cover the
    /// stored detail, so exported lines are not a verifiable chain.
    pub async fn export_audit_jsonl(
        &self,
        workspace_id: WorkspaceId,
    ) -> Result<String, StoreError> {
        let entries = self.list_audit(workspace_id, usize::MAX).await?;
        let mut output = String::new();
        for mut entry in entries {
            entry.detail = redact_audit_detail(&entry.detail);
            let line = serde_json::to_string(&entry).map_err(|err| {
                StoreError::Corrupt(format!("failed to encode audit export: {err}"))
            })?;
            output.push_str(&line);
            output.push('\n');
        }
        Ok(output)
    }

    /// Read the retention anchor for a workspace, if any prefix was pruned.
    pub async fn audit_anchor(
        &self,
        workspace_id: WorkspaceId,
    ) -> Result<Option<crate::AuditAnchor>, StoreError> {
        self.with_read(move |conn| audit_anchor_tx(conn, workspace_id))
            .await
    }

    /// Prune the audit chain prefix older than `cutoff`.
    ///
    /// Inside one write transaction the last row whose timestamp is before
    /// `cutoff` anchors the retained chain, and every row up to it (rowid
    /// prefix) is deleted. Business events are never touched. A cutoff with no
    /// eligible prefix prunes nothing and returns the existing head hash, so
    /// repeated calls are idempotent.
    pub async fn prune_audit_before(
        &self,
        workspace_id: WorkspaceId,
        cutoff: DateTime<Utc>,
    ) -> Result<crate::PruneReport, StoreError> {
        let cutoff = codec::millis(cutoff);
        self.with_write(move |conn| {
            let candidate = codec::query_opt(
                conn,
                "SELECT rowid, ts, hash FROM audit_log
                 WHERE workspace_id = ?1 AND ts < ?2
                 ORDER BY rowid DESC LIMIT 1",
                params![workspace_id.as_str(), cutoff],
                |row| {
                    let rowid: i64 = row.get(0)?;
                    let ts: i64 = row.get(1)?;
                    let hash: String = row.get(2)?;
                    Ok((rowid, ts, hash))
                },
            )?;
            let anchor = audit_anchor_tx(conn, workspace_id)?;
            let Some((rowid, ts, head_hash)) = candidate else {
                return Ok(crate::PruneReport {
                    entries_pruned: 0,
                    head_hash: anchor.map(|anchor| anchor.head_hash).unwrap_or_default(),
                });
            };

            let deleted = conn.execute(
                "DELETE FROM audit_log WHERE workspace_id = ?1 AND rowid <= ?2",
                params![workspace_id.as_str(), rowid],
            )?;
            let entries_pruned = u64::try_from(deleted)
                .map_err(|_| StoreError::Corrupt("negative audit prune count".to_owned()))?;
            let previous_entries = anchor.as_ref().map(|a| a.entries_pruned).unwrap_or(0);
            let previous_ts = anchor
                .as_ref()
                .and_then(|a| a.pruned_through_ts)
                .map(codec::millis);
            let pruned_through_ts = previous_ts.map_or(ts, |previous| previous.max(ts));
            let total_entries = previous_entries
                .checked_add(entries_pruned)
                .ok_or_else(|| StoreError::Corrupt("audit prune count overflow".to_owned()))?;
            conn.execute(
                "INSERT INTO audit_anchors
                     (workspace_id, pruned_through_ts, head_hash, entries_pruned, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(workspace_id) DO UPDATE SET
                     pruned_through_ts = excluded.pruned_through_ts,
                     head_hash = excluded.head_hash,
                     entries_pruned = excluded.entries_pruned",
                params![
                    workspace_id.as_str(),
                    pruned_through_ts,
                    &head_hash,
                    codec::to_i64(total_entries, "entries_pruned")?,
                    codec::millis(now()),
                ],
            )?;
            Ok(crate::PruneReport {
                entries_pruned,
                head_hash,
            })
        })
        .await
    }

    /// Recompute the audit chain and report whether it is intact.
    ///
    /// With a retention anchor the retained chain must start at the anchor
    /// head; without one it must start at the genesis (empty) hash.
    pub async fn verify_audit_chain(&self, workspace_id: WorkspaceId) -> Result<bool, StoreError> {
        let anchor = self.audit_anchor(workspace_id).await?;
        let entries = self.list_audit(workspace_id, usize::MAX).await?;
        let mut prev_hash = anchor.map(|anchor| anchor.head_hash).unwrap_or_default();
        for entry in entries {
            if entry.prev_hash != prev_hash || audit_hash(&entry)? != entry.hash {
                return Ok(false);
            }
            prev_hash = entry.hash;
        }
        Ok(true)
    }
}

/// Maximum limit accepted by [`Store::list_audit_between`].
pub const AUDIT_QUERY_LIMIT_MAX: usize = 1_000;
