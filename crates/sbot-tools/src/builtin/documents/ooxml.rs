//! Small OOXML/zip helpers shared by the DOCX, XLSX and PPTX tools.

use std::io::{Cursor, Read, Write};

use quick_xml::XmlVersion;
use quick_xml::events::BytesStart;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::error::ToolError;

/// Maximum decompressed size of a single XML part.
pub(crate) const MAX_XML_BYTES: usize = 32 * 1024 * 1024;

type ZipCursor<'a> = Cursor<&'a [u8]>;

/// Build an OOXML package from named parts using deflate compression.
pub(crate) fn build_zip(tool: &str, entries: Vec<(String, Vec<u8>)>) -> Result<Vec<u8>, ToolError> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .unix_permissions(0o644);

    for (name, data) in entries {
        writer
            .start_file(name, options)
            .map_err(|err| ToolError::invalid(tool, format!("failed to add zip entry: {err}")))?;
        writer
            .write_all(&data)
            .map_err(|err| ToolError::invalid(tool, format!("failed to write zip entry: {err}")))?;
    }

    let cursor = writer
        .finish()
        .map_err(|err| ToolError::invalid(tool, format!("failed to finish zip package: {err}")))?;
    Ok(cursor.into_inner())
}

/// Open a package from memory, reporting a clear format error on failure.
pub(crate) fn open_zip<'a>(
    tool: &str,
    bytes: &'a [u8],
    format: &str,
) -> Result<ZipArchive<ZipCursor<'a>>, ToolError> {
    ZipArchive::new(Cursor::new(bytes)).map_err(|err| {
        ToolError::invalid(
            tool,
            format!("not a valid {format} package (zip error: {err})"),
        )
    })
}

/// Read one package part, returning `None` when it is absent.
pub(crate) fn read_part(
    tool: &str,
    zip: &mut ZipArchive<ZipCursor<'_>>,
    name: &str,
) -> Result<Option<Vec<u8>>, ToolError> {
    let mut entry = match zip.by_name(name) {
        Ok(entry) => entry,
        Err(zip::result::ZipError::FileNotFound) => return Ok(None),
        Err(err) => {
            return Err(ToolError::invalid(
                tool,
                format!("failed to open package part {name}: {err}"),
            ));
        }
    };

    let mut bytes = Vec::new();
    entry
        .by_ref()
        .take(MAX_XML_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|err| ToolError::invalid(tool, format!("failed to read {name}: {err}")))?;
    if bytes.len() > MAX_XML_BYTES {
        return Err(ToolError::invalid(
            tool,
            format!("package part {name} exceeds the {MAX_XML_BYTES} byte limit"),
        ));
    }
    Ok(Some(bytes))
}

/// Read a UTF-8 XML part, returning `None` when it is absent.
pub(crate) fn read_xml_part(
    tool: &str,
    zip: &mut ZipArchive<ZipCursor<'_>>,
    name: &str,
) -> Result<Option<String>, ToolError> {
    let Some(bytes) = read_part(tool, zip, name)? else {
        return Ok(None);
    };
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|err| ToolError::invalid(tool, format!("{name} is not valid UTF-8: {err}")))
}

/// Read a required XML part.
pub(crate) fn require_xml_part(
    tool: &str,
    zip: &mut ZipArchive<ZipCursor<'_>>,
    name: &str,
) -> Result<String, ToolError> {
    read_xml_part(tool, zip, name)?
        .ok_or_else(|| ToolError::invalid(tool, format!("package is missing required part {name}")))
}

/// XML-escape text or attribute values. Invalid XML 1.0 control characters
/// are dropped rather than producing a corrupt document.
pub(crate) fn escape_xml(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\t' | '\n' | '\r' => out.push(ch),
            c if (c as u32) >= 0x20 => out.push(c),
            _ => {}
        }
    }
    out
}

/// Text for a general entity reference event (`&amp;`, `&#x1F600;`, ...).
///
/// quick-xml 0.42 reports entity references separately from text events, so
/// every text collector must handle both. Only the five predefined XML
/// entities and character references are resolved; unknown entity names are
/// preserved verbatim.
pub(crate) fn reference_text(reference: &quick_xml::events::BytesRef<'_>) -> String {
    if let Ok(Some(ch)) = reference.resolve_char_ref() {
        return ch.to_string();
    }
    match reference.as_ref() {
        "amp" => "&".to_owned(),
        "lt" => "<".to_owned(),
        "gt" => ">".to_owned(),
        "quot" => "\"".to_owned(),
        "apos" => "'".to_owned(),
        other => format!("&{other};"),
    }
}

/// Value of the first attribute whose local name matches, with entities
/// decoded (works for prefixed attributes such as `r:id`).
pub(crate) fn attr_value(element: &BytesStart<'_>, local: &str) -> Option<String> {
    element
        .attributes()
        .flatten()
        .find(|attr| attr.key.local_name().as_ref() == local)
        .and_then(|attr| attr.normalized_value(XmlVersion::Implicit1_0).ok())
        .map(|value| value.into_owned())
}

/// Normalize a zip part path, resolving `.`/`..` segments.
pub(crate) fn normalize_part_path(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    let normalized = path.replace('\\', "/");
    for segment in normalized.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

/// Resolve a relationship target against the directory of its source part.
pub(crate) fn resolve_part_path(base_dir: &str, target: &str) -> String {
    let target = target.replace('\\', "/");
    if target.starts_with('/') {
        normalize_part_path(target.trim_start_matches('/'))
    } else if base_dir.is_empty() {
        normalize_part_path(&target)
    } else {
        normalize_part_path(&format!("{base_dir}/{target}"))
    }
}
