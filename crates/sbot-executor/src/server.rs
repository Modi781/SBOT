//! Executor listener: dedicated TLS WebSocket endpoint for device sessions.
//!
//! Deliberately separate from the main web listener. The TLS layer verifies a
//! client certificate when one is presented; unauthenticated connections are
//! still accepted at the TLS layer so the enrollment frame can bootstrap a
//! device, but they may only redeem a one-time ticket.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use sbot_protocol::executor::{
    EXECUTOR_PROTOCOL_VERSION, ExecutorFatal, ExecutorFrame, ExecutorHello, ExecutorHelloAck,
    ExecutorPrepareWorkspace,
};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_rustls::TlsAcceptor;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_util::sync::CancellationToken;

use crate::ExecutorError;
use crate::hub::ExecutorHub;
use crate::tls::fingerprint_der;

/// Maximum inbound frame/message size; remote file reads are base64.
const MAX_MESSAGE_BYTES: usize = 64 * 1024 * 1024;
const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(15);
const HEARTBEAT_SECS: u64 = 10;

type TlsWebSocket = WebSocketStream<tokio_rustls::server::TlsStream<TcpStream>>;

/// Serve the executor endpoint until `cancel` fires.
pub async fn serve_executor_listener(
    hub: Arc<ExecutorHub>,
    bind: SocketAddr,
    cancel: CancellationToken,
) -> Result<(), ExecutorError> {
    let listener = TcpListener::bind(bind).await?;
    serve_executor_listener_on(hub, listener, cancel).await
}

/// Serve on an already-bound listener; useful when the caller needs the
/// ephemeral port (tests, service managers).
pub async fn serve_executor_listener_on(
    hub: Arc<ExecutorHub>,
    listener: TcpListener,
    cancel: CancellationToken,
) -> Result<(), ExecutorError> {
    let bind = listener.local_addr()?;
    tracing::info!(%bind, "executor listener ready (mTLS)");
    loop {
        tokio::select! {
            _ = cancel.cancelled() => return Ok(()),
            accepted = listener.accept() => {
                let (stream, peer) = match accepted {
                    Ok(accepted) => accepted,
                    Err(error) => {
                        tracing::warn!(error = %error, "executor listener accept failed");
                        continue;
                    }
                };
                let hub = hub.clone();
                // The acceptor is rebuilt after a CRL change; read it per
                // connection so new handshakes see the current revocation list.
                let tls = match hub.tls_acceptor().await {
                    Ok(tls) => tls,
                    Err(error) => {
                        tracing::error!(error = %error, "executor TLS is not configured");
                        continue;
                    }
                };
                let cancel = cancel.clone();
                tokio::spawn(async move {
                    if let Err(error) = handle_connection(hub, tls, stream, peer, cancel).await {
                        tracing::debug!(peer = %peer, error = %error, "executor connection ended");
                    }
                });
            }
        }
    }
}

async fn handle_connection(
    hub: Arc<ExecutorHub>,
    acceptor: TlsAcceptor,
    stream: TcpStream,
    peer: SocketAddr,
    cancel: CancellationToken,
) -> Result<(), ExecutorError> {
    let _ = stream.set_nodelay(true);
    let tls = tokio::time::timeout(HANDSHAKE_TIMEOUT, acceptor.accept(stream))
        .await
        .map_err(|_| ExecutorError::Protocol("TLS handshake timed out".to_owned()))??;
    let fingerprint = tls
        .get_ref()
        .1
        .peer_certificates()
        .and_then(|certs| certs.first())
        .map(|cert| fingerprint_der(cert.as_ref()));

    let mut config = WebSocketConfig::default();
    config.max_message_size = Some(MAX_MESSAGE_BYTES);
    config.max_frame_size = Some(MAX_FRAME_BYTES);
    let mut ws = tokio_tungstenite::accept_async_with_config(tls, Some(config)).await?;

    let first = tokio::time::timeout(HANDSHAKE_TIMEOUT, next_frame(&mut ws))
        .await
        .map_err(|_| ExecutorError::Protocol("executor handshake timed out".to_owned()))??;
    let Some(first) = first else {
        return Ok(());
    };
    let frame = parse_frame(&first)?;

    match frame {
        ExecutorFrame::Enroll(request) => {
            let reply = match hub.enroll(request).await {
                Ok(enrolled) => ExecutorFrame::Enrolled(enrolled),
                Err(reason) => {
                    tracing::warn!(peer = %peer, "executor enrollment rejected: {reason}");
                    ExecutorFrame::Fatal(ExecutorFatal {
                        code: "enrollment_rejected".to_owned(),
                        message: reason,
                    })
                }
            };
            send_frame(&mut ws, &reply).await?;
            let _ = ws.close(None).await;
            Ok(())
        }
        ExecutorFrame::Hello(hello) => {
            let (tx, rx) = mpsc::channel(64);
            let (accepted, session_id, reason) =
                match hub.connect(hello.clone(), fingerprint.as_deref(), tx).await {
                    Ok(session) => (true, session.session_id().to_owned(), None),
                    Err(reason) => (false, String::new(), Some(reason)),
                };
            let hello_ack = ExecutorHelloAck {
                accepted,
                session_id,
                protocol: EXECUTOR_PROTOCOL_VERSION,
                heartbeat_secs: HEARTBEAT_SECS,
                reason,
            };
            send_frame(&mut ws, &ExecutorFrame::HelloAck(hello_ack)).await?;
            if !accepted {
                let _ = ws.close(None).await;
                return Ok(());
            }
            if let Err(reason) = prepare_workspace(&mut ws, &hello).await {
                tracing::warn!(
                    device = %hello.device_id,
                    "executor workspace is not usable: {reason}"
                );
                let _ = send_frame(
                    &mut ws,
                    &ExecutorFrame::Fatal(ExecutorFatal {
                        code: "workspace_unusable".to_owned(),
                        message: reason,
                    }),
                )
                .await;
                let _ = ws.close(None).await;
                if let Some(session) = hub.session(hello.device_id) {
                    hub.disconnect(session.session_id(), hello.device_id).await;
                }
                return Ok(());
            }
            run_session(hub, hello, ws, rx, cancel).await;
            Ok(())
        }
        other => {
            let _ = send_frame(
                &mut ws,
                &ExecutorFrame::Fatal(ExecutorFatal {
                    code: "unexpected_frame".to_owned(),
                    message: format!("expected enroll/hello, got {:?}", frame_name(&other)),
                }),
            )
            .await;
            let _ = ws.close(None).await;
            Ok(())
        }
    }
}

async fn run_session(
    hub: Arc<ExecutorHub>,
    hello: ExecutorHello,
    ws: TlsWebSocket,
    outbound: mpsc::Receiver<ExecutorFrame>,
    cancel: CancellationToken,
) {
    let session = match hub.session(hello.device_id) {
        Some(session) => session,
        None => return,
    };
    let (mut sink, mut stream) = ws.split();
    let writer = tokio::spawn(async move {
        let mut outbound = outbound;
        while let Some(frame) = outbound.recv().await {
            let Ok(text) = serde_json::to_string(&frame) else {
                continue;
            };
            if sink.send(Message::Text(text.into())).await.is_err() {
                break;
            }
        }
    });

    let idle = Duration::from_secs(HEARTBEAT_SECS.saturating_mul(3));
    let closed = session.closed();
    loop {
        tokio::select! {
            _ = cancel.cancelled() => break,
            _ = closed.cancelled() => break,
            next = tokio::time::timeout(idle, stream.next()) => {
                let next = match next {
                    Ok(next) => next,
                    Err(_) => {
                        tracing::warn!(
                            device = %hello.device_id,
                            "executor heartbeat timed out"
                        );
                        break;
                    }
                };
                let Some(message) = next else { break; };
                let message = match message {
                    Ok(message) => message,
                    Err(error) => {
                        tracing::debug!(
                            device = %hello.device_id,
                            error = %error,
                            "executor stream error"
                        );
                        break;
                    }
                };
                match message {
                    Message::Text(text) => match serde_json::from_str::<ExecutorFrame>(&text) {
                        Ok(frame) => session.handle_frame(&hub, frame).await,
                        Err(error) => {
                            tracing::warn!(
                                device = %hello.device_id,
                                error = %error,
                                "executor sent an unparseable frame"
                            );
                        }
                    },
                    Message::Close(_) => break,
                    Message::Binary(_) => {
                        tracing::warn!(
                            device = %hello.device_id,
                            "executor sent a binary frame; ignored"
                        );
                    }
                    _ => {}
                }
            }
        }
    }
    writer.abort();
    hub.disconnect(session.session_id(), hello.device_id).await;
}

async fn prepare_workspace(ws: &mut TlsWebSocket, hello: &ExecutorHello) -> Result<(), String> {
    send_frame(
        ws,
        &ExecutorFrame::PrepareWorkspace(ExecutorPrepareWorkspace {
            workspace_root: hello.workspace_root.clone(),
        }),
    )
    .await
    .map_err(|error| error.to_string())?;
    let reply = tokio::time::timeout(HANDSHAKE_TIMEOUT, next_frame(ws))
        .await
        .map_err(|_| "workspace preparation timed out".to_owned())?
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "connection closed during workspace preparation".to_owned())?;
    let frame = parse_frame(&reply).map_err(|error| error.to_string())?;
    match frame {
        ExecutorFrame::WorkspacePrepared(prepared) if prepared.writable => Ok(()),
        ExecutorFrame::WorkspacePrepared(prepared) => Err(format!(
            "executor workspace {} is not writable",
            prepared.workspace_root
        )),
        ExecutorFrame::Fatal(fatal) => Err(fatal.message),
        _ => Err("unexpected workspace preparation reply".to_owned()),
    }
}

async fn next_frame(ws: &mut TlsWebSocket) -> Result<Option<Message>, ExecutorError> {
    loop {
        let Some(message) = ws.next().await else {
            return Ok(None);
        };
        let message = message?;
        match message {
            Message::Text(_) | Message::Close(_) => return Ok(Some(message)),
            Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => continue,
            Message::Binary(_) => {
                return Err(ExecutorError::Protocol(
                    "binary frames are not part of the executor protocol".to_owned(),
                ));
            }
        }
    }
}

fn parse_frame(message: &Message) -> Result<ExecutorFrame, ExecutorError> {
    let Message::Text(text) = message else {
        return Err(ExecutorError::Protocol("expected a text frame".to_owned()));
    };
    serde_json::from_str(text.as_str())
        .map_err(|error| ExecutorError::Protocol(format!("invalid frame: {error}")))
}

async fn send_frame(ws: &mut TlsWebSocket, frame: &ExecutorFrame) -> Result<(), ExecutorError> {
    let text =
        serde_json::to_string(frame).map_err(|error| ExecutorError::Protocol(error.to_string()))?;
    ws.send(Message::Text(text.into())).await?;
    Ok(())
}

fn frame_name(frame: &ExecutorFrame) -> &'static str {
    match frame {
        ExecutorFrame::Enroll(_) => "enroll",
        ExecutorFrame::Enrolled(_) => "enrolled",
        ExecutorFrame::Hello(_) => "hello",
        ExecutorFrame::HelloAck(_) => "hello_ack",
        ExecutorFrame::Heartbeat(_) => "heartbeat",
        ExecutorFrame::HeartbeatAck(_) => "heartbeat_ack",
        ExecutorFrame::Invoke(_) => "invoke",
        ExecutorFrame::Cancel(_) => "cancel",
        ExecutorFrame::Progress(_) => "progress",
        ExecutorFrame::Completed(_) => "completed",
        ExecutorFrame::Failed(_) => "failed",
        ExecutorFrame::Materialize(_) => "materialize",
        ExecutorFrame::Materialized(_) => "materialized",
        ExecutorFrame::PrepareWorkspace(_) => "prepare_workspace",
        ExecutorFrame::WorkspacePrepared(_) => "workspace_prepared",
        ExecutorFrame::Fatal(_) => "fatal",
    }
}
