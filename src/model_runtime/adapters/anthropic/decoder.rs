use crate::model_runtime::{
    FailureKind, FailurePhase, ModelEvent, ModelFailure, ModelStreamDecoder, OpaqueReplayState,
    ProtocolId, ReplayProducer, ReplayScope, RetryHint, TerminalStatus,
};

use super::super::sse::{IncrementalSseFramer, SseEvent};

use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;

pub(super) struct AnthropicDecoder {
    pub(super) framer: IncrementalSseFramer,
    pub(super) blocks: BTreeMap<usize, AnthropicBlockState>,
    pub(super) usage: Option<AnthropicUsage>,
    pub(super) stop_reason: Option<String>,
    pub(super) response_id: Option<String>,
    pub(super) message_started: bool,
    pub(super) message_stopped: bool,
    pub(super) stop_announced: bool,
    pub(super) finished: bool,
    /// Under `display: "updates"` a thinking block with text is a progress update.
    pub(super) progress_updates: bool,
}

pub(super) struct AnthropicBlockState {
    pub(super) kind: String,
    pub(super) id: Option<String>,
    pub(super) name: Option<String>,
    pub(super) text: String,
    pub(super) signature: String,
    pub(super) redacted_data: String,
    pub(super) arguments: String,
    pub(super) accepts_argument_deltas: bool,
    pub(super) initial_empty_input: bool,
    pub(super) done: bool,
}

impl AnthropicDecoder {
    pub(super) fn new(progress_updates: bool) -> Self {
        Self {
            framer: IncrementalSseFramer::new(),
            blocks: BTreeMap::new(),
            usage: None,
            stop_reason: None,
            response_id: None,
            message_started: false,
            message_stopped: false,
            stop_announced: false,
            finished: false,
            progress_updates,
        }
    }

    pub(super) fn consume(
        &mut self,
        events: Vec<SseEvent>,
    ) -> Result<Vec<ModelEvent>, ModelFailure> {
        let mut output = Vec::new();
        for event in events {
            let parsed: AnthropicEvent = serde_json::from_str(&event.data).map_err(|error| {
                ModelFailure::new(FailurePhase::Decode, FailureKind::MalformedResponse)
                    .with_code("malformed_json")
                    .with_detail(error.to_string())
            })?;
            self.apply_event(parsed, &mut output)?;
        }
        Ok(output)
    }

    pub(super) fn consume_typed(
        &mut self,
        events: impl IntoIterator<Item = AnthropicEvent>,
    ) -> Result<Vec<ModelEvent>, ModelFailure> {
        let mut output = Vec::new();
        for event in events {
            self.apply_event(event, &mut output)?;
        }
        Ok(output)
    }

    fn apply_event(
        &mut self,
        parsed: AnthropicEvent,
        output: &mut Vec<ModelEvent>,
    ) -> Result<(), ModelFailure> {
        if self.finished {
            return Err(anthropic_invalid("event received after terminal"));
        }
        match parsed.event_type.as_str() {
            "ping" => {}
            "message_start" => {
                if self.message_started {
                    return Err(anthropic_invalid("duplicate message_start"));
                }
                self.message_started = true;
                if let Some(message) = parsed.message {
                    if let Some(id) = message.id.filter(|id| !id.is_empty()) {
                        self.response_id = Some(id.clone());
                        output.push(ModelEvent::ResponseMetadata { response_id: id });
                    }
                    if let Some(usage) = message.usage {
                        self.usage
                            .get_or_insert_with(AnthropicUsage::default)
                            .merge(usage);
                    }
                }
            }
            "content_block_start" => {
                if self.stop_announced {
                    return Err(anthropic_invalid("content block after stop reason"));
                }
                if !self.message_started {
                    return Err(anthropic_invalid(
                        "message_start is required before content blocks",
                    ));
                }
                let index = parsed
                    .index
                    .ok_or_else(|| anthropic_invalid("content block index is required"))?;
                let block = parsed
                    .content_block
                    .ok_or_else(|| anthropic_invalid("content block is required"))?;
                let kind = block.block_type.clone();
                let initial_input = block.input.clone();
                if kind == "tool_use"
                    && initial_input
                        .as_ref()
                        .is_some_and(|value| !value.is_object())
                {
                    return Err(anthropic_invalid("tool input must be an object"));
                }
                let state = AnthropicBlockState {
                    kind: kind.clone(),
                    id: block.id.clone(),
                    name: block.name.clone(),
                    text: block
                        .text
                        .clone()
                        .or(block.thinking.clone())
                        .unwrap_or_default(),
                    signature: block.signature.clone().unwrap_or_default(),
                    redacted_data: block.data.clone().unwrap_or_default(),
                    arguments: initial_input
                        .as_ref()
                        .filter(|value| value.is_object())
                        .map(Value::to_string)
                        .unwrap_or_default(),
                    accepts_argument_deltas: initial_input.as_ref().is_none_or(|value| {
                        value.as_object().is_some_and(|object| object.is_empty())
                    }),
                    initial_empty_input: initial_input.as_ref().is_some_and(|value| {
                        value.as_object().is_some_and(|object| object.is_empty())
                    }),
                    done: false,
                };
                if self.blocks.insert(index, state).is_some() {
                    return Err(anthropic_invalid("duplicate content block"));
                }
                match kind.as_str() {
                    "text" => {
                        if let Some(text) = block.text.filter(|text| !text.is_empty()) {
                            output.push(ModelEvent::TextDelta { text });
                        }
                    }
                    "thinking" | "redacted_thinking" => {
                        let item_id = block.id.unwrap_or_else(|| format!("thinking-{index}"));
                        output.push(ModelEvent::ReasoningStarted {
                            item_id: item_id.clone(),
                        });
                        if !self.progress_updates
                            && let Some(text) = block.thinking.filter(|text| !text.is_empty())
                        {
                            output.push(ModelEvent::ReasoningDelta { item_id, text });
                        }
                    }
                    "tool_use" => {
                        let id = block
                            .id
                            .ok_or_else(|| anthropic_invalid("tool id is required"))?;
                        let name = block
                            .name
                            .ok_or_else(|| anthropic_invalid("tool name is required"))?;
                        output.push(ModelEvent::ToolStarted {
                            id: id.clone(),
                            name,
                        });
                        if let Some(input) = block.input.filter(|value| {
                            value.as_object().is_some_and(|object| !object.is_empty())
                        }) {
                            output.push(ModelEvent::ToolArgumentsDelta {
                                id,
                                delta: input.to_string(),
                            });
                        }
                    }
                    _ => {}
                }
            }
            "content_block_delta" => {
                if self.stop_announced {
                    return Err(anthropic_invalid("content delta after stop reason"));
                }
                let index = parsed
                    .index
                    .ok_or_else(|| anthropic_invalid("content block index is required"))?;
                let state = self
                    .blocks
                    .get_mut(&index)
                    .ok_or_else(|| anthropic_invalid("content block was not started"))?;
                if state.done {
                    return Err(anthropic_invalid("content block is already complete"));
                }
                if !matches!(
                    state.kind.as_str(),
                    "text" | "thinking" | "redacted_thinking" | "tool_use"
                ) {
                    return Ok(());
                }
                let delta = parsed
                    .delta
                    .ok_or_else(|| anthropic_invalid("content block delta is required"))?;
                match delta.delta_type.as_str() {
                    "text_delta" => {
                        if state.kind != "text" {
                            return Err(anthropic_invalid("text delta kind mismatch"));
                        }
                        let text = delta.text.unwrap_or_default();
                        output.push(ModelEvent::TextDelta { text });
                    }
                    "thinking_delta" => {
                        if state.kind != "thinking" {
                            return Err(anthropic_invalid("thinking delta kind mismatch"));
                        }
                        let text = delta.thinking.unwrap_or_default();
                        state.text.push_str(&text);
                        if !self.progress_updates {
                            output.push(ModelEvent::ReasoningDelta {
                                item_id: state
                                    .id
                                    .clone()
                                    .unwrap_or_else(|| format!("thinking-{index}")),
                                text,
                            });
                        }
                    }
                    "signature_delta" => {
                        if state.kind != "thinking" {
                            return Err(anthropic_invalid("signature delta kind mismatch"));
                        }
                        state
                            .signature
                            .push_str(&delta.signature.unwrap_or_default());
                    }
                    "input_json_delta" => {
                        if state.kind != "tool_use" {
                            return Err(anthropic_invalid("input json delta kind mismatch"));
                        }
                        if !state.accepts_argument_deltas {
                            return Err(anthropic_invalid(
                                "tool input delta follows complete initial input",
                            ));
                        }
                        if state.initial_empty_input {
                            state.arguments.clear();
                            state.initial_empty_input = false;
                        }
                        let text = delta.partial_json.unwrap_or_default();
                        state.arguments.push_str(&text);
                        output.push(ModelEvent::ToolArgumentsDelta {
                            id: state
                                .id
                                .clone()
                                .ok_or_else(|| anthropic_invalid("tool id is required"))?,
                            delta: text,
                        });
                    }
                    _ => {}
                }
            }
            "content_block_stop" => {
                let index = parsed
                    .index
                    .ok_or_else(|| anthropic_invalid("content block index is required"))?;
                if let Some(state) = self.blocks.get_mut(&index) {
                    if state.done {
                        return Err(anthropic_invalid("duplicate content block stop"));
                    }
                    state.done = true;
                    if state.kind == "thinking" || state.kind == "redacted_thinking" {
                        let item_id = state
                            .id
                            .clone()
                            .unwrap_or_else(|| format!("thinking-{index}"));
                        let replayable = if state.kind == "thinking" {
                            !state.signature.is_empty()
                        } else {
                            !state.redacted_data.is_empty()
                        };
                        let block = if state.kind == "thinking" {
                            serde_json::json!({
                                "type": "thinking",
                                "thinking": state.text,
                                "signature": state.signature,
                            })
                        } else {
                            serde_json::json!({
                                "type": "redacted_thinking",
                                "data": state.redacted_data,
                            })
                        };
                        let replay = replayable.then(|| {
                            OpaqueReplayState::new(
                                "anthropic.thinking_blocks",
                                1,
                                ReplayProducer {
                                    scope: ReplayScope::Protocol,
                                    protocol_id: ProtocolId::new("anthropic")
                                        .expect("built-in protocol id"),
                                    profile_identity: None,
                                    route_identity: None,
                                },
                                Value::Array(vec![block]),
                            )
                        });
                        output.push(ModelEvent::ReasoningDone {
                            item_id,
                            text: state.text.clone(),
                            replay,
                            progress_update: self.progress_updates
                                && state.kind == "thinking"
                                && !state.text.is_empty(),
                        });
                    }
                } else {
                    return Err(anthropic_invalid("content block was not started"));
                }
            }
            "message_delta" => {
                if !self.message_started || self.message_stopped {
                    return Err(anthropic_invalid("message_delta out of order"));
                }
                if self.blocks.values().any(|block| !block.done) {
                    return Err(anthropic_invalid(
                        "message_delta before content blocks completed",
                    ));
                }
                self.stop_announced = true;
                if let Some(usage) = parsed.usage {
                    self.usage
                        .get_or_insert_with(AnthropicUsage::default)
                        .merge(usage);
                }
                let stop_reason = parsed
                    .stop_reason
                    .or_else(|| parsed.delta.and_then(|delta| delta.stop_reason))
                    .filter(|reason| !reason.is_empty());
                if let Some(reason) = stop_reason {
                    if self.blocks.values().any(|block| !block.done) {
                        return Err(anthropic_invalid(
                            "stop reason before content blocks completed",
                        ));
                    }
                    if let Some(previous) = &self.stop_reason
                        && previous != &reason
                    {
                        return Err(anthropic_invalid("mismatched stop reasons"));
                    }
                    self.stop_reason = Some(reason);
                }
            }
            "message_stop" => {
                if !self.message_started || self.message_stopped {
                    return Err(anthropic_invalid("invalid message_stop"));
                }
                self.message_stopped = true;
                self.finish_message(output)?;
            }
            "error" => {
                output.push(ModelEvent::Failure(anthropic_provider_error(parsed.error)));
                self.finished = true;
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn finish_message(
        &mut self,
        output: &mut Vec<ModelEvent>,
    ) -> Result<(), ModelFailure> {
        if !self.message_stopped {
            return Err(anthropic_invalid("message_stop is required"));
        }
        let reason = self
            .stop_reason
            .as_deref()
            .ok_or_else(|| anthropic_invalid("missing stop reason"))?;
        if self.blocks.values().any(|block| !block.done) {
            return Err(anthropic_invalid("incomplete content block"));
        }
        let has_tools = self.blocks.values().any(|block| block.kind == "tool_use");
        if reason == "tool_use" && !has_tools {
            return Err(anthropic_invalid(
                "tool_use stop reason requires tool blocks",
            ));
        }
        let truncated = matches!(reason, "max_tokens" | "model_context_window_exceeded");
        if has_tools && !truncated && reason != "tool_use" {
            return Err(anthropic_invalid("stop reason does not match tool blocks"));
        }
        if !truncated {
            for state in self
                .blocks
                .values()
                .filter(|block| block.kind == "tool_use")
            {
                let arguments = if state.arguments.is_empty() {
                    "{}"
                } else {
                    state.arguments.as_str()
                };
                let input: Value = serde_json::from_str(arguments).map_err(|error| {
                    ModelFailure::new(FailurePhase::Decode, FailureKind::MalformedResponse)
                        .with_code("malformed_tool_arguments")
                        .with_detail(error.to_string())
                })?;
                output.push(ModelEvent::ToolDone {
                    id: state
                        .id
                        .clone()
                        .ok_or_else(|| anthropic_invalid("tool id is required"))?,
                    name: state
                        .name
                        .clone()
                        .ok_or_else(|| anthropic_invalid("tool name is required"))?,
                    arguments: input,
                });
            }
        }
        let status = match reason {
            "end_turn" | "stop_sequence" => TerminalStatus::Completed,
            "tool_use" => TerminalStatus::ToolUse,
            "pause_turn" => TerminalStatus::Pause,
            "refusal" => TerminalStatus::Refusal,
            "max_tokens" | "model_context_window_exceeded" => TerminalStatus::Length,
            _ => return Err(anthropic_invalid("unknown stop reason")),
        };
        if let Some(usage) = &self.usage {
            // Anthropic splits the prompt into three buckets; emit one inclusive count.
            let cached_read = usage.cache_read_input_tokens.unwrap_or(0);
            let cached_write = usage
                .cache_creation_input_tokens
                .or(usage.cache_write_input_tokens)
                .unwrap_or(0);
            let input_tokens = usage
                .input_tokens
                .saturating_add(cached_read)
                .saturating_add(cached_write);
            output.push(ModelEvent::Usage {
                input_tokens,
                output_tokens: usage.output_tokens,
                total_tokens: input_tokens.saturating_add(usage.output_tokens),
                reasoning_tokens: None,
                cached_input_tokens: usage.cache_read_input_tokens,
            });
            if usage.cache_read_input_tokens.unwrap_or(0) > 0
                || usage.cache_creation_input_tokens.unwrap_or(0) > 0
                || usage.cache_write_input_tokens.unwrap_or(0) > 0
            {
                output.push(ModelEvent::Cache {
                    hit: usage.cache_read_input_tokens.unwrap_or(0) > 0,
                    read_tokens: usage.cache_read_input_tokens.unwrap_or(0),
                    write_tokens: usage
                        .cache_creation_input_tokens
                        .or(usage.cache_write_input_tokens)
                        .unwrap_or(0),
                });
            }
        }
        output.push(ModelEvent::Terminal { status });
        self.finished = true;
        Ok(())
    }
}

#[derive(Debug, Deserialize, Default)]
pub(super) struct AnthropicResponse {
    #[serde(default)]
    pub(super) id: Option<String>,
    #[serde(default)]
    pub(super) content: Vec<AnthropicContentBlock>,
    #[serde(default)]
    pub(super) stop_reason: Option<String>,
    #[serde(default)]
    pub(super) usage: Option<AnthropicUsage>,
}

pub(super) fn decode_anthropic_json(
    value: Value,
    progress_updates: bool,
) -> Result<Vec<ModelEvent>, ModelFailure> {
    let response: AnthropicResponse = serde_json::from_value(value).map_err(|error| {
        ModelFailure::new(FailurePhase::Decode, FailureKind::MalformedResponse)
            .with_code("malformed_anthropic_response")
            .with_detail(error.to_string())
    })?;
    let mut events = Vec::with_capacity(response.content.len() * 2 + 3);
    events.push(AnthropicEvent {
        event_type: "message_start".into(),
        message: Some(AnthropicMessageStart {
            id: response.id,
            usage: response.usage,
        }),
        ..AnthropicEvent::default()
    });
    for (index, content_block) in response.content.into_iter().enumerate() {
        events.push(AnthropicEvent {
            event_type: "content_block_start".into(),
            index: Some(index),
            content_block: Some(content_block),
            ..AnthropicEvent::default()
        });
        events.push(AnthropicEvent {
            event_type: "content_block_stop".into(),
            index: Some(index),
            ..AnthropicEvent::default()
        });
    }
    events.push(AnthropicEvent {
        event_type: "message_delta".into(),
        delta: Some(AnthropicDelta {
            stop_reason: response.stop_reason,
            ..AnthropicDelta::default()
        }),
        ..AnthropicEvent::default()
    });
    events.push(AnthropicEvent {
        event_type: "message_stop".into(),
        ..AnthropicEvent::default()
    });
    AnthropicDecoder::new(progress_updates).consume_typed(events)
}

impl ModelStreamDecoder for AnthropicDecoder {
    fn push(&mut self, chunk: &[u8]) -> Result<Vec<ModelEvent>, ModelFailure> {
        let events = self
            .framer
            .push(chunk)
            .map_err(|_| anthropic_invalid("invalid_utf8"))?;
        self.consume(events)
    }
    fn finish(&mut self) -> Result<Vec<ModelEvent>, ModelFailure> {
        let events = self
            .framer
            .finish()
            .map_err(|_| anthropic_invalid("invalid_utf8"))?;
        let output = self.consume(events)?;
        if !self.finished {
            return Err(
                ModelFailure::new(FailurePhase::Finish, FailureKind::MalformedResponse)
                    .with_code("missing_message_stop")
                    .with_retry_hint(RetryHint::Retryable),
            );
        }
        Ok(output)
    }
}

pub(super) fn anthropic_invalid(detail: &str) -> ModelFailure {
    ModelFailure::new(FailurePhase::Decode, FailureKind::MalformedResponse)
        .with_code("invalid_anthropic_event")
        .with_detail(detail)
}

#[derive(Debug, Deserialize, Default)]
pub(super) struct AnthropicEvent {
    #[serde(rename = "type", default)]
    pub(super) event_type: String,
    #[serde(default)]
    pub(super) index: Option<usize>,
    #[serde(default)]
    pub(super) message: Option<AnthropicMessageStart>,
    #[serde(default)]
    pub(super) content_block: Option<AnthropicContentBlock>,
    #[serde(default)]
    pub(super) delta: Option<AnthropicDelta>,
    #[serde(default)]
    pub(super) usage: Option<AnthropicUsage>,
    #[serde(default)]
    pub(super) stop_reason: Option<String>,
    #[serde(default)]
    pub(super) error: Option<AnthropicError>,
}

#[derive(Debug, Deserialize, Default)]
pub(super) struct AnthropicMessageStart {
    #[serde(default)]
    pub(super) id: Option<String>,
    #[serde(default)]
    pub(super) usage: Option<AnthropicUsage>,
}

#[derive(Debug, Deserialize, Default)]
pub(super) struct AnthropicContentBlock {
    #[serde(rename = "type", default)]
    pub(super) block_type: String,
    #[serde(default)]
    pub(super) id: Option<String>,
    #[serde(default)]
    pub(super) name: Option<String>,
    #[serde(default)]
    pub(super) text: Option<String>,
    #[serde(default)]
    pub(super) thinking: Option<String>,
    #[serde(default)]
    pub(super) signature: Option<String>,
    #[serde(default)]
    pub(super) data: Option<String>,
    #[serde(default)]
    pub(super) input: Option<Value>,
}

#[derive(Debug, Deserialize, Default)]
pub(super) struct AnthropicDelta {
    #[serde(rename = "type", default)]
    pub(super) delta_type: String,
    #[serde(default)]
    pub(super) stop_reason: Option<String>,
    #[serde(default)]
    pub(super) text: Option<String>,
    #[serde(default)]
    pub(super) thinking: Option<String>,
    #[serde(default)]
    pub(super) signature: Option<String>,
    #[serde(default)]
    pub(super) partial_json: Option<String>,
    #[serde(default)]
    pub(super) data: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
pub(super) struct AnthropicUsage {
    #[serde(default)]
    pub(super) input_tokens: u64,
    #[serde(default)]
    pub(super) output_tokens: u64,
    #[serde(default)]
    pub(super) cache_read_input_tokens: Option<u64>,
    #[serde(default)]
    pub(super) cache_creation_input_tokens: Option<u64>,
    #[serde(default)]
    pub(super) cache_write_input_tokens: Option<u64>,
}

impl AnthropicUsage {
    pub(super) fn merge(&mut self, other: Self) {
        if other.input_tokens > 0 {
            self.input_tokens = other.input_tokens;
        }
        if other.output_tokens > 0 {
            self.output_tokens = other.output_tokens;
        }
        if other.cache_read_input_tokens.is_some() {
            self.cache_read_input_tokens = other.cache_read_input_tokens;
        }
        if other.cache_creation_input_tokens.is_some() {
            self.cache_creation_input_tokens = other.cache_creation_input_tokens;
        }
        if other.cache_write_input_tokens.is_some() {
            self.cache_write_input_tokens = other.cache_write_input_tokens;
        }
    }
}

#[derive(Debug, Deserialize)]
pub(super) struct AnthropicHttpErrorEnvelope {
    #[serde(default)]
    pub(super) error: Option<AnthropicError>,
}

#[derive(Debug, Deserialize, Default)]
pub(super) struct AnthropicError {
    #[serde(default)]
    r#type: Option<String>,
    #[serde(default)]
    pub(super) message: Option<String>,
}

pub(super) fn anthropic_provider_error(error: Option<AnthropicError>) -> ModelFailure {
    let error = error.unwrap_or_default();
    let code = error.r#type.unwrap_or_else(|| "provider_error".into());
    let normalized = code.to_ascii_lowercase();
    let kind = if normalized.contains("rate") {
        FailureKind::RateLimited
    } else if normalized.contains("timeout") {
        FailureKind::Timeout
    } else if normalized.contains("auth") || normalized.contains("permission") {
        FailureKind::Authentication
    } else if normalized.contains("invalid") || normalized.contains("request_too_large") {
        FailureKind::InvalidRequest
    } else {
        FailureKind::Http
    };
    let retryable = matches!(kind, FailureKind::RateLimited | FailureKind::Timeout)
        || matches!(
            normalized.as_str(),
            "overloaded_error" | "server_error" | "api_error"
        );
    ModelFailure::new(FailurePhase::Decode, kind)
        .with_code(code)
        .with_retry_hint(if retryable {
            RetryHint::Retryable
        } else {
            RetryHint::Never
        })
        .with_detail(error.message.unwrap_or_default())
}
