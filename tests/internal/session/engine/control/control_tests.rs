use super::*;
use std::time::Duration;

#[tokio::test]
async fn compaction_services_navigation_and_withdrawal_while_settings_wait() {
    let (control_tx, control_rx) = mpsc::unbounded_channel();
    control_tx
        .send(SessionEngineControl::Command(
            SessionEngineCommand::Request(SessionCommand::SetModel("next".into())),
        ))
        .expect("queue a setting change");
    control_tx
        .send(SessionEngineControl::Command(
            SessionEngineCommand::Request(SessionCommand::ViewChild {
                navigation: crate::session::ChildNavigation::Next,
                anchor_child_session_id: Some("child-1".into()),
            }),
        ))
        .expect("queue a child view request");
    let mut queue = CommandQueue::new(control_rx);

    control_tx
        .send(SessionEngineControl::Command(
            SessionEngineCommand::Request(SessionCommand::ViewParent),
        ))
        .unwrap();
    let pending = std::future::pending::<()>();
    tokio::pin!(pending);
    assert!(matches!(
        queue.next_compaction(pending.as_mut()).await,
        ManualCompactionOperation::Navigation(ManualCompactionNavigation::ViewChild {
            navigation: crate::session::ChildNavigation::Next,
            anchor_child_session_id: Some(anchor),
        }) if anchor == "child-1"
    ));
    assert!(matches!(
        queue.next_compaction(pending.as_mut()).await,
        ManualCompactionOperation::Navigation(ManualCompactionNavigation::ViewParent)
    ));
    let (reply, received) = tokio::sync::oneshot::channel();
    for command in [
        SessionEngineCommand::Request(SessionCommand::SubmitPrompt(
            crate::projection::user_content::UserMessageSubmission::new(
                "queued",
                "question".into(),
            ),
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
        queue.next_compaction(operation.as_mut()).await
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
            prompt: crate::projection::user_content::UserMessageSubmission::new(
                "retry",
                "question".into(),
            ),
        },
    ] {
        let (reply, response) = tokio::sync::oneshot::channel();
        queue.enqueue(SessionEngineCommand::with_receipt(command, Some(reply)));
        let ManualCompactionOperation::Rejected(command) =
            queue.next_compaction(operation.as_mut()).await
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
    queue.enqueue(SessionEngineCommand::DeleteCurrentSession);
    assert!(matches!(
        queue.next_compaction(operation.as_mut(),).await,
        ManualCompactionOperation::Rejected(SessionEngineCommand::DeleteCurrentSession)
    ));
    queue.enqueue(SessionEngineCommand::CancelManualCompaction);
    assert!(matches!(
        queue.next_compaction(operation.as_mut()).await,
        ManualCompactionOperation::Interrupted
    ));
    assert!(output.try_recv().is_err());
    assert!(matches!(
        queue.pending.pop_front(),
        Some(SessionEngineCommand::Request(SessionCommand::SetModel(model))) if model == "next"
    ));
    assert!(queue.is_empty());
}

fn peer_message(text: &str) -> SessionEngineCommand {
    let address = crate::tool::peer::PeerAddress {
        instance_id: "instance".into(),
        session_id: "session".into(),
        generation: 0,
    };
    SessionEngineCommand::PeerMessage(Arc::new(crate::session::peer::PeerMessage {
        from: address.clone(),
        to: address,
        message: text.into(),
    }))
}

#[tokio::test]
async fn interrupt_discards_only_peer_messages_before_its_fifo_boundary() {
    let (tx, rx) = mpsc::unbounded_channel();
    let mut queue = CommandQueue::new(rx);
    tx.send(SessionEngineControl::Interrupt).unwrap();
    assert!(matches!(
        queue.next_idle().await,
        Some(IdleSessionOperation::Interrupt)
    ));

    queue.enqueue(peer_message("deferred"));
    queue.parked.push_back(peer_message("parked"));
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
        queue.next_active(operation.as_mut(), None).await,
        ActiveSessionOperation::Interrupted
    ));
    queue.finish_turn();
    assert_eq!(queue.pending.len(), 1);
    assert!(matches!(
        queue.next_idle().await,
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
        queue.next_compaction(pending.as_mut()).await,
        ManualCompactionOperation::Interrupted
    ));
    assert_eq!(queue.pending.len(), 1);
    assert!(matches!(
        queue.next_idle().await,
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
        queue.next_active(operation.as_mut(), None).await,
        ActiveSessionOperation::Interrupted
    ));
    assert_eq!(queue.pending.len(), 1);
    assert!(matches!(
        queue.next_idle().await,
        Some(IdleSessionOperation::Command(SessionEngineCommand::PeerMessage(message)))
            if message.message == "after last stop"
    ));
    queue.enqueue(peer_message("idle queued"));
    tx.send(SessionEngineControl::Interrupt).unwrap();
    tx.send(SessionEngineControl::Command(peer_message(
        "after idle stop",
    )))
    .unwrap();
    assert!(matches!(
        queue.next_idle().await,
        Some(IdleSessionOperation::Interrupt)
    ));
    assert_eq!(queue.pending.len(), 1);
    assert!(matches!(
        queue.next_idle().await,
        Some(IdleSessionOperation::Command(SessionEngineCommand::PeerMessage(message)))
            if message.message == "after idle stop"
    ));
}

#[test]
fn discarding_peer_messages_keeps_local_prompts() {
    let (_tx, rx) = mpsc::unbounded_channel();
    let mut queue = CommandQueue::new(rx);
    queue.pending = VecDeque::from([
        peer_message("before"),
        SessionEngineCommand::Request(SessionCommand::SubmitPrompt(
            crate::projection::user_content::UserMessageSubmission::new(
                "local",
                crate::projection::user_content::UserMessageContent::from("local"),
            ),
        )),
        peer_message("after"),
    ]);

    queue.discard_peer_messages();

    assert_eq!(queue.pending.len(), 1);
    assert!(matches!(
        &queue.pending[0],
        SessionEngineCommand::Request(SessionCommand::SubmitPrompt(prompt)) if prompt.id == "local"
    ));
}

#[tokio::test]
async fn queued_inputs_keep_fifo_order_across_flush_and_local_cancellation() {
    let prompt = |id: &str| {
        SessionEngineCommand::Request(SessionCommand::SubmitPrompt(
            crate::projection::user_content::UserMessageSubmission::new(
                id,
                crate::projection::user_content::UserMessageContent::from(id),
            ),
        ))
    };
    let (tx, rx) = mpsc::unbounded_channel();
    let mut queue = CommandQueue::new(rx);
    queue.parked = VecDeque::from([
        prompt("first"),
        peer_message("second"),
        SessionEngineCommand::ConfigUpdate(crate::configuration::ConfigUpdate::Failed(
            "third".into(),
        )),
        prompt("cancel"),
    ]);
    queue.pending = VecDeque::from([peer_message("fourth"), prompt("fifth")]);
    queue.enqueue(SessionEngineCommand::from_session_command(
        SessionCommand::CancelQueuedPrompt("cancel".into()),
    ));
    queue.finish_turn();
    assert!(matches!(
        queue.next_idle().await,
        Some(IdleSessionOperation::Withdrawal(request, true)) if request.submission_id == "cancel"
    ));
    let labels: Vec<_> = queue
        .pending
        .drain(..)
        .filter_map(|command| match command {
            SessionEngineCommand::Request(SessionCommand::SubmitPrompt(prompt)) => Some(prompt.id),
            SessionEngineCommand::PeerMessage(message) => Some(message.message.clone()),
            SessionEngineCommand::ConfigUpdate(crate::configuration::ConfigUpdate::Failed(
                error,
            )) => Some(error),
            _ => None,
        })
        .collect();
    assert_eq!(labels, ["first", "second", "third", "fourth", "fifth"]);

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
        queue.next_idle().await,
        Some(IdleSessionOperation::Interrupt)
    ));
    let (events, mut output) = SessionTransportEventSender::channel();
    for _ in 0..2 {
        let Some(IdleSessionOperation::Withdrawal(request, removed)) = queue.next_idle().await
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
        queue.next_idle().await,
        Some(IdleSessionOperation::Command(SessionEngineCommand::Request(SessionCommand::SubmitPrompt(prompt))))
            if prompt.id == "second"
    ));
}

#[tokio::test(start_paused = true)]
async fn waiting_mcp_switch_keeps_shell_receipts_and_responds_to_stop() {
    let pool = SubagentPool::new();
    let (tx, rx) = mpsc::unbounded_channel();
    let mut queue = CommandQueue::new(rx);
    tx.send(SessionEngineControl::Command(
        SessionEngineCommand::Request(SessionCommand::ToggleMcpServer("docs".into())),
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
    })) = queue.next_ready(&pool, mcp::Phase::Discovering).await
    else {
        panic!("shell must start during discovery");
    };
    reply.send(Ok(())).unwrap();
    received.await.unwrap().unwrap();

    let child = pool.starting_reservation_for_test();
    let waiting = queue.next_ready(&pool, mcp::Phase::Ready);
    let interrupt = async {
        tokio::time::sleep(Duration::from_secs(4)).await;
        tx.send(SessionEngineControl::Interrupt).unwrap();
    };
    let (result, ()) = tokio::join!(waiting, interrupt);
    assert!(matches!(result, Some(IdleSessionOperation::Interrupt)));
    drop(child);
    let waiting = queue.next_ready(&pool, mcp::Phase::Discovering);
    let shutdown = async { tx.send(SessionEngineControl::Shutdown).unwrap() };
    let (result, ()) = tokio::join!(waiting, shutdown);
    assert!(result.is_none());
}

#[test]
fn active_turn_rejects_history_navigation_and_session_replacement_without_parking() {
    let (_controls, receiver) = mpsc::unbounded_channel();
    let mut queue = CommandQueue::new(receiver);
    let (events, mut output) = SessionTransportEventSender::channel();
    for command in [
        SessionEngineCommand::SubmitPromptFromHistory {
            target_entry_id: "entry-1".into(),
            reply: None,
            prompt: crate::projection::user_content::UserMessageSubmission::new(
                "retry",
                "retry".into(),
            ),
        },
        SessionEngineCommand::Request(SessionCommand::ShowHistoryTree),
    ] {
        queue.handle_active(command, &events);
        assert!(matches!(
            output.try_recv(),
            Ok(SessionTransportEvent::Error(error)) if error.message.contains("history navigation is unavailable")
        ));
    }
    queue.handle_active(SessionEngineCommand::Request(SessionCommand::Undo), &events);
    assert!(matches!(
        output.try_recv(),
        Ok(SessionTransportEvent::Notice(notice)) if notice.message == "history navigation is unavailable while a turn is active"
    ));
    for command in [
        SessionEngineCommand::Request(SessionCommand::NewSession),
        SessionEngineCommand::DeleteCurrentSession,
    ] {
        queue.handle_active(command, &events);
        assert!(
            matches!(output.try_recv(), Ok(SessionTransportEvent::Notice(notice)) if notice.message == "Turn still running")
        );
    }
    assert!(output.try_recv().is_err());
    assert!(queue.is_empty());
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
    rename_during_turn(&transcript, &tx, "Renamed mid-turn".into());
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

#[tokio::test]
async fn interruption_precedes_pending_runner_events() {
    let (control_tx, control_rx) = mpsc::unbounded_channel();
    let (runner_tx, mut runner_rx) = mpsc::unbounded_channel();
    let mut queue = CommandQueue::new(control_rx);
    let pending_operation = std::future::pending::<()>();
    tokio::pin!(pending_operation);

    runner_tx
        .send(SessionTransportEvent::Done)
        .expect("runner event sender remains open");
    assert!(matches!(
        queue
            .next_active(pending_operation.as_mut(), Some(&mut runner_rx),)
            .await,
        ActiveSessionOperation::RunnerEvent(SessionTransportEvent::Done)
    ));

    control_tx
        .send(SessionEngineControl::Interrupt)
        .expect("queue interrupt");
    runner_tx
        .send(SessionTransportEvent::AssistantDone { message_id: None })
        .expect("runner event sender remains open");
    assert!(matches!(
        queue
            .next_active(pending_operation.as_mut(), Some(&mut runner_rx),)
            .await,
        ActiveSessionOperation::Interrupted
    ));
    assert!(matches!(
        runner_rx.try_recv(),
        Ok(SessionTransportEvent::AssistantDone { .. })
    ));
}

#[tokio::test]
async fn completed_operation_forwards_queued_events_before_done() {
    let (_control_tx, control_rx) = mpsc::unbounded_channel();
    let (runner_tx, mut runner_rx) = mpsc::unbounded_channel();
    let (session_tx, mut session_rx) =
        crate::session::runner::SessionTransportEventSender::channel();
    let mut queue = CommandQueue::new(control_rx);
    let operation = async {
        runner_tx
            .send(SessionTransportEvent::AssistantDone { message_id: None })
            .expect("runner event receiver remains open");
        runner_tx
            .send(SessionTransportEvent::Error(ErrorEvent::new(
                "request failed",
            )))
            .expect("runner event receiver remains open");
        runner_tx
            .send(SessionTransportEvent::Done)
            .expect("runner event receiver remains open");
    };
    tokio::pin!(operation);

    assert!(matches!(
        queue
            .next_active(operation.as_mut(), Some(&mut runner_rx),)
            .await,
        ActiveSessionOperation::Completed(())
    ));
    forward_queued_runner_events(&mut runner_rx, &session_tx);
    session_tx
        .send(SessionTransportEvent::Done)
        .expect("session event receiver remains open");

    assert!(matches!(
        session_rx.try_recv(),
        Ok(SessionTransportEvent::AssistantDone { .. })
    ));
    assert!(matches!(
        session_rx.try_recv(),
        Ok(SessionTransportEvent::Error(_))
    ));
    assert!(matches!(
        session_rx.try_recv(),
        Ok(SessionTransportEvent::Done)
    ));
    assert!(session_rx.try_recv().is_err());
}

#[tokio::test]
async fn manual_compaction_services_child_navigation_while_waiting() {
    let (control_tx, control_rx) = mpsc::unbounded_channel();
    let mut queue = CommandQueue::new(control_rx);
    let pending_operation = std::future::pending::<()>();
    tokio::pin!(pending_operation);

    tokio::spawn(async move {
        tokio::task::yield_now().await;
        let _ = control_tx.send(SessionEngineControl::Command(
            SessionEngineCommand::Request(SessionCommand::ViewParent),
        ));
        // Keep the channel open for the duration of the select.
        std::future::pending::<()>().await;
    });

    let operation = queue.next_compaction(pending_operation.as_mut()).await;

    assert!(matches!(
        operation,
        ManualCompactionOperation::Navigation(ManualCompactionNavigation::ViewParent)
    ));
}

#[tokio::test]
async fn active_settings_and_inputs_keep_their_order_across_turns() {
    use crate::agent::request_builder::ModelReasoningEffort;
    use crate::projection::user_content::UserMessageSubmission;
    use crate::session::permission::PermissionMode;
    let (tx, rx) = mpsc::unbounded_channel();
    let mut queue = CommandQueue::new(rx);
    let (events, mut output) = SessionTransportEventSender::channel();
    let expert = |model: &str| SessionCommand::SetExpertAllowedModels {
        agent_name: "explorer".into(),
        model_ids: vec![model.into()],
        fallback_to_main: None,
        follow_main: None,
    };
    let order = [
        SessionCommand::SetModel("first".into()),
        SessionCommand::SetReasoningEffort(ModelReasoningEffort::Low),
        SessionCommand::ToggleFastMode,
        SessionCommand::ToggleFastMode,
        SessionCommand::SetReasoningEffort(ModelReasoningEffort::High),
        SessionCommand::SubmitPrompt(UserMessageSubmission::new("prompt", "prompt".into())),
        SessionCommand::SetModel("last".into()),
        expert("first"),
        expert("last"),
        SessionCommand::ToggleMcpServer("docs".into()),
        SessionCommand::ToggleMcpServer("docs".into()),
    ];
    for command in &order {
        tx.send(SessionEngineControl::Command(
            SessionEngineCommand::from_session_command(command.clone()),
        ))
        .unwrap();
    }
    let operation = std::future::ready(());
    tokio::pin!(operation);
    while let ActiveSessionOperation::Command(command) =
        queue.next_active(operation.as_mut(), None).await
    {
        queue.handle_active(command, &events);
    }
    assert!(queue.input_waiting());
    let later = SessionCommand::SetPermissionMode(PermissionMode::Auto);
    queue.enqueue(SessionEngineCommand::from_session_command(later.clone()));
    queue.finish_turn();
    assert!(matches!(
        output.try_recv(), Ok(SessionTransportEvent::Notice(notice))
            if notice.message == "Change queued for after the current turn"
    ));
    assert!(output.try_recv().is_err());
    for expected in order.into_iter().chain([later]) {
        let Some(IdleSessionOperation::Command(command)) = queue.next_idle().await else {
            panic!("expected queued command");
        };
        let SessionEngineCommand::Request(actual) = command else {
            panic!("expected a session request");
        };
        if let SessionCommand::SubmitPrompt(prompt) = &actual {
            assert_eq!(prompt.id, "prompt");
        }
        assert_eq!(actual, expected);
    }
    assert!(queue.is_empty());
}

#[tokio::test]
async fn background_completion_leaves_the_queued_setting_notice_available() {
    let (tx, rx) = mpsc::unbounded_channel();
    let mut queue = CommandQueue::new(rx);
    let (events, mut output) = SessionTransportEventSender::channel();
    tx.send(SessionEngineControl::Command(
        SessionEngineCommand::BackgroundSubagentCompleted {
            generation: None,
            launch_revision: 0,
            parent_session_id: "parent".into(),
            result: Err("failed".into()),
        },
    ))
    .unwrap();
    let operation = std::future::pending::<()>();
    tokio::pin!(operation);
    assert!(matches!(
        queue.next_active(operation.as_mut(), None).await,
        ActiveSessionOperation::Command(SessionEngineCommand::BackgroundSubagentCompleted { .. })
    ));
    queue.handle_active(
        SessionEngineCommand::Request(SessionCommand::ToggleFastMode),
        &events,
    );
    assert!(matches!(
        output.try_recv(), Ok(SessionTransportEvent::Notice(notice))
            if notice.message == "Change queued for after the current turn"
    ));
}

#[tokio::test]
async fn shutdown_and_disconnect_precede_queued_commands_and_interrupts() {
    for interrupt in [false, true] {
        for disconnect in [false, true] {
            let setup = || {
                let (tx, rx) = mpsc::unbounded_channel();
                let mut queue = CommandQueue::new(rx);
                queue.enqueue(SessionEngineCommand::Request(SessionCommand::SetModel(
                    "later".into(),
                )));
                if interrupt {
                    tx.send(SessionEngineControl::Interrupt).unwrap();
                }
                if disconnect {
                    drop(tx);
                    (None, queue)
                } else {
                    tx.send(SessionEngineControl::Shutdown).unwrap();
                    (Some(tx), queue)
                }
            };
            let operation = std::future::ready(());
            tokio::pin!(operation);
            let (_sender, mut queue) = setup();
            assert!(matches!(
                queue.next_active(operation.as_mut(), None).await,
                ActiveSessionOperation::Shutdown
            ));
            let (_sender, mut queue) = setup();
            assert!(matches!(
                queue.next_compaction(operation.as_mut()).await,
                ManualCompactionOperation::Shutdown
            ));
            let (_sender, mut queue) = setup();
            assert!(queue.next_idle().await.is_none());
        }
    }
}
