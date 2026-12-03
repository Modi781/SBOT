//! Minimal incremental Server-Sent Events decoder for provider streams.

/// Decodes SSE byte chunks into `data:` payloads.
///
/// Lines are buffered as raw bytes so a multi-byte UTF-8 character split across
/// network chunks is never corrupted. Comments and non-`data` fields are
/// ignored; multiple `data:` lines in one event are joined with `\n`.
#[derive(Debug, Default)]
pub(crate) struct SseDecoder {
    line_buffer: Vec<u8>,
    data: String,
    has_data: bool,
}

impl SseDecoder {
    /// Feed a chunk and return every complete event payload it finishes.
    pub(crate) fn push(&mut self, chunk: &[u8]) -> Vec<String> {
        let mut events = Vec::new();
        let mut start = 0usize;
        for (index, byte) in chunk.iter().enumerate() {
            if *byte == b'\n' {
                self.line_buffer.extend_from_slice(&chunk[start..index]);
                let line = std::mem::take(&mut self.line_buffer);
                self.handle_line(&String::from_utf8_lossy(&line), &mut events);
                start = index + 1;
            }
        }
        self.line_buffer.extend_from_slice(&chunk[start..]);
        events
    }

    /// Flush any trailing partial line and pending event at end of stream.
    pub(crate) fn finish(&mut self) -> Vec<String> {
        let mut events = Vec::new();
        if !self.line_buffer.is_empty() {
            let line = std::mem::take(&mut self.line_buffer);
            self.handle_line(&String::from_utf8_lossy(&line), &mut events);
        }
        if self.has_data {
            events.push(std::mem::take(&mut self.data));
            self.has_data = false;
        }
        events
    }

    fn handle_line(&mut self, line: &str, events: &mut Vec<String>) {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.is_empty() {
            if self.has_data {
                events.push(std::mem::take(&mut self.data));
                self.has_data = false;
            }
            return;
        }
        if line.starts_with(':') {
            return;
        }
        if let Some(rest) = line.strip_prefix("data:") {
            let value = rest.strip_prefix(' ').unwrap_or(rest);
            if self.has_data {
                self.data.push('\n');
            }
            self.data.push_str(value);
            self.has_data = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_crlf_events_and_partial_lines() {
        let mut decoder = SseDecoder::default();
        assert_eq!(decoder.push(b"data: hel"), Vec::<String>::new());
        assert_eq!(
            decoder.push(b"lo\r\n\r\ndata: wor"),
            vec!["hello".to_owned()]
        );
        assert_eq!(decoder.push(b"ld\r\n\r\n"), vec!["world".to_owned()]);
        assert!(decoder.finish().is_empty());
    }

    #[test]
    fn joins_multiline_data_and_ignores_comments() {
        let mut decoder = SseDecoder::default();
        let events = decoder.push(b": ping\nevent: message\ndata: a\ndata: b\n\n");
        assert_eq!(events, vec!["a\nb".to_owned()]);
    }

    #[test]
    fn flushes_pending_data_at_eof() {
        let mut decoder = SseDecoder::default();
        assert!(decoder.push(b"data: tail").is_empty());
        assert_eq!(decoder.finish(), vec!["tail".to_owned()]);
        assert!(decoder.finish().is_empty());
    }

    #[test]
    fn keeps_multibyte_utf8_across_chunks() {
        let mut decoder = SseDecoder::default();
        let text = "data: 你好\n\n";
        let bytes = text.as_bytes();
        let split = 8; // inside the first CJK character
        assert!(decoder.push(&bytes[..split]).is_empty());
        assert_eq!(decoder.push(&bytes[split..]), vec!["你好".to_owned()]);
    }
}
