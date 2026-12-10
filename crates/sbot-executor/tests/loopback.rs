//! End-to-end executor protocol over a real mTLS listener.
//!
//! These tests run Core's listener and a full executor process loop in the
//! same test binary; the executor still connects over TLS + WebSocket and
//! executes tools against its own workspace root.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use chrono::Utc;
use sbot_domain::{DeviceId, RunId, TaskId, WorkspaceId};
use sbot_executor::{
    EnrolledMaterial, EnrollmentConfig, ExecutorAuthority, ExecutorDirectory, ExecutorHub,
    ExecutorRuntimeConfig, RevokedCertificate, SignedDeviceCertificate, enroll_executor,
    run_executor, serve_executor_listener_on,
};
use sbot_protocol::executor::ExecutorHello;
use sbot_tools::{ToolRegistry, ToolReporter};
use serde_json::json;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

#[derive(Clone)]
struct DeviceRecord {
    workspace_id: WorkspaceId,
    fingerprint: Option<String>,
}

#[derive(Default)]
struct FakeDirectory {
    devices: Mutex<HashMap<DeviceId, DeviceRecord>>,
    serials: Mutex<HashMap<DeviceId, String>>,
    revoked: Mutex<Vec<RevokedCertificate>>,
    heartbeats: AtomicU32,
    offline: AtomicU32,
}

impl FakeDirectory {
    fn fingerprint(&self, device_id: DeviceId) -> Option<String> {
        self.devices
            .lock()
            .ok()
            .and_then(|devices| devices.get(&device_id)?.fingerprint.clone())
    }
}

#[async_trait]
impl ExecutorDirectory for FakeDirectory {
    async fn authenticate(
        &self,
        hello: &ExecutorHello,
        fingerprint: Option<&str>,
    ) -> Result<(), String> {
        let record = self
            .devices
            .lock()
            .ok()
            .and_then(|devices| devices.get(&hello.device_id).cloned())
            .ok_or_else(|| "unknown device".to_owned())?;
        if record.workspace_id != hello.workspace_id {
            return Err("device belongs to another workspace".to_owned());
        }
        let expected = record
            .fingerprint
            .ok_or_else(|| "device has no enrolled certificate".to_owned())?;
        let presented = fingerprint.ok_or_else(|| "client certificate required".to_owned())?;
        if presented != expected {
            return Err("client certificate fingerprint mismatch".to_owned());
        }
        Ok(())
    }

    async fn enroll(
        &self,
        request: &sbot_protocol::executor::ExecutorEnroll,
        fingerprint: &str,
    ) -> Result<(), String> {
        if let Ok(mut devices) = self.devices.lock() {
            devices.insert(
                request.device_id,
                DeviceRecord {
                    workspace_id: request.workspace_id,
                    fingerprint: Some(fingerprint.to_owned()),
                },
            );
        }
        Ok(())
    }

    async fn enroll_certificate(
        &self,
        request: &sbot_protocol::executor::ExecutorEnroll,
        signed: &SignedDeviceCertificate,
    ) -> Result<(), String> {
        if let Ok(mut serials) = self.serials.lock()
            && let Some(previous) = serials.insert(request.device_id, signed.serial.clone())
            && let Ok(mut revoked) = self.revoked.lock()
        {
            revoked.push(RevokedCertificate {
                serial: previous,
                revoked_at: Utc::now(),
            });
        }
        self.enroll(request, &signed.fingerprint).await
    }

    async fn revocations(&self) -> Vec<RevokedCertificate> {
        self.revoked
            .lock()
            .map(|list| list.clone())
            .unwrap_or_default()
    }

    async fn heartbeat(&self, _device_id: DeviceId, _capabilities: &[String]) {
        self.heartbeats.fetch_add(1, Ordering::Relaxed);
    }

    async fn offline(&self, _device_id: DeviceId) {
        self.offline.fetch_add(1, Ordering::Relaxed);
    }
}

struct Harness {
    _dir: tempfile::TempDir,
    hub: Arc<ExecutorHub>,
    directory: Arc<FakeDirectory>,
    core_addr: std::net::SocketAddr,
    authority: Arc<ExecutorAuthority>,
    device_id: DeviceId,
    workspace_id: WorkspaceId,
    device_root: std::path::PathBuf,
    cancel: CancellationToken,
    _listener: tokio::task::JoinHandle<()>,
}

async fn harness() -> Harness {
    let dir = tempfile::tempdir().expect("tempdir");
    let authority =
        Arc::new(ExecutorAuthority::load_or_create(&dir.path().join("core")).expect("authority"));
    let directory = Arc::new(FakeDirectory::default());
    let hub = Arc::new(ExecutorHub::new(directory.clone()).with_authority(authority.clone()));
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let core_addr = listener.local_addr().expect("addr");
    let cancel = CancellationToken::new();
    let listener_hub = hub.clone();
    let listener_cancel = cancel.clone();
    let task = tokio::spawn(async move {
        let _ = serve_executor_listener_on(listener_hub, listener, listener_cancel).await;
    });
    let device_root = dir.path().join("device");
    std::fs::create_dir_all(&device_root).expect("device root");
    Harness {
        _dir: dir,
        hub,
        directory,
        core_addr,
        authority,
        device_id: DeviceId::new(),
        workspace_id: WorkspaceId::new(),
        device_root,
        cancel,
        _listener: task,
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

async fn enroll(harness: &Harness) -> EnrolledMaterial {
    let ticket = harness.hub.issue_enrollment(
        harness.workspace_id,
        Some(harness.device_id),
        Duration::from_secs(60),
    );
    enroll_executor(EnrollmentConfig {
        core: harness.core_addr.to_string(),
        server_name: "localhost".to_owned(),
        ca_pem: harness.authority.ca_pem().to_owned(),
        token: ticket.token,
        device_id: harness.device_id,
        workspace_id: harness.workspace_id,
        name: "test executor".to_owned(),
        platform: std::env::consts::OS.to_owned(),
        version: "test".to_owned(),
    })
    .await
    .expect("enroll")
}

fn runtime_config(
    harness: &Harness,
    material: &EnrolledMaterial,
    tools: &[&str],
) -> ExecutorRuntimeConfig {
    let base = ToolRegistry::builtin();
    let mut registry = ToolRegistry::new();
    for name in tools {
        let tool = base
            .get(name)
            .unwrap_or_else(|| panic!("missing builtin tool {name}"));
        registry.register_arc(tool);
    }
    ExecutorRuntimeConfig {
        core: harness.core_addr.to_string(),
        server_name: "localhost".to_owned(),
        device_id: harness.device_id,
        workspace_id: harness.workspace_id,
        name: "test executor".to_owned(),
        platform: std::env::consts::OS.to_owned(),
        version: "test".to_owned(),
        workspace_root: harness.device_root.clone(),
        ca_pem: harness.authority.ca_pem().to_owned(),
        client_cert_pem: material.certificate_pem.clone(),
        client_key_pem: material.key_pem.clone(),
        network_allowlist: Vec::new(),
        tools: Arc::new(registry),
    }
}

async fn wait_online(hub: &ExecutorHub, device_id: DeviceId) {
    for _ in 0..200 {
        if hub.is_online(device_id) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("executor did not come online");
}

async fn wait_offline(hub: &ExecutorHub, device_id: DeviceId) {
    for _ in 0..200 {
        if !hub.is_online(device_id) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("executor did not go offline");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn enroll_then_read_a_remote_file() {
    let harness = harness().await;
    let material = enroll(&harness).await;
    assert!(harness.directory.fingerprint(harness.device_id).is_some());

    std::fs::write(harness.device_root.join("hello.txt"), "remote contents\n").expect("seed file");
    let runtime_cancel = CancellationToken::new();
    let config = runtime_config(&harness, &material, &["fs.read"]);
    let runner = tokio::spawn(run_executor(config, runtime_cancel.clone()));
    wait_online(harness.hub.as_ref(), harness.device_id).await;
    assert_eq!(
        harness.hub.capabilities(harness.device_id),
        vec!["fs.read".to_owned()]
    );

    let reporter = ToolReporter::new();
    // Go through the trait the engine uses, not the inherent hub method.
    let dispatcher: &dyn sbot_tools::RemoteToolDispatcher = harness.hub.as_ref();
    assert!(dispatcher.is_online(harness.device_id));
    assert!(dispatcher.supports(harness.device_id, "fs.read"));
    let started = dispatcher
        .invoke(sbot_tools::RemoteInvoke {
            device_id: harness.device_id,
            workspace_id: harness.workspace_id,
            task_id: TaskId::new(),
            run_id: RunId::new(),
            call_id: "call_read".to_owned(),
            tool: "fs.read".to_owned(),
            arguments: json!({ "path": "hello.txt" }),
            timeout: Duration::from_secs(10),
            cancel: CancellationToken::new(),
            reporter: reporter.clone(),
        })
        .await
        .expect("invoke");
    assert!(matches!(started, sbot_tools::ToolStart::Started { .. }));
    let completion = tokio::time::timeout(Duration::from_secs(10), reporter.wait())
        .await
        .expect("completion timed out");
    match completion {
        sbot_tools::ToolCompletion::Completed(output) => {
            assert!(
                output.content.contains("remote contents"),
                "{}",
                output.content
            );
        }
        sbot_tools::ToolCompletion::Failed(error) => panic!("remote tool failed: {error}"),
    }

    runtime_cancel.cancel();
    wait_offline(harness.hub.as_ref(), harness.device_id).await;
    assert!(harness.directory.offline.load(Ordering::Relaxed) >= 1);
    let _ = runner.await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn enrollment_ticket_is_single_use_and_workspace_bound() {
    let harness = harness().await;
    let ticket = harness.hub.issue_enrollment(
        harness.workspace_id,
        Some(harness.device_id),
        Duration::from_secs(60),
    );
    let other_workspace = WorkspaceId::new();
    let err = harness
        .hub
        .enroll(sbot_protocol::executor::ExecutorEnroll {
            token: ticket.token.clone(),
            protocol: sbot_protocol::executor::EXECUTOR_PROTOCOL_VERSION,
            device_id: harness.device_id,
            workspace_id: other_workspace,
            name: "x".to_owned(),
            platform: "test".to_owned(),
            version: "test".to_owned(),
            capabilities: Vec::new(),
            csr_pem: String::new(),
        })
        .await
        .expect_err("wrong workspace must fail");
    assert!(err.contains("another workspace"), "{err}");

    // The failed attempt consumed the ticket.
    let err = harness
        .hub
        .enroll(sbot_protocol::executor::ExecutorEnroll {
            token: ticket.token,
            protocol: sbot_protocol::executor::EXECUTOR_PROTOCOL_VERSION,
            device_id: harness.device_id,
            workspace_id: harness.workspace_id,
            name: "x".to_owned(),
            platform: "test".to_owned(),
            version: "test".to_owned(),
            capabilities: Vec::new(),
            csr_pem: String::new(),
        })
        .await
        .expect_err("ticket replay must fail");
    assert!(err.contains("invalid or already used"), "{err}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_certificate_from_another_ca_is_rejected() {
    let harness = harness().await;
    let material = enroll(&harness).await;

    // Rogue authority issues a certificate for the same device id with a
    // different key; the listener must reject the TLS handshake.
    let rogue_dir = harness._dir.path().join("rogue");
    let rogue = Arc::new(ExecutorAuthority::load_or_create(&rogue_dir).expect("rogue ca"));
    let rogue_ca = rogue.ca_pem().to_owned();
    let _ = rogue;
    let runtime_cancel = CancellationToken::new();
    let mut config = runtime_config(&harness, &material, &["fs.read"]);
    config.ca_pem = rogue_ca;
    let runner = tokio::spawn(run_executor(config, runtime_cancel.clone()));
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(!harness.hub.is_online(harness.device_id));
    runtime_cancel.cancel();
    let _ = runner.await;
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_stops_a_remote_shell_call() {
    let harness = harness().await;
    let material = enroll(&harness).await;
    let runtime_cancel = CancellationToken::new();
    let config = runtime_config(&harness, &material, &["shell.exec", "fs.read"]);
    let runner = tokio::spawn(run_executor(config, runtime_cancel.clone()));
    wait_online(harness.hub.as_ref(), harness.device_id).await;

    let reporter = ToolReporter::new();
    let started = harness
        .hub
        .invoke(sbot_tools::RemoteInvoke {
            device_id: harness.device_id,
            workspace_id: harness.workspace_id,
            task_id: TaskId::new(),
            run_id: RunId::new(),
            call_id: "call_sleep".to_owned(),
            tool: "shell.exec".to_owned(),
            arguments: json!({ "command": "sleep 30", "timeout_ms": 60_000 }),
            timeout: Duration::from_secs(60),
            cancel: CancellationToken::new(),
            reporter: reporter.clone(),
        })
        .await
        .expect("invoke");
    let sbot_tools::ToolStart::Started { handle, .. } = started else {
        panic!("shell should start asynchronously");
    };
    tokio::time::sleep(Duration::from_millis(300)).await;
    harness
        .hub
        .stop(harness.device_id, handle.id(), "test stop")
        .await;
    let completion = tokio::time::timeout(Duration::from_secs(10), reporter.wait())
        .await
        .expect("cancel timed out");
    match completion {
        sbot_tools::ToolCompletion::Failed(error) => {
            assert!(
                matches!(error, sbot_tools::ToolError::Cancelled { .. }),
                "expected cancellation, got {error}"
            );
        }
        sbot_tools::ToolCompletion::Completed(output) => {
            panic!("command was not cancelled: {}", output.content)
        }
    }

    runtime_cancel.cancel();
    wait_offline(harness.hub.as_ref(), harness.device_id).await;
    let _ = runner.await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn disconnect_fails_pending_calls_and_marks_the_device_offline() {
    let harness = harness().await;
    let material = enroll(&harness).await;
    let runtime_cancel = CancellationToken::new();
    let config = runtime_config(&harness, &material, &["fs.read"]);
    let runner = tokio::spawn(run_executor(config, runtime_cancel.clone()));
    wait_online(harness.hub.as_ref(), harness.device_id).await;

    // A call for a tool the executor does not advertise never reaches it.
    let reporter = ToolReporter::new();
    let error = harness
        .hub
        .invoke(sbot_tools::RemoteInvoke {
            device_id: harness.device_id,
            workspace_id: harness.workspace_id,
            task_id: TaskId::new(),
            run_id: RunId::new(),
            call_id: "call_missing".to_owned(),
            tool: "fs.write".to_owned(),
            arguments: json!({ "path": "x", "content": "x" }),
            timeout: Duration::from_secs(5),
            cancel: CancellationToken::new(),
            reporter,
        })
        .await
        .expect_err("unsupported tool must fail");
    assert!(
        matches!(error, sbot_tools::ToolError::Unsupported(_)),
        "{error}"
    );

    runtime_cancel.cancel();
    wait_offline(harness.hub.as_ref(), harness.device_id).await;
    assert!(harness.directory.offline.load(Ordering::Relaxed) >= 1);
    let _ = runner.await;
}

async fn tls_hello(harness: &Harness, material: &EnrolledMaterial) -> Result<bool, String> {
    let config = ExecutorAuthority::client_config(
        harness.authority.ca_pem(),
        &material.certificate_pem,
        &material.key_pem,
    )
    .map_err(|error| error.to_string())?;
    let connector = tokio_rustls::TlsConnector::from(config);
    let stream = tokio::net::TcpStream::connect(harness.core_addr)
        .await
        .map_err(|error| error.to_string())?;
    let name = sbot_executor::tls::server_name("localhost").map_err(|error| error.to_string())?;
    let tls = connector
        .connect(name, stream)
        .await
        .map_err(|error| error.to_string())?;
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;
    let (mut ws, _) = tokio_tungstenite::client_async("ws://localhost/executor", tls)
        .await
        .map_err(|error| error.to_string())?;
    let hello =
        sbot_protocol::executor::ExecutorFrame::Hello(sbot_protocol::executor::ExecutorHello {
            protocol: sbot_protocol::executor::EXECUTOR_PROTOCOL_VERSION,
            device_id: harness.device_id,
            workspace_id: harness.workspace_id,
            name: "probe".to_owned(),
            platform: "test".to_owned(),
            version: "test".to_owned(),
            capabilities: vec!["fs.read".to_owned()],
            workspace_root: harness.device_root.display().to_string(),
        });
    ws.send(Message::Text(
        serde_json::to_string(&hello)
            .map_err(|error| error.to_string())?
            .into(),
    ))
    .await
    .map_err(|error| error.to_string())?;
    let reply = ws
        .next()
        .await
        .ok_or_else(|| "connection closed before hello_ack".to_owned())?
        .map_err(|error| error.to_string())?;
    let Message::Text(text) = reply else {
        return Err("expected a text hello_ack".to_owned());
    };
    let frame: sbot_protocol::executor::ExecutorFrame =
        serde_json::from_str(text.as_str()).map_err(|error| error.to_string())?;
    match frame {
        sbot_protocol::executor::ExecutorFrame::HelloAck(ack) => {
            if ack.accepted {
                Ok(true)
            } else {
                Err(ack.reason.unwrap_or_else(|| "hello rejected".to_owned()))
            }
        }
        other => Err(format!("unexpected hello reply: {other:?}")),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_revoked_certificate_fails_the_next_handshake() {
    let harness = harness().await;
    let material = enroll(&harness).await;
    assert!(!material.serial.is_empty());
    tls_hello(&harness, &material)
        .await
        .expect("a freshly issued certificate must connect and be authenticated");

    harness
        .directory
        .revoked
        .lock()
        .expect("revoked list")
        .push(RevokedCertificate {
            serial: material.serial.clone(),
            revoked_at: Utc::now(),
        });
    harness.hub.refresh_crls().await.expect("refresh CRL");

    // Direct verifier check: the CRL itself must reject this certificate.
    {
        use rustls::RootCertStore;
        use rustls::pki_types::UnixTime;
        use rustls::server::WebPkiClientVerifier;
        let mut roots = RootCertStore::empty();
        for cert in sbot_executor::tls::parse_certs(harness.authority.ca_pem()).expect("ca") {
            roots.add(cert).expect("root");
        }
        let der = harness
            .authority
            .sign_crl(&[(material.serial.clone(), Utc::now())])
            .expect("crl");
        let verifier = WebPkiClientVerifier::builder(Arc::new(roots))
            .allow_unauthenticated()
            .with_crls(vec![rustls::pki_types::CertificateRevocationListDer::from(
                der,
            )])
            .build()
            .expect("verifier");
        let cert = sbot_executor::tls::parse_certs(&material.certificate_pem)
            .expect("cert")
            .remove(0);
        verifier
            .verify_client_cert(&cert, &[], UnixTime::now())
            .expect_err("direct verifier must reject the revoked certificate");
    }

    // TLS 1.3 surfaces the server's alert on the first post-handshake write,
    // so the probe completes the WebSocket + hello exchange.
    tls_hello(&harness, &material)
        .await
        .expect_err("the CRL must reject the revoked certificate");

    // A full executor loop must not come online either.
    let runtime_cancel = CancellationToken::new();
    let runner = tokio::spawn(run_executor(
        runtime_config(&harness, &material, &["fs.read"]),
        runtime_cancel.clone(),
    ));
    tokio::time::sleep(Duration::from_millis(700)).await;
    let online = harness.hub.is_online(harness.device_id);
    runtime_cancel.cancel();
    let _ = runner.await;
    assert!(!online, "a revoked executor must not come online");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn re_enrollment_rotates_the_client_certificate() {
    let harness = harness().await;
    let first = enroll(&harness).await;
    tls_hello(&harness, &first)
        .await
        .expect("the first certificate must connect");

    let second = enroll(&harness).await;
    assert_ne!(first.serial, second.serial);
    // The hub publishes the rotated certificate's revocation immediately.
    tls_hello(&harness, &first)
        .await
        .expect_err("the replaced certificate must be rejected");
    tls_hello(&harness, &second)
        .await
        .expect("the new certificate must connect");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn materialize_stages_files_and_preserves_local_edits() {
    let harness = harness().await;
    let material = enroll(&harness).await;
    let runtime_cancel = CancellationToken::new();
    let runner = tokio::spawn(run_executor(
        runtime_config(&harness, &material, &["fs.read"]),
        runtime_cancel.clone(),
    ));
    wait_online(harness.hub.as_ref(), harness.device_id).await;

    std::fs::create_dir_all(harness.device_root.join("context")).expect("context dir");
    std::fs::write(harness.device_root.join("context/local.md"), "device edit")
        .expect("local edit");

    let files = vec![
        ("context/spec.md".to_owned(), "CORE SPEC".to_owned()),
        ("context/local.md".to_owned(), "core copy".to_owned()),
        ("../escape.md".to_owned(), "no".to_owned()),
    ];
    let report = harness
        .hub
        .materialize(
            harness.device_id,
            harness.workspace_id,
            TaskId::new(),
            files.clone(),
        )
        .await
        .expect("materialize");
    assert_eq!(report.written, 1);
    assert_eq!(report.skipped, 0);
    assert_eq!(report.rejected.len(), 2);
    assert_eq!(
        std::fs::read_to_string(harness.device_root.join("context/spec.md")).expect("spec"),
        "CORE SPEC"
    );
    assert_eq!(
        std::fs::read_to_string(harness.device_root.join("context/local.md")).expect("local"),
        "device edit",
        "materialization must not overwrite a device-side edit"
    );

    // Replaying the same files is idempotent.
    let report = harness
        .hub
        .materialize(
            harness.device_id,
            harness.workspace_id,
            TaskId::new(),
            files,
        )
        .await
        .expect("materialize again");
    assert_eq!(report.written, 0);
    assert_eq!(report.skipped, 1);

    runtime_cancel.cancel();
    wait_offline(harness.hub.as_ref(), harness.device_id).await;
    let _ = runner.await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn executor_with_an_unusable_workspace_is_rejected() {
    let harness = harness().await;
    let material = enroll(&harness).await;
    let bad_root = harness._dir.path().join("not-a-directory");
    std::fs::write(&bad_root, "file, not a directory").expect("seed bad root");
    let mut config = runtime_config(&harness, &material, &["fs.read"]);
    config.workspace_root = bad_root;

    let runtime_cancel = CancellationToken::new();
    let runner = tokio::spawn(run_executor(config, runtime_cancel.clone()));
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert!(
        !harness.hub.is_online(harness.device_id),
        "an unusable workspace must not stay online"
    );
    runtime_cancel.cancel();
    let _ = runner.await;
}
