//! WebSocket event stream with heartbeat handling and reconnect support.

use std::fmt;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use sbot_domain::WorkspaceId;
use sbot_protocol::rpc::{Request, RequestId, Response};
use sbot_protocol::{Push, methods};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::http::header::AUTHORIZATION;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};
use ulid::Ulid;

use crate::client::SbotClient;
use crate::config::ClientConfig;
use crate::error::ClientError;

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// Parameters for the `sync.subscribe` request sent on connect.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncSubscribeParams {
    /// Workspace to subscribe to, when scoped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<WorkspaceId>,
    /// Last event sequence already applied by the client.
    pub last_seq: u64,
}

/// Typed WebSocket stream of JSON-RPC pushes.
///
/// Heartbeats are handled internally: heartbeat pushes update the tracked
/// sequence and are not yielded; heartbeat requests (with an `id`) are answered;
/// WebSocket ping frames are answered with pong frames.
pub struct EventStream {
    socket: Socket,
    last_seq: u64,
}

impl EventStream {
    /// Connect using the configuration of an existing [`SbotClient`].
    pub async fn connect(client: &SbotClient, last_seq: u64) -> Result<Self, ClientError> {
        Self::connect_with_config(client.config(), last_seq).await
    }

    /// Connect to `{ws_url}?token=...` and send `sync.subscribe`.
    pub async fn connect_with_config(
        config: &ClientConfig,
        last_seq: u64,
    ) -> Result<Self, ClientError> {
        let token = config.token.as_deref();
        let ws_url = config.ws_url_with_token()?;
        let mut request = ws_url.as_str().into_client_request().map_err(|error| {
            ClientError::WebSocket(format!("invalid websocket URL: {}", redact(token, error)))
        })?;

        if let Some(token) = token {
            let mut value = HeaderValue::from_str(&format!("Bearer {token}")).map_err(|_| {
                ClientError::Config("token is not a valid HTTP header value".into())
            })?;
            value.set_sensitive(true);
            request.headers_mut().insert(AUTHORIZATION, value);
        }

        let (mut socket, _response) = tokio::time::timeout(config.timeout, connect_async(request))
            .await
            .map_err(|_| ClientError::Timeout)?
            .map_err(|error| {
                ClientError::WebSocket(format!(
                    "websocket connect failed: {}",
                    redact(token, error)
                ))
            })?;

        let subscribe = SyncSubscribeParams {
            workspace_id: config.workspace_id,
            last_seq,
        };
        let subscribe = Request::new(
            RequestId::String(Ulid::new().to_string()),
            methods::SYNC_SUBSCRIBE,
            serde_json::to_value(&subscribe).map_err(|error| {
                ClientError::Protocol(format!(
                    "failed to serialize sync.subscribe params: {error}"
                ))
            })?,
        );
        let payload = serde_json::to_string(&subscribe).map_err(|error| {
            ClientError::Protocol(format!("failed to serialize sync.subscribe: {error}"))
        })?;

        tokio::time::timeout(config.timeout, socket.send(Message::Text(payload.into())))
            .await
            .map_err(|_| ClientError::Timeout)?
            .map_err(|error| {
                ClientError::WebSocket(format!(
                    "failed to send sync.subscribe: {}",
                    redact(token, error)
                ))
            })?;

        Ok(Self { socket, last_seq })
    }

    /// Sequence of the last event or heartbeat observed.
    pub fn last_seq(&self) -> u64 {
        self.last_seq
    }

    /// Wait for the next non-heartbeat push.
    ///
    /// `timeout` is an idle timeout: any received frame (including a heartbeat)
    /// resets it. Returns [`ClientError::Timeout`] when nothing arrives, and
    /// [`ClientError::WebSocket`] when the connection closes.
    pub async fn next_event(&mut self, timeout: Duration) -> Result<Push, ClientError> {
        let mut idle_deadline = tokio::time::Instant::now() + timeout;

        loop {
            let remaining = idle_deadline.saturating_duration_since(tokio::time::Instant::now());
            let next = tokio::time::timeout(remaining, self.socket.next())
                .await
                .map_err(|_| ClientError::Timeout)?;

            let message = match next {
                Some(Ok(message)) => message,
                Some(Err(error)) => {
                    return Err(ClientError::WebSocket(format!(
                        "websocket read failed: {error}"
                    )));
                }
                None => {
                    return Err(ClientError::WebSocket(
                        "websocket connection closed by server".into(),
                    ));
                }
            };

            idle_deadline = tokio::time::Instant::now() + timeout;

            match message {
                Message::Text(text) => {
                    if let Some(push) = self.handle_text(text.as_str()).await? {
                        return Ok(push);
                    }
                }
                Message::Ping(payload) => {
                    self.socket
                        .send(Message::Pong(payload))
                        .await
                        .map_err(|error| {
                            ClientError::WebSocket(format!("failed to send pong: {error}"))
                        })?;
                }
                Message::Pong(_) => {}
                Message::Close(_) => {
                    let _ = self.socket.close(None).await;
                    return Err(ClientError::WebSocket(
                        "websocket connection closed by server".into(),
                    ));
                }
                Message::Binary(_) => {
                    return Err(ClientError::Protocol(
                        "unexpected binary websocket frame".into(),
                    ));
                }
                Message::Frame(_) => {}
            }
        }
    }

    /// Close the WebSocket connection.
    pub async fn close(&mut self) -> Result<(), ClientError> {
        self.socket
            .close(None)
            .await
            .map_err(|error| ClientError::WebSocket(format!("failed to close websocket: {error}")))
    }

    async fn handle_text(&mut self, text: &str) -> Result<Option<Push>, ClientError> {
        let value: Value = serde_json::from_str(text)
            .map_err(|error| ClientError::Protocol(format!("invalid websocket JSON: {error}")))?;

        if let Some(method) = value.get("method").and_then(Value::as_str) {
            let method = method.to_owned();
            let has_id = value.get("id").is_some_and(|id| !id.is_null());

            if method == methods::HEARTBEAT {
                self.observe_seq(&value);
                if has_id {
                    let id: RequestId =
                        serde_json::from_value(value["id"].clone()).map_err(|error| {
                            ClientError::Protocol(format!("invalid heartbeat request id: {error}"))
                        })?;
                    let response = Response::success(id, json!({"latest_seq": self.last_seq}));
                    self.send_json(&response).await?;
                }
                return Ok(None);
            }

            let push: Push = serde_json::from_value(value)
                .map_err(|error| ClientError::Protocol(format!("invalid push payload: {error}")))?;
            self.observe_seq(&push.params);
            return Ok(Some(push));
        }

        if value.get("id").is_some() {
            let response: Response = serde_json::from_value(value).map_err(|error| {
                ClientError::Protocol(format!("invalid JSON-RPC response: {error}"))
            })?;
            if let Some(error) = response.error {
                return Err(error.into());
            }
            if let Some(result) = response.result {
                self.observe_seq(&result);
            }
            return Ok(None);
        }

        Err(ClientError::Protocol(
            "unrecognized websocket payload".into(),
        ))
    }

    fn observe_seq(&mut self, value: &Value) {
        let seq = value
            .get("latest_seq")
            .and_then(Value::as_u64)
            .or_else(|| value.get("seq").and_then(Value::as_u64))
            .or_else(|| {
                value
                    .get("params")
                    .and_then(|params| params.get("latest_seq").or_else(|| params.get("seq")))
                    .and_then(Value::as_u64)
            });
        if let Some(seq) = seq {
            self.last_seq = self.last_seq.max(seq);
        }
    }

    async fn send_json<T: Serialize>(&mut self, value: &T) -> Result<(), ClientError> {
        let payload = serde_json::to_string(value).map_err(|error| {
            ClientError::Protocol(format!("failed to serialize websocket message: {error}"))
        })?;
        self.socket
            .send(Message::Text(payload.into()))
            .await
            .map_err(|error| {
                ClientError::WebSocket(format!("failed to send websocket message: {error}"))
            })
    }
}

impl fmt::Debug for EventStream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EventStream")
            .field("last_seq", &self.last_seq)
            .finish_non_exhaustive()
    }
}

fn redact(token: Option<&str>, error: impl fmt::Display) -> String {
    let mut message = error.to_string();
    if let Some(token) = token.filter(|token| !token.is_empty()) {
        message = message.replace(token, "[redacted]");

        let encoded = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("token", token)
            .finish();
        let encoded = encoded
            .strip_prefix("token=")
            .filter(|encoded| !encoded.is_empty());
        if let Some(encoded) = encoded {
            message = message.replace(encoded, "[redacted]");
        }
    }
    message
}

#[cfg(test)]
mod tests {
    use super::redact;

    #[test]
    fn redacts_raw_and_query_encoded_tokens() {
        let message = "connect ws://host/ws?token=sekret+token failed (sekret token)";
        let redacted = redact(Some("sekret token"), message);
        assert!(!redacted.contains("sekret"));
        assert!(redacted.contains("[redacted]"));
    }
}
