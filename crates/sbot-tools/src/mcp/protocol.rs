//! MCP/JSON-RPC wire helpers: request builders, response parsing and mapping
//! of MCP content blocks into the tool runtime's normalized output.

use sbot_domain::RiskLevel;
use serde_json::{Map, Value, json};

use super::error::McpError;
use super::{McpCallResult, McpServerInfo, McpToolSpec};

/// MCP protocol revision spoken by this client.
pub const PROTOCOL_VERSION: &str = "2024-11-05";

const MAX_DESCRIPTION_CHARS: usize = 16 * 1024;

/// `clientInfo` reported during `initialize`.
pub(crate) fn client_info() -> Value {
    json!({
        "name": "sbot",
        "version": env!("CARGO_PKG_VERSION"),
    })
}

pub(crate) fn initialize_request(id: u64) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "initialize",
        "params": {
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": client_info(),
        }
    })
}

pub(crate) fn initialized_notification() -> Value {
    json!({
        "jsonrpc": "2.0",
        "method": "notifications/initialized",
    })
}

pub(crate) fn tools_list_request(id: u64, cursor: Option<&str>) -> Value {
    let params = cursor.map_or_else(|| json!({}), |cursor| json!({ "cursor": cursor }));
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "tools/list",
        "params": params,
    })
}

pub(crate) fn tools_call_request(id: u64, name: &str, arguments: &Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "tools/call",
        "params": {
            "name": name,
            "arguments": arguments,
        }
    })
}

/// Fallback schema for tools that do not declare an `inputSchema`.
pub(crate) fn default_input_schema() -> Value {
    json!({ "type": "object", "properties": {} })
}

/// Extract the `result` member of a JSON-RPC response, mapping an `error`
/// member to [`McpError::Rpc`].
pub(crate) fn rpc_result(server: &str, response: &Value) -> Result<Value, McpError> {
    if let Some(error) = response.get("error") {
        let code = error.get("code").and_then(Value::as_i64).unwrap_or(-32603);
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("unknown server error")
            .to_owned();
        let data = error.get("data").cloned();
        return Err(McpError::Rpc {
            server: server.to_owned(),
            code,
            message,
            data,
        });
    }
    response.get("result").cloned().ok_or_else(|| {
        McpError::protocol(server, "JSON-RPC response carries neither result nor error")
    })
}

pub(crate) fn parse_server_info(server: &str, result: &Value) -> Result<McpServerInfo, McpError> {
    let object = result
        .as_object()
        .ok_or_else(|| McpError::protocol(server, "initialize result must be an object"))?;
    let protocol_version = object
        .get("protocolVersion")
        .and_then(Value::as_str)
        .ok_or_else(|| McpError::protocol(server, "initialize result is missing protocolVersion"))?
        .to_owned();
    let capabilities = object
        .get("capabilities")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let server_info = object.get("serverInfo");
    let name = server_info
        .and_then(|info| info.get("name"))
        .and_then(Value::as_str)
        .unwrap_or(server)
        .to_owned();
    let version = server_info
        .and_then(|info| info.get("version"))
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_owned();
    let instructions = object
        .get("instructions")
        .and_then(Value::as_str)
        .map(str::to_owned);
    Ok(McpServerInfo {
        name,
        version,
        protocol_version,
        capabilities,
        instructions,
    })
}

pub(crate) fn parse_tool_list(
    server: &str,
    result: &Value,
) -> Result<(Vec<McpToolSpec>, Option<String>), McpError> {
    let object = result
        .as_object()
        .ok_or_else(|| McpError::protocol(server, "tools/list result must be an object"))?;
    let tools = object
        .get("tools")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            McpError::protocol(server, "tools/list result is missing the tools array")
        })?;
    let mut specs = Vec::with_capacity(tools.len());
    for tool in tools {
        let tool_object = tool
            .as_object()
            .ok_or_else(|| McpError::protocol(server, "tool entry must be an object"))?;
        let name = tool_object
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .ok_or_else(|| McpError::protocol(server, "tool entry is missing a name"))?
            .to_owned();
        let description = tool_object
            .get("description")
            .or_else(|| tool_object.get("title"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        let description = truncate_chars(description, MAX_DESCRIPTION_CHARS);
        let input_schema = tool_object
            .get("inputSchema")
            .filter(|schema| schema.is_object())
            .cloned()
            .unwrap_or_else(default_input_schema);
        let annotations = tool_object
            .get("annotations")
            .filter(|annotations| annotations.is_object())
            .cloned()
            .unwrap_or_else(|| json!({}));
        specs.push(McpToolSpec {
            name,
            description,
            input_schema,
            risk: risk_from_annotations(&annotations),
            annotations,
        });
    }
    let next_cursor = object
        .get("nextCursor")
        .and_then(Value::as_str)
        .filter(|cursor| !cursor.is_empty())
        .map(str::to_owned);
    Ok((specs, next_cursor))
}

/// Map MCP tool annotations to the local risk scale.
///
/// - `readOnlyHint: true` -> R0
/// - `destructiveHint: true` -> R3 (wins if both hints are present)
/// - anything undeclared -> R2: extensions never get the benefit of the doubt.
pub fn risk_from_annotations(annotations: &Value) -> RiskLevel {
    let destructive = annotations
        .get("destructiveHint")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if destructive {
        return RiskLevel::R3;
    }
    let read_only = annotations
        .get("readOnlyHint")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if read_only {
        RiskLevel::R0
    } else {
        RiskLevel::R2
    }
}

/// Sanitize one adapter-name component, replacing every character outside
/// `[A-Za-z0-9_-]` with `_`.
pub fn sanitize_tool_component(value: &str) -> String {
    value
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || character == '_' || character == '-' {
                character
            } else {
                '_'
            }
        })
        .collect()
}

/// Stable registry name for an MCP tool: `mcp.<server>.<tool>`.
pub fn tool_adapter_name(server: &str, tool: &str) -> String {
    format!(
        "mcp.{}.{}",
        sanitize_tool_component(server),
        sanitize_tool_component(tool)
    )
}

pub(crate) fn parse_call_result(server: &str, result: Value) -> Result<McpCallResult, McpError> {
    let object = result
        .as_object()
        .ok_or_else(|| McpError::protocol(server, "tools/call result must be an object"))?;
    let is_error = object
        .get("isError")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let mut parts: Vec<String> = Vec::new();
    let mut content_types: Vec<String> = Vec::new();
    let mut images: Vec<Value> = Vec::new();
    let mut resources: Vec<Value> = Vec::new();
    let mut resource_links: Vec<Value> = Vec::new();

    if let Some(content) = object.get("content") {
        let blocks = content
            .as_array()
            .ok_or_else(|| McpError::protocol(server, "tools/call content must be an array"))?;
        for (index, block) in blocks.iter().enumerate() {
            let Some(block) = block.as_object() else {
                tracing::debug!(
                    target: "sbot_tools::mcp",
                    server,
                    index,
                    "ignoring non-object MCP content block"
                );
                continue;
            };
            let kind = block
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            if !content_types.iter().any(|seen| seen == kind) {
                content_types.push(kind.to_owned());
            }
            match kind {
                "text" => {
                    if let Some(text) = block.get("text").and_then(Value::as_str) {
                        parts.push(text.to_owned());
                    }
                }
                "image" => images.push(image_metadata(block)),
                "resource" => {
                    if let Some(resource) = block.get("resource").and_then(Value::as_object) {
                        let text = resource.get("text").and_then(Value::as_str);
                        let blob = resource.get("blob").and_then(Value::as_str);
                        if let Some(text) = text {
                            parts.push(text.to_owned());
                        }
                        resources.push(resource_metadata(resource, text.is_some(), blob.is_some()));
                    }
                }
                "resource_link" => {
                    let mut link = Map::new();
                    link.insert(
                        "uri".to_owned(),
                        Value::String(
                            block
                                .get("uri")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_owned(),
                        ),
                    );
                    copy_str(block, "name", &mut link, "name");
                    copy_str(block, "mimeType", &mut link, "mime_type");
                    resource_links.push(Value::Object(link));
                }
                _ => {}
            }
        }
    }

    // The model needs some signal when the result is purely binary/links.
    if parts.is_empty() {
        for image in &images {
            parts.push(format!(
                "[image: {}, {} bytes]",
                image
                    .get("mime_type")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown"),
                image.get("bytes").and_then(Value::as_u64).unwrap_or(0)
            ));
        }
        for resource in &resources {
            parts.push(format!(
                "[resource: {}]",
                resource.get("uri").and_then(Value::as_str).unwrap_or("")
            ));
        }
        for link in &resource_links {
            parts.push(format!(
                "[resource_link: {}]",
                link.get("uri").and_then(Value::as_str).unwrap_or("")
            ));
        }
    }

    let mut metadata = Map::new();
    metadata.insert("content_types".to_owned(), json!(content_types));
    if !images.is_empty() {
        metadata.insert("images".to_owned(), json!(images));
    }
    if !resources.is_empty() {
        metadata.insert("resources".to_owned(), json!(resources));
    }
    if !resource_links.is_empty() {
        metadata.insert("resource_links".to_owned(), json!(resource_links));
    }

    Ok(McpCallResult {
        content: parts.join("\n"),
        is_error,
        metadata: Value::Object(metadata),
        raw: result,
    })
}

fn image_metadata(block: &Map<String, Value>) -> Value {
    let mime_type = block
        .get("mimeType")
        .and_then(Value::as_str)
        .unwrap_or("application/octet-stream");
    let bytes = block
        .get("data")
        .and_then(Value::as_str)
        .map(base64_decoded_len)
        .unwrap_or(0);
    json!({ "mime_type": mime_type, "bytes": bytes })
}

fn resource_metadata(resource: &Map<String, Value>, has_text: bool, has_blob: bool) -> Value {
    let mut record = Map::new();
    record.insert(
        "uri".to_owned(),
        Value::String(
            resource
                .get("uri")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        ),
    );
    let kind = if has_text {
        "text"
    } else if has_blob {
        "blob"
    } else {
        "unknown"
    };
    record.insert("kind".to_owned(), Value::String(kind.to_owned()));
    copy_str(resource, "mimeType", &mut record, "mime_type");
    if let Some(blob) = resource.get("blob").and_then(Value::as_str) {
        record.insert("bytes".to_owned(), json!(base64_decoded_len(blob)));
    }
    Value::Object(record)
}

fn copy_str(source: &Map<String, Value>, from: &str, target: &mut Map<String, Value>, to: &str) {
    if let Some(value) = source.get(from).and_then(Value::as_str) {
        target.insert(to.to_owned(), Value::String(value.to_owned()));
    }
}

fn base64_decoded_len(data: &str) -> usize {
    let trimmed = data.trim_end_matches('=');
    (trimmed.len() * 3) / 4
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    text.chars().take(max_chars).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_list_defaults_schema_and_maps_annotations() {
        let result = json!({
            "tools": [
                {
                    "name": "read_it",
                    "description": "read",
                    "annotations": { "readOnlyHint": true },
                },
                {
                    "name": "delete_it",
                    "inputSchema": { "type": "object" },
                    "annotations": { "destructiveHint": true },
                },
                { "name": "mystery" }
            ]
        });
        let (tools, next) = parse_tool_list("srv", &result).unwrap();
        assert!(next.is_none());
        assert_eq!(tools.len(), 3);
        assert_eq!(tools[0].risk, RiskLevel::R0);
        assert_eq!(tools[0].description, "read");
        assert_eq!(tools[0].input_schema, default_input_schema());
        assert_eq!(tools[1].risk, RiskLevel::R3);
        assert_eq!(tools[1].input_schema, json!({ "type": "object" }));
        assert_eq!(tools[2].risk, RiskLevel::R2);
        assert_eq!(tools[2].description, "");
    }

    #[test]
    fn call_result_concatenates_text_and_summarizes_media() {
        let result = json!({
            "content": [
                { "type": "text", "text": "first" },
                { "type": "text", "text": "second" },
                { "type": "image", "mimeType": "image/png", "data": "aGVsbG8=" },
                {
                    "type": "resource",
                    "resource": { "uri": "file:///a.txt", "mimeType": "text/plain", "text": "body" }
                },
                {
                    "type": "resource",
                    "resource": { "uri": "file:///b.bin", "mimeType": "application/octet-stream", "blob": "aGVsbG8=" }
                },
                {
                    "type": "resource_link",
                    "uri": "https://example.com/x",
                    "name": "x",
                    "mimeType": "text/html"
                }
            ],
            "isError": true
        });
        let parsed = parse_call_result("srv", result).unwrap();
        assert_eq!(parsed.content, "first\nsecond\nbody");
        assert!(parsed.is_error);
        assert_eq!(
            parsed.metadata["content_types"],
            json!(["text", "image", "resource", "resource_link"])
        );
        assert_eq!(parsed.metadata["images"][0]["bytes"], 5);
        assert_eq!(parsed.metadata["resources"][0]["kind"], "text");
        assert_eq!(parsed.metadata["resources"][1]["kind"], "blob");
        assert_eq!(
            parsed.metadata["resource_links"][0]["uri"],
            "https://example.com/x"
        );
    }

    #[test]
    fn call_result_without_text_uses_summaries() {
        let result = json!({
            "content": [
                { "type": "image", "mimeType": "image/png", "data": "aGVsbG8=" },
                { "type": "resource_link", "uri": "https://example.com" }
            ]
        });
        let parsed = parse_call_result("srv", result).unwrap();
        assert_eq!(
            parsed.content,
            "[image: image/png, 5 bytes]\n[resource_link: https://example.com]"
        );
    }

    #[test]
    fn rpc_error_is_mapped() {
        let response = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "error": { "code": -32001, "message": "nope", "data": { "detail": 1 } }
        });
        let error = rpc_result("srv", &response).unwrap_err();
        match error {
            McpError::Rpc { code, message, .. } => {
                assert_eq!(code, -32001);
                assert_eq!(message, "nope");
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }
}
