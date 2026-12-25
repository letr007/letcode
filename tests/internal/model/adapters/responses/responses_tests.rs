use super::super::tests::{all_support, binding, identity, sse};
use super::binding::*;
use super::decoder::*;
use super::request::*;
use crate::model::{
    CacheIntent, CacheRetention, ContentPart, ControlSegment, FailureKind, FailurePhase,
    GenerationSettings, MessageRole, ModelEvent, ModelRequestInput, OpaqueReplayState,
    ReasoningIntent, ReasoningSummary, ReplayScope, ResponseMode, RetryHint, StablePrefixMetadata,
    TerminalStatus, ToolDefinition, Verbosity,
};
use crate::model::{ControlSegmentKind, ModelMessage, ReplayProducer};
use serde_json::Value;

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
    input.segments = vec![crate::model::ControlSegment::system("system instructions")];
    input.segment_origins = vec!["system".into()];
    input.message_origins = vec!["user-1".into(), "tool-1".into()];
    input.tools = vec![crate::model::ToolDefinition::new(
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
    let mut decoder = binding.new_decoder(ResponseMode::WebSocket);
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
    let mut decoder = binding.new_decoder(ResponseMode::WebSocket);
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
    let mut decoder = binding.new_decoder(ResponseMode::WebSocket);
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
    let mut decoder = binding.new_decoder(ResponseMode::WebSocket);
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
    let mut decoder = binding.new_decoder(ResponseMode::WebSocket);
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
    let mut decoder = binding.new_decoder(ResponseMode::Sse);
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

    let mut websocket = binding.new_decoder(ResponseMode::WebSocket);
    websocket
        .push(br#"{"type":"response.output_text.delta","response":{"id":"resp-a"},"delta":"a"}"#)
        .unwrap();
    let failure = websocket
        .push(br#"{"type":"response.output_text.delta","response":{"id":"resp-b"},"delta":"b"}"#)
        .unwrap_err();
    assert_eq!(failure.code.as_deref(), Some("invalid_event"));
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
                    progress_update: false,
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
    let mut decoder = standard.new_decoder(ResponseMode::Sse);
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
        progress_update: false,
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

    let mut filtered = standard.new_decoder(ResponseMode::Sse);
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
            effort: Some(crate::model::ReasoningEffort::High),
        },
        summary: Some(ReasoningSummary::Concise),
        verbosity: Some(Verbosity::Low),
        parallel_tool_calls: Some(true),
        service_tier: Some(crate::model::service_tier::ServiceTier::Priority),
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
    assert_eq!(body["service_tier"], "priority");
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
        control: crate::model::RequestControl::new("model"),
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
        control: crate::model::RequestControl::new("deepseek-reasoner"),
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
                        progress_update: false,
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
    let mut decoder = binding.new_decoder(ResponseMode::Sse);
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
            ..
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

    let mut incomplete_reasoning = binding.new_decoder(ResponseMode::Sse);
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

    let mut contradictory_tool = binding.new_decoder(ResponseMode::Sse);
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
    assert_eq!(error.retry_hint, RetryHint::Never);
}

#[test]
fn failed_responses_deliver_reported_counts_before_the_error() {
    let (capabilities, generation) = all_support();
    let binding = binding("standard", capabilities, generation);
    let mut decoder = binding.new_decoder(ResponseMode::Sse);
    let failure = serde_json::json!({
        "type": "response.failed",
        "response": {
            "status": "failed",
            "usage": {"input_tokens": 11, "input_tokens_details": {"cached_tokens": 0}},
            "error": {"code": "server_error", "message": "failed"}
        }
    });
    let events = decoder
        .push(&sse("response.failed", &failure.to_string()))
        .unwrap();
    assert!(matches!(
        events.as_slice(),
        [
            ModelEvent::Usage(crate::model::ModelTokenUsage {
                input_tokens: Some(11),
                output_tokens: None,
                total_tokens: None,
                cached_input_tokens: Some(0),
                ..
            }),
            ModelEvent::Failure(_),
        ]
    ));
}

#[test]
fn decoder_reports_malformed_failed_error_incomplete_and_missing_terminal() {
    let (capabilities, generation) = all_support();
    let binding = binding("standard", capabilities, generation);
    let mut malformed = binding.new_decoder(ResponseMode::Sse);
    assert_eq!(
        malformed
            .push(b"data: {bad\n\n")
            .unwrap_err()
            .code
            .as_deref(),
        Some("malformed_json")
    );

    let mut failed = binding.new_decoder(ResponseMode::Sse);
    let events = failed.push(&sse("response.failed", r#"{"type":"response.failed","response":{"error":{"code":"server_error","message":"nope"}}}"#)).unwrap();
    assert!(matches!(events.as_slice(), [ModelEvent::Failure(_)]));
    assert!(failed.finish().is_ok());

    let mut overloaded = binding.new_decoder(ResponseMode::Sse);
    let events = overloaded.push(&sse("error", r#"{"type":"error","error":{"code":"server_is_overloaded","message":"Our servers are currently overloaded. Please try again later."}}"#)).unwrap();
    let ModelEvent::Failure(failure) = &events[0] else {
        panic!("expected overload failure");
    };
    assert_eq!(failure.code.as_deref(), Some("server_is_overloaded"));
    assert_eq!(failure.retry_hint, RetryHint::Retryable);
    assert!(overloaded.finish().is_ok());

    let mut incomplete = binding.new_decoder(ResponseMode::Sse);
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

    let mut missing = binding.new_decoder(ResponseMode::Sse);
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
fn responses_request_preserves_content_order_and_origins() {
    let (capabilities, generation) = all_support();
    let binding = binding("standard", capabilities, generation);
    let replay = |id: &str, encrypted: &str| {
        OpaqueReplayState::new(
            "responses.reasoning",
            1,
            ReplayProducer::new(ReplayScope::Profile, &identity("standard")),
            serde_json::json!({"type": "reasoning", "id": id, "encrypted_content": encrypted}),
        )
    };
    let request = ModelRequestInput {
        control: crate::model::RequestControl::new("gpt-responses"),
        segments: vec![],
        segment_origins: vec![],
        messages: vec![ModelMessage {
            role: MessageRole::Assistant,
            content: vec![
                ContentPart::Text("before".into()),
                ContentPart::Reasoning {
                    item_id: "r1".into(),
                    text: String::new(),
                    replay: Some(replay("r1", "one")),
                    progress_update: false,
                },
                ContentPart::Text("middle".into()),
                ContentPart::Reasoning {
                    item_id: "r2".into(),
                    text: String::new(),
                    replay: Some(replay("r2", "two")),
                    progress_update: false,
                },
                ContentPart::Text("after".into()),
            ],
        }],
        message_origins: vec!["assistant".into()],
        tools: vec![],
        generation: GenerationSettings::default(),
        cache: CacheIntent::default(),
    };
    let prepared = binding.prepare_request(&request).unwrap();
    assert_eq!(prepared.response_mode, ResponseMode::Sse);
    let body: Value = serde_json::from_slice(&prepared.body).unwrap();
    let items = body["input"].as_array().unwrap();
    assert_eq!(items.len(), 5);
    assert_eq!(items[0]["content"][0]["type"], "output_text");
    assert_eq!(items[1]["id"], "r1");
    assert_eq!(items[2]["content"][0]["text"], "middle");
    assert_eq!(items[3]["id"], "r2");
    assert_eq!(items[4]["content"][0]["text"], "after");
    assert_eq!(prepared.prompt_unit_origins.len(), items.len());
}

#[test]
fn responses_json_response_emits_output_items_in_order() {
    let (capabilities, generation) = all_support();
    let binding = binding("standard", capabilities, generation);
    let body = serde_json::json!({
        "id": "resp-json",
        "status": "completed",
        "output": [
            {
                "type": "reasoning",
                "id": "r1",
                "summary": [{"type": "summary_text", "text": "plan"}],
                "encrypted_content": "enc"
            },
            {
                "type": "message",
                "role": "assistant",
                "content": [
                    {"type": "output_text", "text": "answer"},
                    {"type": "refusal", "refusal": "not allowed"}
                ]
            },
            {
                "type": "function_call",
                "id": "item-c1",
                "call_id": "c1",
                "name": "search",
                "arguments": r#"{"q":"rust"}"#
            }
        ],
        "usage": {"input_tokens": 5, "output_tokens": 3}
    });
    let mut decoder = binding.new_decoder(ResponseMode::Json);
    assert!(
        decoder
            .push(&serde_json::to_vec(&body).unwrap())
            .unwrap()
            .is_empty()
    );
    let events = decoder.finish().unwrap();
    let replay_position = events
        .iter()
        .position(|event| {
            matches!(
                event,
                ModelEvent::ReasoningDone { item_id, replay: Some(replay), .. }
                    if item_id == "r1" && replay.payload["encrypted_content"] == "enc"
            )
        })
        .unwrap();
    let text_position = events
        .iter()
        .position(|event| matches!(event, ModelEvent::TextDelta { text } if text == "answer"))
        .unwrap();
    assert!(events.iter().any(|event| matches!(
        event,
        ModelEvent::TextDelta { text } if text == "not allowed"
    )));
    let tool_position = events
        .iter()
        .position(|event| matches!(event, ModelEvent::ToolDone { id, .. } if id == "c1"))
        .unwrap();
    assert!(replay_position < text_position && text_position < tool_position);
    assert!(events.iter().any(|event| matches!(
        event,
        ModelEvent::ResponseMetadata { response_id } if response_id == "resp-json"
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        ModelEvent::Usage(crate::model::ModelTokenUsage {
            input_tokens: Some(5),
            output_tokens: Some(3),
            ..
        })
    )));
    assert!(matches!(
        events.last(),
        Some(ModelEvent::Terminal {
            status: TerminalStatus::Completed
        })
    ));
}
