use super::*;
use crate::agent::ContextCompactionEvent;
use crate::event_store::TranscriptAssistantTurn;
use crate::frontend::tui::timeline::{TimelineItem, ToolExecutionStatus};
use crate::projection::user_content::{UserAttachment, UserMessageContent};
use serde_json::json;

#[test]
fn unfinished_user_shell_restore_is_not_running() {
    let timeline = timeline_from_transcript_records(&[record(
        1,
        TranscriptEvent::UserShellStarted {
            id: "shell-1".into(),
            command: "sleep 1".into(),
        },
    )]);

    assert!(matches!(
        timeline.items(),
        [TimelineItem::UserShell(shell)] if !shell.running()
    ));
}

fn record(sequence: u64, event: TranscriptEvent) -> TranscriptRecord {
    TranscriptRecord {
        session_id: "s".into(),
        sequence,
        timestamp_ms: 0,
        context_branch_id: None,
        event,
    }
}

#[test]
fn restored_v2_assistant_turn_projects_text_without_tool_metadata_noise() {
    let timeline = timeline_from_transcript_records(&[record(
        1,
        TranscriptEvent::AssistantTurn(TranscriptAssistantTurn {
            parts: vec![
                crate::projection::protocol_frames::AssistantPart::Reasoning {
                    item_id: None,
                    text: "private reasoning".into(),
                    replay: None,
                    progress_update: false,
                },
                crate::projection::protocol_frames::AssistantPart::Text {
                    text: "final answer".into(),
                },
            ],
        }),
    )]);

    assert!(matches!(
        timeline.items(),
        [TimelineItem::Assistant(message)] if message.text == "final answer"
    ));
}

#[test]
fn restored_hosted_search_recovers_display_arguments_and_keeps_the_reply() {
    use crate::model::{ProtocolId, ReplayProducer, ReplayScope};
    use crate::projection::protocol_frames::{AssistantPart, HostedToolCall};

    let producer = ReplayProducer {
        scope: ReplayScope::Profile,
        protocol_id: ProtocolId::new("replay-producer").unwrap(),
        profile_identity: None,
        route_identity: None,
    };
    let answer = "[Reference](https://example.com/source)";
    let mut event = TranscriptEvent::AssistantTurn(TranscriptAssistantTurn {
        parts: vec![
            AssistantPart::HostedTool(Box::new(HostedToolCall {
                call_id: "ws-1".into(),
                name: "web_search".into(),
                arguments: json!({"type":"search","queries":["{|>EMAIL:abcd1234<|}","release notes"]}),
                status: "completed".into(),
                producer: producer.clone(),
            })),
            AssistantPart::Text {
                text: answer.into(),
            },
        ],
    });
    restore_event(
        &crate::session::redact::RestoreMap::from([(
            "EMAIL:abcd1234".into(),
            "user@example.com".into(),
        )]),
        &mut event,
    );
    assert!(matches!(
        &event,
        TranscriptEvent::AssistantTurn(turn)
            if matches!(&turn.parts[0], AssistantPart::HostedTool(call) if call.producer == producer)
    ));
    let timeline = timeline_from_transcript_records(&[record(1, event)]);
    let [TimelineItem::Tool(tool), TimelineItem::Assistant(message)] = timeline.items() else {
        panic!("expected a tool followed by the answer");
    };
    assert_eq!(tool.status, ToolExecutionStatus::Succeeded);
    let args: serde_json::Value = serde_json::from_str(tool.arguments.as_deref().unwrap()).unwrap();
    assert_eq!(
        args["queries"],
        json!(["user@example.com", "release notes"])
    );
    assert_eq!(message.text, answer);
}

#[test]
fn restored_progress_update_is_assistant_text_and_empty_reasoning_is_hidden() {
    let timeline = timeline_from_transcript_records(&[
        record(
            1,
            TranscriptEvent::ReasoningMessage {
                content: String::new(),
                duration_ms: None,
            },
        ),
        record(
            2,
            TranscriptEvent::AssistantTurn(TranscriptAssistantTurn {
                parts: vec![
                    crate::projection::protocol_frames::AssistantPart::Reasoning {
                        item_id: None,
                        text: String::new(),
                        replay: None,
                        progress_update: false,
                    },
                    crate::projection::protocol_frames::AssistantPart::Reasoning {
                        item_id: None,
                        text: "Checking the parser.".into(),
                        replay: None,
                        progress_update: true,
                    },
                ],
            }),
        ),
    ]);

    assert!(matches!(
        timeline.items(),
        [TimelineItem::Assistant(message)] if message.text == "Checking the parser."
    ));
}

#[test]
fn restored_permissions_are_terminal_not_pending_prompts() {
    let timeline = timeline_from_transcript_records(&[record(
        1,
        TranscriptEvent::PermissionDecision {
            call_id: Some("call-1".into()),
            tool: "shell__exec".into(),
            args: json!({"command": "cargo test"}),
            allowed: false,
            reason: Some("Denied by user from TUI permission prompt".into()),
            reviewer: None,
            approval: None,
            risk: None,
            reviewer_child_session_id: None,
        },
    )]);

    assert!(matches!(
        timeline.items().first(),
        Some(TimelineItem::Permission(permission))
            if permission.status == PermissionPromptStatus::Denied
                && permission.resolution_reason.as_deref() == Some("Denied by user from TUI permission prompt")
    ));
}

#[test]
fn restored_auto_review_permissions_keep_reviewer_identity() {
    let timeline = timeline_from_transcript_records(&[
        record(
            1,
            TranscriptEvent::PermissionDecision {
                call_id: Some("call-auto".into()),
                tool: "fs__write".into(),
                args: json!({"path": "a.txt", "content": "x"}),
                allowed: true,
                reason: Some("safe edit".into()),
                reviewer: Some("auto".into()),
                approval: Some("once".into()),
                risk: Some("low".into()),
                reviewer_child_session_id: Some("child-reviewer".into()),
            },
        ),
        record(
            2,
            TranscriptEvent::PermissionDecision {
                call_id: Some("call-auto-2".into()),
                tool: "shell__exec".into(),
                args: json!({"command": "git status"}),
                allowed: false,
                reason: Some("unsafe".into()),
                reviewer: Some("auto".into()),
                approval: Some("deny".into()),
                risk: Some("high".into()),
                reviewer_child_session_id: Some("child-reviewer".into()),
            },
        ),
    ]);

    assert!(matches!(
        timeline.items(),
        [TimelineItem::AutoReview(first), TimelineItem::AutoReview(second)]
            if first.call_id == "call-auto"
                && first.approval == "once"
                && first.risk.as_deref() == Some("low")
                && first.rationale == "safe edit"
                && first.allowed
                && second.call_id == "call-auto-2"
                && second.approval == "deny"
                && !second.allowed
    ));
}

#[test]
fn restored_legacy_auto_review_permissions_share_stable_reviewer_group() {
    let timeline = timeline_from_transcript_records(&[
        record(
            1,
            TranscriptEvent::PermissionDecision {
                call_id: Some("legacy-1".into()),
                tool: "fs__read".into(),
                args: json!({"path": "a.txt"}),
                allowed: true,
                reason: Some("safe".into()),
                reviewer: Some("auto".into()),
                approval: Some("once".into()),
                risk: Some("low".into()),
                reviewer_child_session_id: None,
            },
        ),
        record(
            2,
            TranscriptEvent::PermissionDecision {
                call_id: Some("current-2".into()),
                tool: "shell__exec".into(),
                args: json!({"command": "git status"}),
                allowed: false,
                reason: Some("blocked".into()),
                reviewer: Some("auto".into()),
                approval: Some("deny".into()),
                risk: Some("high".into()),
                reviewer_child_session_id: Some("child-reviewer".into()),
            },
        ),
    ]);

    assert!(matches!(
        timeline.items(),
        [TimelineItem::AutoReview(first), TimelineItem::AutoReview(second)]
            if first.call_id == "legacy-1"
                && first.allowed
                && second.call_id == "current-2"
                && !second.allowed
    ));
}

#[test]
fn restored_legacy_auto_reviews_without_call_ids_keep_event_order() {
    let timeline = timeline_from_transcript_records(&[
        record(
            1,
            TranscriptEvent::PermissionDecision {
                call_id: None,
                tool: "shell__exec".into(),
                args: json!({"command": "git status"}),
                allowed: true,
                reason: Some("safe".into()),
                reviewer: Some("auto".into()),
                approval: Some("once".into()),
                risk: Some("low".into()),
                reviewer_child_session_id: None,
            },
        ),
        record(
            2,
            TranscriptEvent::PermissionDecision {
                call_id: None,
                tool: "shell__exec".into(),
                args: json!({"command": "git diff"}),
                allowed: false,
                reason: Some("blocked".into()),
                reviewer: Some("auto".into()),
                approval: Some("deny".into()),
                risk: Some("high".into()),
                reviewer_child_session_id: None,
            },
        ),
    ]);

    assert!(matches!(
        timeline.items(),
        [TimelineItem::AutoReview(first), TimelineItem::AutoReview(second)]
            if first.call_id == "restored-auto-review-1"
                && first.allowed
                && second.call_id == "restored-auto-review-2"
                && !second.allowed
    ));
}

#[test]
fn restored_reasoning_keeps_optional_duration_without_inventing_legacy_time() {
    let timeline = timeline_from_transcript_records(&[
        record(
            1,
            TranscriptEvent::ReasoningMessage {
                content: "legacy reasoning".into(),
                duration_ms: None,
            },
        ),
        record(
            2,
            TranscriptEvent::ReasoningMessage {
                content: "timed reasoning".into(),
                duration_ms: Some(1_250),
            },
        ),
    ]);

    assert!(matches!(
        timeline.items(),
        [TimelineItem::Reasoning(legacy), TimelineItem::Reasoning(timed)]
            if legacy.text == "legacy reasoning"
                && legacy.started_at.is_none()
                && legacy.duration_ms.is_none()
                && timed.text == "timed reasoning"
                && timed.started_at.is_none()
                && timed.duration_ms == Some(1_250)
    ));
}

#[test]
fn restored_compaction_keeps_summary_in_durable_block() {
    let timeline = timeline_from_transcript_records(&[record(
        1,
        TranscriptEvent::ContextCompaction(ContextCompactionEvent::succeeded(
            "Earlier context summary",
            5,
        )),
    )]);

    assert!(matches!(
        timeline.items(),
        [TimelineItem::Compaction(view)]
            if !view.streaming && view.summary == "Earlier context summary"
    ));
}

#[test]
fn restored_tool_arguments_and_compaction_summary_come_from_the_restore_map() {
    let values = crate::session::redact::RestoreMap::from([(
        "EMAIL:abcd1234".to_string(),
        "user@example.com".to_string(),
    )]);

    let mut started = TranscriptEvent::ToolCallStarted {
        call_id: "call-1".into(),
        name: "fs__read".into(),
        args: json!({"path": "{|>EMAIL:abcd1234<|}"}),
    };
    restore_event(&values, &mut started);
    assert!(matches!(
        started,
        TranscriptEvent::ToolCallStarted { args, .. }
            if args["path"] == "user@example.com"
    ));

    let mut compaction = TranscriptEvent::ContextCompaction(ContextCompactionEvent::succeeded(
        "{|>EMAIL:abcd1234<|}",
        1,
    ));
    restore_event(&values, &mut compaction);
    assert!(matches!(
        compaction,
        TranscriptEvent::ContextCompaction(event) if event.summary == "user@example.com"
    ));
}

#[test]
fn restored_legacy_reconcile_tool_is_preserved_as_an_ordinary_tool_record() {
    let timeline = timeline_from_transcript_records(&[
        record(
            1,
            TranscriptEvent::ToolCallStarted {
                call_id: "legacy-reconcile".into(),
                name: "agent__reconcile".into(),
                args: json!({
                    "run_id": "run-1",
                    "child_session_id": "child-1",
                    "decision": "accepted"
                }),
            },
        ),
        record(
            2,
            TranscriptEvent::ToolCallFinished {
                call_id: "legacy-reconcile".into(),
                name: "agent__reconcile".into(),
                ok: true,
                output: crate::tool::ToolResult::ok(
                    "agent__reconcile",
                    json!({"reconciled": true}),
                ),
            },
        ),
    ]);

    assert!(matches!(
        timeline.items(),
        [TimelineItem::Tool(tool)]
            if tool.name == "agent__reconcile"
                && tool.status == ToolExecutionStatus::Succeeded
    ));
}

#[test]
fn restored_subagent_records_are_ignored_in_timeline_projection() {
    let timeline = timeline_from_transcript_records(&[record(
        1,
        TranscriptEvent::SubagentLifecycle {
            run_id: "run-1".into(),
            parent_session_id: "parent".into(),
            parent_run_id: "turn-1".into(),
            agent_name: "explorer".into(),
            status: "running".into(),
            detail: None,
        },
    )]);
    assert!(timeline.items().is_empty());
}

#[test]
fn restored_delegation_renders_one_block_instead_of_the_prompt_message() {
    let input = crate::tool::NormalizedSubagentInput {
        objective: "implement bounded fix".into(),
        owned_paths: vec!["src/tui".into()],
        timeout_secs: None,
        max_tool_calls: None,
        model: Some("NewAPI/deepseek-flash".into()),
        target_child_session_id: Some("child-42".into()),
        background: false,
    };
    let prompt = input.render_for_delegate(crate::tool::names::TOOL_AGENT_FIXER);
    let timeline = timeline_from_transcript_records(&[
        record(
            1,
            TranscriptEvent::SubagentDelegation {
                run_id: "run-1".into(),
                input,
            },
        ),
        record(
            2,
            TranscriptEvent::UserMessage {
                content: prompt.into(),
            },
        ),
    ]);

    assert!(matches!(
        timeline.items(),
        [TimelineItem::Delegation(delegation)]
            if delegation.objective == "implement bounded fix"
                && delegation.owned_paths == ["src/tui"]
                && delegation.model.as_deref() == Some("NewAPI/deepseek-flash")
                && delegation.target_child_session_id.as_deref() == Some("child-42")
    ));
}

#[test]
fn restored_message_run_wait_remains_a_subagent_card() {
    let timeline = timeline_from_transcript_records(&[
        record(
            1,
            TranscriptEvent::ToolCallStarted {
                call_id: "wait-message".into(),
                name: crate::tool::names::TOOL_AGENT_WAIT.into(),
                args: json!({"run_id": "message-run"}),
            },
        ),
        record(
            2,
            TranscriptEvent::ToolCallFinished {
                call_id: "wait-message".into(),
                name: crate::tool::names::TOOL_AGENT_WAIT.into(),
                ok: true,
                output: crate::tool::ToolResult::ok(
                    crate::tool::names::TOOL_AGENT_WAIT,
                    json!({
                        "run_id": "message-run",
                        "child_session_id": "child-message",
                        "agent_name": "explorer",
                        "status": "completed",
                        "summary": "message processed",
                        "active": false,
                    }),
                ),
            },
        ),
    ]);
    let tool = timeline
        .items()
        .iter()
        .find_map(|item| match item {
            TimelineItem::Tool(tool) => Some(tool),
            _ => None,
        })
        .unwrap();
    assert_eq!(tool.status, ToolExecutionStatus::Succeeded);
    let document = crate::frontend::tui::components::tool_card::render_tool_card_document(
        tool,
        crate::frontend::tui::theme::Theme::dark(),
        120,
        0,
        false,
        &crate::frontend::tui::i18n::Translator::new(crate::frontend::tui::i18n::Language::En),
    );
    let rendered = crate::frontend::tui::transcript_ratatui::document_to_ratatui(&document)
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        rendered.contains("completed explorer message processed"),
        "{rendered}"
    );
    assert!(rendered.contains("/child child-message"), "{rendered}");
}

#[test]
fn restored_wait_keeps_background_history_and_cloned_wait_card() {
    let structured = crate::session::subagent::StructuredSubagentResult {
        status: "completed".into(),
        summary: "wait restored".into(),
        malformed: false,
        findings: Vec::new(),
        files_read: Vec::new(),
        files_changed: Vec::new(),
        commands_run: Vec::new(),
        validation: Vec::new(),
        blockers: Vec::new(),
        next_steps: Vec::new(),
        run_id: "run-bg".into(),
        child_session_id: "child-bg".into(),
        raw_excerpt: None,
    };
    let timeline = timeline_from_transcript_records(&[
        record(
            1,
            TranscriptEvent::ToolCallStarted {
                call_id: "background-call".into(),
                name: "agent__explore".into(),
                args: json!({"task": "inspect wait flow", "background": true}),
            },
        ),
        record(
            2,
            TranscriptEvent::SubagentStarted {
                run_id: "run-bg".into(),
                parent_session_id: "s".into(),
                parent_run_id: "turn-1".into(),
                child_session_id: "child-bg".into(),
                agent_name: "explorer".into(),
                summary: "inspect wait flow".into(),
                pool_ordinal: 1,
            },
        ),
        record(
            3,
            TranscriptEvent::ToolCallFinished {
                call_id: "background-call".into(),
                name: "agent__explore".into(),
                ok: true,
                output: crate::tool::ToolResult::ok(
                    "agent__explore",
                    json!({
                        "run_id": "run-bg",
                        "child_session_id": "child-bg",
                        "agent_name": "explorer",
                        "status": "running",
                        "summary": "inspect wait flow",
                        "active": true,
                        "background": true
                    }),
                ),
            },
        ),
        record(
            4,
            TranscriptEvent::ToolCallStarted {
                call_id: "wait-call".into(),
                name: crate::tool::names::TOOL_AGENT_WAIT.into(),
                args: json!({"run_id": "run-bg"}),
            },
        ),
        record(
            5,
            TranscriptEvent::ToolCallFinished {
                call_id: "wait-call".into(),
                name: crate::tool::names::TOOL_AGENT_WAIT.into(),
                ok: true,
                output: crate::tool::ToolResult::ok(
                    crate::tool::names::TOOL_AGENT_WAIT,
                    json!({
                        "run_id": "run-bg",
                        "child_session_id": "child-bg",
                        "agent_name": "explorer",
                        "status": "completed",
                        "failure_kind": null,
                        "summary": "wait restored",
                        "structured_result": structured,
                        "active": false
                    }),
                ),
            },
        ),
    ]);

    let tools = timeline
        .items()
        .iter()
        .filter_map(|item| match item {
            TimelineItem::Tool(tool) => Some(tool),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        tools
            .iter()
            .map(|tool| (
                tool.call_id.as_str(),
                tool.name.as_str(),
                tool.status,
                tool.summary.as_str(),
            ))
            .collect::<Vec<_>>(),
        vec![
            (
                "background-call",
                "agent__explore",
                ToolExecutionStatus::Succeeded,
                "agent__explore completed",
            ),
            (
                "wait-call",
                "agent__explore",
                ToolExecutionStatus::Succeeded,
                "wait restored",
            ),
        ]
    );
}

#[test]
fn restored_interrupted_wait_is_terminal() {
    let timeline = timeline_from_transcript_records(&[
        record(
            1,
            TranscriptEvent::ToolCallStarted {
                call_id: "background-call".into(),
                name: "agent__explore".into(),
                args: json!({"task": "inspect wait flow", "background": true}),
            },
        ),
        record(
            2,
            TranscriptEvent::SubagentStarted {
                run_id: "run-bg".into(),
                parent_session_id: "s".into(),
                parent_run_id: "turn-1".into(),
                child_session_id: "child-bg".into(),
                agent_name: "explorer".into(),
                summary: "inspect wait flow".into(),
                pool_ordinal: 1,
            },
        ),
        record(
            3,
            TranscriptEvent::ToolCallFinished {
                call_id: "background-call".into(),
                name: "agent__explore".into(),
                ok: true,
                output: crate::tool::ToolResult::ok(
                    "agent__explore",
                    json!({
                        "run_id": "run-bg",
                        "child_session_id": "child-bg",
                        "agent_name": "explorer",
                        "status": "running",
                        "summary": "inspect wait flow",
                        "active": true,
                        "background": true
                    }),
                ),
            },
        ),
        record(
            4,
            TranscriptEvent::ToolCallStarted {
                call_id: "wait-call".into(),
                name: crate::tool::names::TOOL_AGENT_WAIT.into(),
                args: json!({"run_id": "run-bg"}),
            },
        ),
        record(
            5,
            TranscriptEvent::TurnInterrupted {
                turn_id: Some(1),
                waiting_ms: None,
                failed: false,
            },
        ),
    ]);

    assert!(matches!(
        timeline.items(),
        [TimelineItem::Tool(background), TimelineItem::Tool(waiting)]
            if background.call_id == "background-call"
                && background.status == ToolExecutionStatus::Succeeded
                && waiting.call_id == "wait-call"
                && waiting.status == ToolExecutionStatus::Cancelled
                && waiting.summary == "subagent wait cancelled"
    ));
}

#[test]
fn restored_tool_events_keep_terminal_outcomes_without_live_pending_path() {
    let timeline = timeline_from_transcript_records(&[
        record(
            1,
            TranscriptEvent::ToolCallStarted {
                call_id: "call-1".into(),
                name: "shell__exec".into(),
                args: json!({"command": "sleep 10"}),
            },
        ),
        record(
            2,
            TranscriptEvent::ToolCallCancelled {
                call_id: "call-1".into(),
                name: "shell__exec".into(),
            },
        ),
    ]);
    assert!(matches!(timeline.items().first(),
        Some(TimelineItem::Tool(tool)) if tool.status == ToolExecutionStatus::Cancelled));
    assert!(timeline.active_tool().is_none());
}

#[test]
fn restored_user_messages_keep_image_attachments() {
    let timeline = timeline_from_transcript_records(&[record(
        1,
        TranscriptEvent::UserMessage {
            content: UserMessageContent::new(
                "inspect this",
                vec![UserAttachment {
                    id: "img-1".into(),
                    label: "screen.png".into(),
                    mime: "image/png".into(),
                    data_url: "data:image/png;base64,AAAA".into(),
                }],
            ),
        },
    )]);
    assert!(matches!(timeline.items().first(),
        Some(TimelineItem::User(message)) if message.text == "inspect this"
            && message.attachments.first().is_some_and(|attachment| attachment.label == "screen.png")));
}

#[test]
fn restored_subagent_results_close_background_cards() {
    let timeline = timeline_from_transcript_records(&[
        record(
            1,
            TranscriptEvent::ToolCallStarted {
                call_id: "background-call".into(),
                name: "agent__explore".into(),
                args: json!({"task": "restore background", "background": true}),
            },
        ),
        record(
            2,
            TranscriptEvent::SubagentStarted {
                run_id: "run-restored".into(),
                parent_session_id: "s".into(),
                parent_run_id: "turn-1".into(),
                child_session_id: "child-restored".into(),
                agent_name: "explorer".into(),
                summary: "restore background".into(),
                pool_ordinal: 1,
            },
        ),
        record(
            3,
            TranscriptEvent::ToolCallFinished {
                call_id: "background-call".into(),
                name: "agent__explore".into(),
                ok: true,
                output: crate::tool::ToolResult::ok(
                    "agent__explore",
                    json!({
                        "run_id": "run-restored",
                        "child_session_id": "child-restored",
                        "agent_name": "explorer",
                        "status": "running",
                        "summary": "restore background",
                        "active": true,
                        "background": true
                    }),
                ),
            },
        ),
        record(
            4,
            TranscriptEvent::SubagentResult {
                run_id: "run-restored".into(),
                parent_session_id: "s".into(),
                parent_run_id: "turn-1".into(),
                child_session_id: "child-restored".into(),
                agent_name: "explorer".into(),
                status: "completed".into(),
                summary: "restore finished".into(),
                background: false,
                structured_result: None,
            },
        ),
    ]);

    assert!(timeline.active_subagents().is_empty());
}

#[test]
fn restored_result_carries_unanswered_work_only_into_agent_handoffs() {
    use crate::event_store::{TurnFinalizedEvent, TurnStartedEvent};
    let start = |turn_id| TranscriptEvent::TurnStarted(TurnStartedEvent { turn_id });
    let finish = |turn_id| {
        TranscriptEvent::TurnFinalized(TurnFinalizedEvent {
            turn_id,
            waiting_ms: None,
            outcome: "completed".into(),
            tool_call_count: 1,
            continuation_count: 0,
            write_effects: 0,
            validation_effects: 0,
            failed_validation_effects: 0,
            validation_advisory_emitted: false,
        })
    };
    for agent in [true, false] {
        let content = if agent {
            UserMessageContent::from_agent("next".into())
        } else {
            UserMessageContent::from("next")
        };
        let content = serde_json::from_value(serde_json::to_value(content).unwrap()).unwrap();
        let timeline = timeline_from_transcript_records(&[
            record(
                1,
                TranscriptEvent::UserMessage {
                    content: "first".into(),
                },
            ),
            record(2, start(1)),
            record(
                3,
                TranscriptEvent::ToolCallStarted {
                    call_id: "call".into(),
                    name: "fs__read".into(),
                    args: json!({"path":"file"}),
                },
            ),
            record(4, finish(1)),
            record(5, TranscriptEvent::UserMessage { content }),
            record(6, start(2)),
            record(
                7,
                TranscriptEvent::AssistantMessage {
                    content: "answer".into(),
                },
            ),
            record(8, finish(2)),
        ]);
        assert_eq!(
            matches!(timeline.items(), [.., TimelineItem::TurnSummary(summary), TimelineItem::Assistant(_)] if summary.has_process && summary.timing.is_none()),
            agent
        );
        assert!(!timeline.hidden_in_result(0));
        assert_eq!(timeline.hidden_in_result(1), agent);
        assert_eq!(timeline.hidden_in_result(2), agent);
        assert!(!timeline.hidden_in_result(3));
    }
}
