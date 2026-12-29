use super::*;
use crate::agent::request_builder::ModelReasoningEffort;
use crate::session::permission::PermissionMode;
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_transcript() -> Arc<Mutex<TranscriptRecorder>> {
    let base_dir = std::env::temp_dir().join(format!(
        "letcode-session-coordinator-test-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time ok")
            .as_nanos()
    ));
    Arc::new(Mutex::new(
        TranscriptRecorder::create(&base_dir).expect("create transcript"),
    ))
}

fn test_agent() -> Agent {
    Agent::new("gpt-5.5", 1, 1)
}

#[test]
fn rename_records_title_and_announces_it() {
    let transcript = temp_transcript();
    let mut agent = test_agent();
    let session_id = transcript
        .lock()
        .expect("recorder")
        .session_id()
        .to_string();
    let (tx, mut rx) = crate::session::runner::SessionTransportEventSender::channel();

    assert_eq!(
        SessionCoordinator::dispatch_idle_command(
            SessionCommand::RenameSession("Renamed session".into()),
            &mut agent,
            &transcript,
            &tx,
            None,
            &ChildLiveText::default(),
        )
        .expect("rename dispatch"),
        IdleDispatch::Handled
    );

    let records = {
        let recorder = transcript.lock().expect("recorder");
        crate::event_store::read_records(recorder.path()).expect("read records")
    };
    assert!(matches!(
        records.last().map(|record| &record.event),
        Some(crate::event_store::TranscriptEvent::SessionTitle { title }) if title == "Renamed session"
    ));
    assert!(matches!(
        rx.try_recv().expect("title event"),
        SessionTransportEvent::SessionTitleUpdated { session_id: id, title }
            if id == session_id && title == "Renamed session"
    ));
    assert!(rx.try_recv().is_err());
}

#[test]
fn fast_mode_toggle_changes_memory_without_config_write() {
    let transcript = temp_transcript();
    let mut agent = crate::session::service_tier_fixture::routed_agent();
    let fast_mode_path = std::env::temp_dir().join(format!(
        "letcode-session-coordinator-fast-mode-file-{}.toml",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time ok")
            .as_nanos()
    ));
    std::fs::write(&fast_mode_path, "not a config file").expect("create config file");
    let before = std::fs::read_to_string(&fast_mode_path).expect("read config before toggle");
    agent.set_fast_mode(crate::session::fast_mode::FastMode::load(
        &fast_mode_path,
        false,
    ));
    let (tx, mut rx) = crate::session::runner::SessionTransportEventSender::channel();

    assert_eq!(
        SessionCoordinator::dispatch_idle_command(
            SessionCommand::ToggleFastMode,
            &mut agent,
            &transcript,
            &tx,
            None,
            &ChildLiveText::default(),
        )
        .expect("toggle dispatch"),
        IdleDispatch::Handled
    );
    assert!(agent.fast_mode_enabled());
    assert_eq!(
        std::fs::read_to_string(&fast_mode_path).expect("read config after toggle"),
        before
    );
    assert!(matches!(
        rx.try_recv().expect("toggle event"),
        SessionTransportEvent::FastModeChanged { enabled: true }
    ));
    assert!(matches!(
        rx.try_recv().expect("tier event"),
        SessionTransportEvent::FastModeTierChanged {
            tier: Some(crate::model::service_tier::FastModeTier::Fast)
        }
    ));
    assert!(rx.try_recv().is_err());
}

fn history_with_a_different_model() -> (Arc<Mutex<TranscriptRecorder>>, Agent) {
    let transcript = temp_transcript();
    {
        let mut recorder = transcript.lock().expect("recorder");
        recorder.record_user_message("first").expect("first user");
        recorder
            .record_model_changed("gpt-5.5", "claude-4")
            .expect("model changed");
        recorder.record_user_message("second").expect("second user");
    }
    let mut agent = crate::session::service_tier_fixture::routed_agent();
    agent.set_fast_mode(crate::session::fast_mode::FastMode::new(Some(
        crate::model::service_tier::FastModeTier::Fast,
    )));
    (transcript, agent)
}

#[test]
fn history_navigation_keeps_the_current_model_and_fast_mode_tier() {
    let (transcript, mut agent) = history_with_a_different_model();
    let (tx, mut rx) = crate::session::runner::SessionTransportEventSender::channel();

    SessionCoordinator::dispatch_idle_command(
        SessionCommand::NavigateHistory {
            target_entry_id: "entry-3".into(),
        },
        &mut agent,
        &transcript,
        &tx,
        None,
        &ChildLiveText::default(),
    )
    .expect("dispatch");

    assert_eq!(agent.model(), "gpt-5.5");
    assert_eq!(
        agent.fast_mode().unwrap().tier(),
        Some(crate::model::service_tier::FastModeTier::Fast)
    );
    assert!(matches!(
        rx.try_recv().expect("navigation result"),
        SessionTransportEvent::SessionResumed { model_id: Some(model), .. }
            if model == "primary/gpt-5.5"
    ));
    assert!(rx.try_recv().is_err());
}

#[test]
fn navigation_commit_failure_keeps_fast_mode_unchanged() {
    let (transcript, mut agent) = history_with_a_different_model();
    let before = {
        let recorder = transcript.lock().expect("recorder");
        crate::event_store::read_records(recorder.path()).expect("read initial records")
    };
    FAIL_HISTORY_NAVIGATION_COMMIT.with(|fail| fail.set(true));
    let (tx, mut rx) = crate::session::runner::SessionTransportEventSender::channel();

    SessionCoordinator::dispatch_idle_command(
        SessionCommand::NavigateHistory {
            target_entry_id: "entry-3".into(),
        },
        &mut agent,
        &transcript,
        &tx,
        None,
        &ChildLiveText::default(),
    )
    .expect("dispatch");

    assert_eq!(agent.model(), "gpt-5.5");
    assert!(agent.fast_mode_enabled());
    let after = {
        let recorder = transcript.lock().expect("recorder");
        crate::event_store::read_records(recorder.path()).expect("read final records")
    };
    assert_eq!(after.len(), before.len());
    assert!(matches!(
        rx.try_recv().expect("navigation error"),
        SessionTransportEvent::Error(error)
            if error.message.contains("injected history navigation commit failure")
    ));
    assert!(rx.try_recv().is_err());
}

#[test]
fn history_prepare_failure_prevents_navigation_commit() {
    let transcript = temp_transcript();
    {
        let mut recorder = transcript.lock().expect("recorder");
        recorder.record_user_message("first").expect("first user");
    }
    let before = {
        let recorder = transcript.lock().expect("recorder");
        crate::event_store::read_records(recorder.path()).expect("records before navigation")
    };
    let mut agent = test_agent();
    let (tx, mut rx) = crate::session::runner::SessionTransportEventSender::channel();

    SessionCoordinator::dispatch_idle_command_with_history_prepare(
        SessionCommand::NavigateHistory {
            target_entry_id: "entry-0".into(),
        },
        &mut agent,
        &transcript,
        &tx,
        None,
        &ChildLiveText::default(),
        |_| anyhow::bail!("expert factory unavailable"),
    )
    .expect("dispatch");

    let after = {
        let recorder = transcript.lock().expect("recorder");
        crate::event_store::read_records(recorder.path()).expect("records after navigation")
    };
    assert_eq!(after.len(), before.len());
    assert!(matches!(
        rx.try_recv().expect("navigation error"),
        SessionTransportEvent::Error(error)
            if error.message.contains("expert factory unavailable")
    ));
}

#[test]
fn undo_at_history_start_reports_history_at_start() {
    let transcript = temp_transcript();
    {
        let mut recorder = transcript.lock().expect("recorder");
        recorder.record_user_message("first").expect("first user");
    }
    let mut agent = test_agent();
    let (tx, mut rx) = crate::session::runner::SessionTransportEventSender::channel();
    assert_eq!(
        SessionCoordinator::dispatch_idle_command(
            SessionCommand::Undo,
            &mut agent,
            &transcript,
            &tx,
            None,
            &ChildLiveText::default(),
        )
        .expect("first undo"),
        IdleDispatch::HistoryNavigated
    );
    while rx.try_recv().is_ok() {}

    assert_eq!(
        SessionCoordinator::dispatch_idle_command(
            SessionCommand::Undo,
            &mut agent,
            &transcript,
            &tx,
            None,
            &ChildLiveText::default(),
        )
        .expect("dispatch"),
        IdleDispatch::Handled
    );
    assert!(matches!(
        rx.try_recv().expect("history notice"),
        SessionTransportEvent::Notice(notice)
            if notice.message_id == Some(NoticeId::HistoryAtStart)
    ));
}

#[test]
fn navigation_install_is_infallible_after_precommit_validation() {
    let transcript = temp_transcript();
    {
        let mut recorder = transcript.lock().expect("recorder");
        recorder.record_user_message("first").expect("first user");
    }
    let mut agent = test_agent();
    let (tx, mut rx) = crate::session::runner::SessionTransportEventSender::channel();
    assert_eq!(
        SessionCoordinator::dispatch_idle_command(
            SessionCommand::NavigateHistory {
                target_entry_id: "entry-0".into(),
            },
            &mut agent,
            &transcript,
            &tx,
            None,
            &ChildLiveText::default(),
        )
        .expect("dispatch"),
        IdleDispatch::HistoryNavigated
    );
    assert!(matches!(
        rx.try_recv().expect("navigation result"),
        SessionTransportEvent::SessionResumed { .. }
    ));
    assert_eq!(
        agent.runtime_snapshot_for_test().active_context.branch_id,
        crate::event_store::ROOT_CONTEXT_BRANCH_ID
    );
}

#[test]
fn undo_preserves_the_current_permission_and_reasoning_effort() {
    let transcript = temp_transcript();
    {
        let mut recorder = transcript.lock().expect("recorder");
        recorder.record_session_started("gpt-5.5").unwrap();
        recorder
            .record_permission_mode_changed("default", "yolo")
            .unwrap();
        recorder
            .record_reasoning_effort_changed("gpt-5.5", ModelReasoningEffort::Medium)
            .unwrap();
        recorder.record_user_message("first").unwrap();
        recorder.record_assistant_message("first answer").unwrap();
        recorder.record_user_message("second").unwrap();
        recorder.record_assistant_message("second answer").unwrap();
    }
    let mut agent = test_agent();
    agent.set_permission_mode(PermissionMode::Safe);
    agent.set_model_catalog(std::collections::HashMap::from([(
        "gpt-5.5".into(),
        crate::agent::request_builder::ModelRequestMetadata {
            supports_reasoning: true,
            reasoning_effort: Some(ModelReasoningEffort::Medium),
            reasoning_efforts: vec![ModelReasoningEffort::Medium, ModelReasoningEffort::High],
            ..Default::default()
        },
    )]));
    agent
        .set_reasoning_effort(ModelReasoningEffort::High)
        .unwrap();
    let (tx, mut rx) = crate::session::runner::SessionTransportEventSender::channel();

    dispatch_navigation(SessionCommand::Undo, &mut agent, &transcript, &tx, &mut rx);

    assert_eq!(agent.permission_mode(), PermissionMode::Safe);
    assert_eq!(agent.reasoning_effort(), Some(ModelReasoningEffort::High));
    assert!(matches!(
        rx.try_recv().unwrap(),
        SessionTransportEvent::ReasoningEffortChanged {
            effort: ModelReasoningEffort::High
        }
    ));
    assert!(rx.try_recv().is_err());
}

fn dispatch_navigation(
    command: SessionCommand,
    agent: &mut Agent,
    transcript: &Arc<Mutex<TranscriptRecorder>>,
    tx: &crate::session::runner::SessionTransportEventSender,
    rx: &mut mpsc::UnboundedReceiver<SessionTransportEvent>,
) {
    assert_eq!(
        SessionCoordinator::dispatch_idle_command(
            command,
            agent,
            transcript,
            tx,
            None,
            &ChildLiveText::default(),
        )
        .expect("dispatch navigation"),
        IdleDispatch::HistoryNavigated
    );
    match rx.try_recv().expect("navigation result") {
        SessionTransportEvent::SessionResumed { .. } => {}
        other => panic!("expected history navigation to resume session, got {other:?}"),
    }
}

#[test]
fn durable_navigation_reopens_with_multilevel_redo_and_preserves_siblings_on_new_prompt() {
    use crate::event_store::{ROOT_CONTEXT_BRANCH_ID, TranscriptEvent, TurnStartedEvent};
    use crate::projection::{
        HistoryNavigationState, history_navigation_state, project_session_history_tree,
    };
    use crate::session::journal::persist_turn_start;

    let mut transcript = temp_transcript();
    let (path, session_id) = {
        let mut recorder = transcript.lock().expect("recorder");
        recorder
            .record_session_started("gpt-test")
            .expect("started");
        recorder.record_user_message("first").expect("first user");
        recorder
            .record_assistant_message("first answer")
            .expect("first answer");
        recorder.record_user_message("second").expect("second user");
        recorder
            .record_assistant_message("second answer")
            .expect("second answer");
        (recorder.path().to_owned(), recorder.session_id().to_owned())
    };
    let mut agent = test_agent();
    let (tx, mut rx) = crate::session::runner::SessionTransportEventSender::channel();

    for (command, target_sequence, redo_stack) in [
        (SessionCommand::Undo, 3, vec![5]),
        (SessionCommand::Undo, 0, vec![5, 3]),
        (SessionCommand::Redo, 3, vec![5]),
        (SessionCommand::Redo, 5, vec![]),
    ] {
        let before = transcript.lock().unwrap().records().len();
        dispatch_navigation(command, &mut agent, &transcript, &tx, &mut rx);
        drop(transcript);
        let prepared = crate::session::prepare_resume_package(path.parent().unwrap(), &session_id)
            .expect("reopen at the selected position");
        assert_eq!(prepared.snapshot.branch_id, ROOT_CONTEXT_BRANCH_ID);
        assert_eq!(prepared.snapshot.leaf_sequence, target_sequence);
        let records = prepared.recorder.records();
        let [checkout, navigation] = &records[before..] else {
            panic!("navigation must commit checkout and cursor together");
        };
        assert!(matches!(
            &checkout.event,
            TranscriptEvent::ContextCheckout { branch_id, leaf_sequence }
                if branch_id == ROOT_CONTEXT_BRANCH_ID && *leaf_sequence == target_sequence
        ));
        assert!(matches!(
            navigation.event,
            TranscriptEvent::HistoryNavigation { .. }
        ));
        assert_eq!(
            history_navigation_state(records),
            Some(HistoryNavigationState {
                target_sequence,
                redo_stack,
            })
        );
        transcript = Arc::new(Mutex::new(prepared.recorder));
    }

    let user = |text: &str| TranscriptEvent::UserMessage {
        content: text.into(),
    };
    {
        let mut recorder = transcript.lock().unwrap();
        let before = recorder.records().len();
        let sequence = persist_turn_start(
            &mut recorder,
            user("third"),
            TurnStartedEvent { turn_id: 3 },
        )
        .unwrap();
        let [prompt, start] = &recorder.records()[before..] else {
            panic!("appending at the tip must keep the current branch");
        };
        assert_eq!(prompt.sequence, sequence);
        assert!(matches!(prompt.event, TranscriptEvent::UserMessage { .. }));
        assert!(matches!(start.event, TranscriptEvent::TurnStarted(_)));
        assert_eq!(history_navigation_state(recorder.records()), None);
        recorder.record_turn_interrupted(Some(3)).unwrap();
    }

    dispatch_navigation(
        SessionCommand::NavigateHistory {
            target_entry_id: "entry-3".into(),
        },
        &mut agent,
        &transcript,
        &tx,
        &mut rx,
    );
    let mut recorder = transcript.lock().unwrap();
    let before = recorder.records().len();
    let sequence = persist_turn_start(
        &mut recorder,
        user("new branch"),
        TurnStartedEvent { turn_id: 4 },
    )
    .unwrap();
    let records = crate::event_store::read_records(&path).unwrap();
    let [created, checkout, prompt, start] = &records[before..] else {
        panic!("a prompt in the middle must fork at the cursor");
    };
    let TranscriptEvent::ContextBranchCreated {
        branch_id,
        parent_branch_id,
        base_sequence,
        ..
    } = &created.event
    else {
        panic!("expected branch creation")
    };
    assert_eq!(parent_branch_id, ROOT_CONTEXT_BRANCH_ID);
    assert_eq!(*base_sequence, 3);
    assert!(matches!(
        &checkout.event,
        TranscriptEvent::ContextCheckout { branch_id: selected, leaf_sequence: 3 } if selected == branch_id
    ));
    assert_eq!(prompt.sequence, sequence);
    assert!(matches!(prompt.event, TranscriptEvent::UserMessage { .. }));
    assert!(matches!(start.event, TranscriptEvent::TurnStarted(_)));
    assert_eq!(prompt.context_branch_id.as_ref(), Some(branch_id));
    assert_eq!(start.context_branch_id.as_ref(), Some(branch_id));
    assert_eq!(
        recorder.current_context_branch_id(),
        Some(branch_id.as_str())
    );

    let journal = std::fs::read_to_string(&path).unwrap();
    let (uncommitted, _) = journal.trim_end().rsplit_once('\n').unwrap();
    let visible = crate::event_store::parse_records_content(&path, uncommitted, false).unwrap();
    assert_eq!(visible.len(), before);
    assert_eq!(
        history_navigation_state(&visible).unwrap().target_sequence,
        3
    );
    assert_eq!(history_navigation_state(&records), None);

    let entries = project_session_history_tree(&records);
    let entry = |label: &str| entries.iter().find(|entry| entry.label == label).unwrap();
    assert_eq!(entry("third").branch_id, ROOT_CONTEXT_BRANCH_ID);
    assert_eq!(entry("third").parent_id.as_deref(), Some("entry-5"));
    assert_eq!(entry("second").parent_id.as_deref(), Some("entry-3"));
    assert_eq!(entry("new branch").parent_id, entry("second").parent_id);
    assert_ne!(entry("new branch").branch_id, entry("second").branch_id);
}

#[test]
fn undo_and_redo_follow_turn_and_shell_completion_boundaries_across_branches() {
    use crate::agent::request_builder::{HistoryItem, HistoryToolCall};
    use crate::event_store::{
        InternalContinuationSource, ROOT_CONTEXT_BRANCH_ID, ToolResult, TranscriptEvent,
        TurnFinalizedEvent, TurnStartedEvent,
    };
    use crate::projection::protocol_frames::{AssistantPart, history_items_from_frames};
    use crate::session::journal::persist_turn_start;

    let mut transcript = temp_transcript();
    let mut agent = test_agent();
    let (tx, mut rx) = crate::session::runner::SessionTransportEventSender::channel();
    {
        let mut recorder = transcript.lock().unwrap();
        recorder.record_user_message("first").unwrap();
        recorder.record_assistant_message("base").unwrap();
        recorder.record_user_message("sibling").unwrap();
    }
    dispatch_navigation(
        SessionCommand::NavigateHistory {
            target_entry_id: "entry-2".into(),
        },
        &mut agent,
        &transcript,
        &tx,
        &mut rx,
    );
    let (directory, session_id, branch) = {
        let mut recorder = transcript.lock().unwrap();
        persist_turn_start(
            &mut recorder,
            TranscriptEvent::UserMessage {
                content: "inspect".into(),
            },
            TurnStartedEvent { turn_id: 1 },
        )
        .unwrap();
        let branch = recorder.current_context_branch_id().unwrap().to_owned();
        recorder
            .record_assistant_parts(vec![AssistantPart::ToolCall(HistoryToolCall {
                call_id: "read".into(),
                name: "fs__read".into(),
                arguments_json: "{}".into(),
            })])
            .unwrap();
        recorder
            .record_tool_call_started("read", "fs__read", serde_json::json!({}))
            .unwrap();
        for id in ["early", "late"] {
            recorder
                .record_user_shell_started(id.into(), id.into(), Some(branch.clone()))
                .unwrap();
        }
        let finish_shell = |recorder: &mut TranscriptRecorder, id: &str| {
            recorder
                .record_user_shell_finished(
                    id.into(),
                    id.into(),
                    Err("command failed".into()),
                    Some(branch.clone()),
                )
                .unwrap();
        };
        finish_shell(&mut recorder, "early");
        recorder
            .record_tool_call_finished(
                "read",
                "fs__read",
                true,
                ToolResult::ok("fs__read", serde_json::json!({"text": "ok"})),
            )
            .unwrap();
        recorder
            .record_internal_continuation("in turn", InternalContinuationSource::ShellCompletion)
            .unwrap();
        recorder.record_assistant_message("answer").unwrap();
        let completed = |turn_id, tool_call_count, continuation_count| TurnFinalizedEvent {
            turn_id,
            outcome: "completed".into(),
            tool_call_count,
            continuation_count,
            write_effects: 0,
            validation_effects: 0,
            failed_validation_effects: 0,
            validation_advisory_emitted: false,
            waiting_ms: None,
        };
        recorder.record_turn_finalized(completed(1, 1, 1)).unwrap();
        finish_shell(&mut recorder, "late");
        persist_turn_start(
            &mut recorder,
            TranscriptEvent::InternalContinuation {
                text: "wake up".into(),
                source: InternalContinuationSource::SubagentCompletion,
            },
            TurnStartedEvent { turn_id: 2 },
        )
        .unwrap();
        recorder
            .record_assistant_message("background answer")
            .unwrap();
        recorder.record_turn_finalized(completed(2, 0, 0)).unwrap();
        (
            recorder.path().parent().unwrap().to_owned(),
            recorder.session_id().to_owned(),
            branch,
        )
    };

    let child = branch.as_str();
    for (command, expected_branch, answer, shells) in [
        (SessionCommand::Undo, child, "answer", 2),
        (SessionCommand::Undo, child, "answer", 1),
        (SessionCommand::Undo, ROOT_CONTEXT_BRANCH_ID, "base", 0),
        (SessionCommand::Redo, child, "answer", 1),
        (SessionCommand::Redo, child, "answer", 2),
        (SessionCommand::Redo, child, "background answer", 2),
    ] {
        let before = transcript.lock().unwrap().records().len();
        dispatch_navigation(command, &mut agent, &transcript, &tx, &mut rx);
        let history = agent.history_for_test();
        assert_eq!(agent.last_visible_assistant_text().as_deref(), Some(answer));
        assert_eq!(
            history.contains(&HistoryItem::internal_continuation("wake up")),
            answer == "background answer"
        );
        assert_eq!(
            history
                .iter()
                .filter(|item| matches!(item, HistoryItem::UserShell { .. }))
                .count(),
            shells
        );
        if shells == 0 {
            assert_eq!(
                history,
                [HistoryItem::user("first"), HistoryItem::assistant("base")]
            );
        } else {
            assert!(history.contains(&HistoryItem::internal_continuation("in turn")));
            assert!(history.iter().any(
                |item| matches!(item, HistoryItem::UserShell { text } if text.contains("early"))
            ));
        }
        drop(transcript);
        let reopened = crate::session::prepare_resume_package(&directory, &session_id).unwrap();
        assert_eq!(reopened.snapshot.branch_id, expected_branch);
        assert_eq!(
            history_items_from_frames(&reopened.snapshot.protocol_frames),
            history
        );
        assert_eq!(reopened.recorder.records().len(), before + 2);
        transcript = Arc::new(Mutex::new(reopened.recorder));
    }
}

#[test]
fn manual_compaction_at_a_history_cursor_forks_on_commit_and_preserves_redo() {
    use crate::event_store::{ROOT_CONTEXT_BRANCH_ID, TranscriptEvent};
    use crate::projection::context_history::{HistoryApplication, HistorySelection, HistoryTier};
    use crate::session::journal::record_history_event;

    let transcript = temp_transcript();
    let (directory, session) = {
        let mut recorder = transcript.lock().unwrap();
        recorder.record_user_message("first").unwrap();
        recorder.record_assistant_message("answer").unwrap();
        recorder.record_user_message("later").unwrap();
        recorder.record_assistant_message("later answer").unwrap();
        (
            recorder.path().parent().unwrap().to_owned(),
            recorder.session_id().to_owned(),
        )
    };
    let mut agent = test_agent();
    let (tx, mut rx) = crate::session::runner::SessionTransportEventSender::channel();
    dispatch_navigation(SessionCommand::Undo, &mut agent, &transcript, &tx, &mut rx);
    let branch = {
        let mut recorder = transcript.lock().unwrap();
        let revision = agent.runtime_snapshot_for_test().context_scope_revision;
        let publication = crate::agent::historian::parse_publication(
            "compact",
            &["raw:1".into(), "raw:2".into()],
            "<episode><end>2</end><title>First</title><importance>70</importance><detailed>First answer</detailed><compact>First</compact><anchor>First</anchor></episode>",
        ).unwrap();
        let application = HistoryApplication {
            publication_ids: vec![publication.id.clone()],
            baseline: vec![HistorySelection {
                compartment_id: publication.compartments[0].id.clone(),
                tier: HistoryTier::Compact,
            }],
            delta: vec![],
            baseline_fact_ids: vec![],
            delta_fact_ids: vec![],
            withdrawn_fact_ids: vec![],
            first_kept_entry_id: None,
            legacy_summary: None,
        };
        let before = recorder.sequence();
        let event = TranscriptEvent::HistoryPublished(publication);
        assert!(record_history_event(&mut recorder, event.clone(), revision - 1).is_err());
        assert_eq!(recorder.sequence(), before);
        assert_eq!(recorder.current_context_branch_id(), None);
        record_history_event(&mut recorder, event, revision).unwrap();
        let branch = recorder.current_context_branch_id().unwrap().to_owned();
        let checkout = crate::projection::latest_checkout(recorder.records())
            .unwrap()
            .1;
        record_history_event(
            &mut recorder,
            TranscriptEvent::HistoryApplied(application),
            checkout,
        )
        .unwrap();
        assert_eq!(recorder.current_context_branch_id(), Some(branch.as_str()));
        branch
    };
    drop(transcript);
    let resumed = crate::session::prepare_resume_package(directory, session).unwrap();
    assert_eq!(resumed.snapshot.branch_id, branch);
    assert!(
        resumed
            .snapshot
            .snapshot
            .history_archive
            .applied_ids
            .contains("compact")
    );
    let tree = crate::projection::project_session_history_tree(resumed.recorder.records());
    let marker = tree.last().unwrap();
    assert!(marker.tree_target_id().is_none());
    assert!(
        matches!(&marker.details[..], [crate::projection::SessionHistoryDetail::Compaction{content}] if content == "First · compact\nFirst")
    );
    let transcript = Arc::new(Mutex::new(resumed.recorder));
    dispatch_navigation(SessionCommand::Redo, &mut agent, &transcript, &tx, &mut rx);
    let restored = agent.runtime_snapshot_for_test();
    assert_eq!(restored.active_context.branch_id, ROOT_CONTEXT_BRANCH_ID);
    assert!(restored.history_archive.applied_ids.is_empty());
    assert_eq!(restored.leaf_sequence, Some(4));
}

#[test]
fn selecting_a_tool_batch_retains_the_last_result_when_forking() {
    use crate::agent::request_builder::{HistoryItem, HistoryToolCall};
    use crate::event_store::{ToolResult, TranscriptEvent, TurnStartedEvent};
    use crate::projection::protocol_frames::AssistantPart;
    use crate::session::journal::persist_turn_start;
    let transcript = temp_transcript();
    let mut agent = test_agent();
    let (tx, mut rx) = crate::session::runner::SessionTransportEventSender::channel();
    let (assistant, last_result) = {
        let mut recorder = transcript.lock().unwrap();
        persist_turn_start(
            &mut recorder,
            TranscriptEvent::UserMessage {
                content: "inspect".into(),
            },
            TurnStartedEvent { turn_id: 1 },
        )
        .unwrap();
        recorder
            .record_assistant_parts(
                ["first", "second"]
                    .into_iter()
                    .map(|id| {
                        AssistantPart::ToolCall(HistoryToolCall {
                            call_id: id.into(),
                            name: "fs__read".into(),
                            arguments_json: "{}".into(),
                        })
                    })
                    .collect(),
            )
            .unwrap();
        let assistant = recorder.sequence();
        recorder
            .record_tool_call_cancelled("second", "fs__read")
            .unwrap();
        recorder
            .record_tool_call_finished(
                "first",
                "fs__read",
                true,
                ToolResult::ok("fs__read", serde_json::json!({"text":"kept"})),
            )
            .unwrap();
        let last_result = recorder.sequence();
        recorder.record_assistant_message("abandoned").unwrap();
        recorder.record_turn_interrupted(Some(1)).unwrap();
        (assistant, last_result)
    };
    dispatch_navigation(
        SessionCommand::SelectHistoryEntry {
            entry_id: format!("entry-{assistant}"),
        },
        &mut agent,
        &transcript,
        &tx,
        &mut rx,
    );
    let history = agent.history_for_test();
    assert!(matches!(history.last(),Some(HistoryItem::ToolOutput{call_id,..}) if call_id=="first"));
    assert_eq!(
        agent.runtime_snapshot_for_test().leaf_sequence,
        Some(last_result)
    );
    let mut recorder = transcript.lock().unwrap();
    persist_turn_start(
        &mut recorder,
        TranscriptEvent::UserMessage {
            content: "next".into(),
        },
        TurnStartedEvent { turn_id: 2 },
    )
    .unwrap();
    assert!(recorder.records().iter().any(|record|matches!(&record.event,TranscriptEvent::ContextBranchCreated {base_sequence,..} if *base_sequence==last_result)));
}
