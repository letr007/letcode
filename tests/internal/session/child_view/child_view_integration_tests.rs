use super::*;

fn child(id: &str) -> ChildSessionSummary {
    ChildSessionSummary {
        parent_session_id: "parent".into(),
        parent_run_id: "run".into(),
        child_session_id: id.into(),
        agent_name: "explorer".into(),
        status: "done".into(),
        summary: String::new(),
        timestamp_ms: 0,
        pool_ordinal: 1,
    }
}

use crate::event_store::{
    JOURNAL_SCHEMA_VERSION, JournalRecordEnvelope, TranscriptAssistantTurn, TranscriptEvent,
    TranscriptRecord, child_sessions_dir, journal_scope_for, serialize_journal_record,
};

fn journal_line(session_id: &str, sequence: u64, event: TranscriptEvent) -> String {
    let record = TranscriptRecord {
        session_id: session_id.into(),
        sequence,
        timestamp_ms: sequence as u128,
        context_branch_id: None,
        event,
    };
    let envelope = JournalRecordEnvelope {
        schema_version: JOURNAL_SCHEMA_VERSION,
        event_id: format!("{session_id}:{sequence}"),
        scope: journal_scope_for(&record),
        base_revision: sequence - 1,
        resulting_revision: sequence,
        transaction_id: None,
        transaction_index: None,
        transaction_count: None,
        record,
    };
    String::from_utf8(serialize_journal_record(&envelope).expect("serialize journal record"))
        .expect("journal record is utf8")
}

fn assistant_line(session_id: &str, sequence: u64, text: &str) -> String {
    journal_line(
        session_id,
        sequence,
        TranscriptEvent::AssistantTurn(TranscriptAssistantTurn {
            parts: vec![crate::projection::protocol_frames::AssistantPart::Text {
                text: text.into(),
            }],
        }),
    )
}

fn test_dir(name: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "letcode-child-view-{name}-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system time is valid")
            .as_nanos()
    ))
}

/// Write a child journal whose final line is `tail` without a trailing newline.
fn write_child_journal(dir: &Path, child_id: &str, tail: &str) {
    let child_dir = child_sessions_dir(dir);
    std::fs::create_dir_all(&child_dir).expect("create child dir");
    let content = format!(
        "{}\n{}\n{}",
        journal_line(
            child_id,
            1,
            TranscriptEvent::SessionStarted {
                model: "test".into()
            }
        ),
        journal_line(
            child_id,
            2,
            TranscriptEvent::UserMessage {
                content: crate::projection::user_content::UserMessageContent::new(
                    "question",
                    Vec::new()
                ),
            }
        ),
        tail
    );
    std::fs::write(child_dir.join(format!("{child_id}.jsonl")), content)
        .expect("write child journal");
}

fn project_child(dir: &Path, child_id: &str) -> ChildViewProjection {
    let mut summary = child(child_id);
    summary.status = "running".into();
    project_child_session_view_with_children(
        dir,
        "parent".into(),
        &[summary],
        crate::session::ChildNavigation::First,
        None,
        &ChildLiveText::default(),
    )
    .expect("project the child view")
    .expect("a child to view")
}

#[test]
fn session_members_show_a_recovered_child_result_only_after_commit() {
    let dir = tempfile::tempdir().unwrap();
    let mut parent = TranscriptRecorder::create(dir.path()).unwrap();
    let parent_id = parent.session_id().to_owned();
    let child = TranscriptRecorder::create(child_sessions_dir(dir.path())).unwrap();
    parent
        .record_subagent_started(
            "run",
            &parent_id,
            "turn",
            child.session_id(),
            "explorer",
            "inspect",
            1,
        )
        .unwrap();
    let events = crate::session::interrupt::recovery_events(&parent);
    parent.append_transaction(events).unwrap();
    let path = parent.path().to_owned();
    drop(parent);

    let journal = std::fs::read_to_string(&path).unwrap();
    let (pending, _) = journal.trim_end().rsplit_once('\n').unwrap();
    std::fs::write(&path, format!("{pending}\n")).unwrap();
    let children = project_session_members(dir.path(), &parent_id).unwrap();
    assert_eq!(children[0].status, "running");
    assert_eq!(children[0].summary, "inspect");

    std::fs::write(&path, journal).unwrap();
    let children = project_session_members(dir.path(), &parent_id).unwrap();
    assert_eq!(children[0].status, "interrupted");
}

/// The from-file child view drops a torn assistant tail instead of showing it as in-progress.
#[test]
fn an_incomplete_assistant_tail_contributes_no_in_progress_message() {
    let dir = test_dir("incomplete-tail");
    let child_id = "child-a";
    let torn = assistant_line(child_id, 3, "unfinished");
    write_child_journal(&dir, child_id, &torn[..torn.len() - 2]);

    let view = project_child(&dir, child_id);
    assert_eq!(view.records.len(), 2, "the torn tail is not a record");
    assert!(
        !view
            .records
            .iter()
            .any(|record| matches!(record.event, TranscriptEvent::AssistantTurn(_))),
        "the torn tail is not projected as an assistant turn"
    );
    assert!(
        view.in_progress_assistant_text.is_none(),
        "a from-file projection carries no in-progress text"
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// A fully written assistant record without its delimiter reads as finished.
#[test]
fn an_undelimited_complete_assistant_tail_reads_as_finished() {
    let dir = test_dir("undelimited-tail");
    let child_id = "child-a";
    write_child_journal(&dir, child_id, &assistant_line(child_id, 3, "answer"));

    let view = project_child(&dir, child_id);
    assert_eq!(view.records.len(), 3, "the complete record is projected");
    assert!(
        view.records.iter().any(|record| matches!(
            &record.event,
            TranscriptEvent::AssistantTurn(turn) if turn.text().as_deref() == Some("answer")
        )),
        "the complete assistant record is present"
    );
    assert!(
        view.in_progress_assistant_text.is_none(),
        "a complete record is not treated as in-progress"
    );
    let _ = std::fs::remove_dir_all(dir);
}

fn add_child(
    transcript: &Arc<Mutex<TranscriptRecorder>>,
    sessions_dir: &std::path::Path,
    run_id: &str,
    pool_ordinal: u32,
) -> String {
    let child_dir = crate::event_store::child_sessions_dir(sessions_dir);
    let mut child = TranscriptRecorder::create(child_dir).expect("create child transcript");
    let child_session_id = child.session_id().to_string();
    child
        .record_user_message("child transcript")
        .expect("record child message");
    drop(child);

    let mut parent = transcript.lock().expect("parent transcript");
    let parent_session_id = parent.session_id().to_string();
    parent
        .record_subagent_started(
            run_id,
            parent_session_id,
            "turn-1",
            &child_session_id,
            "explorer",
            "inspect child",
            pool_ordinal,
        )
        .expect("record child start");
    child_session_id
}

fn child_view_event(event: SessionTransportEvent) -> (String, usize, usize) {
    match event {
        SessionTransportEvent::ChildSessionViewed {
            child_session_id,
            index,
            total,
            ..
        } => (child_session_id, index, total),
        other => panic!("expected child session view, got {other:?}"),
    }
}

#[tokio::test]
async fn child_view_refresh_skips_unchanged_journals_and_follows_the_moving_ones() {
    let folder = tempfile::tempdir().unwrap();
    let sessions_dir = folder.path().to_path_buf();
    let parent = Arc::new(Mutex::new(
        TranscriptRecorder::create(&sessions_dir).unwrap(),
    ));
    add_child(&parent, &sessions_dir, "run-1", 1);
    let visible_child = add_child(&parent, &sessions_dir, "run-2", 2);

    let (tx, mut rx) = SessionTransportEventSender::channel();
    let mut view = ChildView::new(&parent, &tx, &sessions_dir, ChildLiveText::default());
    view.child(ChildNavigation::Session(visible_child.clone()), None);
    assert_eq!(
        child_view_event(rx.try_recv().expect("the first pass reports the view")),
        (visible_child.clone(), 1, 2)
    );
    view.refresh_when_due().await;
    assert!(
        rx.try_recv().is_err(),
        "journals that have not moved must not be reported again"
    );

    let mut child = TranscriptRecorder::open(
        crate::event_store::child_sessions_dir(&sessions_dir),
        visible_child.clone(),
    )
    .expect("open the visible child transcript");
    child
        .record_user_message("more child work")
        .expect("record the new child message");
    drop(child);

    view.refresh().unwrap();
    let (_, index, total) =
        child_view_event(rx.try_recv().expect("a grown child journal is reported"));
    assert_eq!((index, total), (1, 2), "the sibling count has not changed");

    add_child(&parent, &sessions_dir, "run-3", 3);
    view.refresh().unwrap();
    let (child_session_id, index, total) = child_view_event(
        rx.try_recv()
            .expect("a moved parent journal is re-resolved"),
    );
    assert_eq!(
        (child_session_id.as_str(), index, total),
        (visible_child.as_str(), 1, 3)
    );

    view.child(ChildNavigation::Session(visible_child.clone()), None);
    assert_eq!(
        child_view_event(
            rx.try_recv()
                .expect("selecting a child again shows its current view")
        )
        .2,
        3
    );

    let root = Arc::new(Mutex::new(
        TranscriptRecorder::create(&sessions_dir).unwrap(),
    ));
    root.lock()
        .unwrap()
        .record_subagents_policy(&crate::configuration::SubagentsConfig {
            mode: crate::configuration::SubagentMode::Swarm,
            ..Default::default()
        })
        .unwrap();
    let root_id = root.lock().unwrap().session_id().to_string();
    let member = |parent: &Arc<Mutex<TranscriptRecorder>>, run_id: &str, ordinal, depth| {
        let parent_id = parent.lock().unwrap().session_id().to_string();
        let child_id = add_child(parent, &sessions_dir, run_id, ordinal);
        let mut child = TranscriptRecorder::open(
            crate::event_store::child_sessions_dir(&sessions_dir),
            child_id.clone(),
        )
        .unwrap();
        child
            .record_subagent_started(
                run_id,
                &parent_id,
                "turn-1",
                &child_id,
                "explorer",
                "inspect child",
                ordinal,
            )
            .unwrap();
        child
            .record_subagent_activation(
                run_id.into(),
                crate::session::subagent::SwarmMember {
                    root_session_id: root_id.clone(),
                    parent_session_id: parent_id,
                    child_session_id: child_id,
                    depth,
                    agent_name: "explorer".into(),
                    pool_ordinal: ordinal,
                },
            )
            .unwrap();
        Arc::new(Mutex::new(child))
    };
    let branch = member(&root, "swarm-1", 1, 1);
    let visible = member(&root, "swarm-2", 2, 1);
    let visible_id = visible.lock().unwrap().session_id().to_string();
    let mut view = ChildView::new(&root, &tx, &sessions_dir, ChildLiveText::default());
    view.child(ChildNavigation::Session(visible_id.clone()), None);
    view.refresh_when_due().await;
    view.refresh().unwrap();
    assert_eq!(
        child_view_event(rx.try_recv().unwrap()),
        (visible_id.clone(), 1, 2)
    );
    assert!(rx.try_recv().is_err());
    let root_fingerprint = journal_fingerprint(root.lock().unwrap().path());
    let visible_fingerprint = journal_fingerprint(visible.lock().unwrap().path());
    let nested = member(&branch, "swarm-3", 3, 2);
    let deepest = member(&nested, "swarm-4", 4, 3);
    let deepest_id = deepest.lock().unwrap().session_id().to_string();
    assert_eq!(
        journal_fingerprint(root.lock().unwrap().path()),
        root_fingerprint
    );
    assert_eq!(
        journal_fingerprint(visible.lock().unwrap().path()),
        visible_fingerprint
    );
    view.refresh().unwrap();
    assert_eq!(child_view_event(rx.try_recv().unwrap()), (visible_id, 1, 4));
    let members = project_session_members(&sessions_dir, &root_id).unwrap();
    assert_eq!(
        members
            .iter()
            .map(|member| member.pool_ordinal)
            .collect::<Vec<_>>(),
        vec![1, 2, 3, 4]
    );
    let crate::frontend::command::CommandIntent::Child(navigation) =
        crate::frontend::command::parse_command(&format!("/child {deepest_id}")).unwrap()
    else {
        panic!("expected child navigation");
    };
    view.child(navigation, None);
    assert_eq!(
        child_view_event(rx.try_recv().unwrap()),
        (deepest_id.clone(), 3, 4)
    );
    view.child(ChildNavigation::Prev, Some(&deepest_id));
    assert!(matches!(
        rx.try_recv().unwrap(),
        SessionTransportEvent::ChildSessionViewed {
            child_session_id, pool_ordinal: 3, index: 2, total: 4, ..
        } if child_session_id == nested.lock().unwrap().session_id()
    ));
    view.child(ChildNavigation::Toggle, None);
    assert!(matches!(
        rx.try_recv().unwrap(),
        SessionTransportEvent::ParentSessionViewed { session_id, .. } if session_id == root_id
    ));
}
