use super::*;
use crate::agent::TurnStartedEvent;
use crate::agent::request_builder::HistoryToolCall;
use crate::event_store::TranscriptAssistantTurn;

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
            (TranscriptEvent::TurnInterrupted { turn_id: Some(1), .. }, None)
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
                crate::projection::protocol_frames::AssistantPart::Reasoning {
                    item_id: None,
                    text: "inspect".into(),
                    replay: None,
                    progress_update: false,
                },
                crate::projection::protocol_frames::AssistantPart::Text {
                    text: "working".into(),
                },
                crate::projection::protocol_frames::AssistantPart::ToolCall(HistoryToolCall {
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

#[test]
fn background_shell_completion_stays_on_the_launch_branch_after_checkout() {
    use crate::projection::{project_session_history_tree, restore_session_history_projection};
    let dir = tempfile::tempdir().unwrap();
    let mut recorder = TranscriptRecorder::create(dir.path()).unwrap();
    recorder.record_session_started("test").unwrap();
    recorder.record_user_message("base").unwrap();
    let tree = project_session_history_tree(recorder.records());
    let history = restore_session_history_projection(recorder.records());
    recorder
        .record_context_branch_created("build", "main", 2, None)
        .unwrap();
    recorder.record_context_checkout("build", 2).unwrap();
    recorder.set_current_context_branch_id(Some("build".into()));
    let branch = recorder
        .record_background_shell_started("bg-1".into(), "build".into())
        .unwrap();
    recorder.record_context_checkout("main", 2).unwrap();
    recorder.set_current_context_branch_id(None);
    let result = BackgroundShellResult::Exited {
        code: Some(0),
        duration_ms: 35,
        output_bytes: 123,
        preview: "done".into(),
    };
    recorder
        .record_background_shell_finished("bg-1".into(), result.clone(), branch)
        .unwrap();
    let records = crate::event_store::read_records(recorder.path()).unwrap();
    assert!(matches!(records.last().unwrap(), TranscriptRecord {
        event: TranscriptEvent::BackgroundShellFinished { task_id, result: stored },
        context_branch_id: Some(branch),
        ..
    } if branch == "build" && task_id == "bg-1" && stored == &result));
    assert_eq!(project_session_history_tree(&records), tree);
    assert_eq!(restore_session_history_projection(&records), history);
    assert!(recovery_events(&recorder).is_empty());
}

#[test]
fn forked_turn_recovers_only_calls_pending_at_the_fork_point() {
    let dir = tempfile::tempdir().unwrap();
    let mut recorder = TranscriptRecorder::create(dir.path()).unwrap();
    let id = recorder.session_id().to_owned();
    recorder
        .record_turn_started(TurnStartedEvent { turn_id: 1 })
        .unwrap();
    recorder
        .record_tool_call_started("early", "fs__read", serde_json::json!({}))
        .unwrap();
    recorder
        .record_assistant_parts(
            ["early", "later"]
                .into_iter()
                .map(|call_id| {
                    crate::projection::protocol_frames::AssistantPart::ToolCall(HistoryToolCall {
                        call_id: call_id.into(),
                        name: "fs__read".into(),
                        arguments_json: "{}".into(),
                    })
                })
                .collect(),
        )
        .unwrap();
    recorder
        .record_tool_call_cancelled("later", "fs__read")
        .unwrap();
    let base_sequence = recorder.sequence();
    recorder
        .record_tool_call_cancelled("early", "fs__read")
        .unwrap();
    recorder.record_turn_interrupted(Some(1)).unwrap();
    recorder
        .append_transaction(vec![
            (
                TranscriptEvent::ContextBranchCreated {
                    branch_id: "child".into(),
                    parent_branch_id: ROOT_CONTEXT_BRANCH_ID.into(),
                    base_sequence,
                    label: None,
                },
                None,
            ),
            (
                TranscriptEvent::ContextCheckout {
                    branch_id: "child".into(),
                    leaf_sequence: base_sequence,
                },
                None,
            ),
        ])
        .unwrap();

    let events = recovery_events(&recorder);
    assert!(matches!(
        events.as_slice(),
        [
            (TranscriptEvent::ToolCallCancelled { call_id, .. }, Some(call_branch)),
            (TranscriptEvent::TurnInterrupted { turn_id: Some(1), .. }, Some(turn_branch))
        ] if call_id == "early" && call_branch == "child" && turn_branch == "child"
    ));
    drop(recorder);

    let mut reopened = TranscriptRecorder::open_existing(dir.path(), &id).unwrap();
    let replayed = recovery_events(&reopened);
    assert_eq!(
        serde_json::to_value(&replayed).unwrap(),
        serde_json::to_value(events).unwrap()
    );
    reopened.append_transaction(replayed).unwrap();
    assert!(recovery_events(&reopened).is_empty());
}
