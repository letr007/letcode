use crate::model::{
    ContentPart, ControlSegmentKind, FailureKind, FailurePhase, MessageRole, ModelFailure,
    ModelMessage, ModelRequestInput, PersistentReasoning, ProtocolBinding, ReasoningEffort,
};

use super::super::encoding::{base64_encode, omitted_file_notice, omitted_image_notice};
use super::super::errors::{require_generation, unsupported};
use super::super::wire::{reasoning_effort, reasoning_summary, text_verbosity};
use super::binding::{ResponsesBinding, ResponsesFlavor};

use serde::Serialize;
use serde_json::Value;

pub(super) fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) struct ResponsesRequest {
    pub(super) model: String,
    pub(super) stream: bool,
    pub(super) store: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) include: Vec<String>,
    pub(super) input: Vec<ResponsesInputItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) instructions: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) tools: Vec<ToolDefinition>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) temperature: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) top_p: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) max_output_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) reasoning: Option<ResponsesReasoning>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) text: Option<ResponsesTextOptions>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) parallel_tool_calls: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) service_tier: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) prompt_cache_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) prompt_cache_retention: Option<&'static str>,
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub(super) enum ResponsesInputItem {
    Message(ResponsesMessage),
    FunctionCall(ResponsesFunctionCall),
    FunctionCallOutput(ResponsesFunctionCallOutput),
    Reasoning(ResponsesReasoningItem),
    Opaque(Value),
}

#[derive(Debug, Serialize)]
pub(super) struct ResponsesMessage {
    pub(super) role: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) phase: Option<String>,
    pub(super) content: Vec<ResponsesContentBlock>,
}

#[derive(Debug, Serialize)]
#[serde(tag = "type")]
pub(super) enum ResponsesContentBlock {
    #[serde(rename = "input_text")]
    InputText { text: String },
    #[serde(rename = "input_image")]
    InputImage { image_url: String },
    #[serde(rename = "input_file")]
    InputFile { filename: String, file_data: String },
    #[serde(rename = "output_text")]
    OutputText { text: String },
}

#[derive(Debug, Serialize)]
pub(super) struct ResponsesFunctionCall {
    #[serde(rename = "type")]
    pub(super) item_type: &'static str,
    pub(super) call_id: String,
    pub(super) name: String,
    pub(super) arguments: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    namespace: Option<&'static str>,
    #[serde(rename = "async", skip_serializing_if = "is_false")]
    pub(super) async_call: bool,
}

#[derive(Debug, Serialize)]
pub(super) struct ResponsesFunctionCallOutput {
    #[serde(rename = "type")]
    pub(super) item_type: &'static str,
    pub(super) call_id: String,
    pub(super) output: ResponsesFunctionCallOutputContent,
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub(super) enum ResponsesFunctionCallOutputContent {
    Text(String),
    Blocks(Vec<ResponsesContentBlock>),
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub(super) enum ToolDefinition {
    Function(ResponsesTool),
    Clock {
        #[serde(rename = "type")]
        kind: &'static str,
    },
    WebSearch {
        #[serde(rename = "type")]
        kind: &'static str,
        external_web_access: bool,
    },
    Namespace {
        #[serde(rename = "type")]
        kind: &'static str,
        name: &'static str,
        description: &'static str,
        tools: Vec<ResponsesTool>,
    },
}

#[derive(Debug, Serialize)]
pub(super) struct ResponsesTool {
    #[serde(rename = "type")]
    pub(super) tool_type: &'static str,
    pub(super) name: String,
    pub(super) description: String,
    pub(super) parameters: Value,
    pub(super) strict: bool,
    #[serde(rename = "async", skip_serializing_if = "is_false")]
    pub(super) async_call: bool,
}

#[derive(Debug, Serialize)]
pub(super) struct ResponsesReasoningItem {
    #[serde(rename = "type")]
    pub(super) item_type: &'static str,
    pub(super) id: String,
    pub(super) summary: Vec<ResponsesReasoningSummary>,
    pub(super) content: Vec<ResponsesReasoningContent>,
}

#[derive(Debug, Serialize)]
pub(super) struct ResponsesReasoningSummary {
    #[serde(rename = "type")]
    pub(super) block_type: &'static str,
    pub(super) text: String,
}

#[derive(Debug, Serialize)]
pub(super) struct ResponsesReasoningContent {
    #[serde(rename = "type")]
    pub(super) block_type: &'static str,
    pub(super) text: String,
}

#[derive(Debug, Serialize)]
pub(super) struct ResponsesReasoning {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    experimental: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) summary: Option<&'static str>,
}

#[derive(Debug, Serialize)]
pub(super) struct ResponsesTextOptions {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) verbosity: Option<&'static str>,
}

fn persistent_requested(input: &ModelRequestInput) -> bool {
    matches!(&input.generation.reasoning.effort, Some(ReasoningEffort::Custom(value)) if value == "persistent")
}

impl ResponsesRequest {
    pub(super) fn from_input(
        binding: &ResponsesBinding,
        input: &ModelRequestInput,
    ) -> Result<Self, ModelFailure> {
        let mut instructions = Vec::new();
        for segment in &input.segments {
            if segment.kind == ControlSegmentKind::System {
                instructions.push(segment.text.clone());
            }
        }
        let instructions = (!instructions.is_empty()).then(|| instructions.join("\n\n"));

        let mut items = Vec::new();
        for segment in &input.segments {
            if segment.kind == ControlSegmentKind::Developer {
                items.push(ResponsesInputItem::Message(ResponsesMessage {
                    role: "developer",
                    phase: None,
                    content: vec![ResponsesContentBlock::InputText {
                        text: segment.text.clone(),
                    }],
                }));
            }
        }
        let persistent = if persistent_requested(input) {
            Some(binding.persistent_reasoning().ok_or_else(|| {
                unsupported("reasoning_effort", "persistent reasoning is unavailable")
            })?)
        } else {
            None
        };
        for message in &input.messages {
            append_message(binding, message, &mut items, persistent.is_some())?;
        }

        if !input.tools.is_empty() && !binding.capabilities.tools {
            return Err(unsupported("tools", "tools capability is disabled"));
        }
        let tools: Vec<_> = input
            .tools
            .iter()
            .map(|tool| ResponsesTool {
                tool_type: "function",
                name: tool.name.clone(),
                description: tool.description.clone(),
                parameters: crate::model::tool_schema::project(
                    &tool.parameters,
                    crate::model::tool_schema::ToolSchemaDialect::OpenAiStrict,
                ),
                strict: tool.strict,
                async_call: tool.async_call,
            })
            .collect();

        let plan = binding.profile == ResponsesFlavor::ChatGpt;
        let mut tools = if plan && !tools.is_empty() {
            vec![
                ToolDefinition::Namespace {
                    kind: "namespace",
                    name: "letcode",
                    description: "Local Letcode tools",
                    tools,
                },
                ToolDefinition::WebSearch {
                    kind: "web_search",
                    external_web_access: true,
                },
            ]
        } else {
            tools.into_iter().map(ToolDefinition::Function).collect()
        };
        let generation = &input.generation;
        require_generation(
            generation.temperature.is_some(),
            binding.generation_support.temperature,
            "temperature",
        )?;
        require_generation(
            generation.top_p.is_some(),
            binding.generation_support.top_p,
            "top_p",
        )?;
        require_generation(
            generation.max_output_tokens.is_some(),
            binding.generation_support.max_output_tokens,
            "max_output_tokens",
        )?;
        if !generation.stop_sequences.is_empty() {
            return Err(unsupported(
                "stop_sequences",
                "Responses does not support stop sequences",
            ));
        }
        let reasoning_requested = generation.reasoning.enabled
            || generation.reasoning.effort.is_some()
            || generation.summary.is_some();
        require_generation(
            reasoning_requested,
            binding.capabilities.reasoning && binding.generation_support.reasoning,
            "reasoning",
        )?;
        require_generation(
            generation.summary.is_some(),
            binding.generation_support.reasoning_summary,
            "reasoning_summary",
        )?;
        require_generation(
            generation.verbosity.is_some(),
            binding.generation_support.text_verbosity,
            "text_verbosity",
        )?;
        require_generation(
            generation.parallel_tool_calls == Some(true),
            binding.capabilities.parallel_tool_calls
                && binding.generation_support.parallel_tool_calls,
            "parallel_tool_calls",
        )?;
        require_generation(
            generation.service_tier.is_some(),
            binding.capabilities.service_tier && binding.generation_support.service_tier,
            "service_tier",
        )?;
        if input.cache.retention.is_some() && !input.cache.enabled {
            return Err(unsupported(
                "prompt_cache_retention",
                "retention requires prompt cache to be enabled",
            ));
        }

        let reasoning = if reasoning_requested {
            let effort = generation.reasoning.effort.as_ref();
            let (effort, experimental) = match persistent {
                Some(PersistentReasoning::Hosted) => {
                    tools.push(ToolDefinition::Clock { kind: "clock" });
                    (
                        None,
                        Some(serde_json::json!({"persistent": {"deadline": "24h"}})),
                    )
                }
                Some(PersistentReasoning::ClientClock) => (Some("disabled".into()), None),
                None => (effort.map(reasoning_effort), None),
            };
            Some(ResponsesReasoning {
                effort,
                experimental,
                summary: generation.summary.map(reasoning_summary),
            })
        } else {
            None
        };
        let text = generation
            .verbosity
            .is_some()
            .then(|| ResponsesTextOptions {
                verbosity: generation.verbosity.map(text_verbosity),
            });
        let prompt_cache_key = input.cache.enabled.then(|| cache_key(binding, input));
        let prompt_cache_retention = input.cache.retention.map(|retention| match retention {
            crate::model::CacheRetention::InMemory => "in_memory",
            crate::model::CacheRetention::TwentyFourHours => "24h",
        });
        let store = binding.settings.store.unwrap_or(false);
        let mut include = binding.settings.include.clone();
        if !store
            && binding.capabilities.reasoning
            && !include
                .iter()
                .any(|value| value == "reasoning.encrypted_content")
        {
            include.push("reasoning.encrypted_content".into());
        }
        Ok(Self {
            model: input.control.model.clone(),
            stream: plan || input.control.stream,
            store,
            include,
            input: items,
            instructions,
            tools,
            temperature: generation.temperature,
            top_p: generation.top_p,
            max_output_tokens: generation.max_output_tokens,
            reasoning,
            text,
            parallel_tool_calls: generation.parallel_tool_calls,
            service_tier: generation.service_tier.map(|tier| tier.as_str()),
            prompt_cache_key,
            prompt_cache_retention,
        })
    }
}

pub(super) fn responses_prompt_unit_origins(
    binding: &ResponsesBinding,
    input: &ModelRequestInput,
) -> Vec<Vec<String>> {
    let system_origins = input
        .segments
        .iter()
        .zip(input.segment_origins.iter())
        .filter_map(|(segment, origin)| {
            (segment.kind == ControlSegmentKind::System).then_some(origin.clone())
        })
        .collect::<Vec<_>>();
    let mut origins = Vec::new();
    if !system_origins.is_empty() {
        origins.push(system_origins);
    }
    origins.extend(
        input
            .segments
            .iter()
            .zip(input.segment_origins.iter())
            .filter_map(|(segment, origin)| {
                (segment.kind == ControlSegmentKind::Developer).then_some(vec![origin.clone()])
            }),
    );
    for (message, origin) in input.messages.iter().zip(input.message_origins.iter()) {
        let count =
            message_pieces(binding, message, persistent_requested(input)).map_or(0, |pieces| {
                pieces
                    .iter()
                    .filter(|piece| !matches!(piece, MessagePiece::Boundary(_)))
                    .count()
            });
        origins.extend(std::iter::repeat_n(vec![origin.clone()], count));
    }
    origins
}

pub(super) fn append_message(
    binding: &ResponsesBinding,
    message: &ModelMessage,
    items: &mut Vec<ResponsesInputItem>,
    persistent: bool,
) -> Result<(), ModelFailure> {
    let role = match message.role {
        MessageRole::User => "user",
        MessageRole::Assistant => "assistant",
        MessageRole::Tool => "user",
    };
    let mut phase = None;
    for piece in message_pieces(binding, message, persistent)? {
        match piece {
            MessagePiece::Boundary(value) => {
                phase = if message.role == MessageRole::Assistant {
                    value
                } else {
                    None
                };
            }
            MessagePiece::Visible(content) => {
                items.push(ResponsesInputItem::Message(ResponsesMessage {
                    role,
                    phase: phase.clone(),
                    content,
                }));
            }
            MessagePiece::Replay(payload) => items.push(ResponsesInputItem::Opaque(payload)),
            MessagePiece::Reasoning { item_id, text } => {
                items.push(ResponsesInputItem::Reasoning(ResponsesReasoningItem {
                    item_type: "reasoning",
                    id: item_id,
                    summary: Vec::new(),
                    content: vec![ResponsesReasoningContent {
                        block_type: "reasoning_text",
                        text,
                    }],
                }));
            }
            MessagePiece::ToolCall {
                id,
                name,
                arguments,
            } => {
                let arguments = serde_json::to_string(&arguments).map_err(|error| {
                    ModelFailure::new(FailurePhase::Prepare, FailureKind::InvalidRequest)
                        .with_code("invalid_tool_arguments")
                        .with_detail(error.to_string())
                })?;
                items.push(ResponsesInputItem::FunctionCall(ResponsesFunctionCall {
                    item_type: "function_call",
                    namespace: (binding.profile == ResponsesFlavor::ChatGpt).then_some("letcode"),
                    call_id: id,
                    name,
                    arguments,
                    async_call: false,
                }));
            }
            MessagePiece::ToolResult { id, content } => {
                let output = function_call_output_content(content)?;
                items.push(ResponsesInputItem::FunctionCallOutput(
                    ResponsesFunctionCallOutput {
                        item_type: "function_call_output",
                        call_id: id,
                        output,
                    },
                ));
            }
        }
    }
    Ok(())
}

enum MessagePiece {
    Boundary(Option<String>),
    Visible(Vec<ResponsesContentBlock>),
    Replay(Value),
    Reasoning {
        item_id: String,
        text: String,
    },
    ToolCall {
        id: String,
        name: String,
        arguments: Value,
    },
    ToolResult {
        id: String,
        content: Vec<ContentPart>,
    },
}

fn message_pieces(
    binding: &ResponsesBinding,
    message: &ModelMessage,
    persistent: bool,
) -> Result<Vec<MessagePiece>, ModelFailure> {
    let mut pieces = Vec::new();
    let mut visible = Vec::new();
    for part in &message.content {
        match part {
            ContentPart::MessageBoundary { phase, .. } => {
                flush_visible(&mut visible, &mut pieces);
                pieces.push(MessagePiece::Boundary(phase.clone()));
            }
            ContentPart::Text(text) => visible.push(match message.role {
                MessageRole::Assistant => ResponsesContentBlock::OutputText { text: text.clone() },
                MessageRole::User | MessageRole::Tool => {
                    ResponsesContentBlock::InputText { text: text.clone() }
                }
            }),
            ContentPart::Image { media_type, data } => {
                if binding.capabilities.input_images {
                    visible.push(ResponsesContentBlock::InputImage {
                        image_url: format!("data:{media_type};base64,{}", base64_encode(data)),
                    });
                } else {
                    visible.push(ResponsesContentBlock::InputText {
                        text: omitted_image_notice(media_type),
                    });
                }
            }
            ContentPart::File {
                filename,
                media_type,
                data,
            } => {
                if media_type == "application/pdf" && binding.capabilities.input_pdf {
                    visible.push(ResponsesContentBlock::InputFile {
                        filename: filename.clone(),
                        file_data: format!("data:{media_type};base64,{}", base64_encode(data)),
                    });
                } else {
                    visible.push(ResponsesContentBlock::InputText {
                        text: omitted_file_notice(filename, media_type),
                    });
                }
            }
            ContentPart::HostedTool(call) => {
                if binding.profile == ResponsesFlavor::ChatGpt
                    && call.name == "web_search"
                    && crate::model::ReplayScope::Profile
                        .is_compatible_with(&call.producer, &binding.identity)
                {
                    flush_visible(&mut visible, &mut pieces);
                    let mut item = serde_json::json!({
                        "type": "web_search_call",
                        "id": call.call_id,
                        "status": call.status,
                    });
                    if !call.arguments.is_null() {
                        item["action"] = call.arguments.clone();
                    }
                    pieces.push(MessagePiece::Replay(item));
                }
            }
            ContentPart::Reasoning {
                item_id,
                text,
                replay,
                ..
            } => {
                flush_visible(&mut visible, &mut pieces);
                if let Some(replay) = replay
                    .as_ref()
                    .filter(|replay| binding.accepts_replay(replay))
                {
                    if persistent
                        || !replay.payload["type"]
                            .as_str()
                            .is_some_and(super::decoder::is_timing_item)
                    {
                        pieces.push(MessagePiece::Replay(replay.payload.clone()));
                    }
                } else if binding.profile == ResponsesFlavor::DeepSeek && !text.is_empty() {
                    pieces.push(MessagePiece::Reasoning {
                        item_id: item_id.clone(),
                        text: text.clone(),
                    });
                }
            }
            ContentPart::ToolCall {
                id,
                name,
                arguments,
            } => {
                flush_visible(&mut visible, &mut pieces);
                pieces.push(MessagePiece::ToolCall {
                    id: id.clone(),
                    name: name.clone(),
                    arguments: arguments.clone(),
                });
            }
            ContentPart::ToolResult { id, content } => {
                flush_visible(&mut visible, &mut pieces);
                pieces.push(MessagePiece::ToolResult {
                    id: id.clone(),
                    content: content
                        .iter()
                        .filter_map(|part| match part {
                            ContentPart::Text(_) => Some(part.clone()),
                            ContentPart::Image { media_type, .. } => {
                                if binding.capabilities.input_images {
                                    Some(part.clone())
                                } else {
                                    Some(ContentPart::Text(omitted_image_notice(media_type)))
                                }
                            }
                            ContentPart::File {
                                filename,
                                media_type,
                                ..
                            } => {
                                if media_type == "application/pdf" && binding.capabilities.input_pdf
                                {
                                    Some(part.clone())
                                } else {
                                    Some(ContentPart::Text(omitted_file_notice(
                                        filename, media_type,
                                    )))
                                }
                            }
                            _ => None,
                        })
                        .collect(),
                });
            }
        }
    }
    flush_visible(&mut visible, &mut pieces);
    Ok(pieces)
}

fn flush_visible(visible: &mut Vec<ResponsesContentBlock>, pieces: &mut Vec<MessagePiece>) {
    if !visible.is_empty() {
        pieces.push(MessagePiece::Visible(std::mem::take(visible)));
    }
}

fn function_call_output_content(
    content: Vec<ContentPart>,
) -> Result<ResponsesFunctionCallOutputContent, ModelFailure> {
    let has_media = content
        .iter()
        .any(|part| matches!(part, ContentPart::Image { .. } | ContentPart::File { .. }));
    if has_media {
        let blocks = content
            .into_iter()
            .map(|part| match part {
                ContentPart::Text(text) => Ok(ResponsesContentBlock::InputText { text }),
                ContentPart::Image { media_type, data } => Ok(ResponsesContentBlock::InputImage {
                    image_url: format!("data:{media_type};base64,{}", base64_encode(&data)),
                }),
                ContentPart::File {
                    filename,
                    media_type,
                    data,
                } => Ok(ResponsesContentBlock::InputFile {
                    filename,
                    file_data: format!("data:{media_type};base64,{}", base64_encode(&data)),
                }),
                _ => Err(unsupported(
                    "tool_output",
                    "unsupported nested tool output block",
                )),
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(ResponsesFunctionCallOutputContent::Blocks(blocks))
    } else {
        let mut text = String::new();
        for part in content {
            match part {
                ContentPart::Text(value) => {
                    if !text.is_empty() && !value.is_empty() {
                        text.push('\n');
                    }
                    text.push_str(&value);
                }
                _ => {
                    return Err(unsupported(
                        "tool_output",
                        "unsupported nested tool output block",
                    ));
                }
            }
        }
        Ok(ResponsesFunctionCallOutputContent::Text(text))
    }
}

pub(super) fn cache_key(binding: &ResponsesBinding, input: &ModelRequestInput) -> String {
    let namespace = input.cache.namespace.as_deref().unwrap_or("responses");
    let raw = format!(
        "{namespace}:{}:{}",
        binding.identity.profile_identity.as_str(),
        binding.identity.route_identity.as_str()
    );
    if raw.len() <= 64 {
        raw
    } else {
        crate::model::sha256_hex(raw.as_bytes())
    }
}
