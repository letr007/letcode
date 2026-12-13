use crate::model_runtime::{
    ContentPart, ControlSegmentKind, FailureKind, FailurePhase, GenerationSupport, MessageRole,
    ModelFailure, ModelRequestInput, OpaqueReplayState, PreparedHttpRequest, ProtocolId,
    ReplayProducer, ReplayScope, ResponseMode, RouteCapabilities, StructuredOutput,
    StructuredOutputSupport,
};

use super::super::encoding::{base64_encode, omitted_file_notice, omitted_image_notice};
use super::super::errors::{require_declared_structured_output, require_generation, unsupported};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

pub(super) const GOOGLE_MAX_STOP_SEQUENCES: usize = 5;

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct GoogleSettings {
    pub(super) cached_content: Option<String>,
    pub(super) thinking_budget: Option<i64>,
    pub(super) include_thoughts: Option<bool>,
}

pub(super) fn prepare(
    endpoint: &str,
    capabilities: &RouteCapabilities,
    generation_support: &GenerationSupport,
    settings: &GoogleSettings,
    input: &ModelRequestInput,
) -> Result<PreparedHttpRequest, ModelFailure> {
    require_generation(
        input.generation.temperature.is_some(),
        generation_support.temperature,
        "temperature",
    )?;
    require_generation(
        input.generation.top_p.is_some(),
        generation_support.top_p,
        "top_p",
    )?;
    require_generation(
        input.generation.max_output_tokens.is_some(),
        generation_support.max_output_tokens,
        "max_output_tokens",
    )?;
    require_generation(
        !input.generation.stop_sequences.is_empty(),
        generation_support.stop_sequences,
        "stop_sequences",
    )?;
    if input.generation.stop_sequences.len() > GOOGLE_MAX_STOP_SEQUENCES {
        return Err(unsupported(
            "stop_sequences",
            "gemini accepts at most five stop sequences",
        ));
    }
    if input.generation.parallel_tool_calls.is_some() {
        return Err(unsupported(
            "parallel_tool_calls",
            "gemini selects the function calling mode internally",
        ));
    }
    if input.generation.service_tier.is_some() {
        return Err(unsupported(
            "service_tier",
            "gemini has no service tier field",
        ));
    }
    if input.generation.summary.is_some() {
        return Err(unsupported(
            "reasoning_summary",
            "gemini reports thought text only",
        ));
    }
    if input.generation.verbosity.is_some() {
        return Err(unsupported(
            "text_verbosity",
            "gemini has no verbosity field",
        ));
    }
    if input.cache.retention.is_some() {
        return Err(unsupported(
            "prompt_cache_retention",
            "gemini caches implicitly",
        ));
    }
    if !input.tools.is_empty() && !capabilities.tools {
        return Err(unsupported("tools", "capability disabled"));
    }

    let mut system = String::new();
    for segment in &input.segments {
        if matches!(
            segment.kind,
            ControlSegmentKind::System | ControlSegmentKind::Developer
        ) {
            if !system.is_empty() {
                system.push_str("\n\n");
            }
            system.push_str(&segment.text);
        }
    }

    let mut contents: Vec<GoogleContent> = Vec::new();
    let mut message_groups: Vec<Vec<usize>> = Vec::new();
    let mut last_was_tool = false;
    let mut tool_names = BTreeMap::new();
    for (index, message) in input.messages.iter().enumerate() {
        if message.role == MessageRole::Assistant {
            tool_names.clear();
        }
        let mut tool_signatures: BTreeMap<String, String> = BTreeMap::new();
        let mut part_replays: Vec<(usize, Value)> = Vec::new();
        for (part_index, part) in message.content.iter().enumerate() {
            if let ContentPart::Reasoning {
                replay: Some(replay),
                ..
            } = part
                && accepts_replay(replay)
            {
                if let Some((id, signature)) = google_replay_signature(replay) {
                    tool_signatures.insert(id, signature);
                }
                if let Some(raw) = google_replay_part(replay) {
                    part_replays.push((part_index, raw));
                }
            }
        }
        let mut used_replays = vec![false; part_replays.len()];

        let role = match message.role {
            MessageRole::Assistant => "model",
            MessageRole::User | MessageRole::Tool => "user",
        };
        let mut parts = Vec::new();
        for (part_index, part) in message.content.iter().enumerate() {
            match part {
                ContentPart::MessageBoundary { .. } => {}
                ContentPart::Text(text) => {
                    if text.is_empty() {
                        continue;
                    }
                    match take_text_replay(&part_replays, &mut used_replays, text) {
                        Some(raw) => parts.push(raw),
                        None => parts.push(serde_json::json!({ "text": text })),
                    }
                }
                ContentPart::Image { media_type, data } => {
                    if capabilities.input_images {
                        parts.push(serde_json::json!({
                            "inlineData": {
                                "mimeType": media_type,
                                "data": base64_encode(data),
                            }
                        }));
                    } else {
                        parts.push(serde_json::json!({
                            "text": omitted_image_notice(media_type),
                        }));
                    }
                }
                ContentPart::File {
                    filename,
                    media_type,
                    data,
                } => {
                    if media_type == "application/pdf" && capabilities.input_pdf {
                        parts.push(serde_json::json!({
                            "inlineData": {
                                "mimeType": media_type,
                                "data": base64_encode(data),
                            }
                        }));
                    } else {
                        parts.push(serde_json::json!({
                            "text": omitted_file_notice(filename, media_type),
                        }));
                    }
                }
                ContentPart::ToolCall {
                    id,
                    name,
                    arguments,
                } => {
                    tool_names.insert(id.clone(), name.clone());
                    let mut function_call = serde_json::json!({
                        "name": name,
                        "args": arguments,
                    });
                    if !id.starts_with("google-call-") {
                        function_call["id"] = Value::String(id.clone());
                    }
                    let mut call = serde_json::json!({
                        "functionCall": function_call,
                    });
                    if let Some(signature) = tool_signatures.get(id) {
                        call["thoughtSignature"] = Value::String(signature.clone());
                    }
                    parts.push(call);
                }
                ContentPart::ToolResult { id, content } => {
                    let name = tool_names.get(id).ok_or_else(|| {
                        unsupported(
                            "tool_result",
                            "gemini needs the function name carried by its call",
                        )
                    })?;
                    let mut text_parts: Vec<String> = Vec::new();
                    let mut media_parts = Vec::new();
                    for part in content {
                        match part {
                            ContentPart::Text(text) => text_parts.push(text.clone()),
                            ContentPart::Image { media_type, data } => {
                                if capabilities.input_images {
                                    media_parts.push(serde_json::json!({
                                        "inlineData": {
                                            "mimeType": media_type,
                                            "data": base64_encode(data),
                                        }
                                    }));
                                } else {
                                    text_parts.push(omitted_image_notice(media_type));
                                }
                            }
                            ContentPart::File {
                                filename,
                                media_type,
                                data,
                            } => {
                                if media_type == "application/pdf" && capabilities.input_pdf {
                                    media_parts.push(serde_json::json!({
                                        "inlineData": {
                                            "mimeType": media_type,
                                            "data": base64_encode(data),
                                        }
                                    }));
                                } else {
                                    text_parts.push(omitted_file_notice(filename, media_type));
                                }
                            }
                            _ => {}
                        }
                    }
                    let mut function_response = serde_json::json!({
                        "name": name,
                        "response": { "content": text_parts.join("\n") },
                    });
                    if !media_parts.is_empty() {
                        function_response["parts"] = Value::Array(media_parts);
                    }
                    if !id.starts_with("google-call-") {
                        function_response["id"] = Value::String(id.clone());
                    }
                    parts.push(serde_json::json!({
                        "functionResponse": function_response,
                    }));
                }
                ContentPart::Reasoning { .. } => {
                    let Some(position) = part_replays
                        .iter()
                        .position(|(index, _)| *index == part_index)
                    else {
                        continue;
                    };
                    if used_replays[position] {
                        continue;
                    }
                    used_replays[position] = true;
                    parts.push(part_replays[position].1.clone());
                }
            }
        }
        if parts.is_empty() {
            continue;
        }
        if message.role == MessageRole::Tool
            && last_was_tool
            && let Some(last) = contents.last_mut()
        {
            last.parts.extend(parts);
            if let Some(group) = message_groups.last_mut() {
                group.push(index);
            }
        } else {
            last_was_tool = message.role == MessageRole::Tool;
            message_groups.push(vec![index]);
            contents.push(GoogleContent {
                role: role.to_string(),
                parts,
            });
        }
    }

    let mut generation_config = GoogleGenerationConfig {
        max_output_tokens: input.generation.max_output_tokens,
        temperature: input.generation.temperature,
        top_p: input.generation.top_p,
        stop_sequences: input.generation.stop_sequences.clone(),
        thinking_config: None,
        response_mime_type: None,
        response_format: None,
    };
    match input.generation.structured_output.as_ref() {
        None => {}
        Some(StructuredOutput::JsonObject) => {
            require_declared_structured_output(
                StructuredOutputSupport::JsonObject,
                generation_support.structured_output,
            )?;
            generation_config.response_mime_type = Some("application/json".into());
        }
        Some(StructuredOutput::JsonSchema(schema)) => {
            require_declared_structured_output(
                StructuredOutputSupport::JsonSchema,
                generation_support.structured_output,
            )?;
            generation_config.response_mime_type = Some("application/json".into());
            generation_config.response_format = Some(GoogleResponseFormat {
                text: GoogleTextResponseFormat {
                    mime_type: "APPLICATION_JSON",
                    schema: schema.schema.clone(),
                },
            });
        }
    }
    if settings.thinking_budget.is_some() && input.generation.reasoning.effort.is_some() {
        return Err(
            ModelFailure::new(FailurePhase::Prepare, FailureKind::InvalidRequest)
                .with_code("conflicting_reasoning_settings")
                .with_detail("gemini rejects thinking_budget together with reasoning effort"),
        );
    }
    let thinking_level = if settings.thinking_budget.is_some() {
        None
    } else {
        input
            .generation
            .reasoning
            .effort
            .as_ref()
            .map(google_thinking_level)
            .transpose()?
    };
    if thinking_level.is_some()
        || settings.thinking_budget.is_some()
        || settings.include_thoughts.is_some()
        || input.generation.reasoning.enabled
    {
        if !capabilities.reasoning {
            return Err(unsupported("reasoning", "capability disabled"));
        }
        generation_config.thinking_config = Some(GoogleThinkingConfig {
            thinking_level,
            thinking_budget: settings.thinking_budget,
            include_thoughts: settings.include_thoughts.unwrap_or(true),
        });
    }
    let generation_config = (generation_config.max_output_tokens.is_some()
        || generation_config.temperature.is_some()
        || generation_config.top_p.is_some()
        || !generation_config.stop_sequences.is_empty()
        || generation_config.thinking_config.is_some()
        || generation_config.response_mime_type.is_some())
    .then_some(generation_config);

    let tools = (!input.tools.is_empty()).then(|| {
        vec![GoogleTool {
            function_declarations: input
                .tools
                .iter()
                .map(|tool| GoogleFunctionDeclaration {
                    name: tool.name.clone(),
                    description: tool.description.clone(),
                    parameters_json_schema: (!tool.parameters.is_null())
                        .then(|| tool.parameters.clone()),
                })
                .collect(),
        }]
    });
    let tool_config = tools.as_ref().map(|_| GoogleToolConfig {
        function_calling_config: GoogleFunctionCallingConfig { mode: "AUTO" },
    });

    let request = GoogleRequest {
        contents,
        system_instruction: (!system.is_empty()).then(|| GoogleContent {
            role: String::new(),
            parts: vec![serde_json::json!({ "text": system })],
        }),
        tools: tools.unwrap_or_default(),
        tool_config,
        generation_config,
        cached_content: settings.cached_content.clone(),
    };
    let body = serde_json::to_vec(&request).map_err(|error| {
        ModelFailure::new(FailurePhase::Prepare, FailureKind::Internal)
            .with_detail(error.to_string())
    })?;
    let model = input.control.model.trim_start_matches("models/");
    let (method, accept, response_mode) = if input.control.stream {
        (
            ":streamGenerateContent?alt=sse",
            "text/event-stream",
            ResponseMode::Sse,
        )
    } else {
        (":generateContent", "application/json", ResponseMode::Json)
    };
    let mut headers = BTreeMap::new();
    headers.insert("accept".into(), accept.into());
    headers.insert("content-type".into(), "application/json".into());
    let url = format!("{}/{model}{method}", endpoint.trim_end_matches('/'));
    let mut prompt_unit_origins = Vec::new();
    if !system.is_empty() {
        prompt_unit_origins.push(
            input
                .segments
                .iter()
                .zip(input.segment_origins.iter())
                .filter(|(segment, _)| {
                    matches!(
                        segment.kind,
                        ControlSegmentKind::System | ControlSegmentKind::Developer
                    )
                })
                .map(|(_, origin)| origin.clone())
                .collect(),
        );
    }
    prompt_unit_origins.extend(message_groups.iter().map(|group| {
        group
            .iter()
            .filter_map(|index| input.message_origins.get(*index))
            .cloned()
            .collect()
    }));
    Ok(PreparedHttpRequest {
        method: crate::model_runtime::HttpMethod::Post,
        url,
        protocol_headers: headers,
        body,
        prompt_unit_origins,
        response_mode,
    })
}

fn take_text_replay(replays: &[(usize, Value)], used: &mut [bool], text: &str) -> Option<Value> {
    for (position, (_, part)) in replays.iter().enumerate() {
        if used[position] || part.get("thought").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        if part.get("text").and_then(Value::as_str) == Some(text) {
            used[position] = true;
            return Some(part.clone());
        }
    }
    None
}

pub(super) fn accepts_replay(replay: &OpaqueReplayState) -> bool {
    replay.namespace == "google.thought_signature"
        && replay.version == 1
        && replay.producer.scope == ReplayScope::Protocol
        && replay.producer.protocol_id.as_str() == "google"
        && replay.producer.profile_identity.is_none()
        && replay.producer.route_identity.is_none()
}

pub(super) fn google_tool_replay_state(tool_call_id: &str, signature: &str) -> OpaqueReplayState {
    OpaqueReplayState {
        namespace: "google.thought_signature".into(),
        version: 1,
        producer: ReplayProducer {
            scope: ReplayScope::Protocol,
            protocol_id: ProtocolId::new("google").expect("built-in protocol id"),
            profile_identity: None,
            route_identity: None,
        },
        payload: serde_json::json!({
            "tool_call_id": tool_call_id,
            "signature": signature,
        }),
    }
}

pub(super) fn google_part_replay_state(part: Value) -> OpaqueReplayState {
    OpaqueReplayState {
        namespace: "google.thought_signature".into(),
        version: 1,
        producer: ReplayProducer {
            scope: ReplayScope::Protocol,
            protocol_id: ProtocolId::new("google").expect("built-in protocol id"),
            profile_identity: None,
            route_identity: None,
        },
        payload: serde_json::json!({ "part": part }),
    }
}

pub(super) fn google_replay_signature(replay: &OpaqueReplayState) -> Option<(String, String)> {
    let id = replay.payload.get("tool_call_id")?.as_str()?.to_owned();
    let signature = replay.payload.get("signature")?.as_str()?.to_owned();
    (!id.is_empty() && !signature.is_empty()).then_some((id, signature))
}

pub(super) fn google_replay_part(replay: &OpaqueReplayState) -> Option<Value> {
    let part = replay.payload.get("part")?;
    part.as_object().map(|_| part.clone())
}

pub(super) fn google_thinking_level(
    effort: &crate::model_runtime::ReasoningEffort,
) -> Result<String, ModelFailure> {
    let level = match effort {
        crate::model_runtime::ReasoningEffort::Minimal => "MINIMAL",
        crate::model_runtime::ReasoningEffort::Low => "LOW",
        crate::model_runtime::ReasoningEffort::Medium => "MEDIUM",
        crate::model_runtime::ReasoningEffort::High => "HIGH",
        crate::model_runtime::ReasoningEffort::Xhigh => "XHIGH",
        crate::model_runtime::ReasoningEffort::None => {
            return Err(unsupported(
                "reasoning_effort",
                "gemini has no level that disables thinking",
            ));
        }
        crate::model_runtime::ReasoningEffort::Max
        | crate::model_runtime::ReasoningEffort::Custom(_) => {
            let custom = match effort {
                crate::model_runtime::ReasoningEffort::Custom(value) => {
                    value.trim().to_ascii_uppercase()
                }
                _ => {
                    return Err(unsupported(
                        "reasoning_effort",
                        "gemini supports minimal, low, medium, high, and xhigh",
                    ));
                }
            };
            match custom.as_str() {
                "MINIMAL" | "LOW" | "MEDIUM" | "HIGH" | "XHIGH" => return Ok(custom),
                _ => {
                    return Err(unsupported(
                        "reasoning_effort",
                        "gemini supports minimal, low, medium, high, and xhigh",
                    ));
                }
            }
        }
    };
    Ok(level.to_string())
}

#[derive(Debug, Serialize)]
pub(super) struct GoogleRequest {
    pub(super) contents: Vec<GoogleContent>,
    #[serde(rename = "systemInstruction", skip_serializing_if = "Option::is_none")]
    pub(super) system_instruction: Option<GoogleContent>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) tools: Vec<GoogleTool>,
    #[serde(rename = "toolConfig", skip_serializing_if = "Option::is_none")]
    pub(super) tool_config: Option<GoogleToolConfig>,
    #[serde(rename = "generationConfig", skip_serializing_if = "Option::is_none")]
    pub(super) generation_config: Option<GoogleGenerationConfig>,
    #[serde(rename = "cachedContent", skip_serializing_if = "Option::is_none")]
    pub(super) cached_content: Option<String>,
}

#[derive(Debug, Serialize)]
pub(super) struct GoogleContent {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub(super) role: String,
    pub(super) parts: Vec<Value>,
}

#[derive(Debug, Serialize)]
pub(super) struct GoogleTool {
    #[serde(rename = "functionDeclarations")]
    pub(super) function_declarations: Vec<GoogleFunctionDeclaration>,
}

#[derive(Debug, Serialize)]
pub(super) struct GoogleFunctionDeclaration {
    pub(super) name: String,
    pub(super) description: String,
    #[serde(
        rename = "parametersJsonSchema",
        skip_serializing_if = "Option::is_none"
    )]
    pub(super) parameters_json_schema: Option<Value>,
}

#[derive(Debug, Serialize)]
pub(super) struct GoogleToolConfig {
    #[serde(rename = "functionCallingConfig")]
    pub(super) function_calling_config: GoogleFunctionCallingConfig,
}

#[derive(Debug, Serialize)]
pub(super) struct GoogleFunctionCallingConfig {
    pub(super) mode: &'static str,
}

#[derive(Debug, Serialize)]
pub(super) struct GoogleGenerationConfig {
    #[serde(rename = "maxOutputTokens", skip_serializing_if = "Option::is_none")]
    pub(super) max_output_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) temperature: Option<f32>,
    #[serde(rename = "topP", skip_serializing_if = "Option::is_none")]
    pub(super) top_p: Option<f32>,
    #[serde(rename = "stopSequences", skip_serializing_if = "Vec::is_empty")]
    pub(super) stop_sequences: Vec<String>,
    #[serde(rename = "thinkingConfig", skip_serializing_if = "Option::is_none")]
    pub(super) thinking_config: Option<GoogleThinkingConfig>,
    #[serde(rename = "responseMimeType", skip_serializing_if = "Option::is_none")]
    pub(super) response_mime_type: Option<String>,
    #[serde(rename = "responseFormat", skip_serializing_if = "Option::is_none")]
    pub(super) response_format: Option<GoogleResponseFormat>,
}

#[derive(Debug, Serialize)]
pub(super) struct GoogleResponseFormat {
    pub(super) text: GoogleTextResponseFormat,
}

#[derive(Debug, Serialize)]
pub(super) struct GoogleTextResponseFormat {
    #[serde(rename = "mimeType")]
    pub(super) mime_type: &'static str,
    pub(super) schema: Value,
}

#[derive(Debug, Serialize)]
pub(super) struct GoogleThinkingConfig {
    #[serde(rename = "thinkingLevel", skip_serializing_if = "Option::is_none")]
    pub(super) thinking_level: Option<String>,
    #[serde(rename = "thinkingBudget", skip_serializing_if = "Option::is_none")]
    pub(super) thinking_budget: Option<i64>,
    #[serde(rename = "includeThoughts")]
    pub(super) include_thoughts: bool,
}
