//! DOCX read/write using the OOXML WordprocessingML subset.

use quick_xml::events::Event;
use quick_xml::{Reader, XmlVersion};
use serde::Deserialize;
use serde_json::{Value, json};

use sbot_domain::RiskLevel;

use super::ooxml::{build_zip, escape_xml, open_zip, reference_text, require_xml_part};
use super::{
    MAX_INPUT_BYTES, MAX_TEXT_BYTES, read_workspace_bytes, require_extension, write_reversible,
    write_risk,
};
use crate::builtin::parse_args;
use crate::context::ToolContext;
use crate::error::ToolError;
use crate::tool::Tool;
use crate::types::{ToolOutput, ToolStart};

const DOCX_READ: &str = "docx.read";
const DOCX_WRITE: &str = "docx.write";
const DOCX_EXT: &str = "docx";
const WORD_NAMESPACE: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const CONTENT_TYPES_NS: &str = "http://schemas.openxmlformats.org/package/2006/content-types";
const RELATIONSHIPS_NS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const OFFICE_DOCUMENT_REL: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument";
const WORD_MAIN_CONTENT_TYPE: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml";

// ---------------------------------------------------------------------------
// docx.read
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Clone, Copy)]
pub struct DocxReadTool;

impl DocxReadTool {
    pub const fn new() -> Self {
        Self
    }
}

#[derive(Debug, Deserialize)]
struct DocxReadArgs {
    path: String,
}

#[async_trait::async_trait]
impl Tool for DocxReadTool {
    fn name(&self) -> &str {
        DOCX_READ
    }

    fn description(&self) -> &str {
        "Extract paragraph and simple table-cell text from a DOCX file inside the workspace."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "Workspace-relative DOCX path (absolute paths inside the workspace are also accepted)."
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
        let args: DocxReadArgs = parse_args(DOCX_READ, args)?;
        let (ws, bytes) = read_workspace_bytes(&ctx, DOCX_READ, &args.path).await?;
        let mut zip = open_zip(DOCX_READ, &bytes, "DOCX")?;
        let xml = require_xml_part(DOCX_READ, &mut zip, "word/document.xml")?;
        let parsed = parse_document(&xml)?;

        let full = parsed.lines.join("\n");
        let (content, truncated) = crate::builtin::truncate_utf8(&full, MAX_TEXT_BYTES);

        Ok(ToolStart::Completed(ToolOutput {
            content: content.to_owned(),
            metadata: json!({
                "path": ws.relative,
                "format": DOCX_EXT,
                "paragraphs": parsed.paragraphs,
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

struct ParsedDocument {
    lines: Vec<String>,
    paragraphs: usize,
}

fn parse_document(xml: &str) -> Result<ParsedDocument, ToolError> {
    let mut reader = Reader::from_str(xml);
    let mut lines = Vec::new();
    let mut paragraph = String::new();
    let mut paragraphs = 0usize;
    let mut in_text = false;
    let mut in_cell = false;
    let mut table_depth = 0usize;
    let mut cell_paragraphs: Vec<String> = Vec::new();
    let mut table_cells: Vec<String> = Vec::new();
    let mut table_rows: Vec<String> = Vec::new();

    loop {
        let event = reader.read_event().map_err(|err| {
            ToolError::invalid(
                DOCX_READ,
                format!("failed to parse word/document.xml: {err}"),
            )
        })?;
        match event {
            Event::Eof => break,
            Event::Start(element) => match element.local_name().as_ref() {
                "p" => paragraph.clear(),
                "t" => in_text = true,
                "ta" => paragraph.push('\t'),
                "br" | "cr" => paragraph.push('\n'),
                "tbl" => {
                    table_depth += 1;
                    if table_depth == 1 {
                        table_rows.clear();
                    }
                }
                "tr" if table_depth > 0 => {
                    table_cells.clear();
                }
                "tc" if table_depth > 0 => {
                    in_cell = true;
                    cell_paragraphs.clear();
                }
                _ => {}
            },
            Event::Empty(element) => match element.local_name().as_ref() {
                "p" => {
                    paragraphs += 1;
                    finish_paragraph(String::new(), in_cell, &mut lines, &mut cell_paragraphs);
                }
                "ta" => paragraph.push('\t'),
                "br" | "cr" => paragraph.push('\n'),
                "tc" if table_depth > 0 => table_cells.push(String::new()),
                _ => {}
            },
            Event::Text(text) => {
                if in_text {
                    paragraph.push_str(&text.xml_content(XmlVersion::Implicit1_0));
                }
            }
            Event::GeneralRef(reference) => {
                if in_text {
                    paragraph.push_str(&reference_text(&reference));
                }
            }
            Event::End(element) => match element.local_name().as_ref() {
                "t" => in_text = false,
                "p" => {
                    paragraphs += 1;
                    let text = std::mem::take(&mut paragraph);
                    finish_paragraph(text, in_cell, &mut lines, &mut cell_paragraphs);
                }
                "tc" if table_depth > 0 => {
                    in_cell = false;
                    let cell = std::mem::take(&mut cell_paragraphs);
                    table_cells.push(cell.join(" ").trim().to_owned());
                }
                "tr" if table_depth > 0 => {
                    let cells = std::mem::take(&mut table_cells);
                    table_rows.push(cells.join(" | "));
                }
                "tbl" if table_depth > 0 => {
                    table_depth -= 1;
                    if table_depth == 0 {
                        lines.append(&mut table_rows);
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }

    Ok(ParsedDocument { lines, paragraphs })
}

fn finish_paragraph(
    text: String,
    in_cell: bool,
    lines: &mut Vec<String>,
    cell_paragraphs: &mut Vec<String>,
) {
    if in_cell {
        cell_paragraphs.push(text);
    } else {
        lines.push(text);
    }
}

// ---------------------------------------------------------------------------
// docx.write
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Clone, Copy)]
pub struct DocxWriteTool;

impl DocxWriteTool {
    pub const fn new() -> Self {
        Self
    }
}

#[derive(Debug, Deserialize)]
struct DocxWriteArgs {
    path: String,
    #[serde(default)]
    paragraphs: Option<Vec<String>>,
    #[serde(default)]
    content: Option<String>,
}

#[async_trait::async_trait]
impl Tool for DocxWriteTool {
    fn name(&self) -> &str {
        DOCX_WRITE
    }

    fn description(&self) -> &str {
        "Create or overwrite a DOCX file inside the workspace from paragraph strings. A backup is kept for undo."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "Workspace-relative destination ending in .docx; parent directories are created."
                },
                "paragraphs": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "One paragraph per entry."
                },
                "content": {
                    "type": "string",
                    "description": "Alternative to paragraphs: plain text split into paragraphs on newlines."
                }
            },
            "required": ["path"],
            "anyOf": [
                { "required": ["paragraphs"] },
                { "required": ["content"] }
            ],
            "additionalProperties": false
        })
    }

    fn risk(&self, _args: &Value) -> RiskLevel {
        write_risk()
    }

    async fn start(&self, ctx: ToolContext, args: Value) -> Result<ToolStart, ToolError> {
        let args: DocxWriteArgs = parse_args(DOCX_WRITE, args)?;
        require_extension(DOCX_WRITE, &args.path, DOCX_EXT)?;
        let paragraphs = match (args.paragraphs, args.content) {
            (Some(paragraphs), None) => paragraphs,
            (None, Some(content)) => content
                .split('\n')
                .map(|line| line.strip_suffix('\r').unwrap_or(line).to_owned())
                .collect(),
            (Some(_), Some(_)) => {
                return Err(ToolError::invalid(
                    DOCX_WRITE,
                    "provide either paragraphs or content, not both",
                ));
            }
            (None, None) => {
                return Err(ToolError::invalid(
                    DOCX_WRITE,
                    "paragraphs or content is required",
                ));
            }
        };

        let text_bytes: usize = paragraphs.iter().map(String::len).sum();
        if text_bytes as u64 > MAX_INPUT_BYTES {
            return Err(ToolError::invalid(
                DOCX_WRITE,
                format!("paragraph text is {text_bytes} bytes; the maximum is {MAX_INPUT_BYTES}"),
            ));
        }

        let bytes = build_docx(&paragraphs)?;
        let ws = crate::path::resolve_workspace_path(&ctx.workspace_root, &args.path)?;
        let outcome = write_reversible(&ctx, &ws, &bytes, DOCX_WRITE).await?;
        let paragraph_count = paragraphs.len();
        let preview = format!(
            "wrote {DOCX_EXT} document {} ({} paragraphs, {} bytes)",
            ws.relative, paragraph_count, outcome.bytes_written
        );

        let mut metadata = outcome.metadata();
        if let Value::Object(map) = &mut metadata {
            map.insert("path".to_owned(), json!(ws.relative));
            map.insert("format".to_owned(), json!(DOCX_EXT));
            map.insert("paragraphs".to_owned(), json!(paragraph_count));
        }

        Ok(ToolStart::Completed(ToolOutput {
            content: format!(
                "wrote {paragraph_count} paragraphs to {} (undo backup: {})",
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

fn build_docx(paragraphs: &[String]) -> Result<Vec<u8>, ToolError> {
    let mut body = String::new();
    for paragraph in paragraphs {
        body.push_str(&paragraph_xml(paragraph));
    }

    let document = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
         <w:document xmlns:w=\"{WORD_NAMESPACE}\"><w:body>{body}\
         <w:sectPr><w:pgSz w:w=\"11906\" w:h=\"16838\"/>\
         <w:pgMar w:top=\"1440\" w:right=\"1440\" w:bottom=\"1440\" w:left=\"1440\"/>\
         </w:sectPr></w:body></w:document>"
    );
    let content_types = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
         <Types xmlns=\"{CONTENT_TYPES_NS}\">\
         <Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
         <Default Extension=\"xml\" ContentType=\"application/xml\"/>\
         <Override PartName=\"/word/document.xml\" ContentType=\"{WORD_MAIN_CONTENT_TYPE}\"/>\
         </Types>"
    );
    let root_rels = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
         <Relationships xmlns=\"{RELATIONSHIPS_NS}\">\
         <Relationship Id=\"rId1\" Type=\"{OFFICE_DOCUMENT_REL}\" Target=\"word/document.xml\"/>\
         </Relationships>"
    );

    let entries = vec![
        ("[Content_Types].xml".to_owned(), content_types.into_bytes()),
        ("_rels/.rels".to_owned(), root_rels.into_bytes()),
        ("word/document.xml".to_owned(), document.into_bytes()),
    ];
    build_zip(DOCX_WRITE, entries)
}

fn paragraph_xml(text: &str) -> String {
    if text.is_empty() {
        return "<w:p/>".to_owned();
    }
    let mut out = String::from("<w:p>");
    for (index, line) in text.split('\n').enumerate() {
        if index > 0 {
            out.push_str("<w:r><w:br/></w:r>");
        }
        if !line.is_empty() {
            out.push_str("<w:r><w:t xml:space=\"preserve\">");
            out.push_str(&escape_xml(line));
            out.push_str("</w:t></w:r>");
        }
    }
    out.push_str("</w:p>");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_paragraphs_and_simple_tables() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
            <w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
              <w:body>
                <w:p><w:r><w:t>Before &amp; &lt;tag&gt;</w:t></w:r></w:p>
                <w:tbl>
                  <w:tr>
                    <w:tc><w:p><w:r><w:t>A</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>B</w:t></w:r></w:p></w:tc>
                  </w:tr>
                  <w:tr>
                    <w:tc><w:p><w:r><w:t>C</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>D</w:t></w:r></w:p></w:tc>
                  </w:tr>
                </w:tbl>
                <w:p><w:r><w:t>After</w:t></w:r></w:p>
              </w:body>
            </w:document>"#;

        let parsed = parse_document(xml).unwrap();
        assert_eq!(
            parsed.lines,
            vec!["Before & <tag>", "A | B", "C | D", "After"]
        );
        assert_eq!(parsed.paragraphs, 6);
    }
}
