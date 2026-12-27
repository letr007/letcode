use crate::model::{
    BindingIdentity, FailureKind, FailurePhase, ModelEvent, ModelFailure, ModelStreamDecoder,
    OpaqueReplayState, ReplayProducer, ReplayScope, RetryHint, TerminalStatus,
};

use super::super::errors::{ResponsesError, error_failure};
use super::super::sse::{IncrementalSseFramer, SseEvent};
use super::variant::CompletionsFlavor;

use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;

pub(super) struct CompletionsDecoder {
    framer: IncrementalSseFramer,
    state: CompletionsState,
    done: bool,
}

struct CompletionsState {
    flavor: CompletionsFlavor,
    replay_producer: Option<ReplayProducer>,
    calls: BTreeMap<usize, CompletionCallState>,
    usage: Option<CompletionsUsage>,
    finish_reason: Option<String>,
    response_id: Option<String>,
    reasoning_started: bool,
    reasoning_text: String,
    encrypted_content: Option<String>,
    reasoning_done: bool,
    usage_emitted: bool,
    failed: bool,
    finished: bool,
}

struct CompletionCallState {
    id: String,
    name: String,
    arguments: String,
    done: bool,
    emitted: bool,
}

impl CompletionsDecoder {
    pub(super) fn new(flavor: CompletionsFlavor, identity: BindingIdentity) -> Self {
        Self {
            framer: IncrementalSseFramer::new(),
            state: CompletionsState::new(flavor, identity),
            done: false,
        }
    }

    fn consume_events(&mut self, events: Vec<SseEvent>) -> Result<Vec<ModelEvent>, ModelFailure> {
        let mut output = Vec::new();
        for event in events {
            if self.done {
                continue;
            }
            if event.data == "[DONE]" {
                if self.state.finish_reason.is_none() {
                    return Err(completions_invalid("DONE without finish reason"));
                }
                self.state.finish(&mut output)?;
                self.done = true;
                continue;
            }
            let parsed: CompletionsStreamChunk =
                serde_json::from_str(&event.data).map_err(|error| {
                    ModelFailure::new(FailurePhase::Decode, FailureKind::MalformedResponse)
                        .with_code("malformed_json")
                        .with_detail(error.to_string())
                })?;
            self.state.consume_chunk(parsed, &mut output)?;
            if self.state.failed {
                self.done = true;
            }
        }
        Ok(output)
    }
}

impl ModelStreamDecoder for CompletionsDecoder {
    fn push(&mut self, chunk: &[u8]) -> Result<Vec<ModelEvent>, ModelFailure> {
        let events = self
            .framer
            .push(chunk)
            .map_err(|_| completions_invalid("invalid_utf8"))?;
        self.consume_events(events)
    }

    fn finish(&mut self) -> Result<Vec<ModelEvent>, ModelFailure> {
        let events = self
            .framer
            .finish()
            .map_err(|_| completions_invalid("invalid_utf8"))?;
        let output = self.consume_events(events)?;
        if self.done {
            Ok(output)
        } else {
            Err(completions_incomplete("missing DONE marker"))
        }
    }
}

impl CompletionsState {
    fn new(flavor: CompletionsFlavor, identity: BindingIdentity) -> Self {
        Self {
            flavor,
            replay_producer: flavor
                .replay_namespace()
                .map(|_| ReplayProducer::new(ReplayScope::Profile, &identity)),
            calls: BTreeMap::new(),
            usage: None,
            finish_reason: None,
            response_id: None,
            reasoning_started: false,
            reasoning_text: String::new(),
            encrypted_content: None,
            reasoning_done: false,
            usage_emitted: false,
            failed: false,
            finished: false,
        }
    }

    fn consume_chunk(
        &mut self,
        chunk: CompletionsStreamChunk,
        output: &mut Vec<ModelEvent>,
    ) -> Result<(), ModelFailure> {
        if self.flavor == CompletionsFlavor::Minimax
            && let Some(status) = chunk.base_resp.filter(|status| status.status_code != 0)
        {
            output.push(ModelEvent::Failure(status.failure(FailurePhase::Decode)));
            self.failed = true;
            return Ok(());
        }
        if let Some(error) = chunk.error {
            let mut failure = error_failure(FailurePhase::Decode, Some(error));
            if self
                .flavor
                .quota_unavailable(failure.code.as_deref().unwrap_or_default())
            {
                failure.kind = FailureKind::QuotaExceeded;
            }
            output.push(ModelEvent::Failure(failure));
            self.failed = true;
            return Ok(());
        }
        if let Some(id) = chunk.id.filter(|id| !id.is_empty())
            && self.response_id.is_none()
        {
            self.response_id = Some(id.clone());
            output.push(ModelEvent::ResponseMetadata { response_id: id });
        }
        if chunk.choices.iter().any(|choice| choice.index != 0) {
            return Err(completions_invalid("only choice index 0 is supported"));
        }
        if let Some(usage) = chunk.usage {
            self.usage = Some(usage);
        }
        for choice in chunk.choices {
            self.consume_delta(choice.message.unwrap_or(choice.delta), output)?;
            if let Some(reason) = choice.finish_reason {
                if let Some(previous) = &self.finish_reason
                    && previous != &reason
                {
                    return Err(completions_invalid("mismatched finish reasons"));
                }
                self.finish_reason = Some(reason);
            }
        }
        Ok(())
    }

    fn consume_delta(
        &mut self,
        delta: CompletionsDelta,
        output: &mut Vec<ModelEvent>,
    ) -> Result<(), ModelFailure> {
        let CompletionsDelta {
            content,
            refusal,
            reasoning_content,
            thinking,
            reasoning,
            encrypted_content,
            tool_calls,
        } = delta;
        if self.flavor == CompletionsFlavor::Doubao
            && let Some(encrypted_content) = encrypted_content.filter(|value| !value.is_empty())
        {
            self.encrypted_content
                .get_or_insert_default()
                .push_str(&encrypted_content);
            if !self.reasoning_started {
                self.reasoning_started = true;
                output.push(ModelEvent::ReasoningStarted {
                    item_id: "reasoning".into(),
                });
            }
        }
        if let Some(reasoning) = reasoning_content
            .or(reasoning)
            .or(thinking)
            .and_then(CompatibleReasoningDelta::into_text)
        {
            if !self.reasoning_started {
                self.reasoning_started = true;
                output.push(ModelEvent::ReasoningStarted {
                    item_id: "reasoning".into(),
                });
            }
            self.reasoning_text.push_str(&reasoning);
            output.push(ModelEvent::ReasoningDelta {
                item_id: "reasoning".into(),
                text: reasoning,
            });
        }
        if let Some(content) = content.filter(|text| !text.is_empty()) {
            output.push(ModelEvent::TextDelta { text: content });
        }
        if let Some(refusal) = refusal.filter(|text| !text.is_empty()) {
            output.push(ModelEvent::TextDelta { text: refusal });
        }
        if let Some(tool_calls) = tool_calls {
            for fragment in tool_calls {
                self.consume_tool(fragment, output)?;
            }
        }
        Ok(())
    }

    fn consume_tool(
        &mut self,
        fragment: CompletionToolFragment,
        output: &mut Vec<ModelEvent>,
    ) -> Result<(), ModelFailure> {
        let CompletionToolFragment {
            index,
            id,
            function,
        } = fragment;
        let index = index.ok_or_else(|| completions_invalid("tool delta has no index"))?;
        let (name, arguments) = function
            .map(|function| (function.name, function.arguments))
            .unwrap_or((None, None));
        let state = self
            .calls
            .entry(index)
            .or_insert_with(|| CompletionCallState {
                id: id.clone().unwrap_or_default(),
                name: name.clone().unwrap_or_default(),
                arguments: String::new(),
                done: false,
                emitted: false,
            });
        // Some backends send an empty id/name on every fragment instead of omitting it.
        if let Some(id) = id.filter(|id| !id.is_empty()) {
            if state.emitted && !state.id.is_empty() && state.id != id {
                return Err(completions_invalid("tool call id changed"));
            }
            state.id = id;
        }
        if let Some(name) = name.filter(|name| !name.is_empty()) {
            if state.emitted && !state.name.is_empty() && state.name != name {
                return Err(completions_invalid("tool call name changed"));
            }
            state.name = name;
        }
        if let Some(arguments) = arguments.as_deref() {
            state.arguments.push_str(arguments);
        }
        if !state.id.is_empty() && !state.name.is_empty() && !state.emitted {
            state.emitted = true;
            output.push(ModelEvent::ToolStarted {
                id: state.id.clone(),
                name: state.name.clone(),
            });
            if !state.arguments.is_empty() {
                output.push(ModelEvent::ToolArgumentsDelta {
                    id: state.id.clone(),
                    delta: state.arguments.clone(),
                });
            }
        } else if state.emitted
            && let Some(arguments) = arguments
            && !arguments.is_empty()
        {
            output.push(ModelEvent::ToolArgumentsDelta {
                id: state.id.clone(),
                delta: arguments,
            });
        }
        Ok(())
    }

    fn finish(&mut self, output: &mut Vec<ModelEvent>) -> Result<(), ModelFailure> {
        if self.finished {
            return Ok(());
        }
        let reason = self
            .finish_reason
            .as_deref()
            .ok_or_else(|| completions_invalid("missing finish reason"))?
            .to_owned();
        self.finish_reason_done(output);
        match reason.as_str() {
            "stop" => {
                if !self.calls.is_empty() {
                    return Err(completions_invalid("stop with tool calls"));
                }
                self.emit_usage(output);
                output.push(ModelEvent::Terminal {
                    status: TerminalStatus::Completed,
                });
            }
            "tool_calls" | "function_call" | "length" => {
                let truncated = reason == "length";
                if !truncated {
                    if self.calls.values().any(|call| {
                        call.id.is_empty()
                            || call.name.is_empty()
                            || call.arguments.is_empty()
                            || serde_json::from_str::<Value>(&call.arguments).is_err()
                    }) {
                        return Err(completions_invalid("incomplete tool call"));
                    }
                    for call in self.calls.values_mut() {
                        if !call.done {
                            let args = serde_json::from_str(&call.arguments)
                                .map_err(|_| completions_invalid("invalid tool arguments"))?;
                            call.done = true;
                            output.push(ModelEvent::ToolDone {
                                id: call.id.clone(),
                                name: call.name.clone(),
                                arguments: args,
                            });
                        }
                    }
                }
                let status = if truncated {
                    TerminalStatus::Length
                } else {
                    TerminalStatus::ToolUse
                };
                self.emit_usage(output);
                output.push(ModelEvent::Terminal { status });
            }
            "content_filter" | "refusal" => {
                let status = if reason == "content_filter" {
                    TerminalStatus::ContentFilter
                } else {
                    TerminalStatus::Refusal
                };
                self.emit_usage(output);
                output.push(ModelEvent::Terminal { status });
            }
            "aborted" => {
                self.emit_usage(output);
                output.push(ModelEvent::Terminal {
                    status: TerminalStatus::Incomplete,
                });
            }
            "insufficient_system_resource" => {
                self.emit_usage(output);
                output.push(ModelEvent::Failure(
                    ModelFailure::new(FailurePhase::Finish, FailureKind::Http)
                        .with_code("insufficient_system_resource")
                        .with_retry_hint(RetryHint::Retryable),
                ));
            }
            "sensitive" if self.flavor == CompletionsFlavor::Glm => {
                self.emit_usage(output);
                output.push(ModelEvent::Terminal {
                    status: TerminalStatus::ContentFilter,
                });
            }
            "network_error" if self.flavor == CompletionsFlavor::Glm => {
                self.emit_usage(output);
                output.push(ModelEvent::Failure(
                    ModelFailure::new(FailurePhase::Finish, FailureKind::Http)
                        .with_code("network_error")
                        .with_retry_hint(RetryHint::Retryable),
                ));
            }
            "model_context_window_exceeded" if self.flavor == CompletionsFlavor::Glm => {
                self.emit_usage(output);
                output.push(ModelEvent::Terminal {
                    status: TerminalStatus::Length,
                });
            }
            _ => return Err(completions_invalid("unknown finish reason")),
        }
        self.finished = true;
        Ok(())
    }

    fn finish_reason_done(&mut self, output: &mut Vec<ModelEvent>) {
        if self.reasoning_started && !self.reasoning_done {
            self.reasoning_done = true;
            let replay = match (self.flavor.replay_namespace(), &self.replay_producer) {
                (Some(namespace), Some(producer)) => {
                    let mut payload = serde_json::Map::new();
                    payload.insert("text".into(), Value::String(self.reasoning_text.clone()));
                    if self.flavor == CompletionsFlavor::Doubao
                        && let Some(encrypted) = &self.encrypted_content
                    {
                        payload
                            .insert("encrypted_content".into(), Value::String(encrypted.clone()));
                    }
                    Some(OpaqueReplayState::new(
                        namespace,
                        1,
                        producer.clone(),
                        Value::Object(payload),
                    ))
                }
                _ => None,
            };
            output.push(ModelEvent::ReasoningDone {
                item_id: "reasoning".into(),
                text: self.reasoning_text.clone(),
                replay,
                progress_update: false,
            });
        }
    }

    fn emit_usage(&mut self, output: &mut Vec<ModelEvent>) {
        if self.usage_emitted {
            return;
        }
        let Some(usage) = &self.usage else {
            return;
        };
        let cached_tokens = usage
            .prompt_tokens_details
            .as_ref()
            .and_then(|details| details.cached_tokens)
            .or(usage.prompt_cache_hit_tokens);
        let cache_write_tokens = usage
            .prompt_tokens_details
            .as_ref()
            .and_then(|details| details.cache_write_tokens)
            .unwrap_or(0);
        output.push(ModelEvent::Usage(crate::model::ModelTokenUsage {
            input_tokens: Some(usage.prompt_tokens),
            output_tokens: Some(usage.completion_tokens),
            total_tokens: Some(usage.total_tokens),
            reasoning_tokens: usage
                .completion_tokens_details
                .as_ref()
                .and_then(|details| details.reasoning_tokens),
            cached_input_tokens: cached_tokens,
        }));
        let read_tokens = cached_tokens.unwrap_or(0);
        if read_tokens > 0 || cache_write_tokens > 0 {
            output.push(ModelEvent::Cache {
                hit: read_tokens > 0,
                read_tokens,
                write_tokens: cache_write_tokens,
            });
        }
        self.usage_emitted = true;
    }
}

pub(super) fn decode_json_response(
    value: Value,
    flavor: CompletionsFlavor,
    identity: BindingIdentity,
) -> Result<Vec<ModelEvent>, ModelFailure> {
    let mut response: CompletionsStreamChunk = serde_json::from_value(value).map_err(|error| {
        ModelFailure::new(FailurePhase::Decode, FailureKind::MalformedResponse)
            .with_code("invalid_json_response")
            .with_detail(error.to_string())
    })?;
    for choice in &mut response.choices {
        let message = choice
            .message
            .as_mut()
            .ok_or_else(|| completions_invalid("missing response message"))?;
        if let Some(calls) = &mut message.tool_calls {
            for (index, call) in calls.iter_mut().enumerate() {
                call.index = Some(index);
            }
        }
    }
    let mut state = CompletionsState::new(flavor, identity);
    let mut output = Vec::new();
    state.consume_chunk(response, &mut output)?;
    if !state.failed {
        state.finish(&mut output)?;
    }
    Ok(output)
}

pub(super) struct CompletionsUnsupportedDecoder;

impl ModelStreamDecoder for CompletionsUnsupportedDecoder {
    fn push(&mut self, _chunk: &[u8]) -> Result<Vec<ModelEvent>, ModelFailure> {
        Err(
            ModelFailure::new(FailurePhase::Decode, FailureKind::UnsupportedProtocol)
                .with_code("unsupported_completions_response_mode"),
        )
    }

    fn finish(&mut self) -> Result<Vec<ModelEvent>, ModelFailure> {
        Err(
            ModelFailure::new(FailurePhase::Decode, FailureKind::UnsupportedProtocol)
                .with_code("unsupported_completions_response_mode"),
        )
    }
}

pub(super) fn completions_invalid(detail: &str) -> ModelFailure {
    ModelFailure::new(FailurePhase::Decode, FailureKind::MalformedResponse)
        .with_code("invalid_completions_event")
        .with_retry_hint(RetryHint::Never)
        .with_detail(detail)
}

pub(super) fn completions_incomplete(detail: &str) -> ModelFailure {
    ModelFailure::new(FailurePhase::Decode, FailureKind::MalformedResponse)
        .with_code("incomplete_completions_stream")
        .with_retry_hint(RetryHint::Retryable)
        .with_detail(detail)
}

#[derive(Debug, Deserialize, Default)]
pub(super) struct CompletionsStreamChunk {
    #[serde(default)]
    pub(super) id: Option<String>,
    #[serde(default)]
    pub(super) choices: Vec<CompletionsChoice>,
    #[serde(default)]
    pub(super) usage: Option<CompletionsUsage>,
    #[serde(default)]
    pub(super) error: Option<ResponsesError>,
    #[serde(default)]
    base_resp: Option<MinimaxStatus>,
}

#[derive(Debug, Deserialize)]
struct MinimaxStatus {
    status_code: i64,
    #[serde(default)]
    status_msg: String,
}

impl MinimaxStatus {
    fn failure(self, phase: FailurePhase) -> ModelFailure {
        ModelFailure::new(phase, FailureKind::Http)
            .with_code(self.status_code.to_string())
            .with_detail(self.status_msg)
    }
}

pub(super) fn minimax_http_error(body: &[u8]) -> Option<ModelFailure> {
    let value: Value = serde_json::from_slice(body).ok()?;
    let status: MinimaxStatus = serde_json::from_value(value.get("base_resp")?.clone()).ok()?;
    (status.status_code != 0).then(|| status.failure(FailurePhase::Transport))
}

#[derive(Debug, Deserialize, Default)]
pub(super) struct CompletionsChoice {
    pub(super) index: usize,
    #[serde(default)]
    pub(super) delta: CompletionsDelta,
    #[serde(default)]
    pub(super) message: Option<CompletionsDelta>,
    #[serde(default)]
    pub(super) finish_reason: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
pub(super) struct CompletionsDelta {
    #[serde(default)]
    pub(super) content: Option<String>,
    #[serde(default)]
    pub(super) refusal: Option<String>,
    #[serde(default)]
    pub(super) reasoning_content: Option<CompatibleReasoningDelta>,
    #[serde(default)]
    pub(super) thinking: Option<CompatibleReasoningDelta>,
    #[serde(default)]
    pub(super) reasoning: Option<CompatibleReasoningDelta>,
    #[serde(default)]
    pub(super) encrypted_content: Option<String>,
    #[serde(default)]
    pub(super) tool_calls: Option<Vec<CompletionToolFragment>>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub(super) enum CompatibleReasoningDelta {
    Text(String),
    Object {
        content: Option<String>,
        text: Option<String>,
        summary: Option<String>,
    },
    Array(Vec<CompatibleReasoningDelta>),
}

impl CompatibleReasoningDelta {
    pub(super) fn into_text(self) -> Option<String> {
        match self {
            Self::Text(text) => (!text.is_empty()).then_some(text),
            Self::Object {
                content,
                text,
                summary,
            } => content
                .or(text)
                .or(summary)
                .filter(|value| !value.is_empty()),
            Self::Array(parts) => {
                let text = parts
                    .into_iter()
                    .filter_map(Self::into_text)
                    .collect::<String>();
                (!text.is_empty()).then_some(text)
            }
        }
    }
}

#[derive(Debug, Deserialize, Default)]
pub(super) struct CompletionToolFragment {
    pub(super) index: Option<usize>,
    #[serde(default)]
    pub(super) id: Option<String>,
    #[serde(default)]
    pub(super) function: Option<CompletionFunctionFragment>,
}

#[derive(Debug, Deserialize, Default)]
pub(super) struct CompletionFunctionFragment {
    #[serde(default)]
    pub(super) name: Option<String>,
    #[serde(default)]
    pub(super) arguments: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
pub(super) struct CompletionsUsage {
    pub(super) prompt_tokens: u64,
    pub(super) completion_tokens: u64,
    pub(super) total_tokens: u64,
    #[serde(default)]
    pub(super) prompt_tokens_details: Option<CompletionsTokenDetails>,
    #[serde(default)]
    pub(super) prompt_cache_hit_tokens: Option<u64>,
    #[serde(default)]
    pub(super) completion_tokens_details: Option<CompletionsCompletionDetails>,
}

#[derive(Debug, Deserialize, Default)]
pub(super) struct CompletionsCompletionDetails {
    #[serde(default)]
    pub(super) reasoning_tokens: Option<u64>,
}

#[derive(Debug, Deserialize, Default)]
pub(super) struct CompletionsTokenDetails {
    #[serde(default)]
    pub(super) cached_tokens: Option<u64>,
    #[serde(default)]
    pub(super) cache_write_tokens: Option<u64>,
}
