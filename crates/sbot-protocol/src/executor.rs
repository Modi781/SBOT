//! Remote executor protocol.
//!
//! Core and `sbot-executor` speak JSON frames over a dedicated TLS WebSocket
//! listener. The main web/API listener is deliberately not reused: executors
//! authenticate with device certificates and must not share the browser/mobile
//! surface.
//!
//! Frames are tagged with `type` so the wire format is self-describing and
//! tolerant of future variants.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use sbot_domain::{DeviceId, RunId, TaskId, WorkspaceId};

/// Version advertised in [`ExecutorHello`]. Core rejects mismatched majors.
pub const EXECUTOR_PROTOCOL_VERSION: u32 = 1;

/// Every message exchanged on an executor connection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ExecutorFrame {
    /// One-time enrollment before the device owns a client certificate.
    Enroll(ExecutorEnroll),
    /// Certificate issued in response to [`ExecutorFrame::Enroll`].
    Enrolled(ExecutorEnrolled),
    /// First frame of an authenticated session.
    Hello(ExecutorHello),
    HelloAck(ExecutorHelloAck),
    Heartbeat(ExecutorHeartbeat),
    HeartbeatAck(ExecutorHeartbeatAck),
    Invoke(ExecutorInvoke),
    Cancel(ExecutorCancel),
    Progress(ExecutorProgress),
    Completed(ExecutorCompleted),
    Failed(ExecutorFailed),
    /// Stage Core-side context files inside the executor workspace.
    Materialize(ExecutorMaterialize),
    /// Result of a materialize request.
    Materialized(ExecutorMaterialized),
    /// Ask the executor to materialize its workspace root and report it.
    PrepareWorkspace(ExecutorPrepareWorkspace),
    WorkspacePrepared(ExecutorWorkspacePrepared),
    /// Protocol-level failure that ends the connection.
    Fatal(ExecutorFatal),
}

/// Enrollment request authenticated by a short-lived one-time ticket.
///
/// The CSR carries the device key; Core signs it and records the resulting
/// certificate fingerprint on the device row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecutorEnroll {
    pub token: String,
    pub protocol: u32,
    pub device_id: DeviceId,
    pub workspace_id: WorkspaceId,
    pub name: String,
    pub platform: String,
    pub version: String,
    pub capabilities: Vec<String>,
    pub csr_pem: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecutorEnrolled {
    pub device_id: DeviceId,
    /// Leaf certificate PEM signed by the Core executor CA.
    pub certificate_pem: String,
    /// Executor CA certificate PEM the device must trust for reconnects.
    pub ca_pem: String,
    /// Unix seconds at which the leaf certificate expires.
    pub expires_at: i64,
    /// Hex X.509 serial number, echoed so clients can log rotation.
    #[serde(default)]
    pub serial: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecutorHello {
    pub protocol: u32,
    pub device_id: DeviceId,
    pub workspace_id: WorkspaceId,
    pub name: String,
    pub platform: String,
    pub version: String,
    /// Tools this executor can run, e.g. `["fs.read", "shell.exec"]`.
    pub capabilities: Vec<String>,
    /// Absolute root the executor confines file/process work to. Informational
    /// on Core; Core never trusts it for policy decisions.
    pub workspace_root: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecutorHelloAck {
    pub accepted: bool,
    pub session_id: String,
    pub protocol: u32,
    pub heartbeat_secs: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecutorHeartbeat {
    /// Executor monotonic-ish sequence, used to spot stale connections.
    pub seq: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_calls: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecutorHeartbeatAck {
    pub seq: u64,
    /// Unix milliseconds; lets the executor detect a clock-skewed Core.
    pub ts: i64,
}

/// Core asks the executor to run one tool call.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecutorInvoke {
    pub call_id: String,
    pub workspace_id: WorkspaceId,
    pub task_id: TaskId,
    pub run_id: RunId,
    pub tool: String,
    pub arguments: Value,
    /// Wall-clock budget enforced on both sides.
    pub timeout_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecutorCancel {
    pub call_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecutorProgress {
    pub call_id: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub percent: Option<f32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecutorCompleted {
    pub call_id: String,
    pub output: ExecutorToolOutput,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecutorFailed {
    pub call_id: String,
    pub error: ExecutorToolError,
}

/// Wire mirror of `sbot_tools::ToolOutput`; kept dependency-free so the
/// protocol crate does not pull the tool runtime into every client.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecutorToolOutput {
    pub content: String,
    pub metadata: Value,
    pub affected: Option<String>,
    pub preview: Option<String>,
    pub reversible: bool,
    pub compensator: Option<String>,
    pub cost_micros: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecutorToolError {
    /// Stable kind (`invalid_arguments`, `permission_denied`, `cancelled`, …)
    /// so Core can rebuild a `ToolError` without parsing prose.
    pub kind: String,
    pub message: String,
    /// `ToolError::code()` from the executor side.
    pub code: u32,
}

/// One Core-side file staged into the executor workspace.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecutorMaterializedFile {
    /// Workspace-relative destination; parent directories are created.
    pub path: String,
    /// UTF-8 body. Binary context sources are not materialized.
    pub content: String,
}

/// Stage context-pack sources before a device-bound task starts.
///
/// The executor never overwrites a different local file: it reports those
/// paths as rejected so a device-side edit is not silently discarded.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecutorMaterialize {
    pub request_id: String,
    pub workspace_id: WorkspaceId,
    pub task_id: TaskId,
    pub files: Vec<ExecutorMaterializedFile>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecutorMaterialized {
    pub request_id: String,
    pub written: u64,
    pub skipped: u64,
    pub rejected: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecutorPrepareWorkspace {
    pub workspace_root: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecutorWorkspacePrepared {
    pub workspace_root: String,
    pub writable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecutorFatal {
    pub code: String,
    pub message: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn frames_round_trip_with_type_tag() {
        let invoke = ExecutorFrame::Invoke(ExecutorInvoke {
            call_id: "call_1".to_owned(),
            workspace_id: WorkspaceId::new(),
            task_id: TaskId::new(),
            run_id: RunId::new(),
            tool: "fs.read".to_owned(),
            arguments: json!({"path": "README.md"}),
            timeout_ms: 30_000,
        });
        let encoded = serde_json::to_value(&invoke).expect("encode");
        assert_eq!(encoded["type"], "invoke");
        let decoded: ExecutorFrame = serde_json::from_value(encoded).expect("decode");
        assert_eq!(decoded, invoke);
    }

    #[test]
    fn completed_output_mirrors_tool_output() {
        let frame = ExecutorFrame::Completed(ExecutorCompleted {
            call_id: "call_1".to_owned(),
            output: ExecutorToolOutput {
                content: "hello".to_owned(),
                metadata: json!({"bytes": 5}),
                affected: None,
                preview: None,
                reversible: false,
                compensator: None,
                cost_micros: 0,
            },
        });
        let encoded = serde_json::to_string(&frame).expect("encode");
        assert!(encoded.contains("\"type\":\"completed\""));
        assert!(encoded.contains("\"content\":\"hello\""));
    }

    #[test]
    fn hello_ack_reason_is_optional() {
        let ack = ExecutorHelloAck {
            accepted: false,
            session_id: "s1".to_owned(),
            protocol: EXECUTOR_PROTOCOL_VERSION,
            heartbeat_secs: 10,
            reason: Some("unknown device".to_owned()),
        };
        let value = serde_json::to_value(&ack).expect("encode");
        assert_eq!(value["accepted"], false);
        assert_eq!(value["reason"], "unknown device");
    }
}
