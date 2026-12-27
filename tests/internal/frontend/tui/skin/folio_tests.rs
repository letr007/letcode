use super::*;
use crate::frontend::tui::{
    i18n::Language,
    input::{InputAction, map_mouse_event},
    render::render,
    skin::SkinAction,
    theme_file::{ensure_bundled_themes, load_custom_theme},
    timeline::{MessageRole, TodoView},
};
use crossterm::event::KeyModifiers;
use ratatui::{Terminal, backend::TestBackend};

fn folio() -> TuiState {
    let dir = tempfile::tempdir().unwrap();
    ensure_bundled_themes(dir.path());
    let mut state = TuiState::default();
    state.set_language(Some(Language::En));
    state.set_active_theme(
        "folio".into(),
        Some(load_custom_theme(dir.path(), "folio").unwrap()),
    );
    state.set_git_branch(Some("feature/notes".into()));
    state.model_label = "Example model".into();
    state.set_sidebar_preference(false, true);
    state
}

fn draw(state: &mut TuiState, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    let completed = terminal.draw(|frame| render(frame, state)).unwrap();
    completed
        .buffer
        .content()
        .chunks(width.into())
        .map(|row| {
            let text = row.iter().map(|cell| cell.symbol()).collect::<String>();
            text.trim_end().to_owned()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn index_turns_to_session_details_and_its_hit_area_tracks_the_layout() {
    let mut state = folio();
    let click = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 24,
        row: 1,
        modifiers: KeyModifiers::NONE,
    };
    let index = draw(&mut state, 128, 24);
    assert!(index.contains("F O L I O") && index.contains("Session ›"));
    assert!(index.contains("feature/notes"));
    let cursor = state.composer_cursor_position.unwrap();
    let InputAction::Skin(action) = map_mouse_event(&state, click) else {
        panic!("expected margin action");
    };
    state.skin.apply(action, None);
    let detail = draw(&mut state, 128, 24);
    assert!(detail.contains("‹ F O L I O"));
    assert!(!state.skin.sidebar.bounds().is_empty());
    assert_eq!(state.composer_cursor_position, Some(cursor));
    let compact = draw(&mut state, 80, 18);
    assert!(compact.contains("FOLIO"));
    assert!(state.skin.sidebar.bounds().is_empty());
    assert_ne!(
        map_mouse_event(&state, click),
        InputAction::Skin(SkinAction::TurnPage)
    );
    state.set_active_theme("dark".into(), None);
    draw(&mut state, 128, 24);
    assert_ne!(
        map_mouse_event(&state, click),
        InputAction::Skin(SkinAction::TurnPage)
    );
}

#[test]
fn progress_follows_the_current_task_and_collapses_into_the_status_line() {
    let mut state = folio();
    state.mark_session_active();
    state
        .timeline
        .push_restored_message(MessageRole::Assistant, "Review the new layout".into());
    state.latest_todo = Some(TodoView {
        items: (0..15)
            .map(|i| TodoItem {
                id: i.to_string(),
                content: format!("Draft {i}"),
                status: match i {
                    13 => TodoStatus::InProgress,
                    14 => TodoStatus::Cancelled,
                    _ => TodoStatus::Completed,
                },
            })
            .collect(),
    });
    state.set_token_usage(ModelTokenUsage {
        used_tokens: 2500,
        context_window_tokens: 10000,
        input_tokens: 2000,
        output_tokens: 500,
        cached_tokens: 0,
        cache_report: None,
        prompt_composition: vec![],
    });
    let wide = draw(&mut state, 128, 24);
    assert!(wide.contains("›  Draft 13") && wide.contains("13/14") && wide.contains("25%"));
    let narrow = draw(&mut state, 76, 14);
    assert!(narrow.contains("FOLIO") && narrow.contains("13/14"));
    assert!(narrow.contains("Review the new layout"));
    assert!(state.last_transcript_area.x < MARGIN_WIDTH);
    let short = draw(&mut state, 126, 18);
    assert!(short.contains("›  Draft 13"));
    assert!(state.composer_cursor_position.is_some());
}

#[test]
fn folio_palette_swap_preserves_the_page_and_cjk_input_anchor() {
    let mut state = folio();
    state.mark_session_active();
    state.set_input("审阅这次修改");
    state
        .timeline
        .push_restored_message(MessageRole::Assistant, "待复核".into());
    let mut terminal = Terminal::new(TestBackend::new(132, 26)).unwrap();
    let mut geometry = None;
    for palette in [state.theme().palette, Palette::dark(), Palette::glass()] {
        state.set_active_theme("reading".into(), Some(Theme::new(SKIN, palette)));
        let frame = terminal.draw(|frame| render(frame, &mut state)).unwrap();
        let mark = &frame.buffer[(2, 1)];
        assert_eq!(mark.fg, palette.accent);
        assert_eq!(mark.bg, palette.element_bg);
        let current = (
            state.last_transcript_area,
            state.composer_cursor_position.unwrap(),
        );
        assert_eq!(*geometry.get_or_insert(current), current);
    }
}
