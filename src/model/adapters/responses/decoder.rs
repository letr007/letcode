use crate::model::{
    BindingIdentity, FailureKind, FailurePhase, ModelEvent, ModelFailure, ModelStreamDecoder,
    OpaqueReplayState, ReplayProducer, ReplayScope, RetryHint, TerminalStatus,
};

use super::super::errors::{ResponsesError, error_failure};
use super::super::sse::{IncrementalSseFramer, SseEvent};
use super::binding::ResponsesFlavor;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Deserialize, Default)]
pub(super) struct ResponsesStreamEvent {
    #[serde(rename = "type", default)]
    pub(super) event_type: String,
    #[serde(default)]
    pub(super) delta: Option<String>,
    #[serde(default)]
    pub(super) text: Option<String>,
    #[serde(default)]
    pub(super) item_id: Option<String>,
    #[serde(default)]
    pub(super) output_index: Option<u64>,
    #[serde(default)]
    pub(super) summary_index: Option<u64>,
    #[serde(default)]
    item: Option<OutputItem>,
    #[serde(default)]
    pub(super) response: Option<ResponsesStreamResponse>,
    #[serde(default)]
    pub(super) arguments: Option<String>,
    #[serde(default)]
    pub(super) name: Option<String>,
    #[serde(default)]
    pub(super) error: Option<ResponsesError>,
    #[serde(default)]
    pub(super) code: Option<Value>,
    #[serde(default)]
    pub(super) message: Option<Value>,
    #[serde(default, alias = "status_code")]
    pub(super) status: Option<Value>,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub(super) struct ResponsesStreamItem {
    #[serde(default, skip_serializing)]
    status: Option<String>,
    #[serde(default, skip_serializing)]
    action: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) phase: Option<String>,
    #[serde(rename = "type", default)]
    pub(super) item_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) name: Option<String>,
    #[serde(rename = "async", default, skip_serializing_if = "Option::is_none")]
    pub(super) async_call: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) arguments: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) text: Option<String>,
    #[serde(default)]
    pub(super) summary: Vec<ResponsesSummaryBlock>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) content: Vec<ResponsesSummaryBlock>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) encrypted_content: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(try_from = "Value")]
struct OutputItem {
    parsed: ResponsesStreamItem,
    raw: Value,
}

impl TryFrom<Value> for OutputItem {
    type Error = serde_json::Error;

    fn try_from(raw: Value) -> Result<Self, Self::Error> {
        let parsed = ResponsesStreamItem::deserialize(&raw)?;
        Ok(Self { parsed, raw })
    }
}

pub(super) fn is_timing_item(kind: &str) -> bool {
    matches!(
        kind,
        "reasoning_deadline"
            | "current_time_reminder"
            | "clock_call"
            | "clock_call_output"
            | "configuration_update"
    )
}

pub(super) struct ToolState {
    pub(super) call_id: String,
    pub(super) name: String,
    pub(super) arguments: String,
    pub(super) arguments_done: bool,
    pub(super) item_done: bool,
    pub(super) final_arguments: Option<Value>,
    pub(super) tool_done_emitted: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub(super) struct ResponsesSummaryBlock {
    #[serde(rename = "type", default)]
    pub(super) block_type: String,
    #[serde(default)]
    pub(super) text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) refusal: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, Default)]
pub(super) struct ResponsesIncompleteDetails {
    #[serde(default)]
    pub(super) reason: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, Default)]
pub(super) struct ResponsesStreamResponse {
    #[serde(default)]
    pub(super) id: Option<String>,
    #[serde(default)]
    pub(super) status: Option<String>,
    #[serde(default)]
    pub(super) incomplete_details: Option<ResponsesIncompleteDetails>,
    #[serde(default)]
    pub(super) usage: Option<ResponsesUsage>,
    #[serde(default)]
    pub(super) error: Option<ResponsesError>,
}

#[derive(Debug, Deserialize, Serialize, Default)]
pub(super) struct ResponsesUsage {
    #[serde(default)]
    pub(super) input_tokens: Option<u64>,
    #[serde(default)]
    pub(super) output_tokens: Option<u64>,
    #[serde(default)]
    pub(super) total_tokens: Option<u64>,
    #[serde(default)]
    pub(super) input_tokens_details: Option<ResponsesTokenDetails>,
    #[serde(default)]
    pub(super) output_tokens_details: Option<ResponsesTokenDetails>,
    #[serde(default)]
    pub(super) cache_read_input_tokens: Option<u64>,
    #[serde(default)]
    pub(super) cache_creation_input_tokens: Option<u64>,
    #[serde(default)]
    pub(super) cache_write_input_tokens: Option<u64>,
}

#[derive(Debug, Deserialize, Serialize, Default)]
pub(super) struct ResponsesTokenDetails {
    #[serde(default)]
    pub(super) cached_tokens: Option<u64>,
    #[serde(default)]
    pub(super) cache_write_tokens: Option<u64>,
    pub(super) reasoning_tokens: Option<u64>,
}

pub(super) struct ResponsesDecoder {
    pub(super) framer: IncrementalSseFramer,
    pub(super) identity: BindingIdentity,
    pub(super) flavor: ResponsesFlavor,
    pub(super) replay_scope: ReplayScope,
    pub(super) reasoning: BTreeMap<String, String>,
    pub(super) reasoning_components: BTreeMap<(String, String), String>,
    pub(super) reasoning_component_done: std::collections::BTreeSet<(String, String)>,
    pub(super) reasoning_done: std::collections::BTreeSet<String>,
    pub(super) tools: BTreeMap<String, ToolState>,
    messages: std::collections::BTreeSet<String>,
    pub(super) response_id: Option<String>,
    pub(super) terminal: bool,
    pub(super) enforce_response_id: bool,
}

impl ResponsesDecoder {
    pub(super) fn new(
        identity: BindingIdentity,
        flavor: ResponsesFlavor,
        replay_scope: ReplayScope,
    ) -> Self {
        Self {
            framer: IncrementalSseFramer::new(),
            identity,
            flavor,
            replay_scope,
            reasoning: BTreeMap::new(),
            reasoning_components: BTreeMap::new(),
            reasoning_component_done: std::collections::BTreeSet::new(),
            reasoning_done: std::collections::BTreeSet::new(),
            tools: BTreeMap::new(),
            messages: std::collections::BTreeSet::new(),
            response_id: None,
            terminal: false,
            enforce_response_id: false,
        }
    }

    pub(super) fn with_enforced_response_id(mut self) -> Self {
        self.enforce_response_id = true;
        self
    }

    pub(super) fn consume(
        &mut self,
        events: Vec<SseEvent>,
    ) -> Result<Vec<ModelEvent>, ModelFailure> {
        let mut output = Vec::new();
        for event in events {
            if event.data == "[DONE]" {
                continue;
            }
            let mut parsed: ResponsesStreamEvent =
                serde_json::from_str(&event.data).map_err(|error| {
                    ModelFailure::new(FailurePhase::Decode, FailureKind::MalformedResponse)
                        .with_code("malformed_json")
                        .with_detail(error.to_string())
                })?;
            if parsed.event_type.is_empty() {
                parsed.event_type = event.event.unwrap_or_default();
            }
            self.consume_event(parsed, &mut output)?;
        }
        Ok(output)
    }

    pub(super) fn consume_event(
        &mut self,
        event: ResponsesStreamEvent,
        output: &mut Vec<ModelEvent>,
    ) -> Result<(), ModelFailure> {
        if let Some(response) = event.response.as_ref()
            && let Some(id) = response.id.as_ref().filter(|id| !id.is_empty())
        {
            if self.response_id.is_none() {
                self.response_id = Some(id.clone());
                output.push(ModelEvent::ResponseMetadata {
                    response_id: id.clone(),
                });
            } else if self.enforce_response_id && self.response_id.as_deref() != Some(id.as_str()) {
                return Err(decode_invalid("response id changed"));
            }
        }
        match event.event_type.as_str() {
            "response.output_item.added" => {
                if let Some(OutputItem { parsed: item, .. }) = event.item {
                    match item.item_type.as_str() {
                        "message" => {
                            if let Some(item_id) = item.id.or(event.item_id) {
                                self.messages.insert(item_id.clone());
                                output.push(ModelEvent::MessageBoundary {
                                    item_id,
                                    phase: item.phase,
                                });
                            }
                        }
                        kind if self.flavor == ResponsesFlavor::Standard
                            && is_timing_item(kind) =>
                        {
                            if let Some(item_id) = item.id.or(event.item_id) {
                                self.reasoning.entry(item_id.clone()).or_default();
                                output.push(ModelEvent::ReasoningStarted { item_id });
                            }
                        }
                        "reasoning" => {
                            let id = item
                                .id
                                .or(event.item_id)
                                .ok_or_else(|| decode_invalid("reasoning item id is required"))?;
                            if self.reasoning.contains_key(&id) {
                                return Err(decode_invalid("duplicate reasoning item"));
                            }
                            self.reasoning.entry(id.clone()).or_default();
                            output.push(ModelEvent::ReasoningStarted { item_id: id });
                        }
                        "web_search_call" if self.flavor == ResponsesFlavor::ChatGpt => {
                            let id = item
                                .id
                                .ok_or_else(|| decode_invalid("web search id is required"))?;
                            output.push(ModelEvent::HostedToolStarted {
                                id,
                                name: "web_search".into(),
                            });
                        }
                        "function_call" => {
                            let item_id = item.id.ok_or_else(|| {
                                decode_invalid("function call item id is required")
                            })?;
                            let call_id = item.call_id.ok_or_else(|| {
                                decode_invalid("function call call_id is required")
                            })?;
                            let name = item
                                .name
                                .ok_or_else(|| decode_invalid("function call name is required"))?;
                            if self.tools.contains_key(&item_id) {
                                return Err(decode_invalid("duplicate function call item"));
                            }
                            self.tools.insert(
                                item_id.clone(),
                                ToolState {
                                    call_id: call_id.clone(),
                                    name: name.clone(),
                                    arguments: String::new(),
                                    arguments_done: false,
                                    item_done: false,
                                    final_arguments: None,
                                    tool_done_emitted: false,
                                },
                            );
                            output.push(ModelEvent::ToolStarted { id: call_id, name });
                        }
                        _ => {}
                    }
                }
            }
            "response.reasoning_summary_text.delta" | "response.reasoning_text.delta" => {
                let id = event.item_id.unwrap_or_else(|| "reasoning".into());
                let text = event.delta.unwrap_or_default();
                if event.event_type.starts_with("response.reasoning_summary") {
                    let summary_index = event.summary_index.unwrap_or(0);
                    let component = format!("summary:{summary_index:020}");
                    self.reasoning_components
                        .entry((id.clone(), component))
                        .or_default()
                        .push_str(&text);
                    self.reasoning
                        .entry(id.clone())
                        .or_default()
                        .push_str(&text);
                    output.push(ModelEvent::ReasoningSummaryDelta {
                        item_id: id,
                        summary_index,
                        text,
                    });
                } else {
                    self.reasoning_components
                        .entry((id.clone(), "text".into()))
                        .or_default()
                        .push_str(&text);
                    self.reasoning
                        .entry(id.clone())
                        .or_default()
                        .push_str(&text);
                    output.push(ModelEvent::ReasoningDelta { item_id: id, text });
                }
            }
            "response.reasoning_summary_text.done" | "response.reasoning_text.done" => {
                let id = event
                    .item_id
                    .ok_or_else(|| decode_invalid("reasoning item id is required"))?;
                let value = event.text.or(event.delta).unwrap_or_default();
                let summary_index = event.summary_index.unwrap_or(0);
                let component = if event.event_type.starts_with("response.reasoning_summary") {
                    format!("summary:{summary_index:020}")
                } else {
                    "text".into()
                };
                let key = (id.clone(), component);
                if self.reasoning_component_done.contains(&key) {
                    return Ok(());
                }
                self.reasoning_components.insert(key.clone(), value.clone());
                self.reasoning_component_done.insert(key);
                if event.event_type.starts_with("response.reasoning_summary") {
                    output.push(ModelEvent::ReasoningSummaryDone {
                        item_id: id,
                        summary_index,
                        text: value,
                    });
                }
            }
            "response.output_text.delta" | "response.refusal.delta" => {
                if let Some(item_id) = event.item_id
                    && self.messages.insert(item_id.clone())
                {
                    output.push(ModelEvent::MessageBoundary {
                        item_id,
                        phase: None,
                    });
                }
                if let Some(text) = event.delta.filter(|text| !text.is_empty()) {
                    output.push(ModelEvent::TextDelta { text });
                }
            }
            "response.refusal.done" => {}
            "response.function_call_arguments.delta" => {
                let id = event
                    .item_id
                    .ok_or_else(|| decode_invalid("function call item id is required"))?;
                let delta = event
                    .delta
                    .ok_or_else(|| decode_invalid("function call argument delta is required"))?;
                let state = self
                    .tools
                    .get_mut(&id)
                    .ok_or_else(|| decode_invalid("function call was not started"))?;
                if state.item_done {
                    return Err(decode_invalid("function call item is already complete"));
                }
                state.arguments.push_str(&delta);
                output.push(ModelEvent::ToolArgumentsDelta {
                    id: state.call_id.clone(),
                    delta,
                });
            }
            "response.function_call_arguments.done" => {
                let id = event
                    .item_id
                    .ok_or_else(|| decode_invalid("function call item id is required"))?;
                let arguments = event
                    .arguments
                    .ok_or_else(|| decode_invalid("function call arguments are required"))?;
                self.finalize_arguments(&id, event.name.as_deref(), arguments, output)?;
            }
            "response.output_item.done" => {
                let OutputItem { parsed: item, raw } = event
                    .item
                    .ok_or_else(|| decode_invalid("output item is required"))?;
                match item.item_type.as_str() {
                    kind if self.flavor == ResponsesFlavor::Standard && is_timing_item(kind) => {
                        let id = item.id.or(event.item_id).unwrap_or_else(|| {
                            format!(
                                "{kind}:{}",
                                event
                                    .output_index
                                    .unwrap_or(self.reasoning_done.len() as u64)
                            )
                        });
                        self.finish_reasoning(id, String::new(), raw, output);
                    }
                    "message" => {
                        if let Some(item_id) = item.id.or(event.item_id)
                            && self.messages.contains(&item_id)
                            && item.phase.is_some()
                        {
                            output.push(ModelEvent::MessageBoundary {
                                item_id,
                                phase: item.phase,
                            });
                        }
                    }
                    "web_search_call" if self.flavor == ResponsesFlavor::ChatGpt => {
                        let call_id = item
                            .id
                            .ok_or_else(|| decode_invalid("web search id is required"))?;
                        let status = item
                            .status
                            .ok_or_else(|| decode_invalid("web search status is required"))?;
                        output.push(ModelEvent::HostedToolDone(Box::new(
                            crate::model::HostedToolCall {
                                call_id,
                                name: "web_search".into(),
                                arguments: item.action.unwrap_or(Value::Null),
                                status,
                                producer: ReplayProducer::new(self.replay_scope, &self.identity),
                            },
                        )));
                    }
                    "function_call" => {
                        let id = item
                            .id
                            .ok_or_else(|| decode_invalid("function call item id is required"))?;
                        let state = self
                            .tools
                            .get(&id)
                            .ok_or_else(|| decode_invalid("function call was not started"))?;
                        if item.call_id.as_deref() != Some(state.call_id.as_str())
                            || item.name.as_deref() != Some(state.name.as_str())
                        {
                            return Err(decode_invalid("function call identity changed"));
                        }
                        self.complete_tool_item(
                            &id,
                            item.call_id.as_deref(),
                            item.name.as_deref(),
                            item.arguments,
                            output,
                        )?;
                    }
                    "reasoning" => {
                        let id = item
                            .id
                            .clone()
                            .ok_or_else(|| decode_invalid("reasoning item id is required"))?;
                        self.emit_reasoning_done(id, item, raw, output)?;
                    }
                    _ => {}
                }
            }
            "response.completed" => {
                if self.terminal {
                    return Err(decode_invalid("duplicate terminal event"));
                }
                let response = event
                    .response
                    .ok_or_else(|| decode_invalid("completed response is required"))?;
                let status = response
                    .status
                    .as_deref()
                    .ok_or_else(|| decode_invalid("completed response status is required"))?;
                let status = terminal_status(status)
                    .ok_or_else(|| decode_invalid("unknown response status"))?;
                if status == TerminalStatus::Completed
                    && (self.tools.values().any(|state| !state.item_done)
                        || self
                            .reasoning
                            .keys()
                            .any(|id| !self.reasoning_done.contains(id)))
                {
                    return Err(decode_invalid(
                        "completed response has incomplete output items",
                    ));
                }
                self.emit_usage(response.usage.as_ref(), output);
                output.push(ModelEvent::Terminal { status });
                self.terminal = true;
            }
            "response.incomplete" => {
                if self.terminal {
                    return Err(decode_invalid("duplicate terminal event"));
                }
                let response = event
                    .response
                    .ok_or_else(|| decode_invalid("incomplete response is required"))?;
                if response.status.as_deref() != Some("incomplete") {
                    return Err(decode_invalid(
                        "incomplete response status is contradictory",
                    ));
                }
                self.emit_usage(response.usage.as_ref(), output);
                let status = match response
                    .incomplete_details
                    .as_ref()
                    .and_then(|details| details.reason.as_deref())
                {
                    Some("reasoning_deadline_exceeded")
                        if self.flavor == ResponsesFlavor::Standard =>
                    {
                        output.push(ModelEvent::Failure(
                            ModelFailure::new(FailurePhase::Decode, FailureKind::Timeout)
                                .with_code("reasoning_deadline_exceeded")
                                .with_detail("Persistent reasoning deadline exceeded")
                                .with_retry_hint(RetryHint::Never),
                        ));
                        self.terminal = true;
                        return Ok(());
                    }
                    Some("max_output_tokens") => TerminalStatus::Length,
                    Some("content_filter") => TerminalStatus::ContentFilter,
                    _ => TerminalStatus::Incomplete,
                };
                output.push(ModelEvent::Terminal { status });
                self.terminal = true;
            }
            "response.failed" => {
                if self.terminal {
                    return Err(decode_invalid("duplicate terminal event"));
                }
                let response = event
                    .response
                    .ok_or_else(|| decode_invalid("failed response is required"))?;
                self.emit_usage(response.usage.as_ref(), output);
                let failure = response_failure(FailurePhase::Decode, response.error);
                output.push(ModelEvent::Failure(failure));
                self.terminal = true;
            }
            "error" => {
                if self.terminal {
                    return Err(decode_invalid("duplicate terminal event"));
                }
                let status = event.status.clone();
                let error = event
                    .error
                    .map(|mut error| {
                        if error.status.is_none() {
                            error.status = status.clone();
                        }
                        error
                    })
                    .or_else(|| {
                        if event.code.is_some() || event.message.is_some() || event.status.is_some()
                        {
                            Some(ResponsesError {
                                status,
                                code: event.code,
                                message: event.message,
                                ..ResponsesError::default()
                            })
                        } else {
                            None
                        }
                    });
                output.push(ModelEvent::Failure(error_failure(
                    FailurePhase::Decode,
                    error,
                )));
                self.terminal = true;
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn emit_reasoning_done(
        &mut self,
        id: String,
        item: ResponsesStreamItem,
        mut payload: Value,
        output: &mut Vec<ModelEvent>,
    ) -> Result<(), ModelFailure> {
        let authoritative_text = item
            .summary
            .iter()
            .chain(item.content.iter())
            .filter_map(|block| block.text.as_deref())
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
        let component_text = self
            .reasoning_components
            .iter()
            .filter(|((item_id, _), _)| item_id == &id)
            .map(|(_, text)| text.as_str())
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
        let text = (!authoritative_text.is_empty())
            .then_some(authoritative_text)
            .or_else(|| item.text.clone().filter(|text| !text.is_empty()))
            .or_else(|| (!component_text.is_empty()).then_some(component_text))
            .or_else(|| self.reasoning.remove(&id))
            .unwrap_or_default();
        if self.flavor == ResponsesFlavor::DeepSeek {
            payload =
                serde_json::to_value(item).map_err(|_| decode_invalid("invalid reasoning item"))?;
        } else if payload.get("summary").is_none() {
            payload["summary"] = Value::Array(Vec::new());
        }
        self.finish_reasoning(id, text, payload, output);
        Ok(())
    }

    fn finish_reasoning(
        &mut self,
        id: String,
        text: String,
        payload: Value,
        output: &mut Vec<ModelEvent>,
    ) {
        if !self.reasoning_done.insert(id.clone()) {
            return;
        }
        output.push(ModelEvent::ReasoningDone {
            item_id: id,
            text,
            replay: Some(OpaqueReplayState::new(
                self.flavor.namespace(),
                1,
                ReplayProducer::new(self.replay_scope, &self.identity),
                payload,
            )),
            progress_update: false,
        });
    }

    pub(super) fn consume_json_response(
        &mut self,
        value: Value,
    ) -> Result<Vec<ModelEvent>, ModelFailure> {
        let mut output = Vec::new();
        let body = value.get("response").cloned().unwrap_or(value);
        let response: ResponsesStreamResponse =
            serde_json::from_value(body.clone()).map_err(|error| {
                ModelFailure::new(FailurePhase::Decode, FailureKind::MalformedResponse)
                    .with_code("malformed_json_response")
                    .with_detail(error.to_string())
            })?;
        if let Some(id) = response.id.as_deref().filter(|id| !id.is_empty()) {
            self.response_id = Some(id.to_owned());
            output.push(ModelEvent::ResponseMetadata {
                response_id: id.to_owned(),
            });
        }
        if response.error.is_some() || response.status.as_deref() == Some("failed") {
            self.consume_event(
                ResponsesStreamEvent {
                    event_type: "response.failed".into(),
                    response: Some(response),
                    ..Default::default()
                },
                &mut output,
            )?;
            return Ok(output);
        }
        if let Some(items) = body.get("output").and_then(Value::as_array) {
            for item in items {
                for event in json_output_item_events(item)? {
                    self.consume_event(event, &mut output)?;
                }
            }
        }
        let status = response
            .status
            .as_deref()
            .ok_or_else(|| decode_invalid("response status is required"))?;
        let event_type = match status {
            "completed" => "response.completed",
            "incomplete" => "response.incomplete",
            _ => return Err(decode_invalid("unknown response status")),
        };
        self.consume_event(
            ResponsesStreamEvent {
                event_type: event_type.into(),
                response: Some(response),
                ..Default::default()
            },
            &mut output,
        )?;
        Ok(output)
    }

    pub(super) fn parse_arguments(arguments: &str) -> Result<Value, ModelFailure> {
        if arguments.trim().is_empty() {
            return Err(decode_invalid("function call arguments are required"));
        }
        serde_json::from_str(arguments).map_err(|error| {
            ModelFailure::new(FailurePhase::Decode, FailureKind::MalformedResponse)
                .with_code("malformed_tool_arguments")
                .with_detail(error.to_string())
        })
    }

    pub(super) fn finalize_arguments(
        &mut self,
        id: &str,
        name: Option<&str>,
        arguments: String,
        output: &mut Vec<ModelEvent>,
    ) -> Result<(), ModelFailure> {
        let value = Self::parse_arguments(&arguments)?;
        let state = self
            .tools
            .get_mut(id)
            .ok_or_else(|| decode_invalid("function call was not started"))?;
        if let Some(name) = name
            && name != state.name
        {
            return Err(decode_invalid("function call name changed"));
        }
        if state.arguments_done && state.final_arguments.as_ref() != Some(&value) {
            return Err(decode_invalid("function call arguments changed"));
        }
        state.arguments_done = true;
        state.final_arguments = Some(value.clone());
        state.arguments = arguments;
        if !state.tool_done_emitted {
            state.tool_done_emitted = true;
            output.push(ModelEvent::ToolDone {
                id: state.call_id.clone(),
                name: state.name.clone(),
                arguments: value,
            });
        }
        Ok(())
    }

    pub(super) fn complete_tool_item(
        &mut self,
        id: &str,
        call_id: Option<&str>,
        name: Option<&str>,
        arguments: Option<String>,
        output: &mut Vec<ModelEvent>,
    ) -> Result<(), ModelFailure> {
        let state = self
            .tools
            .get(id)
            .ok_or_else(|| decode_invalid("function call was not started"))?;
        if call_id != Some(state.call_id.as_str()) || name != Some(state.name.as_str()) {
            return Err(decode_invalid("function call identity changed"));
        }
        let final_arguments = arguments.unwrap_or_else(|| state.arguments.clone());
        let value = Self::parse_arguments(&final_arguments)?;
        if state.arguments_done && state.final_arguments.as_ref() != Some(&value) {
            return Err(decode_invalid("function call arguments changed"));
        }
        let state = self.tools.get_mut(id).expect("validated function call");
        state.arguments_done = true;
        state.final_arguments = Some(value.clone());
        state.item_done = true;
        if !state.tool_done_emitted {
            state.tool_done_emitted = true;
            output.push(ModelEvent::ToolDone {
                id: state.call_id.clone(),
                name: state.name.clone(),
                arguments: value,
            });
        }
        Ok(())
    }

    pub(super) fn emit_usage(&self, usage: Option<&ResponsesUsage>, output: &mut Vec<ModelEvent>) {
        let Some(usage) = usage else { return };
        let reasoning_tokens = usage
            .output_tokens_details
            .as_ref()
            .and_then(|details| details.reasoning_tokens);
        let cached_input_tokens = usage.cache_read_input_tokens.or_else(|| {
            usage
                .input_tokens_details
                .as_ref()
                .and_then(|details| details.cached_tokens)
        });
        let tokens = crate::model::ModelTokenUsage {
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
            total_tokens: usage
                .total_tokens
                .or_else(|| Some(usage.input_tokens?.saturating_add(usage.output_tokens?))),
            reasoning_tokens,
            cached_input_tokens,
        };
        if tokens != crate::model::ModelTokenUsage::default() {
            output.push(ModelEvent::Usage(tokens));
        }
        let write_tokens = usage
            .cache_creation_input_tokens
            .or(usage.cache_write_input_tokens)
            .or_else(|| {
                usage
                    .input_tokens_details
                    .as_ref()
                    .and_then(|details| details.cache_write_tokens)
            })
            .unwrap_or(0);
        let read_tokens = cached_input_tokens.unwrap_or(0);
        if read_tokens > 0 || write_tokens > 0 {
            output.push(ModelEvent::Cache {
                hit: read_tokens > 0,
                read_tokens,
                write_tokens,
            });
        }
    }
}

fn json_output_item_events(item: &Value) -> Result<Vec<ResponsesStreamEvent>, ModelFailure> {
    let item = OutputItem::try_from(item.clone()).map_err(|error| {
        ModelFailure::new(FailurePhase::Decode, FailureKind::MalformedResponse)
            .with_code("malformed_json_response")
            .with_detail(error.to_string())
    })?;
    match item.parsed.item_type.as_str() {
        "reasoning" | "function_call" | "web_search_call" => {}
        kind if is_timing_item(kind) => {}
        "message" => {
            let mut events = vec![ResponsesStreamEvent {
                event_type: "response.output_item.added".into(),
                item: Some(item.clone()),
                ..Default::default()
            }];
            events.extend(item.parsed.content.iter().filter_map(|block| {
                let (event_type, text) = match block.block_type.as_str() {
                    "output_text" => ("response.output_text.delta", block.text.as_ref()),
                    "refusal" => ("response.refusal.delta", block.refusal.as_ref()),
                    _ => return None,
                };
                let text = text.filter(|text| !text.is_empty())?;
                Some(ResponsesStreamEvent {
                    event_type: event_type.into(),
                    delta: Some(text.clone()),
                    ..Default::default()
                })
            }));
            events.push(ResponsesStreamEvent {
                event_type: "response.output_item.done".into(),
                item: Some(item),
                ..Default::default()
            });
            return Ok(events);
        }
        _ => return Ok(Vec::new()),
    }
    Ok(vec![
        ResponsesStreamEvent {
            event_type: "response.output_item.added".into(),
            item: Some(item.clone()),
            ..Default::default()
        },
        ResponsesStreamEvent {
            event_type: "response.output_item.done".into(),
            item: Some(item),
            ..Default::default()
        },
    ])
}

pub(super) struct ResponsesWebSocketDecoder {
    pub(super) inner: ResponsesDecoder,
}

impl ModelStreamDecoder for ResponsesWebSocketDecoder {
    fn push(&mut self, chunk: &[u8]) -> Result<Vec<ModelEvent>, ModelFailure> {
        let event: ResponsesStreamEvent = serde_json::from_slice(chunk).map_err(|error| {
            ModelFailure::new(FailurePhase::Decode, FailureKind::MalformedResponse)
                .with_code("malformed_websocket_json")
                .with_detail(error.to_string())
        })?;
        if event.event_type.is_empty() {
            return Err(decode_invalid("websocket event type is required"));
        }
        let mut output = Vec::new();
        self.inner.consume_event(event, &mut output)?;
        Ok(output)
    }

    fn finish(&mut self) -> Result<Vec<ModelEvent>, ModelFailure> {
        self.inner.finish().map_err(|failure| {
            if failure.code.as_deref() == Some("missing_terminal_event") {
                failure.with_code("websocket_closed_before_terminal")
            } else {
                failure
            }
        })
    }
}

impl ModelStreamDecoder for ResponsesDecoder {
    fn push(&mut self, chunk: &[u8]) -> Result<Vec<ModelEvent>, ModelFailure> {
        let events = self.framer.push(chunk).map_err(|error| {
            ModelFailure::new(FailurePhase::Decode, FailureKind::MalformedResponse)
                .with_code("invalid_utf8")
                .with_detail(error.to_string())
        })?;
        self.consume(events)
    }

    fn finish(&mut self) -> Result<Vec<ModelEvent>, ModelFailure> {
        let events = self.framer.finish().map_err(|error| {
            ModelFailure::new(FailurePhase::Finish, FailureKind::MalformedResponse)
                .with_code("invalid_utf8")
                .with_detail(error.to_string())
        })?;
        let output = self.consume(events)?;
        if !self.terminal {
            return Err(
                ModelFailure::new(FailurePhase::Finish, FailureKind::MalformedResponse)
                    .with_code("missing_terminal_event")
                    .with_retry_hint(RetryHint::Retryable),
            );
        }
        Ok(output)
    }
}

pub(super) fn terminal_status(status: &str) -> Option<TerminalStatus> {
    match status {
        "completed" => Some(TerminalStatus::Completed),
        "incomplete" => Some(TerminalStatus::Incomplete),
        "requires_action" | "tool_use" => Some(TerminalStatus::ToolUse),
        "length" => Some(TerminalStatus::Length),
        "content_filter" => Some(TerminalStatus::ContentFilter),
        "refusal" => Some(TerminalStatus::Refusal),
        "paused" => Some(TerminalStatus::Pause),
        _ => None,
    }
}

pub(super) fn decode_invalid(detail: &str) -> ModelFailure {
    ModelFailure::new(FailurePhase::Decode, FailureKind::MalformedResponse)
        .with_code("invalid_event")
        .with_detail(detail)
}

pub(super) fn response_failure(phase: FailurePhase, error: Option<ResponsesError>) -> ModelFailure {
    error_failure(phase, error)
}
