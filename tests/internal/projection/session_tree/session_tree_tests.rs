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
