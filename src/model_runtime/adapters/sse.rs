#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SseEvent {
    pub(crate) event: Option<String>,
    pub(crate) data: String,
}

pub(crate) struct IncrementalSseFramer {
    pub(super) buffer: Vec<u8>,
    pub(super) event: Option<String>,
    pub(super) data: Vec<String>,
}

impl IncrementalSseFramer {
    pub(crate) fn new() -> Self {
        Self {
            buffer: Vec::new(),
            event: None,
            data: Vec::new(),
        }
    }

    pub(crate) fn push(&mut self, chunk: &[u8]) -> Result<Vec<SseEvent>, std::str::Utf8Error> {
        self.buffer.extend_from_slice(chunk);
        self.drain_lines(false)
    }

    pub(crate) fn finish(&mut self) -> Result<Vec<SseEvent>, std::str::Utf8Error> {
        let mut events = self.drain_lines(true)?;
        if let Some(event) = self.dispatch() {
            events.push(event);
        }
        Ok(events)
    }

    pub(super) fn drain_lines(
        &mut self,
        flush_partial: bool,
    ) -> Result<Vec<SseEvent>, std::str::Utf8Error> {
        let mut events = Vec::new();
        let mut consumed = 0usize;
        while let Some(relative) = self.buffer[consumed..]
            .iter()
            .position(|byte| *byte == b'\n' || *byte == b'\r')
        {
            let index = consumed + relative;
            let delimiter = self.buffer[index];
            if delimiter == b'\r' && index + 1 == self.buffer.len() && !flush_partial {
                break;
            }
            let line = self.buffer[consumed..index].to_vec();
            consumed = index + 1;
            if delimiter == b'\r' && self.buffer.get(consumed) == Some(&b'\n') {
                consumed += 1;
            }
            events.extend(self.process_line(&line)?);
        }
        if flush_partial && consumed < self.buffer.len() {
            let line = self.buffer[consumed..].to_vec();
            events.extend(self.process_line(&line)?);
            consumed = self.buffer.len();
        }
        self.buffer.drain(..consumed);
        Ok(events)
    }

    pub(super) fn process_line(
        &mut self,
        line: &[u8],
    ) -> Result<Vec<SseEvent>, std::str::Utf8Error> {
        let line = std::str::from_utf8(line)?;
        if line.is_empty() {
            return Ok(self.dispatch().into_iter().collect());
        }
        if line.starts_with(':') {
            return Ok(Vec::new());
        }
        let (field, value) = line.split_once(':').unwrap_or((line, ""));
        let value = value.strip_prefix(' ').unwrap_or(value);
        match field {
            "event" => self.event = Some(value.to_owned()),
            "data" => self.data.push(value.to_owned()),
            _ => {}
        }
        Ok(Vec::new())
    }

    pub(super) fn dispatch(&mut self) -> Option<SseEvent> {
        if self.data.is_empty() {
            self.event = None;
            return None;
        }
        Some(SseEvent {
            event: self.event.take(),
            data: std::mem::take(&mut self.data).join("\n"),
        })
    }
}

#[cfg(test)]
#[path = "../../../tests/internal/model_runtime/adapters/sse/tests.rs"]
mod tests;
