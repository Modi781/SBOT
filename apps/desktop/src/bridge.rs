//! Electron-style host bridge between the shared NSH app and the daemon.
//!
//! The desktop process owns the daemon token and the event stream; the
//! renderer (the embedded app) asks for work over `host.call` and hears
//! changes over `host.on`. Two functions are exposed:
//!
//! * `sbot.invoke({ method, params, token })` forwards one JSON-RPC command
//!   and answers `{ ok: true, result }` or `{ ok: false, error }`.
//! * `sbot.subscribe({ last_seq, token })` starts (or restarts) the event
//!   pump. It advances the cursor with `sync.since`, then forwards live
//!   pushes:
//!
//! ```text
//! { "type": "status", "status": "connecting" | "online" | "offline",
//!   "latest_seq": <u64, online only> }
//! { "type": "push",   "push": <JSON-RPC Push> }
//! ```
//!
//! The app never opens a socket or polls on a timer: a push tells it that the
//! event log changed, and it reloads the authoritative snapshot.

use std::sync::{
    Arc, Mutex, OnceLock,
    atomic::{AtomicU64, Ordering},
};

use nsh_engine::{HostChannel, JsonValue};
use sbot_client::{ClientConfig, ClientError, EventStream, SbotClient};
use serde_json::{Value, json};
use tokio::runtime::Runtime;

/// Reconnect delays, capped at 30 seconds.
const RECONNECT_SECS: [u64; 6] = [1, 2, 5, 10, 20, 30];
/// A silent socket past this is treated as dead.
const IDLE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(40);

/// The bridge state shared by the invoke handler and the event pump.
struct Bridge {
    daemon_url: String,
    /// The token the shell found at launch; a pairing flow may replace it.
    token: Mutex<Option<String>>,
    /// Bumped by every subscribe so an older pump stops.
    generation: AtomicU64,
    /// Last event sequence the app has been told about.
    last_seq: AtomicU64,
}

/// A long-lived runtime for HTTP commands and the event socket.
///
/// It is process-wide and never dropped: the pump lives as long as the
/// window, and shutting a runtime down from its own task would deadlock.
fn runtime() -> &'static Runtime {
    static RUNTIME: OnceLock<Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("sbot-bridge")
            .build()
            .expect("the desktop bridge needs a tokio runtime")
    })
}

/// Installs the bridge handlers on a view's host channel. Call before
/// `view.load(...)` so the app starts with `host.available()` true.
pub fn install(channel: HostChannel, daemon_url: String, token: Option<String>) {
    let bridge = Arc::new(Bridge {
        daemon_url,
        token: Mutex::new(token),
        generation: AtomicU64::new(0),
        last_seq: AtomicU64::new(0),
    });
    let rt = runtime();

    {
        let bridge = bridge.clone();
        channel.handle("sbot.invoke", move |call| {
            let data = call.data().clone();
            let Some(reply) = call.into_reply() else {
                return;
            };
            let bridge = bridge.clone();
            rt.spawn(async move {
                reply.resolve(invoke(&bridge, data).await);
            });
        });
    }

    {
        let bridge = bridge.clone();
        let events_channel = channel.clone();
        channel.handle("sbot.subscribe", move |call| {
            let data = call.data().clone();
            let Some(reply) = call.into_reply() else {
                return;
            };
            let (last_seq, token) = subscribe_params(&data);
            if let Some(token) = token {
                if let Ok(mut held) = bridge.token.lock() {
                    *held = Some(token);
                }
            }
            // A new subscribe supersedes the pump it replaces.
            let generation = bridge.generation.fetch_add(1, Ordering::SeqCst) + 1;
            bridge.last_seq.store(last_seq, Ordering::SeqCst);
            let task = bridge.clone();
            let events = events_channel.clone();
            rt.spawn(pump(events, task, generation));
            reply.resolve(json!({ "ok": true }));
        });
    }
}

/// Reads `{ last_seq, token }`; an empty or missing token keeps the shell's.
fn subscribe_params(data: &JsonValue) -> (u64, Option<String>) {
    let last_seq = data.get("last_seq").and_then(Value::as_u64).unwrap_or(0);
    let token = data
        .get("token")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    (last_seq, token)
}

fn client_config(bridge: &Bridge, token: Option<String>) -> Result<ClientConfig, ClientError> {
    let mut builder = ClientConfig::builder()
        .base_url(bridge.daemon_url.clone())
        .timeout(std::time::Duration::from_secs(30));
    if let Some(token) = token {
        builder = builder.token(token);
    }
    builder.build()
}

fn held_token(bridge: &Bridge) -> Option<String> {
    bridge.token.lock().ok().and_then(|token| token.clone())
}

/// One `sbot.invoke`: the app's token wins over the shell's.
async fn invoke(bridge: &Bridge, data: JsonValue) -> Value {
    let method = data
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    if method.is_empty() {
        return failure("invalid_method", "sbot.invoke needs a method", None, None);
    }
    let params = data.get("params").cloned().unwrap_or_else(|| json!({}));
    let token = data
        .get("token")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .or_else(|| held_token(bridge));

    let config = match client_config(bridge, token) {
        Ok(config) => config,
        Err(error) => return failure("config", &error.to_string(), None, None),
    };
    let client = match SbotClient::new(config) {
        Ok(client) => client,
        Err(error) => return failure("config", &error.to_string(), None, None),
    };

    match client.rpc(method, params).await {
        Ok(result) => json!({ "ok": true, "result": result }),
        Err(error) => error_payload(error),
    }
}

/// Maps a client failure to the shape the app turns back into `RpcError`.
fn error_payload(error: ClientError) -> Value {
    match error {
        ClientError::Rpc {
            code,
            message,
            data,
        } => failure(code, &message, data, None),
        ClientError::Http {
            status: Some(status),
            message,
        } => {
            // Keep auth detectable in the app (`authRequired` checks 401).
            let code = if status == 401 { 40101 } else { status };
            failure(code, &message, None, Some(status))
        }
        ClientError::Http {
            status: None,
            message,
        } => failure("network", &message, None, None),
        ClientError::Timeout => failure(
            "timeout",
            "请求超时，请检查与 daemon 的连接后重试。",
            None,
            None,
        ),
        ClientError::WebSocket(message) => failure("network", &message, None, None),
        ClientError::Protocol(message) => failure("protocol", &message, None, None),
        ClientError::Config(message) => failure("config", &message, None, None),
    }
}

fn failure(
    code: impl Into<Value>,
    message: &str,
    data: Option<Value>,
    status: Option<u16>,
) -> Value {
    let mut error = json!({ "code": code.into(), "message": message });
    if let Some(data) = data {
        error["data"] = data;
    }
    if let Some(status) = status {
        error["status"] = json!(status);
    }
    json!({ "ok": false, "error": error })
}

/// Catches up from `last_seq` and forwards live events until superseded.
async fn pump(channel: HostChannel, bridge: Arc<Bridge>, generation: u64) {
    let mut attempt = 0;
    loop {
        if bridge.generation.load(Ordering::SeqCst) != generation {
            return;
        }
        send_status(&channel, "connecting", None);

        let last_seq = bridge.last_seq.load(Ordering::SeqCst);
        let token = held_token(&bridge);
        let config = match client_config(&bridge, token) {
            Ok(config) => config,
            Err(error) => {
                log::warn!("bridge: {error}");
                send_status(&channel, "offline", None);
                return;
            }
        };

        match EventStream::connect_with_config(&config, last_seq).await {
            Ok(mut stream) => {
                attempt = 0;
                if let Err(error) = catch_up(&config, &bridge, last_seq).await {
                    log::debug!("bridge: catch-up stopped: {error}");
                }
                if bridge.generation.load(Ordering::SeqCst) != generation {
                    return;
                }
                let latest = bridge.last_seq.load(Ordering::SeqCst);
                send_status(&channel, "online", Some(latest));
                log::info!("bridge: subscribed from seq {latest}");

                loop {
                    if bridge.generation.load(Ordering::SeqCst) != generation {
                        let _ = stream.close().await;
                        return;
                    }
                    match stream.next_event(IDLE_TIMEOUT).await {
                        Ok(push) => {
                            observe_push(&bridge, &push.params);
                            let payload = json!({ "type": "push", "push": push });
                            if channel.send("sbot.event", payload).is_err() {
                                return;
                            }
                        }
                        Err(error) => {
                            log::debug!("bridge: stream ended: {error}");
                            break;
                        }
                    }
                }
            }
            Err(error) => {
                log::debug!("bridge: connect failed: {error}");
            }
        }

        if bridge.generation.load(Ordering::SeqCst) != generation {
            return;
        }
        send_status(&channel, "offline", None);
        let delay = RECONNECT_SECS[attempt.min(RECONNECT_SECS.len() - 1)];
        attempt += 1;
        tokio::time::sleep(std::time::Duration::from_secs(delay)).await;
    }
}

/// Advances the cursor to the store's latest sequence. The app reloads its
/// authoritative snapshot once on `online`, so replaying each missed event
/// would only multiply work after a long offline gap.
async fn catch_up(
    config: &ClientConfig,
    bridge: &Bridge,
    last_seq: u64,
) -> Result<(), ClientError> {
    let client = SbotClient::new(config.clone())?;
    let page = client
        .rpc("sync.since", json!({ "last_seq": last_seq, "limit": 1 }))
        .await?;
    if let Some(latest) = page.get("latest_seq").and_then(Value::as_u64) {
        bridge.last_seq.fetch_max(latest, Ordering::SeqCst);
    }
    Ok(())
}

/// Tracks the newest sequence seen in an event or push payload.
fn observe_push(bridge: &Bridge, value: &Value) {
    let seq = value.get("seq").and_then(Value::as_u64).or_else(|| {
        value
            .get("event")
            .and_then(|event| event.get("seq"))
            .and_then(Value::as_u64)
    });
    if let Some(seq) = seq {
        bridge.last_seq.fetch_max(seq, Ordering::SeqCst);
    }
}

fn send_status(channel: &HostChannel, status: &str, latest_seq: Option<u64>) {
    let mut payload = json!({ "type": "status", "status": status });
    if let Some(latest_seq) = latest_seq {
        payload["latest_seq"] = json!(latest_seq);
    }
    let _ = channel.send("sbot.event", payload);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subscribe_params_default_to_no_cursor_and_keep_the_shell_token() {
        assert_eq!(subscribe_params(&json!({})), (0, None));
        assert_eq!(
            subscribe_params(&json!({ "last_seq": 42, "token": "  t  " })),
            (42, Some("t".to_owned()))
        );
        assert_eq!(
            subscribe_params(&json!({ "last_seq": 42, "token": "   " })),
            (42, None)
        );
    }

    #[test]
    fn http_unauthorized_maps_to_the_app_auth_code() {
        let payload = error_payload(ClientError::Http {
            status: Some(401),
            message: "unauthorized".into(),
        });
        assert_eq!(payload["ok"], false);
        assert_eq!(payload["error"]["code"], 40101);
        assert_eq!(payload["error"]["status"], 401);
    }

    #[test]
    fn rpc_errors_keep_their_code_and_data() {
        let payload = error_payload(ClientError::Rpc {
            code: 40901,
            message: "stale".into(),
            data: Some(json!({ "hint": "refresh" })),
        });
        assert_eq!(payload["error"]["code"], 40901);
        assert_eq!(payload["error"]["data"]["hint"], "refresh");
    }

    #[test]
    fn observe_push_reads_both_event_shapes() {
        let bridge = Bridge {
            daemon_url: String::new(),
            token: Mutex::new(None),
            generation: AtomicU64::new(0),
            last_seq: AtomicU64::new(7),
        };
        observe_push(&bridge, &json!({ "seq": 9 }));
        assert_eq!(bridge.last_seq.load(Ordering::SeqCst), 9);
        observe_push(&bridge, &json!({ "event": { "seq": 11 } }));
        assert_eq!(bridge.last_seq.load(Ordering::SeqCst), 11);
        observe_push(&bridge, &json!({ "seq": 4 }));
        assert_eq!(bridge.last_seq.load(Ordering::SeqCst), 11);
    }
}
