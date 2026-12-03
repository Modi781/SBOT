//! XLSX read/write using the OOXML SpreadsheetML subset.

use std::collections::{HashMap, HashSet};

use quick_xml::events::Event;
use quick_xml::{Reader, XmlVersion};
use serde::Deserialize;
use serde_json::{Value, json};

use sbot_domain::RiskLevel;

use super::ooxml::{
    attr_value, build_zip, escape_xml, open_zip, read_xml_part, reference_text, require_xml_part,
    resolve_part_path,
};
use super::{
    MAX_CELLS, MAX_COLUMNS, MAX_INPUT_BYTES, MAX_ROWS, MAX_SHEETS, MAX_TEXT_BYTES,
    read_workspace_bytes, require_extension, serialize_bounded_json, write_reversible, write_risk,
};
use crate::builtin::parse_args;
use crate::context::ToolContext;
use crate::error::ToolError;
use crate::tool::Tool;
use crate::types::{ToolOutput, ToolStart};

const XLSX_READ: &str = "xlsx.read";
const XLSX_WRITE: &str = "xlsx.write";
const XLSX_EXT: &str = "xlsx";
const CONTENT_TYPES_NS: &str = "http://schemas.openxmlformats.org/package/2006/content-types";
const RELATIONSHIPS_NS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const OFFICE_DOCUMENT_REL: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument";
const WORKSHEET_REL: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet";
const WORKBOOK_CONTENT_TYPE: &str =
    "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml";
const WORKSHEET_CONTENT_TYPE: &str =
    "application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml";
const SPREADSHEET_NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";

// ---------------------------------------------------------------------------
// xlsx.read
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Clone, Copy)]
pub struct XlsxReadTool;

impl XlsxReadTool {
    pub const fn new() -> Self {
        Self
    }
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum SheetSelector {
    /// Zero-based worksheet index.
    Index(usize),
    Name(String),
}

#[derive(Debug, Deserialize)]
struct XlsxReadArgs {
    path: String,
    #[serde(default)]
    sheet: Option<SheetSelector>,
    #[serde(default)]
    max_rows: Option<usize>,
}

#[async_trait::async_trait]
impl Tool for XlsxReadTool {
    fn name(&self) -> &str {
        XLSX_READ
    }

    fn description(&self) -> &str {
        "Read one worksheet from an XLSX file as JSON rows (strings, numbers, booleans and nulls)."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "Workspace-relative XLSX path."
                },
                "sheet": {
                    "description": "Worksheet name or zero-based index; defaults to the first sheet.",
                    "oneOf": [
                        { "type": "string" },
                        { "type": "integer", "minimum": 0 }
                    ]
                },
                "max_rows": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": MAX_ROWS,
                    "description": "Maximum rows to return (default 10000)."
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
        let args: XlsxReadArgs = parse_args(XLSX_READ, args)?;
        let max_rows = args.max_rows.unwrap_or(MAX_ROWS).clamp(1, MAX_ROWS);
        let (ws, bytes) = read_workspace_bytes(&ctx, XLSX_READ, &args.path).await?;
        let mut zip = open_zip(XLSX_READ, &bytes, "XLSX")?;

        let workbook_xml = require_xml_part(XLSX_READ, &mut zip, "xl/workbook.xml")?;
        let (sheets, sheets_truncated) = parse_workbook(&workbook_xml)?;
        if sheets.is_empty() {
            return Err(ToolError::invalid(XLSX_READ, "workbook has no worksheets"));
        }

        let selected = match &args.sheet {
            None => 0,
            Some(SheetSelector::Index(index)) => *index,
            Some(SheetSelector::Name(name)) => sheets
                .iter()
                .position(|sheet| sheet.name == *name)
                .ok_or_else(|| {
                    ToolError::invalid(
                        XLSX_READ,
                        format!(
                            "worksheet {name:?} not found; available: {}",
                            sheet_names(&sheets).join(", ")
                        ),
                    )
                })?,
        };
        let sheet = sheets.get(selected).ok_or_else(|| {
            ToolError::invalid(
                XLSX_READ,
                format!(
                    "worksheet index {selected} is out of range; workbook has {} sheet(s)",
                    sheets.len()
                ),
            )
        })?;

        let rels_xml = read_xml_part(XLSX_READ, &mut zip, "xl/_rels/workbook.xml.rels")?;
        let rels = rels_xml
            .as_deref()
            .map(parse_relationships)
            .transpose()?
            .unwrap_or_default();
        let part = rels
            .get(&sheet.rel_id)
            .map(|target| resolve_part_path("xl", target))
            .unwrap_or_else(|| format!("xl/worksheets/sheet{}.xml", selected + 1));
        let sheet_xml = read_xml_part(XLSX_READ, &mut zip, &part)?.ok_or_else(|| {
            ToolError::invalid(
                XLSX_READ,
                format!("missing worksheet part {part} for sheet {:?}", sheet.name),
            )
        })?;

        let shared_xml = read_xml_part(XLSX_READ, &mut zip, "xl/sharedStrings.xml")?;
        let shared = shared_xml
            .as_deref()
            .map(parse_shared_strings)
            .transpose()?
            .unwrap_or_default();

        let parsed = parse_worksheet(&sheet_xml, &shared, max_rows)?;
        let (rows_json, returned_rows, text_truncated) =
            serialize_bounded_json(&parsed.rows, MAX_TEXT_BYTES)?;
        let columns = parsed
            .rows
            .iter()
            .take(returned_rows)
            .map(Vec::len)
            .max()
            .unwrap_or(0);
        let names = sheet_names(&sheets);

        Ok(ToolStart::Completed(ToolOutput {
            content: rows_json,
            metadata: json!({
                "path": ws.relative,
                "format": XLSX_EXT,
                "sheet": sheet.name,
                "sheet_index": selected,
                "sheets": names,
                "sheets_truncated": sheets_truncated,
                "rows": returned_rows,
                "columns": columns,
                "bytes": bytes.len(),
                "truncated": parsed.truncated || sheets_truncated || text_truncated,
            }),
            affected: None,
            preview: None,
            reversible: false,
            compensator: None,
            cost_micros: 0,
        }))
    }
}

fn sheet_names(sheets: &[SheetMeta]) -> Vec<&str> {
    sheets.iter().map(|sheet| sheet.name.as_str()).collect()
}

struct SheetMeta {
    name: String,
    rel_id: String,
}

fn parse_workbook(xml: &str) -> Result<(Vec<SheetMeta>, bool), ToolError> {
    let mut reader = Reader::from_str(xml);
    let mut sheets = Vec::new();
    let mut truncated = false;

    loop {
        let event = reader.read_event().map_err(|err| {
            ToolError::invalid(XLSX_READ, format!("failed to parse xl/workbook.xml: {err}"))
        })?;
        match event {
            Event::Eof => break,
            Event::Start(element) | Event::Empty(element) => {
                if element.local_name().as_ref() != "sheet" {
                    continue;
                }
                if sheets.len() >= MAX_SHEETS {
                    truncated = true;
                    break;
                }
                let name = attr_value(&element, "name").ok_or_else(|| {
                    ToolError::invalid(XLSX_READ, "workbook sheet is missing a name")
                })?;
                let rel_id = attr_value(&element, "id").ok_or_else(|| {
                    ToolError::invalid(
                        XLSX_READ,
                        format!("workbook sheet {name:?} is missing a relationship id"),
                    )
                })?;
                sheets.push(SheetMeta { name, rel_id });
            }
            _ => {}
        }
    }
    Ok((sheets, truncated))
}

fn parse_relationships(xml: &str) -> Result<HashMap<String, String>, ToolError> {
    let mut reader = Reader::from_str(xml);
    let mut rels = HashMap::new();
    loop {
        let event = reader.read_event().map_err(|err| {
            ToolError::invalid(
                XLSX_READ,
                format!("failed to parse xl/_rels/workbook.xml.rels: {err}"),
            )
        })?;
        match event {
            Event::Eof => break,
            Event::Start(element) | Event::Empty(element) => {
                if element.local_name().as_ref() != "Relationship" {
                    continue;
                }
                let (Some(id), Some(target)) =
                    (attr_value(&element, "Id"), attr_value(&element, "Target"))
                else {
                    continue;
                };
                rels.insert(id, target);
            }
            _ => {}
        }
    }
    Ok(rels)
}

fn parse_shared_strings(xml: &str) -> Result<Vec<String>, ToolError> {
    let mut reader = Reader::from_str(xml);
    let mut strings = Vec::new();
    let mut current = String::new();
    let mut in_text = false;

    loop {
        let event = reader.read_event().map_err(|err| {
            ToolError::invalid(
                XLSX_READ,
                format!("failed to parse xl/sharedStrings.xml: {err}"),
            )
        })?;
        match event {
            Event::Eof => break,
            Event::Start(element) => match element.local_name().as_ref() {
                "si" => current.clear(),
                "t" => in_text = true,
                _ => {}
            },
            Event::Empty(element) => {
                if element.local_name().as_ref() == "si" {
                    strings.push(String::new());
                }
            }
            Event::Text(text) => {
                if in_text {
                    current.push_str(&text.xml_content(XmlVersion::Implicit1_0));
                }
            }
            Event::GeneralRef(reference) => {
                if in_text {
                    current.push_str(&reference_text(&reference));
                }
            }
            Event::End(element) => match element.local_name().as_ref() {
                "t" => in_text = false,
                "si" => strings.push(std::mem::take(&mut current)),
                _ => {}
            },
            _ => {}
        }
    }
    Ok(strings)
}

struct ParsedSheet {
    rows: Vec<Vec<Value>>,
    truncated: bool,
}

fn parse_worksheet(
    xml: &str,
    shared: &[String],
    max_rows: usize,
) -> Result<ParsedSheet, ToolError> {
    let mut reader = Reader::from_str(xml);
    let mut rows: Vec<Vec<Value>> = Vec::new();
    let mut row: Vec<Value> = Vec::new();
    let mut target_row = 0usize;
    let mut cell_column = 0usize;
    let mut cell_type: Option<String> = None;
    let mut cell_value = String::new();
    let mut cell_inline = String::new();
    let mut in_value = false;
    let mut in_text = false;
    let mut truncated = false;
    let mut total_cells = 0usize;

    'parse: loop {
        let event = reader.read_event().map_err(|err| {
            ToolError::invalid(XLSX_READ, format!("failed to parse worksheet XML: {err}"))
        })?;
        match event {
            Event::Eof => break,
            Event::Start(element) => match element.local_name().as_ref() {
                "row" => {
                    row.clear();
                    target_row = attr_value(&element, "r")
                        .and_then(|value| value.parse::<usize>().ok())
                        .map(|value| value.saturating_sub(1))
                        .unwrap_or(rows.len());
                    if target_row >= max_rows {
                        truncated = true;
                        break 'parse;
                    }
                }
                "c" => {
                    cell_type = attr_value(&element, "t");
                    cell_column = attr_value(&element, "r")
                        .and_then(|reference| column_index(&reference))
                        .unwrap_or(row.len());
                    cell_value.clear();
                    cell_inline.clear();
                }
                "v" => in_value = true,
                "t" => in_text = true,
                _ => {}
            },
            Event::Empty(element) => match element.local_name().as_ref() {
                "c" => {
                    let column = attr_value(&element, "r")
                        .and_then(|reference| column_index(&reference))
                        .unwrap_or(row.len());
                    if column >= MAX_COLUMNS {
                        truncated = true;
                    } else {
                        ensure_column(&mut row, column);
                        row[column] = Value::Null;
                    }
                }
                "row" => {
                    let target = attr_value(&element, "r")
                        .and_then(|value| value.parse::<usize>().ok())
                        .map(|value| value.saturating_sub(1))
                        .unwrap_or(rows.len());
                    if target >= max_rows {
                        truncated = true;
                        break 'parse;
                    }
                    while rows.len() < target {
                        rows.push(Vec::new());
                    }
                    if rows.len() == target {
                        rows.push(Vec::new());
                    } else {
                        rows[target].clear();
                    }
                }
                _ => {}
            },
            Event::Text(text) => {
                let decoded = text.xml_content(XmlVersion::Implicit1_0);
                if in_value {
                    cell_value.push_str(&decoded);
                } else if in_text {
                    cell_inline.push_str(&decoded);
                }
            }
            Event::GeneralRef(reference) => {
                let decoded = reference_text(&reference);
                if in_value {
                    cell_value.push_str(&decoded);
                } else if in_text {
                    cell_inline.push_str(&decoded);
                }
            }
            Event::End(element) => match element.local_name().as_ref() {
                "v" => in_value = false,
                "t" => in_text = false,
                "c" => {
                    if cell_column >= MAX_COLUMNS {
                        truncated = true;
                    } else {
                        ensure_column(&mut row, cell_column);
                        row[cell_column] =
                            cell_to_value(cell_type.as_deref(), &cell_value, &cell_inline, shared);
                    }
                }
                "row" => {
                    if total_cells + row.len() > MAX_CELLS {
                        truncated = true;
                        break 'parse;
                    }
                    while rows.len() < target_row {
                        rows.push(Vec::new());
                    }
                    total_cells += row.len();
                    if rows.len() == target_row {
                        rows.push(std::mem::take(&mut row));
                    } else {
                        rows[target_row] = std::mem::take(&mut row);
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }

    Ok(ParsedSheet { rows, truncated })
}

fn ensure_column(row: &mut Vec<Value>, column: usize) {
    if row.len() <= column {
        row.resize(column + 1, Value::Null);
    }
}

fn cell_to_value(cell_type: Option<&str>, raw: &str, inline: &str, shared: &[String]) -> Value {
    match cell_type {
        Some("s") => raw
            .trim()
            .parse::<usize>()
            .ok()
            .and_then(|index| shared.get(index))
            .map(|value| Value::String(value.clone()))
            .unwrap_or(Value::Null),
        Some("inlineStr") => Value::String(inline.to_owned()),
        Some("b") => Value::Bool(matches!(raw.trim(), "1" | "true" | "TRUE")),
        Some("str") | Some("e") => {
            let text = if raw.is_empty() { inline } else { raw };
            if text.is_empty() {
                Value::Null
            } else {
                Value::String(text.to_owned())
            }
        }
        _ => {
            let text = raw.trim();
            if text.is_empty() {
                Value::Null
            } else {
                number_value(text)
            }
        }
    }
}

fn number_value(raw: &str) -> Value {
    if let Ok(value) = raw.parse::<i64>() {
        return json!(value);
    }
    if let Ok(value) = raw.parse::<u64>() {
        return json!(value);
    }
    if let Ok(value) = raw.parse::<f64>()
        && let Some(number) = serde_json::Number::from_f64(value)
    {
        return Value::Number(number);
    }
    Value::String(raw.to_owned())
}

fn column_index(reference: &str) -> Option<usize> {
    let mut index = 0usize;
    let mut seen = false;
    for byte in reference.bytes() {
        if !byte.is_ascii_alphabetic() {
            break;
        }
        seen = true;
        index = index
            .checked_mul(26)?
            .checked_add(usize::from(byte.to_ascii_uppercase() - b'A') + 1)?;
    }
    if seen { Some(index - 1) } else { None }
}

// ---------------------------------------------------------------------------
// xlsx.write
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Clone, Copy)]
pub struct XlsxWriteTool;

impl XlsxWriteTool {
    pub const fn new() -> Self {
        Self
    }
}

#[derive(Debug, Deserialize)]
struct XlsxWriteArgs {
    path: String,
    sheets: Vec<SheetInput>,
}

#[derive(Debug, Deserialize)]
struct SheetInput {
    name: String,
    #[serde(default)]
    rows: Vec<Vec<Value>>,
}

#[async_trait::async_trait]
impl Tool for XlsxWriteTool {
    fn name(&self) -> &str {
        XLSX_WRITE
    }

    fn description(&self) -> &str {
        "Create or overwrite an XLSX workbook with inline strings, numbers, booleans and blank cells. A backup is kept for undo."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "Workspace-relative destination ending in .xlsx."
                },
                "sheets": {
                    "type": "array",
                    "minItems": 1,
                    "maxItems": MAX_SHEETS,
                    "items": {
                        "type": "object",
                        "properties": {
                            "name": {
                                "type": "string",
                                "description": "Worksheet name (1-31 chars; no []:*?/\\ characters)."
                            },
                            "rows": {
                                "type": "array",
                                "maxItems": MAX_ROWS,
                                "items": {
                                    "type": "array",
                                    "maxItems": MAX_COLUMNS,
                                    "items": {
                                        "type": ["string", "number", "boolean", "null"]
                                    }
                                }
                            }
                        },
                        "required": ["name", "rows"],
                        "additionalProperties": false
                    }
                }
            },
            "required": ["path", "sheets"],
            "additionalProperties": false
        })
    }

    fn risk(&self, _args: &Value) -> RiskLevel {
        write_risk()
    }

    async fn start(&self, ctx: ToolContext, args: Value) -> Result<ToolStart, ToolError> {
        let args: XlsxWriteArgs = parse_args(XLSX_WRITE, args)?;
        require_extension(XLSX_WRITE, &args.path, XLSX_EXT)?;
        validate_sheets(&args.sheets)?;

        let bytes = build_xlsx(&args.sheets)?;
        let ws = crate::path::resolve_workspace_path(&ctx.workspace_root, &args.path)?;
        let outcome = write_reversible(&ctx, &ws, &bytes, XLSX_WRITE).await?;
        let sheet_count = args.sheets.len();
        let row_count: usize = args.sheets.iter().map(|sheet| sheet.rows.len()).sum();
        let preview = format!(
            "wrote {XLSX_EXT} workbook {} ({sheet_count} sheets, {row_count} rows, {} bytes)",
            ws.relative, outcome.bytes_written
        );

        let mut metadata = outcome.metadata();
        if let Value::Object(map) = &mut metadata {
            map.insert("path".to_owned(), json!(ws.relative));
            map.insert("format".to_owned(), json!(XLSX_EXT));
            map.insert("sheets".to_owned(), json!(sheet_count));
            map.insert("rows".to_owned(), json!(row_count));
        }

        Ok(ToolStart::Completed(ToolOutput {
            content: format!(
                "wrote {sheet_count} worksheets ({row_count} rows) to {} (undo backup: {})",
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

fn validate_sheets(sheets: &[SheetInput]) -> Result<(), ToolError> {
    if sheets.is_empty() {
        return Err(ToolError::invalid(
            XLSX_WRITE,
            "at least one worksheet is required",
        ));
    }
    if sheets.len() > MAX_SHEETS {
        return Err(ToolError::invalid(
            XLSX_WRITE,
            format!("at most {MAX_SHEETS} worksheets are supported"),
        ));
    }

    let mut seen = HashSet::new();
    let mut total_cells = 0usize;
    let mut text_bytes = 0usize;
    for sheet in sheets {
        let name = sheet.name.trim();
        if name.is_empty() {
            return Err(ToolError::invalid(
                XLSX_WRITE,
                "worksheet name must not be empty",
            ));
        }
        if name.chars().count() > 31 {
            return Err(ToolError::invalid(
                XLSX_WRITE,
                format!("worksheet name {name:?} exceeds 31 characters"),
            ));
        }
        if name.contains(['[', ']', ':', '*', '?', '/', '\\']) {
            return Err(ToolError::invalid(
                XLSX_WRITE,
                format!("worksheet name {name:?} contains a reserved character"),
            ));
        }
        if !seen.insert(name.to_lowercase()) {
            return Err(ToolError::invalid(
                XLSX_WRITE,
                format!("duplicate worksheet name {name:?}"),
            ));
        }
        if sheet.rows.len() > MAX_ROWS {
            return Err(ToolError::invalid(
                XLSX_WRITE,
                format!("worksheet {name:?} has more than {MAX_ROWS} rows"),
            ));
        }
        for (index, row) in sheet.rows.iter().enumerate() {
            if row.len() > MAX_COLUMNS {
                return Err(ToolError::invalid(
                    XLSX_WRITE,
                    format!(
                        "worksheet {name:?} row {} has more than {MAX_COLUMNS} columns",
                        index + 1
                    ),
                ));
            }
            total_cells += row.len();
            for value in row {
                if let Value::String(text) = value {
                    text_bytes += text.len();
                }
            }
        }
    }
    if total_cells > MAX_CELLS {
        return Err(ToolError::invalid(
            XLSX_WRITE,
            format!("workbook has {total_cells} cells; the maximum is {MAX_CELLS}"),
        ));
    }
    if text_bytes as u64 > MAX_INPUT_BYTES {
        return Err(ToolError::invalid(
            XLSX_WRITE,
            format!("cell text is {text_bytes} bytes; the maximum is {MAX_INPUT_BYTES}"),
        ));
    }
    Ok(())
}

fn build_xlsx(sheets: &[SheetInput]) -> Result<Vec<u8>, ToolError> {
    let mut content_types = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
         <Types xmlns=\"{CONTENT_TYPES_NS}\">\
         <Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
         <Default Extension=\"xml\" ContentType=\"application/xml\"/>\
         <Override PartName=\"/xl/workbook.xml\" ContentType=\"{WORKBOOK_CONTENT_TYPE}\"/>"
    );
    let mut workbook = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
         <workbook xmlns=\"{SPREADSHEET_NS}\" \
         xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\">\
         <sheets>"
    );
    let mut workbook_rels = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
         <Relationships xmlns=\"{RELATIONSHIPS_NS}\">"
    );
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();

    for (index, sheet) in sheets.iter().enumerate() {
        let number = index + 1;
        let part = format!("xl/worksheets/sheet{number}.xml");
        content_types.push_str(&format!(
            "<Override PartName=\"/{part}\" ContentType=\"{WORKSHEET_CONTENT_TYPE}\"/>"
        ));
        workbook.push_str(&format!(
            "<sheet name=\"{}\" sheetId=\"{number}\" r:id=\"rId{number}\"/>",
            escape_xml(&sheet.name)
        ));
        workbook_rels.push_str(&format!(
            "<Relationship Id=\"rId{number}\" Type=\"{WORKSHEET_REL}\" Target=\"worksheets/sheet{number}.xml\"/>"
        ));
        entries.push((part, worksheet_xml(&sheet.rows)?.into_bytes()));
    }

    content_types.push_str("</Types>");
    workbook.push_str("</sheets></workbook>");
    workbook_rels.push_str("</Relationships>");

    let root_rels = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
         <Relationships xmlns=\"{RELATIONSHIPS_NS}\">\
         <Relationship Id=\"rId1\" Type=\"{OFFICE_DOCUMENT_REL}\" Target=\"xl/workbook.xml\"/>\
         </Relationships>"
    );

    let mut all = vec![
        ("[Content_Types].xml".to_owned(), content_types.into_bytes()),
        ("_rels/.rels".to_owned(), root_rels.into_bytes()),
        ("xl/workbook.xml".to_owned(), workbook.into_bytes()),
        (
            "xl/_rels/workbook.xml.rels".to_owned(),
            workbook_rels.into_bytes(),
        ),
    ];
    all.append(&mut entries);
    build_zip(XLSX_WRITE, all)
}

fn worksheet_xml(rows: &[Vec<Value>]) -> Result<String, ToolError> {
    let mut xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
         <worksheet xmlns=\"{SPREADSHEET_NS}\"><sheetData>"
    );
    for (row_index, row) in rows.iter().enumerate() {
        let row_number = row_index + 1;
        xml.push_str(&format!("<row r=\"{row_number}\">"));
        for (column, value) in row.iter().enumerate() {
            let reference = format!("{}{row_number}", column_name(column));
            match value {
                Value::Null => {}
                Value::String(text) => {
                    xml.push_str(&format!(
                        "<c r=\"{reference}\" t=\"inlineStr\"><is><t xml:space=\"preserve\">{}</t></is></c>",
                        escape_xml(text)
                    ));
                }
                Value::Bool(value) => {
                    let flag = if *value { 1 } else { 0 };
                    xml.push_str(&format!("<c r=\"{reference}\" t=\"b\"><v>{flag}</v></c>"));
                }
                Value::Number(number) => {
                    xml.push_str(&format!("<c r=\"{reference}\"><v>{number}</v></c>"));
                }
                _ => {
                    return Err(ToolError::invalid(
                        XLSX_WRITE,
                        format!("cell {reference} must be a string, number, boolean or null"),
                    ));
                }
            }
        }
        xml.push_str("</row>");
    }
    xml.push_str("</sheetData></worksheet>");
    Ok(xml)
}

fn column_name(index: usize) -> String {
    let mut value = index + 1;
    let mut letters = String::new();
    while value > 0 {
        let remainder = (value - 1) % 26;
        letters.insert(0, char::from(b'A' + remainder as u8));
        value = (value - 1) / 26;
    }
    letters
}
