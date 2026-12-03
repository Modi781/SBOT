//! Local Unix-socket JSON-RPC transport.
//!
//! The socket is the same-machine control plane used by `sbot` when it runs on
//! the daemon host. Filesystem permissions (0600, owner-only) are the outer
//! boundary; each request also carries the daemon's local token so a process
//! running as the same user still has to prove it can read the token file.
//!
//! Framing is one JSON object per line:
//!
//! request:  `{"token":"...","request":{"jsonrpc":"2.0","id":1,"method":"...","params":{}}}`
//! response: `{"jsonrpc":"2.0","id":1,"result":...}` (or an `error` object)
//!
//! Only request/response methods are exposed; streaming stays on the WebSocket
//! transport. The dispatcher is the same one used by HTTP `/rpc`, so method
//! authorization, redaction and local-only rules are identical.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use sbot_protocol::rpc::{INVALID_REQUEST, Request, Response, RpcError};
use serde::Deserialize;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio_util::sync::CancellationToken;

use crate::auth::{AuthContext, AuthError};
use crate::rpc::dispatch;
use crate::server::ServerState;

/// Request envelope for one line on the socket.
#[derive(Debug, Deserialize)]
struct Envelope {
    token: String,
    request: Request,
}

/// Serve JSON-RPC on `path` until `cancel` fires.
///
/// The listener removes a stale socket file first, binds with owner-only
/// permissions, and accepts one request/response per line per connection.
pub async fn serve(
    path: PathBuf,
    state: Arc<ServerState>,
    cancel: CancellationToken,
) -> std::io::Result<()> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        tokio::fs::create_dir_all(parent).await?;
    }
    if path.exists() {
        // A previous process may have crashed; a live daemon would still hold
        // the socket and binding will fail below with a clear error.
        let _ = tokio::fs::remove_file(&path).await;
    }
    let listener = UnixListener::bind(&path)?;
    restrict_permissions(&path)?;
    tracing::info!(socket = %path.display(), "unix rpc listening");
    loop {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => break,
            accepted = listener.accept() => {
                let (stream, _) = accepted?;
                let state = Arc::clone(&state);
                tokio::spawn(async move {
                    if let Err(error) = handle_connection(stream, state).await {
                        tracing::debug!(error = %error, "unix rpc connection ended");
                    }
                });
            }
        }
    }
    let _ = tokio::fs::remove_file(&path).await;
    Ok(())
}

fn restrict_permissions(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

async fn handle_connection(stream: UnixStream, state: Arc<ServerState>) -> std::io::Result<()> {
    let (reader, mut writer) = stream.into_split();
    let mut lines = BufReader::new(reader).lines();
    while let Some(line) = lines.next_line().await? {
        if line.trim().is_empty() {
            continue;
        }
        let response = match serde_json::from_str::<Envelope>(&line) {
            Ok(envelope) => {
                if !token_matches(&envelope.token, state.authorizer.local_token()) {
                    Response::failure(
                        envelope.request.id,
                        RpcError::new(INVALID_REQUEST, "unauthorized"),
                    )
                } else {
                    dispatch(&state, AuthContext::local(), envelope.request).await
                }
            }
            Err(_) => Response::failure(
                sbot_protocol::rpc::RequestId::Null,
                RpcError::new(INVALID_REQUEST, "invalid_request"),
            ),
        };
        let mut encoded = serde_json::to_vec(&response).unwrap_or_else(|_| b"{}".to_vec());
        encoded.push(b'\n');
        writer.write_all(&encoded).await?;
        writer.flush().await?;
    }
    Ok(())
}

fn token_matches(supplied: &str, expected: &str) -> bool {
    use subtle::ConstantTimeEq;
    supplied.as_bytes().ct_eq(expected.as_bytes()).into()
}

/// Map an auth failure to the JSON-RPC error used by the socket transport.
#[allow(dead_code)]
fn auth_error(error: AuthError) -> RpcError {
    match error {
        AuthError::Missing | AuthError::Invalid => RpcError::new(INVALID_REQUEST, "unauthorized"),
        AuthError::ReauthRequired => RpcError::new(40102, "reauth_required"),
        AuthError::Capability(capability) => {
            RpcError::new(40301, format!("capability: {capability}"))
        }
        AuthError::LocalOnly => RpcError::new(40301, "local_only"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_comparison_rejects_mismatches() {
        assert!(token_matches("abc", "abc"));
        assert!(!token_matches("abc", "abd"));
        assert!(!token_matches("", "abc"));
    }

    #[test]
    fn envelope_decodes_the_documented_shape() {
        let envelope: Envelope = serde_json::from_str(
            r#"{"token":"t","request":{"jsonrpc":"2.0","id":1,"method":"server.health","params":{}}}"#,
        )
        .unwrap();
        assert_eq!(envelope.request.method, "server.health");
        assert_eq!(envelope.token, "t");
    }
}
