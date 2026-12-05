//! Executor certificate persistence: issuance, rotation and revocation.

use sbot_domain::{
    Device, DeviceCertificate, DeviceCertificateId, DeviceId, DeviceStatus, WorkspaceId, now,
};
use sbot_store::Store;

async fn setup() -> (Store, WorkspaceId, DeviceId) {
    let store = Store::open_in_memory().expect("store");
    let workspace = store
        .get_or_create_default_workspace()
        .await
        .expect("workspace");
    let device = Device {
        id: DeviceId::new(),
        workspace_id: workspace.id,
        name: "edge".to_owned(),
        platform: "linux".to_owned(),
        public_key: String::new(),
        capabilities: vec!["fs.read".to_owned()],
        status: DeviceStatus::Offline,
        last_seen_at: None,
        max_concurrent_tasks: 1,
        max_daily_tasks: 0,
    };
    let device = store.upsert_enrolled_device(device).await.expect("device");
    (store, workspace.id, device.id)
}

fn certificate(
    workspace: WorkspaceId,
    device: DeviceId,
    serial: &str,
    issued_at: chrono::DateTime<chrono::Utc>,
) -> DeviceCertificate {
    DeviceCertificate {
        id: DeviceCertificateId::new(),
        device_id: device,
        workspace_id: workspace,
        serial: serial.to_owned(),
        fingerprint: format!("fingerprint-{serial}"),
        certificate_pem: format!(
            "-----BEGIN CERTIFICATE-----\n{serial}\n-----END CERTIFICATE-----"
        ),
        issued_at,
        expires_at: issued_at + chrono::Duration::days(365),
        revoked_at: None,
    }
}

#[tokio::test]
async fn rotation_revokes_the_previous_certificate() {
    let (store, workspace, device) = setup().await;
    let issued = now();
    let first = store
        .insert_device_certificate(certificate(workspace, device, "aa", issued))
        .await
        .expect("first");
    let second = store
        .insert_device_certificate(certificate(
            workspace,
            device,
            "bb",
            issued + chrono::Duration::seconds(1),
        ))
        .await
        .expect("second");

    let certificates = store
        .list_device_certificates(device, 10)
        .await
        .expect("certificates");
    assert_eq!(certificates.len(), 2);
    assert_eq!(certificates[0].id, second.id);
    assert!(certificates[0].revoked_at.is_none());
    let replaced = certificates
        .iter()
        .find(|cert| cert.id == first.id)
        .expect("first certificate");
    assert!(replaced.revoked_at.is_some());

    let revoked = store.list_revoked_certificates().await.expect("revoked");
    assert_eq!(revoked.len(), 1);
    assert_eq!(revoked[0].serial, "aa");
}

#[tokio::test]
async fn revoking_a_device_lists_every_active_certificate() {
    let (store, workspace, device) = setup().await;
    let issued = now();
    store
        .insert_device_certificate(certificate(workspace, device, "aa", issued))
        .await
        .expect("first");
    let second = store
        .insert_device_certificate(certificate(
            workspace,
            device,
            "bb",
            issued + chrono::Duration::seconds(1),
        ))
        .await
        .expect("second");

    let updated = store
        .revoke_device_certificates(device, issued + chrono::Duration::seconds(2))
        .await
        .expect("revoke");
    assert_eq!(updated, 1);
    let revoked = store.list_revoked_certificates().await.expect("revoked");
    assert_eq!(revoked.len(), 2);
    assert!(revoked.iter().any(|entry| entry.serial == second.serial));

    // Idempotent: a second pass has nothing left to revoke.
    assert_eq!(
        store
            .revoke_device_certificates(device, issued)
            .await
            .expect("revoke again"),
        0
    );
}
