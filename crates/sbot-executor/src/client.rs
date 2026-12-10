//! Executor process runtime: connect to Core, serve tool invocations locally.
//!
//! The executor is stateless with respect to Core: it owns only a tool
//! registry and a workspace root. All policy, approvals and task state remain
//! on Core; this process runs the concrete side effect and reports back.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use rcgen::{CertificateParams, DnType, ExtendedKeyUsagePurpose, KeyPair, KeyUsagePurpose};
use sbot_domain::{DeviceId, WorkspaceId};
use sbot_protocol::executor::{
    EXECUTOR_PROTOCOL_VERSION, ExecutorCompleted, ExecutorEnroll, ExecutorEnrolled, ExecutorFailed,
    ExecutorFrame, ExecutorHeartbeat, ExecutorHello, ExecutorInvoke, ExecutorMaterialize,
    ExecutorMaterialized, ExecutorToolError, ExecutorToolOutput, ExecutorWorkspacePrepared,
};
use sbot_tools::{ToolContext, ToolError, ToolRegistry, ToolReporter, ToolStart};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio_rustls::TlsConnector;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_util::sync::CancellationToken;

use crate::ExecutorError;
use crate::hub::{from_tool_error, from_tool_output};
use crate::tls::{ExecutorAuthority, server_name as tls_server_name};

/// Everything needed to run one executor process.
#[derive(Clone)]
pub struct ExecutorRuntimeConfig {
    /// `host:port` of the Core executor listener.
    pub core: String,
    /// TLS server name; the generated Core certificate covers `localhost`.
    pub server_name: String,
    pub device_id: DeviceId,
    pub workspace_id: WorkspaceId,
    pub name: String,
    pub platform: String,
    pub version: String,
    pub workspace_root: PathBuf,
    pub ca_pem: String,
    pub client_cert_pem: String,
    pub client_key_pem: String,
    /// Optional HTTP egress allowlist applied by the remote tool context.
    pub network_allowlist: Vec<String>,
    pub tools: Arc<ToolRegistry>,
}

/// Inputs for one-time device enrollment.
#[derive(Clone)]
pub struct EnrollmentConfig {
    pub core: String,
    pub server_name: String,
    pub ca_pem: String,
    pub token: String,
    pub device_id: DeviceId,
    pub workspace_id: WorkspaceId,
    pub name: String,
    pub platform: String,
    pub version: String,
}

/// Material returned by enrollment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnrolledMaterial {
    pub certificate_pem: String,
    pub key_pem: String,
    pub ca_pem: String,
    pub expires_at: i64,
    pub serial: String,
}

const HEARTBEAT_SECS: u64 = 10;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_BACKOFF: Duration = Duration::from_secs(30);

/// Run until `cancel` fires, reconnecting with exponential backoff.
pub async fn run_executor(
    config: ExecutorRuntimeConfig,
    cancel: CancellationToken,
) -> Result<(), ExecutorError> {
    let client = ExecutorAuthority::client_config(
        &config.ca_pem,
        &config.client_cert_pem,
        &config.client_key_pem,
    )?;
    let mut backoff = Duration::from_secs(1);
    loop {
        if cancel.is_cancelled() {
            return Ok(());
        }
        match run_once(&config, client.clone(), cancel.clone()).await {
            Ok(()) => {
                backoff = Duration::from_secs(1);
                tracing::info!("executor session closed cleanly; reconnecting");
            }
            Err(ExecutorError::Auth(reason)) => {
                return Err(ExecutorError::Auth(reason));
            }
            Err(error) => {
                tracing::warn!(error = %error, "executor connection failed");
            }
        }
        tokio::select! {
            _ = cancel.cancelled() => return Ok(()),
            _ = tokio::time::sleep(backoff) => {}
        }
        backoff = (backoff * 2).min(MAX_BACKOFF);
    }
}

async fn run_once(
    config: &ExecutorRuntimeConfig,
    client: Arc<rustls::ClientConfig>,
    cancel: CancellationToken,
) -> Result<(), ExecutorError> {
    let mut ws = connect_websocket(&config.core, &config.server_name, client).await?;
    let hello = ExecutorFrame::Hello(ExecutorHello {
        protocol: EXECUTOR_PROTOCOL_VERSION,
        device_id: config.device_id,
        workspace_id: config.workspace_id,
        name: config.name.clone(),
        platform: config.platform.clone(),
        version: config.version.clone(),
        capabilities: config
            .tools
            .names()
            .into_iter()
            .map(str::to_owned)
            .collect(),
        workspace_root: config.workspace_root.display().to_string(),
    });
    send_frame(&mut ws, &hello).await?;
    let ack = tokio::time::timeout(CONNECT_TIMEOUT, next_frame(&mut ws))
        .await
        .map_err(|_| ExecutorError::Protocol("hello ack timed out".to_owned()))??
        .ok_or_else(|| ExecutorError::Protocol("connection closed during hello".to_owned()))?;
    match ack {
        ExecutorFrame::HelloAck(ack) if ack.accepted => {
            tracing::info!(
                device = %config.device_id,
                session = %ack.session_id,
                "executor session accepted"
            );
        }
        ExecutorFrame::HelloAck(ack) => {
            return Err(ExecutorError::Auth(
                ack.reason
                    .unwrap_or_else(|| "core rejected hello".to_owned()),
            ));
        }
        other => {
            return Err(ExecutorError::Protocol(format!(
                "expected hello_ack, got {:?}",
                std::mem::discriminant(&other)
            )));
        }
    }

    let (mut sink, mut stream) = ws.split();
    let (outbound, mut outbound_rx) = mpsc::channel::<ExecutorFrame>(64);
    let writer = tokio::spawn(async move {
        while let Some(frame) = outbound_rx.recv().await {
            let Ok(text) = serde_json::to_string(&frame) else {
                continue;
            };
            if sink.send(Message::Text(text.into())).await.is_err() {
                break;
            }
        }
    });

    let session_cancel = CancellationToken::new();
    let calls: Arc<Mutex<HashMap<String, CancellationToken>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let heartbeat = tokio::spawn(heartbeat_loop(
        outbound.clone(),
        session_cancel.clone(),
        cancel.clone(),
    ));

    let result = loop {
        tokio::select! {
            _ = cancel.cancelled() => break Ok(()),
            _ = session_cancel.cancelled() => break Ok(()),
            next = stream.next() => {
                let Some(message) = next else { break Ok(()); };
                let message = match message {
                    Ok(message) => message,
                    Err(error) => break Err(ExecutorError::WebSocket(error)),
                };
                match message {
                    Message::Text(text) => {
                        let frame: ExecutorFrame = match serde_json::from_str(text.as_str()) {
                            Ok(frame) => frame,
                            Err(error) => {
                                tracing::warn!(error = %error, "core sent an invalid frame");
                                continue;
                            }
                        };
                        match frame {
                            ExecutorFrame::Invoke(request) => {
                                spawn_call(
                                    Arc::clone(&config.tools),
                                    config.workspace_root.clone(),
                                    Arc::new(config.network_allowlist.clone()),
                                    request,
                                    outbound.clone(),
                                    Arc::clone(&calls),
                                );
                            }
                            ExecutorFrame::Cancel(cancel_frame) => {
                                if let Some(token) = calls
                                    .lock()
                                    .ok()
                                    .and_then(|calls| calls.get(&cancel_frame.call_id).cloned())
                                {
                                    token.cancel();
                                }
                            }
                            ExecutorFrame::PrepareWorkspace(_) => {
                                let root = config.workspace_root.clone();
                                let prepared = tokio::task::spawn_blocking(move || {
                                    prepare_workspace(&root)
                                })
                                .await
                                .unwrap_or_else(|error| Err(format!("prepare task: {error}")));
                                let frame = match prepared {
                                    Ok(workspace_root) => {
                                        ExecutorFrame::WorkspacePrepared(ExecutorWorkspacePrepared {
                                            workspace_root,
                                            writable: true,
                                        })
                                    }
                                    Err(error) => {
                                        ExecutorFrame::Fatal(
                                            sbot_protocol::executor::ExecutorFatal {
                                                code: "workspace_unusable".to_owned(),
                                                message: error,
                                            },
                                        )
                                    }
                                };
                                let _ = outbound.send(frame).await;
                            }
                            ExecutorFrame::Materialize(request) => {
                                let root = config.workspace_root.clone();
                                let outbound = outbound.clone();
                                tokio::spawn(async move {
                                    let result = materialize_files(&root, request).await;
                                    let _ = outbound.send(ExecutorFrame::Materialized(result)).await;
                                });
                            }
                            ExecutorFrame::HeartbeatAck(_) => {}
                            ExecutorFrame::Fatal(fatal) => {
                                tracing::error!(
                                    code = %fatal.code,
                                    "core closed the executor session: {}", fatal.message
                                );
                                break Ok(());
                            }
                            _ => {}
                        }
                    }
                    Message::Close(_) => break Ok(()),
                    _ => {}
                }
            }
        }
    };
    session_cancel.cancel();
    if let Ok(calls) = calls.lock() {
        for token in calls.values() {
            token.cancel();
        }
    }
    heartbeat.abort();
    writer.abort();
    result
}

fn spawn_call(
    tools: Arc<ToolRegistry>,
    workspace_root: PathBuf,
    network_allowlist: Arc<Vec<String>>,
    request: ExecutorInvoke,
    outbound: mpsc::Sender<ExecutorFrame>,
    calls: Arc<Mutex<HashMap<String, CancellationToken>>>,
) {
    let call_id = request.call_id.clone();
    let cancel = CancellationToken::new();
    if let Ok(mut calls) = calls.lock() {
        calls.insert(call_id.clone(), cancel.clone());
    }
    tokio::spawn(async move {
        let result = execute_remote_call(
            tools.as_ref(),
            workspace_root,
            &network_allowlist,
            &request,
            cancel,
        )
        .await;
        let frame = match result {
            Ok(output) => ExecutorFrame::Completed(ExecutorCompleted {
                call_id: call_id.clone(),
                output,
            }),
            Err(error) => ExecutorFrame::Failed(ExecutorFailed {
                call_id: call_id.clone(),
                error,
            }),
        };
        let _ = outbound.send(frame).await;
        if let Ok(mut calls) = calls.lock() {
            calls.remove(&call_id);
        }
    });
}

async fn execute_remote_call(
    tools: &ToolRegistry,
    workspace_root: PathBuf,
    network_allowlist: &[String],
    request: &ExecutorInvoke,
    cancel: CancellationToken,
) -> Result<ExecutorToolOutput, ExecutorToolError> {
    let reporter = ToolReporter::new();
    let ctx = ToolContext::builder(workspace_root)
        .workspace_id(request.workspace_id)
        .task_id(request.task_id)
        .run_id(request.run_id)
        .cancel(cancel.clone())
        .timeout(Duration::from_millis(request.timeout_ms))
        .network_allowlist(network_allowlist.iter().cloned())
        .reporter(reporter.clone())
        .build()
        .map_err(|error| from_tool_error(&error))?;
    let started = tools
        .start(&request.tool, ctx, request.arguments.clone())
        .await
        .map_err(|error| from_tool_error(&error))?;
    match started {
        ToolStart::Completed(output) => Ok(from_tool_output(output)),
        ToolStart::Started { handle, .. } => {
            tokio::select! {
                _ = cancel.cancelled() => {
                    handle.cancel();
                    Err(ExecutorToolError {
                        kind: "cancelled".to_owned(),
                        message: format!("tool {} was cancelled", request.tool),
                        code: ToolError::Cancelled { tool: request.tool.clone() }.code(),
                    })
                }
                completion = reporter.wait() => match completion {
                    sbot_tools::ToolCompletion::Completed(output) => Ok(from_tool_output(output)),
                    sbot_tools::ToolCompletion::Failed(error) => Err(from_tool_error(&error)),
                }
            }
        }
    }
}

/// Ensure the configured root exists and is writable. The request payload is
/// advisory: the executor always prepares its own configured root.
fn prepare_workspace(root: &std::path::Path) -> Result<String, String> {
    std::fs::create_dir_all(root)
        .map_err(|error| format!("creating {}: {error}", root.display()))?;
    let canonical = root
        .canonicalize()
        .map_err(|error| format!("resolving {}: {error}", root.display()))?;
    let probe = canonical.join(format!(".sbot-write-probe-{}", std::process::id()));
    std::fs::write(&probe, b"ok")
        .map_err(|error| format!("writing {}: {error}", canonical.display()))?;
    let _ = std::fs::remove_file(&probe);
    Ok(canonical.display().to_string())
}

/// Stage context files under the workspace root.
///
/// Absolute paths, `..` components and symlink-like escapes are rejected. An
/// existing file is left untouched unless its bytes already match, so a
/// device-side edit is never silently overwritten by Core's copy.
async fn materialize_files(
    root: &std::path::Path,
    request: ExecutorMaterialize,
) -> ExecutorMaterialized {
    use std::path::Component;
    let mut written = 0u64;
    let mut skipped = 0u64;
    let mut rejected = Vec::new();
    let mut total = 0usize;
    for file in request.files {
        let relative = match !file.path.is_empty()
            && std::path::Path::new(&file.path)
                .components()
                .all(|component| matches!(component, Component::Normal(_) | Component::CurDir))
        {
            true => file.path.clone(),
            false => {
                rejected.push(file.path);
                continue;
            }
        };
        total = total.saturating_add(file.content.len());
        if total > 8 * 1024 * 1024 || file.content.len() > 256 * 1024 {
            rejected.push(relative);
            continue;
        }
        let destination = root.join(&relative);
        match tokio::fs::read(&destination).await {
            Ok(existing) if existing == file.content.as_bytes() => {
                skipped += 1;
                continue;
            }
            Ok(_) => {
                rejected.push(relative);
                continue;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => {
                rejected.push(relative);
                continue;
            }
        }
        if let Some(parent) = destination.parent()
            && tokio::fs::create_dir_all(parent).await.is_err()
        {
            rejected.push(relative);
            continue;
        }
        match tokio::fs::write(&destination, file.content.as_bytes()).await {
            Ok(()) => written += 1,
            Err(_) => rejected.push(relative),
        }
    }
    ExecutorMaterialized {
        request_id: request.request_id,
        written,
        skipped,
        rejected,
    }
}

async fn heartbeat_loop(
    outbound: mpsc::Sender<ExecutorFrame>,
    session_cancel: CancellationToken,
    outer_cancel: CancellationToken,
) {
    let mut seq = 0u64;
    loop {
        tokio::select! {
            _ = session_cancel.cancelled() => return,
            _ = outer_cancel.cancelled() => return,
            _ = tokio::time::sleep(Duration::from_secs(HEARTBEAT_SECS)) => {
                seq = seq.wrapping_add(1);
                let frame = ExecutorFrame::Heartbeat(ExecutorHeartbeat {
                    seq,
                    capabilities: None,
                    active_calls: None,
                });
                if outbound.send(frame).await.is_err() {
                    session_cancel.cancel();
                    return;
                }
            }
        }
    }
}

/// Perform one-time enrollment: generate a key + CSR, exchange the ticket for
/// a signed client certificate, and return the material.
pub async fn enroll_executor(config: EnrollmentConfig) -> Result<EnrolledMaterial, ExecutorError> {
    let key = KeyPair::generate()
        .map_err(|error| ExecutorError::Protocol(format!("key generation failed: {error}")))?;
    let mut params = CertificateParams::new(vec![
        config.device_id.to_string(),
        config.workspace_id.to_string(),
    ])
    .map_err(|error| ExecutorError::Protocol(format!("CSR subject: {error}")))?;
    params.distinguished_name.push(
        DnType::CommonName,
        format!("sbot-executor-{}", config.device_id),
    );
    params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    params
        .extended_key_usages
        .push(ExtendedKeyUsagePurpose::ClientAuth);
    let request = params
        .serialize_request(&key)
        .map_err(|error| ExecutorError::Protocol(format!("CSR signing: {error}")))?;
    let csr_pem = request
        .pem()
        .map_err(|error| ExecutorError::Protocol(format!("CSR encoding: {error}")))?;
    let key_pem = key.serialize_pem();

    let client = ExecutorAuthority::enrollment_client_config(&config.ca_pem)?;
    let mut ws = connect_websocket(&config.core, &config.server_name, client).await?;
    send_frame(
        &mut ws,
        &ExecutorFrame::Enroll(ExecutorEnroll {
            token: config.token,
            protocol: EXECUTOR_PROTOCOL_VERSION,
            device_id: config.device_id,
            workspace_id: config.workspace_id,
            name: config.name,
            platform: config.platform,
            version: config.version,
            capabilities: Vec::new(),
            csr_pem,
        }),
    )
    .await?;
    let reply = tokio::time::timeout(CONNECT_TIMEOUT, next_frame(&mut ws))
        .await
        .map_err(|_| ExecutorError::Protocol("enrollment timed out".to_owned()))??
        .ok_or_else(|| ExecutorError::Protocol("connection closed during enrollment".to_owned()))?;
    match reply {
        ExecutorFrame::Enrolled(ExecutorEnrolled {
            certificate_pem,
            ca_pem,
            expires_at,
            serial,
            ..
        }) => Ok(EnrolledMaterial {
            certificate_pem,
            key_pem,
            ca_pem,
            expires_at,
            serial,
        }),
        ExecutorFrame::Fatal(fatal) => Err(ExecutorError::Auth(fatal.message)),
        _ => Err(ExecutorError::Protocol(
            "unexpected enrollment reply".to_owned(),
        )),
    }
}

async fn connect_websocket(
    core: &str,
    server_name: &str,
    client: Arc<rustls::ClientConfig>,
) -> Result<WebSocketStream<tokio_rustls::client::TlsStream<TcpStream>>, ExecutorError> {
    let address = tokio::net::lookup_host(core)
        .await?
        .next()
        .ok_or_else(|| ExecutorError::Unreachable(format!("cannot resolve {core}")))?;
    let stream = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(address))
        .await
        .map_err(|_| ExecutorError::Unreachable(format!("connect to {address} timed out")))??;
    let _ = stream.set_nodelay(true);
    let connector = TlsConnector::from(client);
    let tls = tokio::time::timeout(
        CONNECT_TIMEOUT,
        connector.connect(tls_server_name(server_name)?, stream),
    )
    .await
    .map_err(|_| ExecutorError::Unreachable("TLS handshake timed out".to_owned()))??;
    let url = format!("ws://{core}/executor");
    let (ws, _) = tokio_tungstenite::client_async(url, tls).await?;
    Ok(ws)
}

async fn next_frame<S>(ws: &mut WebSocketStream<S>) -> Result<Option<ExecutorFrame>, ExecutorError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    loop {
        let Some(message) = ws.next().await else {
            return Ok(None);
        };
        match message? {
            Message::Text(text) => {
                let frame = serde_json::from_str(text.as_str()).map_err(|error| {
                    ExecutorError::Protocol(format!("invalid core frame: {error}"))
                })?;
                return Ok(Some(frame));
            }
            Message::Close(_) => return Ok(None),
            Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => continue,
            Message::Binary(_) => {
                return Err(ExecutorError::Protocol(
                    "binary frames are not part of the executor protocol".to_owned(),
                ));
            }
        }
    }
}

async fn send_frame<S>(
    ws: &mut WebSocketStream<S>,
    frame: &ExecutorFrame,
) -> Result<(), ExecutorError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let text =
        serde_json::to_string(frame).map_err(|error| ExecutorError::Protocol(error.to_string()))?;
    ws.send(Message::Text(text.into())).await?;
    Ok(())
}
