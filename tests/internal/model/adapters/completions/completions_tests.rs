use super::super::tests::completions_binding;
use super::binding::*;
use super::decoder::*;
use super::request::*;
use crate::model::{
    BindingFlavor, BindingIdentity, CacheIntent, ContentPart, ControlSegment, ControlSegmentKind,
    FailureKind, GenerationSettings, GenerationSupport, MessageRole, ModelEvent, ModelMessage,
    ModelRequestInput, OpaqueReplayState, ProfileIdentity, ProfileSettings, ProtocolAdapter,
    ProtocolBindInput, ProtocolBinding, ProtocolId, ProtocolSettings, ReasoningIntent,
    ResponseMode, RetryHint, RouteCapabilities, RouteIdentity, StablePrefixMetadata,
    TerminalStatus, Verbosity,
};
use serde_json::Value;
use std::sync::Arc;

fn new_decoder(
    binding: &dyn crate::model::ProtocolBinding,
) -> Box<dyn crate::model::ModelStreamDecoder> {
    binding.new_decoder(ResponseMode::Sse)
}

fn sse(event: &str, data: &str) -> Vec<u8> {
    format!("event: {event}\ndata: {data}\n\n").into_bytes()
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
                        progress_update: false,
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
                    progress_update: false,
                }],
            },
            ModelMessage {
                role: MessageRole::Assistant,
                content: vec![ContentPart::Reasoning {
                    item_id: "orphan".into(),
                    text: "orphan reasoning".into(),
                    replay: None,
                    progress_update: false,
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
            effort: Some(crate::model::ReasoningEffort::High),
        },
        verbosity: Some(Verbosity::Low),
        parallel_tool_calls: Some(true),
        service_tier: Some(crate::model::service_tier::ServiceTier::Priority),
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
    assert_eq!(body["service_tier"], "priority");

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
        effort: Some(crate::model::ReasoningEffort::None),
    };
    request.generation.max_output_tokens = Some(24);
    request.generation.stop_sequences = vec!["END".into()];
    let body: Value =
        serde_json::from_slice(&deepseek.prepare_request(&request).unwrap().body).unwrap();
    assert_eq!(body["messages"][0]["role"], "system");
    assert_eq!(body["messages"][1]["reasoning_content"], "");
    assert_eq!(body["max_tokens"], 24);
    assert_eq!(body["stop"][0], "END");
    assert_eq!(body["thinking"]["type"], "disabled");
    assert!(body.get("max_completion_tokens").is_none());
    assert!(body.get("verbosity").is_none());
    assert!(body.get("prompt_cache_key").is_none());
    assert!(body.get("service_tier").is_none());

    let mut standard_none = ModelRequestInput::new("chat-model", Vec::new());
    standard_none.generation.reasoning = ReasoningIntent {
        enabled: true,
        effort: Some(crate::model::ReasoningEffort::None),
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

    let mut small_output = request("first volatile message", "chat-model");
    small_output.generation.max_output_tokens = Some(1024);
    let mut large_output = request("first volatile message", "chat-model");
    large_output.generation.max_output_tokens = Some(4096);
    assert_eq!(key(&small_output), key(&large_output));

    let small_prepared = binding.prepare_request(&small_output).unwrap();
    let large_prepared = binding.prepare_request(&large_output).unwrap();
    let small_inspection = binding
        .inspect_prepared_request(&small_prepared, None)
        .unwrap();
    let large_inspection = binding
        .inspect_prepared_request(&large_prepared, None)
        .unwrap();
    assert_eq!(
        small_inspection.request_shape,
        large_inspection.request_shape
    );
}

#[test]
fn completions_adapter_fragmented_tools_reasoning_usage_and_done() {
    let binding = completions_binding("standard");
    let mut decoder = new_decoder(binding.as_ref());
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
        ModelEvent::Usage(crate::model::ModelTokenUsage {
            reasoning_tokens: Some(1),
            cached_input_tokens: Some(3),
            ..
        })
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
    let mut no_reason = new_decoder(binding.as_ref());
    assert!(no_reason.push(b"data: [DONE]\n\n").is_err());

    let mut missing_done = new_decoder(binding.as_ref());
    missing_done
            .push(
                b"data: {\"id\":\"chatcmpl-1\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
            )
            .unwrap();
    assert!(missing_done.finish().is_err());

    let mut length = new_decoder(binding.as_ref());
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

    let mut content_filter = new_decoder(binding.as_ref());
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

    let mut post_done = new_decoder(binding.as_ref());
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

    let mut invalid_choice = new_decoder(binding.as_ref());
    let failure = invalid_choice
        .push(&sse(
            "message",
            r#"{"choices":[{"index":1,"delta":{"content":"x"},"finish_reason":"stop"}]}"#,
        ))
        .unwrap_err();
    assert_eq!(failure.retry_hint, RetryHint::Never);
}

#[test]
fn completions_length_terminal_does_not_execute_tool_calls() {
    let binding = completions_binding("standard");
    let mut decoder = new_decoder(binding.as_ref());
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
    let mut decoder = new_decoder(binding.as_ref());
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

        let mut decoder = new_decoder(binding.as_ref());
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
    let mut decoder = new_decoder(binding.as_ref());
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
    let mut decoder = new_decoder(binding.as_ref());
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
    let mut decoder = new_decoder(binding.as_ref());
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
    let mut decoder = new_decoder(binding.as_ref());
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
    let mut decoder = new_decoder(binding.as_ref());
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
    let mut refusal = new_decoder(binding.as_ref());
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

    let mut deepseek_cache = new_decoder(completions_binding("deepseek").as_ref());
    let mut cache_events = deepseek_cache
        .push(
            b"data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":100,\"completion_tokens\":5,\"total_tokens\":105,\"prompt_cache_hit_tokens\":80}}\n\ndata: [DONE]\n\n",
        )
        .unwrap();
    cache_events.extend(deepseek_cache.finish().unwrap());
    assert!(cache_events.iter().any(|event| matches!(
        event,
        ModelEvent::Usage(crate::model::ModelTokenUsage {
            cached_input_tokens: Some(80),
            ..
        })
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
fn completions_translates_tool_result_images_to_user_image_message() {
    let binding = completions_binding("deepseek");
    let request = ModelRequestInput {
        control: crate::model::RequestControl::new("deepseek-flash"),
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
        control: crate::model::RequestControl::new("deepseek-flash"),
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
fn completions_non_streaming_json_decodes_tool_calls_and_usage() {
    let binding = completions_binding("standard");
    let mut decoder = binding.new_decoder(ResponseMode::Json);
    let body = br#"{
        "id": "chatcmpl-json",
        "choices": [{
            "index": 0,
            "message": {
                "role": "assistant",
                "content": "checking",
                "tool_calls": [{
                    "id": "call-1",
                    "type": "function",
                    "function": {"name": "search", "arguments": "{\"q\":\"rust\"}"}
                }, {
                    "id": "call-2",
                    "type": "function",
                    "function": {"name": "read", "arguments": "{\"path\":\"README.md\"}"}
                }]
            },
            "finish_reason": "tool_calls"
        }],
        "usage": {
            "prompt_tokens": 12,
            "completion_tokens": 7,
            "total_tokens": 19,
            "prompt_tokens_details": {"cached_tokens": 2},
            "completion_tokens_details": {"reasoning_tokens": 1}
        }
    }"#;
    assert!(decoder.push(body).unwrap().is_empty());
    let events = decoder.finish().unwrap();
    assert!(events.iter().any(
        |event| matches!(event, ModelEvent::ResponseMetadata { response_id } if response_id == "chatcmpl-json")
    ));
    assert!(
        events
            .iter()
            .any(|event| matches!(event, ModelEvent::TextDelta { text } if text == "checking"))
    );
    assert!(events.iter().any(|event| matches!(
        event,
        ModelEvent::ToolDone { id, name, arguments }
            if id == "call-1" && name == "search" && arguments == &serde_json::json!({"q": "rust"})
    )));
    assert!(events.iter().any(|event| matches!(event, ModelEvent::ToolDone { id, name, arguments }
        if id == "call-2" && name == "read" && arguments == &serde_json::json!({"path":"README.md"}))));
    assert!(events.iter().any(|event| matches!(
        event,
        ModelEvent::Usage(crate::model::ModelTokenUsage {
            input_tokens: Some(12),
            output_tokens: Some(7),
            total_tokens: Some(19),
            reasoning_tokens: Some(1),
            cached_input_tokens: Some(2),
        })
    )));
    assert!(matches!(
        events.last(),
        Some(ModelEvent::Terminal {
            status: TerminalStatus::ToolUse
        })
    ));
}

#[test]
fn completions_vendor_flavors_emit_vendor_parameters() {
    for (flavor, model, max_field) in [
        ("qwen", "qwen3-max", "max_completion_tokens"),
        ("kimi", "kimi-k3", "max_completion_tokens"),
        ("glm", "glm-5.4", "max_tokens"),
        ("doubao", "doubao-seed-2-0", "max_tokens"),
        ("minimax", "MiniMax-M4", "max_completion_tokens"),
    ] {
        let binding = completions_binding(flavor);
        let mut request =
            ModelRequestInput::new(model, vec![ModelMessage::text(MessageRole::User, "hi")]);
        request.segments = vec![ControlSegment {
            kind: ControlSegmentKind::Developer,
            text: "developer".into(),
        }];
        request.generation.max_output_tokens = Some(64);
        request.generation.reasoning = ReasoningIntent {
            enabled: true,
            effort: Some(crate::model::ReasoningEffort::High),
        };
        let body: Value =
            serde_json::from_slice(&binding.prepare_request(&request).unwrap().body).unwrap();
        assert_eq!(body["messages"][0]["role"], "system", "{flavor}");
        assert_eq!(body[max_field], 64, "{flavor}");
        assert!(body.get("verbosity").is_none(), "{flavor}");
        assert!(body.get("service_tier").is_none(), "{flavor}");
        match flavor {
            "qwen" => {
                assert_eq!(body["enable_thinking"], true);
                assert_eq!(body["reasoning_effort"], "high");
                assert!(body.get("thinking").is_none());
            }
            "kimi" => {
                assert!(body.get("temperature").is_none());
                assert!(body.get("thinking").is_none());
                assert_eq!(body["reasoning_effort"], "high");
                let mut k2 = ModelRequestInput::new("kimi-k2.6", Vec::new());
                k2.generation.reasoning.enabled = true;
                let body: Value =
                    serde_json::from_slice(&binding.prepare_request(&k2).unwrap().body).unwrap();
                assert_eq!(body["thinking"]["type"], "enabled");
                assert_eq!(body["thinking"]["keep"], "all");
                assert!(body.get("reasoning_effort").is_none());
            }
            "glm" => {
                assert_eq!(body["thinking"]["type"], "enabled");
                assert_eq!(body["thinking"]["clear_thinking"], false);
                assert!(body.get("clear_thinking").is_none());
                assert_eq!(body["stream_options"]["chunk_include_usage"], true);
                assert!(body["stream_options"].get("include_usage").is_none());
                assert_eq!(body["reasoning_effort"], "high");
            }
            "doubao" => {
                assert_eq!(body["thinking"]["type"], "enabled");
                assert_eq!(body["reasoning_effort"], "high");
            }
            "minimax" => {
                assert_eq!(body["thinking"]["type"], "adaptive");
                assert_eq!(body["reasoning_split"], true);
                assert_eq!(body["reasoning_effort"], "high");
            }
            _ => unreachable!(),
        }
    }
}

#[test]
fn doubao_completions_replays_encrypted_reasoning_only() {
    let binding = completions_binding("doubao");
    let mut decoder = new_decoder(binding.as_ref());
    let mut events = decoder
        .push(&sse(
            "message",
            r#"{"choices":[{"index":0,"delta":{"reasoning_content":"plan"},"finish_reason":null}]}"#,
        ))
        .unwrap();
    events.extend(
        decoder
            .push(&sse(
                "message",
                r#"{"choices":[{"index":0,"delta":{"encrypted_content":"signed"},"finish_reason":null}]}"#,
            ))
            .unwrap(),
    );
    events.extend(
        decoder
            .push(&sse(
                "message",
                r#"{"choices":[{"index":0,"delta":{"content":"ok"},"finish_reason":"stop"}]}"#,
            ))
            .unwrap(),
    );
    events.extend(decoder.push(b"data: [DONE]\n\n").unwrap());
    let reasoning = events
        .iter()
        .find_map(|event| match event {
            ModelEvent::ReasoningDone {
                replay: Some(replay),
                ..
            } => Some(replay.clone()),
            _ => None,
        })
        .expect("doubao reasoning replay");
    assert_eq!(reasoning.namespace, "completions.doubao");
    assert_eq!(reasoning.payload["encrypted_content"], "signed");

    let foreign = OpaqueReplayState::new(
        "completions.qwen",
        1,
        reasoning.producer.clone(),
        serde_json::json!({"text": "foreign"}),
    );
    let request = ModelRequestInput::new(
        "doubao-seed-2-0",
        vec![ModelMessage {
            role: MessageRole::Assistant,
            content: vec![
                ContentPart::Reasoning {
                    item_id: "reasoning".into(),
                    text: "plan".into(),
                    replay: Some(reasoning),
                    progress_update: false,
                },
                ContentPart::Reasoning {
                    item_id: "foreign".into(),
                    text: "foreign".into(),
                    replay: Some(foreign),
                    progress_update: false,
                },
                ContentPart::Text("ok".into()),
            ],
        }],
    );
    let body: Value =
        serde_json::from_slice(&binding.prepare_request(&request).unwrap().body).unwrap();
    assert_eq!(body["messages"][0]["reasoning_content"], "plan");
    assert_eq!(body["messages"][0]["encrypted_content"], "signed");
    assert!(!body.to_string().contains("foreign"));
    let mut json_decoder = binding.new_decoder(ResponseMode::Json);
    json_decoder.push(br#"{"choices":[{"index":0,"message":{"content":"ok","encrypted_content":"opaque-only"},"finish_reason":"stop"}]}"#).unwrap();
    let events = json_decoder.finish().unwrap();
    assert!(events.iter().any(
        |event| matches!(event, ModelEvent::ReasoningDone { text, replay: Some(replay), .. }
        if text.is_empty() && replay.payload["encrypted_content"] == "opaque-only")
    ));
}

#[test]
fn completions_default_variant_matches_model_families() {
    let adapter = CompletionsAdapter::new();
    for (model, expected) in [
        ("deepseek-flash", "deepseek"),
        ("deepseek-ai/DeepSeek-V4-Pro", "deepseek"),
        ("Qwen/Qwen2.5-72B-Instruct", "qwen"),
        ("qwen4-max", "qwen"),
        ("qwq-32b", "qwen"),
        ("moonshotai/kimi-k3", "kimi"),
        ("z-ai/GLM-5.4", "glm"),
        ("doubao-seed-2-1", "doubao"),
        ("MiniMaxAI/MiniMax-M4", "minimax"),
        ("ep-1234", "standard"),
        ("custom-deepseek-chat", "standard"),
        ("qwenish", "standard"),
        ("gpt-5.5", "standard"),
        ("claude-opus-5-5", "standard"),
    ] {
        assert_eq!(adapter.default_variant(model).as_str(), expected, "{model}");
    }
}

#[test]
fn minimax_provider_errors_preserve_code_and_message() {
    let binding = completions_binding("minimax");
    let error =
        br#"{"base_resp":{"status_code":2013,"status_msg":"model requires adaptive thinking"}}"#;
    let mut json = binding.new_decoder(ResponseMode::Json);
    json.push(error).unwrap();
    let json_events = json.finish().unwrap();
    let mut stream = binding.new_decoder(ResponseMode::Sse);
    stream.push(b"data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"partial\"},\"finish_reason\":\"stop\"}]}\n\n").unwrap();
    let mut stream_events = stream
        .push(&sse("message", std::str::from_utf8(error).unwrap()))
        .unwrap();
    stream_events.extend(stream.push(b"data: [DONE]\n\n").unwrap());
    stream_events.extend(stream.finish().unwrap());
    for events in [json_events, stream_events] {
        assert!(matches!(events.as_slice(), [ModelEvent::Failure(failure)]
            if failure.code.as_deref() == Some("2013")
                && failure.detail() == "model requires adaptive thinking"));
    }
    let failure = binding
        .decode_http_error(400, error, RetryHint::Retryable)
        .unwrap();
    assert_eq!(failure.code.as_deref(), Some("2013"));
    assert_eq!(failure.retry_hint, RetryHint::Never);
}

fn qwen_binding(thinking_budget: u32) -> Arc<dyn ProtocolBinding> {
    let settings = toml::from_str::<serde_json::Map<String, serde_json::Value>>(&format!(
        "thinking_budget = {thinking_budget}"
    ))
    .unwrap();
    CompletionsAdapter::new()
        .bind(ProtocolBindInput::new(
            BindingIdentity::new(
                ProtocolId::new("completions").unwrap(),
                ProfileIdentity::new("qwen").unwrap(),
                RouteIdentity::new("route").unwrap(),
            ),
            "https://dashscope.aliyuncs.com/compatible-mode/v1/chat/completions",
            BindingFlavor::new("qwen").unwrap(),
            ProfileSettings::default(),
            ProtocolSettings::new(settings),
            RouteCapabilities::default(),
            GenerationSupport::default(),
        ))
        .unwrap()
}

#[test]
fn completions_deepseek_joins_assistant_text_but_keeps_user_parts() {
    let binding = completions_binding("deepseek");
    let request = ModelRequestInput::new(
        "deepseek",
        vec![
            ModelMessage {
                role: MessageRole::Assistant,
                content: vec![
                    ContentPart::Text("before".into()),
                    ContentPart::Text("after".into()),
                ],
            },
            ModelMessage {
                role: MessageRole::User,
                content: vec![
                    ContentPart::Text("see".into()),
                    ContentPart::Image {
                        media_type: "image/png".into(),
                        data: vec![1, 2, 3],
                    },
                ],
            },
        ],
    );
    let body: Value =
        serde_json::from_slice(&binding.prepare_request(&request).unwrap().body).unwrap();
    assert_eq!(body["messages"][0]["content"], "beforeafter");
    assert!(body["messages"][0]["content"].is_string());
    assert_eq!(body["messages"][1]["content"][0]["type"], "text");
    assert_eq!(body["messages"][1]["content"][1]["type"], "image_url");
}

#[test]
fn completions_glm_maps_official_finish_reasons() {
    for (reason, expected) in [
        ("sensitive", TerminalStatus::ContentFilter),
        ("model_context_window_exceeded", TerminalStatus::Length),
    ] {
        let binding = completions_binding("glm");
        let mut decoder = binding.new_decoder(ResponseMode::Json);
        let body = format!(
            r#"{{"choices":[{{"index":0,"message":{{"content":"x"}},"finish_reason":"{reason}"}}]}}"#
        );
        decoder.push(body.as_bytes()).unwrap();
        let events = decoder.finish().unwrap();
        assert_eq!(
            events.last(),
            Some(&ModelEvent::Terminal { status: expected }),
            "{reason}"
        );
    }

    let binding = completions_binding("glm");
    let mut decoder = binding.new_decoder(ResponseMode::Json);
    decoder
        .push(br#"{"choices":[{"index":0,"message":{"content":"x"},"finish_reason":"network_error"}]}"#)
        .unwrap();
    let events = decoder.finish().unwrap();
    assert!(matches!(
        events.last(),
        Some(ModelEvent::Failure(failure))
            if failure.code.as_deref() == Some("network_error")
                && failure.retry_hint == RetryHint::Retryable
    ));

    let mut standard = completions_binding("standard").new_decoder(ResponseMode::Json);
    standard
        .push(br#"{"choices":[{"index":0,"message":{"content":"x"},"finish_reason":"sensitive"}]}"#)
        .unwrap();
    assert!(standard.finish().is_err());
}

#[test]
fn completions_dialects_do_not_retry_unavailable_quota_codes() {
    let kimi = completions_binding("kimi");
    let failure = kimi
        .decode_http_error(
            429,
            br#"{"error":{"code":"exceeded_current_quota_error","message":"quota"}}"#,
            RetryHint::Retryable,
        )
        .unwrap();
    assert_eq!(failure.retry_hint, RetryHint::Never);

    let glm = completions_binding("glm");
    for code in ["1113", "1309", "1310", "1311", "1314", "1315"] {
        let body = format!(r#"{{"error":{{"code":"{code}","message":"unavailable"}}}}"#);
        let failure = glm
            .decode_http_error(429, body.as_bytes(), RetryHint::Retryable)
            .unwrap();
        assert_eq!(failure.retry_hint, RetryHint::Never, "{code}");
        assert_eq!(
            failure.summary().reason,
            crate::model::FailureReason::QuotaExceeded
        );
    }
    for code in ["1302", "1305"] {
        let body = format!(r#"{{"error":{{"code":"{code}","message":"transient"}}}}"#);
        let failure = glm
            .decode_http_error(429, body.as_bytes(), RetryHint::Retryable)
            .unwrap();
        assert_eq!(failure.retry_hint, RetryHint::Retryable, "{code}");
    }
}

#[test]
fn completions_minimax_omits_audio_but_keeps_text_and_images() {
    let binding = completions_binding("minimax");
    let request = ModelRequestInput::new(
        "minimax-m4",
        vec![ModelMessage {
            role: MessageRole::User,
            content: vec![
                ContentPart::Text("voice".into()),
                ContentPart::File {
                    filename: "note.wav".into(),
                    media_type: "audio/wav".into(),
                    data: vec![1, 2, 3],
                },
                ContentPart::Image {
                    media_type: "image/png".into(),
                    data: vec![1, 2, 3],
                },
            ],
        }],
    );
    let body: Value =
        serde_json::from_slice(&binding.prepare_request(&request).unwrap().body).unwrap();
    let parts = body["messages"][0]["content"].as_array().unwrap();
    assert_eq!(parts.len(), 3);
    assert_eq!(parts[0]["type"], "text");
    assert_eq!(parts[1]["type"], "text");
    assert!(parts[1]["text"].as_str().unwrap().contains("note.wav"));
    assert_eq!(parts[2]["type"], "image_url");
    assert!(!body.to_string().contains("input_audio"));
}

#[test]
fn completions_qwen_rejects_zero_budget_only_for_qwen4_max() {
    let error = qwen_binding(0)
        .prepare_request(&ModelRequestInput::new("qwen4-max", Vec::new()))
        .unwrap_err();
    assert_eq!(error.code.as_deref(), Some("unsupported_request_field"));

    let body: Value = serde_json::from_slice(
        &qwen_binding(0)
            .prepare_request(&ModelRequestInput::new("qwen3-max", Vec::new()))
            .unwrap()
            .body,
    )
    .unwrap();
    assert_eq!(body["thinking_budget"], 0);
}

#[test]
fn completions_default_reasoning_efforts_follow_dialect_models() {
    for (flavor, model, expected) in [
        ("kimi", "kimi-k3", &["low", "high", "max"][..]),
        ("kimi", "kimi-k2.6", &["none"][..]),
        ("kimi", "kimi-k2.7", &[][..]),
        ("glm", "glm-5.4", &["low", "high", "max"][..]),
        ("glm", "glm-5.2", &["low", "high", "max"][..]),
        ("glm", "glm-4.5", &["none"][..]),
        (
            "minimax",
            "MiniMax-M4",
            &["low", "medium", "high", "xhigh", "max"][..],
        ),
        ("minimax", "minimax-m3", &["none"][..]),
        (
            "standard",
            "gpt-5",
            &["none", "minimal", "low", "medium", "high", "xhigh"][..],
        ),
    ] {
        let binding = completions_binding(flavor);
        assert_eq!(
            binding.default_reasoning_efforts(model),
            expected,
            "{flavor} {model}"
        );
    }
    assert!(
        qwen_binding(1024)
            .default_reasoning_efforts("qwen4-max")
            .is_empty()
    );
}
