use super::*;

use crate::agent::{ToolExecutionSummaryEvent, ValidationAdvisory};
use crate::event_store::{TranscriptEvent, TranscriptRecord};
use crate::projection::context_tree::state::ContextNodeStatus;
use crate::projection::context_view::{ContextBlockId, ContextViewStatus};
use crate::projection::protocol_frames::AssistantPart;
use crate::projection::runtime_context::RuntimeChildSession;
use crate::projection::user_content::{UserAttachment, UserMessagePart, UserSkillMaterial};
use crate::projection::{
    project_context_tree, project_context_view as project_restored_context_view,
    project_session_restore_snapshot, restore_session_history_projection,
};
use crate::tool::ToolResult;
use serde_json::json;

fn metadata(context_window: u64) -> ModelRequestMetadata {
    ModelRequestMetadata {
        context_window: Some(context_window),
        max_output_tokens: Some(256),
        supports_tools: true,
        supports_reasoning: false,
        ..Default::default()
    }
}

fn image_attachment(label: &str, payload_len: usize) -> UserAttachment {
    UserAttachment {
        id: format!("image-{label}"),
        label: label.to_string(),
        mime: "image/png".into(),
        data_url: format!("data:image/png;base64,{}", "x".repeat(payload_len)),
    }
}

fn with_manual_skill(mut content: UserMessageContent, body: &str) -> UserMessageContent {
    content.selected_skills = vec!["skill-a".into()];
    content.skill_material = vec![UserSkillMaterial {
        name: "skill-a".into(),
        content: Some(body.into()),
    }];
    content
}

fn image_history(payload_len: usize) -> Vec<HistoryItem> {
    let input_image = image_attachment("input.png", payload_len);
    let tool_image = image_attachment("tool.png", payload_len);
    vec![
        HistoryItem::user_content(with_manual_skill(
            UserMessageContent::from_parts(vec![
                UserMessagePart::Text {
                    text: "before".into(),
                },
                UserMessagePart::Attachment {
                    attachment: input_image,
                },
                UserMessagePart::Text {
                    text: "after".into(),
                },
            ]),
            "manual skill",
        )),
        HistoryItem::AssistantTurn {
            parts: vec![AssistantPart::ToolCall(HistoryToolCall {
                call_id: "call-image".into(),
                name: "read".into(),
                arguments_json: "{}".into(),
            })],
        },
        HistoryItem::ToolOutput {
            call_id: "call-image".into(),
            output_json: "{\"ok\":true}".into(),
            attachments: vec![tool_image],
        },
    ]
}

fn metadata_with_effective_input_limit(
    context_window: u64,
    effective_input_limit_tokens: u64,
) -> ModelRequestMetadata {
    ModelRequestMetadata {
        effective_input_limit_tokens: Some(effective_input_limit_tokens),
        ..metadata(context_window)
    }
}

#[test]
fn model_image_projection_covers_all_capability_combinations() {
    let original = history_items_to_frames(&image_history(8));
    let input_parts = vec![
        UserMessagePart::Text {
            text: "before".into(),
        },
        UserMessagePart::Attachment {
            attachment: image_attachment("input.png", 8),
        },
        UserMessagePart::Text {
            text: "after".into(),
        },
    ];
    for supports_input_images in [false, true] {
        let mut projected = original.clone();
        let model = ModelRequestMetadata {
            supports_input_images,
            ..metadata(8_192)
        };
        project_model_images(&mut projected, &model);

        let ProtocolFrameItem::UserMessage { content } = &projected[0].item else {
            panic!("expected user frame");
        };
        assert_eq!(content.selected_skills, vec!["skill-a"]);
        assert_eq!(
            content.skill_material[0].content.as_deref(),
            Some("manual skill")
        );
        if supports_input_images {
            assert_eq!(content.parts(), input_parts);
        } else {
            assert_eq!(
                content.parts(),
                vec![
                    UserMessagePart::Text {
                        text: "before".into(),
                    },
                    UserMessagePart::Text {
                        text: "[Image: input.png]".into(),
                    },
                    UserMessagePart::Text {
                        text: "after".into(),
                    },
                ]
            );
        }

        let ProtocolFrameItem::ToolOutput {
            output_json,
            attachments,
            ..
        } = &projected[2].item
        else {
            panic!("expected tool output frame");
        };
        if supports_input_images {
            assert_eq!(output_json, "{\"ok\":true}");
            assert_eq!(attachments, &vec![image_attachment("tool.png", 8)]);
        } else {
            assert_eq!(output_json, "{\"ok\":true}\n[Image: tool.png]");
            assert!(attachments.is_empty());
        }
        assert_eq!(projected[0].history_index, original[0].history_index);
        assert_eq!(projected[2].history_index, original[2].history_index);
        assert_eq!(projected[0].runtime_frame_id, original[0].runtime_frame_id);
        assert_eq!(
            projected[2].source_provenance,
            original[2].source_provenance
        );
    }
}

#[test]
fn disabled_model_images_do_not_affect_plan_size_and_fit_tight_budget() {
    let small = build_test_request(TestRequestBuilderInput {
        model_id: "gpt-test",
        model: metadata(1_024),
        prelude: &[],
        history: &image_history(8),
        protected_start_index: 0,
        tools: &[],
    })
    .expect("placeholder projection should fit the tight budget");
    let large = build_test_request(TestRequestBuilderInput {
        model_id: "gpt-test",
        model: metadata(1_024),
        prelude: &[],
        history: &image_history(80_000),
        protected_start_index: 0,
        tools: &[],
    })
    .expect("large disabled images should fit the same tight budget");

    assert_eq!(small.budget, large.budget);
    assert_eq!(
        small.prompt_plan.token_report(),
        large.prompt_plan.token_report()
    );
    assert_eq!(
        small
            .prompt_plan
            .segments
            .iter()
            .map(|segment| {
                (
                    &segment.text,
                    &segment.content,
                    segment.tokens.estimated_input_tokens,
                )
            })
            .collect::<Vec<_>>(),
        large
            .prompt_plan
            .segments
            .iter()
            .map(|segment| {
                (
                    &segment.text,
                    &segment.content,
                    segment.tokens.estimated_input_tokens,
                )
            })
            .collect::<Vec<_>>()
    );

    let enabled = build_test_request(TestRequestBuilderInput {
        model_id: "gpt-test",
        model: ModelRequestMetadata {
            supports_input_images: true,
            ..metadata(16_384)
        },
        prelude: &[],
        history: &image_history(8),
        protected_start_index: 0,
        tools: &[],
    })
    .expect("enabled image request should build with visual budget");
    let enabled_user = enabled
        .prompt_plan
        .segments
        .iter()
        .find(|segment| matches!(segment.content, PromptSegmentContent::UserContent { .. }))
        .expect("enabled user image segment");
    let disabled_user = small
        .prompt_plan
        .segments
        .iter()
        .find(|segment| matches!(segment.content, PromptSegmentContent::UserContent { .. }))
        .expect("disabled user image segment");
    assert!(matches!(
        &enabled_user.content,
        PromptSegmentContent::UserContent { content } if !content.attachments.is_empty()
    ));
    assert!(
        enabled_user.tokens.estimated_input_tokens.unwrap()
            > disabled_user.tokens.estimated_input_tokens.unwrap()
    );
}

#[test]
fn planner_image_projection_preserves_snapshot() {
    let item = HistoryItem::user_content(
        UserMessageContent::from_parts(vec![UserMessagePart::Attachment {
            attachment: image_attachment("snapshot.png", 80_000),
        }])
        .with_selected_skills(vec!["skill-a".into()]),
    );
    let stable_key = ProtocolFrame::from_history_item(0, &item).stable_prompt_key();
    let frame = RuntimeFrame::new(
        RuntimeFrameKind::User,
        FrameVisibility::Active,
        RuntimeFrameProvenance::new(RuntimeSource::Derived),
        RuntimeFrameIdSeed {
            frame_kind: RuntimeFrameKind::User,
            source: RuntimeSource::Derived,
            ordinal: 0,
            stable_key: &stable_key,
            source_span: None,
        },
    )
    .with_protocol(item);
    let mut snapshot = RuntimeSnapshot::new("image-projection");
    snapshot.push_frame(frame);
    let before = snapshot.clone();
    let model = metadata(1_024);
    PromptPlanner::plan(PromptPlannerInput {
        history_prefix: &[],
        model: &model,
        model_id: "gpt-test",
        prelude: &[],
        snapshot: &snapshot,
        tools: &[],
        protected_context_policy: ProtectedContextPolicy::from_configured_reserve(None, 0),
    })
    .expect("disabled image projection should fit");
    assert_eq!(snapshot, before);
}

fn deepseek_metadata() -> ModelRequestMetadata {
    ModelRequestMetadata {
        supports_reasoning: true,
        reasoning_effort: Some(ModelReasoningEffort::High),
        max_output_tokens: Some(32_768),
        ..metadata(384_000)
    }
}

fn transcript_record(sequence: u64, event: TranscriptEvent) -> TranscriptRecord {
    TranscriptRecord {
        session_id: "s".into(),
        sequence,
        timestamp_ms: 0,
        context_branch_id: None,
        event,
    }
}

#[test]
fn anthropic_logical_units_preserve_one_unit_per_prompt_segment() {
    let result = build_test_request(TestRequestBuilderInput {
        model_id: "claude-test",
        model: metadata(8_192),
        prelude: &[
            PromptMessage::system("system"),
            PromptMessage::developer("developer"),
        ],
        history: &[
            HistoryItem::user("question"),
            HistoryItem::assistant("answer"),
        ],
        protected_start_index: 2,
        tools: &[],
    })
    .expect("anthropic request builds");

    let segment_count = result.prompt_plan.segments.len();
    assert!(segment_count > 0);
    assert_eq!(observe_logical_request(&result).units.len(), segment_count);
}

#[test]
fn skill_bodies_keep_the_role_and_budget_of_their_history_unit() {
    let build = |body: &str, limit: u64| {
        build_test_request(TestRequestBuilderInput {
            model_id: "deepseek-v4-flash",
            model: ModelRequestMetadata {
                effective_input_limit_tokens: Some(limit),
                ..deepseek_metadata()
            },
            prelude: &[PromptMessage::developer_with_origin(
                "skill-a, skill-b",
                PromptMessageOrigin::SkillCatalog,
            )],
            history: &[
                HistoryItem::user_content(with_manual_skill("question".into(), body)),
                HistoryItem::AssistantTurn {
                    parts: vec![AssistantPart::ToolCall(HistoryToolCall {
                        call_id: "load".into(),
                        name: "skill".into(),
                        arguments_json: r#"{"name":"skill-b"}"#.into(),
                    })],
                },
                HistoryItem::ToolOutput {
                    call_id: "load".into(),
                    output_json: r#"{"ok":true,"tool":"skill","data":{"name":"skill-b","content":"tool body"}}"#.into(),
                    attachments: Vec::new(),
                },
                HistoryItem::user("next"),
            ],
            protected_start_index: 3,
            tools: &[],
        })
        .unwrap()
    };
    let body = "manual body".repeat(100);
    let full = build(&body, 8192);
    let short = build("short", 8192);
    let units = observe_logical_request(&full).units;
    let short_units = observe_logical_request(&short).units;
    assert_eq!(units[0], short_units[0]);
    assert_ne!(units[1].digest, short_units[1].digest);
    assert!(units[1].estimated_tokens > short_units[1].estimated_tokens);
    let [catalog, user, call, result, next] = full.prompt_plan.segments.as_slice() else {
        panic!("expected catalog, user, skill call, result and next input");
    };
    assert_eq!(catalog.role, PromptSegmentRole::Developer);
    assert_eq!(user.role, PromptSegmentRole::User);
    assert!(user.text.contains(&body));
    assert_eq!(call.role, PromptSegmentRole::Assistant);
    assert_eq!(result.role, PromptSegmentRole::Tool);
    assert!(
        matches!(&result.content, PromptSegmentContent::ToolOutput { call_id, output_json, .. }
        if call_id == "load" && output_json.contains("tool body"))
    );

    let with_tool = build(&body, full.budget.estimated_request_tokens - 1);
    assert_eq!(with_tool.budget.retained_history_items, 3);
    let tight = build(&body, with_tool.budget.estimated_request_tokens - 1);
    assert_eq!(tight.budget.retained_history_items, 1);
    let texts = tight
        .prompt_plan
        .segments
        .iter()
        .map(|s| &s.text)
        .collect::<Vec<_>>();
    assert_eq!(texts, [&catalog.text, &next.text]);
}

#[test]
fn orphan_tool_outputs_fail_fast_when_building_chat_request() {
    let history = vec![
        HistoryItem::context_summary("旧工具调用已总结"),
        HistoryItem::ToolOutput {
            call_id: "call-orphan".into(),
            output_json: r#"{"ok":true}"#.into(),
            attachments: Vec::new(),
        },
        HistoryItem::user("continue"),
    ];

    let error = build_test_request(TestRequestBuilderInput {
        model_id: "chat-test",
        model: metadata(8192),
        prelude: &[],
        history: &history,
        protected_start_index: 2,
        tools: &[],
    })
    .expect_err("orphan tool output must fail");
    assert!(error.to_string().contains("orphan tool output"));
}

#[test]
fn truncates_oldest_history_but_keeps_protected_items() {
    let long = "x".repeat(10_000);
    let history = vec![
        HistoryItem::user("old"),
        HistoryItem::assistant(long),
        HistoryItem::user("current"),
    ];
    let result = build_test_request(TestRequestBuilderInput {
        model_id: "gpt-test",
        model: metadata(1200),
        prelude: &[],
        history: &history,
        protected_start_index: 2,
        tools: &[],
    })
    .expect("request builds");

    assert!(result.budget.truncated);
    assert!(
        result
            .prompt_plan
            .segments
            .iter()
            .any(|segment| segment.text == "current")
    );
}

#[test]
fn effective_input_limit_counts_tool_schema_tokens() {
    let history = vec![HistoryItem::user("current")];
    let tools = vec![ToolSpec {
        name: "read_file".to_string(),
        description: "read a file".to_string(),
        parameters: json!({
            "type": "object",
            "properties": { "path": { "type": "string" } },
            "required": ["path"],
            "additionalProperties": false
        }),
        strict: true,
        origin: ToolOrigin::Builtin,
    }];

    let capped = build_test_request(TestRequestBuilderInput {
        model_id: "gpt-test",
        model: metadata_with_effective_input_limit(32_000, 2_000),
        prelude: &[],
        history: &history,
        protected_start_index: 0,
        tools: &tools,
    })
    .expect("effective-input-limited request with tools builds");

    assert!(capped.budget.estimated_tools_tokens > 0);
    assert_eq!(
        capped.budget.input_budget_tokens + capped.budget.estimated_tools_tokens,
        2_000
    );
    assert!(capped.budget.estimated_request_tokens <= 2_000);
}

#[test]
fn auto_output_with_output_equal_to_context_keeps_input_budget() {
    let model = ModelRequestMetadata {
        context_window: Some(8_192),
        output_limit: Some(8_192),
        output_auto: true,
        supports_tools: true,
        ..Default::default()
    };

    assert_eq!(
        effective_input_budget_tokens(&model, &[]),
        8_192 - 8_192 / 4 - 256
    );
    assert_eq!(
        model.output_tokens_for_input(1_000).unwrap(),
        Some(8_192 - 1_000 - 256)
    );
}

#[test]
fn official_input_limit_caps_input_budget() {
    let model = ModelRequestMetadata {
        context_window: Some(128_000),
        input_limit: Some(16_000),
        output_limit: Some(8_192),
        output_auto: true,
        supports_tools: true,
        ..Default::default()
    };

    assert_eq!(effective_input_budget_tokens(&model, &[]), 16_000);
}

#[test]
fn explicit_and_omitted_output_tokens_are_preserved() {
    let explicit = ModelRequestMetadata {
        context_window: Some(8_192),
        max_output_tokens: Some(6_000),
        ..Default::default()
    };
    assert_eq!(
        explicit.output_tokens_for_input(8_000).unwrap(),
        Some(6_000)
    );

    let omitted = ModelRequestMetadata {
        context_window: Some(8_192),
        ..Default::default()
    };
    assert_eq!(omitted.output_tokens_for_input(8_000).unwrap(), None);
    assert_eq!(omitted.history_output_reserve_tokens(), 1_024);

    let omitted_with_limit = ModelRequestMetadata {
        context_window: Some(524_288),
        output_limit: Some(262_144),
        output_auto: false,
        max_output_tokens: None,
        ..Default::default()
    };
    assert_eq!(
        omitted_with_limit.output_tokens_for_input(8_000).unwrap(),
        None
    );
    assert_eq!(
        omitted_with_limit.history_output_reserve_tokens(),
        524_288 / 4
    );

    let omitted_with_small_limit = ModelRequestMetadata {
        context_window: Some(128_000),
        output_limit: Some(8_192),
        output_auto: false,
        max_output_tokens: None,
        ..Default::default()
    };
    assert_eq!(
        omitted_with_small_limit.history_output_reserve_tokens(),
        8_192
    );
}

#[test]
fn returns_error_when_protected_current_turn_exceeds_input_budget() {
    let history = vec![
        HistoryItem::user("old context"),
        HistoryItem::assistant("old reply"),
        HistoryItem::user("x".repeat(20_000)),
    ];

    let err = build_test_request(TestRequestBuilderInput {
        model_id: "gpt-test",
        model: metadata(1024),
        prelude: &[],
        history: &history,
        protected_start_index: 2,
        tools: &[],
    })
    .expect_err("protected current turn should fail fast");

    let message = err.to_string();
    assert!(message.contains("protected current context exceeds input budget"));
    assert!(message.contains("protected/current context tokens"));
}

#[test]
fn returns_error_when_protected_current_turn_exceeds_effective_input_limit() {
    let history = vec![HistoryItem::user("x".repeat(20_000))];

    let err = build_test_request(TestRequestBuilderInput {
        model_id: "gpt-test",
        model: metadata_with_effective_input_limit(32_000, 300),
        prelude: &[],
        history: &history,
        protected_start_index: 0,
        tools: &[],
    })
    .expect_err("effective-input-limited protected current turn should fail fast");

    let message = err.to_string();
    assert!(message.contains("protected/current context tokens"));
    assert!(message.contains("exceed budget (300)"));
}

#[test]
fn rejects_zero_effective_input_limit_metadata() {
    let err = build_test_request(TestRequestBuilderInput {
        model_id: "gpt-test",
        model: ModelRequestMetadata {
            effective_input_limit_tokens: Some(0),
            ..metadata(32_000)
        },
        prelude: &[],
        history: &[HistoryItem::user("current")],
        protected_start_index: 0,
        tools: &[],
    })
    .expect_err("zero effective input limit should fail fast");

    assert!(
        err.to_string()
            .contains("model.effective_input_limit_tokens must be greater than 0")
    );
}

#[test]
fn planner_is_pure_deterministic_and_preserves_protected_tool_groups() {
    let frame = |kind, ordinal, item| {
        RuntimeFrame::new(
            kind,
            FrameVisibility::Active,
            RuntimeFrameProvenance::new(RuntimeSource::Transcript),
            RuntimeFrameIdSeed {
                frame_kind: kind,
                source: RuntimeSource::Transcript,
                ordinal,
                stable_key: "planner-purity",
                source_span: None,
            },
        )
        .with_protocol(item)
    };
    let tool_call = frame(
        RuntimeFrameKind::ToolCall,
        0,
        ProtocolFrameItem::AssistantTurn {
            parts: vec![AssistantPart::ToolCall(HistoryToolCall {
                call_id: "call-1".into(),
                name: "read".into(),
                arguments_json: "{}".into(),
            })],
        },
    );
    let tool_output = frame(
        RuntimeFrameKind::ToolOutput,
        1,
        ProtocolFrameItem::ToolOutput {
            call_id: "call-1".into(),
            output_json: r#"{"ok":true}"#.into(),
            attachments: Vec::new(),
        },
    );
    let user = frame(
        RuntimeFrameKind::User,
        2,
        ProtocolFrameItem::UserMessage {
            content: UserMessageContent::from("current request"),
        },
    );
    let mut snapshot = RuntimeSnapshot::new("planner-purity");
    snapshot.compaction.protected_frame_ids.push(tool_output.id);
    snapshot.push_frame(tool_call);
    snapshot.push_frame(tool_output);
    snapshot.push_frame(user);
    let mut retired = frame(
        RuntimeFrameKind::Assistant,
        3,
        ProtocolFrameItem::AssistantTurn {
            parts: vec![AssistantPart::Text {
                text: "RETIRED-PLANNER-FRAME".into(),
            }],
        },
    );
    retired.visibility = FrameVisibility::Retired;
    snapshot.push_frame(retired);
    let before = snapshot.clone();
    let model = metadata(8192);
    let input = PromptPlannerInput {
        history_prefix: &[],
        model: &model,
        model_id: "gpt-test",
        prelude: &[PromptMessage::system("system")],
        snapshot: &snapshot,
        tools: &[],
        protected_context_policy: ProtectedContextPolicy::from_configured_reserve(None, 0),
    };

    let first = PromptPlanner::plan(input.clone()).expect("planner succeeds");
    let second = PromptPlanner::plan(input).expect("planner repeats");

    assert_eq!(snapshot, before);
    assert_eq!(first.prompt_plan.segments, second.prompt_plan.segments);
    assert_eq!(first.budget, second.budget);
    assert_eq!(
        first.prompt_plan.stable_prefix_hash(),
        second.prompt_plan.stable_prefix_hash()
    );
    assert!(first.prompt_plan.segments.iter().any(|segment| {
        matches!(
            segment.content,
            PromptSegmentContent::AssistantToolCalls { ref parts, .. }
                if crate::projection::protocol_frames::assistant_parts_calls(parts)
                    .any(|call| call.call_id == "call-1")
        )
    }));
    assert!(first.prompt_plan.segments.iter().any(|segment| {
        matches!(
            segment.content,
            PromptSegmentContent::ToolOutput { ref call_id, .. } if call_id == "call-1"
        )
    }));
    assert!(
        first
            .prompt_plan
            .segments
            .iter()
            .all(|segment| segment.text != "RETIRED-PLANNER-FRAME")
    );
}

mod integration_tests {
    use super::*;

    #[test]
    fn restored_context_view_remains_separate_from_provider_prompt() {
        let large_stdout = "stdout-body-".repeat(1_000);
        let large_stderr = "stderr-body-".repeat(1_000);
        let records = vec![
            transcript_record(
                1,
                TranscriptEvent::SessionStarted {
                    model: "gpt-test".into(),
                },
            ),
            transcript_record(
                2,
                TranscriptEvent::UserMessage {
                    content: UserMessageContent::from(
                        "MUST keep raw transcript events append-only; do not purge requirements",
                    ),
                },
            ),
            transcript_record(
                3,
                TranscriptEvent::ContextNodeCreated {
                    node_id: "child".into(),
                    parent_node_id: Some("root".into()),
                    label: Some("Restored child".into()),
                    purpose: Some("Replay projected context tree".into()),
                    block_ref: None,
                    source_ref: None,
                },
            ),
            transcript_record(
                4,
                TranscriptEvent::ContextNodeLifecycle {
                    node_id: "root".into(),
                    status: ContextNodeStatus::Inactive,
                },
            ),
            transcript_record(
                5,
                TranscriptEvent::ContextNodeLifecycle {
                    node_id: "child".into(),
                    status: ContextNodeStatus::Active,
                },
            ),
            transcript_record(
                6,
                TranscriptEvent::ToolExecutionSummary(ToolExecutionSummaryEvent {
                    duration_ms: None,
                    args_json_bytes: None,
                    turn_id: 1,
                    call_id: "call-write".into(),
                    name: "fs__write".into(),
                    status: "executed".into(),
                    rejection: None,
                    effect_kind: "write".into(),
                    primary_path: Some("src/lib.rs".into()),
                    command: None,
                }),
            ),
            transcript_record(
                7,
                TranscriptEvent::PermissionDecision {
                    call_id: Some("call-shell".into()),
                    tool: "shell__exec".into(),
                    args: json!({"command": "cargo test --quiet"}),
                    allowed: false,
                    reason: Some("Denied from restored permission prompt".into()),
                    reviewer: None,
                    approval: None,
                    risk: None,
                    reviewer_child_session_id: None,
                },
            ),
            transcript_record(
                8,
                TranscriptEvent::Error {
                    model_failure: None,
                    message: "invariant violation: raw event missing".into(),
                },
            ),
            transcript_record(
                9,
                TranscriptEvent::ValidationAdvisory(ValidationAdvisory {
                    write_effects: 1,
                    validation_effects: 1,
                    failed_validation_effects: 1,
                    message: "cargo test failed".into(),
                }),
            ),
            transcript_record(
                10,
                TranscriptEvent::AssistantMessage {
                    content: "commit a270dda is current base".into(),
                },
            ),
            transcript_record(
                11,
                TranscriptEvent::AssistantMessage {
                    content: "soft archived note".into(),
                },
            ),
            transcript_record(
                12,
                TranscriptEvent::ContextViewOperationMetadata {
                    operation: "archive".into(),
                    node_id: None,
                    block_id: Some("block-seq-11-note".into()),
                    detail: None,
                },
            ),
            transcript_record(
                13,
                TranscriptEvent::AssistantMessage {
                    content: "soft removed note".into(),
                },
            ),
            transcript_record(
                14,
                TranscriptEvent::ContextViewOperationMetadata {
                    operation: "remove_from_view".into(),
                    node_id: None,
                    block_id: Some("block-seq-13-note".into()),
                    detail: None,
                },
            ),
            transcript_record(
                15,
                TranscriptEvent::ToolCallStarted {
                    call_id: "call-shell".into(),
                    name: "shell__exec".into(),
                    args: json!({"command": "cargo test --quiet"}),
                },
            ),
            transcript_record(
                16,
                TranscriptEvent::ToolCallFinished {
                    call_id: "call-shell".into(),
                    name: "shell__exec".into(),
                    ok: false,
                    output: ToolResult::err_with_data(
                        "shell__exec",
                        "command failed",
                        json!({
                            "status": 101,
                            "stdout": large_stdout,
                            "stdout_truncated": false,
                            "stderr": large_stderr,
                            "stderr_truncated": false,
                        }),
                    ),
                },
            ),
            transcript_record(
                17,
                TranscriptEvent::ContextSummaryArtifactMetadata {
                    node_id: "child".into(),
                    artifact_id: "summary-1".into(),
                    artifact_kind: "summary".into(),
                    version: Some(1),
                    summary: Some("child summary artifact".into()),
                    source_node_id: Some("child".into()),
                    source_block_id: Some("block-seq-10-note".into()),
                    source_start_sequence: Some(10),
                    source_end_sequence: Some(10),
                },
            ),
        ];
        let original_len = records.len();

        let snapshot =
            project_session_restore_snapshot("s".into(), records.clone()).expect("snapshot");
        let tree = project_context_tree(&records).expect("context tree");
        assert_eq!(tree.active_node_id().map(|id| id.as_str()), Some("child"));

        let projection = project_restored_context_view(&records).expect("context view");
        assert_eq!(
            projection
                .view_state
                .status(&ContextBlockId::new("block-seq-11-note").expect("archived block id")),
            Some(ContextViewStatus::Archived)
        );
        assert_eq!(
            projection
                .view_state
                .status(&ContextBlockId::new("block-seq-13-note").expect("removed block id")),
            Some(ContextViewStatus::RemovedFromView)
        );

        assert!(!snapshot.history.is_empty());
        let current_history = vec![HistoryItem::user("continue from restored context")];

        // ContextView remains available for TUI/tool addressing, while provider
        // requests are built solely from the supplied history frames.
        let result = build_test_request(TestRequestBuilderInput {
            model_id: "gpt-test",
            model: metadata(32_768),
            prelude: &[],
            history: &current_history,
            protected_start_index: 0,
            tools: &[],
        })
        .expect("request builds independently of restored projection");
        let rendered = result
            .prompt_plan
            .segments
            .iter()
            .map(|segment| segment.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");

        assert!(rendered.contains("continue from restored context"));
        assert!(!rendered.contains("[Context: Hard Context]"));
        assert!(
            !rendered
                .contains("MUST keep raw transcript events append-only; do not purge requirements")
        );
        assert!(!rendered.contains("Permission denied"));
        assert!(!rendered.contains("soft archived note"));
        assert!(!rendered.contains("soft removed note"));
        assert!(!rendered.contains(&large_stdout));
        assert!(!rendered.contains(&large_stderr));
        assert_eq!(records.len(), original_len);
    }

    #[test]
    fn tool_token_breakdown_uses_origin_conserves_total_and_omits_origin_from_json() {
        let builtin = ToolSpec {
            name: "shell__exec".into(),
            description: "Run a shell command".into(),
            parameters: json!({"type": "object", "properties": {"cmd": {"type": "string"}}}),
            strict: true,
            origin: ToolOrigin::Builtin,
        };
        let mcp = ToolSpec {
            name: "agent__docs_search".into(),
            description: "Search docs without any MCP prefix".into(),
            parameters: json!({"type": "object", "properties": {"query": {"type": "string"}}}),
            strict: false,
            origin: ToolOrigin::Mcp,
        };

        let serialized = serde_json::to_value(&mcp).expect("tool spec serializes");
        assert!(
            serialized.get("origin").is_none(),
            "origin must not be serialized onto provider wire: {serialized}"
        );

        assert_eq!(
            estimate_tool_token_breakdown(&[]),
            ToolTokenBreakdown::default()
        );

        let builtin_only = estimate_tool_token_breakdown(std::slice::from_ref(&builtin));
        assert_eq!(
            builtin_only,
            ToolTokenBreakdown {
                builtin: estimate_tools_tokens(std::slice::from_ref(&builtin)),
                mcp: 0,
            }
        );

        let mcp_only = estimate_tool_token_breakdown(std::slice::from_ref(&mcp));
        assert_eq!(
            mcp_only,
            ToolTokenBreakdown {
                builtin: 0,
                mcp: estimate_tools_tokens(std::slice::from_ref(&mcp)),
            }
        );

        let mixed_tools = vec![builtin, mcp];
        let mixed = estimate_tool_token_breakdown(&mixed_tools);
        assert!(mixed.builtin > 0 && mixed.mcp > 0, "{mixed:?}");
        assert_eq!(mixed.total(), estimate_tools_tokens(&mixed_tools));
    }

    #[test]
    fn auto_output_reserve_caps_at_32k_and_replay_payload_is_excluded_from_token_estimate() {
        let auto_large = ModelRequestMetadata {
            context_window: Some(200_000),
            output_limit: Some(64_000),
            output_auto: true,
            ..Default::default()
        };
        assert_eq!(auto_large.history_output_reserve_tokens(), 32_768);

        let plain = HistoryItem::AssistantTurn {
            parts: vec![
                crate::projection::protocol_frames::AssistantPart::Reasoning {
                    item_id: Some("rs-1".into()),
                    text: "short reasoning".into(),
                    replay: None,
                    progress_update: false,
                },
            ],
        };
        let with_replay = HistoryItem::AssistantTurn {
            parts: vec![
                crate::projection::protocol_frames::AssistantPart::Reasoning {
                    item_id: Some("rs-1".into()),
                    text: "short reasoning".into(),
                    replay: Some(crate::model::OpaqueReplayState::new(
                        "openai.responses",
                        1,
                        crate::model::ReplayProducer {
                            scope: crate::model::ReplayScope::Protocol,
                            protocol_id: crate::model::ProtocolId::new("responses").unwrap(),
                            profile_identity: None,
                            route_identity: None,
                        },
                        json!({ "encrypted_content": "A".repeat(100_000) }),
                    )),
                    progress_update: false,
                },
            ],
        };
        assert_eq!(
            estimate_history_item_tokens(&plain),
            estimate_history_item_tokens(&with_replay)
        );
    }
}
