use crate::model_runtime::{
    BindingFlavor, BindingIdentity, ContentPart, ControlSegment, ControlSegmentKind, FailureKind,
    GenerationSettings, MessageRole, ModelEvent, ModelMessage, ModelRequestInput, ProtocolAdapter,
    ProtocolBindInput, ProtocolId, ReasoningIntent, ReasoningSummary, ResponseMode, RetryHint,
    TerminalStatus, ToolDefinition,
};

use serde_json::Value;

use super::super::tests::{all_support, google_binding};
use super::binding::*;
use super::decoder::*;
use super::request::*;

fn google_input() -> ModelRequestInput {
    let mut input = ModelRequestInput::new(
        "gemini-4-neon",
        vec![ModelMessage {
            role: MessageRole::User,
            content: vec![ContentPart::Text("hi".into())],
        }],
    );
    input.segments = vec![ControlSegment {
        kind: ControlSegmentKind::System,
        text: "sys".into(),
    }];
    input.segment_origins = vec!["system".into()];
    input.message_origins = vec!["user".into()];
    input
}

fn google_stream(data: &str) -> Vec<u8> {
    format!("data: {data}\n\n").into_bytes()
}

fn google_binding_with(
    capabilities: crate::model_runtime::RouteCapabilities,
    generation: crate::model_runtime::GenerationSupport,
) -> std::sync::Arc<dyn crate::model_runtime::ProtocolBinding> {
    GoogleAdapter::new()
        .bind(ProtocolBindInput::new(
            BindingIdentity::new(
                ProtocolId::new("google").unwrap(),
                crate::model_runtime::ProfileIdentity::new("google-profile").unwrap(),
                crate::model_runtime::RouteIdentity::new("route").unwrap(),
            ),
            "https://gemini.test",
            BindingFlavor::new("standard").unwrap(),
            crate::model_runtime::ProfileSettings::default(),
            crate::model_runtime::ProtocolSettings::default(),
            capabilities,
            generation,
        ))
        .unwrap()
}

fn tool_image_input() -> ModelRequestInput {
    let mut input = google_input();
    input.messages.push(ModelMessage {
        role: MessageRole::Assistant,
        content: vec![ContentPart::ToolCall {
            id: "srv-call-1".into(),
            name: "fs__read".into(),
            arguments: serde_json::json!({"path": "/tmp/x"}),
        }],
    });
    input.messages.push(ModelMessage {
        role: MessageRole::Tool,
        content: vec![ContentPart::ToolResult {
            id: "srv-call-1".into(),
            content: vec![
                ContentPart::Text("see image".into()),
                ContentPart::Image {
                    media_type: "image/png".into(),
                    data: vec![1, 2, 3],
                },
            ],
        }],
    });
    input
        .message_origins
        .extend(["assistant".into(), "tool".into()]);
    input
}

fn assistant_message(events: &[ModelEvent]) -> ModelMessage {
    let mut content = Vec::new();
    for event in events {
        match event {
            ModelEvent::TextDelta { text } => content.push(ContentPart::Text(text.clone())),
            ModelEvent::ReasoningDone {
                item_id,
                text,
                replay,
            } => content.push(ContentPart::Reasoning {
                item_id: item_id.clone(),
                text: text.clone(),
                replay: replay.clone(),
            }),
            _ => {}
        }
    }
    ModelMessage {
        role: MessageRole::Assistant,
        content,
    }
}

#[test]
fn google_adapter_prepares_streaming_generate_content_request() {
    let binding = google_binding();
    let mut input = google_input();
    input.tools = vec![ToolDefinition::new(
        "fs__read",
        "read a file",
        serde_json::json!({"type": "object", "properties": {"path": {"type": "string"}}}),
    )];
    input.generation = GenerationSettings {
        temperature: Some(0.2),
        max_output_tokens: Some(4096),
        reasoning: ReasoningIntent {
            enabled: true,
            effort: Some(crate::model_runtime::ReasoningEffort::High),
        },
        ..GenerationSettings::default()
    };

    let request = binding.prepare_request(&input).unwrap();
    assert_eq!(request.response_mode, ResponseMode::Sse);
    assert!(request.url.contains(":streamGenerateContent?alt=sse"));
    assert_eq!(
        request.protocol_headers.get("accept").map(String::as_str),
        Some("text/event-stream")
    );
    assert_eq!(
        request
            .protocol_headers
            .get("content-type")
            .map(String::as_str),
        Some("application/json")
    );
    let body: Value = serde_json::from_slice(&request.body).unwrap();
    assert_eq!(body["systemInstruction"]["parts"][0]["text"], "sys");
    assert!(body["systemInstruction"].get("role").is_none());
    assert_eq!(body["contents"][0]["role"], "user");
    assert_eq!(body["contents"][0]["parts"][0]["text"], "hi");
    assert_eq!(
        body["tools"][0]["functionDeclarations"][0]["name"],
        "fs__read"
    );
    assert_eq!(
        body["tools"][0]["functionDeclarations"][0]["parametersJsonSchema"]["type"],
        "object"
    );
    assert_eq!(body["toolConfig"]["functionCallingConfig"]["mode"], "AUTO");
    assert_eq!(body["generationConfig"]["maxOutputTokens"], 4096);
    assert_eq!(
        body["generationConfig"]["thinkingConfig"]["thinkingLevel"],
        "HIGH"
    );
    assert_eq!(
        body["generationConfig"]["thinkingConfig"]["includeThoughts"],
        true
    );

    let inspection = binding.inspect_prepared_request(&request, None).unwrap();
    assert_eq!(inspection.prompt_units.len(), 2);
    assert!(!inspection.cache.hint_serialized);
}

#[test]
fn google_adapter_prepares_non_streaming_generate_content_request() {
    let binding = google_binding();
    let mut input = google_input();
    input.control.stream = false;

    let request = binding.prepare_request(&input).unwrap();
    assert_eq!(request.response_mode, ResponseMode::Json);
    assert!(request.url.ends_with(":generateContent"));
    assert!(!request.url.contains("alt=sse"));
    assert_eq!(
        request.protocol_headers.get("accept").map(String::as_str),
        Some("application/json")
    );
}

#[test]
fn google_adapter_decodes_complete_json_response() {
    let binding = google_binding();
    let mut input = google_input();
    input.control.stream = false;
    let request = binding.prepare_request(&input).unwrap();

    let mut decoder = binding.new_decoder(request.response_mode);
    assert!(
        decoder
            .push(
                &serde_json::to_vec(&serde_json::json!({
                    "candidates": [{
                        "content": {"role": "model", "parts": [{"text": "hello"}]},
                        "finishReason": "STOP"
                    }],
                    "usageMetadata": {
                        "promptTokenCount": 4,
                        "candidatesTokenCount": 2,
                        "totalTokenCount": 6
                    }
                }))
                .unwrap()
            )
            .unwrap()
            .is_empty()
    );
    let events = decoder.finish().unwrap();
    assert!(matches!(&events[0], ModelEvent::TextDelta { text } if text == "hello"));
    assert!(matches!(
        &events[1],
        ModelEvent::Usage {
            input_tokens: 4,
            output_tokens: 2,
            total_tokens: 6,
            ..
        }
    ));
    assert!(matches!(
        &events[2],
        ModelEvent::Terminal {
            status: TerminalStatus::Completed
        }
    ));
    assert_eq!(events.len(), 3);
}

#[test]
fn google_adapter_decodes_json_content_filter_without_finish_reason() {
    let binding = google_binding();
    let mut decoder = binding.new_decoder(ResponseMode::Json);
    decoder
        .push(
            &serde_json::to_vec(&serde_json::json!({
                "promptFeedback": {"blockReason": "SAFETY"},
                "candidates": [{"content": {"role": "model", "parts": []}}]
            }))
            .unwrap(),
        )
        .unwrap();
    let events = decoder.finish().unwrap();
    assert!(matches!(
        events.last(),
        Some(ModelEvent::Terminal {
            status: TerminalStatus::ContentFilter
        })
    ));
}

#[test]
fn google_adapter_surfaces_typed_optional_settings() {
    let (capabilities, generation) = all_support();
    let settings = crate::model_runtime::ProtocolSettings::new(
        toml::from_str::<toml::Value>(
            "cached_content = \"cachedContents/abc\"\nthinking_budget = 512\ninclude_thoughts = false",
        )
        .unwrap(),
    );
    let binding = GoogleAdapter::new()
        .bind(ProtocolBindInput::new(
            BindingIdentity::new(
                ProtocolId::new("google").unwrap(),
                crate::model_runtime::ProfileIdentity::new("google-profile").unwrap(),
                crate::model_runtime::RouteIdentity::new("route").unwrap(),
            ),
            "https://gemini.test",
            BindingFlavor::new("standard").unwrap(),
            crate::model_runtime::ProfileSettings::default(),
            settings,
            capabilities,
            generation,
        ))
        .unwrap();
    let mut input = google_input();
    input.generation.reasoning = ReasoningIntent {
        enabled: true,
        effort: None,
    };
    let request = binding.prepare_request(&input).unwrap();
    let body: Value = serde_json::from_slice(&request.body).unwrap();
    assert_eq!(body["cachedContent"], "cachedContents/abc");
    assert_eq!(
        body["generationConfig"]["thinkingConfig"]["thinkingBudget"],
        512
    );
    assert_eq!(
        body["generationConfig"]["thinkingConfig"]["includeThoughts"],
        false
    );
    assert!(
        body["generationConfig"]["thinkingConfig"]
            .get("thinkingLevel")
            .is_none()
    );
    assert!(
        binding
            .default_reasoning_efforts("gemini-4-neon")
            .is_empty()
    );

    input.generation.reasoning.effort = Some(crate::model_runtime::ReasoningEffort::High);
    let failure = binding.prepare_request(&input).unwrap_err();
    assert_eq!(
        failure.code.as_deref(),
        Some("conflicting_reasoning_settings")
    );

    assert_eq!(
        google_binding().default_reasoning_efforts("gemini-4-hydrogen"),
        &["low", "medium", "high", "xhigh"]
    );
    assert!(
        google_binding()
            .default_reasoning_efforts("gemini-2.5-pro")
            .is_empty()
    );
}

#[test]
fn google_request_maps_tool_names_and_replays_thought_signature() {
    let binding = google_binding();
    let mut input = google_input();
    input.messages.push(ModelMessage {
        role: MessageRole::Assistant,
        content: vec![
            ContentPart::Reasoning {
                item_id: "google-thought-1".into(),
                text: String::new(),
                replay: Some(google_tool_replay_state("google-call-1", "SIG")),
            },
            ContentPart::ToolCall {
                id: "google-call-1".into(),
                name: "fs__read".into(),
                arguments: serde_json::json!({"path": "/tmp/x"}),
            },
            ContentPart::Text("after call".into()),
        ],
    });
    input.messages.push(ModelMessage {
        role: MessageRole::Tool,
        content: vec![ContentPart::ToolResult {
            id: "google-call-1".into(),
            content: vec![ContentPart::Text("body".into())],
        }],
    });
    input.message_origins.push("assistant".into());
    input.message_origins.push("tool".into());

    let request = binding.prepare_request(&input).unwrap();
    let body: Value = serde_json::from_slice(&request.body).unwrap();
    assert_eq!(body["contents"][1]["role"], "model");
    assert_eq!(
        body["contents"][1]["parts"][0]["functionCall"]["name"],
        "fs__read"
    );
    assert_eq!(body["contents"][1]["parts"][0]["thoughtSignature"], "SIG");
    assert_eq!(body["contents"][1]["parts"][1]["text"], "after call");
    assert_eq!(body["contents"][2]["role"], "user");
    assert_eq!(
        body["contents"][2]["parts"][0]["functionResponse"]["name"],
        "fs__read"
    );
    assert_eq!(
        body["contents"][2]["parts"][0]["functionResponse"]["response"]["content"],
        "body"
    );
}

#[test]
fn google_request_encodes_tool_result_images_only_when_supported() {
    let (mut capabilities, generation) = all_support();
    capabilities.tool_result_images = true;
    let binding = google_binding_with(capabilities, generation.clone());
    let request = binding.prepare_request(&tool_image_input()).unwrap();
    let body: Value = serde_json::from_slice(&request.body).unwrap();
    let response = &body["contents"][2]["parts"][0]["functionResponse"];
    assert_eq!(response["name"], "fs__read");
    assert_eq!(response["id"], "srv-call-1");
    assert_eq!(response["response"]["content"], "see image");
    assert_eq!(response["parts"][0]["inlineData"]["mimeType"], "image/png");
    assert_eq!(response["parts"][0]["inlineData"]["data"], "AQID");

    let (mut capabilities, generation) = all_support();
    capabilities.tool_result_images = false;
    let binding = google_binding_with(capabilities, generation);
    let request = binding.prepare_request(&tool_image_input()).unwrap();
    let body: Value = serde_json::from_slice(&request.body).unwrap();
    let response = &body["contents"][2]["parts"][0]["functionResponse"];
    assert_eq!(response["response"]["content"], "see image");
    assert!(response.get("parts").is_none());
}

#[test]
fn google_adapter_rejects_fields_it_cannot_encode() {
    let binding = google_binding();
    let mut input = google_input();
    input.generation.parallel_tool_calls = Some(true);
    let failure = binding.prepare_request(&input).unwrap_err();
    assert_eq!(failure.code.as_deref(), Some("unsupported_request_field"));

    let binding = google_binding();
    let mut input = google_input();
    input.generation.summary = Some(ReasoningSummary::Auto);
    assert!(binding.prepare_request(&input).is_err());

    let binding = google_binding();
    let mut input = google_input();
    input.generation.stop_sequences = (0..6).map(|index| index.to_string()).collect();
    assert!(binding.prepare_request(&input).is_err());
}

#[test]
fn google_adapter_requires_standard_flavor_and_empty_settings() {
    let (capabilities, generation) = all_support();
    let flavor_error = GoogleAdapter::new()
        .bind(ProtocolBindInput::new(
            BindingIdentity::new(
                ProtocolId::new("google").unwrap(),
                crate::model_runtime::ProfileIdentity::new("google-profile").unwrap(),
                crate::model_runtime::RouteIdentity::new("route").unwrap(),
            ),
            "https://gemini.test",
            BindingFlavor::new("deepseek").unwrap(),
            crate::model_runtime::ProfileSettings::default(),
            crate::model_runtime::ProtocolSettings::default(),
            capabilities.clone(),
            generation.clone(),
        ))
        .err()
        .expect("non-standard flavor is rejected");
    assert_eq!(
        flavor_error.code.as_deref(),
        Some("unsupported_google_flavor")
    );

    let settings = crate::model_runtime::ProtocolSettings::new(
        toml::from_str::<toml::Value>("unknown = 1").unwrap(),
    );
    let settings_error = GoogleAdapter::new()
        .bind(ProtocolBindInput::new(
            BindingIdentity::new(
                ProtocolId::new("google").unwrap(),
                crate::model_runtime::ProfileIdentity::new("google-profile").unwrap(),
                crate::model_runtime::RouteIdentity::new("route").unwrap(),
            ),
            "https://gemini.test",
            BindingFlavor::new("standard").unwrap(),
            crate::model_runtime::ProfileSettings::default(),
            settings,
            capabilities,
            generation,
        ))
        .err()
        .expect("unknown settings are rejected");
    assert_eq!(
        settings_error.code.as_deref(),
        Some("invalid_google_settings")
    );
}

#[test]
fn google_decoder_streams_thought_text_usage_and_terminal() {
    let binding = google_binding();
    let mut decoder = binding.new_decoder(ResponseMode::Sse);
    let mut events = decoder
        .push(&google_stream(
            &serde_json::json!({
                "candidates": [{"content": {"role": "model", "parts": [{"text": "plan", "thought": true}]}}]
            })
            .to_string(),
        ))
        .unwrap();
    events.extend(
        decoder
            .push(&google_stream(
                &serde_json::json!({
                    "candidates": [{"content": {"role": "model", "parts": [{"text": "hello"}]}}]
                })
                .to_string(),
            ))
            .unwrap(),
    );
    events.extend(
        decoder
            .push(&google_stream(
                &serde_json::json!({
                    "candidates": [{"content": {"role": "model", "parts": []}, "finishReason": "STOP"}],
                    "usageMetadata": {"promptTokenCount": 11, "candidatesTokenCount": 3, "totalTokenCount": 19, "thoughtsTokenCount": 5}
                })
                .to_string(),
            ))
            .unwrap(),
    );
    // A repeated finish reason and trailing usage chunks do not reopen the stream.
    events.extend(
        decoder
            .push(&google_stream(
                &serde_json::json!({
                    "candidates": [{"finishReason": "STOP"}],
                    "usageMetadata": {"promptTokenCount": 11, "candidatesTokenCount": 3, "totalTokenCount": 19, "thoughtsTokenCount": 5}
                })
                .to_string(),
            ))
            .unwrap(),
    );
    events.extend(decoder.finish().unwrap());

    assert!(matches!(
        &events[0],
        ModelEvent::ReasoningStarted { item_id } if item_id == "google-thought-1"
    ));
    assert!(matches!(
        &events[1],
        ModelEvent::ReasoningDelta { text, .. } if text == "plan"
    ));
    assert!(matches!(
        &events[2],
        ModelEvent::ReasoningDone { text, replay: None, .. } if text == "plan"
    ));
    assert!(matches!(&events[3], ModelEvent::TextDelta { text } if text == "hello"));
    assert!(matches!(
        &events[4],
        ModelEvent::Usage {
            input_tokens: 11,
            output_tokens: 3,
            total_tokens: 19,
            reasoning_tokens: Some(5),
            cached_input_tokens: None,
        }
    ));
    assert!(matches!(
        &events[5],
        ModelEvent::Terminal {
            status: TerminalStatus::Completed
        }
    ));
    assert_eq!(events.len(), 6);
}

#[test]
fn google_decoder_binds_thought_signature_to_the_function_call() {
    let binding = google_binding();
    let mut decoder = binding.new_decoder(ResponseMode::Sse);
    let mut events = decoder
        .push(&google_stream(
            &serde_json::json!({
                "candidates": [{"content": {"role": "model", "parts": [
                    {"text": "look", "thought": true, "thoughtSignature": "SIG"},
                    {"functionCall": {"name": "fs__read", "args": {"path": "/tmp/x"}}}
                ]}}]
            })
            .to_string(),
        ))
        .unwrap();
    events.extend(
        decoder
            .push(&google_stream(
                &serde_json::json!({
                    "candidates": [{"finishReason": "STOP"}],
                    "usageMetadata": {"promptTokenCount": 7, "candidatesTokenCount": 2, "totalTokenCount": 9}
                })
                .to_string(),
            ))
            .unwrap(),
    );
    events.extend(decoder.finish().unwrap());

    let call_id = events
        .iter()
        .find_map(|event| match event {
            ModelEvent::ToolStarted { id, name } if name == "fs__read" => Some(id.clone()),
            _ => None,
        })
        .expect("tool call started");
    assert!(call_id.starts_with("google-call-"));
    let replay = events
        .iter()
        .find_map(|event| match event {
            ModelEvent::ReasoningDone { replay, .. } => replay.clone(),
            _ => None,
        })
        .expect("signature replay is retained");
    assert_eq!(replay.namespace, "google.thought_signature");
    assert_eq!(replay.payload["tool_call_id"], call_id);
    assert_eq!(replay.payload["signature"], "SIG");
    assert!(matches!(
        &events[3],
        ModelEvent::ToolStarted { id, name } if id == &call_id && name == "fs__read"
    ));
    assert!(matches!(
        &events[4],
        ModelEvent::ToolArgumentsDelta { id, delta }
            if id == &call_id && delta == "{\"path\":\"/tmp/x\"}"
    ));
    assert!(matches!(
        &events[5],
        ModelEvent::ToolDone { id, name, arguments }
            if id == &call_id && name == "fs__read" && arguments["path"] == "/tmp/x"
    ));
    assert!(matches!(
        &events[7],
        ModelEvent::Terminal {
            status: TerminalStatus::ToolUse
        }
    ));
}

#[test]
fn google_decoder_preserves_thought_signature_on_call_and_empty_text() {
    let binding = google_binding();
    let mut decoder = binding.new_decoder(ResponseMode::Sse);
    let mut events = decoder
        .push(&google_stream(
            &serde_json::json!({
                "candidates": [{"content": {"role": "model", "parts": [
                    {"functionCall": {"name": "fs__read", "args": {"path": "/a"}}, "thoughtSignature": "CALL_SIG"},
                    {"functionCall": {"name": "fs__list", "args": {"path": "/b"}}},
                    {"text": "", "thoughtSignature": "TAIL_SIG"}
                ]}}]
            })
            .to_string(),
        ))
        .unwrap();
    events.extend(
        decoder
            .push(&google_stream(
                &serde_json::json!({
                    "candidates": [{"finishReason": "STOP"}]
                })
                .to_string(),
            ))
            .unwrap(),
    );
    events.extend(decoder.finish().unwrap());

    let call_ids: Vec<String> = events
        .iter()
        .filter_map(|event| match event {
            ModelEvent::ToolStarted { id, .. } => Some(id.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(call_ids.len(), 2);
    assert_ne!(call_ids[0], call_ids[1]);

    let replays: Vec<(String, String)> = events
        .iter()
        .filter_map(|event| match event {
            ModelEvent::ReasoningDone {
                replay: Some(replay),
                ..
            } => google_replay_signature(replay),
            _ => None,
        })
        .collect();
    assert_eq!(
        replays,
        vec![
            (call_ids[0].clone(), "CALL_SIG".to_string()),
            (call_ids[1].clone(), "TAIL_SIG".to_string()),
        ]
    );
}

#[test]
fn google_decoder_replays_ordered_text_signatures_without_duplicating_text() {
    let binding = google_binding();
    let mut decoder = binding.new_decoder(ResponseMode::Sse);
    let mut events = decoder
        .push(&google_stream(
            &serde_json::json!({
                "candidates": [{"content": {"role": "model", "parts": [
                    {"text": "one", "thoughtSignature": "SIG_ONE"},
                    {"text": "two", "thoughtSignature": "SIG_TWO"}
                ]}, "finishReason": "STOP"}]
            })
            .to_string(),
        ))
        .unwrap();
    events.extend(decoder.finish().unwrap());

    let mut input = google_input();
    input.messages.push(assistant_message(&events));
    input.message_origins.push("assistant".into());

    let request = binding.prepare_request(&input).unwrap();
    let body: Value = serde_json::from_slice(&request.body).unwrap();
    let parts = body["contents"][1]["parts"].as_array().unwrap();
    assert_eq!(parts.len(), 2);
    assert_eq!(parts[0]["text"], "one");
    assert_eq!(parts[0]["thoughtSignature"], "SIG_ONE");
    assert_eq!(parts[1]["text"], "two");
    assert_eq!(parts[1]["thoughtSignature"], "SIG_TWO");
}

#[test]
fn google_decoder_uses_server_call_id_and_unique_synthetic_ids() {
    let binding = google_binding();
    let mut first = binding.new_decoder(ResponseMode::Sse);
    let mut first_events = first
        .push(&google_stream(
            &serde_json::json!({
                "candidates": [{"content": {"role": "model", "parts": [
                    {"functionCall": {"id": "srv-call-42", "name": "fs__read", "args": {"path": "/a"}}},
                    {"functionCall": {"name": "fs__list", "args": {"path": "/b"}}}
                ]}, "finishReason": "STOP"}]
            })
            .to_string(),
        ))
        .unwrap();
    first_events.extend(first.finish().unwrap());

    let first_ids: Vec<String> = first_events
        .iter()
        .filter_map(|event| match event {
            ModelEvent::ToolStarted { id, .. } => Some(id.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(first_ids[0], "srv-call-42");

    let mut second = binding.new_decoder(ResponseMode::Sse);
    let mut second_events = second
        .push(&google_stream(
            &serde_json::json!({
                "candidates": [{"content": {"role": "model", "parts": [
                    {"functionCall": {"name": "fs__list", "args": {"path": "/c"}}}
                ]}, "finishReason": "STOP"}]
            })
            .to_string(),
        ))
        .unwrap();
    second_events.extend(second.finish().unwrap());
    let second_id = second_events
        .iter()
        .find_map(|event| match event {
            ModelEvent::ToolStarted { id, .. } => Some(id.clone()),
            _ => None,
        })
        .unwrap();
    assert_ne!(first_ids[1], second_id);
}

#[test]
fn google_request_merges_parallel_tool_results_and_isolates_turn_ids() {
    let binding = google_binding();
    let mut input = google_input();
    input.messages.push(ModelMessage {
        role: MessageRole::Assistant,
        content: vec![
            ContentPart::Reasoning {
                item_id: "t1".into(),
                text: String::new(),
                replay: Some(google_tool_replay_state("google-call-1", "SIG_A")),
            },
            ContentPart::ToolCall {
                id: "google-call-1".into(),
                name: "fs__read".into(),
                arguments: serde_json::json!({"path": "/a"}),
            },
            ContentPart::ToolCall {
                id: "srv-2".into(),
                name: "fs__list".into(),
                arguments: serde_json::json!({"path": "/b"}),
            },
        ],
    });
    input.messages.push(ModelMessage {
        role: MessageRole::Tool,
        content: vec![ContentPart::ToolResult {
            id: "google-call-1".into(),
            content: vec![ContentPart::Text("body-a".into())],
        }],
    });
    input.messages.push(ModelMessage {
        role: MessageRole::Tool,
        content: vec![ContentPart::ToolResult {
            id: "srv-2".into(),
            content: vec![ContentPart::Text("body-b".into())],
        }],
    });
    input.messages.push(ModelMessage {
        role: MessageRole::Assistant,
        content: vec![
            ContentPart::Reasoning {
                item_id: "t2".into(),
                text: String::new(),
                replay: Some(google_tool_replay_state("google-call-1", "SIG_B")),
            },
            ContentPart::ToolCall {
                id: "google-call-1".into(),
                name: "search__rg".into(),
                arguments: serde_json::json!({"pattern": "x"}),
            },
        ],
    });
    input.messages.push(ModelMessage {
        role: MessageRole::Tool,
        content: vec![ContentPart::ToolResult {
            id: "google-call-1".into(),
            content: vec![ContentPart::Text("body-c".into())],
        }],
    });
    input.message_origins.extend([
        "assistant-1".into(),
        "tool-1a".into(),
        "tool-1b".into(),
        "assistant-2".into(),
        "tool-2".into(),
    ]);

    let request = binding.prepare_request(&input).unwrap();
    let body: Value = serde_json::from_slice(&request.body).unwrap();
    assert_eq!(body["contents"].as_array().unwrap().len(), 5);
    assert_eq!(body["contents"][1]["parts"][0]["thoughtSignature"], "SIG_A");
    assert!(
        body["contents"][1]["parts"][0]["functionCall"]
            .get("id")
            .is_none()
    );
    assert_eq!(
        body["contents"][1]["parts"][1]["functionCall"]["id"],
        "srv-2"
    );
    assert_eq!(body["contents"][2]["role"], "user");
    assert_eq!(body["contents"][2]["parts"].as_array().unwrap().len(), 2);
    assert_eq!(
        body["contents"][2]["parts"][0]["functionResponse"]["name"],
        "fs__read"
    );
    assert_eq!(
        body["contents"][2]["parts"][1]["functionResponse"]["name"],
        "fs__list"
    );
    assert_eq!(
        body["contents"][2]["parts"][1]["functionResponse"]["id"],
        "srv-2"
    );
    assert_eq!(body["contents"][3]["parts"][0]["thoughtSignature"], "SIG_B");
    assert_eq!(
        body["contents"][4]["parts"][0]["functionResponse"]["name"],
        "search__rg"
    );

    let inspection = binding.inspect_prepared_request(&request, None).unwrap();
    assert_eq!(inspection.prompt_units.len(), 6);
}

#[test]
fn google_adapter_decodes_http_errors_and_emits_cache_event() {
    let binding = google_binding();
    let auth_err = binding
        .decode_http_error(
            403,
            br#"{"error":{"code":403,"status":"PERMISSION_DENIED","message":"bad key"}}"#,
            RetryHint::Retryable,
        )
        .unwrap();
    assert_eq!(auth_err.kind, FailureKind::Authentication);
    assert_eq!(auth_err.retry_hint, RetryHint::Never);

    let array_err = binding
        .decode_http_error(
            429,
            br#"[{"error":{"code":429,"status":"RESOURCE_EXHAUSTED","message":"quota"}}]"#,
            RetryHint::Retryable,
        )
        .unwrap();
    assert_eq!(array_err.kind, FailureKind::RateLimited);
    assert_eq!(array_err.retry_hint, RetryHint::Retryable);

    let mut decoder = binding.new_decoder(ResponseMode::Sse);
    let mut events = decoder
        .push(&google_stream(
            &serde_json::json!({
                "candidates": [{"content": {"role": "model", "parts": [{"text": "ok"}]}, "finishReason": "STOP"}],
                "usageMetadata": {
                    "promptTokenCount": 20,
                    "candidatesTokenCount": 5,
                    "totalTokenCount": 25,
                    "cachedContentTokenCount": 12
                }
            })
            .to_string(),
        ))
        .unwrap();
    events.extend(decoder.finish().unwrap());
    assert!(events.iter().any(|event| matches!(
        event,
        ModelEvent::Cache {
            hit: true,
            read_tokens: 12,
            write_tokens: 0
        }
    )));
}

#[test]
fn google_decoder_reports_provider_errors_and_missing_finish() {
    let binding = google_binding();
    for (code, status, expected_retry) in [
        (Some(404), "NOT_FOUND", RetryHint::Never),
        (Some(402), "RESOURCE_EXHAUSTED", RetryHint::Never),
        (Some(429), "RESOURCE_EXHAUSTED", RetryHint::Retryable),
        (Some(503), "UNAVAILABLE", RetryHint::Retryable),
        (Some(408), "DEADLINE_EXCEEDED", RetryHint::Retryable),
        (Some(400), "INTERNAL", RetryHint::Never),
        (None, "NOT_FOUND", RetryHint::Never),
        (None, "UNAVAILABLE", RetryHint::Retryable),
        (None, "INTERNAL", RetryHint::Retryable),
        (None, "DEADLINE_EXCEEDED", RetryHint::Retryable),
        (None, "RESOURCE_EXHAUSTED", RetryHint::Retryable),
    ] {
        let mut decoder = binding.new_decoder(ResponseMode::Sse);
        let events = decoder
            .push(&google_stream(
                &serde_json::json!({
                    "error": {
                        "code": code,
                        "status": status,
                        "message": "provider error"
                    }
                })
                .to_string(),
            ))
            .unwrap();
        let [ModelEvent::Failure(failure)] = events.as_slice() else {
            panic!("unexpected events: {events:?}");
        };
        assert_eq!(failure.status, code);
        assert_eq!(failure.retry_hint, expected_retry, "{code:?} {status}");
        if status == "RESOURCE_EXHAUSTED" {
            assert_eq!(failure.kind, FailureKind::RateLimited);
        }
        assert!(decoder.finish().unwrap().is_empty());
    }

    let mut decoder = binding.new_decoder(ResponseMode::Sse);
    decoder
        .push(&google_stream(
            &serde_json::json!({"candidates": [{"content": {"parts": [{"text": "hi"}]}}]})
                .to_string(),
        ))
        .unwrap();
    let failure = decoder.finish().unwrap_err();
    assert_eq!(failure.code.as_deref(), Some("missing_finish_reason"));
}
