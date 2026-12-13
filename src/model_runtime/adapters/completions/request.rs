use crate::model_runtime::ProtocolBinding;
use crate::model_runtime::{
    ContentPart, ControlSegmentKind, MessageRole, ModelFailure, ModelRequestInput,
};

use super::super::encoding::{base64_encode, omitted_file_notice, omitted_image_notice};
use super::super::errors::{require_declared_structured_output, require_generation, unsupported};
use super::super::wire::text_verbosity;
use super::binding::{CompletionsBinding, MaxTokensField};
use super::variant::{CompletionsFlavor, VariantOptions};

use serde::Serialize;
use serde_json::Value;

#[derive(Debug, Serialize)]
pub(super) struct CompletionsRequest {
    pub(super) model: String,
    pub(super) messages: Vec<CompletionsMessage>,
    pub(super) n: u8,
    pub(super) stream: bool,
    // OpenAI accepts `stream_options` only alongside `stream: true`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) stream_options: Option<CompletionsStreamOptions>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) temperature: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) top_p: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) max_completion_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) max_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) stop: Vec<String>,
    #[serde(flatten)]
    pub(super) options: VariantOptions,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) verbosity: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) parallel_tool_calls: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) service_tier: Option<&'static str>,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) prompt_cache_key: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) tools: Vec<CompletionsTool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) response_format: Option<CompletionsResponseFormat>,
}

#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum CompletionsResponseFormat {
    JsonObject,
    JsonSchema { json_schema: CompletionsJsonSchema },
}

#[derive(Debug, Serialize)]
pub(super) struct CompletionsJsonSchema {
    pub(super) name: String,
    pub(super) schema: Value,
    pub(super) strict: bool,
}

#[derive(Debug, Serialize)]
pub(super) struct CompletionsStreamOptions {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) include_usage: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) chunk_include_usage: Option<bool>,
}

#[derive(Debug, Serialize)]
pub(super) struct CompletionsMessage {
    pub(super) role: &'static str,
    pub(super) content: Option<CompletionsMessageContent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) tool_calls: Option<Vec<CompletionsToolCall>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) tool_call_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) reasoning_content: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) encrypted_content: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub(super) enum CompletionsMessageContent {
    Text(String),
    Parts(Vec<CompletionsContent>),
}

#[derive(Debug, Serialize)]
#[serde(tag = "type")]
pub(super) enum CompletionsContent {
    #[serde(rename = "text")]
    Text { text: String },
    #[serde(rename = "image_url")]
    Image { image_url: CompletionsImageUrl },
    #[serde(rename = "file")]
    File { file: CompletionsFile },
}

#[derive(Debug, Serialize)]
pub(super) struct CompletionsImageUrl {
    pub(super) url: String,
}

#[derive(Debug, Serialize)]
pub(super) struct CompletionsFile {
    pub(super) filename: String,
    pub(super) file_data: String,
}

#[derive(Debug, Serialize)]
pub(super) struct CompletionsToolCall {
    pub(super) id: String,
    #[serde(rename = "type")]
    pub(super) call_type: &'static str,
    pub(super) function: CompletionsFunction,
}

#[derive(Debug, Serialize)]
pub(super) struct CompletionsFunction {
    pub(super) name: String,
    pub(super) arguments: String,
}

#[derive(Debug, Serialize)]
pub(super) struct CompletionsTool {
    #[serde(rename = "type")]
    pub(super) tool_type: &'static str,
    pub(super) function: CompletionsToolFunction,
}

#[derive(Debug, Serialize)]
pub(super) struct CompletionsToolFunction {
    pub(super) name: String,
    pub(super) description: String,
    pub(super) parameters: Value,
    pub(super) strict: bool,
}

impl CompletionsRequest {
    pub(super) fn from_input(
        binding: &CompletionsBinding,
        input: &ModelRequestInput,
    ) -> Result<(Self, Vec<Vec<String>>), ModelFailure> {
        let flavor = binding.flavor;
        let deepseek = flavor == CompletionsFlavor::DeepSeek;
        let replay_namespace = flavor.replay_namespace();
        let developer_role = binding.settings.developer_role(flavor).as_str();
        let include_usage = binding.settings.include_usage;
        let tools_present = !input.tools.is_empty();
        let mut messages = Vec::new();
        let mut message_origins = Vec::new();
        let mut pending_tool_result_images = Vec::new();
        let mut pending_tool_result_origins = Vec::new();
        for segment in &input.segments {
            let role = match segment.kind {
                ControlSegmentKind::System => "system",
                ControlSegmentKind::Developer => developer_role,
            };
            messages.push(CompletionsMessage {
                role,
                content: Some(CompletionsMessageContent::Text(segment.text.clone())),
                tool_calls: None,
                tool_call_id: None,
                reasoning_content: None,
                encrypted_content: None,
            });
        }
        for (index, message) in input.messages.iter().enumerate() {
            if message.role != MessageRole::Tool && !pending_tool_result_images.is_empty() {
                messages.push(CompletionsMessage {
                    role: "user",
                    content: Some(CompletionsMessageContent::Parts(std::mem::take(
                        &mut pending_tool_result_images,
                    ))),
                    tool_calls: None,
                    tool_call_id: None,
                    reasoning_content: None,
                    encrypted_content: None,
                });
                message_origins.push(std::mem::take(&mut pending_tool_result_origins));
            }
            let role = match message.role {
                MessageRole::User => "user",
                MessageRole::Assistant => "assistant",
                MessageRole::Tool => "tool",
            };
            let mut content = Vec::new();
            let mut calls = Vec::new();
            let mut tool_id = None;
            let mut reasoning = String::new();
            let mut encrypted_reasoning = None;
            let pending_tool_result_images_before = pending_tool_result_images.len();
            for part in &message.content {
                match part {
                    ContentPart::MessageBoundary { .. } => {}
                    ContentPart::Text(text) => {
                        content.push(CompletionsContent::Text { text: text.clone() })
                    }
                    ContentPart::Image { media_type, data } => {
                        if binding.capabilities.input_images {
                            content.push(CompletionsContent::Image {
                                image_url: CompletionsImageUrl {
                                    url: format!(
                                        "data:{media_type};base64,{}",
                                        base64_encode(data)
                                    ),
                                },
                            });
                        } else {
                            content.push(CompletionsContent::Text {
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
                            content.push(CompletionsContent::File {
                                file: CompletionsFile {
                                    filename: filename.clone(),
                                    file_data: format!(
                                        "data:{media_type};base64,{}",
                                        base64_encode(data)
                                    ),
                                },
                            });
                        } else {
                            content.push(CompletionsContent::Text {
                                text: omitted_file_notice(filename, media_type),
                            });
                        }
                    }
                    ContentPart::Reasoning { text, replay, .. } => {
                        if deepseek && replay.is_none() {
                            reasoning.push_str(text);
                        } else if replay
                            .as_ref()
                            .is_some_and(|state| binding.accepts_replay_state(state))
                        {
                            reasoning.push_str(text);
                            if flavor == CompletionsFlavor::Doubao && encrypted_reasoning.is_none()
                            {
                                encrypted_reasoning = replay
                                    .as_ref()
                                    .and_then(|state| state.payload.get("encrypted_content"))
                                    .and_then(Value::as_str)
                                    .map(str::to_owned);
                            }
                        }
                    }
                    ContentPart::ToolCall {
                        id,
                        name,
                        arguments,
                    } => calls.push(CompletionsToolCall {
                        id: id.clone(),
                        call_type: "function",
                        function: CompletionsFunction {
                            name: name.clone(),
                            arguments: serde_json::to_string(arguments).map_err(|error| {
                                unsupported("tool_arguments", &error.to_string())
                            })?,
                        },
                    }),
                    ContentPart::ToolResult {
                        id,
                        content: result_content,
                    } => {
                        tool_id = Some(id.clone());
                        for part in result_content {
                            match part {
                                ContentPart::Text(text) => {
                                    content.push(CompletionsContent::Text { text: text.clone() });
                                }
                                ContentPart::Image { media_type, data } => {
                                    if binding.capabilities.input_images {
                                        pending_tool_result_images.push(
                                            CompletionsContent::Image {
                                                image_url: CompletionsImageUrl {
                                                    url: format!(
                                                        "data:{media_type};base64,{}",
                                                        base64_encode(data)
                                                    ),
                                                },
                                            },
                                        );
                                    } else {
                                        content.push(CompletionsContent::Text {
                                            text: omitted_image_notice(media_type),
                                        });
                                    }
                                }
                                ContentPart::File {
                                    filename,
                                    media_type,
                                    data,
                                } => {
                                    if media_type == "application/pdf"
                                        && binding.capabilities.input_pdf
                                    {
                                        pending_tool_result_images.push(CompletionsContent::File {
                                            file: CompletionsFile {
                                                filename: filename.clone(),
                                                file_data: format!(
                                                    "data:{media_type};base64,{}",
                                                    base64_encode(data)
                                                ),
                                            },
                                        });
                                    } else {
                                        content.push(CompletionsContent::Text {
                                            text: omitted_file_notice(filename, media_type),
                                        });
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                }
            }
            if message.role == MessageRole::Tool
                && pending_tool_result_images.len() > pending_tool_result_images_before
                && let Some(origin) = input.message_origins.get(index)
            {
                pending_tool_result_origins.push(origin.clone());
            }
            if message.role == MessageRole::Assistant && content.is_empty() && calls.is_empty() {
                // Completions providers require content or tool calls; reasoning_content
                // alone is not a message.
                tracing::warn!(
                    message_index = index,
                    model = %input.control.model,
                    "omitting assistant message without content or tool calls"
                );
                continue;
            }
            message_origins.push(
                input
                    .message_origins
                    .get(index)
                    .cloned()
                    .into_iter()
                    .collect(),
            );
            let message_content = if message.role == MessageRole::Tool {
                let mut joined = String::new();
                for item in content {
                    if let CompletionsContent::Text { text } = item {
                        if !joined.is_empty() && !text.is_empty() {
                            joined.push('\n');
                        }
                        joined.push_str(&text);
                    }
                }
                Some(CompletionsMessageContent::Text(joined))
            } else if deepseek && message.role == MessageRole::Assistant {
                let mut joined = String::new();
                for item in content {
                    if let CompletionsContent::Text { text } = item {
                        joined.push_str(&text);
                    }
                }
                (!joined.is_empty()).then_some(CompletionsMessageContent::Text(joined))
            } else if content.is_empty() {
                None
            } else if content.len() == 1 {
                match content.into_iter().next().expect("one content item") {
                    CompletionsContent::Text { text } => {
                        Some(CompletionsMessageContent::Text(text))
                    }
                    item => Some(CompletionsMessageContent::Parts(vec![item])),
                }
            } else {
                Some(CompletionsMessageContent::Parts(content))
            };
            let reasoning_content = if message.role == MessageRole::Assistant {
                if deepseek {
                    (tools_present || !reasoning.is_empty() || !calls.is_empty())
                        .then_some(reasoning)
                } else if replay_namespace.is_some() {
                    (!reasoning.is_empty() || encrypted_reasoning.is_some()).then_some(reasoning)
                } else {
                    None
                }
            } else {
                None
            };
            let encrypted_content = encrypted_reasoning.filter(|_| {
                flavor == CompletionsFlavor::Doubao && message.role == MessageRole::Assistant
            });
            messages.push(CompletionsMessage {
                role,
                content: message_content,
                tool_calls: (!calls.is_empty()).then_some(calls),
                tool_call_id: tool_id,
                reasoning_content,
                encrypted_content,
            });
        }
        if !pending_tool_result_images.is_empty() {
            messages.push(CompletionsMessage {
                role: "user",
                content: Some(CompletionsMessageContent::Parts(pending_tool_result_images)),
                tool_calls: None,
                tool_call_id: None,
                reasoning_content: None,
                encrypted_content: None,
            });
            message_origins.push(pending_tool_result_origins);
        }
        if tools_present && !binding.capabilities.tools {
            return Err(unsupported("tools", "tools capability is disabled"));
        }
        let tools = input
            .tools
            .iter()
            .map(|tool| CompletionsTool {
                tool_type: "function",
                function: CompletionsToolFunction {
                    name: tool.name.clone(),
                    description: tool.description.clone(),
                    parameters: crate::model_runtime::tool_schema::project(
                        &tool.parameters,
                        crate::model_runtime::tool_schema::ToolSchemaDialect::OpenAiStrict,
                    ),
                    strict: tool.strict,
                },
            })
            .collect();
        let g = &input.generation;
        require_generation(
            !g.stop_sequences.is_empty(),
            binding.generation_support.stop_sequences,
            "stop_sequences",
        )?;
        if deepseek && g.stop_sequences.len() > 16 {
            return Err(unsupported(
                "stop_sequences",
                "DeepSeek accepts at most 16 stop sequences",
            ));
        }
        require_generation(
            g.temperature.is_some(),
            binding.generation_support.temperature,
            "temperature",
        )?;
        require_generation(g.top_p.is_some(), binding.generation_support.top_p, "top_p")?;
        require_generation(
            g.max_output_tokens.is_some(),
            binding.generation_support.max_output_tokens,
            "max_output_tokens",
        )?;
        require_generation(
            g.summary.is_some(),
            binding.generation_support.reasoning_summary,
            "reasoning_summary",
        )?;
        let reasoning_requested = g.reasoning.enabled || g.reasoning.effort.is_some();
        require_generation(
            reasoning_requested,
            binding.generation_support.reasoning,
            "reasoning_effort",
        )?;
        let parallel = g
            .parallel_tool_calls
            .map(|value| {
                if !binding.generation_support.parallel_tool_calls {
                    Err(unsupported(
                        "parallel_tool_calls",
                        "parallel tool-call capability is disabled",
                    ))
                } else {
                    Ok(value)
                }
            })
            .transpose()?;
        require_generation(
            g.verbosity.is_some(),
            binding.generation_support.text_verbosity,
            "verbosity",
        )?;
        require_generation(
            g.service_tier.is_some(),
            binding.generation_support.service_tier,
            "service_tier",
        )?;
        if input.cache.enabled && deepseek {
            return Err(unsupported(
                "cache",
                "DeepSeek does not support prompt cache",
            ));
        }
        if input.cache.retention.is_some() {
            return Err(unsupported(
                "prompt_cache_retention",
                "Completions does not support prompt cache retention",
            ));
        }
        let response_format = completions_response_format(
            g.structured_output.as_ref(),
            binding.generation_support.structured_output,
        )?;
        let max_output_tokens = g.max_output_tokens;
        let (max_completion_tokens, max_tokens) =
            match binding.settings.max_tokens_field(binding.flavor) {
                MaxTokensField::MaxCompletionTokens => (max_output_tokens, None),
                MaxTokensField::MaxTokens => (None, max_output_tokens),
            };
        let request = Self {
            model: input.control.model.clone(),
            messages,
            n: 1,
            stream: input.control.stream,
            stream_options: input.control.stream.then_some(CompletionsStreamOptions {
                include_usage: (flavor != CompletionsFlavor::Glm).then_some(include_usage),
                chunk_include_usage: (flavor == CompletionsFlavor::Glm).then_some(include_usage),
            }),
            temperature: g.temperature,
            top_p: g.top_p,
            max_completion_tokens,
            max_tokens,
            stop: g.stop_sequences.clone(),
            options: flavor.request_options(&binding.settings, input)?,
            verbosity: g.verbosity.map(text_verbosity),
            parallel_tool_calls: parallel,
            service_tier: g.service_tier.map(|tier| tier.as_str()),
            prompt_cache_key: None,
            response_format,
            tools,
        };
        Ok((request, message_origins))
    }
}

pub(super) fn completions_response_format(
    requested: Option<&crate::model_runtime::StructuredOutput>,
    supported: Option<crate::model_runtime::StructuredOutputSupport>,
) -> Result<Option<CompletionsResponseFormat>, ModelFailure> {
    let Some(requested) = requested else {
        return Ok(None);
    };
    require_declared_structured_output(requested.kind(), supported)?;
    Ok(Some(match requested {
        crate::model_runtime::StructuredOutput::JsonObject => CompletionsResponseFormat::JsonObject,
        crate::model_runtime::StructuredOutput::JsonSchema(schema) => {
            CompletionsResponseFormat::JsonSchema {
                json_schema: CompletionsJsonSchema {
                    name: schema.name.clone(),
                    schema: schema.schema.clone(),
                    strict: schema.strict,
                },
            }
        }
    }))
}
