//! PDF read/write using `lopdf`.
//!
//! `pdf.read` extracts literal text operators from page content streams and
//! tolerates compressed streams. `pdf.write` produces a simple, uncompressed
//! -conceptually (lopdf compresses streams) Helvetica document with ASCII
//! text, wrapping long lines and paginating automatically. Non-ASCII glyphs
//! are replaced with `?` because the built-in Helvetica font is not embedded.

use lopdf::content::{Content, Operation};
use lopdf::{Document, Object, Stream, dictionary};
use serde::Deserialize;
use serde_json::{Value, json};

use sbot_domain::RiskLevel;

use super::{
    MAX_INPUT_BYTES, MAX_PDF_PAGES, MAX_TEXT_BYTES, read_workspace_bytes, require_extension,
    write_reversible, write_risk,
};
use crate::builtin::parse_args;
use crate::context::ToolContext;
use crate::error::ToolError;
use crate::tool::Tool;
use crate::types::{ToolOutput, ToolStart};

const PDF_READ: &str = "pdf.read";
const PDF_WRITE: &str = "pdf.write";
const PDF_EXT: &str = "pdf";

/// Per-page decompressed content budget.
const MAX_PAGE_CONTENT_BYTES: usize = 8 * 1024 * 1024;
/// Total decompressed content budget across pages.
const MAX_TOTAL_CONTENT_BYTES: usize = 64 * 1024 * 1024;
const PDF_LINES_PER_PAGE: usize = 46;
const PDF_WRAP_CHARS: usize = 90;

// ---------------------------------------------------------------------------
// pdf.read
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Clone, Copy)]
pub struct PdfReadTool;

impl PdfReadTool {
    pub const fn new() -> Self {
        Self
    }
}

#[derive(Debug, Deserialize)]
struct PdfReadArgs {
    path: String,
    #[serde(default)]
    max_pages: Option<usize>,
}

#[async_trait::async_trait]
impl Tool for PdfReadTool {
    fn name(&self) -> &str {
        PDF_READ
    }

    fn description(&self) -> &str {
        "Extract text from a PDF file inside the workspace, page by page."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "Workspace-relative PDF path."
                },
                "max_pages": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": MAX_PDF_PAGES,
                    "description": "Maximum pages to extract; defaults to all pages up to 1000."
                }
            },
            "required": ["path"],
            "additionalProperties": false
        })
    }

    fn risk(&self, _args: &Value) -> RiskLevel {
        RiskLevel::R0
    }

    async fn start(&self, ctx: ToolContext, args: Value) -> Result<ToolStart, ToolError> {
        let args: PdfReadArgs = parse_args(PDF_READ, args)?;
        let (ws, bytes) = read_workspace_bytes(&ctx, PDF_READ, &args.path).await?;
        let document = Document::load_mem(&bytes).map_err(|err| {
            ToolError::invalid(
                PDF_READ,
                format!("could not parse PDF (only PDF files are supported): {err}"),
            )
        })?;

        let pages = document.get_pages();
        let total_pages = pages.len();
        let default_pages = total_pages.clamp(1, MAX_PDF_PAGES);
        let max_pages = args
            .max_pages
            .unwrap_or(default_pages)
            .clamp(1, MAX_PDF_PAGES);

        let mut text = String::new();
        let mut pages_read = 0usize;
        let mut decode_errors = 0usize;
        let mut total_content_bytes = 0usize;
        let mut truncated = total_pages > max_pages;

        for page_id in pages.values().take(max_pages) {
            if text.len() >= MAX_TEXT_BYTES {
                truncated = true;
                break;
            }
            let content =
                match document.get_page_content_with_limit(*page_id, MAX_PAGE_CONTENT_BYTES) {
                    Ok(content) => content,
                    Err(_) => {
                        decode_errors += 1;
                        continue;
                    }
                };
            total_content_bytes += content.len();
            if total_content_bytes > MAX_TOTAL_CONTENT_BYTES {
                truncated = true;
                break;
            }
            let page_text = match Content::decode(&content) {
                Ok(content) => operations_text(&content.operations),
                Err(_) => {
                    decode_errors += 1;
                    continue;
                }
            };
            pages_read += 1;
            if !page_text.is_empty() {
                if !text.is_empty() {
                    text.push_str("\n\n");
                }
                text.push_str(&page_text);
            }
        }

        if pages_read == 0 && decode_errors > 0 {
            return Err(ToolError::invalid(
                PDF_READ,
                format!(
                    "PDF text extraction failed for all inspected pages ({decode_errors} content stream(s) could not be decoded)"
                ),
            ));
        }

        let (content, text_truncated) = crate::builtin::truncate_utf8(&text, MAX_TEXT_BYTES);
        truncated |= text_truncated;

        Ok(ToolStart::Completed(ToolOutput {
            content: content.to_owned(),
            metadata: json!({
                "path": ws.relative,
                "format": PDF_EXT,
                "pages": pages_read,
                "total_pages": total_pages,
                "decode_errors": decode_errors,
                "bytes": bytes.len(),
                "text_bytes": content.len(),
                "truncated": truncated,
            }),
            affected: None,
            preview: None,
            reversible: false,
            compensator: None,
            cost_micros: 0,
        }))
    }
}

fn operations_text(operations: &[Operation]) -> String {
    let mut out = String::new();
    for operation in operations {
        match operation.operator.as_str() {
            "Tj" => {
                if let Some(object) = operation.operands.last() {
                    push_pdf_text(&mut out, object);
                }
            }
            "'" => {
                if let Some(object) = operation.operands.last() {
                    push_pdf_text(&mut out, object);
                }
                push_page_break(&mut out);
            }
            "\"" => {
                if let Some(object) = operation.operands.last() {
                    push_pdf_text(&mut out, object);
                }
                push_page_break(&mut out);
            }
            "TJ" => {
                if let Some(Object::Array(items)) = operation.operands.last() {
                    for item in items {
                        match item {
                            Object::String(_, _) => push_pdf_text(&mut out, item),
                            Object::Integer(offset) if *offset < -100 => out.push(' '),
                            Object::Real(offset) if *offset < -100.0 => out.push(' '),
                            _ => {}
                        }
                    }
                }
            }
            "Td" | "TD" | "T*" | "Tm" | "BT" | "ET" => push_page_break(&mut out),
            _ => {}
        }
    }
    out.trim_matches('\n').to_owned()
}

fn push_pdf_text(out: &mut String, object: &Object) {
    let text = lopdf::decode_text_string(object).unwrap_or_else(|_| match object {
        Object::String(bytes, _) => String::from_utf8_lossy(bytes).into_owned(),
        _ => String::new(),
    });
    out.push_str(&text);
}

fn push_page_break(out: &mut String) {
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
}

// ---------------------------------------------------------------------------
// pdf.write
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Clone, Copy)]
pub struct PdfWriteTool;

impl PdfWriteTool {
    pub const fn new() -> Self {
        Self
    }
}

#[derive(Debug, Deserialize)]
struct PdfWriteArgs {
    path: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    lines: Option<Vec<String>>,
}

#[async_trait::async_trait]
impl Tool for PdfWriteTool {
    fn name(&self) -> &str {
        PDF_WRITE
    }

    fn description(&self) -> &str {
        "Create or overwrite a PDF file with a title and ASCII text lines, paginating automatically. A backup is kept for undo."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "Workspace-relative destination ending in .pdf."
                },
                "title": {
                    "type": "string",
                    "description": "Optional document title rendered in bold on the first page."
                },
                "content": {
                    "type": "string",
                    "description": "Plain text body; newlines separate lines."
                },
                "lines": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Alternative to content: one body line per entry."
                }
            },
            "required": ["path"],
            "anyOf": [
                { "required": ["content"] },
                { "required": ["lines"] }
            ],
            "additionalProperties": false
        })
    }

    fn risk(&self, _args: &Value) -> RiskLevel {
        write_risk()
    }

    async fn start(&self, ctx: ToolContext, args: Value) -> Result<ToolStart, ToolError> {
        let args: PdfWriteArgs = parse_args(PDF_WRITE, args)?;
        require_extension(PDF_WRITE, &args.path, PDF_EXT)?;
        let mut logical_lines: Vec<String> = match (args.content, args.lines) {
            (Some(content), None) => content.split('\n').map(str::to_owned).collect(),
            (None, Some(lines)) => lines,
            (Some(_), Some(_)) => {
                return Err(ToolError::invalid(
                    PDF_WRITE,
                    "provide either content or lines, not both",
                ));
            }
            (None, None) => {
                return Err(ToolError::invalid(
                    PDF_WRITE,
                    "content or lines is required",
                ));
            }
        };
        logical_lines = logical_lines
            .into_iter()
            .flat_map(|line| line.split('\n').map(str::to_owned).collect::<Vec<_>>())
            .collect();
        let title = args.title.unwrap_or_default();
        let text_bytes: usize = title.len() + logical_lines.iter().map(String::len).sum::<usize>();
        if text_bytes as u64 > MAX_INPUT_BYTES {
            return Err(ToolError::invalid(
                PDF_WRITE,
                format!("PDF text is {text_bytes} bytes; the maximum is {MAX_INPUT_BYTES}"),
            ));
        }

        let bytes = build_pdf(&title, &logical_lines)?;
        let ws = crate::path::resolve_workspace_path(&ctx.workspace_root, &args.path)?;
        let outcome = write_reversible(&ctx, &ws, &bytes, PDF_WRITE).await?;
        let page_count = pdf_page_count(&bytes)?;
        let preview = format!(
            "wrote {PDF_EXT} document {} ({page_count} pages, {} bytes)",
            ws.relative, outcome.bytes_written
        );

        let mut metadata = outcome.metadata();
        if let Value::Object(map) = &mut metadata {
            map.insert("path".to_owned(), json!(ws.relative));
            map.insert("format".to_owned(), json!(PDF_EXT));
            map.insert("pages".to_owned(), json!(page_count));
            map.insert("lines".to_owned(), json!(logical_lines.len()));
        }

        Ok(ToolStart::Completed(ToolOutput {
            content: format!(
                "wrote {page_count} page(s) to {} (undo backup: {})",
                ws.relative, outcome.backup_path
            ),
            metadata,
            affected: Some(ws.relative),
            preview: Some(preview),
            reversible: true,
            compensator: Some("fs.restore".to_owned()),
            cost_micros: 0,
        }))
    }
}

fn build_pdf(title: &str, lines: &[String]) -> Result<Vec<u8>, ToolError> {
    let mut pages: Vec<Vec<(bool, String)>> = Vec::new();
    let mut current: Vec<(bool, String)> = Vec::new();

    if !title.is_empty() {
        for line in wrap_pdf_line(title) {
            current.push((true, line));
        }
        current.push((false, String::new()));
    }
    for line in lines {
        for wrapped in wrap_pdf_line(line) {
            if current.len() >= PDF_LINES_PER_PAGE {
                pages.push(std::mem::take(&mut current));
            }
            current.push((false, wrapped));
        }
    }
    if !current.is_empty() {
        pages.push(current);
    }
    if pages.is_empty() {
        pages.push(vec![(false, String::new())]);
    }

    let mut document = Document::with_version("1.5");
    let pages_id = document.new_object_id();
    let regular_font = document.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding",
    });
    let bold_font = document.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica-Bold",
        "Encoding" => "WinAnsiEncoding",
    });
    let resources_id = document.add_object(dictionary! {
        "Font" => dictionary! {
            "F1" => regular_font,
            "F2" => bold_font,
        },
    });

    let mut page_ids: Vec<Object> = Vec::with_capacity(pages.len());
    for page in &pages {
        let content = render_page(page);
        let content_id = document.add_object(Stream::new(dictionary! {}, content.into_bytes()));
        let page_id = document.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "Contents" => content_id,
            "MediaBox" => vec![
                Object::Integer(0),
                Object::Integer(0),
                Object::Integer(595),
                Object::Integer(842),
            ],
            "Resources" => resources_id,
        });
        page_ids.push(Object::Reference(page_id));
    }

    let count = page_ids.len() as i64;
    document.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => Object::Array(page_ids),
            "Count" => count,
        }),
    );
    let catalog_id = document.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    document.trailer.set("Root", catalog_id);
    document.compress();

    let mut bytes = Vec::new();
    document
        .save_to(&mut bytes)
        .map_err(|err| ToolError::Internal(format!("failed to serialize PDF: {err}")))?;
    Ok(bytes)
}

fn render_page(page: &[(bool, String)]) -> String {
    let mut out = String::new();
    let mut y = 770.0f64;
    for (is_title, line) in page {
        let (font, size, leading) = if *is_title {
            ("F2", 18, 24.0)
        } else {
            ("F1", 12, 15.0)
        };
        out.push_str("BT\n");
        out.push_str(&format!("/{font} {size} Tf\n"));
        out.push_str(&format!("1 0 0 1 72 {y} Tm\n"));
        out.push('(');
        out.push_str(&escape_pdf_literal(line));
        out.push_str(") Tj\nET\n");
        y -= leading;
    }
    out
}

/// Convert a logical line to wrapped, printable ASCII chunks.
fn wrap_pdf_line(line: &str) -> Vec<String> {
    let sanitized = sanitize_pdf_text(line);
    if sanitized.is_empty() {
        return vec![String::new()];
    }
    let mut chunks = Vec::new();
    let mut current = String::new();
    let mut current_chars = 0usize;
    for ch in sanitized.chars() {
        if current_chars >= PDF_WRAP_CHARS {
            chunks.push(std::mem::take(&mut current));
            current_chars = 0;
        }
        current.push(ch);
        current_chars += 1;
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

fn sanitize_pdf_text(text: &str) -> String {
    text.chars()
        .map(|ch| {
            if ch == '\t' {
                ' '
            } else if ch.is_ascii() && !ch.is_ascii_control() {
                ch
            } else {
                '?'
            }
        })
        .collect()
}

fn escape_pdf_literal(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '(' => out.push_str("\\("),
            ')' => out.push_str("\\)"),
            _ => out.push(ch),
        }
    }
    out
}

fn pdf_page_count(bytes: &[u8]) -> Result<usize, ToolError> {
    let document = Document::load_mem(bytes)
        .map_err(|err| ToolError::Internal(format!("generated PDF did not reload: {err}")))?;
    Ok(document.get_pages().len())
}
