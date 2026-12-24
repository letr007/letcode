use super::*;
use crate::agent::TurnStartedEvent;
use crate::event_store::TranscriptAssistantTurn;
use crate::request_builder::HistoryToolCall;

fn assert_unfinished_call(event: TranscriptEvent, expected_id: &str) {
    let dir = tempfile::tempdir().unwrap();
    let mut recorder = TranscriptRecorder::create(dir.path()).unwrap();
    recorder
        .record_turn_started(TurnStartedEvent { turn_id: 1 })
        .unwrap();
    recorder.append(event).unwrap();
    assert!(matches!(
        recovery_events(&recorder).as_slice(),
        [
            (TranscriptEvent::ToolCallCancelled { call_id, name }, None),
            (TranscriptEvent::TurnInterrupted { turn_id: Some(1) }, None)
        ] if call_id == expected_id && name == "agent__oracle"
    ));
}

#[test]
fn committed_batch_without_started_audit_is_unfinished() {
    assert_unfinished_call(
        TranscriptEvent::AssistantToolCallBatch {
            text: None,
            reasoning_content: None,
            reasoning_wire: None,
            calls: vec![HistoryToolCall {
                call_id: "batch-call".into(),
                name: "agent__oracle".into(),
                arguments_json: "{}".into(),
            }],
        },
        "batch-call",
    );
}

#[test]
fn v2_assistant_turn_without_started_audit_is_unfinished() {
    assert_unfinished_call(
        TranscriptEvent::AssistantTurn(TranscriptAssistantTurn {
            parts: vec![
                crate::protocol_frames::AssistantPart::Reasoning {
                    item_id: None,
                    text: "inspect".into(),
                    replay: None,
                    progress_update: false,
                },
                crate::protocol_frames::AssistantPart::Text {
                    text: "working".into(),
                },
                crate::protocol_frames::AssistantPart::ToolCall(HistoryToolCall {
                    call_id: "v2-call".into(),
                    name: "agent__oracle".into(),
                    arguments_json: "{}".into(),
                }),
            ],
        }),
        "v2-call",
    );
}

#[test]
fn only_unfinished_delegations_owned_by_this_session_are_interrupted() {
    let dir = tempfile::tempdir().unwrap();
    let mut recorder = TranscriptRecorder::create(dir.path()).unwrap();
    let id = recorder.session_id().to_owned();
    recorder
        .record_subagent_started("outer", "parent", "turn-1", &id, "oracle", "inspect", 1)
        .unwrap();
    recorder
        .record_subagent_started("first", &id, "turn-1", "child", "oracle", "inspect", 1)
        .unwrap();
    recorder
        .record_subagent_result(
            "first",
            &id,
            "turn-1",
            "child",
            "oracle",
            "completed",
            "done",
        )
        .unwrap();
    recorder
        .record_subagent_started("second", &id, "turn-2", "child", "oracle", "resume", 1)
        .unwrap();

    assert!(matches!(
        recovery_events(&recorder).as_slice(),
        [(TranscriptEvent::SubagentResult { run_id, child_session_id, status, .. }, None)]
            if run_id == "second" && child_session_id == "child" && status == "interrupted"
    ));
}
