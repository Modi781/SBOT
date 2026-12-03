//! MCP transports: newline-delimited JSON-RPC over a child process stdio, and
//! request/response JSON-RPC over HTTP (plain JSON or `text/event-stream`).
//!
//! Both transports are request/response only. Server-initiated requests are
//! answered with a JSON-RPC `-32601` over stdio and reported as
//! [`McpError::Unsupported`] over HTTP; sampling/roots support is deliberately
//! out of scope for this milestone.
//!
//! Secrets: transport `Debug`/`describe` implementations never render
//! environment variable values or HTTP header values.

use std::collections::HashMap;
use std::fmt;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use reqwest::header::{ACCEPT, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command};
use tokio::sync::{Mutex as AsyncMutex, oneshot};
use tokio_util::sync::CancellationToken;

use crate::registry::duration_millis;

use super::error::McpError;
use super::{McpServerConfig, McpTransportConfig};

/// A bidirectional JSON-RPC channel to one MCP server.
///
/// `request` must return the full JSON-RPC response envelope (so the caller can
/// distinguish `result` from `error`). `timeout` bounds the whole exchange.
#[async_trait::async_trait]
pub trait McpTransport: Send + Sync + fmt::Debug {
    async fn request(&self, request: &Value, timeout: Duration) -> Result<Value, McpError>;

    async fn notify(&self, notification: &Value) -> Result<(), McpError>;

    async fn close(&self) -> Result<(), McpError>;

    /// Redacted, log-safe description of the transport.
    fn describe(&self) -> String;
}

/// Creates fresh transports; used to reconnect or restart a server.
#[async_trait::async_trait]
pub trait McpTransportFactory: Send + Sync {
    async fn create(&self) -> Result<Arc<dyn McpTransport>, McpError>;
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

type PendingMap = Mutex<HashMap<u64, oneshot::Sender<Result<Value, McpError>>>>;

/// Child-process transport using argv only (never a shell), piped stdio, and a
/// background reader that routes responses to pending requests by id.
pub struct StdioTransport {
    server: String,
    program: String,
    arg_count: usize,
    child: Mutex<Option<Child>>,
    stdin: Arc<AsyncMutex<ChildStdin>>,
    pending: Arc<PendingMap>,
    cancel: CancellationToken,
    closed: AtomicBool,
    tasks: Mutex<Vec<tokio::task::JoinHandle<()>>>,
}

impl StdioTransport {
    /// Spawn the configured command. The child is killed on shutdown and on
    /// drop; stdin/stdout/stderr are always piped.
    pub fn spawn(config: &McpServerConfig) -> Result<Self, McpError> {
        let McpTransportConfig::Stdio {
            command,
            args,
            env,
            cwd,
        } = &config.transport
        else {
            return Err(McpError::protocol(
                &config.name,
                "stdio transport requires a Stdio configuration",
            ));
        };
        if command.trim().is_empty() {
            return Err(McpError::protocol(
                &config.name,
                "stdio command must not be empty",
            ));
        }

        let mut command_builder = Command::new(command);
        command_builder
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if let Some(cwd) = cwd {
            command_builder.current_dir(cwd);
        }
        for (key, value) in env {
            command_builder.env(key, value);
        }

        let mut child = command_builder
            .spawn()
            .map_err(|error| McpError::Transport {
                server: config.name.clone(),
                // Program name only; environment values never appear here.
                message: format!("failed to spawn {command}: {error}"),
            })?;
        let stdin = child.stdin.take().ok_or_else(|| McpError::Transport {
            server: config.name.clone(),
            message: "child stdin was not piped".to_owned(),
        })?;
        let stdout = child.stdout.take().ok_or_else(|| McpError::Transport {
            server: config.name.clone(),
            message: "child stdout was not piped".to_owned(),
        })?;
        let stderr = child.stderr.take().ok_or_else(|| McpError::Transport {
            server: config.name.clone(),
            message: "child stderr was not piped".to_owned(),
        })?;

        let stdin = Arc::new(AsyncMutex::new(stdin));
        let pending = Arc::new(Mutex::new(HashMap::new()));
        let cancel = CancellationToken::new();

        let stdout_task = tokio::spawn(stdout_loop(
            config.name.clone(),
            stdout,
            Arc::clone(&pending),
            Arc::clone(&stdin),
            cancel.clone(),
        ));
        let stderr_task = tokio::spawn(stderr_loop(config.name.clone(), stderr, cancel.clone()));

        Ok(Self {
            server: config.name.clone(),
            program: command.clone(),
            arg_count: args.len(),
            child: Mutex::new(Some(child)),
            stdin,
            pending,
            cancel,
            closed: AtomicBool::new(false),
            tasks: Mutex::new(vec![stdout_task, stderr_task]),
        })
    }

    async fn write_line(&self, message: &Value) -> Result<(), McpError> {
        if self.closed.load(Ordering::Acquire) {
            return Err(McpError::Closed {
                server: self.server.clone(),
            });
        }
        let mut encoded = serde_json::to_vec(message).map_err(|error| McpError::Transport {
            server: self.server.clone(),
            message: format!("failed to encode JSON-RPC message: {error}"),
        })?;
        encoded.push(b'\n');
        let mut stdin = self.stdin.lock().await;
        stdin
            .write_all(&encoded)
            .await
            .map_err(|error| McpError::Transport {
                server: self.server.clone(),
                message: format!("failed to write to server stdin: {error}"),
            })?;
        stdin.flush().await.map_err(|error| McpError::Transport {
            server: self.server.clone(),
            message: format!("failed to flush server stdin: {error}"),
        })
    }
}

impl fmt::Debug for StdioTransport {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("StdioTransport")
            .field("server", &self.server)
            .field("program", &self.program)
            .field("arg_count", &self.arg_count)
            .field("closed", &self.closed.load(Ordering::Relaxed))
            .finish_non_exhaustive()
    }
}

struct PendingGuard {
    pending: Arc<PendingMap>,
    id: u64,
}

impl Drop for PendingGuard {
    fn drop(&mut self) {
        // Also runs when the caller's future is cancelled, so timed-out or
        // abandoned requests never accumulate in the map.
        lock(&self.pending).remove(&self.id);
    }
}

#[async_trait::async_trait]
impl McpTransport for StdioTransport {
    async fn request(&self, request: &Value, timeout: Duration) -> Result<Value, McpError> {
        if self.closed.load(Ordering::Acquire) {
            return Err(McpError::Closed {
                server: self.server.clone(),
            });
        }
        let id = request.get("id").and_then(Value::as_u64).ok_or_else(|| {
            McpError::protocol(&self.server, "stdio request must carry a numeric id")
        })?;
        let (sender, receiver) = oneshot::channel();
        lock(&self.pending).insert(id, sender);
        let _guard = PendingGuard {
            pending: Arc::clone(&self.pending),
            id,
        };
        self.write_line(request).await?;
        match tokio::time::timeout(timeout, receiver).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(McpError::Transport {
                server: self.server.clone(),
                message: "response channel closed".to_owned(),
            }),
            Err(_) => Err(McpError::Timeout {
                server: self.server.clone(),
                operation: "request".to_owned(),
                timeout_ms: duration_millis(timeout),
            }),
        }
    }

    async fn notify(&self, notification: &Value) -> Result<(), McpError> {
        self.write_line(notification).await
    }

    async fn close(&self) -> Result<(), McpError> {
        if self.closed.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        self.cancel.cancel();
        fail_pending(
            &self.pending,
            &self.server,
            "transport shut down before a response arrived",
        );
        let child = lock(&self.child).take();
        if let Some(mut child) = child {
            let _ = child.kill().await;
        }
        let tasks = std::mem::take(&mut *lock(&self.tasks));
        for task in tasks {
            task.abort();
        }
        Ok(())
    }

    fn describe(&self) -> String {
        format!("stdio {} ({} args)", self.program, self.arg_count)
    }
}

impl Drop for StdioTransport {
    fn drop(&mut self) {
        self.cancel.cancel();
        if let Some(child) = lock(&self.child).as_mut() {
            let _ = child.start_kill();
        }
        let tasks = std::mem::take(&mut *lock(&self.tasks));
        for task in tasks {
            task.abort();
        }
    }
}

async fn stdout_loop(
    server: String,
    stdout: ChildStdout,
    pending: Arc<PendingMap>,
    writer: Arc<AsyncMutex<ChildStdin>>,
    cancel: CancellationToken,
) {
    let mut lines = BufReader::new(stdout).lines();
    loop {
        let next = tokio::select! {
            biased;
            _ = cancel.cancelled() => break,
            next = lines.next_line() => next,
        };
        match next {
            Ok(Some(line)) => {
                if line.trim().is_empty() {
                    continue;
                }
                dispatch_line(&server, &line, &pending, &writer).await;
            }
            Ok(None) => {
                fail_pending(&pending, &server, "server closed stdout");
                break;
            }
            Err(error) => {
                fail_pending(
                    &pending,
                    &server,
                    &format!("failed to read server stdout: {error}"),
                );
                break;
            }
        }
    }
}

async fn dispatch_line(
    server: &str,
    line: &str,
    pending: &Mutex<HashMap<u64, oneshot::Sender<Result<Value, McpError>>>>,
    writer: &AsyncMutex<ChildStdin>,
) {
    let value: Value = match serde_json::from_str(line) {
        Ok(value) => value,
        Err(error) => {
            tracing::warn!(
                target: "sbot_tools::mcp",
                server,
                error = %error,
                "discarding malformed JSON from MCP server"
            );
            return;
        }
    };

    let method = value.get("method").and_then(Value::as_str);
    let id = value.get("id").filter(|id| !id.is_null()).cloned();
    match (id, method) {
        (Some(id), Some(method)) => {
            // Server-initiated request. Refuse without echoing params back.
            tracing::debug!(
                target: "sbot_tools::mcp",
                server,
                method,
                "rejecting server-initiated MCP request"
            );
            let response = json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": {
                    "code": -32601,
                    "message": "client does not support server-initiated requests",
                }
            });
            if let Ok(mut encoded) = serde_json::to_vec(&response) {
                encoded.push(b'\n');
                let mut writer = writer.lock().await;
                let _ = writer.write_all(&encoded).await;
                let _ = writer.flush().await;
            }
        }
        (Some(id), None) => {
            let Some(request_id) = id.as_u64() else {
                tracing::warn!(
                    target: "sbot_tools::mcp",
                    server,
                    "discarding JSON-RPC response with a non-numeric id"
                );
                return;
            };
            let sender = lock(pending).remove(&request_id);
            match sender {
                Some(sender) => {
                    let _ = sender.send(Ok(value));
                }
                None => tracing::debug!(
                    target: "sbot_tools::mcp",
                    server,
                    id = request_id,
                    "response for unknown or timed-out MCP request"
                ),
            }
        }
        (None, Some(method)) => {
            // Notifications may carry sensitive params; log the method only.
            tracing::debug!(
                target: "sbot_tools::mcp",
                server,
                method,
                "MCP notification received"
            );
        }
        (None, None) => tracing::warn!(
            target: "sbot_tools::mcp",
            server,
            "discarding JSON-RPC message without id or method"
        ),
    }
}

fn fail_pending(pending: &PendingMap, server: &str, reason: &str) {
    let entries = std::mem::take(&mut *lock(pending));
    if entries.is_empty() {
        return;
    }
    tracing::debug!(
        target: "sbot_tools::mcp",
        server,
        pending = entries.len(),
        reason,
        "failing pending MCP requests"
    );
    for sender in entries.into_values() {
        let _ = sender.send(Err(McpError::Transport {
            server: server.to_owned(),
            message: reason.to_owned(),
        }));
    }
}

/// Drain stderr to keep the child from blocking. Only aggregate counters are
/// logged; line contents are never recorded.
async fn stderr_loop(server: String, stderr: ChildStderr, cancel: CancellationToken) {
    const CHUNK: usize = 4096;
    let mut reader = BufReader::new(stderr);
    let mut buffer = [0_u8; CHUNK];
    let mut lines: u64 = 0;
    let mut bytes: u64 = 0;
    loop {
        let read = tokio::select! {
            biased;
            _ = cancel.cancelled() => break,
            read = reader.read(&mut buffer) => read,
        };
        match read {
            Ok(0) => break,
            Ok(read) => {
                bytes = bytes.saturating_add(read as u64);
                lines = lines.saturating_add(
                    buffer[..read].iter().filter(|byte| **byte == b'\n').count() as u64,
                );
            }
            Err(_) => break,
        }
    }
    if bytes > 0 && lines == 0 {
        lines = 1;
    }
    tracing::debug!(
        target: "sbot_tools::mcp",
        server,
        stderr_lines = lines,
        stderr_bytes = bytes,
        "drained MCP server stderr"
    );
}

/// HTTP request/response transport. Accepts either a JSON body or an SSE
/// stream (`data:` events, stopping at the matching id or `[DONE]`).
pub struct HttpTransport {
    server: String,
    url: String,
    client: reqwest::Client,
    headers: HeaderMap,
    header_names: Vec<String>,
    notify_timeout: Duration,
    closed: AtomicBool,
}

impl HttpTransport {
    pub fn new(config: &McpServerConfig) -> Result<Self, McpError> {
        let McpTransportConfig::Http { url, headers } = &config.transport else {
            return Err(McpError::protocol(
                &config.name,
                "HTTP transport requires an Http configuration",
            ));
        };
        if url.trim().is_empty() {
            return Err(McpError::protocol(
                &config.name,
                "HTTP URL must not be empty",
            ));
        }
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return Err(McpError::protocol(
                &config.name,
                "HTTP URL must use http:// or https://",
            ));
        }

        let mut header_map = HeaderMap::new();
        for (name, value) in headers {
            let header_name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| {
                McpError::protocol(&config.name, format!("invalid HTTP header name: {name}"))
            })?;
            // Never include the rejected value in the error.
            let header_value = HeaderValue::from_str(value).map_err(|_| {
                McpError::protocol(
                    &config.name,
                    format!("invalid HTTP header value for {name}"),
                )
            })?;
            header_map.insert(header_name, header_value);
        }

        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::limited(5))
            .build()
            .map_err(|error| McpError::Transport {
                server: config.name.clone(),
                message: format!("failed to build HTTP client: {error}"),
            })?;

        Ok(Self {
            server: config.name.clone(),
            url: url.clone(),
            client,
            headers: header_map,
            header_names: headers.keys().cloned().collect(),
            notify_timeout: config.request_timeout,
            closed: AtomicBool::new(false),
        })
    }

    fn ensure_open(&self) -> Result<(), McpError> {
        if self.closed.load(Ordering::Acquire) {
            return Err(McpError::Closed {
                server: self.server.clone(),
            });
        }
        Ok(())
    }

    async fn post(&self, message: &Value) -> Result<reqwest::Response, McpError> {
        self.client
            .post(&self.url)
            .header(ACCEPT, "application/json, text/event-stream")
            .header(CONTENT_TYPE, "application/json")
            .headers(self.headers.clone())
            .json(message)
            .send()
            .await
            .map_err(|error| McpError::Transport {
                server: self.server.clone(),
                message: format!("HTTP request failed: {error}"),
            })
    }
}

impl fmt::Debug for HttpTransport {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("HttpTransport")
            .field("server", &self.server)
            .field("url", &self.url)
            .field("header_names", &self.header_names)
            .field("closed", &self.closed.load(Ordering::Relaxed))
            .finish_non_exhaustive()
    }
}

#[async_trait::async_trait]
impl McpTransport for HttpTransport {
    async fn request(&self, request: &Value, timeout: Duration) -> Result<Value, McpError> {
        self.ensure_open()?;
        let server = self.server.clone();
        let expected_id = request.get("id").cloned();
        let exchange = async {
            let response = self.post(request).await?;
            let status = response.status();
            if !status.is_success() {
                return Err(McpError::Transport {
                    server: server.clone(),
                    message: format!("HTTP {status}"),
                });
            }
            if is_event_stream(&response) {
                read_event_stream(response, expected_id.as_ref(), &server).await
            } else {
                let bytes = response
                    .bytes()
                    .await
                    .map_err(|error| McpError::Transport {
                        server: server.clone(),
                        message: format!("failed to read HTTP body: {error}"),
                    })?;
                let value: Value = serde_json::from_slice(&bytes).map_err(|error| {
                    McpError::protocol(&server, format!("invalid JSON response: {error}"))
                })?;
                validate_response_id(&server, &value, expected_id.as_ref())?;
                Ok(value)
            }
        };
        match tokio::time::timeout(timeout, exchange).await {
            Ok(result) => result,
            Err(_) => Err(McpError::Timeout {
                server: self.server.clone(),
                operation: "http request".to_owned(),
                timeout_ms: duration_millis(timeout),
            }),
        }
    }

    async fn notify(&self, notification: &Value) -> Result<(), McpError> {
        self.ensure_open()?;
        let server = self.server.clone();
        let exchange = async {
            let response = self.post(notification).await?;
            let status = response.status();
            if !status.is_success() {
                return Err(McpError::Transport {
                    server,
                    message: format!("HTTP {status}"),
                });
            }
            Ok(())
        };
        match tokio::time::timeout(self.notify_timeout, exchange).await {
            Ok(result) => result,
            Err(_) => Err(McpError::Timeout {
                server: self.server.clone(),
                operation: "http notification".to_owned(),
                timeout_ms: duration_millis(self.notify_timeout),
            }),
        }
    }

    async fn close(&self) -> Result<(), McpError> {
        self.closed.store(true, Ordering::Release);
        Ok(())
    }

    fn describe(&self) -> String {
        format!(
            "http {} ({} configured headers)",
            self.url,
            self.header_names.len()
        )
    }
}

fn is_event_stream(response: &reqwest::Response) -> bool {
    response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(|value| value.to_ascii_lowercase().contains("text/event-stream"))
        .unwrap_or(false)
}

fn validate_response_id(
    server: &str,
    value: &Value,
    expected: Option<&Value>,
) -> Result<(), McpError> {
    if value.get("method").is_some() && value.get("id").is_some() {
        return Err(McpError::Unsupported {
            server: server.to_owned(),
            message: "server-initiated requests are not supported over HTTP".to_owned(),
        });
    }
    let Some(expected) = expected else {
        return Ok(());
    };
    match value.get("id") {
        Some(id) if id == expected => Ok(()),
        Some(_) => Err(McpError::protocol(
            server,
            "JSON-RPC response id does not match the request",
        )),
        None => Err(McpError::protocol(
            server,
            "JSON-RPC response is missing its id",
        )),
    }
}

async fn read_event_stream(
    mut response: reqwest::Response,
    expected_id: Option<&Value>,
    server: &str,
) -> Result<Value, McpError> {
    let expected = expected_id
        .ok_or_else(|| McpError::protocol(server, "streamed HTTP request must carry an id"))?;
    let mut parser = SseParser::new();
    loop {
        let chunk = response
            .chunk()
            .await
            .map_err(|error| McpError::Transport {
                server: server.to_owned(),
                message: format!("failed to read event stream: {error}"),
            })?;
        match chunk {
            Some(chunk) => {
                for event in parser.push(&chunk) {
                    if event.trim() == "[DONE]" {
                        return Err(McpError::Transport {
                            server: server.to_owned(),
                            message: "event stream ended before a matching response".to_owned(),
                        });
                    }
                    if let Some(value) = interpret_event(server, &event, expected)? {
                        return Ok(value);
                    }
                }
            }
            None => {
                for event in parser.finish() {
                    if event.trim() == "[DONE]" {
                        break;
                    }
                    if let Some(value) = interpret_event(server, &event, expected)? {
                        return Ok(value);
                    }
                }
                return Err(McpError::Transport {
                    server: server.to_owned(),
                    message: "event stream ended before a matching response".to_owned(),
                });
            }
        }
    }
}

fn interpret_event(server: &str, data: &str, expected: &Value) -> Result<Option<Value>, McpError> {
    let value: Value = match serde_json::from_str(data) {
        Ok(value) => value,
        Err(error) => {
            tracing::debug!(
                target: "sbot_tools::mcp",
                server,
                error = %error,
                "skipping non-JSON SSE event"
            );
            return Ok(None);
        }
    };
    if value.get("method").is_some() && value.get("id").is_some() {
        return Err(McpError::Unsupported {
            server: server.to_owned(),
            message: "server-initiated requests are not supported over HTTP".to_owned(),
        });
    }
    match value.get("id") {
        Some(id) if id == expected => Ok(Some(value)),
        Some(_) => {
            tracing::debug!(
                target: "sbot_tools::mcp",
                server,
                "skipping SSE message that belongs to another request"
            );
            Ok(None)
        }
        None => {
            tracing::debug!(
                target: "sbot_tools::mcp",
                server,
                "ignoring SSE notification while waiting for a response"
            );
            Ok(None)
        }
    }
}

/// Minimal incremental SSE parser: collects `data:` fields per event and emits
/// one string per blank-line-delimited event. Chunk boundaries may fall inside
/// UTF-8 sequences because complete lines are only decoded after `\n`.
pub(crate) struct SseParser {
    buffer: Vec<u8>,
    data: Vec<String>,
}

impl SseParser {
    pub(crate) fn new() -> Self {
        Self {
            buffer: Vec::new(),
            data: Vec::new(),
        }
    }

    pub(crate) fn push(&mut self, chunk: &[u8]) -> Vec<String> {
        self.buffer.extend_from_slice(chunk);
        let mut events = Vec::new();
        while let Some(position) = self.buffer.iter().position(|byte| *byte == b'\n') {
            let line_bytes: Vec<u8> = self.buffer.drain(..=position).collect();
            let line = String::from_utf8_lossy(&line_bytes[..line_bytes.len() - 1]);
            self.process_line(&line, &mut events);
        }
        events
    }

    pub(crate) fn finish(&mut self) -> Vec<String> {
        let mut events = Vec::new();
        if !self.buffer.is_empty() {
            let remaining = std::mem::take(&mut self.buffer);
            let line = String::from_utf8_lossy(&remaining).to_string();
            self.process_line(&line, &mut events);
        }
        self.dispatch(&mut events);
        events
    }

    fn process_line(&mut self, line: &str, events: &mut Vec<String>) {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.is_empty() {
            self.dispatch(events);
            return;
        }
        if line.starts_with(':') {
            return;
        }
        if let Some(rest) = line.strip_prefix("data:") {
            let rest = rest.strip_prefix(' ').unwrap_or(rest);
            self.data.push(rest.to_owned());
        } else if line == "data" {
            self.data.push(String::new());
        }
        // `event:`, `id:`, `retry:` and unknown fields are irrelevant here.
    }

    fn dispatch(&mut self, events: &mut Vec<String>) {
        if !self.data.is_empty() {
            events.push(self.data.join("\n"));
            self.data.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_fixture(body: &str, expected_id: u64) -> Result<Value, McpError> {
        let mut parser = SseParser::new();
        let mut events = parser.push(body.as_bytes());
        events.extend(parser.finish());
        for event in events {
            if event.trim() == "[DONE]" {
                break;
            }
            if let Some(value) = interpret_event("fixture", &event, &json!(expected_id))? {
                return Ok(value);
            }
        }
        Err(McpError::Transport {
            server: "fixture".to_owned(),
            message: "no matching response".to_owned(),
        })
    }

    #[test]
    fn sse_fixture_skips_notifications_and_selects_response() {
        let body = concat!(
            "event: message\n",
            "data: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\",\"params\":{\"progress\":1}}\n",
            "\n",
            ": keep-alive comment\n",
            "\n",
            "data: {\"jsonrpc\":\"2.0\",\"id\":7,\"result\":{\"tools\":[]}}\n",
            "\n",
            "data: [DONE]\n",
            "\n",
        );
        let value = parse_fixture(body, 7).unwrap();
        assert_eq!(value["result"]["tools"], json!([]));
    }

    #[test]
    fn sse_fixture_rejects_server_initiated_request() {
        let body = concat!(
            "data: {\"jsonrpc\":\"2.0\",\"id\":9,\"method\":\"sampling/createMessage\",\"params\":{}}\n",
            "\n",
        );
        let error = parse_fixture(body, 7).unwrap_err();
        assert!(matches!(error, McpError::Unsupported { .. }));
    }

    #[test]
    fn sse_fixture_without_matching_id_is_transport_error() {
        let body = concat!(
            "data: {\"jsonrpc\":\"2.0\",\"id\":8,\"result\":{}}\n",
            "\n",
            "data: [DONE]\n",
            "\n",
        );
        let error = parse_fixture(body, 7).unwrap_err();
        assert!(matches!(error, McpError::Transport { .. }));
    }

    #[test]
    fn sse_parser_handles_chunk_boundaries_and_multibyte_text() {
        let body = "data: {\"jsonrpc\":\"2.0\",\"id\":7,\"result\":{\"text\":\"你好\"}}\n\n";
        let bytes = body.as_bytes();
        let split = bytes
            .iter()
            .position(|byte| *byte >= 0x80)
            .expect("fixture contains multibyte text")
            + 1;
        let mut parser = SseParser::new();
        let mut events = parser.push(&bytes[..split]);
        events.extend(parser.push(&bytes[split..]));
        events.extend(parser.finish());
        assert_eq!(events.len(), 1);
        let value: Value = serde_json::from_str(&events[0]).unwrap();
        assert_eq!(value["result"]["text"], "你好");
    }

    #[test]
    fn validate_response_id_rejects_mismatch_and_server_requests() {
        let expected = json!(3);
        assert!(
            validate_response_id("srv", &json!({ "id": 3, "result": {} }), Some(&expected)).is_ok()
        );
        assert!(
            validate_response_id("srv", &json!({ "id": 4, "result": {} }), Some(&expected))
                .is_err()
        );
        assert!(validate_response_id("srv", &json!({ "result": {} }), Some(&expected)).is_err());
        let error = validate_response_id(
            "srv",
            &json!({ "id": 3, "method": "roots/list" }),
            Some(&expected),
        )
        .unwrap_err();
        assert!(matches!(error, McpError::Unsupported { .. }));
    }
}
