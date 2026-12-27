use super::*;
use crate::frontend::tui::{AppPhase, TuiState, map_key_event};
use crate::session::{SessionEngine, TurnOutcome, engine::SessionEngineControl};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

fn runtime() -> TuiRuntime {
    let (_tx, rx) = tokio::sync::mpsc::unbounded_channel();
    TuiRuntime::new(
        crate::session::SessionManager::default(),
        TuiState::default(),
        rx,
        vec![],
        Vec::new(),
        std::env::temp_dir(),
    )
}

#[test]
fn idle_compact_reaches_engine_and_returns_to_completed() {
    for phase in [AppPhase::Idle, AppPhase::Completed] {
        let mut runtime = runtime();
        runtime.state.phase = phase;
        runtime.state_mut().set_input("/compact");
        let command = runtime
            .handle_input_action(crate::frontend::tui::InputAction::Submit)
            .unwrap()
            .expect("idle compact produces a command");
        let (mut engine, ingress, _egress) = SessionEngine::new();

        dispatch_command(&mut runtime, command, &ingress, true);

        assert!(matches!(
            engine.try_recv_control(),
            Ok(SessionEngineControl::Command(
                crate::session::engine::SessionEngineCommand::Request(
                    crate::session::SessionCommand::Compact
                )
            ))
        ));
        assert!(runtime.session_turn_active);
        assert_eq!(runtime.state.phase, AppPhase::Running);
        assert_eq!(
            runtime.state.toast().map(|toast| toast.message.clone()),
            Some(runtime.state.t("runtime.compacting_context")),
        );

        runtime.apply_session_transport_event(SessionTransportEvent::CompactionStarted);
        runtime.apply_session_transport_event(SessionTransportEvent::CompactionNoProgress {
            blockers: Vec::new(),
        });
        runtime.apply_session_transport_event(SessionTransportEvent::TurnFinished {
            outcome: TurnOutcome::Completed,
        });
        assert!(!runtime.engine_turn_is_active());
        assert_eq!(runtime.state.phase, AppPhase::Completed);
    }
}

#[test]
fn idle_at_prefixed_prompt_reaches_engine_as_text() {
    let mut runtime = runtime();
    runtime
        .state_mut()
        .set_input("@explorer inspect the workspace");
    let command = runtime
        .handle_input_action(crate::frontend::tui::InputAction::Submit)
        .unwrap()
        .expect("idle prompt produces a command");
    let (mut engine, ingress, _egress) = SessionEngine::new();

    dispatch_command(&mut runtime, command, &ingress, true);

    assert!(matches!(
        engine.try_recv_control(),
        Ok(SessionEngineControl::Command(
            crate::session::engine::SessionEngineCommand::Request(crate::session::SessionCommand::SubmitPrompt(prompt))
        )) if prompt.content.text == "@explorer inspect the workspace"
    ));
    assert!(runtime.session_turn_active);
    assert_eq!(runtime.state.phase, AppPhase::Running);
    assert_eq!(
        runtime
            .state
            .timeline
            .items()
            .iter()
            .filter(|item| matches!(item, crate::frontend::tui::TimelineItem::User(_)))
            .count(),
        1
    );
}

#[test]
fn compact_rejects_active_turn_without_ending_it() {
    let mut runtime = runtime();
    runtime.session_turn_active = true;
    runtime.state.phase = AppPhase::Running;
    runtime.state_mut().set_input("/compact");
    assert!(
        runtime
            .handle_input_action(crate::frontend::tui::InputAction::Submit)
            .unwrap()
            .is_none()
    );
    assert_eq!(runtime.state.input_buffer, "/compact");
    let (mut engine, ingress, _egress) = SessionEngine::new();
    let command = crate::session::SessionCommand::Compact;
    dispatch_command(&mut runtime, command, &ingress, true);
    assert!(matches!(
        engine.try_recv_control(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty)
    ));
    assert!(runtime.session_turn_active);
    assert_eq!(runtime.state.phase, AppPhase::Running);
    assert_eq!(
        runtime.state.toast().map(|toast| toast.message.clone()),
        Some(runtime.state.t("runtime.turn_running"))
    );
}

#[test]
fn failed_compact_dispatch_does_not_leave_running_state() {
    let mut runtime = runtime();
    runtime.state_mut().set_input("/compact");
    let command = runtime
        .handle_input_action(crate::frontend::tui::InputAction::Submit)
        .unwrap()
        .unwrap();
    let (engine, ingress, _egress) = SessionEngine::new();
    drop(engine);

    dispatch_command(&mut runtime, command, &ingress, true);

    assert!(!runtime.engine_turn_is_active());
    assert_eq!(runtime.state.phase, AppPhase::Error);
}

#[test]
fn failed_resume_dispatch_clears_pending_state() {
    let mut runtime = runtime();
    runtime.state_mut().set_input("/resume session-1");
    let command = runtime
        .handle_input_action(crate::frontend::tui::InputAction::Submit)
        .expect("resume command succeeds")
        .expect("resume command is dispatched");
    assert!(runtime.session_resume_pending);

    let (engine, ingress, _egress) = SessionEngine::new();
    drop(engine);
    dispatch_command(&mut runtime, command, &ingress, true);

    assert!(!runtime.session_resume_pending);
    assert_eq!(runtime.state().phase, AppPhase::Error);
}

#[tokio::test]
async fn running_destructive_command_is_rejected_before_engine_ingress() {
    let mut runtime = runtime();
    runtime.session_turn_active = true;
    runtime.state.phase = AppPhase::Running;
    let (mut engine, ingress, _egress) = SessionEngine::new();

    dispatch_command(
        &mut runtime,
        crate::session::SessionCommand::NewSession,
        &ingress,
        true,
    );

    assert!(matches!(
        engine.try_recv_control(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty)
    ));
    let expected = runtime.state().t("runtime.turn_running");
    assert_eq!(
        runtime.state().toast().map(|toast| toast.message.as_str()),
        Some(expected.as_str())
    );
}

#[test]
fn input_waiting_for_a_setting_can_be_cancelled_before_a_turn_starts() {
    let mut runtime = runtime();
    let (mut engine, ingress, published) = SessionEngine::new_published("parent");
    let mut events = ingress.handle().subscribe().unwrap().events;
    dispatch_command(
        &mut runtime,
        SessionCommand::ToggleMcpServer("docs".into()),
        &ingress,
        true,
    );
    runtime.state_mut().set_input("next");
    let command = runtime
        .handle_input_action(crate::frontend::tui::InputAction::Submit)
        .unwrap()
        .unwrap();
    let SessionCommand::SubmitPrompt(prompt) = &command else {
        panic!("prompt")
    };
    let id = prompt.id.clone();
    dispatch_command(&mut runtime, command, &ingress, true);
    assert!(!runtime.session_turn_active);
    assert!(
        matches!(runtime.state().timeline.items(), [crate::frontend::tui::TimelineItem::User(message)] if message.queued)
    );
    runtime.apply_session_transport_event(events.try_recv().unwrap());
    runtime.apply_session_transport_event(events.try_recv().unwrap());
    assert!(
        runtime
            .state()
            .pending_queue
            .ends_with("/mcp docs → “next”")
    );

    let cancel = runtime
        .handle_input_action(crate::frontend::tui::InputAction::RemoveLastQueuedPrompt)
        .unwrap()
        .unwrap();
    assert_eq!(cancel, SessionCommand::CancelQueuedPrompt(id.clone()));
    dispatch_command(&mut runtime, cancel, &ingress, true);
    for _ in 0..2 {
        engine.try_recv_control().unwrap();
    }
    assert!(
        matches!(engine.try_recv_control(), Ok(SessionEngineControl::Command(crate::session::engine::SessionEngineCommand::CancelQueuedPrompt(cancelled))) if cancelled.submission_id == id && cancelled.reply.is_none())
    );
    published
        .send(SessionTransportEvent::PromptCancelled { submission_id: id })
        .unwrap();
    runtime.apply_session_transport_event(events.try_recv().unwrap());
    runtime.apply_session_transport_event(events.try_recv().unwrap());
    assert!(runtime.state().pending_queue.ends_with("/mcp docs"));
    assert!(runtime.state().timeline.items().is_empty());
    assert!(runtime.queued_prompts.is_empty());
}

#[test]
fn failed_setting_dispatch_does_not_project_pending_value() {
    let mut runtime = runtime();
    runtime.session_turn_active = true;
    runtime.state.phase = AppPhase::Running;
    let (engine, ingress, _egress) = SessionEngine::new();
    drop(engine);

    dispatch_command(
        &mut runtime,
        crate::session::SessionCommand::SetPermissionMode(
            crate::session::permission::PermissionMode::Safe,
        ),
        &ingress,
        true,
    );

    assert!(runtime.state().pending_queue.is_empty());
    assert_eq!(runtime.state().phase, AppPhase::Error);
}

#[test]
fn idle_prompt_dispatch_shows_message_without_queue_marker() {
    let mut runtime = runtime();
    runtime.state_mut().set_input("same");
    let command = runtime
        .handle_input_action(crate::frontend::tui::InputAction::Submit)
        .expect("submit succeeds")
        .expect("prompt command");
    let SessionCommand::SubmitPrompt(prompt) = &command else {
        panic!("expected prompt command");
    };
    let submission_id = prompt.id.clone();
    let (mut engine, ingress, _egress) = SessionEngine::new();

    dispatch_command(&mut runtime, command, &ingress, true);

    assert!(matches!(
        engine.try_recv_control(),
        Ok(SessionEngineControl::Command(
            crate::session::engine::SessionEngineCommand::Request(crate::session::SessionCommand::SubmitPrompt(submitted))
        )) if submitted.id == submission_id
    ));
    assert!(runtime.queued_prompts.is_empty());
    assert!(matches!(
        runtime.state().timeline.items(),
        [crate::frontend::tui::TimelineItem::User(message)] if !message.queued
    ));
    runtime.apply_session_transport_event(SessionTransportEvent::QueuedPromptAccepted {
        prompt: crate::projection::user_content::UserMessageSubmission::new(
            submission_id.clone(),
            "same".into(),
        ),
    });
    assert!(matches!(
        runtime.state().timeline.items(),
        [crate::frontend::tui::TimelineItem::User(message)] if !message.queued
    ));
    assert_eq!(
        runtime
            .state()
            .timeline
            .items()
            .iter()
            .filter(|item| matches!(
                item,
                crate::frontend::tui::TimelineItem::User(message)
                    if message.submission_id.as_deref() == Some(submission_id.as_str())
            ))
            .count(),
        1
    );
}

#[test]
fn matching_user_message_event_does_not_duplicate_local_echo() {
    let mut runtime = runtime();
    runtime.apply_session_transport_event(SessionTransportEvent::TurnFinished {
        outcome: TurnOutcome::Interrupted,
    });
    runtime.state_mut().set_input("same");
    let command = runtime
        .handle_input_action(crate::frontend::tui::InputAction::Submit)
        .expect("submit succeeds")
        .expect("prompt command");
    let SessionCommand::SubmitPrompt(prompt) = &command else {
        panic!("expected prompt command");
    };
    let submitted_prompt = prompt.clone();
    let (mut engine, ingress, _egress) = SessionEngine::new();
    dispatch_command(&mut runtime, command, &ingress, true);
    let _ = engine.try_recv_control();

    runtime.apply_session_transport_event(SessionTransportEvent::UserMessage(
        crate::session::UserMessageEvent::from_submission(submitted_prompt.clone()),
    ));

    assert_eq!(
        runtime
            .state()
            .timeline
            .items()
            .iter()
            .filter(|item| matches!(
                item,
                crate::frontend::tui::TimelineItem::User(message)
                    if message.submission_id.as_deref() == Some(submitted_prompt.id.as_str())
            ))
            .count(),
        1
    );
    runtime.apply_session_transport_event(SessionTransportEvent::ToolPending(
        crate::session::ToolPendingEvent::new("read-1", "fs__read"),
    ));
    assert!(
        runtime
            .state()
            .timeline
            .items()
            .iter()
            .any(|item| { matches!(item, crate::frontend::tui::TimelineItem::Tool(_)) })
    );
}

#[test]
fn different_submission_id_with_same_text_remains_visible() {
    let mut runtime = runtime();
    runtime.state_mut().set_input("same");
    let command = runtime
        .handle_input_action(crate::frontend::tui::InputAction::Submit)
        .expect("submit succeeds")
        .expect("prompt command");
    let (mut engine, ingress, _egress) = SessionEngine::new();
    dispatch_command(&mut runtime, command, &ingress, true);
    let _ = engine.try_recv_control();

    runtime.apply_session_transport_event(SessionTransportEvent::UserMessage(
        crate::session::UserMessageEvent::new("same"),
    ));

    assert_eq!(
        runtime
            .state()
            .timeline
            .items()
            .iter()
            .filter(|item| matches!(
                item,
                crate::frontend::tui::TimelineItem::User(message) if message.text == "same"
            ))
            .count(),
        2
    );
}

#[test]
fn failed_queued_prompt_dispatch_clears_preview() {
    let mut runtime = runtime();
    runtime.session_turn_active = true;
    runtime.state.phase = AppPhase::Running;
    runtime.state_mut().set_input("queued prompt");
    let command = runtime
        .handle_input_action(crate::frontend::tui::InputAction::Submit)
        .expect("queue prompt succeeds")
        .expect("queued command");
    let (engine, ingress, _egress) = SessionEngine::new();
    drop(engine);
    runtime.state_mut().add_composer_skill("keep".into());
    let draft = runtime.state().composer_content();

    dispatch_command(&mut runtime, command, &ingress, true);

    assert_eq!(runtime.state().composer_content(), draft);
    runtime
        .handle_input_action(crate::frontend::tui::InputAction::HistoryPrev)
        .unwrap();
    assert_eq!(runtime.state().input_buffer, "queued prompt");
    assert!(runtime.queued_prompts.is_empty());
    assert!(!runtime.engine_turn_is_active());
}

#[test]
fn failed_prompt_dispatch_does_not_create_local_echo() {
    let mut runtime = runtime();
    runtime.state_mut().set_input("same ");
    runtime.state_mut().add_composer_skill("review".into());
    let draft = runtime.state().composer_content();
    let command = runtime
        .handle_input_action(crate::frontend::tui::InputAction::Submit)
        .expect("submit succeeds")
        .expect("prompt command");
    let (engine, ingress, _egress) = SessionEngine::new();
    drop(engine);

    dispatch_command(&mut runtime, command, &ingress, true);

    assert_eq!(runtime.state().composer_content(), draft);
    runtime
        .handle_input_action(crate::frontend::tui::InputAction::Undo)
        .unwrap();
    assert_eq!(runtime.state().input_buffer, "same ");
    assert!(
        !runtime
            .state()
            .timeline
            .items()
            .iter()
            .any(|item| matches!(item, crate::frontend::tui::TimelineItem::User(_)))
    );
}

#[test]
fn commands_stay_bound_to_the_displayed_instance_after_reopening_the_same_history() {
    let mut runtime = runtime();
    let manager = runtime.manager.clone();
    let open = || {
        SessionEngine::new_published_in(
            manager.clone(),
            crate::session::SessionEngineProjection {
                session_id: "session".into(),
                ..Default::default()
            },
        )
    };
    let (_first, original, _) = open();
    runtime.select_session_draft("session");
    original.shutdown().unwrap();
    let (mut next, ingress, _) = open();
    runtime.state_mut().set_input("keep here");
    let prompt = runtime
        .handle_input_action(crate::frontend::tui::InputAction::Submit)
        .unwrap()
        .unwrap();
    for command in [
        prompt,
        SessionCommand::Interrupt,
        SessionCommand::SetPermissionMode(crate::session::permission::PermissionMode::Safe),
    ] {
        dispatch_command(&mut runtime, command, &ingress, true);
    }
    assert!(matches!(
        next.try_recv_control(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty)
    ));
    assert!(runtime.state().input_buffer.is_empty());
    runtime
        .handle_input_action(crate::frontend::tui::InputAction::HistoryPrev)
        .unwrap();
    assert_eq!(runtime.state().input_buffer, "keep here");
}

#[tokio::test]
async fn double_escape_dispatches_frontend_neutral_interrupt() {
    let mut runtime = runtime();
    runtime.session_turn_active = true;
    runtime.state.phase = AppPhase::Error;
    let (mut engine, ingress, _egress) = SessionEngine::new();
    let escape = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);

    let first = runtime
        .handle_input_action(map_key_event(runtime.state(), escape))
        .expect("first Esc is accepted");
    assert_eq!(first, None);
    let second = runtime
        .handle_input_action(map_key_event(runtime.state(), escape))
        .expect("second Esc is accepted")
        .expect("second Esc requests interruption");

    dispatch_command(&mut runtime, second, &ingress, true);
    assert!(matches!(
        engine.recv_control().await,
        Some(SessionEngineControl::Interrupt)
    ));
}
