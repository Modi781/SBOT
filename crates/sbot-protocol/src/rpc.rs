//! JSON-RPC 2.0 framing used by local and remote clients.

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const JSONRPC_VERSION: &str = "2.0";

pub const PARSE_ERROR: i64 = -32700;
pub const INVALID_REQUEST: i64 = -32600;
pub const METHOD_NOT_FOUND: i64 = -32601;
pub const INVALID_PARAMS: i64 = -32602;
pub const INTERNAL_ERROR: i64 = -32603;

/// Domain error codes documented in ARCHITECTURE §6.5.
pub mod app_codes {
    pub const BAD_PARAMS: i64 = 40001;
    pub const UNAUTHENTICATED: i64 = 40101;
    pub const TOKEN_EXPIRED: i64 = 40102;
    pub const POLICY_DENIED: i64 = 40301;
    /// Caller is a read-only viewer and the current controller is not stale.
    pub const NOT_CONTROLLER: i64 = 40350;
    pub const NOT_FOUND: i64 = 40401;
    pub const CONFLICT: i64 = 40901;
    pub const INVALID_TRANSITION: i64 = 40902;
    pub const RATE_LIMITED: i64 = 42901;
    pub const INTERNAL: i64 = 50001;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RequestId {
    String(String),
    Number(i64),
    Null,
}

impl RequestId {
    pub fn string(value: impl Into<String>) -> Self {
        Self::String(value.into())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl RpcError {
    pub fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }

    pub fn with_data(mut self, data: Value) -> Self {
        self.data = Some(data);
        self
    }

    pub fn method_not_found(method: &str) -> Self {
        Self::new(METHOD_NOT_FOUND, format!("method not found: {method}"))
    }

    pub fn invalid_params(message: impl Into<String>) -> Self {
        Self::new(INVALID_PARAMS, message)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(INTERNAL_ERROR, message)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub jsonrpc: String,
    pub id: RequestId,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

impl Request {
    pub fn new(id: impl Into<RequestId>, method: impl Into<String>, params: Value) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_owned(),
            id: id.into(),
            method: method.into(),
            params,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Response {
    pub jsonrpc: String,
    pub id: RequestId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<RpcError>,
}

impl Response {
    pub fn success(id: RequestId, result: Value) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_owned(),
            id,
            result: Some(result),
            error: None,
        }
    }

    pub fn failure(id: RequestId, error: RpcError) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_owned(),
            id,
            result: None,
            error: Some(error),
        }
    }
}

/// Server push message (no `id`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Push {
    pub jsonrpc: String,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

impl Push {
    pub fn new(method: impl Into<String>, params: Value) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_owned(),
            method: method.into(),
            params,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_round_trips_wire_shape() {
        let raw = r#"{"jsonrpc":"2.0","id":"1","method":"task.create","params":{"title":"x"}}"#;
        let request: Request = serde_json::from_str(raw).unwrap();
        assert_eq!(request.method, "task.create");
        assert_eq!(request.jsonrpc, "2.0");
    }

    #[test]
    fn error_response_omits_result() {
        let response = Response::failure(
            RequestId::Number(7),
            RpcError::new(app_codes::POLICY_DENIED, "policy_denied"),
        );
        let raw = serde_json::to_string(&response).unwrap();
        assert!(!raw.contains("result"));
        assert!(raw.contains("40301"));
    }

    #[test]
    fn push_has_no_id_field() {
        let push = Push::new("task.updated", serde_json::json!({"seq": 1}));
        let raw = serde_json::to_string(&push).unwrap();
        assert!(!raw.contains("\"id\""));
    }
}
