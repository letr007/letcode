use crate::model::{
    FailureKind, FailurePhase, ModelEvent, ModelFailure, ModelStreamDecoder, RetryHint,
    TerminalStatus,
};

use super::super::sse::{IncrementalSseFramer, SseEvent};
use super::request::{google_part_replay_state, google_tool_replay_state};

use serde::Deserialize;
use serde_json::Value;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_GOOGLE_CALL_SEQ: AtomicU64 = AtomicU64::new(1);

pub(super) struct GoogleDecoder {
    pub(super) framer: IncrementalSseFramer,
    pub(super) usage: Option<GoogleUsage>,
    pub(super) finish_reason: Option<String>,
    pub(super) block_reason: Option<String>,
    pub(super) response_id: Option<String>,
    pub(super) tool_calls: usize,
    pub(super) last_tool_call: Option<(String, String)>,
    pub(super) thought: GoogleThought,
    pub(super) next_item: u64,
    pub(super) finished: bool,
}

#[derive(Default)]
pub(super) struct GoogleThought {
    pub(super) open: bool,
    pub(super) item_id: String,
    pub(super) text: String,
    pub(super) signature: Option<String>,
}

impl GoogleDecoder {
    pub(super) fn new() -> Self {
        Self {
            framer: IncrementalSseFramer::new(),
            usage: None,
            finish_reason: None,
            block_reason: None,
            response_id: None,
            tool_calls: 0,
            last_tool_call: None,
            thought: GoogleThought::default(),
            next_item: 1,
            finished: false,
        }
    }

    pub(super) fn decode_json_response(value: Value) -> Result<Vec<ModelEvent>, ModelFailure> {
        let chunk: GoogleChunk = serde_json::from_value(value).map_err(malformed_json)?;
        let mut decoder = Self::new();
        let mut output = Vec::new();
        decoder.consume_chunk(chunk, &mut output)?;
        if !decoder.finished {
            decoder.finish_stream(&mut output)?;
        }
        Ok(output)
    }

    pub(super) fn consume(
        &mut self,
        events: Vec<SseEvent>,
    ) -> Result<Vec<ModelEvent>, ModelFailure> {
        let mut output = Vec::new();
        for event in events {
            if self.finished {
                return Err(google_invalid("event received after terminal"));
            }
            let data = event.data.trim();
            if data.is_empty() || data == "[DONE]" {
                continue;
            }
            let chunk: GoogleChunk = serde_json::from_str(data).map_err(malformed_json)?;
            self.consume_chunk(chunk, &mut output)?;
        }
        Ok(output)
    }

    pub(super) fn consume_chunk(
        &mut self,
        chunk: GoogleChunk,
        output: &mut Vec<ModelEvent>,
    ) -> Result<(), ModelFailure> {
        if let Some(error) = chunk.error {
            output.push(ModelEvent::Failure(google_provider_error(error)));
            self.finished = true;
            return Ok(());
        }
        if let Some(response_id) = chunk.response_id.filter(|id| !id.is_empty())
            && self.response_id.as_deref() != Some(response_id.as_str())
        {
            self.response_id = Some(response_id.clone());
            output.push(ModelEvent::ResponseMetadata { response_id });
        }
        if let Some(usage) = chunk.usage_metadata {
            self.usage
                .get_or_insert_with(GoogleUsage::default)
                .merge(usage);
        }
        if let Some(block) = chunk
            .prompt_feedback
            .and_then(|feedback| feedback.block_reason)
            .filter(|reason| !reason.is_empty())
        {
            self.block_reason = Some(block);
        }
        let Some(candidate) = chunk.candidates.into_iter().next() else {
            return Ok(());
        };
        // A finished response may replay the final candidate, and trailing
        // messages carry usage only. Content arriving after the finish reason
        // is that replay, never new output.
        if self.finish_reason.is_none()
            && let Some(content) = candidate.content
        {
            for part in content.parts {
                self.append_part(part, output)?;
            }
        }
        if self.finish_reason.is_none()
            && let Some(reason) = candidate.finish_reason.filter(|reason| !reason.is_empty())
            && reason != "FINISH_REASON_UNSPECIFIED"
        {
            self.finish_reason = Some(reason);
        }
        Ok(())
    }

    fn item_id(&mut self) -> String {
        let id = format!("google-thought-{}", self.next_item);
        self.next_item += 1;
        id
    }

    pub(super) fn append_part(
        &mut self,
        part: GooglePart,
        output: &mut Vec<ModelEvent>,
    ) -> Result<(), ModelFailure> {
        let part_signature = part.thought_signature.filter(|value| !value.is_empty());
        if let Some(call) = part.function_call {
            self.tool_calls += 1;
            let id = call
                .id
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| {
                    let seq = NEXT_GOOGLE_CALL_SEQ.fetch_add(1, Ordering::Relaxed);
                    format!("google-call-{seq}")
                });
            self.close_thought(output, Some(&id), part_signature)?;
            if call.name.trim().is_empty() {
                return Err(google_invalid("function call without a name"));
            }
            let arguments = call.args.unwrap_or_else(|| serde_json::json!({}));
            if !arguments.is_object() {
                return Err(google_invalid("function call arguments must be an object"));
            }
            output.push(ModelEvent::ToolStarted {
                id: id.clone(),
                name: call.name.clone(),
            });
            output.push(ModelEvent::ToolArgumentsDelta {
                id: id.clone(),
                delta: arguments.to_string(),
            });
            self.last_tool_call = Some((id.clone(), call.name.clone()));
            output.push(ModelEvent::ToolDone {
                id,
                name: call.name,
                arguments,
            });
            return Ok(());
        }
        if let Some(text) = part.text {
            if part.thought.unwrap_or(false) {
                if text.is_empty() {
                    if self.thought.open
                        && let Some(signature) = part_signature
                    {
                        self.thought.signature = Some(signature);
                    }
                    return Ok(());
                }
                if !self.thought.open {
                    self.thought.open = true;
                    self.thought.item_id = self.item_id();
                    self.thought.text.clear();
                    self.thought.signature = None;
                    output.push(ModelEvent::ReasoningStarted {
                        item_id: self.thought.item_id.clone(),
                    });
                }
                self.thought.text.push_str(&text);
                if let Some(signature) = part_signature {
                    self.thought.signature = Some(signature);
                }
                output.push(ModelEvent::ReasoningDelta {
                    item_id: self.thought.item_id.clone(),
                    text,
                });
                return Ok(());
            }
            self.close_thought(output, None, None)?;
            if text.is_empty() {
                if let Some(signature) = part_signature {
                    self.push_signature_replay(output, signature);
                }
            } else {
                output.push(ModelEvent::TextDelta { text: text.clone() });
                if let Some(signature) = part_signature {
                    output.push(ModelEvent::ReasoningDone {
                        item_id: self.item_id(),
                        text: String::new(),
                        replay: Some(google_part_replay_state(serde_json::json!({
                            "text": text,
                            "thoughtSignature": signature,
                        }))),
                        progress_update: false,
                    });
                }
            }
            return Ok(());
        }
        if let Some(signature) = part_signature {
            self.push_signature_replay(output, signature);
        }
        Ok(())
    }

    /// A signature on a part without text belongs to the call the model is
    /// answering with, or stands alone when there is no call to sign.
    fn push_signature_replay(&mut self, output: &mut Vec<ModelEvent>, signature: String) {
        let replay = match self.last_tool_call.clone() {
            Some((id, _)) => google_tool_replay_state(&id, &signature),
            None => google_part_replay_state(serde_json::json!({
                "thoughtSignature": signature,
            })),
        };
        let item_id = self.item_id();
        output.push(ModelEvent::ReasoningDone {
            item_id,
            text: String::new(),
            replay: Some(replay),
            progress_update: false,
        });
    }

    /// A thought closes when the model moves on to text or a function call. The
    /// signature travels with the part it signs, so it replays on that part.
    pub(super) fn close_thought(
        &mut self,
        output: &mut Vec<ModelEvent>,
        tool_call_id: Option<&str>,
        fallback_signature: Option<String>,
    ) -> Result<(), ModelFailure> {
        if !self.thought.open {
            if let Some(signature) = fallback_signature {
                let replay = match tool_call_id {
                    Some(id) => google_tool_replay_state(id, &signature),
                    None => google_part_replay_state(serde_json::json!({
                        "thoughtSignature": signature,
                    })),
                };
                let item_id = self.item_id();
                output.push(ModelEvent::ReasoningDone {
                    item_id,
                    text: String::new(),
                    replay: Some(replay),
                    progress_update: false,
                });
            }
            return Ok(());
        }
        let signature = fallback_signature.or_else(|| self.thought.signature.take());
        self.thought.signature = None;
        let text = std::mem::take(&mut self.thought.text);
        let item_id = std::mem::take(&mut self.thought.item_id);
        self.thought.open = false;
        let replay = signature.map(|signature| match tool_call_id {
            Some(id) => google_tool_replay_state(id, &signature),
            None => google_part_replay_state(serde_json::json!({
                "text": text,
                "thought": true,
                "thoughtSignature": signature,
            })),
        });
        output.push(ModelEvent::ReasoningDone {
            item_id,
            text,
            replay,
            progress_update: false,
        });
        Ok(())
    }

    pub(super) fn finish_stream(
        &mut self,
        output: &mut Vec<ModelEvent>,
    ) -> Result<(), ModelFailure> {
        self.close_thought(output, None, None)?;
        let status = match self.finish_reason.as_deref() {
            Some("STOP") if self.tool_calls > 0 => TerminalStatus::ToolUse,
            Some("STOP") => TerminalStatus::Completed,
            Some("MAX_TOKENS") => TerminalStatus::Length,
            Some(
                "SAFETY" | "RECITATION" | "BLOCKLIST" | "PROHIBITED_CONTENT" | "SPII"
                | "IMAGE_SAFETY",
            ) => TerminalStatus::ContentFilter,
            Some("MALFORMED_FUNCTION_CALL" | "UNEXPECTED_TOOL_CALL") => {
                return Err(google_invalid("malformed function call finish reason"));
            }
            Some(_) => TerminalStatus::Incomplete,
            None if self.block_reason.is_some() => TerminalStatus::ContentFilter,
            None => {
                return Err(ModelFailure::new(
                    FailurePhase::Finish,
                    FailureKind::MalformedResponse,
                )
                .with_code("missing_finish_reason")
                .with_retry_hint(RetryHint::Retryable));
            }
        };
        if let Some(usage) = &self.usage {
            output.push(ModelEvent::Usage(crate::model::ModelTokenUsage {
                input_tokens: Some(usage.prompt_tokens),
                output_tokens: Some(usage.candidates_tokens),
                total_tokens: Some(usage.total_tokens),
                reasoning_tokens: usage.thoughts_tokens,
                cached_input_tokens: usage.cached_tokens,
            }));
            if let Some(read_tokens) = usage.cached_tokens.filter(|tokens| *tokens > 0) {
                output.push(ModelEvent::Cache {
                    hit: true,
                    read_tokens,
                    write_tokens: 0,
                });
            }
        }
        output.push(ModelEvent::Terminal { status });
        self.finished = true;
        Ok(())
    }
}

impl ModelStreamDecoder for GoogleDecoder {
    fn push(&mut self, chunk: &[u8]) -> Result<Vec<ModelEvent>, ModelFailure> {
        let events = self
            .framer
            .push(chunk)
            .map_err(|_| google_invalid("invalid_utf8"))?;
        self.consume(events)
    }

    fn finish(&mut self) -> Result<Vec<ModelEvent>, ModelFailure> {
        let events = self
            .framer
            .finish()
            .map_err(|_| google_invalid("invalid_utf8"))?;
        let mut output = self.consume(events)?;
        if !self.finished {
            self.finish_stream(&mut output)?;
        }
        Ok(output)
    }
}

pub(super) struct UnsupportedResponseMode;

impl ModelStreamDecoder for UnsupportedResponseMode {
    fn push(&mut self, _chunk: &[u8]) -> Result<Vec<ModelEvent>, ModelFailure> {
        Err(unsupported_response_mode())
    }

    fn finish(&mut self) -> Result<Vec<ModelEvent>, ModelFailure> {
        Ok(Vec::new())
    }
}

fn unsupported_response_mode() -> ModelFailure {
    ModelFailure::new(FailurePhase::Decode, FailureKind::UnsupportedProtocol)
        .with_code("unsupported_google_response_mode")
}

fn malformed_json(error: serde_json::Error) -> ModelFailure {
    ModelFailure::new(FailurePhase::Decode, FailureKind::MalformedResponse)
        .with_code("malformed_json")
        .with_detail(error.to_string())
}

pub(super) fn google_invalid(detail: &str) -> ModelFailure {
    ModelFailure::new(FailurePhase::Decode, FailureKind::MalformedResponse)
        .with_code("invalid_google_event")
        .with_retry_hint(RetryHint::Retryable)
        .with_detail(detail)
}

#[derive(Debug, Deserialize, Default)]
pub(super) struct GoogleChunk {
    #[serde(default)]
    pub(super) candidates: Vec<GoogleCandidate>,
    #[serde(default, rename = "usageMetadata")]
    pub(super) usage_metadata: Option<GoogleUsage>,
    #[serde(default, rename = "responseId")]
    pub(super) response_id: Option<String>,
    #[serde(default, rename = "promptFeedback")]
    pub(super) prompt_feedback: Option<GooglePromptFeedback>,
    #[serde(default)]
    pub(super) error: Option<GoogleError>,
}

#[derive(Debug, Deserialize, Default)]
pub(super) struct GoogleCandidate {
    #[serde(default)]
    pub(super) content: Option<GoogleResponseContent>,
    #[serde(default, rename = "finishReason")]
    pub(super) finish_reason: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
pub(super) struct GoogleResponseContent {
    #[serde(default)]
    pub(super) parts: Vec<GooglePart>,
}

#[derive(Debug, Deserialize, Default)]
pub(super) struct GooglePart {
    #[serde(default)]
    pub(super) text: Option<String>,
    #[serde(default)]
    pub(super) thought: Option<bool>,
    #[serde(default, rename = "thoughtSignature")]
    pub(super) thought_signature: Option<String>,
    #[serde(default, rename = "functionCall")]
    pub(super) function_call: Option<GoogleFunctionCall>,
}

#[derive(Debug, Deserialize, Default)]
pub(super) struct GoogleFunctionCall {
    #[serde(default)]
    pub(super) id: Option<String>,
    #[serde(default)]
    pub(super) name: String,
    #[serde(default)]
    pub(super) args: Option<Value>,
}

#[derive(Debug, Deserialize, Default)]
pub(super) struct GooglePromptFeedback {
    #[serde(default, rename = "blockReason")]
    pub(super) block_reason: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
pub(super) struct GoogleUsage {
    #[serde(default, rename = "promptTokenCount")]
    pub(super) prompt_tokens: u64,
    #[serde(default, rename = "candidatesTokenCount")]
    pub(super) candidates_tokens: u64,
    #[serde(default, rename = "totalTokenCount")]
    pub(super) total_tokens: u64,
    #[serde(default, rename = "thoughtsTokenCount")]
    pub(super) thoughts_tokens: Option<u64>,
    #[serde(default, rename = "cachedContentTokenCount")]
    pub(super) cached_tokens: Option<u64>,
}

impl GoogleUsage {
    pub(super) fn merge(&mut self, other: Self) {
        if other.prompt_tokens > 0 {
            self.prompt_tokens = other.prompt_tokens;
        }
        if other.candidates_tokens > 0 {
            self.candidates_tokens = other.candidates_tokens;
        }
        if other.total_tokens > 0 {
            self.total_tokens = other.total_tokens;
        }
        if other.thoughts_tokens.is_some() {
            self.thoughts_tokens = other.thoughts_tokens;
        }
        if other.cached_tokens.is_some() {
            self.cached_tokens = other.cached_tokens;
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub(super) enum GoogleHttpErrorEnvelope {
    Object { error: GoogleError },
    Array(Vec<GoogleHttpErrorItem>),
}

#[derive(Debug, Deserialize)]
pub(super) struct GoogleHttpErrorItem {
    pub(super) error: GoogleError,
}

#[derive(Debug, Deserialize, Default)]
pub(super) struct GoogleError {
    #[serde(default)]
    pub(super) code: Option<u16>,
    #[serde(default)]
    pub(super) status: Option<String>,
    #[serde(default)]
    pub(super) message: Option<String>,
}

pub(super) fn google_provider_error(error: GoogleError) -> ModelFailure {
    let status = error.status.as_deref().unwrap_or_default();
    let kind = match (error.code, status) {
        (Some(401 | 403), _) | (_, "UNAUTHENTICATED" | "PERMISSION_DENIED") => {
            FailureKind::Authentication
        }
        (Some(429), _) | (_, "RESOURCE_EXHAUSTED") => FailureKind::RateLimited,
        (_, "INVALID_ARGUMENT" | "FAILED_PRECONDITION") => FailureKind::InvalidRequest,
        _ => FailureKind::Http,
    };
    let retry_hint = match error.code {
        Some(408 | 429 | 500..=599) => RetryHint::Retryable,
        Some(_) => RetryHint::Never,
        None if matches!(
            status,
            "UNAVAILABLE" | "INTERNAL" | "DEADLINE_EXCEEDED" | "RESOURCE_EXHAUSTED"
        ) =>
        {
            RetryHint::Retryable
        }
        None => RetryHint::Never,
    };
    let detail = error
        .message
        .filter(|message| !message.trim().is_empty())
        .unwrap_or_else(|| "provider reported a Gemini error".into());
    let failure = ModelFailure::new(FailurePhase::Decode, kind)
        .with_code("google_provider_error")
        .with_retry_hint(retry_hint)
        .with_detail(detail);
    match error.code {
        Some(status) if (100..=599).contains(&status) => failure.with_status(status),
        _ => failure,
    }
}
