//! Contract tests for the JSON-RPC wire format.
//!
//! Every client (CLI, web console, remote browser) and the server share these
//! types. These tests pin the JSON-RPC 2.0 envelope: ids survive a round-trip,
//! a response carries exactly one of `result`/`error`, and arbitrary params do
//! not change the framing.

use proptest::prelude::*;
use sbot_protocol::{JSONRPC_VERSION, Push, Request, RequestId, Response, RpcError};
use serde_json::{Value, json};

fn request_id_strategy() -> impl Strategy<Value = RequestId> {
    prop_oneof![
        3 => any::<i64>().prop_map(RequestId::Number),
        4 => prop::collection::vec(any::<char>(), 0..=32)
            .prop_map(String::from_iter)
            .prop_map(RequestId::String),
        1 => Just(RequestId::Null),
    ]
}

/// Arbitrary JSON values bounded in depth/size so shrinking stays fast.
fn json_strategy() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::Bool),
        any::<i64>().prop_map(Value::from),
        prop::collection::vec(any::<char>(), 0..=24)
            .prop_map(String::from_iter)
            .prop_map(Value::String),
    ];
    leaf.prop_recursive(3, 32, 4, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..=3).prop_map(Value::Array),
            prop::collection::vec(("[a-zA-Z0-9_.-]{0,12}", inner), 0..=3)
                .prop_map(|entries| Value::Object(entries.into_iter().collect())),
        ]
    })
}

fn rpc_error_strategy() -> impl Strategy<Value = RpcError> {
    (
        any::<i64>(),
        prop::collection::vec(any::<char>(), 0..=64).prop_map(String::from_iter),
        prop::option::of(json_strategy()),
    )
        .prop_map(|(code, message, data)| match data {
            Some(data) => RpcError::new(code, message).with_data(data),
            None => RpcError::new(code, message),
        })
}

proptest! {
    #[test]
    fn request_round_trip_preserves_envelope(
        id in request_id_strategy(),
        method in "[a-z][a-zA-Z0-9_.]{0,48}",
        params in json_strategy(),
    ) {
        let request = Request::new(id.clone(), method.clone(), params.clone());
        prop_assert_eq!(&request.jsonrpc, JSONRPC_VERSION);

        let wire = serde_json::to_string(&request).expect("serialize request");
        let decoded: Request = serde_json::from_str(&wire).expect("deserialize request");
        prop_assert_eq!(&decoded.id, &id);
        prop_assert_eq!(&decoded.method, &method);
        prop_assert_eq!(&decoded.params, &params);
        prop_assert_eq!(&decoded, &request);

        let object = serde_json::to_value(&request).expect("request as value");
        prop_assert!(object.get("jsonrpc").is_some());
        prop_assert!(object.get("id").is_some());
        prop_assert!(object.get("method").is_some());
        prop_assert!(object.get("params").is_some());
    }

    #[test]
    fn success_response_carries_result_only(
        id in request_id_strategy(),
        result in json_strategy(),
    ) {
        let response = Response::success(id.clone(), result.clone());
        let value = serde_json::to_value(&response).expect("success response");
        prop_assert!(value.get("result").is_some(), "result must be present");
        prop_assert!(value.get("error").is_none(), "error must be omitted");
        prop_assert_eq!(value.get("jsonrpc"), Some(&json!(JSONRPC_VERSION)));

        let decoded: Response = serde_json::from_value(value).expect("decode success");
        prop_assert_eq!(decoded.id, id);
        // `Option<Value>` cannot distinguish `null` from an absent member, so
        // a null result decodes as `None`. Every non-null result is exact.
        let expected_result = if result.is_null() { None } else { Some(result) };
        prop_assert_eq!(decoded.result, expected_result);
        prop_assert!(decoded.error.is_none());
    }

    #[test]
    fn error_response_carries_error_only(
        id in request_id_strategy(),
        error in rpc_error_strategy(),
    ) {
        let response = Response::failure(id.clone(), error.clone());
        let value = serde_json::to_value(&response).expect("error response");
        prop_assert!(value.get("error").is_some(), "error must be present");
        prop_assert!(value.get("result").is_none(), "result must be omitted");
        prop_assert_eq!(value.get("jsonrpc"), Some(&json!(JSONRPC_VERSION)));

        let decoded: Response = serde_json::from_value(value).expect("decode error");
        prop_assert_eq!(decoded.id, id);
        // Same null collapse as `result`: `data: null` decodes as no data.
        let mut expected_error = error;
        if expected_error.data.as_ref().is_some_and(Value::is_null) {
            expected_error.data = None;
        }
        prop_assert_eq!(decoded.error, Some(expected_error));
        prop_assert!(decoded.result.is_none());
    }

    #[test]
    fn push_round_trips_without_id(
        method in "[a-z][a-zA-Z0-9_.]{0,48}",
        params in json_strategy(),
    ) {
        let push = Push::new(method.clone(), params.clone());
        let value = serde_json::to_value(&push).expect("push as value");
        prop_assert!(value.get("id").is_none(), "pushes are notifications");
        let decoded: Push = serde_json::from_value(value).expect("decode push");
        prop_assert_eq!(decoded.method, method);
        prop_assert_eq!(decoded.params, params);
        prop_assert_eq!(decoded.jsonrpc, JSONRPC_VERSION);
    }

    #[test]
    fn untagged_request_ids_are_unambiguous(
        number in any::<i64>(),
        text in prop::collection::vec(any::<char>(), 0..=32).prop_map(String::from_iter),
    ) {
        let numeric = serde_json::to_value(RequestId::Number(number)).unwrap();
        prop_assert_eq!(&numeric, &json!(number));
        let decoded: RequestId = serde_json::from_value(numeric).expect("numeric id");
        prop_assert_eq!(decoded, RequestId::Number(number));

        let textual = serde_json::to_value(RequestId::String(text.clone())).unwrap();
        prop_assert_eq!(&textual, &json!(text));
        let decoded: RequestId = serde_json::from_value(textual).expect("string id");
        prop_assert_eq!(decoded, RequestId::String(text));

        let null: RequestId = serde_json::from_value(Value::Null).expect("null id");
        prop_assert_eq!(null, RequestId::Null);
    }
}

#[test]
fn documented_error_codes_are_stable() {
    use sbot_protocol::{app_codes, rpc};
    assert_eq!(
        [
            rpc::PARSE_ERROR,
            rpc::INVALID_REQUEST,
            rpc::METHOD_NOT_FOUND,
            rpc::INVALID_PARAMS,
            rpc::INTERNAL_ERROR,
        ],
        [-32700, -32600, -32601, -32602, -32603]
    );
    assert_eq!(
        [
            app_codes::BAD_PARAMS,
            app_codes::UNAUTHENTICATED,
            app_codes::TOKEN_EXPIRED,
            app_codes::POLICY_DENIED,
            app_codes::NOT_CONTROLLER,
            app_codes::NOT_FOUND,
            app_codes::CONFLICT,
            app_codes::INVALID_TRANSITION,
            app_codes::RATE_LIMITED,
            app_codes::INTERNAL,
        ],
        [
            40001, 40101, 40102, 40301, 40350, 40401, 40901, 40902, 42901, 50001
        ]
    );
}

#[test]
fn method_not_found_error_preserves_the_method_name() {
    let error = RpcError::method_not_found("task.unknown");
    assert_eq!(error.code, sbot_protocol::METHOD_NOT_FOUND);
    assert!(error.message.contains("task.unknown"));
    assert!(error.data.is_none());
}
