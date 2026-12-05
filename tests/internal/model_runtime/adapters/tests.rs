use super::*;
use crate::model_runtime::{
    CacheIntent, CacheRetention, ControlSegment, GenerationSettings, MessageRole, ReasoningIntent,
    ReasoningSummary, RouteCapabilities, StablePrefixMetadata, ToolDefinition, Verbosity,
};

fn identity(flavor: &str) -> BindingIdentity {
    BindingIdentity::new(
        ProtocolId::new("responses").unwrap(),
        super::super::ProfileIdentity::new(flavor).unwrap(),
        super::super::RouteIdentity::new("route").unwrap(),
    )
}

fn binding(
    flavor: &str,
    capabilities: RouteCapabilities,
    generation: GenerationSupport,
) -> Arc<dyn ProtocolBinding> {
    ResponsesAdapter::new()
        .bind(ProtocolBindInput::new(
            identity(flavor),
            "https://example.invalid/v1/responses",
            BindingFlavor::new(flavor).unwrap(),
            super::super::ProfileSettings::default(),
            super::super::ProtocolSettings::default(),
            capabilities,
            generation,
        ))
        .unwrap()
}

fn anthropic_binding(settings: &str) -> Result<Arc<dyn ProtocolBinding>, ModelFailure> {
    let (capabilities, generation) = all_support();
    anthropic_binding_with(settings, capabilities, generation)
}

fn anthropic_binding_with(
    settings: &str,
    capabilities: RouteCapabilities,
    generation: GenerationSupport,
) -> Result<Arc<dyn ProtocolBinding>, ModelFailure> {
    let settings = toml::from_str::<toml::Value>(settings).unwrap();
    AnthropicAdapter::new().bind(ProtocolBindInput::new(
        BindingIdentity::new(
            ProtocolId::new("anthropic").unwrap(),
            super::super::ProfileIdentity::new("anthropic-profile").unwrap(),
            super::super::RouteIdentity::new("route").unwrap(),
        ),
        "https://example.invalid/v1/messages",
        BindingFlavor::new("standard").unwrap(),
        super::super::ProfileSettings::default(),
        super::super::ProtocolSettings::new(settings),
        capabilities,
        generation,
    ))
}

fn completions_binding(flavor: &str) -> Arc<dyn ProtocolBinding> {
    let (capabilities, generation) = all_support();
    completions_binding_with(flavor, capabilities, generation)
}

fn completions_binding_with(
    flavor: &str,
    capabilities: RouteCapabilities,
    generation: GenerationSupport,
) -> Arc<dyn ProtocolBinding> {
    CompletionsAdapter::new()
        .bind(ProtocolBindInput::new(
            BindingIdentity::new(
                ProtocolId::new("completions").unwrap(),
                super::super::ProfileIdentity::new(flavor).unwrap(),
                super::super::RouteIdentity::new("route").unwrap(),
            ),
            "https://example.invalid/v1/chat/completions",
            BindingFlavor::new(flavor).unwrap(),
            super::super::ProfileSettings::default(),
            super::super::ProtocolSettings::default(),
            capabilities,
            generation,
        ))
        .unwrap()
}

fn all_support() -> (RouteCapabilities, GenerationSupport) {
    (
        RouteCapabilities {
            tools: true,
            parallel_tool_calls: true,
            reasoning: true,
            input_images: true,
            tool_result_images: true,
            service_tier: true,
        },
        GenerationSupport {
            temperature: true,
            top_p: true,
            max_output_tokens: true,
            stop_sequences: true,
            reasoning: true,
            reasoning_summary: true,
            text_verbosity: true,
            parallel_tool_calls: true,
            service_tier: true,
            structured_output: None,
        },
    )
}

fn sse(event: &str, data: &str) -> Vec<u8> {
    format!("event: {event}\ndata: {data}\n\n").into_bytes()
}

#[test]
fn responses_websocket_frame_uses_response_create_and_previous_response_id() {
    let (capabilities, generation) = all_support();
    let binding = binding("standard", capabilities, generation);
    let input = ModelRequestInput::new("gpt-responses", Vec::new());
    let request = binding.prepare_request(&input).unwrap();
    let normal: Value = serde_json::from_slice(&request.body).unwrap();
    assert!(normal.get("previous_response_id").is_none());
    let first_frame: Value =
        serde_json::from_slice(&binding.websocket_frame(&request, None, None).unwrap()).unwrap();
    assert_eq!(first_frame["type"], "response.create");
    assert_eq!(first_frame["model"], "gpt-responses");
    assert!(first_frame.get("stream").is_none());
    assert!(first_frame.get("previous_response_id").is_none());
    let frame: Value = serde_json::from_slice(
        &binding
            .websocket_frame(&request, Some("resp-previous"), None)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(frame["type"], "response.create");
    assert_eq!(frame["model"], "gpt-responses");
    assert_eq!(frame["previous_response_id"], "resp-previous");
    assert!(frame.get("stream").is_none());
    assert!(frame.get("stream_id").is_none());
    assert!(frame.get("generate").is_none());
}

#[test]
fn responses_websocket_frame_crops_only_input_and_preserves_request_controls() {
    let (capabilities, generation) = all_support();
    let binding = binding("standard", capabilities, generation);
    let mut input = ModelRequestInput::new(
        "gpt-responses",
        vec![
            ModelMessage::text(MessageRole::User, "first"),
            ModelMessage::text(MessageRole::User, "tool output"),
        ],
    );
    input.segments = vec![super::super::ControlSegment::system("system instructions")];
    input.segment_origins = vec!["system".into()];
    input.message_origins = vec!["user-1".into(), "tool-1".into()];
    input.tools = vec![super::super::ToolDefinition::new(
        "lookup",
        "look something up",
        serde_json::json!({"type":"object","additionalProperties":false}),
    )];
    let request = binding.prepare_request(&input).unwrap();
    let normal: Value = serde_json::from_slice(&request.body).unwrap();
    assert!(normal.get("previous_response_id").is_none());
    let frame: Value = serde_json::from_slice(
        &binding
            .websocket_frame(&request, Some("resp-1"), Some(2))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(frame["type"], "response.create");
    assert_eq!(frame["instructions"], "system instructions");
    assert_eq!(frame["tools"][0]["name"], "lookup");
    assert_eq!(frame["previous_response_id"], "resp-1");
    assert_eq!(frame["input"].as_array().unwrap().len(), 1);
    assert_eq!(frame["input"][0]["content"][0]["text"], "tool output");
}

#[test]
fn responses_websocket_frame_has_no_implicit_openai_beta_header() {
    let (capabilities, generation) = all_support();
    let binding = binding("standard", capabilities, generation);
    let request = binding
        .prepare_request(&ModelRequestInput::new("gpt-responses", Vec::new()))
        .unwrap();
    assert!(!request.protocol_headers.contains_key("openai-beta"));
}

#[test]
fn responses_websocket_json_frames_reuse_responses_event_state_machine() {
    let (capabilities, generation) = all_support();
    let binding = binding("standard", capabilities, generation);
    let mut decoder = binding.new_websocket_decoder();
    let delta = decoder
        .push(br#"{"type":"response.output_text.delta","delta":"hello"}"#)
        .unwrap();
    assert_eq!(
        delta,
        vec![ModelEvent::TextDelta {
            text: "hello".into()
        }]
    );
    let terminal = decoder
        .push(br#"{"type":"response.completed","response":{"id":"resp-1","status":"completed"}}"#)
        .unwrap();
    assert!(terminal.iter().any(|event| matches!(
        event,
        ModelEvent::ResponseMetadata { response_id } if response_id == "resp-1"
    )));
    assert!(terminal.iter().any(|event| matches!(
        event,
        ModelEvent::Terminal {
            status: TerminalStatus::Completed
        }
    )));
    assert!(decoder.finish().is_ok());
}

#[test]
fn responses_websocket_error_envelope_accepts_numeric_status_and_retries_previous_response_not_found()
 {
    let (capabilities, generation) = all_support();
    let binding = binding("standard", capabilities, generation);
    let mut decoder = binding.new_websocket_decoder();
    let events = decoder
            .push(
                br#"{"type":"error","status":404,"error":{"code":"previous_response_not_found","message":"response was not found","param":"previous_response_id"}}"#,
            )
            .unwrap();
    let ModelEvent::Failure(failure) = &events[0] else {
        panic!("expected typed failure event");
    };
    assert_eq!(failure.status, Some(404));
    assert_eq!(failure.code.as_deref(), Some("previous_response_not_found"));
    assert_eq!(failure.retry_hint, RetryHint::Retryable);
    assert!(failure.detail().contains("response was not found"));
}

#[test]
fn responses_websocket_error_envelope_accepts_status_code_and_error_type() {
    let (capabilities, generation) = all_support();
    let binding = binding("standard", capabilities, generation);
    let mut decoder = binding.new_websocket_decoder();
    let events = decoder
            .push(
                br#"{"type":"error","status_code":429,"error":{"type":"rate_limit_error","message":"try later"}}"#,
            )
            .unwrap();
    let ModelEvent::Failure(failure) = &events[0] else {
        panic!("expected typed failure event");
    };
    assert_eq!(failure.status, Some(429));
    assert_eq!(failure.code.as_deref(), Some("rate_limit_error"));
    assert_eq!(failure.kind, FailureKind::RateLimited);
    assert_eq!(failure.retry_hint, RetryHint::Retryable);
    assert!(failure.detail().contains("try later"));
}

#[test]
fn responses_websocket_error_envelope_without_status_preserves_provider_detail() {
    let (capabilities, generation) = all_support();
    let binding = binding("standard", capabilities, generation);
    let mut decoder = binding.new_websocket_decoder();
    let events = decoder
            .push(
                br#"{"type":"error","error":{"code":"request_too_large","message":"serialized request exceeded upstream limit"}}"#,
            )
            .unwrap();
    let ModelEvent::Failure(failure) = &events[0] else {
        panic!("expected typed failure event");
    };
    assert_eq!(failure.status, None);
    assert_eq!(failure.code.as_deref(), Some("request_too_large"));
    assert_eq!(failure.retry_hint, RetryHint::Never);
    assert!(
        failure
            .detail()
            .contains("serialized request exceeded upstream limit")
    );
}

#[test]
fn responses_websocket_close_before_terminal_is_typed() {
    let (capabilities, generation) = all_support();
    let binding = binding("standard", capabilities, generation);
    let mut decoder = binding.new_websocket_decoder();
    decoder
        .push(br#"{"type":"response.output_text.delta","delta":"partial"}"#)
        .unwrap();
    let failure = decoder.finish().unwrap_err();
    assert_eq!(failure.phase, FailurePhase::Finish);
    assert_eq!(
        failure.code.as_deref(),
        Some("websocket_closed_before_terminal")
    );
}

#[test]
fn responses_sse_ignores_changing_response_ids() {
    let (capabilities, generation) = all_support();
    let binding = binding("standard", capabilities, generation);
    let mut decoder = binding.new_decoder();
    let mut events = decoder
        .push(&sse(
            "response.output_text.delta",
            r#"{"type":"response.output_text.delta","response":{"id":"resp-a"},"delta":"a"}"#,
        ))
        .unwrap();
    events.extend(
        decoder
            .push(&sse(
                "response.output_text.delta",
                r#"{"type":"response.output_text.delta","response":{"id":"resp-b"},"delta":"b"}"#,
            ))
            .unwrap(),
    );
    let ids = events
        .iter()
        .filter_map(|event| match event {
            ModelEvent::ResponseMetadata { response_id } => Some(response_id.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(ids, vec!["resp-a"]);

    let mut websocket = binding.new_websocket_decoder();
    websocket
        .push(br#"{"type":"response.output_text.delta","response":{"id":"resp-a"},"delta":"a"}"#)
        .unwrap();
    let failure = websocket
        .push(br#"{"type":"response.output_text.delta","response":{"id":"resp-b"},"delta":"b"}"#)
        .unwrap_err();
    assert_eq!(failure.code.as_deref(), Some("invalid_event"));
}

#[test]
fn registry_uses_real_responses_and_validation_only_placeholders() {
    let registry = crate::model_runtime::ProtocolRegistry::builtins();
    let responses = registry.lookup_str("responses").unwrap();
    let (capabilities, generation) = all_support();
    let binding = responses
        .bind(ProtocolBindInput::new(
            identity("standard"),
            "https://example.invalid/responses",
            BindingFlavor::new("standard").unwrap(),
            super::super::ProfileSettings::default(),
            super::super::ProtocolSettings::default(),
            capabilities,
            generation,
        ))
        .unwrap();
    assert_eq!(binding.replay_scope(), ReplayScope::Profile);
    let completions_binding = registry
        .lookup_str("completions")
        .unwrap()
        .bind(ProtocolBindInput::new(
            BindingIdentity::new(
                ProtocolId::new("completions").unwrap(),
                super::super::ProfileIdentity::new("standard").unwrap(),
                super::super::RouteIdentity::new("route").unwrap(),
            ),
            "https://example.invalid/completions",
            BindingFlavor::new("standard").unwrap(),
            super::super::ProfileSettings::default(),
            super::super::ProtocolSettings::default(),
            RouteCapabilities::default(),
            GenerationSupport::default(),
        ))
        .unwrap();
    assert!(
        completions_binding
            .prepare_request(&ModelRequestInput::new("m", vec![]))
            .is_ok()
    );
    assert_eq!(completions_binding.replay_scope(), ReplayScope::None);
    let anthropic_binding = registry
        .lookup_str("anthropic")
        .unwrap()
        .bind(ProtocolBindInput::new(
            BindingIdentity::new(
                ProtocolId::new("anthropic").unwrap(),
                super::super::ProfileIdentity::new("standard").unwrap(),
                super::super::RouteIdentity::new("route").unwrap(),
            ),
            "https://example.invalid/messages",
            BindingFlavor::new("standard").unwrap(),
            super::super::ProfileSettings::default(),
            super::super::ProtocolSettings::default(),
            RouteCapabilities::default(),
            GenerationSupport::default(),
        ))
        .unwrap();
    assert!(
        anthropic_binding
            .prepare_request(&ModelRequestInput::new("m", vec![]))
            .is_ok()
    );
}

#[test]
fn bind_rejects_non_responses_flavors() {
    let (capabilities, generation) = all_support();
    let result = ResponsesAdapter::new().bind(ProtocolBindInput::new(
        identity("vendor"),
        "https://example.invalid/responses",
        BindingFlavor::new("vendor").unwrap(),
        super::super::ProfileSettings::default(),
        super::super::ProtocolSettings::default(),
        capabilities,
        generation,
    ));
    let error = match result {
        Ok(_) => panic!("unsupported flavor must be rejected"),
        Err(error) => error,
    };
    assert_eq!(error.code.as_deref(), Some("unsupported_responses_flavor"));
}

#[test]
fn anthropic_replay_filter_preserves_cache_boundary_and_origins() {
    let binding = anthropic_binding("").unwrap();
    let reasoning = ModelMessage {
        role: MessageRole::Assistant,
        content: vec![ContentPart::Reasoning {
            item_id: "rs_foreign".into(),
            text: "foreign reasoning".into(),
            replay: Some(OpaqueReplayState::new(
                "responses.reasoning",
                1,
                ReplayProducer::new(ReplayScope::Profile, &identity("standard")),
                serde_json::json!({"type":"reasoning", "id":"rs_foreign", "encrypted_content":"opaque"}),
            )),
        }],
    };
    let mut input = ModelRequestInput::new(
        "claude",
        vec![
            ModelMessage::text(MessageRole::User, "question"),
            reasoning.clone(),
            ModelMessage::text(MessageRole::Assistant, "answer"),
            reasoning,
            ModelMessage::text(MessageRole::User, "current"),
        ],
    );
    input.segments = vec![ControlSegment::system("rules")];
    input.segment_origins = vec!["system".into()];
    input.message_origins = [
        "question",
        "reasoning-1",
        "answer",
        "reasoning-2",
        "current",
    ]
    .map(str::to_owned)
    .to_vec();
    input.cache.enabled = true;
    for (segment_count, cached_message) in [
        (1, None),
        (2, Some(0)),
        (3, Some(0)),
        (4, Some(1)),
        (5, Some(1)),
    ] {
        input.cache.stable_prefix = Some(StablePrefixMetadata { segment_count });
        let prepared = binding.prepare_request(&input).unwrap();
        let body: Value = serde_json::from_slice(&prepared.body).unwrap();
        assert_eq!(body["messages"].as_array().unwrap().len(), 3);
        for (index, message) in body["messages"].as_array().unwrap().iter().enumerate() {
            assert_eq!(
                message["content"][0].get("cache_control").is_some(),
                cached_message == Some(index)
            );
        }
        assert_eq!(
            prepared.prompt_unit_origins,
            vec![
                vec!["system".to_string()],
                vec!["question".to_string()],
                vec!["answer".to_string()],
                vec!["current".to_string()],
            ]
        );
        let inspection = binding.inspect_prepared_request(&prepared, None).unwrap();
        assert_eq!(inspection.prompt_units.len(), 4);
        assert_eq!(
            inspection.prompt_units[3].semantic_segment_ids,
            vec!["current"]
        );
        assert!(inspection.cache.hint_serialized);
    }
}

#[test]
fn deepseek_completions_preserves_reasoning_with_content_and_omits_turnless_assistants() {
    let binding = completions_binding("deepseek");
    let mut input = ModelRequestInput::new(
        "deepseek",
        vec![
            ModelMessage::text(MessageRole::User, "question"),
            ModelMessage {
                role: MessageRole::Assistant,
                content: vec![
                    ContentPart::Reasoning {
                        item_id: "reasoning".into(),
                        text: "plain reasoning".into(),
                        replay: None,
                    },
                    ContentPart::Text("answer".into()),
                ],
            },
            ModelMessage {
                role: MessageRole::Assistant,
                content: vec![ContentPart::Reasoning {
                    item_id: "opaque".into(),
                    text: String::new(),
                    replay: OpaqueReplayState::from_anthropic_thinking_blocks_json(
                        r#"[{"type":"redacted_thinking","data":"opaque"}]"#,
                    ),
                }],
            },
            ModelMessage {
                role: MessageRole::Assistant,
                content: vec![ContentPart::Reasoning {
                    item_id: "orphan".into(),
                    text: "orphan reasoning".into(),
                    replay: None,
                }],
            },
            ModelMessage::text(MessageRole::User, "continue"),
        ],
    );
    input.message_origins = ["question", "reasoning", "opaque", "orphan", "continue"]
        .map(str::to_owned)
        .to_vec();
    let prepared = binding.prepare_request(&input).unwrap();
    let body: Value = serde_json::from_slice(&prepared.body).unwrap();
    assert_eq!(body["messages"].as_array().unwrap().len(), 3);
    assert_eq!(body["messages"][1]["content"], "answer");
    assert_eq!(body["messages"][1]["reasoning_content"], "plain reasoning");
    let wire = body.to_string();
    assert!(!wire.contains("opaque"));
    assert!(!wire.contains("orphan reasoning"));
    let inspection = binding.inspect_prepared_request(&prepared, None).unwrap();
    assert_eq!(
        inspection.prompt_units[2].semantic_segment_ids,
        vec!["continue"]
    );
}

#[test]
fn anthropic_adapter_request_headers_replay_cache_and_block_types() {
    let binding = anthropic_binding(
        r#"anthropic_betas = ["beta-a", "beta-b"]
anthropic_thinking = { mode = "adaptive" }"#,
    )
    .unwrap();
    let replay = OpaqueReplayState::new(
        "anthropic.thinking_blocks",
        1,
        ReplayProducer {
            scope: ReplayScope::Protocol,
            protocol_id: ProtocolId::new("anthropic").unwrap(),
            profile_identity: None,
            route_identity: None,
        },
        serde_json::json!([
            {"type":"thinking","thinking":"inspect","signature":"signed"},
            {"type":"redacted_thinking","data":"opaque"}
        ]),
    );
    let mut request = ModelRequestInput::new(
        "claude-model",
        vec![
            ModelMessage {
                role: MessageRole::Assistant,
                content: vec![
                    ContentPart::Reasoning {
                        item_id: "r1".into(),
                        text: "inspect".into(),
                        replay: Some(replay),
                    },
                    ContentPart::Text("answer".into()),
                    ContentPart::ToolCall {
                        id: "call-1".into(),
                        name: "search".into(),
                        arguments: serde_json::json!({"q":"rust"}),
                    },
                ],
            },
            ModelMessage::user_image("image/png", vec![1, 2, 3]),
        ],
    );
    request.segments = vec![
        ControlSegment::system("system"),
        ControlSegment {
            kind: ControlSegmentKind::Developer,
            text: "developer".into(),
        },
    ];
    request.tools = vec![ToolDefinition::new(
        "search",
        "Search",
        serde_json::json!({"type":"object","additionalProperties":false}),
    )];
    request.generation.max_output_tokens = Some(2048);
    request.cache = CacheIntent {
        enabled: true,
        namespace: None,
        retention: None,
        stable_prefix: Some(StablePrefixMetadata { segment_count: 3 }),
    };
    let prepared = binding.prepare_request(&request).unwrap();
    assert_eq!(prepared.protocol_headers["anthropic-version"], "2023-06-01");
    assert_eq!(prepared.protocol_headers["anthropic-beta"], "beta-a,beta-b");
    let body: Value = serde_json::from_slice(&prepared.body).unwrap();
    assert_eq!(body["system"][0]["type"], "text");
    assert!(body["system"][0].get("cache_control").is_none());
    assert_eq!(body["system"][1]["cache_control"]["type"], "ephemeral");
    assert_eq!(body["messages"][0]["content"][0]["type"], "thinking");
    assert_eq!(
        body["messages"][0]["content"][1]["type"],
        "redacted_thinking"
    );
    assert_eq!(body["messages"][0]["content"][2]["type"], "text");
    assert_eq!(body["messages"][0]["content"][3]["type"], "tool_use");
    assert_eq!(body["messages"][1]["content"][0]["type"], "image");
    assert_eq!(body["tools"][0]["name"], "search");
    assert!(body["tools"][0].get("strict").is_none());
    assert_eq!(body["tools"][0]["cache_control"]["type"], "ephemeral");
    assert_eq!(body["thinking"]["type"], "adaptive");
    assert!(body.get("output_config").is_none());
    assert!(body.get("prompt_cache_key").is_none());
}

#[test]
fn anthropic_adapter_settings_and_capability_guards() {
    assert!(anthropic_binding(r#"anthropic_betas = ["dup", "dup"]"#).is_err());
    assert!(anthropic_binding(r#"anthropic_betas = [" spaced "]"#).is_err());
    assert!(
        anthropic_binding(r#"anthropic_thinking = { mode = "budget", budget_tokens = 1000 }"#)
            .is_err()
    );
    let binding_without_thinking = anthropic_binding("").unwrap();
    let mut reasoning = ModelRequestInput::new("claude", Vec::new());
    reasoning.generation.reasoning.enabled = true;
    assert!(
        binding_without_thinking
            .prepare_request(&reasoning)
            .is_err()
    );
    let disabled = anthropic_binding(r#"anthropic_thinking = { mode = "disabled" }"#).unwrap();
    assert!(disabled.prepare_request(&reasoning).is_err());

    let binding =
        anthropic_binding(r#"anthropic_thinking = { mode = "budget", budget_tokens = 1024 }"#)
            .unwrap();
    let mut request = ModelRequestInput::new("claude", Vec::new());
    request.generation.max_output_tokens = Some(1024);
    assert!(binding.prepare_request(&request).is_err());
    request.generation.max_output_tokens = Some(2048);
    request.generation.temperature = Some(0.2);
    request.generation.top_p = Some(0.8);
    request.generation.stop_sequences = vec!["END".into()];
    let body: Value =
        serde_json::from_slice(&binding.prepare_request(&request).unwrap().body).unwrap();
    assert_eq!(body["thinking"]["type"], "enabled");
    assert_eq!(body["thinking"]["budget_tokens"], 1024);
    assert!(body.get("output_config").is_none());
    assert_eq!(body["temperature"], 0.2);
    assert_eq!(body["top_p"], 0.8);
    assert_eq!(body["stop_sequences"][0], "END");
}

#[test]
fn tool_schema_projection_degrades_what_a_protocol_cannot_express() {
    let schema = serde_json::json!({
        "type": "object",
        "properties": {
            "choice": {"type": "string", "minLength": 1, "maxLength": 10},
            "tags": {
                "type": "array",
                "minItems": 2,
                "maxItems": 3,
                "items": {"type": "string"}
            }
        },
        "oneOf": [{"required": ["choice"]}, {"required": ["tags"]}],
        "required": ["choice"]
    });

    let anthropic = crate::model_runtime::tool_schema::project(
        &schema,
        crate::model_runtime::tool_schema::ToolSchemaDialect::Anthropic,
    );
    assert!(anthropic.get("oneOf").is_none());
    assert!(anthropic["description"].as_str().unwrap().contains("oneOf"));
    assert!(anthropic["properties"]["choice"].get("minLength").is_none());
    assert!(
        anthropic["properties"]["choice"]["description"]
            .as_str()
            .unwrap()
            .contains("minLength: 1")
    );
    assert!(anthropic["properties"]["tags"].get("maxItems").is_none());

    let openai = crate::model_runtime::tool_schema::project(
        &schema,
        crate::model_runtime::tool_schema::ToolSchemaDialect::OpenAiStrict,
    );
    assert_eq!(openai["properties"]["choice"]["minLength"], 1);
    assert_eq!(openai["properties"]["tags"]["maxItems"], 3);
    assert!(openai.get("oneOf").is_none());
}

#[test]
fn anthropic_adapter_chunked_signed_tool_usage_ping_and_terminal() {
    let binding = anthropic_binding("").unwrap();
    let mut decoder = binding.new_decoder();
    let events = [
        sse(
            "message_start",
            r#"{"type":"message_start","message":{"usage":{"input_tokens":10,"cache_read_input_tokens":3}}}"#,
        ),
        sse("ping", r#"{"type":"ping"}"#),
        sse(
            "content_block_start",
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"in","signature":"sig"}}"#,
        ),
        sse(
            "content_block_delta",
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"spect"}}"#,
        ),
        sse(
            "content_block_delta",
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"ned"}}"#,
        ),
        sse(
            "content_block_stop",
            r#"{"type":"content_block_stop","index":0}"#,
        ),
        sse(
            "content_block_start",
            r#"{"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"call-1","name":"search","input":{}}}"#,
        ),
        sse(
            "content_block_delta",
            r#"{"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"q\":"}}"#,
        ),
        sse(
            "content_block_delta",
            r#"{"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"\"rust\"}"}}"#,
        ),
        sse(
            "content_block_stop",
            r#"{"type":"content_block_stop","index":1}"#,
        ),
        sse(
            "message_delta",
            r#"{"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":4,"cache_creation_input_tokens":2}}"#,
        ),
        sse("message_stop", r#"{"type":"message_stop"}"#),
    ];
    let mut output = Vec::new();
    for event in events {
        let midpoint = event.len() / 2;
        output.extend(decoder.push(&event[..midpoint]).unwrap());
        output.extend(decoder.push(&event[midpoint..]).unwrap());
    }
    output.extend(decoder.finish().unwrap());
    assert!(output.iter().any(|event| matches!(
        event,
        ModelEvent::ReasoningDone { text, replay: Some(replay), .. }
            if text == "inspect"
                && replay.payload[0]["signature"] == "signed"
    )));
    assert!(output.iter().any(|event| matches!(
        event,
        ModelEvent::ToolDone { id, arguments, .. }
            if id == "call-1" && arguments["q"] == "rust"
    )));
    assert!(output.iter().any(|event| matches!(
        event,
        ModelEvent::Usage {
            input_tokens: 15,
            output_tokens: 4,
            total_tokens: 19,
            ..
        }
    )));
    assert!(output.iter().any(|event| matches!(
        event,
        ModelEvent::Cache {
            read_tokens: 3,
            write_tokens: 2,
            ..
        }
    )));
    assert!(matches!(
        output.last(),
        Some(ModelEvent::Terminal {
            status: TerminalStatus::ToolUse
        })
    ));
}

#[test]
fn anthropic_max_tokens_finishes_tool_use_as_length() {
    let decode = |partial_json: &str| {
        let mut decoder = anthropic_binding("").unwrap().new_decoder();
        let mut output = decoder
            .push(&sse(
                "message_start",
                r#"{"type":"message_start","message":{}}"#,
            ))
            .unwrap();
        output.extend(
            decoder
                .push(&sse(
                    "content_block_start",
                    r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"call-1","name":"search","input":{}}}"#,
                ))
                .unwrap(),
        );
        output.extend(
            decoder
                .push(&sse(
                    "content_block_delta",
                    &serde_json::json!({
                        "type": "content_block_delta",
                        "index": 0,
                        "delta": {"type": "input_json_delta", "partial_json": partial_json}
                    })
                    .to_string(),
                ))
                .unwrap(),
        );
        output.extend(
            decoder
                .push(&sse(
                    "content_block_stop",
                    r#"{"type":"content_block_stop","index":0}"#,
                ))
                .unwrap(),
        );
        output.extend(
            decoder
                .push(&sse(
                    "message_delta",
                    r#"{"type":"message_delta","delta":{"stop_reason":"max_tokens"}}"#,
                ))
                .unwrap(),
        );
        output.extend(
            decoder
                .push(&sse("message_stop", r#"{"type":"message_stop"}"#))
                .unwrap(),
        );
        output.extend(decoder.finish().unwrap());
        output
    };

    let incomplete = decode(r#"{"q":"rust""#);
    assert!(matches!(
        incomplete.last(),
        Some(ModelEvent::Terminal {
            status: TerminalStatus::Length
        })
    ));
    assert!(
        !incomplete
            .iter()
            .any(|event| matches!(event, ModelEvent::ToolDone { id, .. } if id == "call-1"))
    );

    let complete = decode(r#"{"q":"rust"}"#);
    assert!(matches!(
        complete.last(),
        Some(ModelEvent::Terminal {
            status: TerminalStatus::Length
        })
    ));
    assert!(
        complete
            .iter()
            .any(|event| matches!(event, ModelEvent::ToolDone { id, .. } if id == "call-1"))
    );
}

#[test]
fn anthropic_decoder_accepts_repeated_message_delta_and_skips_unknown_events() {
    let mut decoder = anthropic_binding("").unwrap().new_decoder();
    let repeated_delta = [
        sse("message_start", r#"{"type":"message_start","message":{}}"#),
        sse(
            "message_delta",
            r#"{"type":"message_delta","usage":{"output_tokens":4}}"#,
        ),
        sse(
            "message_delta",
            r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"}}"#,
        ),
        sse("message_stop", r#"{"type":"message_stop"}"#),
    ];
    let mut output = Vec::new();
    for event in repeated_delta {
        output.extend(decoder.push(&event).unwrap());
    }
    output.extend(decoder.finish().unwrap());
    assert!(matches!(
        output.as_slice(),
        [
            ModelEvent::Usage {
                output_tokens: 4,
                ..
            },
            ModelEvent::Terminal {
                status: TerminalStatus::Completed
            }
        ]
    ));

    let mut decoder = anthropic_binding("").unwrap().new_decoder();
    let skipped = [
        sse("message_start", r#"{"type":"message_start","message":{}}"#),
        sse("future_event", r#"{"type":"future_event"}"#),
        sse(
            "content_block_start",
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"future_block"}}"#,
        ),
        sse(
            "content_block_delta",
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"future_delta"}}"#,
        ),
        sse(
            "content_block_stop",
            r#"{"type":"content_block_stop","index":0}"#,
        ),
        sse(
            "content_block_start",
            r#"{"type":"content_block_start","index":1,"content_block":{"type":"text","text":"visible"}}"#,
        ),
        sse(
            "content_block_delta",
            r#"{"type":"content_block_delta","index":1,"delta":{"type":"future_delta"}}"#,
        ),
        sse(
            "content_block_stop",
            r#"{"type":"content_block_stop","index":1}"#,
        ),
        sse(
            "message_delta",
            r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"}}"#,
        ),
        sse("message_stop", r#"{"type":"message_stop"}"#),
    ];
    let mut output = Vec::new();
    for event in skipped {
        output.extend(decoder.push(&event).unwrap());
    }
    output.extend(decoder.finish().unwrap());
    assert!(matches!(
        output.as_slice(),
        [
            ModelEvent::TextDelta { text },
            ModelEvent::Terminal {
                status: TerminalStatus::Completed
            }
        ] if text == "visible"
    ));
}

#[test]
fn anthropic_replay_preserves_signed_thinking_without_text() {
    let replay = OpaqueReplayState::new(
        "anthropic.thinking_blocks",
        1,
        ReplayProducer {
            scope: ReplayScope::Protocol,
            protocol_id: ProtocolId::new("anthropic").unwrap(),
            profile_identity: None,
            route_identity: None,
        },
        serde_json::json!([{"type":"thinking","thinking":"","signature":"encrypted"}]),
    );
    let input = ModelRequestInput::new(
        "claude-model",
        vec![ModelMessage {
            role: MessageRole::Assistant,
            content: vec![
                ContentPart::Reasoning {
                    item_id: "r1".into(),
                    text: String::new(),
                    replay: Some(replay),
                },
                ContentPart::Text("answer".into()),
            ],
        }],
    );
    let body: Value = serde_json::from_slice(
        &anthropic_binding("")
            .unwrap()
            .prepare_request(&input)
            .unwrap()
            .body,
    )
    .unwrap();
    assert_eq!(
        body["messages"][0]["content"][0],
        serde_json::json!({"type": "thinking", "thinking": "", "signature": "encrypted"})
    );
}

#[test]
fn anthropic_decoder_replays_thinking_with_signatures() {
    let thinking_stream = |text: &str, signature: &str| {
        vec![
            sse("message_start", r#"{"type":"message_start","message":{}}"#),
            sse(
                "content_block_start",
                &format!(
                    r#"{{"type":"content_block_start","index":0,"content_block":{{"type":"thinking","thinking":"{text}","signature":"{signature}"}}}}"#
                ),
            ),
            sse(
                "content_block_stop",
                r#"{"type":"content_block_stop","index":0}"#,
            ),
            sse(
                "message_delta",
                r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"}}"#,
            ),
            sse("message_stop", r#"{"type":"message_stop"}"#),
        ]
    };
    let replay_for = |text: &str, signature: &str| {
        let mut decoder = AnthropicDecoder::new();
        let mut output = Vec::new();
        for event in thinking_stream(text, signature) {
            output.extend(decoder.push(&event).unwrap());
        }
        output.extend(decoder.finish().unwrap());
        output
            .into_iter()
            .find_map(|event| match event {
                ModelEvent::ReasoningDone { replay, .. } => Some(replay),
                _ => None,
            })
            .flatten()
    };
    assert_eq!(
        replay_for("", "encrypted").unwrap().payload,
        serde_json::json!([{"type": "thinking", "thinking": "", "signature": "encrypted"}])
    );
    assert!(replay_for("unsigned", "").is_none());
}

#[test]
fn anthropic_adapter_terminal_error_and_order_guards() {
    let binding = anthropic_binding("").unwrap();
    let mut missing = binding.new_decoder();
    missing
        .push(&sse(
            "message_start",
            r#"{"type":"message_start","message":{}}"#,
        ))
        .unwrap();
    assert!(missing.finish().is_err());

    let mut early_delta = binding.new_decoder();
    let failure = early_delta
        .push(&sse(
            "message_delta",
            r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"}}"#,
        ))
        .unwrap_err();
    assert_eq!(failure.retry_hint, RetryHint::Retryable);

    let adaptive = anthropic_binding(r#"anthropic_thinking = { mode = "adaptive" }"#).unwrap();
    let mut adaptive_request = ModelRequestInput::new("claude", Vec::new());
    adaptive_request.generation.reasoning.enabled = true;
    for (effort, expected) in [
        (super::super::ReasoningEffort::Minimal, "low"),
        (super::super::ReasoningEffort::High, "high"),
    ] {
        adaptive_request.generation.reasoning.effort = Some(effort);
        let body: Value = serde_json::from_slice(
            &adaptive
                .prepare_request(&adaptive_request)
                .expect("adaptive reasoning request")
                .body,
        )
        .unwrap();
        assert_eq!(body["output_config"]["effort"], expected);
    }
    adaptive_request.generation.reasoning.effort = Some(super::super::ReasoningEffort::None);
    assert!(adaptive.prepare_request(&adaptive_request).is_err());

    let mut usage_before_stop = binding.new_decoder();
    usage_before_stop
        .push(&sse(
            "message_start",
            r#"{"type":"message_start","message":{}}"#,
        ))
        .unwrap();
    usage_before_stop
            .push(&sse(
                "content_block_start",
                r#"{"type":"content_block_start","index":0,"content_block":{"type":"text","text":"x"}}"#,
            ))
            .unwrap();
    assert!(
        usage_before_stop
            .push(&sse(
                "message_delta",
                r#"{"type":"message_delta","usage":{"output_tokens":1}}"#,
            ))
            .is_err()
    );

    let mut usage_closes_blocks = binding.new_decoder();
    usage_closes_blocks
        .push(&sse(
            "message_start",
            r#"{"type":"message_start","message":{}}"#,
        ))
        .unwrap();
    usage_closes_blocks
        .push(&sse(
            "message_delta",
            r#"{"type":"message_delta","usage":{"output_tokens":1}}"#,
        ))
        .unwrap();
    assert!(usage_closes_blocks
            .push(&sse(
                "content_block_start",
                r#"{"type":"content_block_start","index":0,"content_block":{"type":"text","text":"late"}}"#,
            ))
            .is_err());

    let mut premature_stop = binding.new_decoder();
    premature_stop
        .push(&sse(
            "message_start",
            r#"{"type":"message_start","message":{}}"#,
        ))
        .unwrap();
    premature_stop
            .push(&sse(
                "content_block_start",
                r#"{"type":"content_block_start","index":0,"content_block":{"type":"text","text":"x"}}"#,
            ))
            .unwrap();
    assert!(
        premature_stop
            .push(&sse(
                "message_delta",
                r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"}}"#,
            ))
            .is_err()
    );

    let mut post_terminal = binding.new_decoder();
    post_terminal
        .push(&sse(
            "message_start",
            r#"{"type":"message_start","message":{}}"#,
        ))
        .unwrap();
    post_terminal
        .push(&sse(
            "message_delta",
            r#"{"type":"message_delta","delta":{"stop_reason":"refusal"}}"#,
        ))
        .unwrap();
    post_terminal
        .push(&sse("message_stop", r#"{"type":"message_stop"}"#))
        .unwrap();
    assert!(
        post_terminal
            .push(&sse("ping", r#"{"type":"ping"}"#))
            .is_err()
    );

    let mut overloaded = binding.new_decoder();
    let events = overloaded
        .push(&sse(
            "error",
            r#"{"type":"error","error":{"type":"overloaded_error","message":"busy"}}"#,
        ))
        .unwrap();
    assert!(matches!(
        events.as_slice(),
        [ModelEvent::Failure(ModelFailure {
            kind: FailureKind::Http,
            retry_hint: RetryHint::Retryable,
            ..
        })]
    ));
}

#[test]
fn anthropic_request_merges_parallel_tool_results_filters_empty_text_and_keeps_origins() {
    let binding = anthropic_binding("").unwrap();
    let mut input = ModelRequestInput::new(
        "claude",
        vec![
            ModelMessage {
                role: MessageRole::Assistant,
                content: vec![
                    ContentPart::ToolCall {
                        id: "call-1".into(),
                        name: "fs__read".into(),
                        arguments: serde_json::json!({"path": "a.rs"}),
                    },
                    ContentPart::ToolCall {
                        id: "call-2".into(),
                        name: "fs__read".into(),
                        arguments: serde_json::json!({"path": "b.rs"}),
                    },
                ],
            },
            ModelMessage {
                role: MessageRole::Tool,
                content: vec![ContentPart::ToolResult {
                    id: "call-1".into(),
                    content: vec![
                        ContentPart::Text("".into()),
                        ContentPart::Text("first".into()),
                    ],
                }],
            },
            ModelMessage {
                role: MessageRole::Tool,
                content: vec![ContentPart::ToolResult {
                    id: "call-2".into(),
                    content: vec![ContentPart::Text("second".into())],
                }],
            },
            ModelMessage::text(MessageRole::User, ""),
            ModelMessage::text(MessageRole::User, "follow up"),
        ],
    );
    input.segments = vec![ControlSegment::system(""), ControlSegment::system("rules")];
    input.segment_origins = vec!["empty-sys".into(), "rules".into()];
    input.message_origins = vec![
        "assistant".into(),
        "tool-1".into(),
        "tool-2".into(),
        "empty-user".into(),
        "follow-up".into(),
    ];
    input.cache = CacheIntent {
        enabled: true,
        namespace: None,
        retention: None,
        stable_prefix: Some(StablePrefixMetadata { segment_count: 4 }),
    };

    let prepared = binding.prepare_request(&input).unwrap();
    let body: Value = serde_json::from_slice(&prepared.body).unwrap();
    assert_eq!(body["system"].as_array().unwrap().len(), 1);
    assert_eq!(body["system"][0]["text"], "rules");
    assert_eq!(body["messages"].as_array().unwrap().len(), 3);
    assert_eq!(body["messages"][1]["role"], "user");
    let tool_blocks = body["messages"][1]["content"].as_array().unwrap();
    assert_eq!(tool_blocks.len(), 2);
    assert_eq!(tool_blocks[0]["type"], "tool_result");
    assert_eq!(tool_blocks[0]["tool_use_id"], "call-1");
    assert_eq!(tool_blocks[0]["content"].as_array().unwrap().len(), 1);
    assert_eq!(tool_blocks[1]["type"], "tool_result");
    assert_eq!(tool_blocks[1]["tool_use_id"], "call-2");
    assert!(tool_blocks[1].get("cache_control").is_some());
    assert_eq!(body["messages"][2]["role"], "user");
    assert_eq!(body["messages"][2]["content"][0]["type"], "text");
    assert_eq!(body["messages"][2]["content"][0]["text"], "follow up");

    let inspection = binding.inspect_prepared_request(&prepared, None).unwrap();
    assert_eq!(inspection.prompt_units.len(), 4);
    assert_eq!(
        inspection.prompt_units[2].semantic_segment_ids,
        vec!["tool-1", "tool-2"]
    );
    assert_eq!(
        inspection.prompt_units[3].semantic_segment_ids,
        vec!["follow-up"]
    );
}

#[test]
fn tool_definitions_follow_protocol_contracts() {
    let mut input =
        ModelRequestInput::new("model", vec![ModelMessage::text(MessageRole::User, "hi")]);
    input.tools = crate::tool::ToolRegistry::default_tools()
        .specs()
        .into_iter()
        .map(|tool| ToolDefinition {
            name: tool.name,
            description: tool.description,
            parameters: tool.parameters,
            strict: tool.strict,
            async_call: false,
        })
        .collect();
    assert!(input.tools.iter().filter(|tool| tool.strict).count() > 20);
    let mut external = ToolDefinition::new(
        "mcp__tool",
        "External",
        serde_json::json!({"type": "object"}),
    );
    external.strict = false;
    input.tools.push(external);
    input.cache.enabled = true;

    let (capabilities, generation) = all_support();
    for (protocol, adapter) in [
        ("anthropic", anthropic_binding("").unwrap()),
        ("completions", completions_binding("standard")),
        ("responses", binding("standard", capabilities, generation)),
    ] {
        let prepared = adapter.prepare_request(&input).unwrap();
        let body: Value = serde_json::from_slice(&prepared.body).unwrap();
        let tools = body["tools"].as_array().unwrap();
        assert_eq!(tools.len(), input.tools.len());
        for (index, (wire, tool)) in tools.iter().zip(&input.tools).enumerate() {
            if protocol == "anthropic" {
                let mut expected = serde_json::json!({
                    "name": tool.name,
                    "description": tool.description,
                    "input_schema": super::super::tool_schema::project(
                        &tool.parameters,
                        super::super::tool_schema::ToolSchemaDialect::Anthropic,
                    ),
                });
                if index + 1 == tools.len() {
                    expected["cache_control"] = serde_json::json!({"type": "ephemeral"});
                }
                assert_eq!(*wire, expected);
            } else {
                let function = if protocol == "completions" {
                    &wire["function"]
                } else {
                    wire
                };
                assert_eq!(function["name"], tool.name);
                assert_eq!(function["strict"], tool.strict);
            }
        }
    }
}

#[test]
fn anthropic_adapter_decodes_http_errors() {
    let binding = anthropic_binding("").unwrap();
    let overloaded = binding
        .decode_http_error(
            529,
            br#"{"type":"error","error":{"type":"overloaded_error","message":"overloaded"}}"#,
            RetryHint::Retryable,
        )
        .unwrap();
    assert_eq!(overloaded.kind, FailureKind::Http);
    assert_eq!(overloaded.retry_hint, RetryHint::Retryable);

    let invalid = binding
        .decode_http_error(
            400,
            br#"{"error":{"type":"invalid_request_error","message":"bad field"}}"#,
            RetryHint::Retryable,
        )
        .unwrap();
    assert_eq!(invalid.kind, FailureKind::InvalidRequest);
    assert_eq!(invalid.retry_hint, RetryHint::Never);
}

#[test]
fn completions_adapter_standard_and_deepseek_request_goldens() {
    let standard = completions_binding("standard");
    let mut request = ModelRequestInput::new(
        "chat-model",
        vec![
            ModelMessage::text(MessageRole::Assistant, "assistant-history"),
            ModelMessage::user_image("image/png", vec![1, 2, 3]),
        ],
    );
    request.segments = vec![
        ControlSegment::system("system"),
        ControlSegment {
            kind: ControlSegmentKind::Developer,
            text: "developer".into(),
        },
    ];
    request.generation = GenerationSettings {
        max_output_tokens: Some(42),
        stop_sequences: vec!["END".into()],
        reasoning: ReasoningIntent {
            enabled: true,
            effort: Some(super::super::ReasoningEffort::High),
        },
        verbosity: Some(Verbosity::Low),
        parallel_tool_calls: Some(true),
        service_tier: Some(crate::fast_mode::FastModeTier::Fast),
        ..GenerationSettings::default()
    };
    request.cache = CacheIntent {
        enabled: true,
        namespace: Some("chat".into()),
        stable_prefix: Some(StablePrefixMetadata { segment_count: 2 }),
        retention: None,
    };
    let body: Value =
        serde_json::from_slice(&standard.prepare_request(&request).unwrap().body).unwrap();
    assert_eq!(body["messages"][0]["role"], "system");
    assert_eq!(body["messages"][1]["role"], "developer");
    assert_eq!(body["messages"][1]["content"], "developer");
    assert_eq!(body["messages"][2]["content"], "assistant-history");
    assert_eq!(body["messages"][3]["content"][0]["type"], "image_url");
    assert_eq!(body["max_completion_tokens"], 42);
    assert_eq!(body["stop"][0], "END");
    assert_eq!(body["stream_options"]["include_usage"], true);
    assert!(
        body["prompt_cache_key"]
            .as_str()
            .is_some_and(|key| key.starts_with("chat:standard:route:"))
    );
    assert_eq!(body["service_tier"], "fast");

    let deepseek = completions_binding("deepseek");
    let mut request = ModelRequestInput::new("deepseek", Vec::new());
    request.segments = vec![ControlSegment {
        kind: ControlSegmentKind::Developer,
        text: "developer".into(),
    }];
    request.messages = vec![ModelMessage {
        role: MessageRole::Assistant,
        content: vec![ContentPart::ToolCall {
            id: "call-1".into(),
            name: "search".into(),
            arguments: serde_json::json!({"q":"rust"}),
        }],
    }];
    request.generation.reasoning = ReasoningIntent {
        enabled: true,
        effort: Some(super::super::ReasoningEffort::None),
    };
    request.generation.max_output_tokens = Some(24);
    let body: Value =
        serde_json::from_slice(&deepseek.prepare_request(&request).unwrap().body).unwrap();
    assert_eq!(body["messages"][0]["role"], "system");
    assert_eq!(body["messages"][1]["reasoning_content"], "");
    assert_eq!(body["max_tokens"], 24);
    assert_eq!(body["thinking"]["type"], "disabled");
    assert!(body.get("max_completion_tokens").is_none());
    assert!(body.get("verbosity").is_none());
    assert!(body.get("prompt_cache_key").is_none());
    assert!(body.get("service_tier").is_none());

    let mut standard_none = ModelRequestInput::new("chat-model", Vec::new());
    standard_none.generation.reasoning = ReasoningIntent {
        enabled: true,
        effort: Some(super::super::ReasoningEffort::None),
    };
    let body: Value = serde_json::from_slice(
        &standard
            .prepare_request(&standard_none)
            .expect("standard none reasoning request")
            .body,
    )
    .unwrap();
    assert_eq!(body["reasoning_effort"], "none");
}

#[test]
fn completions_non_streaming_request_omits_stream_options() {
    let binding = completions_binding("standard");
    let mut input = ModelRequestInput::new(
        "chat-model",
        vec![ModelMessage::text(MessageRole::User, "hi")],
    );
    input.control.stream = false;

    let prepared = binding.prepare_request(&input).unwrap();
    assert_eq!(prepared.protocol_headers["accept"], "application/json");
    let body: Value = serde_json::from_slice(&prepared.body).unwrap();
    assert_eq!(body["stream"], false);
    assert!(body.get("stream_options").is_none());
}

#[test]
fn completions_adapter_cache_key_ignores_volatile_messages_but_tracks_shape() {
    let binding = completions_binding("standard");
    let request = |message: &str, model: &str| {
        let mut request =
            ModelRequestInput::new(model, vec![ModelMessage::text(MessageRole::User, message)]);
        request.cache = CacheIntent {
            enabled: true,
            namespace: Some("chat".into()),
            retention: None,
            stable_prefix: Some(StablePrefixMetadata { segment_count: 1 }),
        };
        request
    };
    let key = |request: &ModelRequestInput| {
        let body: Value = serde_json::from_slice(
            &binding
                .prepare_request(request)
                .expect("cache request")
                .body,
        )
        .unwrap();
        body["prompt_cache_key"].as_str().unwrap().to_string()
    };
    let first = key(&request("first volatile message", "chat-model"));
    let second = key(&request("second volatile message", "chat-model"));
    let other_model = key(&request("first volatile message", "other-model"));
    assert_eq!(first, second);
    assert_ne!(first, other_model);
}

#[test]
fn completions_adapter_fragmented_tools_reasoning_usage_and_done() {
    let binding = completions_binding("standard");
    let mut decoder = binding.new_decoder();
    let chunks = [
        sse(
            "message",
            r#"{"choices":[{"index":0,"delta":{"reasoning_content":{"text":"plan"}},"finish_reason":null}]}"#,
        ),
        sse(
            "message",
            r#"{"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"function":{"arguments":"{\"q\":"}}]},"finish_reason":null}]}"#,
        ),
        sse(
            "message",
            r#"{"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"call-1","function":{"name":"search","arguments":"\"rust\"}"}}]},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":10,"completion_tokens":4,"total_tokens":14,"prompt_tokens_details":{"cached_tokens":3,"cache_write_tokens":2},"completion_tokens_details":{"reasoning_tokens":1}}}"#,
        ),
        b"data: [DONE]\n\n".to_vec(),
    ];
    let mut events = Vec::new();
    for chunk in chunks {
        let midpoint = chunk.len() / 2;
        events.extend(decoder.push(&chunk[..midpoint]).unwrap());
        events.extend(decoder.push(&chunk[midpoint..]).unwrap());
    }
    events.extend(decoder.finish().unwrap());
    assert!(matches!(events.last(), Some(ModelEvent::Terminal { .. })));
    let started = events
        .iter()
        .position(|event| matches!(event, ModelEvent::ToolStarted { id, .. } if id == "call-1"))
        .unwrap();
    let argument = events
        .iter()
        .position(
            |event| matches!(event, ModelEvent::ToolArgumentsDelta { id, .. } if id == "call-1"),
        )
        .unwrap();
    assert!(started < argument);
    let reconstructed = events
        .iter()
        .filter_map(|event| match event {
            ModelEvent::ToolArgumentsDelta { id, delta } if id == "call-1" => Some(delta.as_str()),
            _ => None,
        })
        .collect::<String>();
    assert_eq!(reconstructed, r#"{"q":"rust"}"#);
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, ModelEvent::ReasoningDone { .. }))
            .count(),
        1
    );
    assert!(events.iter().any(|event| matches!(
        event,
        ModelEvent::Usage {
            reasoning_tokens: Some(1),
            cached_input_tokens: Some(3),
            ..
        }
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        ModelEvent::Cache {
            read_tokens: 3,
            write_tokens: 2,
            ..
        }
    )));
    assert!(matches!(
        events.last(),
        Some(ModelEvent::Terminal {
            status: TerminalStatus::ToolUse
        })
    ));
}

#[test]
fn completions_adapter_rejects_done_and_invalid_terminal_contracts() {
    let binding = completions_binding("standard");
    let mut no_reason = binding.new_decoder();
    assert!(no_reason.push(b"data: [DONE]\n\n").is_err());

    let mut missing_done = binding.new_decoder();
    missing_done
            .push(
                b"data: {\"id\":\"chatcmpl-1\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
            )
            .unwrap();
    assert!(missing_done.finish().is_err());

    let mut length = binding.new_decoder();
    let events = length
        .push(
            b"data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"partial\"},\"finish_reason\":\"length\"}]}\n\ndata: [DONE]\n\n",
        )
        .unwrap();
    assert!(matches!(
        events.last(),
        Some(ModelEvent::Terminal {
            status: TerminalStatus::Length
        })
    ));

    let mut content_filter = binding.new_decoder();
    let filter_events = content_filter
        .push(
            b"data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"content_filter\"}]}\n\ndata: [DONE]\n\n",
        )
        .unwrap();
    assert!(matches!(
        filter_events.last(),
        Some(ModelEvent::Terminal {
            status: TerminalStatus::ContentFilter
        })
    ));

    let mut post_done = binding.new_decoder();
    post_done
            .push(
                b"data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
            )
            .unwrap();
    assert!(
        post_done
            .push(
                b"data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"late\"},\"finish_reason\":null}]}\n\n",
            )
            .unwrap()
            .is_empty()
    );

    let mut invalid_choice = binding.new_decoder();
    let failure = invalid_choice
        .push(&sse(
            "message",
            r#"{"choices":[{"index":1,"delta":{"content":"x"},"finish_reason":"stop"}]}"#,
        ))
        .unwrap_err();
    assert_eq!(failure.retry_hint, RetryHint::Retryable);
}

#[test]
fn completions_length_terminal_does_not_execute_tool_calls() {
    let binding = completions_binding("standard");
    let mut decoder = binding.new_decoder();
    let events = decoder
        .push(
            b"data: {\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call-1\",\"function\":{\"name\":\"search\",\"arguments\":\"{\\\"q\\\":\\\"rust\\\"}\"}}]},\"finish_reason\":\"length\"}]}\n\ndata: [DONE]\n\n",
        )
        .unwrap();
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, ModelEvent::ToolDone { .. }))
    );
    assert!(matches!(
        events.last(),
        Some(ModelEvent::Terminal {
            status: TerminalStatus::Length
        })
    ));
}

#[test]
fn completions_stream_error_frame_fails_the_attempt() {
    let binding = completions_binding("standard");
    let mut decoder = binding.new_decoder();
    let events = decoder
        .push(
            b"data: {\"error\":{\"type\":\"insufficient_quota\",\"code\":\"insufficient_quota\",\"message\":\"quota exceeded\"}}\n\n",
        )
        .unwrap();
    let Some(ModelEvent::Failure(failure)) = events.last() else {
        panic!("expected a failure event");
    };
    assert_eq!(failure.kind, FailureKind::Http);
    assert_eq!(failure.retry_hint, RetryHint::Never);
    assert_eq!(failure.code.as_deref(), Some("insufficient_quota"));
    assert!(decoder.finish().unwrap().is_empty());

    for (code, expected_retry) in [
        ("insufficient_quota", RetryHint::Never),
        ("billing_hard_limit_reached", RetryHint::Never),
        ("rate_limit_exceeded", RetryHint::Retryable),
    ] {
        let body = serde_json::json!({
            "error": {"status": 429, "code": code, "message": "request rejected"}
        })
        .to_string();
        let failure = binding
            .decode_http_error(429, body.as_bytes(), RetryHint::Retryable)
            .unwrap();
        assert_eq!(failure.kind, FailureKind::RateLimited);
        assert_eq!(failure.status, Some(429));
        assert_eq!(failure.code.as_deref(), Some(code));
        assert_eq!(failure.retry_hint, expected_retry, "HTTP {code}");

        let mut decoder = binding.new_decoder();
        let events = decoder.push(&sse("message", &body)).unwrap();
        let [ModelEvent::Failure(failure)] = events.as_slice() else {
            panic!("expected a failure event");
        };
        assert_eq!(failure.kind, FailureKind::RateLimited);
        assert_eq!(failure.status, Some(429));
        assert_eq!(failure.code.as_deref(), Some(code));
        assert_eq!(failure.retry_hint, expected_retry, "stream {code}");
        assert!(decoder.finish().unwrap().is_empty());
    }
}

#[test]
fn completions_accepts_changing_response_ids() {
    let binding = completions_binding("standard");
    let mut decoder = binding.new_decoder();
    let mut events = decoder
        .push(&sse(
            "message",
            r#"{"id":"chatcmpl-a","choices":[{"index":0,"delta":{"content":"hi"},"finish_reason":null}]}"#,
        ))
        .unwrap();
    events.extend(
        decoder
            .push(&sse(
                "message",
                r#"{"id":"chatcmpl-b","choices":[{"index":0,"delta":{"content":"!"},"finish_reason":"stop"}]}"#,
            ))
            .unwrap(),
    );
    events.extend(decoder.push(b"data: [DONE]\n\n").unwrap());
    let ids = events
        .iter()
        .filter_map(|event| match event {
            ModelEvent::ResponseMetadata { response_id } => Some(response_id.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(ids, vec!["chatcmpl-a"]);
    assert!(matches!(events.last(), Some(ModelEvent::Terminal { .. })));
}

#[test]
fn completions_accepts_tool_id_change_before_started() {
    let binding = completions_binding("standard");
    let mut decoder = binding.new_decoder();
    let mut events = decoder
        .push(&sse(
            "message",
            r#"{"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"call-1","function":{"arguments":"{\"q\":"}}]},"finish_reason":null}]}"#,
        ))
        .unwrap();
    events.extend(
        decoder
            .push(&sse(
                "message",
                r#"{"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"call-2","function":{"name":"search","arguments":"\"rust\"}"}}]},"finish_reason":"tool_calls"}]}"#,
            ))
            .unwrap(),
    );
    events.extend(decoder.push(b"data: [DONE]\n\n").unwrap());
    let started = events
        .iter()
        .filter_map(|event| match event {
            ModelEvent::ToolStarted { id, name } => Some((id.as_str(), name.as_str())),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(started, vec![("call-2", "search")]);
    assert!(matches!(
        events.last(),
        Some(ModelEvent::Terminal {
            status: TerminalStatus::ToolUse
        })
    ));
}

#[test]
fn completions_ignores_empty_id_and_name_on_argument_fragments() {
    let binding = completions_binding("standard");
    let mut decoder = binding.new_decoder();
    let mut events = decoder
        .push(&sse(
            "message",
            r#"{"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"call-1","type":"function","function":{"name":"fs__list","arguments":"{\"path\":"}}]},"finish_reason":null}]}"#,
        ))
        .unwrap();
    events.extend(
        decoder
            .push(&sse(
                "message",
                r#"{"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"","type":"","function":{"name":"","arguments":"\".\"}"}}]},"finish_reason":"tool_calls"}]}"#,
            ))
            .unwrap(),
    );
    events.extend(decoder.push(b"data: [DONE]\n\n").unwrap());

    let started = events
        .iter()
        .filter_map(|event| match event {
            ModelEvent::ToolStarted { id, name } => Some((id.as_str(), name.as_str())),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(started, vec![("call-1", "fs__list")]);
    let done = events
        .iter()
        .filter_map(|event| match event {
            ModelEvent::ToolDone {
                id,
                name,
                arguments,
            } => Some((id.as_str(), name.as_str(), arguments.clone())),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        done,
        vec![("call-1", "fs__list", serde_json::json!({ "path": "." }))]
    );
}

#[test]
fn completions_empty_id_does_not_erase_id_collected_before_started() {
    let binding = completions_binding("standard");
    let mut decoder = binding.new_decoder();
    let mut events = decoder
        .push(&sse(
            "message",
            r#"{"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"call-1","function":{"arguments":"{\"q\":"}}]},"finish_reason":null}]}"#,
        ))
        .unwrap();
    events.extend(
        decoder
            .push(&sse(
                "message",
                r#"{"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"","function":{"name":"search","arguments":"\"rust\"}"}}]},"finish_reason":"tool_calls"}]}"#,
            ))
            .unwrap(),
    );
    events.extend(decoder.push(b"data: [DONE]\n\n").unwrap());

    let started = events
        .iter()
        .filter_map(|event| match event {
            ModelEvent::ToolStarted { id, name } => Some((id.as_str(), name.as_str())),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(started, vec![("call-1", "search")]);
}

#[test]
fn completions_still_rejects_a_different_id_after_started() {
    let binding = completions_binding("standard");
    let mut decoder = binding.new_decoder();
    decoder
        .push(&sse(
            "message",
            r#"{"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"call-1","function":{"name":"search","arguments":"{}"}}]},"finish_reason":null}]}"#,
        ))
        .unwrap();
    let error = decoder
        .push(&sse(
            "message",
            r#"{"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"call-2","function":{"arguments":""}}]},"finish_reason":"tool_calls"}]}"#,
        ))
        .unwrap_err();
    assert_eq!(error.code.as_deref(), Some("invalid_completions_event"));
}

fn structured_schema() -> super::super::StructuredOutputSchema {
    super::super::StructuredOutputSchema {
        name: "demo".into(),
        strict: true,
        schema: serde_json::json!({
            "type": "object",
            "properties": {"ok": {"type": "boolean"}},
            "required": ["ok"],
            "additionalProperties": false
        }),
    }
}

fn structured_request() -> ModelRequestInput {
    let mut request = ModelRequestInput::new(
        "structured",
        vec![ModelMessage::text(MessageRole::User, "hello")],
    );
    request.generation.structured_output = Some(super::super::StructuredOutput::JsonSchema(
        structured_schema(),
    ));
    request
}

#[test]
fn structured_output_maps_to_each_protocol_contract() {
    let (capabilities, mut generation) = all_support();
    generation.structured_output = Some(super::super::StructuredOutputSupport::JsonSchema);
    let request = structured_request();

    let responses = binding("standard", capabilities.clone(), generation.clone());
    let body: Value =
        serde_json::from_slice(&responses.prepare_request(&request).unwrap().body).unwrap();
    assert_eq!(body["text"]["format"]["type"], "json_schema");
    assert_eq!(body["text"]["format"]["name"], "demo");
    assert_eq!(body["text"]["format"]["strict"], true);

    let completions =
        completions_binding_with("standard", capabilities.clone(), generation.clone());
    let body: Value =
        serde_json::from_slice(&completions.prepare_request(&request).unwrap().body).unwrap();
    assert_eq!(body["response_format"]["type"], "json_schema");
    assert_eq!(body["response_format"]["json_schema"]["name"], "demo");
    assert_eq!(body["response_format"]["json_schema"]["strict"], true);

    let anthropic = anthropic_binding_with(
        r#"anthropic_thinking = { mode = "adaptive" }"#,
        capabilities.clone(),
        generation.clone(),
    )
    .unwrap();
    let body: Value =
        serde_json::from_slice(&anthropic.prepare_request(&request).unwrap().body).unwrap();
    assert_eq!(body["output_config"]["format"]["type"], "json_schema");
    assert!(body["output_config"].get("effort").is_none());
    assert_eq!(
        body["output_config"]["format"]["schema"],
        structured_schema().schema
    );
    assert!(body["output_config"]["format"].get("name").is_none());
    assert!(body["output_config"]["format"].get("strict").is_none());

    let google = google_binding_with(capabilities, generation);
    let body: Value =
        serde_json::from_slice(&google.prepare_request(&request).unwrap().body).unwrap();
    assert_eq!(
        body["generationConfig"]["responseMimeType"],
        "application/json"
    );
    assert_eq!(
        body["generationConfig"]["responseFormat"]["text"]["schema"],
        structured_schema().schema
    );
    assert_eq!(
        body["generationConfig"]["responseFormat"]["text"]["mimeType"],
        "APPLICATION_JSON"
    );
    assert!(body["generationConfig"].get("responseJsonSchema").is_none());
    assert!(body["generationConfig"].get("responseSchema").is_none());
}

#[test]
fn json_object_maps_to_text_and_response_format_and_anthropic_rejects_it() {
    let (capabilities, mut generation) = all_support();
    generation.structured_output = Some(super::super::StructuredOutputSupport::JsonObject);
    let mut request = ModelRequestInput::new(
        "structured",
        vec![ModelMessage::text(MessageRole::User, "hello")],
    );
    request.generation.structured_output = Some(super::super::StructuredOutput::JsonObject);

    let responses = binding("standard", capabilities.clone(), generation.clone());
    let body: Value =
        serde_json::from_slice(&responses.prepare_request(&request).unwrap().body).unwrap();
    assert_eq!(body["text"]["format"]["type"], "json_object");

    let completions =
        completions_binding_with("standard", capabilities.clone(), generation.clone());
    let body: Value =
        serde_json::from_slice(&completions.prepare_request(&request).unwrap().body).unwrap();
    assert_eq!(body["response_format"]["type"], "json_object");

    let google = google_binding_with(capabilities.clone(), generation.clone());
    let body: Value =
        serde_json::from_slice(&google.prepare_request(&request).unwrap().body).unwrap();
    assert_eq!(
        body["generationConfig"]["responseMimeType"],
        "application/json"
    );
    assert!(body["generationConfig"].get("responseJsonSchema").is_none());
    assert!(body["generationConfig"].get("responseSchema").is_none());
    assert!(body["generationConfig"].get("responseFormat").is_none());

    let anthropic = anthropic_binding_with("", capabilities, generation).unwrap();
    let error = anthropic.prepare_request(&request).unwrap_err();
    assert_eq!(error.code.as_deref(), Some("unsupported_request_field"));
}

#[test]
fn structured_output_requires_a_declared_capability() {
    let (capabilities, generation) = all_support();
    let request = structured_request();
    let prepared = [
        binding("standard", capabilities.clone(), generation.clone()).prepare_request(&request),
        completions_binding_with("standard", capabilities.clone(), generation.clone())
            .prepare_request(&request),
        anthropic_binding_with("", capabilities, generation)
            .unwrap()
            .prepare_request(&request),
    ];
    for result in prepared {
        let error = result.unwrap_err();
        assert_eq!(error.code.as_deref(), Some("unsupported_request_field"));
    }
}

#[test]
fn responses_websocket_frame_preserves_structured_output() {
    let (capabilities, mut generation) = all_support();
    generation.structured_output = Some(super::super::StructuredOutputSupport::JsonSchema);
    let binding = binding("standard", capabilities, generation);
    let request = binding.prepare_request(&structured_request()).unwrap();
    let frame: Value =
        serde_json::from_slice(&binding.websocket_frame(&request, None, None).unwrap()).unwrap();
    assert_eq!(frame["text"]["format"]["type"], "json_schema");
    assert_eq!(frame["text"]["format"]["name"], "demo");
    assert!(frame.get("background").is_none());
}

#[test]
fn openai_cache_keys_never_exceed_64_chars() {
    let completions = completions_binding("standard");
    let mut comp_req = ModelRequestInput::new(
        "chat-model",
        vec![ModelMessage::text(MessageRole::User, "hi")],
    );
    comp_req.cache.enabled = true;
    comp_req.cache.namespace = Some("x".repeat(64));
    let comp_body: Value =
        serde_json::from_slice(&completions.prepare_request(&comp_req).unwrap().body).unwrap();
    let comp_key = comp_body["prompt_cache_key"].as_str().unwrap();
    assert!(comp_key.len() <= 64);

    let mut short_req = comp_req.clone();
    short_req.cache.namespace = Some("chat".into());
    let short_body: Value =
        serde_json::from_slice(&completions.prepare_request(&short_req).unwrap().body).unwrap();
    let short_key = short_body["prompt_cache_key"].as_str().unwrap();
    assert!(short_key.len() <= 64);
    assert!(short_key.starts_with("chat:standard:route:"));

    let (capabilities, generation) = all_support();
    let responses = binding("standard", capabilities, generation);
    let mut resp_req = ModelRequestInput::new(
        "gpt-responses",
        vec![ModelMessage::text(MessageRole::User, "hi")],
    );
    resp_req.cache.enabled = true;
    resp_req.cache.namespace = Some("n".repeat(64));
    let resp_body: Value =
        serde_json::from_slice(&responses.prepare_request(&resp_req).unwrap().body).unwrap();
    let resp_key = resp_body["prompt_cache_key"].as_str().unwrap();
    assert!(resp_key.len() <= 64);
}

#[test]
fn completions_pure_image_tool_result_serializes_empty_string_content() {
    let binding = completions_binding("standard");
    let mut request = ModelRequestInput::new(
        "chat-model",
        vec![
            ModelMessage {
                role: MessageRole::Assistant,
                content: vec![ContentPart::ToolCall {
                    id: "call-1".into(),
                    name: "shot".into(),
                    arguments: serde_json::json!({}),
                }],
            },
            ModelMessage {
                role: MessageRole::Tool,
                content: vec![ContentPart::ToolResult {
                    id: "call-1".into(),
                    content: vec![ContentPart::Image {
                        media_type: "image/png".into(),
                        data: vec![1, 2, 3],
                    }],
                }],
            },
        ],
    );
    request.message_origins = vec!["assistant".into(), "tool".into()];
    let body: Value =
        serde_json::from_slice(&binding.prepare_request(&request).unwrap().body).unwrap();
    assert_eq!(body["messages"][1]["role"], "tool");
    assert_eq!(body["messages"][1]["content"], "");
    assert_eq!(body["messages"][2]["role"], "user");
    assert_eq!(body["messages"][2]["content"][0]["type"], "image_url");
}

#[test]
fn completions_decoder_handles_refusal_deepseek_cache_and_http_errors() {
    let binding = completions_binding("standard");
    let mut refusal = binding.new_decoder();
    let mut refusal_events = refusal
        .push(
            b"data: {\"choices\":[{\"index\":0,\"delta\":{\"refusal\":\"cannot comply\"},\"finish_reason\":\"refusal\"}]}\n\ndata: [DONE]\n\n",
        )
        .unwrap();
    refusal_events.extend(refusal.finish().unwrap());
    assert!(
        refusal_events.iter().any(
            |event| matches!(event, ModelEvent::TextDelta { text } if text == "cannot comply")
        )
    );
    assert!(matches!(
        refusal_events.last(),
        Some(ModelEvent::Terminal {
            status: TerminalStatus::Refusal
        })
    ));

    let mut deepseek_cache = completions_binding("deepseek").new_decoder();
    let mut cache_events = deepseek_cache
        .push(
            b"data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":100,\"completion_tokens\":5,\"total_tokens\":105,\"prompt_cache_hit_tokens\":80}}\n\ndata: [DONE]\n\n",
        )
        .unwrap();
    cache_events.extend(deepseek_cache.finish().unwrap());
    assert!(cache_events.iter().any(|event| matches!(
        event,
        ModelEvent::Usage {
            cached_input_tokens: Some(80),
            ..
        }
    )));
    assert!(cache_events.iter().any(|event| matches!(
        event,
        ModelEvent::Cache {
            hit: true,
            read_tokens: 80,
            write_tokens: 0
        }
    )));

    let auth_err = binding
        .decode_http_error(
            401,
            br#"{"error":{"code":"invalid_api_key","message":"bad key"}}"#,
            RetryHint::Retryable,
        )
        .unwrap();
    assert_eq!(auth_err.kind, FailureKind::Authentication);
    assert_eq!(auth_err.retry_hint, RetryHint::Never);
}

#[test]
fn responses_replays_reasoning_with_summary_and_decodes_incomplete_refusal() {
    let (capabilities, generation) = all_support();
    let deepseek = binding("deepseek", capabilities.clone(), generation.clone());
    let mut input = ModelRequestInput::new(
        "deepseek-reasoner",
        vec![ModelMessage {
            role: MessageRole::Assistant,
            content: vec![
                ContentPart::Reasoning {
                    item_id: "r1".into(),
                    text: "think first".into(),
                    replay: None,
                },
                ContentPart::Text("answer second".into()),
            ],
        }],
    );
    input.message_origins = vec!["assistant".into()];
    let body: Value =
        serde_json::from_slice(&deepseek.prepare_request(&input).unwrap().body).unwrap();
    assert_eq!(body["input"][0]["type"], "reasoning");
    assert_eq!(body["input"][1]["role"], "assistant");

    let standard = binding("standard", capabilities, generation);
    let mut decoder = standard.new_decoder();
    let mut events = decoder
        .push(&sse(
            "response.output_item.added",
            r#"{"type":"response.output_item.added","item":{"type":"reasoning","id":"r1"}}"#,
        ))
        .unwrap();
    events.extend(
        decoder
            .push(&sse(
                "response.output_item.done",
                r#"{"type":"response.output_item.done","item":{"type":"reasoning","id":"r1","encrypted_content":"enc"}}"#,
            ))
            .unwrap(),
    );
    events.extend(
        decoder
            .push(&sse(
                "response.refusal.delta",
                r#"{"type":"response.refusal.delta","delta":"sorry"}"#,
            ))
            .unwrap(),
    );
    events.extend(
        decoder
            .push(&sse(
                "response.refusal.done",
                r#"{"type":"response.refusal.done","refusal":"sorry"}"#,
            ))
            .unwrap(),
    );
    events.extend(
        decoder
            .push(&sse(
                "response.incomplete",
                r#"{"type":"response.incomplete","response":{"status":"incomplete","incomplete_details":{"reason":"max_output_tokens"}}}"#,
            ))
            .unwrap(),
    );
    events.extend(decoder.finish().unwrap());
    let replay = events
        .iter()
        .find_map(|event| match event {
            ModelEvent::ReasoningDone {
                replay: Some(replay),
                ..
            } => Some(replay),
            _ => None,
        })
        .unwrap();
    assert_eq!(replay.payload["summary"], serde_json::json!([]));
    assert!(replay.payload.get("content").is_none());
    input.messages[0].content[0] = ContentPart::Reasoning {
        item_id: "r1".into(),
        text: String::new(),
        replay: Some(replay.clone()),
    };
    let body: Value =
        serde_json::from_slice(&standard.prepare_request(&input).unwrap().body).unwrap();
    assert_eq!(body["input"][0], replay.payload);
    assert!(
        events
            .iter()
            .any(|event| matches!(event, ModelEvent::TextDelta { text } if text == "sorry"))
    );
    assert!(matches!(
        events.last(),
        Some(ModelEvent::Terminal {
            status: TerminalStatus::Length
        })
    ));

    let mut filtered = standard.new_decoder();
    let filtered_events = filtered
        .push(&sse(
            "response.incomplete",
            r#"{"type":"response.incomplete","response":{"status":"incomplete","incomplete_details":{"reason":"content_filter"}}}"#,
        ))
        .unwrap();
    assert!(matches!(
        filtered_events.last(),
        Some(ModelEvent::Terminal {
            status: TerminalStatus::ContentFilter
        })
    ));
}

#[test]
fn standard_request_golden_maps_controls_messages_generation_and_cache() {
    let (capabilities, generation) = all_support();
    let binding = binding("standard", capabilities, generation);
    let mut request = ModelRequestInput::new(
        "gpt-responses",
        vec![ModelMessage::text(MessageRole::User, "hello")],
    );
    request.segments = vec![
        ControlSegment::system("system one"),
        ControlSegment::system("system two"),
        ControlSegment {
            kind: ControlSegmentKind::Developer,
            text: "developer".into(),
        },
    ];
    request.generation = GenerationSettings {
        temperature: Some(0.2),
        top_p: Some(0.8),
        max_output_tokens: Some(42),
        stop_sequences: Vec::new(),
        reasoning: ReasoningIntent {
            enabled: true,
            effort: Some(super::super::ReasoningEffort::High),
        },
        summary: Some(ReasoningSummary::Concise),
        verbosity: Some(Verbosity::Low),
        parallel_tool_calls: Some(true),
        service_tier: Some(crate::fast_mode::FastModeTier::Fast),
        structured_output: None,
    };
    request.cache = CacheIntent {
        enabled: true,
        namespace: Some("golden".into()),
        retention: Some(CacheRetention::TwentyFourHours),
        stable_prefix: Some(StablePrefixMetadata { segment_count: 2 }),
    };
    let body: Value =
        serde_json::from_slice(&binding.prepare_request(&request).unwrap().body).unwrap();
    assert_eq!(body["instructions"], "system one\n\nsystem two");
    assert_eq!(body["input"][0]["role"], "developer");
    assert_eq!(body["service_tier"], "fast");
    assert_eq!(body["prompt_cache_key"], "golden:standard:route");
    assert_eq!(body["prompt_cache_retention"], "24h");
    assert_eq!(body["reasoning"]["effort"], "high");
}

#[test]
fn responses_request_uses_role_appropriate_text_blocks() {
    let (capabilities, generation) = all_support();
    let binding = binding("standard", capabilities, generation);
    let request = ModelRequestInput::new(
        "gpt-responses",
        vec![
            ModelMessage::text(MessageRole::User, "question"),
            ModelMessage::text(MessageRole::Assistant, "answer"),
        ],
    );

    let body: Value =
        serde_json::from_slice(&binding.prepare_request(&request).unwrap().body).unwrap();

    assert_eq!(body["input"][0]["content"][0]["type"], "input_text");
    assert_eq!(body["input"][1]["content"][0]["type"], "output_text");
}

#[test]
fn responses_tool_outputs_use_string_for_text_and_blocks_for_images() {
    let (capabilities, generation) = all_support();
    let binding = binding("standard", capabilities, generation);
    let request = ModelRequestInput {
        control: super::super::RequestControl::new("model"),
        segments: vec![],
        segment_origins: vec![],
        messages: vec![
            ModelMessage {
                role: MessageRole::Tool,
                content: vec![ContentPart::ToolResult {
                    id: "call-text".into(),
                    content: vec![ContentPart::Text(r#"{"ok":true}"#.into())],
                }],
            },
            ModelMessage {
                role: MessageRole::Tool,
                content: vec![ContentPart::ToolResult {
                    id: "call-image".into(),
                    content: vec![
                        ContentPart::Text(r#"{"ok":true}"#.into()),
                        ContentPart::Image {
                            media_type: "image/png".into(),
                            data: vec![1, 2, 3],
                        },
                    ],
                }],
            },
        ],
        message_origins: vec!["text-output".into(), "image-output".into()],
        tools: vec![],
        generation: GenerationSettings::default(),
        cache: CacheIntent::default(),
    };

    let body: Value =
        serde_json::from_slice(&binding.prepare_request(&request).unwrap().body).unwrap();
    assert_eq!(body["input"][0]["type"], "function_call_output");
    assert_eq!(body["input"][0]["output"], r#"{"ok":true}"#);
    assert_eq!(body["input"][1]["type"], "function_call_output");
    assert!(body["input"][1]["output"].is_array());
    assert_eq!(body["input"][1]["output"][0]["type"], "input_text");
    assert_eq!(body["input"][1]["output"][1]["type"], "input_image");
}

#[test]
fn completions_translates_tool_result_images_to_user_image_message() {
    let binding = completions_binding("deepseek");
    let request = ModelRequestInput {
        control: super::super::RequestControl::new("deepseek-flash"),
        segments: vec![],
        segment_origins: vec![],
        messages: vec![ModelMessage {
            role: MessageRole::Tool,
            content: vec![ContentPart::ToolResult {
                id: "call-image".into(),
                content: vec![
                    ContentPart::Text("image metadata".into()),
                    ContentPart::Image {
                        media_type: "image/png".into(),
                        data: vec![1, 2, 3],
                    },
                ],
            }],
        }],
        message_origins: vec!["tool-output".into()],
        tools: vec![],
        generation: GenerationSettings::default(),
        cache: CacheIntent::default(),
    };
    let body: Value =
        serde_json::from_slice(&binding.prepare_request(&request).unwrap().body).unwrap();
    assert_eq!(body["messages"][0]["role"], "tool");
    assert_eq!(body["messages"][0]["content"], "image metadata");
    assert_eq!(body["messages"][1]["role"], "user");
    assert_eq!(body["messages"][1]["content"][0]["type"], "image_url");
    assert_eq!(
        body["messages"][1]["content"][0]["image_url"]["url"],
        "data:image/png;base64,AQID"
    );
}

#[test]
fn completions_keeps_all_tool_messages_before_translated_images() {
    let binding = completions_binding("deepseek");
    let request = ModelRequestInput {
        control: super::super::RequestControl::new("deepseek-flash"),
        segments: vec![],
        segment_origins: vec![],
        messages: vec![
            ModelMessage {
                role: MessageRole::Assistant,
                content: vec![
                    ContentPart::ToolCall {
                        id: "call-1".into(),
                        name: "read".into(),
                        arguments: serde_json::json!({}),
                    },
                    ContentPart::ToolCall {
                        id: "call-2".into(),
                        name: "read".into(),
                        arguments: serde_json::json!({}),
                    },
                    ContentPart::ToolCall {
                        id: "call-3".into(),
                        name: "read".into(),
                        arguments: serde_json::json!({}),
                    },
                ],
            },
            ModelMessage {
                role: MessageRole::Tool,
                content: vec![ContentPart::ToolResult {
                    id: "call-1".into(),
                    content: vec![
                        ContentPart::Text("first".into()),
                        ContentPart::Image {
                            media_type: "image/png".into(),
                            data: vec![1],
                        },
                    ],
                }],
            },
            ModelMessage {
                role: MessageRole::Tool,
                content: vec![ContentPart::ToolResult {
                    id: "call-2".into(),
                    content: vec![
                        ContentPart::Text("second".into()),
                        ContentPart::Image {
                            media_type: "image/png".into(),
                            data: vec![2],
                        },
                    ],
                }],
            },
            ModelMessage {
                role: MessageRole::Tool,
                content: vec![ContentPart::ToolResult {
                    id: "call-3".into(),
                    content: vec![ContentPart::Text("third".into())],
                }],
            },
        ],
        message_origins: vec![
            "assistant".into(),
            "tool-1".into(),
            "tool-2".into(),
            "tool-3".into(),
        ],
        tools: vec![],
        generation: GenerationSettings::default(),
        cache: CacheIntent::default(),
    };
    let prepared = binding.prepare_request(&request).unwrap();
    let body: Value = serde_json::from_slice(&prepared.body).unwrap();
    binding.inspect_prepared_request(&prepared, None).unwrap();
    assert_eq!(body["messages"][0]["role"], "assistant");
    assert_eq!(body["messages"][1]["role"], "tool");
    assert_eq!(body["messages"][1]["content"], "first");
    assert_eq!(body["messages"][2]["role"], "tool");
    assert_eq!(body["messages"][2]["content"], "second");
    assert_eq!(body["messages"][3]["role"], "tool");
    assert_eq!(body["messages"][3]["content"], "third");
    assert_eq!(body["messages"][4]["role"], "user");
    assert_eq!(body["messages"][4]["content"].as_array().unwrap().len(), 2);
    assert_eq!(
        prepared.prompt_unit_origins,
        vec![
            vec!["assistant".to_string()],
            vec!["tool-1".to_string()],
            vec!["tool-2".to_string()],
            vec!["tool-3".to_string()],
            vec!["tool-1".to_string(), "tool-2".to_string()],
        ]
    );
}

#[test]
fn deepseek_replay_is_before_tool_call_and_images_and_tools_are_typed() {
    let (capabilities, generation) = all_support();
    let binding = binding("deepseek", capabilities, generation);
    let replay = OpaqueReplayState::new(
        "responses.reasoning.deepseek",
        1,
        ReplayProducer::new(ReplayScope::Profile, &identity("deepseek")),
        serde_json::json!({"type":"reasoning","id":"r1","encrypted_content":"opaque"}),
    );
    let request = ModelRequestInput {
        control: super::super::RequestControl::new("deepseek-reasoner"),
        segments: vec![],
        segment_origins: vec![],
        messages: vec![
            ModelMessage {
                role: MessageRole::Assistant,
                content: vec![
                    ContentPart::Reasoning {
                        item_id: "r1".into(),
                        text: "thought".into(),
                        replay: Some(replay),
                    },
                    ContentPart::ToolCall {
                        id: "call-1".into(),
                        name: "search".into(),
                        arguments: serde_json::json!({"q":"rust"}),
                    },
                ],
            },
            ModelMessage::user_image("image/png", vec![1, 2, 3]),
        ],
        message_origins: vec!["assistant".into(), "image".into()],
        tools: vec![ToolDefinition::new(
            "search",
            "Search",
            serde_json::json!({"type":"object","additionalProperties":false}),
        )],
        generation: GenerationSettings::default(),
        cache: CacheIntent::default(),
    };
    let body: Value =
        serde_json::from_slice(&binding.prepare_request(&request).unwrap().body).unwrap();
    assert_eq!(body["input"][0]["type"], "reasoning");
    assert_eq!(body["input"][1]["type"], "function_call");
    assert_eq!(body["input"][2]["content"][0]["type"], "input_image");
    assert_eq!(body["tools"][0]["type"], "function");
}

#[test]
fn decoder_handles_chunked_reasoning_tools_usage_cache_and_terminal() {
    let (capabilities, generation) = all_support();
    let binding = binding("standard", capabilities, generation);
    let mut decoder = binding.new_decoder();
    let chunks = [
        sse(
            "response.output_item.added",
            r#"{"type":"response.output_item.added","item":{"type":"reasoning","id":"r1"}}"#,
        ),
        sse(
            "response.reasoning_summary_text.delta",
            r#"{"type":"response.reasoning_summary_text.delta","item_id":"r1","summary_index":0,"delta":"think"}"#,
        ),
        sse(
            "response.reasoning_summary_text.done",
            r#"{"type":"response.reasoning_summary_text.done","item_id":"r1","summary_index":0,"text":"think"}"#,
        ),
        sse(
            "response.reasoning_summary_text.delta",
            r#"{"type":"response.reasoning_summary_text.delta","item_id":"r1","summary_index":1,"delta":"plan"}"#,
        ),
        sse(
            "response.reasoning_summary_text.done",
            r#"{"type":"response.reasoning_summary_text.done","item_id":"r1","summary_index":1,"text":"plan"}"#,
        ),
        sse(
            "response.output_item.done",
            r#"{"type":"response.output_item.done","item":{"type":"reasoning","id":"r1","encrypted_content":"enc","summary":[{"type":"summary_text","text":"think"},{"type":"summary_text","text":"plan"}],"content":[]}}"#,
        ),
        sse(
            "response.output_item.added",
            r#"{"type":"response.output_item.added","item":{"type":"function_call","id":"item-c1","call_id":"c1","name":"search"}}"#,
        ),
        sse(
            "response.function_call_arguments.delta",
            r#"{"type":"response.function_call_arguments.delta","item_id":"item-c1","delta":"{\"q\":"}"#,
        ),
        sse(
            "response.function_call_arguments.done",
            r#"{"type":"response.function_call_arguments.done","item_id":"item-c1","arguments":"{\"q\":\"rust\"}"}"#,
        ),
        sse(
            "response.output_item.done",
            r#"{"type":"response.output_item.done","item":{"type":"function_call","id":"item-c1","call_id":"c1","name":"search","arguments":"{\"q\":\"rust\"}"}}"#,
        ),
        sse(
            "response.completed",
            r#"{"type":"response.completed","response":{"status":"completed","usage":{"input_tokens":10,"output_tokens":4,"input_tokens_details":{"cached_tokens":6}}}}"#,
        ),
    ];
    let mut events = Vec::new();
    for chunk in chunks {
        let midpoint = chunk.len() / 2;
        events.extend(decoder.push(&chunk[..midpoint]).unwrap());
        events.extend(decoder.push(&chunk[midpoint..]).unwrap());
    }
    events.extend(decoder.finish().unwrap());
    assert!(
        events.iter().any(
            |event| matches!(event, ModelEvent::ReasoningStarted { item_id } if item_id == "r1")
        )
    );
    assert!(events.iter().any(|event| matches!(
        event,
        ModelEvent::ReasoningDone {
            item_id,
            text,
            replay: Some(replay),
        } if item_id == "r1"
            && text == "think\n\nplan"
            && replay.payload["encrypted_content"] == "enc"
            && replay.payload["summary"].as_array().is_some()
    )));
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, ModelEvent::ReasoningDone { .. }))
            .count(),
        1
    );
    assert!(events.iter().any(|event| matches!(
        event,
        ModelEvent::ReasoningSummaryDelta {
            item_id,
            summary_index: 1,
            text,
        } if item_id == "r1" && text == "plan"
    )));
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, ModelEvent::ReasoningSummaryDone { .. }))
            .count(),
        2
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, ModelEvent::ToolDone { id, .. } if id == "c1"))
            .count(),
        1
    );
    assert!(events.iter().any(|event| matches!(
        event,
        ModelEvent::Cache {
            hit: true,
            read_tokens: 6,
            ..
        }
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        ModelEvent::Terminal {
            status: TerminalStatus::Completed
        }
    )));
}

#[test]
fn decoder_rejects_incomplete_or_contradictory_output_items() {
    let (capabilities, generation) = all_support();
    let binding = binding("standard", capabilities, generation);

    let mut incomplete_reasoning = binding.new_decoder();
    incomplete_reasoning
        .push(&sse(
            "response.output_item.added",
            r#"{"type":"response.output_item.added","item":{"type":"reasoning","id":"r1"}}"#,
        ))
        .unwrap();
    let error = incomplete_reasoning
        .push(&sse(
            "response.completed",
            r#"{"type":"response.completed","response":{"status":"completed"}}"#,
        ))
        .unwrap_err();
    assert!(error.detail().contains("incomplete output items"));

    let mut contradictory_tool = binding.new_decoder();
    contradictory_tool
            .push(&sse(
                "response.output_item.added",
                r#"{"type":"response.output_item.added","item":{"type":"function_call","id":"item-c1","call_id":"c1","name":"search"}}"#,
            ))
            .unwrap();
    contradictory_tool
            .push(&sse(
                "response.function_call_arguments.done",
                r#"{"type":"response.function_call_arguments.done","item_id":"item-c1","name":"search","arguments":"{\"q\":\"rust\"}"}"#,
            ))
            .unwrap();
    let error = contradictory_tool
            .push(&sse(
                "response.output_item.done",
                r#"{"type":"response.output_item.done","item":{"type":"function_call","id":"item-c1","call_id":"c1","name":"search","arguments":"{\"q\":\"go\"}"}}"#,
            ))
            .unwrap_err();
    assert!(error.detail().contains("arguments changed"));
    assert_eq!(error.retry_hint, RetryHint::Retryable);
}

#[test]
fn decoder_reports_malformed_failed_error_incomplete_and_missing_terminal() {
    let (capabilities, generation) = all_support();
    let binding = binding("standard", capabilities, generation);
    let mut malformed = binding.new_decoder();
    assert_eq!(
        malformed
            .push(b"data: {bad\n\n")
            .unwrap_err()
            .code
            .as_deref(),
        Some("malformed_json")
    );

    let mut failed = binding.new_decoder();
    let events = failed.push(&sse("response.failed", r#"{"type":"response.failed","response":{"error":{"code":"server_error","message":"nope"}}}"#)).unwrap();
    assert!(matches!(events.as_slice(), [ModelEvent::Failure(_)]));
    assert!(failed.finish().is_ok());

    let mut overloaded = binding.new_decoder();
    let events = overloaded.push(&sse("error", r#"{"type":"error","error":{"code":"server_is_overloaded","message":"Our servers are currently overloaded. Please try again later."}}"#)).unwrap();
    let ModelEvent::Failure(failure) = &events[0] else {
        panic!("expected overload failure");
    };
    assert_eq!(failure.code.as_deref(), Some("server_is_overloaded"));
    assert_eq!(failure.retry_hint, RetryHint::Retryable);
    assert!(overloaded.finish().is_ok());

    let mut incomplete = binding.new_decoder();
    let events = incomplete
        .push(&sse(
            "response.incomplete",
            r#"{"type":"response.incomplete","response":{"status":"incomplete"}}"#,
        ))
        .unwrap();
    assert!(matches!(
        events.as_slice(),
        [ModelEvent::Terminal {
            status: TerminalStatus::Incomplete
        }]
    ));

    let mut missing = binding.new_decoder();
    missing
        .push(&sse(
            "response.output_text.delta",
            r#"{"type":"response.output_text.delta","delta":"x"}"#,
        ))
        .unwrap();
    assert_eq!(
        missing.finish().unwrap_err().code.as_deref(),
        Some("missing_terminal_event")
    );
}

#[test]
fn sse_framer_events_do_not_depend_on_chunk_boundaries_or_newline_style() {
    let source = "event: a\r\ndata: one\r\ndata: two\r\n\r\ndata: three\n\n";

    let mut byte_wise = IncrementalSseFramer::new();
    let mut events = Vec::new();
    for byte in source.as_bytes() {
        events.extend(byte_wise.push(&[*byte]).expect("push byte"));
    }
    events.extend(byte_wise.finish().expect("finish"));

    let mut whole = IncrementalSseFramer::new();
    let mut once = whole.push(source.as_bytes()).expect("push whole");
    once.extend(whole.finish().expect("finish"));

    assert_eq!(events, once);
    assert_eq!(once.len(), 2);
    assert_eq!(once[0].event.as_deref(), Some("a"));
    assert_eq!(once[0].data, "one\ntwo");
    assert_eq!(once[1].event, None);
    assert_eq!(once[1].data, "three");
}

fn google_binding() -> Arc<dyn ProtocolBinding> {
    let (capabilities, generation) = all_support();
    google_binding_with(capabilities, generation)
}

fn google_binding_with(
    capabilities: RouteCapabilities,
    generation: GenerationSupport,
) -> Arc<dyn ProtocolBinding> {
    GoogleAdapter::new()
        .bind(ProtocolBindInput::new(
            BindingIdentity::new(
                ProtocolId::new("google").unwrap(),
                super::super::ProfileIdentity::new("google-profile").unwrap(),
                super::super::RouteIdentity::new("route").unwrap(),
            ),
            "https://gemini.test",
            BindingFlavor::new("standard").unwrap(),
            super::super::ProfileSettings::default(),
            super::super::ProtocolSettings::default(),
            capabilities,
            generation,
        ))
        .unwrap()
}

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

fn google_stream(event: &str) -> Vec<u8> {
    sse("", event)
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
            effort: Some(super::super::ReasoningEffort::High),
        },
        ..GenerationSettings::default()
    };

    let request = binding.prepare_request(&input).unwrap();
    assert_eq!(
        request.url,
        "https://gemini.test/gemini-4-neon:streamGenerateContent?alt=sse"
    );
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
fn google_request_maps_tool_names_and_replays_thought_signature() {
    let binding = google_binding();
    let mut input = google_input();
    input.messages.push(ModelMessage {
        role: MessageRole::Assistant,
        content: vec![
            ContentPart::Reasoning {
                item_id: "google-thought-1".into(),
                text: String::new(),
                replay: Some(google_replay_state("google-call-1", "SIG")),
            },
            ContentPart::ToolCall {
                id: "google-call-1".into(),
                name: "fs__read".into(),
                arguments: serde_json::json!({"path": "/tmp/x"}),
            },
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
    input.control.stream = false;
    assert!(binding.prepare_request(&input).is_err());
}

#[test]
fn google_adapter_requires_standard_flavor_and_empty_settings() {
    let (capabilities, generation) = all_support();
    let flavor_error = GoogleAdapter::new()
        .bind(ProtocolBindInput::new(
            BindingIdentity::new(
                ProtocolId::new("google").unwrap(),
                super::super::ProfileIdentity::new("google-profile").unwrap(),
                super::super::RouteIdentity::new("route").unwrap(),
            ),
            "https://gemini.test",
            BindingFlavor::new("deepseek").unwrap(),
            super::super::ProfileSettings::default(),
            super::super::ProtocolSettings::default(),
            capabilities.clone(),
            generation.clone(),
        ))
        .err()
        .expect("non-standard flavor is rejected");
    assert_eq!(
        flavor_error.code.as_deref(),
        Some("unsupported_google_flavor")
    );

    let settings =
        super::super::ProtocolSettings::new(toml::from_str::<toml::Value>("unknown = 1").unwrap());
    let settings_error = GoogleAdapter::new()
        .bind(ProtocolBindInput::new(
            BindingIdentity::new(
                ProtocolId::new("google").unwrap(),
                super::super::ProfileIdentity::new("google-profile").unwrap(),
                super::super::RouteIdentity::new("route").unwrap(),
            ),
            "https://gemini.test",
            BindingFlavor::new("standard").unwrap(),
            super::super::ProfileSettings::default(),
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
    let mut decoder = binding.new_decoder();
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
                    "usageMetadata": {"promptTokenCount": 11, "candidatesTokenCount": 3, "totalTokenCount": 14, "thoughtsTokenCount": 5}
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
                    "usageMetadata": {"promptTokenCount": 11, "candidatesTokenCount": 3, "totalTokenCount": 14}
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
            total_tokens: 14,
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
    let mut decoder = binding.new_decoder();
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
    let mut decoder = binding.new_decoder();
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
fn google_decoder_uses_server_call_id_and_unique_synthetic_ids() {
    let binding = google_binding();
    let mut first = binding.new_decoder();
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

    let mut second = binding.new_decoder();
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
                replay: Some(google_replay_state("google-call-1", "SIG_A")),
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
                replay: Some(google_replay_state("google-call-1", "SIG_B")),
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

    let mut decoder = binding.new_decoder();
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
        let mut decoder = binding.new_decoder();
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

    let mut decoder = binding.new_decoder();
    decoder
        .push(&google_stream(
            &serde_json::json!({"candidates": [{"content": {"parts": [{"text": "hi"}]}}]})
                .to_string(),
        ))
        .unwrap();
    let failure = decoder.finish().unwrap_err();
    assert_eq!(failure.code.as_deref(), Some("missing_finish_reason"));
}

#[test]
fn anthropic_replay_drops_thinking_blocks_without_signatures() {
    let blocks = parse_anthropic_replay(&serde_json::json!([
        {"type": "thinking", "thinking": "one", "signature": ""},
        {"type": "thinking", "thinking": "two", "signature": "sig"},
        {"type": "thinking", "thinking": "", "signature": "sig"},
        {"type": "redacted_thinking", "data": ""}
    ]))
    .unwrap();
    assert_eq!(blocks.len(), 2);
    assert!(matches!(
        &blocks[0],
        AnthropicBlock::Thinking { thinking, signature, .. }
            if thinking == "two" && signature == "sig"
    ));
    assert!(matches!(
        &blocks[1],
        AnthropicBlock::Thinking { thinking, signature, .. }
            if thinking.is_empty() && signature == "sig"
    ));
}
