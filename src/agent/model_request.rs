use crate::agent::request_builder::prompt_plan::{
    PromptPlan, PromptSegmentContent, PromptSegmentRole,
};
use crate::agent::request_builder::{
    ModelReasoningEffort, ModelReasoningSummary, ModelRequestMetadata, ModelTextVerbosity,
};
use crate::model::{
    CacheIntent, CacheRetention, ContentPart, ControlSegment, ControlSegmentKind,
    GenerationSettings, MessageRole, ModelMessage, ModelRequestInput, PreparedRequestInspection,
    ReasoningEffort, ReasoningIntent, ReasoningSummary, ResolvedModelRoute, StablePrefixMetadata,
    ToolDefinition, Verbosity, sha256_hex,
};
use crate::tool::ToolSpec;
use base64::{Engine as _, engine::general_purpose::STANDARD};

impl From<&crate::model::ModelConfig> for crate::agent::request_builder::ModelRequestMetadata {
    fn from(model: &crate::model::ModelConfig) -> Self {
        Self {
            context_window: model.context_window,
            input_limit: model.input_limit,
            output_limit: model.output_limit,
            effective_input_limit_tokens: model.effective_input_limit_tokens,
            max_output_tokens: model.max_output_tokens,
            output_auto: model.output_auto,
            supports_tools: model.supports_tools,
            supports_input_images: model.supports_input_images,
            supports_input_pdf: model.supports_input_pdf,
            supports_reasoning: model.supports_reasoning,
            reasoning_effort: model.reasoning_effort.clone(),
            reasoning_efforts: model.reasoning_efforts.clone(),
            reasoning_summary: model.reasoning_summary,
            text_verbosity: model.text_verbosity,
            temperature: model.temperature,
            top_p: model.top_p,
            prompt_cache: model.prompt_cache.clone(),
            parallel_tool_calls: model.parallel_tool_calls,
            service_tier: model.service_tier,
            anthropic_thinking: model.anthropic_thinking,
            anthropic_betas: model.anthropic_betas.clone(),
        }
    }
}

pub(crate) fn model_request_from_prompt_plan(
    route: &ResolvedModelRoute,
    metadata: &ModelRequestMetadata,
    prompt_plan: &PromptPlan,
    tools: &[ToolSpec],
) -> Result<ModelRequestInput, String> {
    let mut request = ModelRequestInput::new(route.model_override.clone(), Vec::new());
    for segment in &prompt_plan.segments {
        match (&segment.role, &segment.content) {
            (PromptSegmentRole::System, PromptSegmentContent::Text { text }) => {
                request.segments.push(ControlSegment::system(text.clone()));
                request.segment_origins.push(segment.id.clone());
            }
            (PromptSegmentRole::Developer, PromptSegmentContent::Text { text }) => {
                request.segments.push(ControlSegment {
                    kind: ControlSegmentKind::Developer,
                    text: text.clone(),
                });
                request.segment_origins.push(segment.id.clone());
            }
            (PromptSegmentRole::User, PromptSegmentContent::Text { text }) => {
                request
                    .messages
                    .push(ModelMessage::text(MessageRole::User, text.clone()));
                request.message_origins.push(segment.id.clone());
            }
            (PromptSegmentRole::User, PromptSegmentContent::UserContent { content }) => {
                let mut parts = content
                    .skill_blocks()
                    .map(ContentPart::Text)
                    .collect::<Vec<_>>();
                for part in content.parts() {
                    match part {
                        crate::projection::user_content::UserMessagePart::Text { text }
                        | crate::projection::user_content::UserMessagePart::Command {
                            prompt: text,
                            ..
                        } => {
                            parts.push(ContentPart::Text(text));
                        }
                        crate::projection::user_content::UserMessagePart::Attachment {
                            attachment,
                        } if attachment.is_plain_text() => {
                            parts.push(ContentPart::Text(attachment.inline_text_block()?));
                        }
                        crate::projection::user_content::UserMessagePart::Attachment {
                            attachment,
                        } if attachment.is_image() && !route.capabilities.input_images => {
                            parts.push(ContentPart::Text(attachment.placeholder_summary()));
                        }
                        crate::projection::user_content::UserMessagePart::Attachment {
                            attachment,
                        } if attachment.is_pdf() && !route.capabilities.input_pdf => {
                            parts.push(ContentPart::Text(
                                attachment
                                    .omitted_summary("current model does not support PDF inputs"),
                            ));
                        }
                        crate::projection::user_content::UserMessagePart::Attachment {
                            attachment,
                        } if !attachment.is_image() && !attachment.is_pdf() => {
                            parts.push(ContentPart::Text(
                                attachment
                                    .omitted_summary("attachment media type is not supported"),
                            ));
                        }
                        crate::projection::user_content::UserMessagePart::Attachment {
                            attachment,
                        } => {
                            let prefix = format!("data:{};base64,", attachment.mime);
                            let encoded =
                                attachment.data_url.strip_prefix(&prefix).ok_or_else(|| {
                                    format!("invalid media data URL for {}", attachment.id)
                                })?;
                            let data = STANDARD
                                .decode(encoded)
                                .map_err(|error| format!("invalid media data: {error}"))?;
                            if attachment.is_image() {
                                parts.push(ContentPart::Image {
                                    media_type: attachment.mime,
                                    data,
                                });
                            } else {
                                parts.push(ContentPart::File {
                                    filename: attachment.label,
                                    media_type: attachment.mime,
                                    data,
                                });
                            }
                        }
                    }
                }
                if parts.is_empty() {
                    continue;
                }
                request.messages.push(ModelMessage {
                    role: MessageRole::User,
                    content: parts,
                });
                request.message_origins.push(segment.id.clone());
            }
            (PromptSegmentRole::Assistant, PromptSegmentContent::Text { text }) => {
                request
                    .messages
                    .push(ModelMessage::text(MessageRole::Assistant, text.clone()));
                request.message_origins.push(segment.id.clone());
            }
            (PromptSegmentRole::Assistant, PromptSegmentContent::AssistantToolCalls { parts }) => {
                let mut content = Vec::new();
                for part in parts {
                    match part {
                        crate::projection::protocol_frames::AssistantPart::HostedTool(call) => {
                            content.push(ContentPart::HostedTool(call.clone()));
                        }
                        crate::projection::protocol_frames::AssistantPart::MessageBoundary {
                            item_id,
                            phase,
                        } => {
                            content.push(ContentPart::MessageBoundary {
                                item_id: item_id.clone(),
                                phase: phase.clone(),
                            });
                        }
                        crate::projection::protocol_frames::AssistantPart::Text { text } => {
                            content.push(ContentPart::Text(text.clone()));
                        }
                        crate::projection::protocol_frames::AssistantPart::Reasoning {
                            item_id,
                            text,
                            replay,
                            progress_update,
                        } => {
                            content.push(ContentPart::Reasoning {
                                item_id: item_id
                                    .clone()
                                    .unwrap_or_else(|| format!("reasoning:{}", segment.id)),
                                text: text.clone(),
                                replay: replay.clone(),
                                progress_update: *progress_update,
                            });
                        }
                        crate::projection::protocol_frames::AssistantPart::ToolCall(call) => {
                            let arguments = serde_json::from_str(&call.arguments_json)
                                .map_err(|error| format!("invalid tool arguments: {error}"))?;
                            content.push(ContentPart::ToolCall {
                                id: call.call_id.clone(),
                                name: call.name.clone(),
                                arguments,
                            });
                        }
                    }
                }
                request.messages.push(ModelMessage {
                    role: MessageRole::Assistant,
                    content,
                });
                request.message_origins.push(segment.id.clone());
            }
            (
                PromptSegmentRole::Tool,
                PromptSegmentContent::ToolOutput {
                    call_id,
                    output_json,
                    attachments,
                },
            ) => {
                let mut content = vec![ContentPart::Text(output_json.clone())];
                for attachment in attachments {
                    if attachment.is_plain_text() {
                        content.push(ContentPart::Text(attachment.inline_text_block()?));
                        continue;
                    }
                    if attachment.is_image() && !route.capabilities.input_images {
                        content.push(ContentPart::Text(attachment.placeholder_summary()));
                        continue;
                    }
                    if attachment.is_pdf() && !route.capabilities.input_pdf {
                        content.push(ContentPart::Text(
                            attachment.omitted_summary("current model does not support PDF inputs"),
                        ));
                        continue;
                    }
                    if !attachment.is_image() && !attachment.is_pdf() {
                        content.push(ContentPart::Text(
                            attachment.omitted_summary("attachment media type is not supported"),
                        ));
                        continue;
                    }
                    let prefix = format!("data:{};base64,", attachment.mime);
                    let encoded = attachment.data_url.strip_prefix(&prefix).ok_or_else(|| {
                        format!("invalid tool media data URL for {}", attachment.id)
                    })?;
                    let data = STANDARD
                        .decode(encoded)
                        .map_err(|error| format!("invalid tool media data: {error}"))?;
                    if attachment.is_image() {
                        content.push(ContentPart::Image {
                            media_type: attachment.mime.clone(),
                            data,
                        });
                    } else {
                        content.push(ContentPart::File {
                            filename: attachment.label.clone(),
                            media_type: attachment.mime.clone(),
                            data,
                        });
                    }
                }
                request.messages.push(ModelMessage {
                    role: MessageRole::Tool,
                    content: vec![ContentPart::ToolResult {
                        id: call_id.clone(),
                        content,
                    }],
                });
                request.message_origins.push(segment.id.clone());
            }
            (role, content) => {
                return Err(format!(
                    "unsupported prompt segment role/content pair: {role:?}/{content:?}"
                ));
            }
        }
    }
    request.tools = tools
        .iter()
        .map(|tool| ToolDefinition {
            name: tool.name.clone(),
            description: tool.description.clone(),
            parameters: tool.parameters.clone(),
            strict: tool.strict,
            async_call: route.async_tools.contains(&tool.name),
        })
        .collect();
    let tool_tokens = if request.tools.is_empty() {
        0
    } else {
        crate::agent::request_builder::estimate_tools_tokens(tools)
    };
    request.generation = generation_settings(
        route,
        metadata,
        prompt_plan
            .estimated_input_tokens()
            .saturating_add(tool_tokens),
    )?;
    request.cache = CacheIntent {
        enabled: metadata.prompt_cache.enabled,
        namespace: metadata.prompt_cache.namespace.clone(),
        retention: metadata
            .prompt_cache
            .retention
            .map(|retention| match retention {
                crate::agent::request_builder::PromptCacheRetention::InMemory => {
                    CacheRetention::InMemory
                }
                crate::agent::request_builder::PromptCacheRetention::TwentyFourHours => {
                    CacheRetention::TwentyFourHours
                }
            }),
        stable_prefix: prompt_plan
            .stable_prefix_end
            .map(|index| StablePrefixMetadata {
                segment_count: index + 1,
            }),
    };
    Ok(request)
}

fn generation_settings(
    route: &ResolvedModelRoute,
    metadata: &ModelRequestMetadata,
    estimated_input: u64,
) -> Result<GenerationSettings, String> {
    Ok(GenerationSettings {
        temperature: metadata.temperature,
        top_p: metadata.top_p,
        max_output_tokens: metadata
            .output_tokens_for_input(estimated_input)
            .map_err(|error| error.to_string())?
            .map(|value| u32::try_from(value).map_err(|_| "max_output_tokens exceeds u32"))
            .transpose()?,
        stop_sequences: Vec::new(),
        reasoning: ReasoningIntent {
            enabled: metadata.reasoning_effort.is_some()
                || metadata.reasoning_summary.is_some()
                || !matches!(
                    metadata.anthropic_thinking.mode,
                    crate::agent::request_builder::AnthropicThinkingMode::Disabled
                ),
            effort: metadata.reasoning_effort.as_ref().map(reasoning_effort),
        },
        summary: metadata.reasoning_summary.map(|value| match value {
            ModelReasoningSummary::Auto => ReasoningSummary::Auto,
            ModelReasoningSummary::Concise => ReasoningSummary::Concise,
            ModelReasoningSummary::Detailed => ReasoningSummary::Detailed,
        }),
        verbosity: metadata.text_verbosity.map(|value| match value {
            ModelTextVerbosity::Low => Verbosity::Low,
            ModelTextVerbosity::Medium => Verbosity::Medium,
            ModelTextVerbosity::High => Verbosity::High,
        }),
        parallel_tool_calls: (route.generation.parallel_tool_calls && metadata.supports_tools)
            .then(|| {
                route
                    .generation_defaults
                    .parallel_tool_calls
                    .or(metadata.parallel_tool_calls.then_some(true))
            })
            .flatten(),
        service_tier: metadata.service_tier,
    })
}

fn reasoning_effort(value: &ModelReasoningEffort) -> ReasoningEffort {
    match value {
        ModelReasoningEffort::None => ReasoningEffort::None,
        ModelReasoningEffort::Minimal => ReasoningEffort::Minimal,
        ModelReasoningEffort::Low => ReasoningEffort::Low,
        ModelReasoningEffort::Medium => ReasoningEffort::Medium,
        ModelReasoningEffort::High => ReasoningEffort::High,
        ModelReasoningEffort::Xhigh => ReasoningEffort::Xhigh,
        ModelReasoningEffort::Max => ReasoningEffort::Max,
        ModelReasoningEffort::Custom(value) => ReasoningEffort::Custom(value.clone()),
    }
}

pub(crate) fn observe_prepared_model_request(
    inspection: &PreparedRequestInspection,
    prompt_plan: &PromptPlan,
) -> anyhow::Result<crate::agent::request_builder::LogicalRequestObservation> {
    use crate::agent::request_builder::{
        LogicalRequestCohort, LogicalRequestObservation, LogicalRequestUnit,
        LogicalRequestUnitCategory,
    };

    let semantic_categories = prompt_plan
        .segments
        .iter()
        .map(|segment| {
            (
                segment.id.as_str(),
                crate::agent::request_builder::prompt_segment_category(segment),
            )
        })
        .collect::<std::collections::HashMap<_, _>>();
    let units = inspection
        .prompt_units
        .iter()
        .map(|unit| {
            let categories = unit
                .semantic_segment_ids
                .iter()
                .map(|id| {
                    semantic_categories
                        .get(id.as_str())
                        .copied()
                        .ok_or_else(|| {
                            anyhow::anyhow!(
                                "prepared request references unknown prompt segment '{id}'"
                            )
                        })
                })
                .collect::<anyhow::Result<Vec<_>>>()?;
            let category = match categories.first().copied() {
                None => anyhow::bail!("prepared request unit has no semantic prompt origin"),
                Some(category) if categories.iter().all(|candidate| *candidate == category) => {
                    category
                }
                Some(_) => LogicalRequestUnitCategory::Composite,
            };
            Ok(LogicalRequestUnit {
                category,
                estimated_tokens: (unit.identity.len() as u64).div_ceil(4),
                byte_count: unit.identity.len() as u64,
                digest: sha256_hex(&unit.identity),
            })
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    Ok(LogicalRequestObservation {
        cohort: LogicalRequestCohort {
            request_shape_digest: sha256_hex(&inspection.request_shape),
        },
        units,
    })
}

#[cfg(test)]
#[path = "../../tests/internal/agent/model_request/model_request_tests.rs"]
mod tests;
