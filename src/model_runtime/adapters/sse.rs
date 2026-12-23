#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SseEvent {
    pub(crate) event: Option<String>,
    pub(crate) data: String,
}

pub(crate) struct IncrementalSseFramer {
    buffer: Vec<u8>,
    first_line: bool,
    after_cr: bool,
    event: Option<String>,
    data: Vec<String>,
}

impl IncrementalSseFramer {
    pub(crate) fn new() -> Self {
        Self {
            buffer: Vec::new(),
            first_line: true,
            after_cr: false,
            event: None,
            data: Vec::new(),
        }
    }

    pub(crate) fn push(&mut self, chunk: &[u8]) -> Result<Vec<SseEvent>, std::str::Utf8Error> {
        let mut events = Vec::new();
        for part in chunk.split_inclusive(|byte| matches!(byte, b'\r' | b'\n')) {
            if std::mem::take(&mut self.after_cr) && part == b"\n" {
                continue;
            }
            self.after_cr = part.ends_with(b"\r");
            if !self.after_cr && !part.ends_with(b"\n") {
                self.buffer.extend_from_slice(part);
                break;
            }
            events.extend(self.process_line(&part[..part.len() - 1])?);
        }
        Ok(events)
    }

    pub(crate) fn finish(&mut self) -> Result<Vec<SseEvent>, std::str::Utf8Error> {
        let mut events = Vec::new();
        if !self.buffer.is_empty() {
            events.extend(self.process_line(&[])?);
        }
        events.extend(self.dispatch());
        Ok(events)
    }

    fn process_line(&mut self, tail: &[u8]) -> Result<Option<SseEvent>, std::str::Utf8Error> {
        let line = if self.buffer.is_empty() {
            tail
        } else {
            self.buffer.extend_from_slice(tail);
            &self.buffer
        };
        let line = std::str::from_utf8(line)?;
        let line = if std::mem::take(&mut self.first_line) {
            line.strip_prefix('\u{feff}').unwrap_or(line)
        } else {
            line
        };
        let event = if line.is_empty() {
            self.dispatch()
        } else {
            let (field, value) = line.split_once(':').unwrap_or((line, ""));
            let value = value.strip_prefix(' ').unwrap_or(value);
            match field {
                "event" => self.event = Some(value.to_owned()),
                "data" => self.data.push(value.to_owned()),
                _ => {}
            }
            None
        };
        self.buffer.clear();
        Ok(event)
    }

    fn dispatch(&mut self) -> Option<SseEvent> {
        let event = self.event.take();
        if self.data.is_empty() {
            return None;
        }
        Some(SseEvent {
            event,
            data: std::mem::take(&mut self.data).join("\n"),
        })
    }
}

#[cfg(test)]
#[path = "../../../tests/internal/model_runtime/adapters/sse/tests.rs"]
mod tests;
