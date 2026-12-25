//! Incremental Server-Sent-Events parser, invariant under byte chunking.

/// Maximum size of one pending event (data + partial line), 1 MiB.
pub const MAX_EVENT_BYTES: usize = 1024 * 1024;

/// One dispatched SSE event. Only the `data` field matters here; `event:`,
/// `id:` and `retry:` lines are ignored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseEvent {
    pub data: String,
}

/// Feeds on arbitrary byte chunks (possibly cut mid-line, mid UTF-8 character
/// or between `\r` and `\n`) and yields complete events.
///
/// Lines are assembled as bytes and only decoded (lossily) once complete, so
/// no split can corrupt a character. If a single event exceeds
/// [`MAX_EVENT_BYTES`] the parser stops accumulating, drops everything and
/// reports it through [`SseParser::is_overflowed`]. A leading UTF-8 BOM is
/// stripped once at the start of the stream.
#[derive(Debug, Default)]
pub struct SseParser {
    /// Bytes of the current, not yet terminated, line (plus a lone trailing `\r`).
    buf: Vec<u8>,
    /// Accumulated `data:` lines of the current event, joined with `\n`.
    data: Vec<u8>,
    has_data: bool,
    overflowed: bool,
    /// Whether the optional leading UTF-8 BOM has been dealt with.
    bom_done: bool,
}

impl SseParser {
    pub fn new() -> SseParser {
        SseParser::default()
    }

    /// True once an event exceeded [`MAX_EVENT_BYTES`]; nothing more is yielded.
    pub fn is_overflowed(&self) -> bool {
        self.overflowed
    }

    pub fn push(&mut self, bytes: &[u8]) -> Vec<SseEvent> {
        let mut out = Vec::new();
        if self.overflowed {
            return out;
        }
        self.buf.extend_from_slice(bytes);
        if !self.bom_done {
            const BOM: &[u8] = "\u{feff}".as_bytes();
            if self.buf.starts_with(BOM) {
                self.buf.drain(..BOM.len());
                self.bom_done = true;
            } else if BOM.starts_with(&self.buf) {
                // Possibly a BOM cut in two: wait for more bytes.
                return out;
            } else {
                self.bom_done = true;
            }
        }
        let mut start = 0;
        loop {
            let rest = &self.buf[start..];
            let Some(pos) = rest.iter().position(|b| *b == b'\n' || *b == b'\r') else {
                break;
            };
            let mut consumed = pos + 1;
            if rest[pos] == b'\r' {
                match rest.get(pos + 1) {
                    // Cannot tell yet whether this is `\r` or `\r\n`.
                    None => break,
                    Some(b'\n') => consumed += 1,
                    Some(_) => {}
                }
            }
            let line = rest[..pos].to_vec();
            start += consumed;
            if let Some(ev) = self.handle_line(&line) {
                out.push(ev);
            }
            if self.overflowed {
                break;
            }
        }
        self.buf.drain(..start);
        if self.buf.len() + self.data.len() > MAX_EVENT_BYTES {
            self.overflowed = true;
        }
        if self.overflowed {
            self.buf = Vec::new();
            self.data = Vec::new();
        }
        out
    }

    fn handle_line(&mut self, line: &[u8]) -> Option<SseEvent> {
        if line.is_empty() {
            if !self.has_data {
                return None;
            }
            self.has_data = false;
            let data = std::mem::take(&mut self.data);
            return Some(SseEvent {
                data: String::from_utf8_lossy(&data).into_owned(),
            });
        }
        if line[0] == b':' {
            return None;
        }
        let (field, value) = match line.iter().position(|b| *b == b':') {
            Some(i) => {
                let v = &line[i + 1..];
                (&line[..i], v.strip_prefix(b" ").unwrap_or(v))
            }
            None => (line, &line[0..0]),
        };
        if field == b"data" {
            if self.has_data {
                self.data.push(b'\n');
            }
            self.data.extend_from_slice(value);
            self.has_data = true;
            if self.data.len() > MAX_EVENT_BYTES {
                self.overflowed = true;
            }
        }
        None
    }
}
