use super::super::tests::{
    all_support, anthropic_binding, anthropic_binding_with, binding, identity, sse,
};
use super::binding::*;
use super::decoder::*;
use super::request::*;
use crate::model::{
    CacheIntent, ContentPart, ControlSegment, FailureKind, MessageRole, ModelEvent, ModelFailure,
    ModelRequestInput, OpaqueReplayState, ProtocolId, ReplayScope, ResponseMode, RetryHint,
    StablePrefixMetadata, TerminalStatus, ToolDefinition,
};
use crate::model::{ControlSegmentKind, ModelMessage, ModelStreamDecoder, ReplayProducer};
use serde_json::Value;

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
            progress_update: false,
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
    input.generation.max_output_tokens = Some(2048);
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
                        progress_update: false,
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
    reasoning.generation.max_output_tokens = Some(2048);
    reasoning.generation.reasoning.enabled = true;
    let body: Value = serde_json::from_slice(
        &binding_without_thinking
            .prepare_request(&reasoning)
            .unwrap()
            .body,
    )
    .unwrap();
    assert_eq!(body["thinking"]["type"], "adaptive");
    assert!(body.get("output_config").is_none());
    let disabled = anthropic_binding(r#"anthropic_thinking = { mode = "disabled" }"#).unwrap();
    reasoning.generation.reasoning.enabled = false;
    let body: Value =
        serde_json::from_slice(&disabled.prepare_request(&reasoning).unwrap().body).unwrap();
    assert_eq!(body["thinking"]["type"], "disabled");
    let unrequested: Value = serde_json::from_slice(
        &binding_without_thinking
            .prepare_request(&reasoning)
            .unwrap()
            .body,
    )
    .unwrap();
    assert!(unrequested.get("thinking").is_none());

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

    let support = binding.generation_support();
    assert!(support.temperature);
    assert!(support.top_p);
    assert!(support.max_output_tokens);
    assert!(support.stop_sequences);
    assert!(support.reasoning);
    assert!(!support.reasoning_summary);
    assert!(!support.text_verbosity);

    let versioned = anthropic_binding(r#"anthropic_version = "2023-11-01""#).unwrap();
    let prepared = versioned.prepare_request(&request).unwrap();
    assert_eq!(prepared.protocol_headers["anthropic-version"], "2023-11-01");
}

#[test]
fn anthropic_adapter_rejects_disabled_sampling_fields() {
    let (capabilities, mut generation) = all_support();
    generation.temperature = false;
    generation.top_p = false;
    generation.stop_sequences = false;
    let binding = anthropic_binding_with("", capabilities, generation).unwrap();

    let mut request = ModelRequestInput::new("claude", Vec::new());
    request.generation.max_output_tokens = Some(2048);
    request.generation.temperature = Some(0.2);
    let failure = binding.prepare_request(&request).unwrap_err();
    assert_eq!(failure.phase, crate::model::FailurePhase::Prepare);
    assert_eq!(failure.code.as_deref(), Some("unsupported_request_field"));

    request.generation.temperature = None;
    request.generation.top_p = Some(0.8);
    assert!(binding.prepare_request(&request).is_err());

    request.generation.top_p = None;
    request.generation.stop_sequences = vec!["END".into()];
    assert!(binding.prepare_request(&request).is_err());
}

#[test]
fn anthropic_adapter_chunked_signed_tool_usage_ping_and_terminal() {
    let binding = anthropic_binding("").unwrap();
    let mut decoder = binding.new_decoder(ResponseMode::Sse);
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
        ModelEvent::Usage(crate::model::ModelTokenUsage {
            input_tokens: Some(15),
            output_tokens: Some(4),
            total_tokens: Some(19),
            ..
        })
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
fn anthropic_decoder_accepts_repeated_message_delta_and_skips_unknown_events() {
    let mut decoder = anthropic_binding("")
        .unwrap()
        .new_decoder(ResponseMode::Sse);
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
            ModelEvent::Usage(crate::model::ModelTokenUsage {
                output_tokens: Some(4),
                ..
            }),
            ModelEvent::Terminal {
                status: TerminalStatus::Completed
            }
        ]
    ));

    let mut decoder = anthropic_binding("")
        .unwrap()
        .new_decoder(ResponseMode::Sse);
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
    let mut input = ModelRequestInput::new(
        "claude-model",
        vec![ModelMessage {
            role: MessageRole::Assistant,
            content: vec![
                ContentPart::Reasoning {
                    item_id: "r1".into(),
                    text: String::new(),
                    replay: Some(replay),
                    progress_update: false,
                },
                ContentPart::Text("answer".into()),
            ],
        }],
    );
    input.generation.max_output_tokens = Some(2048);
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
    let thinking_stream = |blocks: &[(&str, &str)]| {
        let mut events = vec![sse(
            "message_start",
            r#"{"type":"message_start","message":{}}"#,
        )];
        for (index, (text, signature)) in blocks.iter().enumerate() {
            events.push(sse(
                "content_block_start",
                &format!(
                    r#"{{"type":"content_block_start","index":{index},"content_block":{{"type":"thinking","thinking":"{text}","signature":"{signature}"}}}}"#
                ),
            ));
            events.push(sse(
                "content_block_stop",
                &format!(r#"{{"type":"content_block_stop","index":{index}}}"#),
            ));
        }
        events.push(sse(
            "message_delta",
            r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"}}"#,
        ));
        events.push(sse("message_stop", r#"{"type":"message_stop"}"#));
        events
    };
    let decode_replays = |blocks: &[(&str, &str)]| {
        let mut decoder = AnthropicDecoder::new(false);
        let mut output = Vec::new();
        for event in thinking_stream(blocks) {
            output.extend(decoder.push(&event).unwrap());
        }
        output.extend(decoder.finish().unwrap());
        output
            .into_iter()
            .filter_map(|event| match event {
                ModelEvent::ReasoningDone { replay, .. } => replay,
                _ => None,
            })
            .collect::<Vec<_>>()
    };

    let replays = decode_replays(&[("first", "sig-1"), ("second", "sig-2")]);
    assert_eq!(replays.len(), 2);
    assert_eq!(
        replays[0].payload,
        serde_json::json!([{"type": "thinking", "thinking": "first", "signature": "sig-1"}])
    );
    assert_eq!(
        replays[1].payload,
        serde_json::json!([{"type": "thinking", "thinking": "second", "signature": "sig-2"}])
    );

    let mut input = ModelRequestInput::new(
        "claude-model",
        vec![ModelMessage {
            role: MessageRole::Assistant,
            content: replays
                .into_iter()
                .enumerate()
                .map(|(index, replay)| ContentPart::Reasoning {
                    item_id: format!("thinking-{index}"),
                    text: String::new(),
                    replay: Some(replay),
                    progress_update: false,
                })
                .collect(),
        }],
    );
    input.generation.max_output_tokens = Some(2048);
    let body: Value = serde_json::from_slice(
        &anthropic_binding("")
            .unwrap()
            .prepare_request(&input)
            .unwrap()
            .body,
    )
    .unwrap();
    assert_eq!(
        body["messages"][0]["content"],
        serde_json::json!([
            {"type": "thinking", "thinking": "first", "signature": "sig-1"},
            {"type": "thinking", "thinking": "second", "signature": "sig-2"}
        ])
    );
    assert!(decode_replays(&[("unsigned", "")]).is_empty());
}

#[test]
fn anthropic_updates_display_marks_progress_updates() {
    assert!(
        anthropic_binding(r#"anthropic_thinking = { mode = "disabled", display = "updates" }"#)
            .is_err()
    );
    let binding =
        anthropic_binding(r#"anthropic_thinking = { mode = "adaptive", display = "updates" }"#)
            .unwrap();
    let mut input = ModelRequestInput::new(
        "claude-model",
        vec![ModelMessage::text(MessageRole::User, "hi")],
    );
    input.generation.max_output_tokens = Some(2048);
    let prepared = binding.prepare_request(&input).unwrap();
    assert_eq!(
        prepared.protocol_headers["anthropic-beta"],
        "thinking-display-updates-2026-08-18"
    );
    let body: Value = serde_json::from_slice(&prepared.body).unwrap();
    assert_eq!(body["thinking"]["display"], "updates");

    let mut stream = vec![sse(
        "message_start",
        r#"{"type":"message_start","message":{}}"#,
    )];
    for (index, text) in ["", "Checking the parser."].iter().enumerate() {
        stream.push(sse(
            "content_block_start",
            &format!(
                r#"{{"type":"content_block_start","index":{index},"content_block":{{"type":"thinking","thinking":"","signature":""}}}}"#
            ),
        ));
        stream.push(sse(
            "content_block_delta",
            &format!(
                r#"{{"type":"content_block_delta","index":{index},"delta":{{"type":"thinking_delta","thinking":"{text}"}}}}"#
            ),
        ));
        stream.push(sse(
            "content_block_delta",
            &format!(
                r#"{{"type":"content_block_delta","index":{index},"delta":{{"type":"signature_delta","signature":"sig-{index}"}}}}"#
            ),
        ));
        stream.push(sse(
            "content_block_stop",
            &format!(r#"{{"type":"content_block_stop","index":{index}}}"#),
        ));
    }
    stream.push(sse(
        "message_delta",
        r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"}}"#,
    ));
    stream.push(sse("message_stop", r#"{"type":"message_stop"}"#));
    let mut decoder = binding.new_decoder(crate::model::ResponseMode::Sse);
    let mut events = Vec::new();
    for event in stream {
        events.extend(decoder.push(&event).unwrap());
    }
    events.extend(decoder.finish().unwrap());
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, ModelEvent::ReasoningDelta { .. }))
    );
    let done = events
        .into_iter()
        .filter_map(|event| match event {
            ModelEvent::ReasoningDone {
                text,
                replay,
                progress_update,
                ..
            } => Some((text, replay.is_some(), progress_update)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        done,
        vec![
            (String::new(), true, false),
            ("Checking the parser.".to_string(), true, true),
        ]
    );
}

#[test]
fn anthropic_display_without_mode_uses_default_adaptive_thinking() {
    let binding = anthropic_binding(r#"anthropic_thinking = { display = "updates" }"#).unwrap();
    let mut input = ModelRequestInput::new(
        "claude-opus-5-5",
        vec![ModelMessage::text(MessageRole::User, "hi")],
    );
    input.generation.max_output_tokens = Some(2048);

    let without_reasoning = binding.prepare_request(&input).unwrap();
    let body: Value = serde_json::from_slice(&without_reasoning.body).unwrap();
    assert!(body.get("thinking").is_none());
    assert!(
        !without_reasoning
            .protocol_headers
            .contains_key("anthropic-beta")
    );

    input.generation.reasoning.enabled = true;
    let with_reasoning = binding.prepare_request(&input).unwrap();
    let body: Value = serde_json::from_slice(&with_reasoning.body).unwrap();
    assert_eq!(body["thinking"]["type"], "adaptive");
    assert_eq!(body["thinking"]["display"], "updates");
    assert_eq!(
        with_reasoning.protocol_headers["anthropic-beta"],
        "thinking-display-updates-2026-08-18"
    );
}

#[test]
fn anthropic_adapter_terminal_error_and_order_guards() {
    let binding = anthropic_binding("").unwrap();
    let mut missing = binding.new_decoder(ResponseMode::Sse);
    missing
        .push(&sse(
            "message_start",
            r#"{"type":"message_start","message":{}}"#,
        ))
        .unwrap();
    assert!(missing.finish().is_err());

    let mut early_delta = binding.new_decoder(ResponseMode::Sse);
    let failure = early_delta
        .push(&sse(
            "message_delta",
            r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"}}"#,
        ))
        .unwrap_err();
    assert_eq!(failure.retry_hint, RetryHint::Never);

    let adaptive = anthropic_binding(r#"anthropic_thinking = { mode = "adaptive" }"#).unwrap();
    let mut adaptive_request = ModelRequestInput::new("claude", Vec::new());
    adaptive_request.generation.max_output_tokens = Some(2048);
    adaptive_request.generation.reasoning.enabled = true;
    for (effort, expected) in [
        (crate::model::ReasoningEffort::Minimal, "low"),
        (crate::model::ReasoningEffort::High, "high"),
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
    adaptive_request.generation.reasoning.effort = Some(crate::model::ReasoningEffort::None);
    assert!(adaptive.prepare_request(&adaptive_request).is_err());

    let mut usage_before_stop = binding.new_decoder(ResponseMode::Sse);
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

    let mut usage_closes_blocks = binding.new_decoder(ResponseMode::Sse);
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

    let mut premature_stop = binding.new_decoder(ResponseMode::Sse);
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

    let mut post_terminal = binding.new_decoder(ResponseMode::Sse);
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

    let mut overloaded = binding.new_decoder(ResponseMode::Sse);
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

    input.generation.max_output_tokens = Some(2048);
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

#[test]
fn anthropic_json_response_decodes_signed_thinking_and_tool_response() {
    let payload = br#"{"id":"msg_1","type":"message","role":"assistant","model":"claude","content":[{"type":"thinking","thinking":"plan","signature":"sig-1"},{"type":"tool_use","id":"toolu_1","name":"search","input":{"q":"rust"}}],"stop_reason":"tool_use","stop_sequence":null,"usage":{"input_tokens":10,"output_tokens":5,"cache_read_input_tokens":2}}"#;
    let mut decoder = anthropic_binding("")
        .unwrap()
        .new_decoder(ResponseMode::Json);
    let mut output = decoder.push(&payload[..40]).unwrap();
    output.extend(decoder.push(&payload[40..]).unwrap());
    output.extend(decoder.finish().unwrap());

    assert!(matches!(
        output.first(),
        Some(ModelEvent::ResponseMetadata { response_id }) if response_id == "msg_1"
    ));
    assert!(output.iter().any(|event| matches!(
        event,
        ModelEvent::ReasoningDone { text, replay: Some(replay), .. }
            if text == "plan"
                && replay.payload[0]
                    == serde_json::json!({"type": "thinking", "thinking": "plan", "signature": "sig-1"})
    )));
    assert!(output.iter().any(|event| matches!(
        event,
        ModelEvent::ToolDone { id, arguments, .. }
            if id == "toolu_1" && arguments["q"] == "rust"
    )));
    assert!(output.iter().any(|event| matches!(
        event,
        ModelEvent::Usage(crate::model::ModelTokenUsage {
            input_tokens: Some(12),
            output_tokens: Some(5),
            total_tokens: Some(17),
            ..
        })
    )));
    assert!(output.iter().any(|event| matches!(
        event,
        ModelEvent::Cache {
            read_tokens: 2,
            write_tokens: 0,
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
fn anthropic_reasoning_efforts_follow_thinking_mode_and_model_generation() {
    let modern = anthropic_binding("").unwrap();
    assert_eq!(
        modern.default_reasoning_efforts("claude-sonnet-4-6"),
        &["low", "medium", "high", "max"]
    );
    assert!(
        modern
            .default_reasoning_efforts("claude-sonnet-4-5")
            .is_empty()
    );
    let disabled = anthropic_binding(r#"anthropic_thinking = { mode = "disabled" }"#).unwrap();
    assert!(
        disabled
            .default_reasoning_efforts("claude-sonnet-4-6")
            .is_empty()
    );
    let budget =
        anthropic_binding(r#"anthropic_thinking = { mode = "budget", budget_tokens = 1024 }"#)
            .unwrap();
    assert!(
        budget
            .default_reasoning_efforts("claude-sonnet-4-6")
            .is_empty()
    );
    let adaptive = anthropic_binding(r#"anthropic_thinking = { mode = "adaptive" }"#).unwrap();
    assert_eq!(
        adaptive.default_reasoning_efforts("claude-sonnet-4-6"),
        &["low", "medium", "high", "max"]
    );

    let legacy = anthropic_binding("").unwrap();
    let mut reasoning = ModelRequestInput::new("claude-sonnet-4-5", Vec::new());
    reasoning.generation.reasoning.enabled = true;
    assert!(legacy.prepare_request(&reasoning).is_err());
    let mut plain = ModelRequestInput::new("claude-sonnet-4-5", Vec::new());
    plain.generation.max_output_tokens = Some(2048);
    let prepared = legacy.prepare_request(&plain).unwrap();
    let body: Value = serde_json::from_slice(&prepared.body).unwrap();
    assert!(body.get("thinking").is_none());
}

#[test]
fn anthropic_truncated_tool_blocks_end_as_length_without_tool_done() {
    let binding = anthropic_binding("").unwrap();
    let payload = br#"{"id":"msg_1","type":"message","role":"assistant","model":"claude","content":[{"type":"tool_use","id":"toolu_1","name":"search","input":{"q":"rust"}}],"stop_reason":"max_tokens","usage":{"input_tokens":10,"output_tokens":5}}"#;
    let mut decoder = binding.new_decoder(ResponseMode::Json);
    let mut output = decoder.push(payload).unwrap();
    output.extend(decoder.finish().unwrap());
    assert!(
        output
            .iter()
            .all(|event| !matches!(event, ModelEvent::ToolDone { .. }))
    );
    assert!(matches!(
        output.last(),
        Some(ModelEvent::Terminal {
            status: TerminalStatus::Length
        })
    ));

    let mut decoder = binding.new_decoder(ResponseMode::Sse);
    let events = [
        sse("message_start", r#"{"type":"message_start","message":{}}"#),
        sse(
            "content_block_start",
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_2","name":"search","input":{}}}"#,
        ),
        sse(
            "content_block_delta",
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"q\":\"ru"}}"#,
        ),
        sse(
            "content_block_stop",
            r#"{"type":"content_block_stop","index":0}"#,
        ),
        sse(
            "message_delta",
            r#"{"type":"message_delta","delta":{"stop_reason":"model_context_window_exceeded"}}"#,
        ),
        sse("message_stop", r#"{"type":"message_stop"}"#),
    ];
    let mut output = Vec::new();
    for event in events {
        output.extend(decoder.push(&event).unwrap());
    }
    output.extend(decoder.finish().unwrap());
    assert!(
        output
            .iter()
            .all(|event| !matches!(event, ModelEvent::ToolDone { .. }))
    );
    assert!(matches!(
        output.last(),
        Some(ModelEvent::Terminal {
            status: TerminalStatus::Length
        })
    ));
}
