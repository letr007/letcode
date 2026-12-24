use super::*;

fn record(sequence: u64, event: TranscriptEvent) -> TranscriptRecord {
    TranscriptRecord {
        session_id: "session".into(),
        sequence,
        timestamp_ms: 0,
        context_branch_id: None,
        event,
    }
}

fn branch_record(sequence: u64, branch_id: &str, event: TranscriptEvent) -> TranscriptRecord {
    TranscriptRecord {
        context_branch_id: Some(branch_id.into()),
        ..record(sequence, event)
    }
}

#[test]
fn navigation_state_preserves_the_complete_redo_stack() {
    let records = [record(
        1,
        TranscriptEvent::HistoryNavigation {
            operation: crate::event_store::HistoryNavigationOperation::Undo,
            target_sequence: 0,
            redo_stack: vec![8, 4],
            redo_target_sequence: None,
        },
    )];

    assert_eq!(
        history_navigation_state(&records),
        Some(HistoryNavigationState {
            target_sequence: 0,
            redo_stack: vec![8, 4],
        })
    );
}

#[test]
fn settings_preserve_redo_until_a_new_turn_or_user_shell_starts() {
    let mut records = vec![
        record(
            9,
            TranscriptEvent::ContextCheckout {
                branch_id: "history-1".into(),
                leaf_sequence: 4,
            },
        ),
        record(
            10,
            TranscriptEvent::HistoryNavigation {
                operation: crate::event_store::HistoryNavigationOperation::Undo,
                target_sequence: 4,
                redo_stack: vec![8],
                redo_target_sequence: None,
            },
        ),
        record(
            11,
            TranscriptEvent::ContextBranchSummary {
                branch_id: "history-1".into(),
                leaf_sequence: 4,
                summary: "metadata only".into(),
            },
        ),
        record(
            12,
            TranscriptEvent::SessionTitle {
                title: "delayed title".into(),
            },
        ),
        branch_record(
            13,
            "history-1",
            TranscriptEvent::ModelChanged {
                previous_model: "old".into(),
                new_model: "new".into(),
            },
        ),
    ];
    assert_eq!(
        history_navigation_state(&records),
        Some(HistoryNavigationState {
            target_sequence: 4,
            redo_stack: vec![8],
        })
    );

    for event in [
        TranscriptEvent::UserMessage {
            content: "new input".into(),
        },
        TranscriptEvent::TurnStarted(crate::event_store::TurnStartedEvent { turn_id: 3 }),
        TranscriptEvent::UserShellStarted {
            id: "shell-1".into(),
            command: "pwd".into(),
        },
    ] {
        records.push(branch_record(14, "history-1", event));
        assert_eq!(history_navigation_state(&records), None);
        records.pop();
    }
}

#[test]
fn reasoning_stays_with_its_iteration_and_does_not_advance_the_cursor() {
    use crate::event_store::InternalContinuationSource;
    let thought = |content: &str| TranscriptEvent::ReasoningMessage {
        content: content.into(),
        duration_ms: Some(245),
    };
    let records = [
        record(
            1,
            TranscriptEvent::UserMessage {
                content: "question".into(),
            },
        ),
        record(2, thought("interrupted")),
        record(
            3,
            TranscriptEvent::InternalContinuation {
                text: "resume".into(),
                source: InternalContinuationSource::StreamRecovery,
            },
        ),
        record(4, thought("analysis")),
        record(
            5,
            TranscriptEvent::AssistantMessage {
                content: "answer".into(),
            },
        ),
    ];
    let tree = project_session_history_tree(&records);
    let [user, interrupted, continuation, answer] = tree.as_slice() else {
        panic!("unexpected history {tree:?}")
    };
    assert_eq!(interrupted.tree_target_id(), None);
    assert_eq!(continuation.parent_id.as_deref(), Some(user.id.as_str()));
    assert!(
        matches!(&answer.details[..],[SessionHistoryDetail::Reasoning{content,duration_ms:Some(245)}] if content=="analysis")
    );
    assert!(
        matches!(&interrupted.details[..],[SessionHistoryDetail::Reasoning{content,..}] if content=="interrupted")
    );
    assert_eq!(answer.undo_target, 0);
}

#[test]
fn undeclared_cancellation_does_not_create_a_continuation_point() {
    let records = [
        record(
            1,
            TranscriptEvent::UserMessage {
                content: "prompt".into(),
            },
        ),
        record(
            2,
            TranscriptEvent::ReasoningMessage {
                content: "partial".into(),
                duration_ms: None,
            },
        ),
        record(
            3,
            TranscriptEvent::ToolCallCancelled {
                call_id: "unused".into(),
                name: "fs__read".into(),
            },
        ),
    ];
    let entries = project_session_history_tree(&records);
    let [user, thinking] = entries.as_slice() else {
        panic!("unexpected tree {entries:?}")
    };
    assert!(user.is_current);
    assert_eq!(thinking.tree_target_id(), None);
}

#[test]
fn a_nested_branch_at_an_inherited_position_keeps_the_original_parent() {
    let child = |sequence, branch: &str, parent: &str| {
        record(
            sequence,
            TranscriptEvent::ContextBranchCreated {
                branch_id: branch.into(),
                parent_branch_id: parent.into(),
                base_sequence: 1,
                label: None,
            },
        )
    };
    let prompt = |content: &str| TranscriptEvent::UserMessage {
        content: content.into(),
    };
    let entries = project_session_history_tree(&[
        record(1, prompt("root")),
        child(2, "a", ROOT_CONTEXT_BRANCH_ID),
        branch_record(3, "a", prompt("left")),
        child(4, "b", "a"),
        branch_record(5, "b", prompt("right")),
    ]);
    assert_eq!(entries[1].tree_target_id().as_deref(), Some("entry-1"));
    assert_eq!(entries[2].tree_target_id(), entries[1].tree_target_id());
}
