use super::*;
use crate::frontend::tui::paint_test;
use crate::session::engine::{SessionEngineCommand, SessionEngineControl};
use crate::session::{
    PermissionRequestEvent, PermissionResponse, SessionManager, SessionTransportEvent, TurnOutcome,
};
use crossterm::event::MouseEvent;
use ratatui::{Terminal, backend::TestBackend};
use tokio::sync::{mpsc, oneshot};

struct Pair {
    main: TuiRuntime,
    ingress: SessionEngineIngress,
    left: mpsc::UnboundedReceiver<SessionEngineControl>,
    right: mpsc::UnboundedReceiver<SessionEngineControl>,
}

impl Pair {
    fn new() -> Self {
        let (mut engine, left, _) = SessionEngine::new_managed(
            SessionManager::default(),
            SessionEngineProjection {
                session_id: "left".into(),
                ..Default::default()
            },
        );
        let ingress = engine.take_ingress();
        let mut state = TuiState::default();
        state.session_id = Some("left".into());
        let mut main = TuiRuntime::new(
            ingress.manager().clone(),
            state,
            engine.take_event_egress().into_receiver(),
            vec![],
            vec![],
            std::env::temp_dir(),
        );
        main.state.last_terminal_width = 150;
        main.state.set_sidebar_preference(true, false);
        main.state.set_input("/btw first  question\nwith details");
        main.apply_session_transport_event(SessionTransportEvent::TurnStarted);
        process_terminal_event(&mut main, key(KeyCode::Enter), &ingress).unwrap();
        let projection = SessionEngineProjection {
            session_id: "right".into(),
            ..Default::default()
        };
        let (engine, right, _) =
            SessionEngine::new_managed(SessionManager::default(), projection.clone());
        let Backend::Opening { job, .. } = &mut main.side.pane.as_mut().unwrap().backend else {
            panic!()
        };
        *job = JoinSet::new();
        job.spawn(async move { Ok((engine, projection)) });
        Self {
            main,
            ingress,
            left,
            right,
        }
    }

    async fn ready() -> Self {
        let mut pair = Self::new();
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            while matches!(
                pair.main.side.pane.as_ref().unwrap().backend,
                Backend::Opening { .. }
            ) {
                tokio::task::yield_now().await;
                pair.main.poll_side();
            }
        })
        .await
        .unwrap();
        assert!(pair.left.try_recv().is_err());
        assert!(
            matches!(pair.right.try_recv().unwrap(), SessionEngineControl::Command(SessionEngineCommand::Request(SessionCommand::SubmitPrompt(prompt))) if prompt.text()=="first  question\nwith details")
        );
        assert!(pair.main.submitted_prompts().is_empty());
        assert!(pair.main.engine_turn_is_active());
        pair
    }

    fn send(&mut self, event: Event) {
        process_terminal_event(&mut self.main, event, &self.ingress).unwrap();
    }

    fn chord(&mut self, code: KeyCode) {
        self.send(Event::Key(KeyEvent::new(
            KeyCode::Char('x'),
            KeyModifiers::CONTROL,
        )));
        self.send(key(code));
    }

    fn pane(&mut self) -> &mut Pane {
        self.main.side.pane.as_deref_mut().unwrap()
    }

    fn paint(&mut self, width: u16) {
        let mut terminal = Terminal::new(TestBackend::new(width, 26)).unwrap();
        let start = Instant::now();
        for step in 0..4 {
            self.paint_at(
                &mut terminal,
                start + crate::frontend::tui::skin::panel::DURATION * step,
            );
        }
    }

    fn paint_at(&mut self, terminal: &mut Terminal<TestBackend>, now: Instant) {
        terminal
            .draw(paint_test(|paint| {
                if self.main.side.is_open() || self.main.side.outgoing.is_some() {
                    self.main
                        .side
                        .paint(paint, &mut self.main.state, false, now);
                } else {
                    render::paint_at(paint, &mut self.main.state, now);
                }
            }))
            .unwrap();
    }
}

fn key(code: KeyCode) -> Event {
    Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
}

#[tokio::test]
async fn focus_and_statistics_preserve_both_composers_and_route_approvals() {
    let mut pair = Pair::ready().await;
    pair.paint(150);
    pair.send(Event::Paste("side draft".into()));
    pair.chord(KeyCode::Char('b'));
    pair.paint(150);
    assert!(pair.pane().stats);
    assert!(pair.main.state.sidebar_hidden);
    pair.send(Event::Paste("main draft".into()));
    pair.chord(KeyCode::Char('b'));
    assert!(pair.pane().focused && !pair.pane().stats);
    pair.paint(150);
    pair.send(Event::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 7,
        row: 1,
        modifiers: KeyModifiers::NONE,
    }));
    assert!(!pair.pane().focused);
    pair.chord(KeyCode::Right);
    pair.paint(65);
    assert_eq!(pair.pane().runtime.state.input_buffer, "side draft");
    assert_eq!(pair.main.state.input_buffer, "main draft");
    let request = |rt: &mut TuiRuntime| {
        let (tx, rx) = oneshot::channel();
        let id = rt.manager.test_permission(tx, false);
        rt.apply_session_transport_event(SessionTransportEvent::PermissionRequested {
            id,
            event: PermissionRequestEvent::new("call", "fs__write", "test"),
        });
        rx
    };
    let mut left = request(&mut pair.main);
    let mut right = request(&mut pair.pane().runtime);
    pair.chord(KeyCode::Left);
    pair.send(key(KeyCode::Char('n')));
    assert_eq!(left.try_recv().unwrap(), PermissionResponse::Deny);
    assert!(right.try_recv().is_err());
    pair.chord(KeyCode::Right);
    pair.send(key(KeyCode::Char('y')));
    assert_eq!(right.try_recv().unwrap(), PermissionResponse::AllowOnce);
    pair.main.side.shutdown().await;
}

#[tokio::test]
async fn escape_dismisses_a_popup_then_interrupts_only_the_side_and_confirms_unsent_text() {
    let mut pair = Pair::ready().await;
    pair.send(Event::Paste("/help".into()));
    pair.send(key(KeyCode::Enter));
    assert!(pair.pane().runtime.state.dialog_is_open());
    pair.send(key(KeyCode::Esc));
    assert!(!pair.pane().runtime.state.dialog_is_open() && pair.right.try_recv().is_err());
    pair.send(key(KeyCode::Esc));
    assert!(matches!(
        pair.right.try_recv(),
        Ok(SessionEngineControl::Interrupt)
    ));
    assert!(pair.left.try_recv().is_err());
    pair.pane()
        .runtime
        .apply_session_transport_event(SessionTransportEvent::TurnFinished {
            outcome: TurnOutcome::Interrupted,
        });
    pair.send(Event::Paste("unsent".into()));
    pair.send(key(KeyCode::Esc));
    assert_eq!(pair.pane().runtime.state.input_buffer, "unsent");
    pair.send(key(KeyCode::Esc));
    assert!(!pair.main.side.is_open());
    assert!(pair.main.engine_turn_is_active());
    pair.main.side.shutdown().await;
}

#[tokio::test]
async fn side_toggle_restores_a_covered_conversation_and_confirms_stopping_work() {
    let mut pair = Pair::ready().await;
    pair.chord(KeyCode::Char('b'));
    pair.chord(KeyCode::Char('w'));
    assert!(!pair.pane().stats && pair.pane().focused);
    pair.chord(KeyCode::Left);
    pair.chord(KeyCode::Down);
    pair.main.state.set_input("/child list");
    pair.send(key(KeyCode::Enter));
    assert!(!pair.main.state.dialog_is_open());
    assert!(pair.left.try_recv().is_err());
    pair.chord(KeyCode::Char('w'));
    assert!(pair.pane().focused);
    pair.chord(KeyCode::Char('w'));
    assert!(!pair.main.side.is_open());
    assert!(pair.main.state.sidebar_hidden);
    pair.main.side.shutdown().await;
}

#[tokio::test]
async fn long_pasted_questions_are_local_even_during_a_main_turn() {
    for (prefix, paste) in [("", "/btw one\ntwo\nthree"), ("/side ", "one\ntwo\nthree")] {
        let mut pair = Pair::new();
        pair.main.side.shutdown().await;
        pair.main.state.set_input(prefix);
        pair.send(Event::Paste(paste.into()));
        pair.send(key(KeyCode::Enter));
        assert!(
            matches!(&pair.pane().backend, Backend::Opening {question, ..} if question == "one\ntwo\nthree")
        );
        assert!(pair.left.try_recv().is_err());
        assert!(pair.main.submitted_prompts().is_empty());
        pair.main.side.shutdown().await;
    }
}

#[tokio::test]
async fn a_chord_cannot_answer_an_approval_or_move_focus_to_unavailable_stats() {
    use crate::frontend::tui::{SelectionAnchor, TextSelection};
    let mut pair = Pair::ready().await;
    pair.paint(72);
    pair.send(Event::Key(KeyEvent::new(
        KeyCode::Char('x'),
        KeyModifiers::CONTROL,
    )));
    let (tx, mut rx) = oneshot::channel();
    let id = pair.pane().runtime.manager.test_permission(tx, true);
    let mut event = PermissionRequestEvent::new("call", "fs__write", "test");
    event.can_allow_always = true;
    pair.pane()
        .runtime
        .apply_session_transport_event(SessionTransportEvent::PermissionRequested { id, event });
    pair.send(key(KeyCode::Char('a')));
    assert!(rx.try_recv().is_err());
    pair.chord(KeyCode::Char('b'));
    assert!(!pair.pane().stats && pair.pane().focused);
    let anchor = |char_offset| SelectionAnchor {
        item_index: 0,
        rendered_line_offset: 0,
        char_offset,
    };
    pair.pane().runtime.state.text_selection = Some(TextSelection {
        start: anchor(0),
        end: anchor(1),
    });
    pair.send(key(KeyCode::Esc));
    assert!(pair.pane().runtime.state.text_selection.is_none());
    assert!(pair.right.try_recv().is_err());
    pair.send(key(KeyCode::Char('n')));
    assert_eq!(rx.try_recv().unwrap(), PermissionResponse::Deny);
    pair.main.side.shutdown().await;
}

#[tokio::test]
async fn startup_error_keeps_the_question_and_both_drafts_available() {
    let mut pair = Pair::new();
    pair.chord(KeyCode::Char('p'));
    assert!(!pair.pane().runtime.state.dialog_is_open());
    pair.send(Event::Paste("side draft".into()));
    pair.chord(KeyCode::Left);
    pair.send(Event::Paste("left draft".into()));
    let Backend::Opening { job, .. } = &mut pair.pane().backend else {
        panic!()
    };
    *job = JoinSet::new();
    job.spawn(async { anyhow::bail!("fixture") });
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        while !matches!(pair.pane().backend, Backend::Failed) {
            tokio::task::yield_now().await;
            pair.main.poll_side();
        }
    })
    .await
    .unwrap();
    assert_eq!(pair.main.state.input_buffer, "left draft");
    assert_eq!(pair.pane().runtime.state.input_buffer, "side draft");
    assert!(pair.pane().runtime.state.timeline.items().iter().any(|item| matches!(item, crate::frontend::tui::TimelineItem::User(message) if message.text.starts_with("first  question"))));
    pair.main.side.shutdown().await;
}

#[tokio::test]
async fn main_approval_stays_pending_while_opening_a_side_conversation() {
    let mut pair = Pair::new();
    pair.main.side.shutdown().await;
    let (tx, mut rx) = oneshot::channel();
    let id = pair.main.manager.test_permission(tx, true);
    let mut event = PermissionRequestEvent::new("call", "fs__write", "test");
    event.can_allow_always = true;
    pair.main
        .apply_session_transport_event(SessionTransportEvent::PermissionRequested { id, event });
    pair.chord(KeyCode::Char('w'));
    assert!(pair.pane().focused);
    assert!(rx.try_recv().is_err());
    assert!(pair.main.state.pending_permission.is_some());
    pair.main.side.shutdown().await;
}

#[tokio::test]
async fn empty_side_fits_the_wordmark_and_keeps_the_editor_at_the_bottom() {
    let mut pair = Pair::new();
    pair.paint(161);
    let state = &pair.pane().runtime.state;
    assert!(state.timeline.items().is_empty());
    assert_eq!(state.last_terminal_width, 38);
    let (_, y) = state.composer_cursor_position.unwrap();
    assert!((20..25).contains(&y), "input at {y} on a 26-row terminal");
    pair.paint(72);
    let narrow = &pair.pane().runtime.state;
    assert_eq!(narrow.last_terminal_width, 72);
    assert_eq!(narrow.composer_cursor_position.unwrap().1, y);
    pair.main.side.shutdown().await;
}

#[tokio::test]
async fn swapping_panels_finishes_the_outgoing_slide_before_opening_the_other() {
    use std::time::Duration;
    let mut pair = Pair::ready().await;
    let mut terminal = Terminal::new(TestBackend::new(161, 26)).unwrap();
    let start = Instant::now();
    pair.main.state.set_sidebar_preference(false, true);
    terminal
        .draw(paint_test(|frame| {
            render::paint_at(frame, &mut pair.main.state, start)
        }))
        .unwrap();
    let mut widths = |pair: &mut Pair, ms: u64| {
        pair.paint_at(&mut terminal, start + Duration::from_millis(ms));
        let stats = pair.main.state.skin.sidebar.bounds().width;
        let side = if pair.main.side.split.visible() {
            160 - pair.main.state.last_terminal_width
        } else {
            0
        };
        (stats, side)
    };
    assert_eq!(widths(&mut pair, 0), (42, 0));
    assert_eq!(widths(&mut pair, 90), (21, 0));
    assert_eq!(widths(&mut pair, 180), (0, 0));
    widths(&mut pair, 190);
    assert_eq!(widths(&mut pair, 280), (0, 19));
    assert_eq!(widths(&mut pair, 370), (0, 38));
    pair.chord(KeyCode::Char('b'));
    assert_eq!(widths(&mut pair, 380), (0, 38));
    assert_eq!(widths(&mut pair, 470), (0, 19));
    assert_eq!(widths(&mut pair, 560), (0, 0));
    widths(&mut pair, 570);
    assert_eq!(widths(&mut pair, 660), (21, 0));
    assert_eq!(widths(&mut pair, 750), (42, 0));
    pair.chord(KeyCode::Char('b'));
    widths(&mut pair, 760);
    assert_eq!(widths(&mut pair, 850), (21, 0));
    assert_eq!(widths(&mut pair, 940), (0, 0));
    widths(&mut pair, 950);
    assert_eq!(widths(&mut pair, 1130), (0, 38));
    pair.pane()
        .runtime
        .apply_session_transport_event(SessionTransportEvent::TurnFinished {
            outcome: TurnOutcome::Completed,
        });
    pair.send(key(KeyCode::Esc));
    assert!(!pair.main.side.is_open());
    widths(&mut pair, 1140);
    assert_eq!(widths(&mut pair, 1230), (0, 19));
    assert_eq!(widths(&mut pair, 1320), (0, 0));
    widths(&mut pair, 1330);
    assert_eq!(widths(&mut pair, 1420), (21, 0));
    assert_eq!(widths(&mut pair, 1510), (42, 0));
    assert!(!pair.main.side.animating());
    pair.main.side.shutdown().await;
}

#[tokio::test]
async fn title_close_targets_only_the_visible_side_and_confirms_busy_or_unsent_work() {
    let mut pair = Pair::ready().await;
    let click = |pair: &mut Pair, column| {
        for kind in [
            MouseEventKind::Down(MouseButton::Left),
            MouseEventKind::Up(MouseButton::Left),
        ] {
            pair.send(Event::Mouse(MouseEvent {
                kind,
                column,
                row: 0,
                modifiers: KeyModifiers::NONE,
            }));
        }
    };
    pair.paint(161);
    pair.chord(KeyCode::Left);
    click(&mut pair, 158);
    assert!(pair.pane().focused && pair.pane().confirm.is_some());
    click(&mut pair, 158);
    assert!(!pair.main.side.is_open());
    assert!(pair.main.engine_turn_is_active() && pair.left.try_recv().is_err());
    pair.main.side.shutdown().await;

    let mut pair = Pair::ready().await;
    pair.pane()
        .runtime
        .apply_session_transport_event(SessionTransportEvent::TurnFinished {
            outcome: TurnOutcome::Completed,
        });
    pair.paint(72);
    pair.chord(KeyCode::Left);
    pair.paint(72);
    click(&mut pair, 69);
    assert!(pair.main.side.is_open());
    pair.chord(KeyCode::Right);
    pair.paint(72);
    pair.send(Event::Paste("draft".into()));
    click(&mut pair, 69);
    assert_eq!(pair.pane().runtime.state.input_buffer, "draft");
    pair.pane().runtime.state.clear_input();
    pair.chord(KeyCode::Left);
    pair.chord(KeyCode::Right);
    click(&mut pair, 69);
    assert!(!pair.main.side.is_open());
    pair.main.side.shutdown().await;
}

#[tokio::test]
async fn stacked_focus_and_close_follow_the_visible_panes() {
    use crate::frontend::tui::{skin::Skin, theme::Theme};
    let mut pair = Pair::ready().await;
    let theme = Theme::new(Skin::parse("stacked").unwrap(), Theme::dark().palette);
    pair.main
        .state
        .set_active_theme("stacked".into(), Some(theme));
    pair.paint(72);
    let click = |pair: &mut Pair, row| {
        pair.send(Event::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 2,
            row,
            modifiers: KeyModifiers::NONE,
        }));
    };
    pair.chord(KeyCode::Up);
    assert!(!pair.pane().focused);
    pair.chord(KeyCode::Down);
    assert!(pair.pane().focused);
    click(&mut pair, 0);
    assert!(!pair.pane().focused);
    click(&mut pair, 18);
    assert!(pair.pane().focused);
    click(&mut pair, 25);
    assert!(pair.pane().confirm.is_some());
    click(&mut pair, 25);
    assert!(!pair.main.side.is_open());
    pair.main.side.shutdown().await;
}

#[tokio::test]
async fn side_slash_menu_and_keyboard_completion_use_the_same_commands() {
    use crate::frontend::tui::slash::matching_completion_commands;
    let mut pair = Pair::ready().await;
    pair.send(key(KeyCode::Char('/')));
    let entries = matching_completion_commands(&pair.pane().runtime.state);
    let commands: Vec<_> = entries.iter().map(|entry| entry.command).collect();
    assert!(commands.contains(&"/help") && commands.contains(&"/permission"));
    for unavailable in [
        "/new", "/resume", "/model", "/child", "/btw", "/side", "/config",
    ] {
        assert!(!commands.contains(&unavailable));
    }
    pair.send(key(KeyCode::Char('m')));
    pair.send(key(KeyCode::Tab));
    assert_eq!(pair.pane().runtime.state.input_buffer.trim(), "/mcp");
    pair.chord(KeyCode::Left);
    pair.main.state.set_input("/m");
    pair.send(key(KeyCode::Tab));
    assert_eq!(pair.main.state.input_buffer.trim(), "/model");
    pair.main.side.shutdown().await;
}
