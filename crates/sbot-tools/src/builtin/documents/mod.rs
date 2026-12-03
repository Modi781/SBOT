//! Document tools: DOCX, XLSX, PPTX and PDF read/write.
//!
//! Every path is resolved with [`resolve_workspace_path`], so documents are
//! confined to the workspace exactly like the filesystem tools. Reads are
//! read-only (`R0`); writes are reversible local writes (`R1`) whose backup is
//! recorded under `.sbot/undo` and can be undone with `fs.restore`.
//!
//! Formats are handled as OOXML zip packages (DOCX/XLSX/PPTX) or PDF objects;
//! no external office binaries are required. Extraction is intentionally
//! limited to the structural subset described by each tool schema:
//!
//! - DOCX: paragraph text plus simple table cell text (` | ` separated rows).
//! - XLSX: cell values (shared/inline strings, numbers, booleans, blanks).
//! - PPTX: title and body text per slide, in presentation order.
//! - PDF: literal text operators from page content streams, ASCII-oriented.

mod docx;
mod ooxml;
mod pdf;
mod pptx;
mod xlsx;

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::json;

use sbot_domain::RiskLevel;

use crate::context::ToolContext;
use crate::error::ToolError;
use crate::path::{WorkspacePath, resolve_workspace_path};

pub use docx::{DocxReadTool, DocxWriteTool};
pub use pdf::{PdfReadTool, PdfWriteTool};
pub use pptx::{PptxReadTool, PptxWriteTool};
pub use xlsx::{XlsxReadTool, XlsxWriteTool};

/// Upper bound for a document read or produced by a write.
pub(crate) const MAX_INPUT_BYTES: u64 = 20 * 1024 * 1024;
/// Upper bound for extracted text returned to the model.
pub(crate) const MAX_TEXT_BYTES: usize = 2 * 1024 * 1024;
/// Maximum worksheet rows returned by `xlsx.read`.
pub(crate) const MAX_ROWS: usize = 10_000;
/// Maximum columns returned per worksheet row.
pub(crate) const MAX_COLUMNS: usize = 256;
/// Maximum cells materialized per worksheet read.
pub(crate) const MAX_CELLS: usize = 500_000;
/// Maximum worksheets accepted per workbook read or write.
pub(crate) const MAX_SHEETS: usize = 100;
/// Maximum slides accepted per presentation read or write.
pub(crate) const MAX_SLIDES: usize = 500;
/// Maximum PDF pages inspected by `pdf.read`.
pub(crate) const MAX_PDF_PAGES: usize = 1_000;

static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// Shared metadata for a successful reversible write.
pub(crate) struct WriteOutcome {
    pub created: bool,
    pub bytes_written: usize,
    pub previous_sha256: Option<String>,
    pub previous_size: Option<usize>,
    pub backup_path: String,
}

impl WriteOutcome {
    /// Metadata fragment common to every document write result.
    pub fn metadata(&self) -> serde_json::Value {
        json!({
            "bytes_written": self.bytes_written,
            "created": self.created,
            "previous_sha256": self.previous_sha256,
            "previous_size": self.previous_size,
            "backup_path": self.backup_path,
        })
    }
}

/// Resolve a workspace path and read the whole file with the input size bound.
pub(crate) async fn read_workspace_bytes(
    ctx: &ToolContext,
    tool: &str,
    path: &str,
) -> Result<(WorkspacePath, Vec<u8>), ToolError> {
    let ws = resolve_workspace_path(&ctx.workspace_root, path)?;
    let metadata = tokio::fs::metadata(&ws.absolute).await.map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            ToolError::NotFound(ws.relative.clone())
        } else {
            ToolError::io(ws.relative.clone(), err)
        }
    })?;
    if !metadata.is_file() {
        return Err(ToolError::invalid(
            tool,
            format!("not a regular file: {}", ws.relative),
        ));
    }
    if metadata.len() > MAX_INPUT_BYTES {
        return Err(ToolError::invalid(
            tool,
            format!(
                "file is {} bytes; the maximum document size is {} bytes (20 MiB)",
                metadata.len(),
                MAX_INPUT_BYTES
            ),
        ));
    }
    let bytes = tokio::fs::read(&ws.absolute)
        .await
        .map_err(|err| ToolError::io(ws.relative.clone(), err))?;
    Ok((ws, bytes))
}

/// Validate a write destination's extension (case-insensitive).
pub(crate) fn require_extension(tool: &str, path: &str, expected: &str) -> Result<(), ToolError> {
    let actual = Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase());
    if actual.as_deref() != Some(expected) {
        return Err(ToolError::invalid(
            tool,
            format!("path must end with .{expected}: {path}"),
        ));
    }
    Ok(())
}

/// Serialize a JSON array with a byte budget, dropping trailing entries until
/// the encoded output fits. Returns `(json, entries_kept, truncated)`; the
/// result stays valid JSON even when truncated.
pub(crate) fn serialize_bounded_json<T: serde::Serialize>(
    items: &[T],
    max_bytes: usize,
) -> Result<(String, usize, bool), ToolError> {
    let text = serde_json::to_string_pretty(items)
        .map_err(|err| ToolError::Internal(format!("serialize output: {err}")))?;
    if text.len() <= max_bytes {
        return Ok((text, items.len(), false));
    }

    let mut low = 0usize;
    let mut high = items.len();
    while low < high {
        let mid = low + (high - low).div_ceil(2);
        let fits = serde_json::to_string_pretty(&items[..mid])
            .map(|candidate| candidate.len() <= max_bytes)
            .unwrap_or(false);
        if fits {
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    let text = serde_json::to_string_pretty(&items[..low])
        .map_err(|err| ToolError::Internal(format!("serialize output: {err}")))?;
    Ok((text, low, true))
}

/// Back up any previous file, then replace the destination atomically.
///
/// The backup follows the `fs.write` format (`<id>.bak` plus `<id>.json`
/// metadata), so `fs.restore` can undo the write. New files still get an empty
/// backup marker with `existed=false`; restoring it deletes the created file.
pub(crate) async fn write_reversible(
    ctx: &ToolContext,
    ws: &WorkspacePath,
    bytes: &[u8],
    tool: &str,
) -> Result<WriteOutcome, ToolError> {
    if bytes.len() as u64 > MAX_INPUT_BYTES {
        return Err(ToolError::invalid(
            tool,
            format!(
                "generated document is {} bytes; the maximum is {MAX_INPUT_BYTES}",
                bytes.len()
            ),
        ));
    }

    let previous = match tokio::fs::metadata(&ws.absolute).await {
        Ok(metadata) => {
            if !metadata.is_file() {
                return Err(ToolError::invalid(
                    tool,
                    format!("destination is not a regular file: {}", ws.relative),
                ));
            }
            if metadata.len() > MAX_INPUT_BYTES {
                return Err(ToolError::invalid(
                    tool,
                    format!(
                        "existing file is {} bytes; the backup limit is {MAX_INPUT_BYTES}",
                        metadata.len()
                    ),
                ));
            }
            Some(
                tokio::fs::read(&ws.absolute)
                    .await
                    .map_err(|err| ToolError::io(ws.relative.clone(), err))?,
            )
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => return Err(ToolError::io(ws.relative.clone(), err)),
    };

    let previous_sha256 = previous.as_ref().map(|old| super::sha256_hex(old));
    let backup_path = super::fs::write_backup(ctx, ws, previous.as_deref()).await?;

    write_atomic(ws, bytes).await?;

    Ok(WriteOutcome {
        created: previous.is_none(),
        bytes_written: bytes.len(),
        previous_sha256,
        previous_size: previous.as_ref().map(Vec::len),
        backup_path,
    })
}

async fn write_atomic(ws: &WorkspacePath, bytes: &[u8]) -> Result<(), ToolError> {
    let parent = ws
        .absolute
        .parent()
        .ok_or_else(|| ToolError::invalid("write", "destination has no parent directory"))?;
    tokio::fs::create_dir_all(parent)
        .await
        .map_err(|err| ToolError::io(ws.relative.clone(), err))?;

    let file_name = ws
        .absolute
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "document".to_owned());
    let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let temp = parent.join(format!(
        ".{file_name}.sbot-tmp-{}-{sequence}",
        std::process::id()
    ));

    tokio::fs::write(&temp, bytes)
        .await
        .map_err(|err| ToolError::io(ws.relative.clone(), err))?;

    match tokio::fs::rename(&temp, &ws.absolute).await {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
            // Windows does not replace an existing destination on rename.
            tokio::fs::remove_file(&ws.absolute)
                .await
                .map_err(|err| ToolError::io(ws.relative.clone(), err))?;
            tokio::fs::rename(&temp, &ws.absolute).await.map_err(|err| {
                remove_temp(&temp);
                ToolError::io(ws.relative.clone(), err)
            })
        }
        Err(err) => {
            remove_temp(&temp);
            Err(ToolError::io(ws.relative.clone(), err))
        }
    }
}

fn remove_temp(path: &Path) {
    if let Err(err) = std::fs::remove_file(path) {
        tracing::debug!(path = %path.display(), error = %err, "failed to remove temporary document");
    }
}

/// Conservative risk classification shared by all document writes.
pub(crate) const fn write_risk() -> RiskLevel {
    RiskLevel::R1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extension_check_is_case_insensitive() {
        assert!(require_extension("docx.write", "A.DOCX", "docx").is_ok());
        assert!(require_extension("docx.write", "a.docx.txt", "docx").is_err());
        assert!(require_extension("docx.write", "a.pdf", "docx").is_err());
    }
}
