use super::{ContextProjection, JournalEffect, persist_agent_event};
use crate::agent::{
    AgentEvent, CompactionBlocker, CompactionNoProgress, CompactionTrigger, ContextCompactionEvent,
    LlmRequestTelemetry, LlmRequestTelemetryPhase,
};
use crate::configuration::ApiProtocol;
use crate::event_store::{TranscriptEvent, read_records};
use crate::model::ModelTokenUsage;
use crate::projection::{restore_runtime_snapshot, restore_session_history};
use crate::session::TranscriptRecorder;
use crate::session::journal::persist_turn_start;
use crate::tool::ToolResult;
use serde_json::json;

fn recorder(name: &str) -> TranscriptRecorder {
    let directory = std::env::temp_dir().join(format!(
        "letcode-agent-event-journal-{name}-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ));
    TranscriptRecorder::create(directory).expect("create recorder")
}

fn telemetry(
    phase: LlmRequestTelemetryPhase,
    attempt: usize,
    usage: Option<ModelTokenUsage>,
) -> AgentEvent {
    AgentEvent::LlmRequestTelemetry(LlmRequestTelemetry {
        logical_request_id: "turn-7-iteration-2".into(),
        turn_id: 7,
        iteration: 2,
        attempt,
        phase,
        duration_ms: None,
        model: "test-model".into(),
        protocol: ApiProtocol::Responses,
        context_window_tokens: 1_000,
        input_budget_tokens: 800,
        estimated_request_tokens: 600,
        estimated_prelude_tokens: 100,
        estimated_protected_tokens: 50,
        protected_safe_ceiling_tokens: 600,
        protected_reserve_tokens: 200,
        estimated_unaddressable_protected_tokens: 10,
        estimated_retained_history_tokens: 200,
        estimated_tools_tokens: 100,
        estimated_required_fallback_tokens: 20,
        original_history_items: 4,
        retained_history_items: 3,
        dropped_history_items: 1,
        truncated: true,
        prompt_segment_count: 4,
        prompt_contributor_count: 3,
        prompt_composition: Vec::new(),
        prompt_stable_prefix_hash: Some("opaque-prefix-hash".into()),
        cache_first_volatile_index: Some(2),
        cache_configured: true,
        cache_hint_serialized: true,
        cache_retention_sent: None,
        cache_stable_prefix_segments: 2,
        cache_stable_prompt_tokens: 400,
        cache_volatile_prompt_tokens: 200,
        cacheable_prefix_tokens: 350,
        cache_stable_after_boundary_tokens: 50,
        local_prefix_fingerprint: Some("opaque-fingerprint".into()),
        routing_key: Some("opaque-routing-key".into()),
        tool_call_count_before: 1,
        tool_definitions_count: 2,
        adjacent_lcp_units: Some(2),
        adjacent_lcp_bytes: Some(128),
        adjacent_lcp_estimated_tokens: Some(32),
        current_unit_count: 3,
        first_breaker: None,
        cohort_comparable: true,
        cohort_changed: false,
        usage,
        cache_write_tokens: None,
        provider_response_id: Some("opaque-response-id".into()),
        error_class: None,
    })
}

#[test]
fn terminal_turn_events_clear_unfinished_reasoning_observations() {
    fn assert_boundary_clears(name: &str, boundary: impl FnOnce(&mut TranscriptRecorder)) {
        let mut recorder = recorder(name);
        persist_agent_event(
            &mut recorder,
            &AgentEvent::ReasoningDelta {
                item_id: "reused-reasoning".into(),
                delta: "Draft".into(),
            },
        )
        .expect("observe unfinished reasoning");
        boundary(&mut recorder);
        persist_agent_event(
            &mut recorder,
            &AgentEvent::ReasoningDone {
                item_id: "reused-reasoning".into(),
                text: "Recovered".into(),
            },
        )
        .expect("persist later reasoning without a new delta");

        let records = read_records(recorder.path()).expect("read records");
        assert!(matches!(
            records.last(),
            Some(crate::event_store::TranscriptRecord {
                event: TranscriptEvent::ReasoningMessage {
                    content,
                    duration_ms: None,
                },
                ..
            }) if content == "Recovered"
        ));
    }

    assert_boundary_clears("reasoning-turn-start-clear", |recorder| {
        persist_turn_start(
            recorder,
            TranscriptEvent::UserMessage {
                content: "next".into(),
            },
            crate::agent::TurnStartedEvent { turn_id: 2 },
        )
        .expect("start next turn");
    });
    assert_boundary_clears("reasoning-turn-final-clear", |recorder| {
        persist_agent_event(
            recorder,
            &AgentEvent::TurnFinalized(crate::agent::TurnFinalizedEvent {
                turn_id: 1,
                outcome: "completed".into(),
                tool_call_count: 0,
                continuation_count: 0,
                write_effects: 0,
                validation_effects: 0,
                failed_validation_effects: 0,
                validation_advisory_emitted: false,
                waiting_ms: None,
            }),
        )
        .expect("finalize turn");
    });
    assert_boundary_clears("reasoning-turn-interrupt-clear", |recorder| {
        recorder
            .record_turn_interrupted(Some(1))
            .expect("interrupt turn");
    });
}

#[test]
fn reasoning_duration_persists_from_first_delta_and_missing_start_stays_unknown() {
    let mut recorder = recorder("reasoning-duration");
    let delta = AgentEvent::ReasoningDelta {
        item_id: "reasoning-1".into(),
        delta: "Draft".into(),
    };
    let done = AgentEvent::ReasoningDone {
        item_id: "reasoning-1".into(),
        text: "Final".into(),
    };

    assert_eq!(
        persist_agent_event(&mut recorder, &delta).expect("observe reasoning delta"),
        JournalEffect::IGNORED
    );
    persist_agent_event(&mut recorder, &done).expect("persist reasoning");
    persist_agent_event(
        &mut recorder,
        &AgentEvent::ReasoningDone {
            item_id: "reasoning-without-delta".into(),
            text: "Recovered".into(),
        },
    )
    .expect("persist reasoning without delta");

    let records = read_records(recorder.path()).expect("read records");
    assert!(matches!(
        records.as_slice(),
        [
            crate::event_store::TranscriptRecord {
                event: TranscriptEvent::ReasoningMessage {
                    content: first,
                    duration_ms: Some(_),
                },
                ..
            },
            crate::event_store::TranscriptRecord {
                event: TranscriptEvent::ReasoningMessage {
                    content: second,
                    duration_ms: None,
                },
                ..
            }
        ] if first == "Final" && second == "Recovered"
    ));
}

#[test]
fn early_tool_execution_restores_after_completion_or_interruption() {
    for interrupted in [false, true] {
        let mut recorder = recorder(if interrupted {
            "early-interrupted"
        } else {
            "early-completed"
        });
        persist_turn_start(
            &mut recorder,
            TranscriptEvent::UserMessage {
                content: "inspect".into(),
            },
            crate::agent::TurnStartedEvent { turn_id: 1 },
        )
        .unwrap();
        let calls =
            ["early-1", "early-2"].map(|id| crate::agent::request_builder::HistoryToolCall {
                call_id: id.into(),
                name: "lookup".into(),
                arguments_json: "{}".into(),
            });
        for call in &calls {
            persist_agent_event(
                &mut recorder,
                &AgentEvent::ToolCallStarted {
                    call_id: call.call_id.clone(),
                    name: call.name.clone(),
                    args: json!({}),
                },
            )
            .unwrap();
        }
        persist_agent_event(
            &mut recorder,
            &AgentEvent::AssistantToolCallBatch {
                parts: vec![
                    crate::projection::protocol_frames::AssistantPart::Reasoning {
                        item_id: None,
                        text: "Read both inputs".into(),
                        replay: None,
                        progress_update: false,
                    },
                    crate::projection::protocol_frames::AssistantPart::Text {
                        text: "Inspecting".into(),
                    },
                    crate::projection::protocol_frames::AssistantPart::ToolCall(calls[0].clone()),
                    crate::projection::protocol_frames::AssistantPart::ToolCall(calls[1].clone()),
                ],
            },
        )
        .unwrap();
        for (index, call) in calls.iter().enumerate() {
            let event = if interrupted && index == 1 {
                AgentEvent::ToolCallCancelled {
                    call_id: call.call_id.clone(),
                    name: call.name.clone(),
                }
            } else {
                AgentEvent::ToolCallFinished {
                    call_id: call.call_id.clone(),
                    name: call.name.clone(),
                    ok: true,
                    duration_ms: Some(17),
                    output: ToolResult::ok("lookup", json!({"index": index})),
                }
            };
            persist_agent_event(&mut recorder, &event).unwrap();
        }
        if interrupted {
            recorder.record_turn_interrupted(Some(1)).unwrap();
        }
        let records = read_records(recorder.path()).unwrap();
        let mut history = restore_session_history(&records).unwrap();
        assert_eq!(
            history
                .iter()
                .filter(|item| matches!(item,
                    crate::agent::request_builder::HistoryItem::AssistantTurn { parts, .. }
                        if crate::projection::protocol_frames::assistant_parts_calls(parts).next().is_some()
                ))
                .count(),
            1
        );
        assert!(history.iter().any(|item| matches!(item,
                crate::agent::request_builder::HistoryItem::AssistantTurn { parts, .. }
                    if crate::projection::protocol_frames::assistant_parts_text(parts).as_deref() == Some("Inspecting")
                        && crate::projection::protocol_frames::assistant_parts_reasoning(parts) == "Read both inputs"
                        && crate::projection::protocol_frames::assistant_parts_calls(parts).count() == 2
            )));
        assert_eq!(
            history
                .iter()
                .filter(|item| matches!(
                    item,
                    crate::agent::request_builder::HistoryItem::ToolOutput { .. }
                ))
                .count(),
            2
        );
        history.push(crate::agent::request_builder::HistoryItem::user(
            "next prompt",
        ));
        crate::projection::protocol_frames::validate_history_items_complete(&history, None)
            .unwrap();
    }
}

#[test]
fn assistant_tool_call_reasoning_content_persists_and_restores() {
    let mut recorder = recorder("assistant-tool-reasoning");
    let mut event = AgentEvent::AssistantToolCallBatch {
        parts: vec![
            crate::projection::protocol_frames::AssistantPart::Reasoning {
                item_id: None,
                text: "inspect the requested file".into(),
                replay: Some(
                    crate::model::OpaqueReplayState::from_anthropic_thinking_blocks_json(
                        r#"[{"type":"thinking","thinking":"inspect","signature":"signed"}]"#,
                    )
                    .expect("replay state"),
                ),
                progress_update: false,
            },
            crate::projection::protocol_frames::AssistantPart::ToolCall(
                crate::agent::request_builder::HistoryToolCall {
                    call_id: "call-1".into(),
                    name: "fs__read".into(),
                    arguments_json: r#"{"path":"src/main.rs"}"#.into(),
                },
            ),
        ],
    };

    let AgentEvent::AssistantToolCallBatch { parts } = &mut event else {
        unreachable!()
    };
    parts.insert(
        1,
        crate::projection::protocol_frames::AssistantPart::Text {
            text: "checking".into(),
        },
    );
    parts.insert(
        2,
        crate::projection::protocol_frames::AssistantPart::Reasoning {
            item_id: Some("r2".into()),
            text: String::new(),
            replay: crate::model::OpaqueReplayState::from_anthropic_thinking_blocks_json(
                r#"[{"type":"thinking","thinking":"verify","signature":"signed-2"}]"#,
            ),
            progress_update: false,
        },
    );
    let expected_parts = parts.clone();
    let effect = persist_agent_event(&mut recorder, &event).expect("persist tool call batch");
    assert!(effect.persisted);
    persist_agent_event(
        &mut recorder,
        &AgentEvent::ToolCallFinished {
            call_id: "call-1".into(),
            name: "fs__read".into(),
            ok: true,
            duration_ms: None,
            output: ToolResult::ok("fs__read", json!({"path":"src/main.rs"})),
        },
    )
    .expect("persist tool output");
    let records = read_records(recorder.path()).expect("read records");
    assert!(matches!(
        &records[0].event,
        TranscriptEvent::AssistantTurn(turn)
            if turn.display_reasoning() == "inspect the requested file"
                && turn.parts.iter().any(|part| matches!(
                    part,
                    crate::projection::protocol_frames::AssistantPart::Reasoning {
                        replay: Some(state),
                        ..
                    } if state
                        .payload_json()
                        .is_some_and(|wire| wire.contains("\"signature\":\"signed\""))
                ))
    ));
    let old: TranscriptEvent =
        serde_json::from_str(r#"{"kind":"assistant_tool_call_batch","text":null,"calls":[]}"#)
            .expect("old tool-call batch deserializes");
    assert!(matches!(
        old,
        TranscriptEvent::AssistantToolCallBatch {
            reasoning_content: None,
            reasoning_wire: None,
            ..
        }
    ));
    assert!(matches!(
        restore_session_history(&records).expect("restore history").as_slice(),
        [
            crate::agent::request_builder::HistoryItem::AssistantTurn { parts, .. },
            crate::agent::request_builder::HistoryItem::ToolOutput { .. }
        ] if parts == &expected_parts
    ));
}

#[test]
fn failed_request_telemetry_records_the_error_class_and_masks_the_response_id() {
    let mut recorder = recorder("telemetry-terminal");
    let mut event = telemetry(LlmRequestTelemetryPhase::Failed, 1, None);
    let AgentEvent::LlmRequestTelemetry(telemetry) = &mut event else {
        unreachable!()
    };
    telemetry.error_class = Some(crate::agent::LlmRequestErrorClass::RequestCreation);
    telemetry.provider_response_id =
        Some("SECRET-PROMPT-OR-TOOL-OR-EVIDENCE-CONTENT\nhttps://example.invalid/token".into());
    persist_agent_event(&mut recorder, &event).expect("persist failure");
    let records = read_records(recorder.path()).expect("read failure");
    let json = serde_json::to_string(&records[0].event).expect("serialize failure");
    assert!(json.contains("\"phase\":\"failed\""));
    assert!(json.contains("\"error_class\":\"request_creation\""));
    assert!(json.contains("opaque-"));
    assert!(!json.contains("SECRET-PROMPT-OR-TOOL-OR-EVIDENCE-CONTENT"));
    assert!(!json.contains("https://example.invalid"));
}

#[test]
fn compaction_terminal_is_durable() {
    let mut recorder = recorder("compaction");
    recorder
        .record_user_message("retained")
        .expect("record retained entry");
    let effect = persist_agent_event(
        &mut recorder,
        &AgentEvent::ContextCompacted(ContextCompactionEvent::succeeded_at(
            "durable summary",
            Some("raw:1".into()),
        )),
    )
    .expect("persist compaction");
    assert!(effect.persisted && effect.compaction_terminal);
}

#[test]
fn ephemeral_compaction_lifecycle_events_are_never_journaled() {
    let mut recorder = recorder("compaction-lifecycle");
    let events = [
        AgentEvent::ContextCompactionStarted {
            trigger: CompactionTrigger::Manual,
        },
        AgentEvent::ContextCompactionNoProgress(CompactionNoProgress {
            trigger: CompactionTrigger::Manual,
            blockers: vec![CompactionBlocker::NoHistoricalItems],
        }),
        AgentEvent::ContextCompactionFailed {
            trigger: CompactionTrigger::Manual,
        },
        AgentEvent::ContextCompactionDelta {
            delta: "preview only".into(),
        },
    ];
    for event in events {
        assert!(
            !persist_agent_event(&mut recorder, &event)
                .expect("ignore lifecycle event")
                .persisted
        );
    }
    assert!(
        read_records(recorder.path())
            .expect("read records")
            .is_empty()
    );
}
