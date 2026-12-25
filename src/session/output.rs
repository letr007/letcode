use super::{AssistantDeltaEvent, ReasoningDeltaEvent, SessionResumeSource, SessionTransportEvent};
use crate::tool::ToolOutputStream;
use std::collections::{BTreeMap, VecDeque};

const WINDOW_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct OutputState {
    pub reply: Vec<ReplyPart>,
    pub tools: BTreeMap<String, OutputWindow>,
    pub shells: BTreeMap<String, OutputWindow>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ReplyPart {
    Assistant(AssistantDeltaEvent),
    Reasoning(ReasoningDeltaEvent),
}

impl OutputState {
    pub(crate) fn apply(&mut self, event: &SessionTransportEvent) {
        use SessionTransportEvent::*;

        match event {
            AssistantDelta(delta) if !delta.delta.is_empty() => match self.reply.last_mut() {
                Some(ReplyPart::Assistant(part)) if part.message_id == delta.message_id => {
                    part.delta.push_str(&delta.delta);
                }
                _ => self.reply.push(ReplyPart::Assistant(delta.clone())),
            },
            ReasoningDelta(delta) if !delta.delta.is_empty() => match self.reply.last_mut() {
                Some(ReplyPart::Reasoning(part)) if part.item_id == delta.item_id => {
                    part.delta.push_str(&delta.delta);
                }
                _ => self.reply.push(ReplyPart::Reasoning(delta.clone())),
            },
            ReasoningDone(done) => self.reply.retain(|part| {
                !matches!(part, ReplyPart::Reasoning(delta) if delta.item_id == done.item_id)
            }),
            AssistantDone {
                message_id: Some(id),
            } => self.reply.retain(|part| {
                !matches!(part, ReplyPart::Assistant(delta) if delta.message_id.as_ref() == Some(id))
            }),
            AssistantPersisted { .. } | AssistantDone { message_id: None } => self.reply.clear(),
            ToolOutputDelta(delta) if !delta.chunk.is_empty() => {
                self.tools
                    .entry(delta.call_id.clone())
                    .or_default()
                    .push(delta.stream, &delta.chunk);
            }
            ToolFinished(done) => {
                self.tools.remove(&done.call_id);
            }
            ToolCancelled(cancelled) => {
                self.tools.remove(&cancelled.call_id);
            }
            ToolBatchFinished => self.tools.clear(),
            UserShellOutput {
                id, stream, chunk, ..
            } if !chunk.is_empty() => {
                self.shells
                    .entry(id.clone())
                    .or_default()
                    .push(*stream, chunk);
            }
            UserShellFinished { id, .. } => {
                self.shells.remove(id);
            }
            TurnStarted | TurnFinished { .. } | Done => {
                self.reply.clear();
                self.tools.clear();
            }
            SessionStarted { .. }
            | SessionResumed {
                source: SessionResumeSource::Loaded,
                ..
            } => *self = Self::default(),
            _ => {}
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct OutputWindow {
    chunks: VecDeque<(ToolOutputStream, String)>,
    bytes: usize,
}

impl OutputWindow {
    pub(crate) fn chunks(&self) -> impl Iterator<Item = (ToolOutputStream, &str)> {
        self.chunks
            .iter()
            .map(|(stream, text)| (*stream, text.as_str()))
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.bytes == 0
    }

    pub(crate) fn push(&mut self, stream: ToolOutputStream, mut chunk: &str) {
        if chunk.len() >= WINDOW_BYTES {
            self.chunks.clear();
            self.bytes = 0;
            chunk = &chunk[chunk.ceil_char_boundary(chunk.len() - WINDOW_BYTES)..];
        }
        let remaining = WINDOW_BYTES - chunk.len();
        while self.bytes > remaining {
            let first = &mut self.chunks[0].1;
            let remove = first.ceil_char_boundary(self.bytes - remaining);
            if remove == first.len() {
                self.chunks.pop_front();
            } else {
                first.drain(..remove);
            }
            self.bytes -= remove;
        }
        self.bytes += chunk.len();
        match self.chunks.back_mut() {
            Some((previous, text)) if *previous == stream => text.push_str(chunk),
            _ => self.chunks.push_back((stream, chunk.to_owned())),
        }
    }
}

#[cfg(test)]
#[path = "../../tests/internal/session/output/output_tests.rs"]
mod tests;
