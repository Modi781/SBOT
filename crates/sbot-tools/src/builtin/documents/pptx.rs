//! PPTX read/write built directly from PresentationML parts.
//!
//! The writer emits one title+content slide per input entry, plus a minimal
//! slide master, layout and theme. This is enough for LibreOffice and for the
//! `pptx.read` roundtrip; it intentionally does not preserve arbitrary PPTX
//! features on overwrite.

use std::collections::HashMap;

use quick_xml::Reader;
use quick_xml::events::Event;
use serde::Deserialize;
use serde_json::{Value, json};

use sbot_domain::RiskLevel;

use super::ooxml::{
    attr_value, build_zip, escape_xml, open_zip, read_xml_part, reference_text, require_xml_part,
    resolve_part_path,
};
use super::{
    MAX_INPUT_BYTES, MAX_SLIDES, MAX_TEXT_BYTES, read_workspace_bytes, require_extension,
    serialize_bounded_json, write_reversible, write_risk,
};
use crate::builtin::parse_args;
use crate::context::ToolContext;
use crate::error::ToolError;
use crate::tool::Tool;
use crate::types::{ToolOutput, ToolStart};

const PPTX_READ: &str = "pptx.read";
const PPTX_WRITE: &str = "pptx.write";
const PPTX_EXT: &str = "pptx";
const P_NS: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";
const A_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const R_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const CONTENT_TYPES_NS: &str = "http://schemas.openxmlformats.org/package/2006/content-types";
const RELATIONSHIPS_NS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const OFFICE_DOCUMENT_REL: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument";
const SLIDE_MASTER_REL: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideMaster";
const SLIDE_LAYOUT_REL: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout";
const SLIDE_REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide";
const THEME_REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/theme";
/// Total slide XML budget across a presentation read.
const MAX_TOTAL_XML_BYTES: usize = 64 * 1024 * 1024;

// ---------------------------------------------------------------------------
// pptx.read
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Clone, Copy)]
pub struct PptxReadTool;

impl PptxReadTool {
    pub const fn new() -> Self {
        Self
    }
}

#[derive(Debug, Deserialize)]
struct PptxReadArgs {
    path: String,
}

#[async_trait::async_trait]
impl Tool for PptxReadTool {
    fn name(&self) -> &str {
        PPTX_READ
    }

    fn description(&self) -> &str {
        "Extract title and body text from each slide of a PPTX file, in presentation order."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "Workspace-relative PPTX path."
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
        let args: PptxReadArgs = parse_args(PPTX_READ, args)?;
        let (ws, bytes) = read_workspace_bytes(&ctx, PPTX_READ, &args.path).await?;
        let mut zip = open_zip(PPTX_READ, &bytes, "PPTX")?;
        let presentation = require_xml_part(PPTX_READ, &mut zip, "ppt/presentation.xml")?;
        let (parts, truncated) = slide_parts(&mut zip, &presentation)?;

        let mut slides = Vec::with_capacity(parts.len());
        let mut total_xml_bytes = 0usize;
        let mut truncated = truncated;
        for (index, part) in parts.iter().enumerate() {
            let xml = read_xml_part(PPTX_READ, &mut zip, part)?.ok_or_else(|| {
                ToolError::invalid(PPTX_READ, format!("missing slide part {part}"))
            })?;
            total_xml_bytes += xml.len();
            if total_xml_bytes > MAX_TOTAL_XML_BYTES {
                truncated = true;
                break;
            }
            let parsed = parse_slide(&xml);
            slides.push(json!({
                "slide": index + 1,
                "title": parsed.title,
                "lines": parsed.lines,
            }));
        }

        let (content, returned_slides, text_truncated) =
            serialize_bounded_json(&slides, MAX_TEXT_BYTES)?;
        Ok(ToolStart::Completed(ToolOutput {
            content,
            metadata: json!({
                "path": ws.relative,
                "format": PPTX_EXT,
                "slides": returned_slides,
                "bytes": bytes.len(),
                "truncated": truncated || text_truncated,
            }),
            affected: None,
            preview: None,
            reversible: false,
            compensator: None,
            cost_micros: 0,
        }))
    }
}

/// Resolve slide parts in presentation order, falling back to numeric file
/// names when the presentation relationship graph is unavailable.
fn slide_parts(
    zip: &mut zip::ZipArchive<std::io::Cursor<&[u8]>>,
    presentation: &str,
) -> Result<(Vec<String>, bool), ToolError> {
    let rels_xml = read_xml_part(PPTX_READ, zip, "ppt/_rels/presentation.xml.rels")?;
    let rels = rels_xml
        .as_deref()
        .map(parse_relationships)
        .transpose()?
        .unwrap_or_default();

    let mut reader = Reader::from_str(presentation);
    let mut parts = Vec::new();
    let mut truncated = false;
    loop {
        let event = reader.read_event().map_err(|err| {
            ToolError::invalid(
                PPTX_READ,
                format!("failed to parse ppt/presentation.xml: {err}"),
            )
        })?;
        match event {
            Event::Eof => break,
            Event::Start(element) | Event::Empty(element) => {
                if element.local_name().as_ref() != "sldId" {
                    continue;
                }
                if parts.len() >= MAX_SLIDES {
                    truncated = true;
                    break;
                }
                let Some(rel_id) = attr_value(&element, "id") else {
                    continue;
                };
                let Some(target) = rels.get(&rel_id) else {
                    continue;
                };
                parts.push(resolve_part_path("ppt", target));
            }
            _ => {}
        }
    }

    if parts.is_empty() {
        let mut numbered: Vec<(u32, String)> = zip
            .file_names()
            .filter_map(|name| {
                let name = name.ok()?;
                let rest = name.strip_prefix("ppt/slides/slide")?;
                let number = rest.strip_suffix(".xml")?.parse::<u32>().ok()?;
                Some((number, name.into_owned()))
            })
            .collect();
        numbered.sort_by_key(|(number, _)| *number);
        truncated |= numbered.len() > MAX_SLIDES;
        parts = numbered
            .into_iter()
            .take(MAX_SLIDES)
            .map(|(_, name)| name)
            .collect();
    }
    Ok((parts, truncated))
}

fn parse_relationships(xml: &str) -> Result<HashMap<String, String>, ToolError> {
    let mut reader = Reader::from_str(xml);
    let mut rels = HashMap::new();
    loop {
        let event = reader.read_event().map_err(|err| {
            ToolError::invalid(
                PPTX_READ,
                format!("failed to parse ppt/_rels/presentation.xml.rels: {err}"),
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

struct ParsedSlide {
    title: String,
    lines: Vec<String>,
}

fn parse_slide(xml: &str) -> ParsedSlide {
    let mut reader = Reader::from_str(xml);
    let mut title = String::new();
    let mut lines = Vec::new();
    let mut shape_paragraphs: Vec<String> = Vec::new();
    let mut paragraph = String::new();
    let mut title_shape = false;
    let mut in_shape = false;
    let mut in_text = false;

    while let Ok(event) = reader.read_event() {
        match event {
            Event::Eof => break,
            Event::Start(element) => match element.local_name().as_ref() {
                "sp" => {
                    in_shape = true;
                    title_shape = false;
                    shape_paragraphs.clear();
                }
                "ph" => {
                    if matches!(
                        attr_value(&element, "type").as_deref(),
                        Some("title" | "ctrTitle")
                    ) {
                        title_shape = true;
                    }
                }
                "p" => paragraph.clear(),
                "t" => in_text = true,
                _ => {}
            },
            Event::Empty(element) => {
                if element.local_name().as_ref() == "ph"
                    && matches!(
                        attr_value(&element, "type").as_deref(),
                        Some("title" | "ctrTitle")
                    )
                {
                    title_shape = true;
                }
            }
            Event::Text(text) => {
                if in_text {
                    paragraph.push_str(&text.xml_content(quick_xml::XmlVersion::Implicit1_0));
                }
            }
            Event::GeneralRef(reference) => {
                if in_text {
                    paragraph.push_str(&reference_text(&reference));
                }
            }
            Event::End(element) => match element.local_name().as_ref() {
                "t" => in_text = false,
                "p" => shape_paragraphs.push(std::mem::take(&mut paragraph)),
                "sp" if in_shape => {
                    in_shape = false;
                    let paragraphs = std::mem::take(&mut shape_paragraphs);
                    if title_shape && title.is_empty() {
                        title = paragraphs.join(" ").trim().to_owned();
                    } else {
                        lines.extend(
                            paragraphs
                                .into_iter()
                                .filter(|line| !line.trim().is_empty()),
                        );
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }

    ParsedSlide { title, lines }
}

// ---------------------------------------------------------------------------
// pptx.write
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Clone, Copy)]
pub struct PptxWriteTool;

impl PptxWriteTool {
    pub const fn new() -> Self {
        Self
    }
}

#[derive(Debug, Deserialize)]
struct PptxWriteArgs {
    path: String,
    slides: Vec<SlideInput>,
}

#[derive(Debug, Deserialize)]
struct SlideInput {
    #[serde(default)]
    title: String,
    #[serde(default)]
    bullets: Vec<String>,
}

#[async_trait::async_trait]
impl Tool for PptxWriteTool {
    fn name(&self) -> &str {
        PPTX_WRITE
    }

    fn description(&self) -> &str {
        "Create or overwrite a PPTX deck with one title+content slide per entry. A backup is kept for undo."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "Workspace-relative destination ending in .pptx."
                },
                "slides": {
                    "type": "array",
                    "minItems": 1,
                    "maxItems": MAX_SLIDES,
                    "items": {
                        "type": "object",
                        "properties": {
                            "title": { "type": "string" },
                            "bullets": {
                                "type": "array",
                                "items": { "type": "string" }
                            }
                        },
                        "required": ["title"],
                        "additionalProperties": false
                    }
                }
            },
            "required": ["path", "slides"],
            "additionalProperties": false
        })
    }

    fn risk(&self, _args: &Value) -> RiskLevel {
        write_risk()
    }

    async fn start(&self, ctx: ToolContext, args: Value) -> Result<ToolStart, ToolError> {
        let args: PptxWriteArgs = parse_args(PPTX_WRITE, args)?;
        require_extension(PPTX_WRITE, &args.path, PPTX_EXT)?;
        if args.slides.is_empty() {
            return Err(ToolError::invalid(
                PPTX_WRITE,
                "at least one slide is required",
            ));
        }
        if args.slides.len() > MAX_SLIDES {
            return Err(ToolError::invalid(
                PPTX_WRITE,
                format!("at most {MAX_SLIDES} slides are supported"),
            ));
        }
        let text_bytes: usize = args
            .slides
            .iter()
            .map(|slide| slide.title.len() + slide.bullets.iter().map(String::len).sum::<usize>())
            .sum();
        if text_bytes as u64 > MAX_INPUT_BYTES {
            return Err(ToolError::invalid(
                PPTX_WRITE,
                format!("slide text is {text_bytes} bytes; the maximum is {MAX_INPUT_BYTES}"),
            ));
        }

        let bytes = build_pptx(&args.slides)?;
        let ws = crate::path::resolve_workspace_path(&ctx.workspace_root, &args.path)?;
        let outcome = write_reversible(&ctx, &ws, &bytes, PPTX_WRITE).await?;
        let slide_count = args.slides.len();
        let preview = format!(
            "wrote {PPTX_EXT} deck {} ({slide_count} slides, {} bytes)",
            ws.relative, outcome.bytes_written
        );

        let mut metadata = outcome.metadata();
        if let Value::Object(map) = &mut metadata {
            map.insert("path".to_owned(), json!(ws.relative));
            map.insert("format".to_owned(), json!(PPTX_EXT));
            map.insert("slides".to_owned(), json!(slide_count));
        }

        Ok(ToolStart::Completed(ToolOutput {
            content: format!(
                "wrote {slide_count} slides to {} (undo backup: {})",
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

fn build_pptx(slides: &[SlideInput]) -> Result<Vec<u8>, ToolError> {
    let mut content_types = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
         <Types xmlns=\"{CONTENT_TYPES_NS}\">\
         <Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
         <Default Extension=\"xml\" ContentType=\"application/xml\"/>\
         <Override PartName=\"/ppt/presentation.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml\"/>\
         <Override PartName=\"/ppt/slideMasters/slideMaster1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.slideMaster+xml\"/>\
         <Override PartName=\"/ppt/slideLayouts/slideLayout1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.slideLayout+xml\"/>\
         <Override PartName=\"/ppt/theme/theme1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.theme+xml\"/>"
    );
    let mut presentation = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
         <p:presentation xmlns:a=\"{A_NS}\" xmlns:r=\"{R_NS}\" xmlns:p=\"{P_NS}\" saveSubsetFonts=\"1\">\
         <p:sldMasterIdLst><p:sldMasterId id=\"2147483648\" r:id=\"rId1\"/></p:sldMasterIdLst>\
         <p:sldIdLst>"
    );
    let mut presentation_rels = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
         <Relationships xmlns=\"{RELATIONSHIPS_NS}\">\
         <Relationship Id=\"rId1\" Type=\"{SLIDE_MASTER_REL}\" Target=\"slideMasters/slideMaster1.xml\"/>"
    );
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();

    for (index, slide) in slides.iter().enumerate() {
        let number = index + 1;
        let rel_id = index + 2;
        let part = format!("ppt/slides/slide{number}.xml");
        content_types.push_str(&format!(
            "<Override PartName=\"/{part}\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.slide+xml\"/>"
        ));
        presentation.push_str(&format!(
            "<p:sldId id=\"{}\" r:id=\"rId{rel_id}\"/>",
            255 + rel_id
        ));
        presentation_rels.push_str(&format!(
            "<Relationship Id=\"rId{rel_id}\" Type=\"{SLIDE_REL}\" Target=\"slides/slide{number}.xml\"/>"
        ));
        let slide_rels = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
             <Relationships xmlns=\"{RELATIONSHIPS_NS}\">\
             <Relationship Id=\"rId1\" Type=\"{SLIDE_LAYOUT_REL}\" Target=\"../slideLayouts/slideLayout1.xml\"/>\
             </Relationships>"
        );
        entries.push((
            format!("ppt/slides/_rels/slide{number}.xml.rels"),
            slide_rels.into_bytes(),
        ));
        entries.push((part, slide_xml(slide).into_bytes()));
    }

    content_types.push_str("</Types>");
    presentation.push_str(
        "</p:sldIdLst><p:sldSz cx=\"12192000\" cy=\"6858000\" type=\"screen16x9\"/>\
         <p:notesSz cx=\"6858000\" cy=\"9144000\"/></p:presentation>",
    );
    presentation_rels.push_str("</Relationships>");

    let root_rels = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
         <Relationships xmlns=\"{RELATIONSHIPS_NS}\">\
         <Relationship Id=\"rId1\" Type=\"{OFFICE_DOCUMENT_REL}\" Target=\"ppt/presentation.xml\"/>\
         </Relationships>"
    );
    let master_rels = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
         <Relationships xmlns=\"{RELATIONSHIPS_NS}\">\
         <Relationship Id=\"rId1\" Type=\"{SLIDE_LAYOUT_REL}\" Target=\"../slideLayouts/slideLayout1.xml\"/>\
         <Relationship Id=\"rId2\" Type=\"{THEME_REL}\" Target=\"../theme/theme1.xml\"/>\
         </Relationships>"
    );
    let layout_rels = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
         <Relationships xmlns=\"{RELATIONSHIPS_NS}\">\
         <Relationship Id=\"rId1\" Type=\"{SLIDE_MASTER_REL}\" Target=\"../slideMasters/slideMaster1.xml\"/>\
         </Relationships>"
    );

    let mut all = vec![
        ("[Content_Types].xml".to_owned(), content_types.into_bytes()),
        ("_rels/.rels".to_owned(), root_rels.into_bytes()),
        ("ppt/presentation.xml".to_owned(), presentation.into_bytes()),
        (
            "ppt/_rels/presentation.xml.rels".to_owned(),
            presentation_rels.into_bytes(),
        ),
        (
            "ppt/slideMasters/slideMaster1.xml".to_owned(),
            slide_master_xml().into_bytes(),
        ),
        (
            "ppt/slideMasters/_rels/slideMaster1.xml.rels".to_owned(),
            master_rels.into_bytes(),
        ),
        (
            "ppt/slideLayouts/slideLayout1.xml".to_owned(),
            slide_layout_xml().into_bytes(),
        ),
        (
            "ppt/slideLayouts/_rels/slideLayout1.xml.rels".to_owned(),
            layout_rels.into_bytes(),
        ),
        ("ppt/theme/theme1.xml".to_owned(), theme_xml().into_bytes()),
    ];
    all.append(&mut entries);
    build_zip(PPTX_WRITE, all)
}

fn shape_tree_header() -> String {
    "<p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr>\
     <p:grpSpPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"0\" cy=\"0\"/>\
     <a:chOff x=\"0\" y=\"0\"/><a:chExt cx=\"0\" cy=\"0\"/></a:xfrm></p:grpSpPr>"
        .to_owned()
}

fn slide_xml(slide: &SlideInput) -> String {
    let title_paragraph = format!(
        "<a:p><a:r><a:rPr lang=\"en-US\" dirty=\"0\"/><a:t>{}</a:t></a:r></a:p>",
        escape_xml(&slide.title)
    );
    let body_paragraphs = if slide.bullets.is_empty() {
        "<a:p><a:endParaRPr lang=\"en-US\"/></a:p>".to_owned()
    } else {
        slide
            .bullets
            .iter()
            .map(|bullet| {
                format!(
                    "<a:p><a:pPr lvl=\"0\"/><a:r><a:rPr lang=\"en-US\" dirty=\"0\"/>\
                     <a:t>{}</a:t></a:r></a:p>",
                    escape_xml(bullet)
                )
            })
            .collect()
    };

    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
         <p:sld xmlns:a=\"{A_NS}\" xmlns:r=\"{R_NS}\" xmlns:p=\"{P_NS}\">\
         <p:cSld><p:spTree>{}<p:sp>\
         <p:nvSpPr><p:cNvPr id=\"2\" name=\"Title 1\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr>\
         <p:nvPr><p:ph type=\"title\"/></p:nvPr></p:nvSpPr>\
         <p:spPr><a:xfrm><a:off x=\"838200\" y=\"365125\"/><a:ext cx=\"10515600\" cy=\"1325563\"/></a:xfrm></p:spPr>\
         <p:txBody><a:bodyPr/><a:lstStyle/>{title_paragraph}</p:txBody></p:sp>\
         <p:sp>\
         <p:nvSpPr><p:cNvPr id=\"3\" name=\"Content 2\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr>\
         <p:nvPr><p:ph idx=\"1\"/></p:nvPr></p:nvSpPr>\
         <p:spPr><a:xfrm><a:off x=\"838200\" y=\"1825625\"/><a:ext cx=\"10515600\" cy=\"4351338\"/></a:xfrm></p:spPr>\
         <p:txBody><a:bodyPr/><a:lstStyle/>{body_paragraphs}</p:txBody></p:sp>\
         </p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sld>",
        shape_tree_header()
    )
}

fn slide_master_xml() -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
         <p:sldMaster xmlns:a=\"{A_NS}\" xmlns:r=\"{R_NS}\" xmlns:p=\"{P_NS}\">\
         <p:cSld><p:spTree>{}</p:spTree></p:cSld>\
         <p:clrMap bg1=\"lt1\" tx1=\"dk1\" bg2=\"lt2\" tx2=\"dk2\" accent1=\"accent1\" \
         accent2=\"accent2\" accent3=\"accent3\" accent4=\"accent4\" accent5=\"accent5\" \
         accent6=\"accent6\" hlink=\"hlink\" folHlink=\"folHlink\"/>\
         <p:sldLayoutIdLst><p:sldLayoutId id=\"2147483649\" r:id=\"rId1\"/></p:sldLayoutIdLst>\
         <p:txStyles><p:titleStyle/><p:bodyStyle/><p:otherStyle/></p:txStyles></p:sldMaster>",
        shape_tree_header()
    )
}

fn slide_layout_xml() -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
         <p:sldLayout xmlns:a=\"{A_NS}\" xmlns:r=\"{R_NS}\" xmlns:p=\"{P_NS}\" \
         type=\"titleAndContent\" preserve=\"1\">\
         <p:cSld name=\"Title and Content\"><p:spTree>{}\
         <p:sp><p:nvSpPr><p:cNvPr id=\"2\" name=\"Title 1\"/><p:cNvSpPr/>\
         <p:nvPr><p:ph type=\"title\"/></p:nvPr></p:nvSpPr>\
         <p:spPr><a:xfrm><a:off x=\"838200\" y=\"365125\"/><a:ext cx=\"10515600\" cy=\"1325563\"/></a:xfrm></p:spPr>\
         <p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:endParaRPr lang=\"en-US\"/></a:p></p:txBody></p:sp>\
         <p:sp><p:nvSpPr><p:cNvPr id=\"3\" name=\"Content 2\"/><p:cNvSpPr/>\
         <p:nvPr><p:ph idx=\"1\"/></p:nvPr></p:nvSpPr>\
         <p:spPr><a:xfrm><a:off x=\"838200\" y=\"1825625\"/><a:ext cx=\"10515600\" cy=\"4351338\"/></a:xfrm></p:spPr>\
         <p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:endParaRPr lang=\"en-US\"/></a:p></p:txBody></p:sp>\
         </p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sldLayout>",
        shape_tree_header()
    )
}

fn theme_xml() -> String {
    let line = "<a:ln w=\"6350\" cap=\"flat\" cmpd=\"sng\" algn=\"ctr\">\
                <a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill>\
                <a:prstDash val=\"solid\"/></a:ln>";
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
         <a:theme xmlns:a=\"{A_NS}\" name=\"Office Theme\"><a:themeElements>\
         <a:clrScheme name=\"Office\">\
         <a:dk1><a:sysClr val=\"windowText\" lastClr=\"000000\"/></a:dk1>\
         <a:lt1><a:sysClr val=\"window\" lastClr=\"FFFFFF\"/></a:lt1>\
         <a:dk2><a:srgbClr val=\"44546A\"/></a:dk2>\
         <a:lt2><a:srgbClr val=\"E7E6E6\"/></a:lt2>\
         <a:accent1><a:srgbClr val=\"4472C4\"/></a:accent1>\
         <a:accent2><a:srgbClr val=\"ED7D31\"/></a:accent2>\
         <a:accent3><a:srgbClr val=\"A5A5A5\"/></a:accent3>\
         <a:accent4><a:srgbClr val=\"FFC000\"/></a:accent4>\
         <a:accent5><a:srgbClr val=\"5B9BD5\"/></a:accent5>\
         <a:accent6><a:srgbClr val=\"70AD47\"/></a:accent6>\
         <a:hlink><a:srgbClr val=\"0563C1\"/></a:hlink>\
         <a:folHlink><a:srgbClr val=\"954F72\"/></a:folHlink></a:clrScheme>\
         <a:fontScheme name=\"Office\">\
         <a:majorFont><a:latin typeface=\"Calibri Light\"/><a:ea typeface=\"\"/><a:cs typeface=\"\"/></a:majorFont>\
         <a:minorFont><a:latin typeface=\"Calibri\"/><a:ea typeface=\"\"/><a:cs typeface=\"\"/></a:minorFont>\
         </a:fontScheme>\
         <a:fmtScheme name=\"Office\">\
         <a:fillStyleLst>\
         <a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill>\
         <a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill>\
         <a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill>\
         </a:fillStyleLst>\
         <a:lnStyleLst>{line}{line}{line}</a:lnStyleLst>\
         <a:effectStyleLst><a:effectStyle><a:effectLst/></a:effectStyle>\
         <a:effectStyle><a:effectLst/></a:effectStyle>\
         <a:effectStyle><a:effectLst/></a:effectStyle></a:effectStyleLst>\
         <a:bgFillStyleLst>\
         <a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill>\
         <a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill>\
         <a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill>\
         </a:bgFillStyleLst>\
         </a:fmtScheme></a:themeElements><a:objectDefaults/><a:extraClrSchemeLst/></a:theme>"
    )
}
