use super::*;
use crate::agent::TurnStartedEvent;
use crate::event_store::read_records;

fn test_transcript() -> (tempfile::TempDir, Arc<Mutex<TranscriptRecorder>>) {
    let sessions_dir = tempfile::tempdir().unwrap();
    let mut recorder = TranscriptRecorder::create(sessions_dir.path()).unwrap();
    recorder.record_session_started("m1").unwrap();
    recorder
        .record_session_title("runner interrupt test")
        .unwrap();
    (sessions_dir, Arc::new(Mutex::new(recorder)))
}

fn records(transcript: &Arc<Mutex<TranscriptRecorder>>) -> Vec<TranscriptRecord> {
    let recorder = transcript.lock().expect("lock transcript");
    read_records(recorder.path()).expect("read transcript")
}

fn planned_interrupt(
    transcript: &Arc<Mutex<TranscriptRecorder>>,
    parent_tool_calls: Vec<(String, String)>,
) -> InterruptRequest {
    let recorder = transcript.lock().expect("lock transcript");
    let (transcript_revision, branch_id, turn_id, _) =
        recorder.interrupt_transcript_plan().unwrap();
    InterruptRequest {
        parent_tool_calls,
        active_runs: Vec::new(),
        turn_id,
        transcript_revision,
        branch_id,
    }
}

fn turn_started(turn_id: u64) -> TurnStartedEvent {
    TurnStartedEvent { turn_id }
}

#[test]
fn session_title_base_sequence_remains_resolvable_for_interrupt_branch_scope() {
    let (_dir, transcript) = test_transcript();
    let mut recorder = transcript.lock().expect("lock transcript");
    let title_sequence = read_records(recorder.path())
        .expect("read transcript records")
        .into_iter()
        .find(|record| matches!(record.event, TranscriptEvent::SessionTitle { .. }))
        .expect("session title exists")
        .sequence;

    recorder
        .record_context_branch_created("branch-a", ROOT_CONTEXT_BRANCH_ID, title_sequence, None)
        .expect("title sequence resolves on root branch");
}

#[test]
fn record_interrupt_transcript_scopes_active_turn_to_recorder_branch() {
    let (_dir, transcript) = test_transcript();
    {
        let mut recorder = transcript.lock().expect("lock transcript");
        let root_leaf_sequence = read_records(recorder.path())
            .expect("read root records")
            .last()
            .expect("session metadata exists")
            .sequence;
        recorder
            .record_context_branch_created(
                "branch-a",
                ROOT_CONTEXT_BRANCH_ID,
                root_leaf_sequence,
                None,
            )
            .expect("create branch A");
        recorder
            .record_context_checkout("branch-a", root_leaf_sequence)
            .expect("checkout branch A");
        recorder.set_current_context_branch_id(Some("branch-a".into()));
        recorder
            .record_turn_started(turn_started(41))
            .expect("start branch A turn");

        recorder
            .record_context_branch_created(
                "branch-b",
                ROOT_CONTEXT_BRANCH_ID,
                root_leaf_sequence,
                None,
            )
            .expect("create branch B");
        recorder
            .record_context_checkout("branch-b", root_leaf_sequence)
            .expect("checkout branch B");
        recorder.set_current_context_branch_id(Some("branch-b".into()));
        recorder
            .record_turn_started(turn_started(42))
            .expect("start branch B turn");

        recorder.set_current_context_branch_id(Some("branch-a".into()));
    }

    record_interrupt_transcript(
        &transcript,
        &planned_interrupt(&transcript, vec![("call-a".into(), "shell__exec".into())]),
    )
    .expect("interrupt transcript should persist");

    let after = records(&transcript);
    let interruptions = after
        .iter()
        .filter(|record| matches!(record.event, TranscriptEvent::TurnInterrupted { .. }))
        .collect::<Vec<_>>();
    assert_eq!(interruptions.len(), 1);
    assert!(matches!(
        &interruptions[0].event,
        TranscriptEvent::TurnInterrupted {
            turn_id: Some(41),
            ..
        }
    ));
    assert_eq!(
        interruptions[0].context_branch_id.as_deref(),
        Some("branch-a")
    );
    assert!(after.iter().any(|record| {
        matches!(
            &record.event,
            TranscriptEvent::ToolCallCancelled { call_id, name }
                if call_id == "call-a" && name == "shell__exec"
        ) && record.context_branch_id.as_deref() == Some("branch-a")
    }));
}

#[test]
fn record_interrupt_transcript_pre_start_cancellation_does_not_interrupt_sibling_turn() {
    let (_dir, transcript) = test_transcript();
    {
        let mut recorder = transcript.lock().expect("lock transcript");
        let root_leaf_sequence = read_records(recorder.path())
            .expect("read root records")
            .last()
            .expect("session metadata exists")
            .sequence;
        recorder
            .record_context_branch_created(
                "branch-a",
                ROOT_CONTEXT_BRANCH_ID,
                root_leaf_sequence,
                None,
            )
            .expect("create branch A");
        recorder
            .record_context_checkout("branch-a", root_leaf_sequence)
            .expect("checkout branch A");

        recorder
            .record_context_branch_created(
                "branch-b",
                ROOT_CONTEXT_BRANCH_ID,
                root_leaf_sequence,
                None,
            )
            .expect("create branch B");
        recorder
            .record_context_checkout("branch-b", root_leaf_sequence)
            .expect("checkout branch B");
        recorder.set_current_context_branch_id(Some("branch-b".into()));
        recorder
            .record_turn_started(turn_started(52))
            .expect("start branch B turn");

        recorder.set_current_context_branch_id(Some("branch-a".into()));
    }

    record_interrupt_transcript(
        &transcript,
        &planned_interrupt(&transcript, vec![("call-a".into(), "shell__exec".into())]),
    )
    .expect("interrupt transcript should persist");

    let after = records(&transcript);
    assert!(
        !after
            .iter()
            .any(|record| matches!(record.event, TranscriptEvent::TurnInterrupted { .. }))
    );
    assert!(after.iter().any(|record| {
        matches!(
            &record.event,
            TranscriptEvent::ToolCallCancelled { call_id, name }
                if call_id == "call-a" && name == "shell__exec"
        ) && record.context_branch_id.as_deref() == Some("branch-a")
    }));
}

#[test]
fn record_interrupt_transcript_normalizes_root_branch() {
    let (_dir, transcript) = test_transcript();
    {
        let mut recorder = transcript.lock().expect("lock transcript");
        assert_eq!(recorder.current_context_branch_id(), None);
        recorder
            .record_turn_started(turn_started(61))
            .expect("start root turn");
    }

    record_interrupt_transcript(&transcript, &planned_interrupt(&transcript, Vec::new()))
        .expect("interrupt transcript should persist");

    let interruptions = records(&transcript)
        .into_iter()
        .filter(|record| matches!(record.event, TranscriptEvent::TurnInterrupted { .. }))
        .collect::<Vec<_>>();
    assert_eq!(interruptions.len(), 1);
    assert!(matches!(
        &interruptions[0].event,
        TranscriptEvent::TurnInterrupted {
            turn_id: Some(61),
            ..
        }
    ));
    assert_eq!(interruptions[0].context_branch_id, None);
}

#[test]
fn same_turn_stale_interrupt_plan_refreshes_parent_tool_calls() {
    let (_dir, transcript) = test_transcript();
    {
        let mut recorder = transcript.lock().expect("lock transcript");
        recorder
            .record_turn_started(turn_started(81))
            .expect("start turn");
        recorder
            .record_tool_call_started("call-1", "shell__exec", serde_json::json!({}))
            .expect("start first tool");
    }
    let plan = planned_interrupt(&transcript, vec![("call-1".into(), "shell__exec".into())]);
    transcript
        .lock()
        .expect("lock transcript")
        .record_tool_call_started("call-2", "fs__read", serde_json::json!({}))
        .expect("start second tool in same turn");
    assert_ne!(
        transcript.lock().expect("lock transcript").sequence(),
        plan.transcript_revision
    );
    record_interrupt_transcript(&transcript, &plan).expect("persist refreshed interrupt plan");
    let after = records(&transcript);
    let cancelled_calls = after
        .iter()
        .filter_map(|record| match &record.event {
            TranscriptEvent::ToolCallCancelled { call_id, name } => {
                Some((call_id.as_str(), name.as_str()))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        cancelled_calls,
        [("call-1", "shell__exec"), ("call-2", "fs__read")]
    );
    assert!(matches!(
        after.last().map(|record| &record.event),
        Some(TranscriptEvent::TurnInterrupted {
            turn_id: Some(81),
            ..
        })
    ));
}

fn stale_interrupt_plan_with_different_identity_is_rejected(
    turn_id: Option<u64>,
    branch_id: Option<&str>,
) {
    let (_dir, transcript) = test_transcript();
    {
        let mut recorder = transcript.lock().expect("lock transcript");
        recorder
            .record_turn_started(turn_started(82))
            .expect("start turn");
    }
    let mut plan = planned_interrupt(&transcript, Vec::new());
    transcript
        .lock()
        .expect("lock transcript")
        .record_user_message("advance transcript")
        .expect("advance transcript");
    plan.turn_id = turn_id;
    plan.branch_id = branch_id.map(str::to_string);
    assert!(record_interrupt_transcript(&transcript, &plan).is_err());
}

#[test]
fn stale_interrupt_plan_with_different_turn_or_branch_is_rejected() {
    for (turn_id, branch_id) in [(Some(999), None), (Some(82), Some("different-branch"))] {
        stale_interrupt_plan_with_different_identity_is_rejected(turn_id, branch_id);
    }
}

#[test]
fn interrupt_requires_a_resolvable_branch() {
    let (_dir, transcript) = test_transcript();
    {
        let mut recorder = transcript.lock().expect("lock transcript");
        recorder
            .record_turn_started(turn_started(71))
            .expect("start root turn");
        recorder.set_current_context_branch_id(Some("missing-branch".into()));
    }

    let before = serde_json::to_value(records(&transcript)).expect("serialize transcript");
    let stale_plan = InterruptRequest {
        parent_tool_calls: vec![("call-missing".into(), "shell__exec".into())],
        active_runs: Vec::new(),
        turn_id: Some(71),
        transcript_revision: 0,
        branch_id: Some("missing-branch".into()),
    };
    transcript
        .lock()
        .expect("lock transcript")
        .record_user_message("changed after planning")
        .expect("change transcript after planning");

    assert!(record_interrupt_transcript(&transcript, &stale_plan).is_err());

    let after = serde_json::to_value(records(&transcript)).expect("serialize transcript");
    assert_ne!(after, before);
    assert!(matches!(
        records(&transcript).last().map(|record| &record.event),
        Some(TranscriptEvent::UserMessage { .. })
    ));
}
