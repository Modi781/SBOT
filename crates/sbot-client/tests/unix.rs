//! Unix-socket transport tests for the local CLI path.

#![cfg(unix)]

use sbot_client::{ClientConfig, ClientError, SbotClient};
use serde_json::json;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;

#[tokio::test]
async fn rpc_uses_the_unix_socket_and_sends_the_local_token() {
    let directory = tempfile::tempdir().expect("tempdir");
    let socket = directory.path().join("sbotd.sock");
    let listener = UnixListener::bind(&socket).expect("bind");

    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept");
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).await.expect("read");
        let envelope: serde_json::Value = serde_json::from_str(&line).expect("json");
        assert_eq!(envelope["token"], "local-secret");
        assert_eq!(envelope["request"]["method"], "workspace.list");
        let id = envelope["request"]["id"].clone();
        let response = json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {"workspaces": [{"id": "ws_1", "name": "Local"}]},
        });
        let mut writer = reader.into_inner();
        writer
            .write_all(format!("{response}\n").as_bytes())
            .await
            .expect("write");
        writer.flush().await.expect("flush");
    });

    let config = ClientConfig::builder()
        .unix_socket(&socket)
        .token("local-secret")
        .build()
        .expect("config");
    let client = SbotClient::new(config).expect("client");
    let result = client
        .rpc("workspace.list", json!({}))
        .await
        .expect("rpc result");
    assert_eq!(result["workspaces"][0]["name"], "Local");
    server.await.expect("server task");
}

#[tokio::test]
async fn rpc_maps_a_server_error_from_the_unix_socket() {
    let directory = tempfile::tempdir().expect("tempdir");
    let socket = directory.path().join("sbotd.sock");
    let listener = UnixListener::bind(&socket).expect("bind");

    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept");
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).await.expect("read");
        let envelope: serde_json::Value = serde_json::from_str(&line).expect("json");
        let id = envelope["request"]["id"].clone();
        let response = json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {"code": 40301, "message": "unauthorized"},
        });
        let mut writer = reader.into_inner();
        writer
            .write_all(format!("{response}\n").as_bytes())
            .await
            .expect("write");
        writer.flush().await.expect("flush");
    });

    let config = ClientConfig::builder()
        .unix_socket(&socket)
        .token("wrong")
        .build()
        .expect("config");
    let client = SbotClient::new(config).expect("client");
    let error = client
        .rpc("workspace.list", json!({}))
        .await
        .expect_err("expected rpc error");
    match error {
        ClientError::Rpc { code, .. } => assert_eq!(code, 40301),
        other => panic!("unexpected error: {other:?}"),
    }
    server.await.expect("server task");
}
