//! Business-log redaction applied before bytes reach the terminal or a file.
//!
//! The daemon never attempts to sanitize structured audit data here: audit
//! entries live in the store's append-only hash chain. This module only guards
//! the human-facing tracing output, where ad hoc errors and tool summaries can
//! still contain credentials. Redaction is value-only and delimiter-preserving
//! so JSON log lines stay valid.

use std::io::{self, Write};

use tracing_subscriber::fmt::writer::MakeWriter;

/// Replacement written for a detected secret value.
pub const REDACTED: &str = "[REDACTED]";

/// `key=value` markers; matching is ASCII case-insensitive.
const EQUALS_MARKERS: &[&str] = &["token=", "password=", "secret=", "api_key=", "apikey="];

/// `Bearer` markers; matching is ASCII case-insensitive.
const BEARER_MARKERS: &[&str] = &["authorization: bearer ", "bearer "];

/// Well-known provider token prefixes.
const TOKEN_PREFIXES: &[&str] = &["sk-", "ghp_", "AKIA"];

/// PEM armor start; everything after it is treated as key material.
const PEM_BEGIN: &str = "-----BEGIN";

#[derive(Clone, Copy)]
enum MarkerKind {
    /// Value ends at a delimiter that must survive redaction.
    Value,
    /// Same delimiters as [`MarkerKind::Value`], preceded by `Bearer`.
    Bearer,
    /// Value runs to the end of the line (or a JSON string quote).
    Pem,
}

/// Redact credential-looking values from one log line.
///
/// Quotes, commas, braces and brackets are never removed, so a line that was
/// valid JSON before redaction stays parseable afterwards. Markers are preserved
/// (including their original case) and only values are replaced; a PEM block is
/// replaced from `-----BEGIN` onwards because the armor itself identifies key
/// material.
pub fn redact_line(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut output = String::with_capacity(line.len());
    let mut index = 0;
    while index < bytes.len() {
        if let Some((marker_len, kind)) = marker_at(&line[index..]) {
            let value_start = index + marker_len;
            let value_end = match kind {
                MarkerKind::Pem => {
                    output.push_str(REDACTED);
                    scan_pem_end(bytes, value_start)
                }
                MarkerKind::Bearer | MarkerKind::Value => {
                    output.push_str(&line[index..value_start]);
                    output.push_str(REDACTED);
                    scan_value_end(bytes, value_start)
                }
            };
            index = value_end;
        } else if let Some(run_len) = token_prefix_run(&line[index..]) {
            output.push_str(REDACTED);
            index += run_len;
        } else {
            let ch = line[index..]
                .chars()
                .next()
                .expect("index always points at a char boundary");
            output.push(ch);
            index += ch.len_utf8();
        }
    }
    output
}

fn marker_at(rest: &str) -> Option<(usize, MarkerKind)> {
    if starts_with_ignore_ascii_case(rest, PEM_BEGIN) {
        return Some((PEM_BEGIN.len(), MarkerKind::Pem));
    }
    for marker in BEARER_MARKERS {
        if starts_with_ignore_ascii_case(rest, marker) {
            return Some((marker.len(), MarkerKind::Bearer));
        }
    }
    for marker in EQUALS_MARKERS {
        if starts_with_ignore_ascii_case(rest, marker) {
            return Some((marker.len(), MarkerKind::Value));
        }
    }
    None
}

/// Length of a prefixed token (`sk-…`, `ghp_…`, `AKIA…`) including the prefix.
fn token_prefix_run(rest: &str) -> Option<usize> {
    for prefix in TOKEN_PREFIXES {
        let Some(after) = rest.strip_prefix(prefix) else {
            continue;
        };
        let run = after
            .bytes()
            .take_while(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
            .count();
        if run >= 8 {
            return Some(prefix.len() + run);
        }
    }
    None
}

fn starts_with_ignore_ascii_case(value: &str, prefix: &str) -> bool {
    value
        .get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}

fn scan_value_end(bytes: &[u8], start: usize) -> usize {
    let mut end = start;
    while end < bytes.len() && !is_value_boundary(bytes[end]) {
        end += 1;
    }
    end
}

/// A PEM block is normally the rest of the line. Inside a JSON string it ends
/// at the closing quote so the surrounding object remains valid.
fn scan_pem_end(bytes: &[u8], start: usize) -> usize {
    let mut end = start;
    while end < bytes.len() && bytes[end] != b'"' {
        end += 1;
    }
    end
}

fn is_value_boundary(byte: u8) -> bool {
    byte.is_ascii_whitespace() || matches!(byte, b'&' | b'"' | b'\'' | b',' | b'}' | b']')
}

/// A [`Write`] adapter that redacts each complete line before forwarding it.
///
/// Partial lines are buffered until a newline arrives, or until [`flush`] is
/// called. UTF-8 errors in captured bytes are replaced lossily rather than
/// failing the log write.
///
/// [`flush`]: Write::flush
pub struct RedactingWriter<W: Write> {
    inner: W,
    buffer: Vec<u8>,
}

impl<W: Write> RedactingWriter<W> {
    pub fn new(inner: W) -> Self {
        Self {
            inner,
            buffer: Vec::new(),
        }
    }
}

impl<W: Write> Write for RedactingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.buffer.extend_from_slice(buf);
        while let Some(position) = self.buffer.iter().position(|byte| *byte == b'\n') {
            let text = String::from_utf8_lossy(&self.buffer[..position]);
            let redacted = redact_line(text.as_ref());
            self.inner.write_all(redacted.as_bytes())?;
            self.inner.write_all(b"\n")?;
            self.buffer.drain(..=position);
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if !self.buffer.is_empty() {
            let text = String::from_utf8_lossy(&self.buffer);
            let redacted = redact_line(text.as_ref());
            self.inner.write_all(redacted.as_bytes())?;
            self.buffer.clear();
        }
        self.inner.flush()
    }
}

/// [`MakeWriter`] used by `sbotd` when `log.redact` is enabled.
#[derive(Clone, Copy, Default)]
pub struct RedactingMakeWriter;

impl<'a> MakeWriter<'a> for RedactingMakeWriter {
    type Writer = RedactingWriter<io::Stdout>;

    fn make_writer(&'a self) -> Self::Writer {
        RedactingWriter::new(io::stdout())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_marker_values() {
        assert_eq!(redact_line("token=abc123"), "token=[REDACTED]");
        assert_eq!(
            redact_line("Password=hunter2&user=alice"),
            "Password=[REDACTED]&user=alice"
        );
        assert_eq!(redact_line("api_key=abc"), "api_key=[REDACTED]");
    }

    #[test]
    fn redaction_keeps_json_valid() {
        let output = redact_line(r#"{"msg":"password=hunter2","other":"ok"}"#);
        assert!(!output.contains("hunter2"));
        let value: serde_json::Value = serde_json::from_str(&output).unwrap();
        assert_eq!(value["msg"], "password=[REDACTED]");
        assert_eq!(value["other"], "ok");
    }

    #[test]
    fn redacts_authorization_and_token_prefixes() {
        assert_eq!(
            redact_line("Authorization: Bearer abc.def"),
            "Authorization: Bearer [REDACTED]"
        );
        assert_eq!(redact_line("key ghp_abcdefgh"), "key [REDACTED]");
        assert_eq!(redact_line("sk-abcdefghij"), "[REDACTED]");
        assert_eq!(redact_line("AKIAIOSFODNN7EXAMPLE"), "[REDACTED]");
    }

    #[test]
    fn redacts_pem_blocks_without_breaking_json() {
        let output = redact_line(r#"{"msg":"-----BEGIN RSA PRIVATE KEY-----MIIE"}"#);
        assert_eq!(output, r#"{"msg":"[REDACTED]"}"#);
        serde_json::from_str::<serde_json::Value>(&output).unwrap();
    }

    #[test]
    fn leaves_clean_lines_alone() {
        let line = r#"{"task_id":"task_01","message":"nothing to see"}"#;
        assert_eq!(redact_line(line), line);
    }

    #[test]
    fn writer_redacts_across_chunk_boundaries() {
        let mut writer = RedactingWriter::new(Vec::new());
        writer.write_all(b"token=ab").unwrap();
        writer.write_all(b"c\nother=ok").unwrap();
        writer.flush().unwrap();
        let output = String::from_utf8(writer.inner).unwrap();
        assert_eq!(output, "token=[REDACTED]\nother=ok");
    }
}
