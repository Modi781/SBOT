//! On-demand reader for spilled context regions.
//!
//! When the engine's context budget is exceeded, a region body is written to
//! `.sbot/context/<id>.txt` and the prompt carries an inline prefix plus a
//! notice. `read_object` continues reading that object by id and character
//! offset. IDs are restricted to lowercase hex so they cannot traverse paths.

use serde::Deserialize;
use serde_json::{Value, json};

use sbot_domain::RiskLevel;

use super::parse_args;
use crate::context::ToolContext;
use crate::error::ToolError;
use crate::tool::Tool;
use crate::types::{ToolOutput, ToolStart};

const READ_OBJECT_NAME: &str = "read_object";
/// Spill files live here relative to the workspace root. Kept in sync with
/// `sbot_engine::budget::CONTEXT_DIR` without depending on the engine crate.
const CONTEXT_DIR: &str = ".sbot/context";
const DEFAULT_MAX_CHARS: usize = 8_000;
const MAX_MAX_CHARS: usize = 32_000;
const ID_MIN_CHARS: usize = 8;
const ID_MAX_CHARS: usize = 64;

#[derive(Debug, Default, Clone, Copy)]
pub struct ReadObjectTool;

impl ReadObjectTool {
    pub const fn new() -> Self {
        Self
    }
}

#[derive(Debug, Deserialize)]
struct ReadObjectArgs {
    id: String,
    #[serde(default)]
    offset: Option<u64>,
    #[serde(default)]
    max_chars: Option<usize>,
}

/// Spill ids are 32 lowercase hex chars; accept any 8..=64 lowercase hex run.
fn valid_id(id: &str) -> bool {
    (ID_MIN_CHARS..=ID_MAX_CHARS).contains(&id.len())
        && id
            .as_bytes()
            .iter()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

#[async_trait::async_trait]
impl Tool for ReadObjectTool {
    fn name(&self) -> &str {
        READ_OBJECT_NAME
    }

    fn description(&self) -> &str {
        "Read a context object that was spilled to .sbot/context because the context budget \
         was exceeded. Use the id and offset from the [context spilled: ...] notice."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "id": {
                    "type": "string",
                    "description": "Spill id from a [context spilled: ...] notice (lowercase hex)."
                },
                "offset": {
                    "type": "integer",
                    "minimum": 0,
                    "description": "Character offset to start reading from; defaults to 0."
                },
                "max_chars": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": MAX_MAX_CHARS,
                    "description": "Maximum characters to return; defaults to 8000."
                }
            },
            "required": ["id"],
            "additionalProperties": false
        })
    }

    fn risk(&self, _args: &Value) -> RiskLevel {
        RiskLevel::R0
    }

    async fn start(&self, ctx: ToolContext, args: Value) -> Result<ToolStart, ToolError> {
        let args: ReadObjectArgs = parse_args(READ_OBJECT_NAME, args)?;
        if !valid_id(&args.id) {
            return Err(ToolError::invalid(
                READ_OBJECT_NAME,
                "id must be 8-64 lowercase hex characters",
            ));
        }
        let offset = args.offset.unwrap_or(0);
        let offset = usize::try_from(offset).map_err(|_| {
            ToolError::invalid(READ_OBJECT_NAME, format!("offset {offset} is too large"))
        })?;
        let max_chars = args.max_chars.unwrap_or(DEFAULT_MAX_CHARS);
        if !(1..=MAX_MAX_CHARS).contains(&max_chars) {
            return Err(ToolError::invalid(
                READ_OBJECT_NAME,
                format!("max_chars must be between 1 and {MAX_MAX_CHARS}"),
            ));
        }

        let relative = format!("{CONTEXT_DIR}/{}.txt", args.id);
        let context_dir = ctx.workspace_root.join(CONTEXT_DIR);
        let canonical_dir = match tokio::fs::canonicalize(&context_dir).await {
            Ok(dir) => dir,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Err(ToolError::NotFound(relative));
            }
            Err(err) => return Err(ToolError::io(context_dir.display().to_string(), err)),
        };
        let path = context_dir.join(format!("{}.txt", args.id));
        let canonical = match tokio::fs::canonicalize(&path).await {
            Ok(path) => path,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Err(ToolError::NotFound(relative));
            }
            Err(err) => return Err(ToolError::io(relative.clone(), err)),
        };
        // Defense in depth: even though ids are hex-only, refuse any file that
        // resolves outside the spill directory (e.g. via a symlink).
        if !canonical.starts_with(&canonical_dir) {
            return Err(ToolError::PathOutsideWorkspace {
                path: canonical.display().to_string(),
            });
        }
        let metadata = tokio::fs::metadata(&canonical)
            .await
            .map_err(|err| ToolError::io(relative.clone(), err))?;
        if !metadata.is_file() {
            return Err(ToolError::invalid(
                READ_OBJECT_NAME,
                format!("not a regular file: {relative}"),
            ));
        }

        let text = tokio::fs::read_to_string(&canonical)
            .await
            .map_err(|err| ToolError::io(relative, err))?;
        let total_chars = text.chars().count();
        if offset > total_chars {
            return Err(ToolError::invalid(
                READ_OBJECT_NAME,
                format!("offset {offset} exceeds total_chars {total_chars}"),
            ));
        }
        let end = offset.saturating_add(max_chars).min(total_chars);
        let content: String = text.chars().skip(offset).take(end - offset).collect();
        let eof = end >= total_chars;
        let next_offset = if eof { None } else { Some(end as u64) };
        let refs = tokio::fs::read_to_string(context_dir.join(format!("{}.json", args.id)))
            .await
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .and_then(|value| value.get("refs").cloned())
            .unwrap_or_else(|| json!([]));

        Ok(ToolStart::Completed(
            ToolOutput::new(content).with_metadata(json!({
                "id": args.id,
                "offset": offset,
                "total_chars": total_chars,
                "next_offset": next_offset,
                "eof": eof,
                "refs": refs,
            })),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    const ID: &str = "0123456789abcdef0123456789abcdef";

    async fn setup(content: &str) -> (TempDir, ToolContext) {
        let dir = TempDir::new().expect("tempdir");
        let context_dir = dir.path().join(CONTEXT_DIR);
        tokio::fs::create_dir_all(&context_dir)
            .await
            .expect("context dir");
        tokio::fs::write(context_dir.join(format!("{ID}.txt")), content)
            .await
            .expect("spill file");
        let ctx = ToolContext::new(dir.path()).expect("context");
        (dir, ctx)
    }

    async fn read(ctx: ToolContext, args: Value) -> Result<ToolOutput, ToolError> {
        match ReadObjectTool::new().start(ctx, args).await? {
            ToolStart::Completed(output) => Ok(output),
            ToolStart::Started { .. } => panic!("read_object completes inline"),
        }
    }

    #[tokio::test]
    async fn full_read_returns_whole_object() {
        let (_dir, ctx) = setup("hello world").await;
        let output = read(ctx, json!({ "id": ID })).await.expect("read");
        assert_eq!(output.content, "hello world");
        assert_eq!(output.metadata["offset"].as_u64(), Some(0));
        assert_eq!(output.metadata["total_chars"].as_u64(), Some(11));
        assert_eq!(output.metadata["next_offset"], Value::Null);
        assert_eq!(output.metadata["eof"].as_bool(), Some(true));
    }

    #[tokio::test]
    async fn continuation_offset_reads_tail() {
        let (_dir, ctx) = setup("abcdef").await;
        let output = read(
            ctx.clone(),
            json!({ "id": ID, "offset": 2, "max_chars": 2 }),
        )
        .await
        .expect("read");
        assert_eq!(output.content, "cd");
        assert_eq!(output.metadata["next_offset"].as_u64(), Some(4));
        assert_eq!(output.metadata["eof"].as_bool(), Some(false));

        let output = read(ctx.clone(), json!({ "id": ID, "offset": 4 }))
            .await
            .expect("read");
        assert_eq!(output.content, "ef");
        assert_eq!(output.metadata["eof"].as_bool(), Some(true));
    }

    #[tokio::test]
    async fn max_chars_counts_unicode_characters() {
        let (_dir, ctx) = setup("héllo").await;
        let output = read(ctx, json!({ "id": ID, "offset": 1, "max_chars": 2 }))
            .await
            .expect("read");
        assert_eq!(output.content, "él");
        assert_eq!(output.metadata["total_chars"].as_u64(), Some(5));
    }

    #[tokio::test]
    async fn missing_file_is_not_found() {
        let dir = TempDir::new().expect("tempdir");
        let context_dir = dir.path().join(CONTEXT_DIR);
        tokio::fs::create_dir_all(&context_dir)
            .await
            .expect("context dir");
        let ctx = ToolContext::new(dir.path()).expect("context");
        let err = read(ctx, json!({ "id": ID })).await.expect_err("missing");
        assert!(matches!(err, ToolError::NotFound(_)), "{err:?}");
    }

    #[tokio::test]
    async fn invalid_ids_are_rejected() {
        let (_dir, ctx) = setup("data").await;
        for id in ["../x", "abc", "ABC12345", "0123456789ABCDEF"] {
            let err = read(ctx.clone(), json!({ "id": id }))
                .await
                .expect_err("invalid id");
            assert!(
                matches!(err, ToolError::InvalidArguments { .. }),
                "{id}: {err:?}"
            );
        }
    }

    #[tokio::test]
    async fn offset_beyond_eof_is_rejected() {
        let (_dir, ctx) = setup("abc").await;
        let err = read(ctx, json!({ "id": ID, "offset": 4 }))
            .await
            .expect_err("offset past eof");
        assert!(matches!(err, ToolError::InvalidArguments { .. }), "{err:?}");
    }
}
