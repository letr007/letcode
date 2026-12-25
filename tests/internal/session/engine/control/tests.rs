use super::*;
use std::time::Duration;

#[tokio::test]
async fn compaction_services_navigation_and_withdrawal_while_settings_wait() {
    let (control_tx, mut control_rx) = mpsc::unbounded_channel();
    control_tx
        .send(SessionEngineControl::Command(
            SessionEngineCommand::SetModel("next".into()),
        ))
        .expect("queue a setting change");
    control_tx
        .send(SessionEngineControl::Command(
            SessionEngineCommand::ViewChild {
                navigation: crate::session::ChildNavigation::Next,
                anchor_child_session_id: None,
            },
        ))
        .expect("queue a child view request");
    let mut deferred_commands = VecDeque::new();

    control_tx
        .send(SessionEngineControl::Command(
            SessionEngineCommand::ViewParent,
        ))
        .unwrap();
    let pending = std::future::pending::<()>();
    tokio::pin!(pending);
    assert!(matches!(
        select_manual_compaction_operation(
            &mut control_rx,
            &mut deferred_commands,
            pending.as_mut()
        )
        .await,
        ManualCompactionOperation::Navigation(ManualCompactionNavigation::ViewChild { .. })
    ));
    assert!(matches!(
        select_manual_compaction_operation(
            &mut control_rx,
            &mut deferred_commands,
            pending.as_mut()
        )
        .await,
        ManualCompactionOperation::Navigation(ManualCompactionNavigation::ViewParent)
    ));
    let (reply, received) = tokio::sync::oneshot::channel();
    for command in [
        SessionEngineCommand::Prompt(crate::user_content::UserMessageSubmission::new(
            "queued",
            "question".into(),
        )),
        SessionEngineCommand::with_receipt(
            SessionCommand::CancelQueuedPrompt("queued".into()),
            Some(reply),
        ),
    ] {
        control_tx
            .send(SessionEngineControl::Command(command))
            .unwrap();
    }
    let operation = std::future::ready(());
    tokio::pin!(operation);
    let ManualCompactionOperation::Withdrawal(request, removed) =
        select_manual_compaction_operation(
            &mut control_rx,
            &mut deferred_commands,
            operation.as_mut(),
        )
        .await
    else {
        panic!("expected withdrawal")
    };
    let (events, mut output) = SessionTransportEventSender::channel();
    request.complete(removed, &events);
    received.await.unwrap().unwrap();
    assert!(
        matches!(output.try_recv(), Ok(SessionTransportEvent::PromptCancelled { submission_id }) if submission_id == "queued")
    );
    for command in [
        SessionCommand::Undo,
        SessionCommand::Compact,
        SessionCommand::NewSession,
        SessionCommand::SubmitPromptFromHistory {
            target_entry_id: "entry-1".into(),
            prompt: crate::user_content::UserMessageSubmission::new("retry", "question".into()),
        },
    ] {
        let (reply, response) = tokio::sync::oneshot::channel();
        deferred_commands.push_back(SessionEngineCommand::with_receipt(command, Some(reply)));
        let ManualCompactionOperation::Rejected(command) = select_manual_compaction_operation(
            &mut control_rx,
            &mut deferred_commands,
            operation.as_mut(),
        )
        .await
        else {
            panic!("busy commands should not wait for compaction to complete")
        };
        reject_busy(command, &events, true);
        assert!(
            response
                .await
                .unwrap()
                .unwrap_err()
                .to_string()
                .contains("compaction")
        );
    }
    deferred_commands.push_back(SessionEngineCommand::DeleteCurrentSession);
    assert!(matches!(
        select_manual_compaction_operation(
            &mut control_rx,
            &mut deferred_commands,
            operation.as_mut(),
        )
        .await,
        ManualCompactionOperation::Rejected(SessionEngineCommand::DeleteCurrentSession)
    ));
    assert!(output.try_recv().is_err());
    assert!(matches!(
        deferred_commands.pop_front(),
        Some(SessionEngineCommand::SetModel(model)) if model == "next"
    ));
    assert!(deferred_commands.is_empty());
}

fn peer_message(text: &str) -> SessionEngineCommand {
    let address = crate::peer::PeerAddress {
        instance_id: "instance".into(),
        session_id: "session".into(),
        generation: 0,
    };
    SessionEngineCommand::PeerMessage(Arc::new(crate::peer::PeerMessage {
        from: address.clone(),
        to: address,
        message: text.into(),
    }))
}

#[tokio::test]
async fn interrupt_discards_only_peer_messages_before_its_fifo_boundary() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut deferred = VecDeque::from([peer_message("deferred")]);
    for control in [
        SessionEngineControl::Command(peer_message("before")),
        SessionEngineControl::Interrupt,
        SessionEngineControl::Command(peer_message("after")),
    ] {
        tx.send(control).unwrap();
    }
    let operation = std::future::pending::<()>();
    tokio::pin!(operation);
    assert!(matches!(
        select_active_session_operation(&mut rx, &mut deferred, operation.as_mut()).await,
        ActiveSessionOperation::Interrupted
    ));
    assert_eq!(deferred.len(), 1);
    assert!(matches!(
        next_idle_session_operation(&mut rx, &mut deferred).await,
        Some(IdleSessionOperation::Command(SessionEngineCommand::PeerMessage(message)))
            if message.message == "after"
    ));
    for control in [
        SessionEngineControl::Command(peer_message("before compact stop")),
        SessionEngineControl::Interrupt,
        SessionEngineControl::Command(peer_message("after compact stop")),
    ] {
        tx.send(control).unwrap();
    }
    let pending = std::future::pending::<()>();
    tokio::pin!(pending);
    assert!(matches!(
        select_manual_compaction_operation(&mut rx, &mut deferred, pending.as_mut()).await,
        ManualCompactionOperation::Interrupted
    ));
    assert_eq!(deferred.len(), 1);
    assert!(matches!(
        next_idle_session_operation(&mut rx, &mut deferred).await,
        Some(IdleSessionOperation::Command(SessionEngineCommand::PeerMessage(message)))
            if message.message == "after compact stop"
    ));
    for control in [
        SessionEngineControl::Command(peer_message("before first stop")),
        SessionEngineControl::Interrupt,
        SessionEngineControl::Command(peer_message("between stops")),
        SessionEngineControl::Interrupt,
        SessionEngineControl::Command(peer_message("after last stop")),
    ] {
        tx.send(control).unwrap();
    }
    assert!(matches!(
        select_active_session_operation(&mut rx, &mut deferred, operation.as_mut()).await,
        ActiveSessionOperation::Interrupted
    ));
    assert_eq!(deferred.len(), 1);
    assert!(matches!(
        next_idle_session_operation(&mut rx, &mut deferred).await,
        Some(IdleSessionOperation::Command(SessionEngineCommand::PeerMessage(message)))
            if message.message == "after last stop"
    ));
    deferred.push_back(peer_message("idle queued"));
    tx.send(SessionEngineControl::Interrupt).unwrap();
    tx.send(SessionEngineControl::Command(peer_message(
        "after idle stop",
    )))
    .unwrap();
    assert!(matches!(
        next_idle_session_operation(&mut rx, &mut deferred).await,
        Some(IdleSessionOperation::Interrupt)
    ));
    assert_eq!(deferred.len(), 1);
    assert!(matches!(
        next_idle_session_operation(&mut rx, &mut deferred).await,
        Some(IdleSessionOperation::Command(SessionEngineCommand::PeerMessage(message)))
            if message.message == "after idle stop"
    ));
}

#[test]
fn discarding_peer_messages_keeps_local_prompts() {
    let mut commands = VecDeque::from([
        peer_message("before"),
        SessionEngineCommand::Prompt(crate::user_content::UserMessageSubmission::new(
            "local",
            crate::user_content::UserMessageContent::from("local"),
        )),
        peer_message("after"),
    ]);

    discard_queued_peer_messages(&mut commands);

    assert_eq!(commands.len(), 1);
    assert!(matches!(
        &commands[0],
        SessionEngineCommand::Prompt(prompt) if prompt.id == "local"
    ));
}

#[tokio::test]
async fn queued_inputs_keep_fifo_order_across_flush_and_local_cancellation() {
    let prompt = |id: &str| {
        SessionEngineCommand::Prompt(crate::user_content::UserMessageSubmission::new(
            id,
            crate::user_content::UserMessageContent::from(id),
        ))
    };
    let mut parked = VecDeque::from([
        prompt("first"),
        peer_message("second"),
        SessionEngineCommand::ConfigUpdate(crate::configuration::ConfigUpdate::Failed(
            "third".into(),
        )),
        prompt("cancel"),
    ]);
    let mut deferred = VecDeque::from([peer_message("fourth"), prompt("fifth")]);
    enqueue_deferred_command(
        &mut deferred,
        SessionEngineCommand::from_session_command(SessionCommand::CancelQueuedPrompt(
            "cancel".into(),
        )),
    );
    flush_parked_commands(&mut deferred, &mut parked);
    let (tx, mut rx) = mpsc::unbounded_channel();
    assert!(matches!(
        next_idle_session_operation(&mut rx, &mut deferred).await,
        Some(IdleSessionOperation::Withdrawal(request, true)) if request.submission_id == "cancel"
    ));
    let labels: Vec<_> = deferred
        .into_iter()
        .filter_map(|command| match command {
            SessionEngineCommand::Prompt(prompt) => Some(prompt.id),
            SessionEngineCommand::PeerMessage(message) => Some(message.message.clone()),
            SessionEngineCommand::ConfigUpdate(crate::configuration::ConfigUpdate::Failed(
                error,
            )) => Some(error),
            _ => None,
        })
        .collect();
    assert_eq!(labels, ["first", "second", "third", "fourth", "fifth"]);

    let mut deferred = VecDeque::new();
    for command in [
        prompt("first"),
        SessionEngineCommand::from_session_command(SessionCommand::CancelQueuedPrompt(
            "first".into(),
        )),
        SessionEngineCommand::from_session_command(SessionCommand::CancelQueuedPrompt(
            "first".into(),
        )),
        prompt("second"),
    ] {
        tx.send(SessionEngineControl::Command(command)).unwrap();
    }
    tx.send(SessionEngineControl::Interrupt).unwrap();
    assert!(matches!(
        next_idle_session_operation(&mut rx, &mut deferred).await,
        Some(IdleSessionOperation::Interrupt)
    ));
    let (events, mut output) = SessionTransportEventSender::channel();
    for _ in 0..2 {
        let Some(IdleSessionOperation::Withdrawal(request, removed)) =
            next_idle_session_operation(&mut rx, &mut deferred).await
        else {
            panic!("expected withdrawal")
        };
        request.complete(removed, &events);
    }
    assert!(
        matches!(output.try_recv(), Ok(SessionTransportEvent::PromptCancelled { submission_id }) if submission_id == "first")
    );
    assert!(
        matches!(output.try_recv(), Ok(SessionTransportEvent::Notice(notice)) if notice.kind == NoticeKind::RecoverableError)
    );
    assert!(matches!(
        next_idle_session_operation(&mut rx, &mut deferred).await,
        Some(IdleSessionOperation::Command(SessionEngineCommand::Prompt(prompt)))
            if prompt.id == "second"
    ));
}

#[tokio::test(start_paused = true)]
async fn waiting_mcp_switch_keeps_shell_receipts_and_responds_to_stop() {
    let pool = SubagentPool::new();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut queued = VecDeque::new();
    tx.send(SessionEngineControl::Command(
        SessionEngineCommand::ToggleMcpServer("docs".into()),
    ))
    .unwrap();
    let (reply, received) = tokio::sync::oneshot::channel();
    let shell = SessionEngineCommand::RunShell {
        id: "s".into(),
        command: "pwd".into(),
        reply: Some(reply),
    };
    tx.send(SessionEngineControl::Command(shell)).unwrap();
    let Some(IdleSessionOperation::Command(SessionEngineCommand::RunShell {
        reply: Some(reply),
        ..
    })) = next_ready_session_operation(&mut rx, &mut queued, &pool, mcp::Phase::Discovering).await
    else {
        panic!("shell must start during discovery");
    };
    reply.send(Ok(())).unwrap();
    received.await.unwrap().unwrap();

    let child = pool.starting_reservation_for_test();
    let waiting = next_ready_session_operation(&mut rx, &mut queued, &pool, mcp::Phase::Ready);
    let interrupt = async {
        tokio::time::sleep(Duration::from_secs(4)).await;
        tx.send(SessionEngineControl::Interrupt).unwrap();
    };
    let (result, ()) = tokio::join!(waiting, interrupt);
    assert!(matches!(result, Some(IdleSessionOperation::Interrupt)));
    drop(child);
    let waiting =
        next_ready_session_operation(&mut rx, &mut queued, &pool, mcp::Phase::Discovering);
    let shutdown = async { tx.send(SessionEngineControl::Shutdown).unwrap() };
    let (result, ()) = tokio::join!(waiting, shutdown);
    assert!(result.is_none());
}

#[test]
fn active_turn_rejects_retry_from_history_without_parking() {
    let base_dir = std::env::temp_dir().join(format!(
        "letcode-engine-control-retry-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("time ok")
            .as_nanos()
    ));
    let transcript = Arc::new(StdMutex::new(
        crate::session::TranscriptRecorder::create(&base_dir).expect("create transcript"),
    ));
    let (tx, mut rx) = crate::session::runner::SessionTransportEventSender::channel();
    let mut parked = VecDeque::new();
    let mut change_notice_sent = false;

    handle_active_turn_command(
        SessionEngineCommand::SubmitPromptFromHistory {
            target_entry_id: "entry-1".into(),
            reply: None,
            prompt: crate::user_content::UserMessageSubmission::new(
                "retry-mid-turn",
                crate::user_content::UserMessageContent::from("retry"),
            ),
        },
        &mut parked,
        &tx,
        &transcript,
        &SubagentPool::default(),
        &mut change_notice_sent,
    );

    assert!(parked.is_empty());
    assert!(!change_notice_sent);
    match rx.try_recv().expect("rejection event") {
        SessionTransportEvent::Error(error) => {
            assert!(error.message.contains("history navigation is unavailable"));
        }
        other => panic!("unexpected event: {other:?}"),
    }
    assert!(rx.try_recv().is_err());
}

#[test]
fn active_turn_rename_records_the_title_without_parking() {
    let base_dir = std::env::temp_dir().join(format!(
        "letcode-engine-control-rename-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("time ok")
            .as_nanos()
    ));
    let transcript = Arc::new(StdMutex::new(
        crate::session::TranscriptRecorder::create(&base_dir).expect("create transcript"),
    ));
    let session_id = transcript
        .lock()
        .expect("recorder")
        .session_id()
        .to_string();
    let (tx, mut rx) = crate::session::runner::SessionTransportEventSender::channel();
    let mut parked = VecDeque::new();
    let mut change_notice_sent = false;

    handle_active_turn_command(
        SessionEngineCommand::RenameSession("Renamed mid-turn".into()),
        &mut parked,
        &tx,
        &transcript,
        &SubagentPool::default(),
        &mut change_notice_sent,
    );

    assert!(parked.is_empty());
    assert!(!change_notice_sent);
    assert!(matches!(
        rx.try_recv().expect("title event"),
        SessionTransportEvent::SessionTitleUpdated { session_id: id, title }
            if id == session_id && title == "Renamed mid-turn"
    ));
    assert!(rx.try_recv().is_err());

    let records = {
        let recorder = transcript.lock().expect("recorder");
        crate::event_store::read_records(recorder.path()).expect("read records")
    };
    assert!(matches!(
        records.last().map(|record| &record.event),
        Some(crate::event_store::TranscriptEvent::SessionTitle { title }) if title == "Renamed mid-turn"
    ));
}
