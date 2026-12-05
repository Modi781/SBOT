//! SBOT wire protocol: JSON-RPC 2.0 framing, method names and payload types.
//!
//! The local CLI, web console and remote mobile browser all use this same
//! WebSocket + JSON-RPC contract. There is deliberately no SSE dependency.

pub mod executor;
pub mod methods;
pub mod params;
pub mod rpc;

pub use methods::*;
pub use rpc::{
    INVALID_PARAMS, INVALID_REQUEST, JSONRPC_VERSION, METHOD_NOT_FOUND, PARSE_ERROR, Push, Request,
    RequestId, Response, RpcError, app_codes,
};

use sbot_domain::{EventEnvelope, EventKind};

/// Build the push notification for an event envelope using documented methods.
pub fn event_push(envelope: &EventEnvelope) -> Push {
    let method = methods::push_method(envelope.kind);
    let params = if method == methods::EVENT_PUSH {
        serde_json::to_value(envelope).unwrap_or_else(|_| serde_json::json!({}))
    } else {
        serde_json::json!({
            "seq": envelope.seq,
            "kind": envelope.kind,
            "aggregate_id": envelope.aggregate_id,
            "ts": envelope.ts,
            "event": envelope,
        })
    };
    Push::new(method, params)
}

/// Build a heartbeat push.
pub fn heartbeat(latest_seq: u64) -> Push {
    Push::new(
        methods::HEARTBEAT,
        serde_json::json!({"latest_seq": latest_seq}),
    )
}

/// Whether an event should be pushed to clients immediately.
pub fn is_client_visible(kind: EventKind) -> bool {
    !matches!(
        kind,
        EventKind::OutboxQueued | EventKind::OutboxSent | EventKind::TriggerDuplicate
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use sbot_domain::{EventEnvelope, WorkspaceId};

    #[test]
    fn event_push_uses_documented_method() {
        let envelope = EventEnvelope::new(
            WorkspaceId::new(),
            1,
            EventKind::ApprovalRequested,
            "apr_1",
            serde_json::json!({}),
        );
        let push = event_push(&envelope);
        assert_eq!(push.method, "approval.requested");
        assert_eq!(push.params["seq"], 1);
    }
}
