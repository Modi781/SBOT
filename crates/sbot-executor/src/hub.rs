//! Core-side executor sessions and remote tool dispatch.
//!
//! One [`DeviceSession`] exists per connected executor process. Device-bound
//! tasks route tool calls through this hub; a disconnected device leaves the
//! session registry, fails every in-flight call and notifies the directory so
//! tasks can be blocked until the executor reconnects.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rustls::pki_types::CertificateRevocationListDer;
use sbot_domain::{DeviceId, RunId, TaskId, WorkspaceId};
use sbot_protocol::executor::{
    EXECUTOR_PROTOCOL_VERSION, ExecutorCancel, ExecutorCompleted, ExecutorEnroll, ExecutorEnrolled,
    ExecutorFailed, ExecutorFrame, ExecutorHello, ExecutorInvoke, ExecutorMaterialize,
    ExecutorMaterialized, ExecutorMaterializedFile, ExecutorProgress, ExecutorToolError,
    ExecutorToolOutput,
};
use sbot_tools::{
    RemoteInvoke, RemoteMaterialization, RemoteToolDispatcher, ToolContext, ToolError, ToolHandle,
    ToolOutput, ToolReporter, ToolStart,
};
use sha2::{Digest, Sha256};
use tokio::sync::{RwLock, mpsc, oneshot};
use tokio_rustls::TlsAcceptor;
use tokio_util::sync::CancellationToken;

/// Grace added to the executor-side timeout before Core fails a call itself.
const REMOTE_TIMEOUT_GRACE: Duration = Duration::from_secs(10);
/// Default lifetime of a one-time enrollment ticket.
pub const ENROLLMENT_TICKET_TTL: Duration = Duration::from_secs(15 * 60);

/// Persistence/authorization boundary used by the hub.
#[async_trait]
pub trait ExecutorDirectory: Send + Sync {
    /// Verify a hello. `fingerprint` is the SHA-256 of the presented client
    /// certificate, or `None` when the listener allows unauthenticated peers.
    async fn authenticate(
        &self,
        hello: &ExecutorHello,
        fingerprint: Option<&str>,
    ) -> Result<(), String>;

    /// Persist a completed enrollment (device row + certificate fingerprint).
    async fn enroll(&self, request: &ExecutorEnroll, fingerprint: &str) -> Result<(), String>;

    /// Persist a completed enrollment including the issued certificate.
    ///
    /// The default keeps simple directories compile-compatible; the store
    /// implementation overrides it to retain serial and expiry for CRLs.
    async fn enroll_certificate(
        &self,
        request: &ExecutorEnroll,
        signed: &crate::tls::SignedDeviceCertificate,
    ) -> Result<(), String> {
        self.enroll(request, &signed.fingerprint).await
    }

    /// Certificates that must appear in the next CRL.
    async fn revocations(&self) -> Vec<RevokedCertificate> {
        Vec::new()
    }

    /// Heartbeat: mark the device online and refresh capabilities.
    async fn heartbeat(&self, device_id: DeviceId, capabilities: &[String]);

    /// The session ended: mark the device offline.
    async fn offline(&self, device_id: DeviceId);
}

/// One revoked certificate entry used to sign the executor CRL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevokedCertificate {
    pub serial: String,
    pub revoked_at: DateTime<Utc>,
}

/// Ticket returned to an operator/CLI that authorizes one enrollment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnrollmentTicketIssued {
    pub token: String,
    pub workspace_id: WorkspaceId,
    pub device_id: Option<DeviceId>,
    pub expires_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
struct EnrollmentTicket {
    workspace_id: WorkspaceId,
    device_id: Option<DeviceId>,
    expires_at: DateTime<Utc>,
}

type Hook = Arc<dyn Fn(DeviceId) + Send + Sync>;

#[derive(Default)]
struct HubHooks {
    online: Option<Hook>,
    offline: Option<Hook>,
}

/// One remote tool call awaiting a completion frame.
struct PendingCall {
    reporter: ToolReporter,
    done: CancellationToken,
}

/// A connected executor.
pub struct DeviceSession {
    session_id: String,
    device_id: DeviceId,
    workspace_id: WorkspaceId,
    capabilities: BTreeSet<String>,
    outbound: mpsc::Sender<ExecutorFrame>,
    pending: Mutex<HashMap<String, PendingCall>>,
    /// Materialize requests awaiting the executor's acknowledgement.
    materialize_pending: Mutex<HashMap<String, oneshot::Sender<ExecutorMaterialized>>>,
    close: CancellationToken,
    connected_at: DateTime<Utc>,
}

impl DeviceSession {
    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    pub fn device_id(&self) -> DeviceId {
        self.device_id
    }

    pub fn workspace_id(&self) -> WorkspaceId {
        self.workspace_id
    }

    pub fn supports(&self, tool: &str) -> bool {
        self.capabilities.contains(tool)
    }

    pub fn capabilities(&self) -> Vec<String> {
        self.capabilities.iter().cloned().collect()
    }

    pub fn connected_at(&self) -> DateTime<Utc> {
        self.connected_at
    }

    /// Token cancelled when Core replaces or releases this session.
    pub fn closed(&self) -> CancellationToken {
        self.close.clone()
    }

    async fn send(&self, frame: ExecutorFrame) -> Result<(), ToolError> {
        self.outbound.send(frame).await.map_err(|_| {
            ToolError::Internal(format!(
                "executor session {} is no longer writable",
                self.session_id
            ))
        })
    }

    fn complete(&self, call_id: &str, result: Result<ToolOutput, ToolError>) {
        let pending = self
            .pending
            .lock()
            .ok()
            .and_then(|mut pending| pending.remove(call_id));
        if let Some(pending) = pending {
            pending.done.cancel();
            match result {
                Ok(output) => pending.reporter.completed(output),
                Err(error) => pending.reporter.failed(error),
            }
        }
    }

    fn progress(&self, call_id: &str, message: &str, percent: Option<f32>) {
        tracing::debug!(
            device = %self.device_id,
            call_id,
            percent = percent.unwrap_or_default(),
            "remote tool progress: {message}"
        );
    }

    fn fail_all(&self, reason: &str) {
        let drained: Vec<(String, PendingCall)> = self
            .pending
            .lock()
            .map(|mut pending| pending.drain().collect())
            .unwrap_or_default();
        for (call_id, pending) in drained {
            pending.done.cancel();
            pending.reporter.failed(ToolError::Internal(format!(
                "executor session closed before {call_id} completed: {reason}"
            )));
        }
        // Dropping the senders wakes materialize callers with a closed channel.
        if let Ok(mut pending) = self.materialize_pending.lock() {
            pending.clear();
        }
    }
}

/// Registry of connected executors plus enrollment ticket issuance.
pub struct ExecutorHub {
    directory: Arc<dyn ExecutorDirectory>,
    authority: Option<Arc<crate::tls::ExecutorAuthority>>,
    sessions: Mutex<HashMap<DeviceId, Arc<DeviceSession>>>,
    tickets: Mutex<HashMap<String, EnrollmentTicket>>,
    hooks: Mutex<HubHooks>,
    /// Current TLS acceptor; replaced when the CRL changes.
    acceptor: RwLock<Option<TlsAcceptor>>,
}

impl std::fmt::Debug for ExecutorHub {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExecutorHub")
            .field("online", &self.online_devices().len())
            .finish_non_exhaustive()
    }
}

impl ExecutorHub {
    pub fn new(directory: Arc<dyn ExecutorDirectory>) -> Self {
        Self {
            directory,
            authority: None,
            sessions: Mutex::new(HashMap::new()),
            tickets: Mutex::new(HashMap::new()),
            hooks: Mutex::new(HubHooks::default()),
            acceptor: RwLock::new(None),
        }
    }

    /// Attach the PKI used for device enrollment.
    pub fn with_authority(mut self, authority: Arc<crate::tls::ExecutorAuthority>) -> Self {
        self.authority = Some(authority);
        self
    }

    /// Register connection lifecycle hooks. Hooks are best-effort; they must
    /// not block (spawn a task when they need async work).
    pub fn set_hooks(&self, online: Option<Hook>, offline: Option<Hook>) {
        if let Ok(mut hooks) = self.hooks.lock() {
            hooks.online = online;
            hooks.offline = offline;
        }
    }

    /// TLS acceptor for new executor connections.
    ///
    /// The first call builds the configuration; [`Self::refresh_crls`] swaps
    /// it after a revocation so existing sessions stay untouched while new
    /// handshakes reject the revoked certificate.
    pub async fn tls_acceptor(&self) -> Result<TlsAcceptor, String> {
        if let Some(acceptor) = self.acceptor.read().await.clone() {
            return Ok(acceptor);
        }
        let Some(authority) = &self.authority else {
            return Err("executor PKI is not configured".to_owned());
        };
        let config = authority.server_config().map_err(|err| err.to_string())?;
        let acceptor = TlsAcceptor::from(config);
        *self.acceptor.write().await = Some(acceptor.clone());
        Ok(acceptor)
    }

    /// Rebuild the TLS verifier from the directory's revocation list.
    ///
    /// The CA signs a fresh CRL and the acceptor is replaced; connections
    /// already established keep running (their sessions are closed explicitly
    /// by [`Self::revoke_device`]).
    pub async fn refresh_crls(&self) -> Result<(), String> {
        let Some(authority) = &self.authority else {
            return Ok(());
        };
        let revoked = self.directory.revocations().await;
        let pairs: Vec<(String, DateTime<Utc>)> = revoked
            .iter()
            .map(|entry| (entry.serial.clone(), entry.revoked_at))
            .collect();
        let der = authority.sign_crl(&pairs).map_err(|err| err.to_string())?;
        let crl = CertificateRevocationListDer::from(der);
        let config = authority
            .server_config_with_crls(&[crl])
            .map_err(|err| err.to_string())?;
        *self.acceptor.write().await = Some(TlsAcceptor::from(config));
        tracing::info!(revoked = revoked.len(), "executor CRL refreshed");
        Ok(())
    }

    /// Online devices, sorted for deterministic diagnostics.
    pub fn online_devices(&self) -> Vec<DeviceId> {
        let mut devices: Vec<DeviceId> = self
            .sessions
            .lock()
            .map(|sessions| sessions.keys().copied().collect())
            .unwrap_or_default();
        devices.sort();
        devices
    }

    pub fn is_online(&self, device_id: DeviceId) -> bool {
        self.sessions
            .lock()
            .map(|sessions| sessions.contains_key(&device_id))
            .unwrap_or(false)
    }

    pub fn session(&self, device_id: DeviceId) -> Option<Arc<DeviceSession>> {
        self.sessions
            .lock()
            .ok()
            .and_then(|sessions| sessions.get(&device_id).cloned())
    }

    pub fn capabilities(&self, device_id: DeviceId) -> Vec<String> {
        self.session(device_id)
            .map(|session| session.capabilities())
            .unwrap_or_default()
    }

    /// CA certificate PEM handed to executors during enrollment.
    pub fn ca_pem(&self) -> Option<&str> {
        self.authority.as_ref().map(|authority| authority.ca_pem())
    }

    /// CA certificate fingerprint for out-of-band verification.
    pub fn ca_fingerprint(&self) -> Option<String> {
        self.authority
            .as_ref()
            .map(|authority| authority.ca_fingerprint())
    }

    /// Connected sessions, sorted by device id.
    pub fn sessions(&self) -> Vec<Arc<DeviceSession>> {
        let mut sessions: Vec<Arc<DeviceSession>> = self
            .sessions
            .lock()
            .map(|sessions| sessions.values().cloned().collect())
            .unwrap_or_default();
        sessions.sort_by_key(|session| session.device_id);
        sessions
    }

    /// Connect (or replace) a device session.
    pub async fn connect(
        &self,
        hello: ExecutorHello,
        fingerprint: Option<&str>,
        outbound: mpsc::Sender<ExecutorFrame>,
    ) -> Result<Arc<DeviceSession>, String> {
        if hello.protocol != EXECUTOR_PROTOCOL_VERSION {
            return Err(format!(
                "unsupported executor protocol {} (core speaks {})",
                hello.protocol, EXECUTOR_PROTOCOL_VERSION
            ));
        }
        self.directory.authenticate(&hello, fingerprint).await?;

        let session = Arc::new(DeviceSession {
            session_id: format!("exec_{}", ulid::Ulid::new()),
            device_id: hello.device_id,
            workspace_id: hello.workspace_id,
            capabilities: hello.capabilities.iter().cloned().collect(),
            outbound,
            pending: Mutex::new(HashMap::new()),
            materialize_pending: Mutex::new(HashMap::new()),
            close: CancellationToken::new(),
            connected_at: Utc::now(),
        });

        let replaced = self
            .sessions
            .lock()
            .ok()
            .and_then(|mut sessions| sessions.insert(hello.device_id, session.clone()));
        if let Some(replaced) = replaced
            && replaced.session_id != session.session_id
        {
            replaced.close.cancel();
            replaced.fail_all("device reconnected");
        }

        self.directory
            .heartbeat(hello.device_id, &session.capabilities())
            .await;
        let hook = self
            .hooks
            .lock()
            .ok()
            .and_then(|hooks| hooks.online.clone());
        if let Some(hook) = hook {
            hook(hello.device_id);
        }
        tracing::info!(
            device = %hello.device_id,
            workspace = %hello.workspace_id,
            session = %session.session_id,
            capabilities = hello.capabilities.len(),
            "executor connected"
        );
        Ok(session)
    }

    /// Remove a session if it is still the current one.
    pub async fn disconnect(&self, session_id: &str, device_id: DeviceId) {
        let removed = self.sessions.lock().ok().and_then(|mut sessions| {
            let current = sessions.get(&device_id)?;
            if current.session_id != session_id {
                return None;
            }
            sessions.remove(&device_id)
        });
        let Some(session) = removed else {
            return;
        };
        session.close.cancel();
        session.fail_all("device disconnected");
        self.directory.offline(device_id).await;
        let hook = self
            .hooks
            .lock()
            .ok()
            .and_then(|hooks| hooks.offline.clone());
        if let Some(hook) = hook {
            hook(device_id);
        }
        tracing::info!(
            device = %device_id,
            session = %session.session_id,
            connected_secs = (Utc::now() - session.connected_at).num_seconds(),
            "executor disconnected"
        );
    }

    /// Revoke a device immediately: drop its session and fail in-flight calls.
    /// The caller is responsible for persisting `DeviceStatus::Revoked`.
    pub async fn revoke_device(&self, device_id: DeviceId) {
        let removed = self
            .sessions
            .lock()
            .ok()
            .and_then(|mut sessions| sessions.remove(&device_id));
        let Some(session) = removed else {
            return;
        };
        session.close.cancel();
        session.fail_all("device revoked");
        self.directory.offline(device_id).await;
        let hook = self
            .hooks
            .lock()
            .ok()
            .and_then(|hooks| hooks.offline.clone());
        if let Some(hook) = hook {
            hook(device_id);
        }
        // Publish the revocation for future handshakes. A CRL failure is not
        // fatal: the device row is already revoked and `authenticate` checks it.
        if let Err(error) = self.refresh_crls().await {
            tracing::warn!(device = %device_id, error = %error, "executor CRL refresh failed");
        }
        tracing::info!(device = %device_id, "executor session revoked");
    }

    /// Handle a heartbeat from the executor.
    pub async fn heartbeat(
        &self,
        session_id: &str,
        device_id: DeviceId,
        capabilities: Option<&[String]>,
    ) {
        let session = self.session(device_id);
        let Some(session) = session else {
            return;
        };
        if session.session_id() != session_id {
            return;
        }
        let capabilities = capabilities
            .map(|values| values.to_vec())
            .unwrap_or_else(|| session.capabilities());
        self.directory.heartbeat(device_id, &capabilities).await;
    }

    /// Dispatch one tool invocation to a connected executor.
    ///
    /// Returns `Started` immediately: completion is delivered through
    /// `request.reporter`, matching the local asynchronous tool contract.
    pub async fn invoke(&self, request: RemoteInvoke) -> Result<ToolStart, ToolError> {
        let RemoteInvoke {
            device_id,
            workspace_id,
            task_id,
            run_id,
            call_id,
            tool,
            arguments,
            timeout,
            cancel,
            reporter,
        } = request;
        let session = self.session(device_id).ok_or_else(|| {
            ToolError::Internal(format!("device {device_id} has no connected executor"))
        })?;
        if !session.supports(&tool) {
            return Err(ToolError::Unsupported(format!(
                "executor {device_id} does not provide {tool}"
            )));
        }
        let remote_call_id = format!("{task_id}:{call_id}");
        let done = CancellationToken::new();
        {
            let Ok(mut pending) = session.pending.lock() else {
                return Err(ToolError::Internal(
                    "executor session state is poisoned".to_owned(),
                ));
            };
            if pending.contains_key(&remote_call_id) {
                return Err(ToolError::Internal(format!(
                    "duplicate remote call id {remote_call_id}"
                )));
            }
            pending.insert(
                remote_call_id.clone(),
                PendingCall {
                    reporter,
                    done: done.clone(),
                },
            );
        }

        let timeout_ms = u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX);
        let frame = ExecutorFrame::Invoke(ExecutorInvoke {
            call_id: remote_call_id.clone(),
            workspace_id,
            task_id,
            run_id,
            tool: tool.clone(),
            arguments,
            timeout_ms,
        });
        if let Err(error) = session.send(frame).await {
            session.complete(&remote_call_id, Err(ToolError::Internal(error.to_string())));
            return Err(error);
        }

        // Mirror cooperative cancellation to the executor; `done` stops the
        // watcher once the call settles.
        {
            let session = session.clone();
            let remote_call_id = remote_call_id.clone();
            let watcher_done = done.clone();
            let watcher_cancel = cancel.clone();
            tokio::spawn(async move {
                tokio::select! {
                    _ = watcher_done.cancelled() => {}
                    _ = watcher_cancel.cancelled() => {
                        let _ = session
                            .send(ExecutorFrame::Cancel(ExecutorCancel {
                                call_id: remote_call_id,
                                reason: Some("cancelled by core".to_owned()),
                            }))
                            .await;
                    }
                }
            });
        }

        // Core-side deadline so a wedged executor cannot pin a run forever.
        {
            let session = session.clone();
            let remote_call_id = remote_call_id.clone();
            let watcher_done = done.clone();
            let tool_name = tool;
            tokio::spawn(async move {
                tokio::select! {
                    _ = watcher_done.cancelled() => {}
                    _ = tokio::time::sleep(timeout.saturating_add(REMOTE_TIMEOUT_GRACE)) => {
                        // Stop the device-side effect too; a wedged executor
                        // must not keep running after Core stops waiting.
                        let _ = session
                            .send(ExecutorFrame::Cancel(ExecutorCancel {
                                call_id: remote_call_id.clone(),
                                reason: Some("core timeout".to_owned()),
                            }))
                            .await;
                        session.complete(
                            &remote_call_id,
                            Err(ToolError::Timeout {
                                tool: tool_name,
                                timeout_ms,
                            }),
                        );
                    }
                }
            });
        }

        Ok(ToolStart::Started {
            handle: ToolHandle::new(remote_call_id, cancel),
            eta_ms: 0,
        })
    }

    /// Ask the executor to cancel a call. Local accounting stays with the
    /// engine; this only delivers the request.
    pub async fn stop(&self, device_id: DeviceId, remote_call_id: &str, reason: &str) {
        let Some(session) = self.session(device_id) else {
            return;
        };
        let _ = session
            .send(ExecutorFrame::Cancel(ExecutorCancel {
                call_id: remote_call_id.to_owned(),
                reason: Some(reason.to_owned()),
            }))
            .await;
    }

    /// Stage Core-side context files in the executor workspace.
    ///
    /// The request is capped so a context pack cannot turn into a bulk file
    /// copy over the control channel; the executor separately refuses paths
    /// that escape its root or overwrite a different local file.
    pub async fn materialize(
        &self,
        device_id: DeviceId,
        workspace_id: WorkspaceId,
        task_id: TaskId,
        files: Vec<(String, String)>,
    ) -> Result<RemoteMaterialization, ToolError> {
        if files.is_empty() {
            return Ok(RemoteMaterialization::default());
        }
        if files.len() > 128 {
            return Err(ToolError::invalid(
                "workspace.materialize",
                "at most 128 files may be staged per task",
            ));
        }
        let total_bytes: usize = files.iter().map(|(_, content)| content.len()).sum();
        if total_bytes > 8 * 1024 * 1024 {
            return Err(ToolError::invalid(
                "workspace.materialize",
                "materialized files exceed the 8 MiB budget",
            ));
        }
        let Some(session) = self.session(device_id) else {
            return Err(ToolError::Internal(format!(
                "device {device_id} has no connected executor"
            )));
        };
        if session.workspace_id != workspace_id {
            return Err(ToolError::Internal(format!(
                "executor {device_id} belongs to another workspace"
            )));
        }
        let request_id = format!("mat_{}", ulid::Ulid::new());
        let (tx, rx) = oneshot::channel();
        {
            let mut pending = session
                .materialize_pending
                .lock()
                .map_err(|_| ToolError::Internal("materialize state is poisoned".to_owned()))?;
            pending.insert(request_id.clone(), tx);
        }
        let frame = ExecutorFrame::Materialize(ExecutorMaterialize {
            request_id: request_id.clone(),
            workspace_id,
            task_id,
            files: files
                .into_iter()
                .map(|(path, content)| ExecutorMaterializedFile { path, content })
                .collect(),
        });
        if let Err(error) = session.send(frame).await {
            if let Ok(mut pending) = session.materialize_pending.lock() {
                pending.remove(&request_id);
            }
            return Err(error);
        }
        let result = tokio::time::timeout(Duration::from_secs(30), rx).await;
        if result.is_err()
            && let Ok(mut pending) = session.materialize_pending.lock()
        {
            pending.remove(&request_id);
        }
        let completed = result
            .map_err(|_| ToolError::Internal("workspace materialization timed out".to_owned()))?
            .map_err(|_| {
                ToolError::Internal("executor session closed during materialization".to_owned())
            })?;
        Ok(RemoteMaterialization {
            written: completed.written as usize,
            skipped: completed.skipped as usize,
            rejected: completed.rejected,
        })
    }

    /// Deliver a completion frame to the waiting reporter.
    pub fn complete(&self, device_id: DeviceId, frame: ExecutorCompleted) {
        if let Some(session) = self.session(device_id) {
            session.complete(&frame.call_id, Ok(to_tool_output(frame.output)));
        }
    }

    pub fn fail(&self, device_id: DeviceId, frame: ExecutorFailed) {
        if let Some(session) = self.session(device_id) {
            session.complete(&frame.call_id, Err(to_tool_error(&frame.error)));
        }
    }

    pub fn progress(&self, device_id: DeviceId, frame: ExecutorProgress) {
        if let Some(session) = self.session(device_id) {
            session.progress(&frame.call_id, &frame.message, frame.percent);
        }
    }

    /// Issue a single-use enrollment ticket.
    pub fn issue_enrollment(
        &self,
        workspace_id: WorkspaceId,
        device_id: Option<DeviceId>,
        ttl: Duration,
    ) -> EnrollmentTicketIssued {
        use base64::Engine as _;
        let token =
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>());
        let expires_at =
            Utc::now() + chrono::Duration::from_std(ttl).unwrap_or(chrono::Duration::minutes(15));
        if let Ok(mut tickets) = self.tickets.lock() {
            let now = Utc::now();
            tickets.retain(|_, ticket| ticket.expires_at > now);
            tickets.insert(
                token_hash(&token),
                EnrollmentTicket {
                    workspace_id,
                    device_id,
                    expires_at,
                },
            );
        }
        EnrollmentTicketIssued {
            token,
            workspace_id,
            device_id,
            expires_at,
        }
    }

    /// Sign a CSR and register the device. The ticket is consumed even when
    /// signing fails, so a failed attempt cannot be replayed.
    pub async fn enroll(&self, request: ExecutorEnroll) -> Result<ExecutorEnrolled, String> {
        let Some(authority) = &self.authority else {
            return Err("executor enrollment is not configured".to_owned());
        };
        if request.protocol != EXECUTOR_PROTOCOL_VERSION {
            return Err(format!(
                "unsupported executor protocol {}",
                request.protocol
            ));
        }
        let ticket = {
            let mut tickets = self
                .tickets
                .lock()
                .map_err(|_| "enrollment state is poisoned".to_owned())?;
            tickets
                .remove(&token_hash(&request.token))
                .ok_or_else(|| "enrollment ticket is invalid or already used".to_owned())?
        };
        if ticket.expires_at <= Utc::now() {
            return Err("enrollment ticket expired".to_owned());
        }
        if ticket.workspace_id != request.workspace_id {
            return Err("enrollment ticket belongs to another workspace".to_owned());
        }
        if let Some(expected) = ticket.device_id
            && expected != request.device_id
        {
            return Err("enrollment ticket is bound to another device".to_owned());
        }
        let signed = authority
            .sign_device_csr(
                &request.csr_pem,
                request.device_id,
                request.workspace_id,
                crate::tls::DEVICE_CERT_DAYS,
            )
            .map_err(|err| err.to_string())?;
        self.directory
            .enroll_certificate(&request, &signed)
            .await
            .map_err(|err| format!("device registration failed: {err}"))?;
        // Re-enrollment rotates the key: publish the previous certificate in
        // the CRL immediately so it cannot be used for a new session.
        if let Err(error) = self.refresh_crls().await {
            tracing::warn!(device = %request.device_id, error = %error, "CRL refresh after enrollment failed");
        }
        tracing::info!(
            device = %request.device_id,
            workspace = %request.workspace_id,
            "executor enrolled"
        );
        Ok(ExecutorEnrolled {
            device_id: request.device_id,
            certificate_pem: signed.certificate_pem,
            ca_pem: authority.ca_pem().to_owned(),
            expires_at: signed.expires_at.timestamp(),
            serial: signed.serial,
        })
    }
}

fn token_hash(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

fn to_tool_output(output: ExecutorToolOutput) -> ToolOutput {
    ToolOutput {
        content: output.content,
        metadata: output.metadata,
        affected: output.affected,
        preview: output.preview,
        reversible: output.reversible,
        compensator: output.compensator,
        cost_micros: output.cost_micros,
    }
}

/// Rebuild a typed [`ToolError`] from the executor's stable kind.
pub fn to_tool_error(error: &ExecutorToolError) -> ToolError {
    match error.kind.as_str() {
        "unknown_tool" => ToolError::UnknownTool(error.message.clone()),
        "invalid_arguments" => ToolError::InvalidArguments {
            tool: String::new(),
            message: error.message.clone(),
        },
        "path_outside_workspace" => ToolError::PathOutsideWorkspace {
            path: error.message.clone(),
        },
        "not_found" => ToolError::NotFound(error.message.clone()),
        "permission_denied" => ToolError::PermissionDenied(error.message.clone()),
        "unsupported" => ToolError::Unsupported(error.message.clone()),
        "cancelled" => ToolError::Cancelled {
            tool: String::new(),
        },
        "timeout" => ToolError::Timeout {
            tool: String::new(),
            timeout_ms: 0,
        },
        "http" => ToolError::Http(error.message.clone()),
        "spawn" => ToolError::Spawn(error.message.clone()),
        "io" => ToolError::Internal(format!("io error: {}", error.message)),
        _ => ToolError::Internal(error.message.clone()),
    }
}

/// Convert a local [`ToolError`] into its wire form.
pub fn from_tool_error(error: &ToolError) -> ExecutorToolError {
    let kind = match error {
        ToolError::UnknownTool(_) => "unknown_tool",
        ToolError::InvalidArguments { .. } => "invalid_arguments",
        ToolError::PathOutsideWorkspace { .. } => "path_outside_workspace",
        ToolError::NotFound(_) => "not_found",
        ToolError::PermissionDenied(_) => "permission_denied",
        ToolError::Unsupported(_) => "unsupported",
        ToolError::Timeout { .. } => "timeout",
        ToolError::Cancelled { .. } => "cancelled",
        ToolError::Http(_) => "http",
        ToolError::Spawn(_) => "spawn",
        ToolError::Io { .. } => "io",
        ToolError::Internal(_) => "internal",
    };
    ExecutorToolError {
        kind: kind.to_owned(),
        message: error.to_string(),
        code: error.code(),
    }
}

/// Convert a local [`ToolOutput`] into its wire form.
pub fn from_tool_output(output: ToolOutput) -> ExecutorToolOutput {
    ExecutorToolOutput {
        content: output.content,
        metadata: output.metadata,
        affected: output.affected,
        preview: output.preview,
        reversible: output.reversible,
        compensator: output.compensator,
        cost_micros: output.cost_micros,
    }
}

impl DeviceSession {
    /// Handle a frame received from this executor.
    pub(crate) async fn handle_frame(&self, hub: &ExecutorHub, frame: ExecutorFrame) {
        match frame {
            ExecutorFrame::Heartbeat(heartbeat) => {
                hub.heartbeat(
                    &self.session_id,
                    self.device_id,
                    heartbeat.capabilities.as_deref(),
                )
                .await;
            }
            ExecutorFrame::Progress(progress) => {
                hub.progress(self.device_id, progress);
            }
            ExecutorFrame::Completed(completed) => {
                hub.complete(self.device_id, completed);
            }
            ExecutorFrame::Failed(failed) => {
                hub.fail(self.device_id, failed);
            }
            ExecutorFrame::Materialized(result) => {
                let sender = self
                    .materialize_pending
                    .lock()
                    .ok()
                    .and_then(|mut pending| pending.remove(&result.request_id));
                if let Some(sender) = sender {
                    let _ = sender.send(result);
                }
            }
            ExecutorFrame::Invoke(_) | ExecutorFrame::Cancel(_) => {
                tracing::warn!(
                    device = %self.device_id,
                    "executor sent an invoke/cancel frame; ignored"
                );
            }
            ExecutorFrame::Fatal(fatal) => {
                tracing::warn!(
                    device = %self.device_id,
                    code = %fatal.code,
                    "executor fatal: {}", fatal.message
                );
                self.close.cancel();
            }
            _ => {}
        }
    }
}

/// Build a [`ToolContext`] for a remote call. Kept in the hub so the server
/// and tests construct identical contexts.
pub fn remote_tool_context(
    workspace_root: impl Into<std::path::PathBuf>,
    workspace_id: WorkspaceId,
    task_id: TaskId,
    run_id: RunId,
    timeout: Duration,
    cancel: CancellationToken,
    reporter: ToolReporter,
) -> Result<ToolContext, ToolError> {
    ToolContext::builder(workspace_root)
        .workspace_id(workspace_id)
        .task_id(task_id)
        .run_id(run_id)
        .timeout(timeout)
        .cancel(cancel)
        .reporter(reporter)
        .build()
}

#[async_trait]
impl RemoteToolDispatcher for ExecutorHub {
    fn is_online(&self, device_id: DeviceId) -> bool {
        ExecutorHub::is_online(self, device_id)
    }

    fn supports(&self, device_id: DeviceId, tool: &str) -> bool {
        self.session(device_id)
            .map(|session| session.supports(tool))
            .unwrap_or(false)
    }

    async fn invoke(&self, request: RemoteInvoke) -> Result<ToolStart, ToolError> {
        ExecutorHub::invoke(self, request).await
    }

    async fn stop(&self, device_id: DeviceId, handle_id: &str, reason: &str) {
        ExecutorHub::stop(self, device_id, handle_id, reason).await;
    }

    async fn materialize(
        &self,
        device_id: DeviceId,
        workspace_id: WorkspaceId,
        task_id: TaskId,
        files: Vec<(String, String)>,
    ) -> Result<RemoteMaterialization, ToolError> {
        ExecutorHub::materialize(self, device_id, workspace_id, task_id, files).await
    }
}
