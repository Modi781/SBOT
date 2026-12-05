//! Remote executor wiring for the daemon.
//!
//! Core never executes a device-bound tool locally when an executor hub is
//! configured. This module owns the persisted side of the executor contract:
//! certificate authentication, enrollment and liveness.

use std::sync::Arc;

use anyhow::Context;
use async_trait::async_trait;
use chrono::Utc;
use sbot_domain::{Device, DeviceCertificate, DeviceCertificateId, DeviceId, DeviceStatus};
use sbot_engine::Engine;
use sbot_executor::{ExecutorAuthority, ExecutorDirectory, ExecutorHub, RevokedCertificate};
use sbot_protocol::executor::{ExecutorEnroll, ExecutorHello};
use sbot_store::{Store, StoreError};

/// Store-backed executor directory.
pub struct StoreExecutorDirectory {
    store: Arc<Store>,
}

impl StoreExecutorDirectory {
    pub fn new(store: Arc<Store>) -> Self {
        Self { store }
    }
}

#[async_trait]
impl ExecutorDirectory for StoreExecutorDirectory {
    async fn authenticate(
        &self,
        hello: &ExecutorHello,
        fingerprint: Option<&str>,
    ) -> Result<(), String> {
        let device = self
            .store
            .get_device(hello.device_id)
            .await
            .map_err(store_message)?
            .ok_or_else(|| format!("unknown device {}", hello.device_id))?;
        if device.workspace_id != hello.workspace_id {
            return Err("device belongs to another workspace".to_owned());
        }
        if device.status == DeviceStatus::Revoked {
            return Err("device is revoked".to_owned());
        }
        let presented = fingerprint.ok_or_else(|| "client certificate required".to_owned())?;
        if device.public_key.is_empty() {
            return Err("device has no enrolled certificate; enroll it first".to_owned());
        }
        if device.public_key != presented {
            return Err("client certificate fingerprint mismatch".to_owned());
        }
        Ok(())
    }

    async fn enroll(&self, request: &ExecutorEnroll, fingerprint: &str) -> Result<(), String> {
        let device = Device {
            id: request.device_id,
            workspace_id: request.workspace_id,
            name: request.name.clone(),
            platform: request.platform.clone(),
            public_key: fingerprint.to_owned(),
            capabilities: request.capabilities.clone(),
            status: DeviceStatus::Offline,
            last_seen_at: None,
            max_concurrent_tasks: 1,
            max_daily_tasks: 0,
        };
        self.store
            .upsert_enrolled_device(device)
            .await
            .map_err(store_message)?;
        Ok(())
    }

    async fn enroll_certificate(
        &self,
        request: &ExecutorEnroll,
        signed: &sbot_executor::SignedDeviceCertificate,
    ) -> Result<(), String> {
        self.enroll(request, &signed.fingerprint).await?;
        // Rotation is implicit: the insert revokes the device's previous
        // certificate, so an old key cannot be presented after re-enrollment.
        self.store
            .insert_device_certificate(DeviceCertificate {
                id: DeviceCertificateId::new(),
                device_id: request.device_id,
                workspace_id: request.workspace_id,
                serial: signed.serial.clone(),
                fingerprint: signed.fingerprint.clone(),
                certificate_pem: signed.certificate_pem.clone(),
                issued_at: Utc::now(),
                expires_at: signed.expires_at,
                revoked_at: None,
            })
            .await
            .map_err(store_message)?;
        Ok(())
    }

    async fn revocations(&self) -> Vec<RevokedCertificate> {
        match self.store.list_revoked_certificates().await {
            Ok(entries) => entries
                .into_iter()
                .map(|entry| RevokedCertificate {
                    serial: entry.serial,
                    revoked_at: entry.revoked_at,
                })
                .collect(),
            Err(error) => {
                tracing::warn!(error = %error, "failed to read revoked certificates");
                Vec::new()
            }
        }
    }

    async fn heartbeat(&self, device_id: DeviceId, capabilities: &[String]) {
        if let Err(error) = self
            .store
            .touch_device(
                device_id,
                DeviceStatus::Online,
                Utc::now(),
                Some(capabilities.to_vec()),
            )
            .await
        {
            tracing::warn!(device = %device_id, error = %error, "executor heartbeat failed");
        }
    }

    async fn offline(&self, device_id: DeviceId) {
        // `device_disconnected` also blocks running tasks; the status write is
        // idempotent and keeps the store accurate even without an engine.
        if let Err(error) = self
            .store
            .update_device_status(device_id, DeviceStatus::Offline)
            .await
        {
            tracing::warn!(device = %device_id, error = %error, "executor offline update failed");
        }
    }
}

fn store_message(error: StoreError) -> String {
    error.to_string()
}

/// Build the hub and its PKI, then publish the persisted revocation list.
/// Hooks are attached once the engine exists.
pub async fn build_hub(
    store: Arc<Store>,
    pki_dir: &std::path::Path,
) -> anyhow::Result<Arc<ExecutorHub>> {
    let authority = Arc::new(ExecutorAuthority::load_or_create(pki_dir)?);
    let hub = Arc::new(
        ExecutorHub::new(Arc::new(StoreExecutorDirectory::new(store))).with_authority(authority),
    );
    hub.refresh_crls()
        .await
        .map_err(anyhow::Error::msg)
        .context("publishing the executor certificate revocation list")?;
    Ok(hub)
}

/// Attach online/offline recovery to the engine.
pub fn wire_engine_hooks(hub: &ExecutorHub, engine: Arc<Engine>) {
    let online_engine = engine.clone();
    let offline_engine = engine;
    hub.set_hooks(
        Some(Arc::new(move |device_id| {
            let engine = online_engine.clone();
            tokio::spawn(async move {
                if let Err(error) = engine.resume_device_tasks(device_id).await {
                    tracing::warn!(device = %device_id, error = %error, "device resume failed");
                }
            });
        })),
        Some(Arc::new(move |device_id| {
            let engine = offline_engine.clone();
            tokio::spawn(async move {
                if let Err(error) = engine.device_disconnected(device_id).await {
                    tracing::warn!(device = %device_id, error = %error, "device block failed");
                }
            });
        })),
    );
}
