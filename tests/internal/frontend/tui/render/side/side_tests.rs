use super::*;
use crate::frontend::tui::{
    FrameComposition,
    components::layout::{SidebarSide, StatusPosition},
    i18n::Language,
    skin::Skin,
    state::{DialogKind, DialogState, PendingQuestionState},
    surface,
    theme::Theme,
    timeline::MessageRole,
};
use crate::projection::user_content::UserAttachment;
use crate::session::{PermissionRequestEvent, SessionEvent};
use crate::tool::{QuestionOption, QuestionRequest, QuestionSpec};
use crossterm::event::KeyModifiers;
use ratatui::{Terminal, backend::TestBackend, buffer::Buffer};

fn draw(
    split: &mut Split,
    main: &mut TuiState,
    side: &mut TuiState,
    side_focused: bool,
    width: u16,
    height: u16,
) -> (Buffer, FrameComposition) {
    side.is_side = true;
    side.mark_session_active();
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    let mut composition = FrameComposition::default();
    terminal
        .draw(|frame| {
            let now = Instant::now();
            let style = main.theme().skin.workspace.side;
            split.layout(frame.area(), style, true, now);
            split.layout(frame.area(), style, true, now + panel::DURATION);
            split.paint(
                &mut Paint::new(frame, &mut composition),
                main,
                side,
                side_focused,
            );
        })
        .unwrap();
    (terminal.backend().buffer().clone(), composition)
}

fn row(buffer: &Buffer, y: u16, start: u16, end: u16) -> String {
    let mut text = String::new();
    let mut x = start;
    while x < end {
        let glyph = buffer[(x, y)].symbol();
        text.push_str(glyph);
        x += crate::frontend::tui::measure::display_width(glyph).max(1) as u16;
    }
    text
}

fn mouse(kind: MouseEventKind, column: u16) -> MouseEvent {
    MouseEvent {
        kind,
        column,
        row: 3,
        modifiers: KeyModifiers::NONE,
    }
}

#[test]
fn focus_moves_the_title_border_and_cursor_but_not_the_transcript() {
    for theme in [
        Theme::dark(),
        Theme::wireframe(),
        Theme::new(Skin::TIDY, Theme::glass().palette),
        Theme::new(Skin::parse("folio").unwrap(), Theme::light().palette),
    ] {
        let mut split = Split::default();
        let mut main = TuiState::default();
        let mut side = TuiState::default();
        for state in [&mut main, &mut side] {
            state.set_active_theme("mixed".into(), Some(theme));
            state.set_sidebar_preference(false, true);
            state.set_input("draft");
            state.status_spinner_frame = 20;
            state.timeline.push_restored_message(
                MessageRole::Assistant,
                "**answer**\n\n```rust\nlet n = 42;\n```".into(),
            );
        }
        let (before, _) = draw(&mut split, &mut main, &mut side, false, 281, 26);
        let cursor = main.composer_cursor_position.unwrap();
        assert!(side.composer_cursor_position.is_none());
        let (after, _) = draw(&mut split, &mut main, &mut side, true, 281, 26);
        assert!(main.composer_cursor_position.is_none());
        let side_y = cursor.1 + u16::from(theme.skin.workspace.status == StatusPosition::Bottom);
        assert_eq!(
            side.composer_cursor_position,
            Some((cursor.0 + 243, side_y))
        );
        assert_ne!(before[cursor].bg, after[cursor].bg);
        for (state, x, width, editor_y, old, new) in [
            (&main, 2, 242, cursor.1, theme.accent, theme.muted_text),
            (&side, 245, 38, side_y, theme.muted_text, theme.accent),
        ] {
            assert_eq!(state.last_terminal_width, width);
            assert!(state.skin.sidebar.bounds().is_empty());
            assert!(!state.sidebar_hidden && state.sidebar_forced_open);
            for y in [0, editor_y] {
                assert_eq!(before[(x, y)].fg, old);
                assert_eq!(after[(x, y)].fg, new);
                assert_eq!(before[(x, y)].symbol(), after[(x, y)].symbol());
            }
            let area = state.last_transcript_area;
            assert_eq!(area.x, x);
            assert!(
                (area.y..area.bottom()).any(|y| row(&before, y, x, area.right()).contains("let n"))
            );
            for y in area.y..area.bottom() {
                for col in area.x..area.right() {
                    assert_eq!(before[(col, y)], after[(col, y)]);
                }
            }
        }
        assert_eq!(row(&before, 0, 0, 242).trim(), main.t("side.main"));
        assert_eq!(row(&before, 0, 243, 277).trim(), side.t("side.title"));
        assert_eq!(before[(278, 0)].symbol(), "×");
    }
}

#[test]
fn drag_scales_across_resizes_and_narrow_mode_tracks_the_visible_dashboard() {
    use MouseButton::Left;
    use MouseEventKind::{Down, Drag, Up};
    let mut split = Split::default();
    let mut main = TuiState::default();
    let mut side = TuiState::default();
    main.set_input("draft-main");
    side.set_input("draft-side");
    let (wide, _) = draw(&mut split, &mut main, &mut side, false, 161, 24);
    assert_eq!(wide[(122, 0)].symbol(), "│");
    let y = main.composer_cursor_position.unwrap().1;
    assert!(row(&wide, y, 0, 122).contains("draft-main"));
    assert!((1..24).any(|y| row(&wide, y, 123, 161).contains("draft-side")));
    assert!(!split.handle_divider(mouse(Down(Left), 121)));
    assert!(!split.handle_divider(mouse(Drag(Left), 122)));
    assert!(split.handle_divider(mouse(Down(Left), 122)));
    assert!(split.handle_divider(mouse(Drag(Left), 2)));
    let (dragging, _) = draw(&mut split, &mut main, &mut side, false, 161, 24);
    assert_eq!(dragging[(40, 0)].symbol(), "┃");
    assert!(split.handle_divider(mouse(Up(Left), 60)));
    assert!(!split.handle_divider(mouse(Drag(Left), 80)));
    draw(&mut split, &mut main, &mut side, true, 161, 24);
    assert!(!split.side_at(59, 3) && split.side_at(61, 3));
    assert!(split.handle_divider(mouse(Down(Left), 60)));
    split.reset_drag();
    assert!(!split.handle_divider(mouse(Up(Left), 50)));
    for focused in [false, true] {
        let (narrow, _) = draw(&mut split, &mut main, &mut side, focused, 80, 24);
        assert_eq!(split.side_at(0, 3), focused);
        assert_eq!(split.side_at(79, 3), focused);
        assert!(!split.handle_divider(mouse(Down(Left), 60)));
        let (visible, hidden) = if focused {
            (&side, &main)
        } else {
            (&main, &side)
        };
        let y = visible.composer_cursor_position.unwrap().1;
        assert!(row(&narrow, y, 0, 80).contains(&visible.input_buffer));
        assert!(hidden.composer_cursor_position.is_none());
        assert!(hidden.skin.welcome_logo.is_empty());
    }
    draw(&mut split, &mut main, &mut side, false, 241, 24);
    assert_eq!(
        (main.last_terminal_width, side.last_terminal_width),
        (90, 150)
    );
    assert!(!split.side_at(89, 3) && split.side_at(91, 3));
}

#[test]
fn stacked_panes_share_rows_with_drag_hits_and_collapse_by_height() {
    use MouseButton::Left;
    use MouseEventKind::{Down, Drag, Up};
    let mut split = Split::default();
    let mut main = TuiState::default();
    let mut side = TuiState::default();
    let theme = Theme::new(Skin::parse("stacked").unwrap(), Theme::light().palette);
    for state in [&mut main, &mut side] {
        state.set_active_theme("stacked".into(), Some(theme));
        state.set_input("draft");
    }
    let at = |kind, row| MouseEvent {
        row,
        ..mouse(kind, 2)
    };
    let (before, _) = draw(&mut split, &mut main, &mut side, true, 72, 31);
    assert_eq!(before[(2, 15)].symbol(), "─");
    assert_eq!(before[(2, 30)].symbol(), "×");
    assert_eq!(before[(2, 30)].fg, theme.accent);
    assert!(row(&before, 30, 5, 72).contains(&side.t("side.title")));
    assert!(!split.side_at(2, 14) && split.side_at(2, 16));
    assert!(!split.close_clicked(at(Down(Left), 0)));
    assert!(split.close_clicked(at(Down(Left), 30)));
    assert!(split.handle_divider(at(Down(Left), 15)));
    assert!(split.handle_divider(at(Drag(Left), 1)));
    let (dragging, _) = draw(&mut split, &mut main, &mut side, true, 72, 31);
    assert_eq!(dragging[(2, 10)].symbol(), "━");
    assert!(split.handle_divider(at(Up(Left), 12)));
    let (tall, _) = draw(&mut split, &mut main, &mut side, true, 72, 41);
    assert_eq!(tall[(2, 16)].symbol(), "─");
    assert!(side.composer_cursor_position.unwrap().1 > 16);
    draw(&mut split, &mut main, &mut side, false, 160, 20);
    assert!(side.composer_cursor_position.is_none());
    assert!(!split.side_at(2, 19));
    assert!(!split.close_clicked(at(Down(Left), 19)));
}

#[test]
fn switching_skin_repositions_the_pane_and_cancels_the_previous_drag() {
    let mut split = Split::default();
    let mut main = TuiState::default();
    let mut side = TuiState::default();
    draw(&mut split, &mut main, &mut side, true, 161, 31);
    assert!(split.handle_divider(mouse(MouseEventKind::Down(MouseButton::Left), 122)));
    let mut skin = Skin::DEFAULT;
    skin.workspace.side = SideStyle {
        placement: crate::frontend::tui::skin::side::Placement::Columns(SidebarSide::Left),
        preferred: Some(48),
        side_title: StatusPosition::Bottom,
        ..SideStyle::DEFAULT
    };
    let theme = Theme::new(skin, Theme::dark().palette);
    for state in [&mut main, &mut side] {
        state.set_active_theme("left".into(), Some(theme));
    }
    let (buffer, _) = draw(&mut split, &mut main, &mut side, true, 161, 31);
    assert_eq!(buffer[(48, 3)].symbol(), "│");
    assert_eq!(buffer[(45, 30)].symbol(), "×");
    assert!(split.side_at(47, 3) && !split.side_at(49, 3));
    assert!(!split.handle_divider(mouse(MouseEventKind::Drag(MouseButton::Left), 42)));
    assert!(split.handle_divider(mouse(MouseEventKind::Down(MouseButton::Left), 48)));
    assert!(split.handle_divider(mouse(MouseEventKind::Up(MouseButton::Left), 54)));
    draw(&mut split, &mut main, &mut side, true, 161, 31);
    assert_eq!(side.last_terminal_width, 54);
}

#[test]
fn waiting_prompts_keep_their_colors_and_only_the_focused_editor_has_a_caret() {
    let mut split = Split::default();
    let mut main = TuiState::default();
    let mut side = TuiState::default();
    main.set_language(Some(Language::En));
    side.set_language(Some(Language::En));
    main.apply_event(SessionEvent::PermissionRequested(
        PermissionRequestEvent::new("call-1", "shell__exec", "cargo test"),
    ));
    let mut question = PendingQuestionState::new(
        QuestionRequest {
            questions: vec![QuestionSpec {
                question: "Mode?".into(),
                header: "Mode".into(),
                options: vec![QuestionOption {
                    label: "Fast".into(),
                    description: String::new(),
                }],
                multiple: false,
            }],
        },
        None,
    );
    question.active_row.focus(1);
    question.begin_custom_edit();
    question.questions[0].custom_edit_text = "Custom".into();
    question.questions[0].custom_edit_cursor = 6;
    side.pending_question = Some(question);
    for focused in [false, true] {
        let (wide, _) = draw(&mut split, &mut main, &mut side, focused, 161, 26);
        assert_eq!(main.composer_cursor_position.is_some(), !focused);
        assert!((1..26).any(|y| wide[(2, y)].fg == main.theme().approval));
        let editor = (1..26)
            .map(|y| row(&wide, y, 123, 161))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(editor.contains("Custom"), "{editor}");
        assert_eq!(editor.contains("Custom▏"), focused, "{editor}");
        let (narrow, _) = draw(&mut split, &mut main, &mut side, focused, 64, 18);
        let title = row(&narrow, 0, 0, 64);
        for key in ["side.main", "side.title", "side.waiting"] {
            assert!(title.contains(&main.t(key)), "{title}");
        }
        let hidden = if focused { &main } else { &side };
        assert!(hidden.last_transcript_area.is_empty());
        assert!(hidden.last_scrollbar_area.is_empty());
        assert!(hidden.composer_cursor_position.is_none());
    }
}

#[test]
fn scroll_hits_links_and_images_use_terminal_coordinates_and_dialogs_stay_in_their_pane() {
    let mut split = Split::default();
    let mut main = TuiState::default();
    let mut side = TuiState::default();
    for state in [&mut main, &mut side] {
        state.set_transcript_scrollbar_visible(true);
        for i in 0..30 {
            state.timeline.push_restored_message(
                MessageRole::Assistant,
                format!("[line-{i}](https://example.org)"),
            );
        }
        state.graphics_enabled = true;
        state.add_composer_attachment(UserAttachment {
            id: "img".into(),
            label: "preview".into(),
            mime: "image/png".into(),
            data_url: "data:image/png;base64,AAAA".into(),
        });
    }
    draw(&mut split, &mut main, &mut side, true, 121, 30);
    side.scroll_transcript_up(4);
    let (before, composition) = draw(&mut split, &mut main, &mut side, true, 121, 30);
    assert_ne!(
        main.last_transcript_scroll_top,
        side.last_transcript_scroll_top
    );
    assert_eq!(composition.images.len(), 2);
    for (state, start, end) in [(&main, 0, 82), (&side, 83, 121)] {
        let area = state.last_transcript_area;
        assert_eq!(area.x, start + surface::OUTER_PAD_X);
        assert_eq!(state.last_scrollbar_area.x, area.right());
        let hit = composition
            .links
            .iter()
            .map(|link| link.area())
            .find(|link| area.intersects(*link))
            .unwrap();
        assert!(state.map_mouse_to_anchor(hit.x, hit.y).is_some());
        assert!(state.map_mouse_to_anchor(82, hit.y).is_none());
        assert!(
            composition
                .images
                .iter()
                .any(|image| image.area.x >= start && image.area.right() <= end)
        );
    }
    let mut dialog = DialogState::new(DialogKind::SessionRename, "Rename", None, vec![]);
    dialog.query = "long name ".repeat(12);
    side.open_dialog(dialog);
    let (after, overlay) = draw(&mut split, &mut main, &mut side, true, 121, 30);
    assert!((1..30).any(|y| row(&after, y, 83, 121).contains("Rename")));
    for y in 0..30 {
        for x in 0..=82 {
            assert_eq!(before[(x, y)], after[(x, y)]);
        }
    }
    assert!(overlay.images.iter().any(|image| image.area.right() < 82));
}

#[test]
fn side_fits_the_complete_wordmark_and_only_shows_relevant_metadata() {
    let mut split = Split::default();
    let mut main = TuiState::default();
    let mut side = TuiState::default();
    side.skin.welcome_intro_started_at = Some(Instant::now() - std::time::Duration::from_secs(10));
    side.set_model("test/model", "Example Model");
    side.set_permission_mode_label("safe");
    side.set_provider_label("Provider");
    side.set_reasoning_effort_label(Some("high".into()));
    side.set_git_branch(Some("example-branch".into()));
    side.redact_enabled = false;
    for width in [81, 161, 281] {
        let (buffer, _) = draw(&mut split, &mut main, &mut side, true, width, 28);
        let start = width - side.last_terminal_width;
        let lines = (0..28)
            .map(|y| row(&buffer, y, start, width))
            .collect::<Vec<_>>();
        for (left, right) in super::super::WELCOME_ART_LEFT
            .iter()
            .zip(super::super::WELCOME_ART_RIGHT)
        {
            let expected = format!("  {left} {right}  ");
            assert!(lines.contains(&expected), "{lines:?}");
        }
        assert!(
            lines
                .iter()
                .any(|s| s.trim_end().ends_with("Example Model · safe")),
            "{lines:?}"
        );
        for hidden in ["Provider", "prompt", "high", "example-branch", "/help"] {
            assert!(
                !lines.iter().any(|line| line.contains(hidden)),
                "{hidden}: {lines:?}"
            );
        }
    }
    side.set_model("test/long", "模型名很长的测试模型 Example Long Name");
    side.enter_shell_mode();
    let (buffer, _) = draw(&mut split, &mut main, &mut side, true, 161, 28);
    assert!((0..28).any(|y| {
        let text = row(&buffer, y, 123, 161);
        text.contains("shell") && text.trim().ends_with("· safe")
    }));
}
