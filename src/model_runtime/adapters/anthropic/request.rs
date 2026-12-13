use crate::model_runtime::{
    ContentPart, ControlSegmentKind, FailureKind, FailurePhase, HttpMethod, MessageRole,
    ModelFailure, ModelRequestInput, PreparedHttpRequest, ResponseMode, StructuredOutput,
    StructuredOutputSupport, service_tier::ServiceTier,
};

use super::super::encoding::{base64_encode, omitted_file_notice, omitted_image_notice};
use super::super::errors::{require_declared_structured_output, require_generation, unsupported};
use super::binding::{AnthropicBinding, anthropic_legacy_thinking_model};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Serialize)]
pub(super) struct AnthropicRequest {
    pub(super) model: String,
    pub(super) max_tokens: u32,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) system: Vec<AnthropicBlock>,
    pub(super) messages: Vec<AnthropicMessage>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) tools: Vec<AnthropicTool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) thinking: Option<AnthropicThinking>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) output_config: Option<AnthropicOutputConfig>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) temperature: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) top_p: Option<f32>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) stop_sequences: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) speed: Option<&'static str>,
    pub(super) stream: bool,
}

#[derive(Debug, Serialize)]
pub(super) struct AnthropicThinking {
    #[serde(rename = "type")]
    pub(super) kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) budget_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) display: Option<String>,
}

#[derive(Debug, Serialize)]
pub(super) struct AnthropicOutputConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) format: Option<AnthropicOutputFormat>,
}

/// Anthropic carries the schema alone: the OpenAI name/strict envelope is absent.
#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum AnthropicOutputFormat {
    JsonSchema { schema: Value },
}

#[derive(Debug, Serialize)]
pub(super) struct AnthropicMessage {
    pub(super) role: &'static str,
    pub(super) content: Vec<AnthropicBlock>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct AnthropicImageSource {
    #[serde(rename = "type")]
    pub(super) source_type: String,
    pub(super) media_type: String,
    pub(super) data: String,
}

#[derive(Debug, Serialize)]
pub(super) struct AnthropicTool {
    pub(super) name: String,
    pub(super) description: String,
    pub(super) input_schema: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) cache_control: Option<AnthropicCacheControl>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct AnthropicCacheControl {
    #[serde(rename = "type")]
    pub(super) kind: &'static str,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type")]
pub(super) enum AnthropicBlock {
    #[serde(rename = "text")]
    Text {
        text: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        cache_control: Option<AnthropicCacheControl>,
    },
    #[serde(rename = "image")]
    Image {
        source: AnthropicImageSource,
        #[serde(skip_serializing_if = "Option::is_none")]
        cache_control: Option<AnthropicCacheControl>,
    },
    #[serde(rename = "document")]
    Document {
        source: AnthropicImageSource,
        #[serde(skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        cache_control: Option<AnthropicCacheControl>,
    },
    #[serde(rename = "tool_use")]
    ToolUse {
        id: String,
        name: String,
        input: Value,
        #[serde(skip_serializing_if = "Option::is_none")]
        cache_control: Option<AnthropicCacheControl>,
    },
    #[serde(rename = "tool_result")]
    ToolResult {
        tool_use_id: String,
        content: Vec<AnthropicBlock>,
        #[serde(skip_serializing_if = "Option::is_none")]
        is_error: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        cache_control: Option<AnthropicCacheControl>,
    },
    #[serde(rename = "thinking")]
    Thinking {
        thinking: String,
        signature: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        cache_control: Option<AnthropicCacheControl>,
    },
    #[serde(rename = "redacted_thinking")]
    RedactedThinking {
        data: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        cache_control: Option<AnthropicCacheControl>,
    },
}

impl AnthropicBlock {
    pub(super) fn set_cache(&mut self) -> bool {
        let cache = Some(AnthropicCacheControl { kind: "ephemeral" });
        match self {
            Self::Text { cache_control, .. }
            | Self::Image { cache_control, .. }
            | Self::Document { cache_control, .. }
            | Self::ToolUse { cache_control, .. }
            | Self::ToolResult { cache_control, .. } => {
                *cache_control = cache;
                true
            }
            Self::Thinking { .. } | Self::RedactedThinking { .. } => false,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct AnthropicSettings {
    #[serde(default)]
    pub(super) anthropic_thinking: Option<AnthropicThinkingSettings>,
    #[serde(default)]
    pub(super) anthropic_betas: Vec<String>,
    #[serde(default)]
    pub(super) anthropic_version: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct AnthropicThinkingSettings {
    #[serde(default)]
    pub(super) mode: Option<String>,
    #[serde(default)]
    pub(super) budget_tokens: Option<u64>,
    #[serde(default)]
    pub(super) display: Option<String>,
}

const THINKING_DISPLAY_UPDATES_BETA: &str = "thinking-display-updates-2026-08-18";

impl AnthropicSettings {
    pub(super) fn progress_updates(&self) -> bool {
        self.anthropic_thinking
            .as_ref()
            .is_some_and(|thinking| thinking.display.as_deref() == Some("updates"))
    }

    pub(super) fn parse(settings: &crate::model_runtime::ProtocolSettings) -> Result<Self, String> {
        let parsed: Self = settings
            .value
            .clone()
            .try_into()
            .map_err(|error: toml::de::Error| error.to_string())?;
        parsed.validate()?;
        Ok(parsed)
    }

    fn validate(&self) -> Result<(), String> {
        let betas_unique = self
            .anthropic_betas
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len()
            == self.anthropic_betas.len();
        if !betas_unique
            || self.anthropic_betas.iter().any(|beta| {
                beta.trim().is_empty()
                    || beta.trim() != beta
                    || beta.len() > 128
                    || beta.chars().any(|ch| ch.is_control() || ch == ',')
                    || reqwest::header::HeaderValue::from_str(beta).is_err()
            })
        {
            return Err("anthropic_betas must be unique valid HTTP header values".into());
        }
        if let Some(thinking) = &self.anthropic_thinking {
            let mode = thinking.mode.as_deref();
            if let Some(mode) = mode
                && !matches!(mode, "disabled" | "adaptive" | "budget")
            {
                return Err("anthropic_thinking.mode must be disabled, adaptive, or budget".into());
            }
            if mode == Some("budget") && thinking.budget_tokens.unwrap_or(0) < 1024 {
                return Err("anthropic_thinking.budget_tokens must be at least 1024".into());
            }
            if mode != Some("budget") && thinking.budget_tokens.is_some() {
                return Err(
                    "anthropic_thinking.budget_tokens is only valid for budget thinking".into(),
                );
            }
            if let Some(display) = &thinking.display {
                if !matches!(display.as_str(), "summarized" | "omitted" | "updates") {
                    return Err(
                        "anthropic_thinking.display must be summarized, omitted, or updates".into(),
                    );
                }
                if mode == Some("disabled") {
                    return Err(
                        "anthropic_thinking.display is not valid for disabled thinking".into(),
                    );
                }
            }
        }
        if let Some(version) = &self.anthropic_version
            && (version.is_empty()
                || version.trim() != version
                || version.len() > 128
                || version.chars().any(char::is_control)
                || reqwest::header::HeaderValue::from_str(version).is_err())
        {
            return Err("anthropic_version must be a valid HTTP header value".into());
        }
        Ok(())
    }
}

impl AnthropicRequest {
    pub(super) fn prepare(
        binding: &AnthropicBinding,
        input: &ModelRequestInput,
    ) -> Result<PreparedHttpRequest, ModelFailure> {
        if input.generation.max_output_tokens.is_some()
            && !binding.generation_support.max_output_tokens
        {
            return Err(unsupported("max_output_tokens", "capability disabled"));
        }
        let max_tokens = input
            .generation
            .max_output_tokens
            .ok_or_else(|| unsupported("max_output_tokens", "Anthropic requires max_tokens"))?;
        if let Some(thinking) = &binding.settings.anthropic_thinking
            && thinking.mode.as_deref() == Some("budget")
            && thinking.budget_tokens.unwrap_or(0) >= max_tokens as u64
        {
            return Err(unsupported(
                "anthropic_thinking.budget_tokens",
                "must be less than max_tokens",
            ));
        }
        if input.cache.retention.is_some() {
            return Err(unsupported(
                "prompt_cache_retention",
                "Anthropic does not support retention",
            ));
        }
        require_generation(
            input.generation.temperature.is_some(),
            binding.generation_support.temperature,
            "temperature",
        )?;
        require_generation(
            input.generation.top_p.is_some(),
            binding.generation_support.top_p,
            "top_p",
        )?;
        require_generation(
            !input.generation.stop_sequences.is_empty(),
            binding.generation_support.stop_sequences,
            "stop_sequences",
        )?;
        let reasoning_requested =
            input.generation.reasoning.enabled || input.generation.reasoning.effort.is_some();
        if reasoning_requested && !binding.generation_support.reasoning {
            return Err(unsupported("reasoning", "capability disabled"));
        }
        if input.generation.parallel_tool_calls.is_some()
            || input.generation.summary.is_some()
            || input.generation.verbosity.is_some()
        {
            return Err(unsupported(
                "generation",
                "unsupported Anthropic generation field",
            ));
        }
        let speed = match input.generation.service_tier {
            None => None,
            Some(ServiceTier::Fast)
                if binding.capabilities.service_tier && binding.generation_support.service_tier =>
            {
                Some("fast")
            }
            Some(ServiceTier::Fast) => {
                return Err(unsupported("service_tier", "capability disabled"));
            }
            Some(_) => {
                return Err(unsupported(
                    "service_tier",
                    "Anthropic expresses the fast tier as speed",
                ));
            }
        };
        if !input.tools.is_empty() && !binding.capabilities.tools {
            return Err(unsupported("tools", "capability disabled"));
        }
        let mut system = Vec::new();
        let mut system_indices = Vec::new();
        let mut system_origins = Vec::new();
        let mut raw_system_count = 0usize;
        for (index, segment) in input.segments.iter().enumerate() {
            if !matches!(
                segment.kind,
                ControlSegmentKind::System | ControlSegmentKind::Developer
            ) {
                continue;
            }
            let system_pos = raw_system_count;
            raw_system_count += 1;
            if segment.text.is_empty() {
                continue;
            }
            system.push(AnthropicBlock::Text {
                text: segment.text.clone(),
                cache_control: None,
            });
            system_indices.push(system_pos);
            if let Some(origin) = input.segment_origins.get(index) {
                system_origins.push(vec![origin.clone()]);
            }
        }
        let mut messages: Vec<AnthropicMessage> = Vec::new();
        let mut message_groups: Vec<Vec<usize>> = Vec::new();
        let mut last_was_tool = false;
        for (index, message) in input.messages.iter().enumerate() {
            let role = match message.role {
                MessageRole::User => "user",
                MessageRole::Assistant => "assistant",
                MessageRole::Tool => "user",
            };
            let mut content = Vec::new();
            for part in &message.content {
                match part {
                    ContentPart::MessageBoundary { .. } => {}
                    ContentPart::Text(text) => {
                        if !text.is_empty() {
                            content.push(AnthropicBlock::Text {
                                text: text.clone(),
                                cache_control: None,
                            });
                        }
                    }
                    ContentPart::Image { media_type, data } => {
                        if binding.capabilities.input_images {
                            content.push(AnthropicBlock::Image {
                                source: AnthropicImageSource {
                                    source_type: "base64".into(),
                                    media_type: media_type.clone(),
                                    data: base64_encode(data),
                                },
                                cache_control: None,
                            });
                        } else {
                            content.push(AnthropicBlock::Text {
                                text: omitted_image_notice(media_type),
                                cache_control: None,
                            });
                        }
                    }
                    ContentPart::File {
                        filename,
                        media_type,
                        data,
                    } => {
                        if media_type == "application/pdf" && binding.capabilities.input_pdf {
                            content.push(AnthropicBlock::Document {
                                source: AnthropicImageSource {
                                    source_type: "base64".into(),
                                    media_type: media_type.clone(),
                                    data: base64_encode(data),
                                },
                                title: (!filename.is_empty()).then(|| filename.clone()),
                                cache_control: None,
                            });
                        } else {
                            content.push(AnthropicBlock::Text {
                                text: omitted_file_notice(filename, media_type),
                                cache_control: None,
                            });
                        }
                    }
                    ContentPart::ToolCall {
                        id,
                        name,
                        arguments,
                    } => content.push(AnthropicBlock::ToolUse {
                        id: id.clone(),
                        name: name.clone(),
                        input: arguments.clone(),
                        cache_control: None,
                    }),
                    ContentPart::ToolResult {
                        id,
                        content: result,
                    } => {
                        let blocks = result
                            .iter()
                            .filter_map(|part| match part {
                                ContentPart::Text(text) => {
                                    (!text.is_empty()).then(|| AnthropicBlock::Text {
                                        text: text.clone(),
                                        cache_control: None,
                                    })
                                }
                                ContentPart::Image { media_type, data } => {
                                    if binding.capabilities.input_images {
                                        Some(AnthropicBlock::Image {
                                            source: AnthropicImageSource {
                                                source_type: "base64".into(),
                                                media_type: media_type.clone(),
                                                data: base64_encode(data),
                                            },
                                            cache_control: None,
                                        })
                                    } else {
                                        Some(AnthropicBlock::Text {
                                            text: omitted_image_notice(media_type),
                                            cache_control: None,
                                        })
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
                                        Some(AnthropicBlock::Document {
                                            source: AnthropicImageSource {
                                                source_type: "base64".into(),
                                                media_type: media_type.clone(),
                                                data: base64_encode(data),
                                            },
                                            title: (!filename.is_empty()).then(|| filename.clone()),
                                            cache_control: None,
                                        })
                                    } else {
                                        Some(AnthropicBlock::Text {
                                            text: omitted_file_notice(filename, media_type),
                                            cache_control: None,
                                        })
                                    }
                                }
                                _ => None,
                            })
                            .collect();
                        content.push(AnthropicBlock::ToolResult {
                            tool_use_id: id.clone(),
                            content: blocks,
                            is_error: None,
                            cache_control: None,
                        });
                    }
                    ContentPart::Reasoning {
                        replay: Some(replay),
                        ..
                    } if binding.accepts_replay(replay) => {
                        content.extend(parse_anthropic_replay(&replay.payload)?);
                    }
                    ContentPart::Reasoning { .. } => {}
                }
            }
            if content.is_empty() {
                continue;
            }
            if message.role == MessageRole::Tool
                && last_was_tool
                && let Some(last) = messages.last_mut()
            {
                last.content.extend(content);
                if let Some(group) = message_groups.last_mut() {
                    group.push(index);
                }
            } else {
                last_was_tool = message.role == MessageRole::Tool;
                message_groups.push(vec![index]);
                messages.push(AnthropicMessage { role, content });
            }
        }
        if input.cache.enabled {
            let prefix_count = input
                .cache
                .stable_prefix
                .as_ref()
                .map(|prefix| prefix.segment_count)
                .unwrap_or(0);
            if prefix_count > 0
                && let Some(system_index) = system_indices
                    .iter()
                    .rposition(|index| *index < prefix_count)
            {
                system[system_index].set_cache();
            }
            if prefix_count > raw_system_count {
                let message_index = prefix_count - raw_system_count - 1;
                if let Some(retained_index) = message_groups
                    .iter()
                    .rposition(|group| group.iter().any(|index| *index <= message_index))
                    && let Some(message) = messages.get_mut(retained_index)
                    && let Some(last) = message.content.last_mut()
                    && !last.set_cache()
                {
                    return Err(unsupported(
                        "prompt_cache",
                        "stable prefix ends at an Anthropic replay block",
                    ));
                }
            }
        }
        let thinking_settings = binding.settings.anthropic_thinking.as_ref();
        let thinking_display = thinking_settings.and_then(|settings| settings.display.clone());
        let (thinking, adaptive) = match thinking_settings
            .and_then(|settings| settings.mode.as_deref())
        {
            Some("adaptive") => (
                Some(AnthropicThinking {
                    kind: "adaptive",
                    budget_tokens: None,
                    display: thinking_display,
                }),
                true,
            ),
            Some("budget") => (
                Some(AnthropicThinking {
                    kind: "enabled",
                    budget_tokens: thinking_settings.and_then(|settings| settings.budget_tokens),
                    display: thinking_display,
                }),
                false,
            ),
            Some("disabled") => (
                Some(AnthropicThinking {
                    kind: "disabled",
                    budget_tokens: None,
                    display: None,
                }),
                false,
            ),
            Some(_) => (None, false),
            None if reasoning_requested
                && anthropic_legacy_thinking_model(&input.control.model) =>
            {
                return Err(unsupported(
                    "reasoning",
                    "Anthropic 4.5 thinking requires anthropic_thinking mode=budget",
                ));
            }
            None if reasoning_requested => (
                Some(AnthropicThinking {
                    kind: "adaptive",
                    budget_tokens: None,
                    display: thinking_display,
                }),
                true,
            ),
            None => (None, false),
        };
        if input.generation.reasoning.effort.is_some() && !adaptive {
            return Err(unsupported(
                "reasoning_effort",
                "Anthropic reasoning effort requires adaptive thinking",
            ));
        }
        let effort = if adaptive {
            anthropic_reasoning_effort(input.generation.reasoning.effort.as_ref())?
        } else {
            None
        };
        let mut tools = input
            .tools
            .iter()
            .map(|tool| AnthropicTool {
                name: tool.name.clone(),
                description: tool.description.clone(),
                input_schema: crate::model_runtime::tool_schema::project(
                    &tool.parameters,
                    crate::model_runtime::tool_schema::ToolSchemaDialect::Anthropic,
                ),
                cache_control: None,
            })
            .collect::<Vec<_>>();
        if input.cache.enabled
            && let Some(last) = tools.last_mut()
        {
            last.cache_control = Some(AnthropicCacheControl { kind: "ephemeral" });
        }
        let format = match input.generation.structured_output.as_ref() {
            None => None,
            Some(StructuredOutput::JsonSchema(schema)) => {
                require_declared_structured_output(
                    StructuredOutputSupport::JsonSchema,
                    binding.generation_support.structured_output,
                )?;
                Some(AnthropicOutputFormat::JsonSchema {
                    schema: schema.schema.clone(),
                })
            }
            Some(StructuredOutput::JsonObject) => {
                return Err(unsupported(
                    "structured_output",
                    "Anthropic can express json_schema only",
                ));
            }
        };
        let output_config = (effort.is_some() || format.is_some())
            .then_some(AnthropicOutputConfig { effort, format });
        let request = AnthropicRequest {
            model: input.control.model.clone(),
            max_tokens,
            system,
            messages,
            tools,
            thinking,
            output_config,
            temperature: input.generation.temperature,
            top_p: input.generation.top_p,
            stop_sequences: input.generation.stop_sequences.clone(),
            speed,
            stream: input.control.stream,
        };
        let body = serde_json::to_vec(&request).map_err(|error| {
            ModelFailure::new(FailurePhase::Prepare, FailureKind::Internal)
                .with_detail(error.to_string())
        })?;
        let mut headers = BTreeMap::new();
        headers.insert(
            "accept".into(),
            if input.control.stream {
                "text/event-stream"
            } else {
                "application/json"
            }
            .into(),
        );
        headers.insert("content-type".into(), "application/json".into());
        headers.insert(
            "anthropic-version".into(),
            binding
                .settings
                .anthropic_version
                .as_deref()
                .unwrap_or("2023-06-01")
                .into(),
        );
        let mut betas = binding.settings.anthropic_betas.clone();
        if request.thinking.is_some()
            && binding.settings.progress_updates()
            && !betas
                .iter()
                .any(|beta| beta == THINKING_DISPLAY_UPDATES_BETA)
        {
            betas.push(THINKING_DISPLAY_UPDATES_BETA.into());
        }
        if !betas.is_empty() {
            headers.insert("anthropic-beta".into(), betas.join(","));
        }
        Ok(PreparedHttpRequest {
            method: HttpMethod::Post,
            url: binding.endpoint.clone(),
            protocol_headers: headers,
            body,
            prompt_unit_origins: system_origins
                .into_iter()
                .chain(message_groups.iter().map(|group| {
                    group
                        .iter()
                        .filter_map(|index| input.message_origins.get(*index))
                        .cloned()
                        .collect()
                }))
                .collect(),
            response_mode: if input.control.stream {
                ResponseMode::Sse
            } else {
                ResponseMode::Json
            },
        })
    }
}

pub(super) fn parse_anthropic_replay(payload: &Value) -> Result<Vec<AnthropicBlock>, ModelFailure> {
    let items = payload
        .as_array()
        .ok_or_else(|| unsupported("replay", "Anthropic replay payload must be an array"))?;
    let mut blocks = Vec::new();
    for item in items {
        let block_type = item.get("type").and_then(Value::as_str).unwrap_or_default();
        if !matches!(block_type, "thinking" | "redacted_thinking") {
            return Err(unsupported(
                "replay",
                "invalid Anthropic thinking replay block",
            ));
        }
        match block_type {
            "thinking" => {
                let thinking = item.get("thinking").and_then(Value::as_str);
                let signature = item
                    .get("signature")
                    .and_then(Value::as_str)
                    .filter(|value| !value.is_empty());
                let (Some(thinking), Some(signature)) = (thinking, signature) else {
                    continue;
                };
                blocks.push(AnthropicBlock::Thinking {
                    thinking: thinking.to_owned(),
                    signature: signature.to_owned(),
                    cache_control: None,
                });
            }
            "redacted_thinking" => {
                let Some(data) = item
                    .get("data")
                    .and_then(Value::as_str)
                    .filter(|value| !value.is_empty())
                else {
                    continue;
                };
                blocks.push(AnthropicBlock::RedactedThinking {
                    data: data.to_owned(),
                    cache_control: None,
                });
            }
            _ => unreachable!(),
        }
    }
    Ok(blocks)
}

pub(super) fn anthropic_reasoning_effort(
    effort: Option<&crate::model_runtime::ReasoningEffort>,
) -> Result<Option<String>, ModelFailure> {
    match effort {
        Some(crate::model_runtime::ReasoningEffort::None) => Err(unsupported(
            "reasoning_effort",
            "none is not supported by Anthropic adaptive thinking",
        )),
        Some(crate::model_runtime::ReasoningEffort::Minimal)
        | Some(crate::model_runtime::ReasoningEffort::Low) => Ok(Some("low".into())),
        Some(crate::model_runtime::ReasoningEffort::Medium) => Ok(Some("medium".into())),
        Some(crate::model_runtime::ReasoningEffort::High) => Ok(Some("high".into())),
        Some(crate::model_runtime::ReasoningEffort::Xhigh) => Ok(Some("xhigh".into())),
        Some(crate::model_runtime::ReasoningEffort::Max) => Ok(Some("max".into())),
        Some(crate::model_runtime::ReasoningEffort::Custom(value))
            if matches!(value.as_str(), "low" | "medium" | "high" | "xhigh" | "max") =>
        {
            Ok(Some(value.clone()))
        }
        Some(crate::model_runtime::ReasoningEffort::Custom(_)) => Err(unsupported(
            "reasoning_effort",
            "custom effort is not supported by Anthropic adaptive thinking",
        )),
        None => Ok(None),
    }
}
