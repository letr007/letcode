use super::*;
use crate::frontend::tui::{i18n::Language, state::ChatGptView};
use ratatui::{Terminal, backend::TestBackend};

fn draw(state: &mut TuiState, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(100, height)).expect("terminal");
    terminal
        .draw(crate::frontend::tui::paint_test(|frame| {
            render_dialog(frame, state, frame.area(), Theme::dark())
        }))
        .expect("draw");
    terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(|cell| cell.symbol())
        .collect()
}

#[test]
fn chatgpt_takes_priority_over_the_active_rename_dialog() {
    let mut state = TuiState::default();
    state.set_language(Some(Language::En));
    let mut dialog = DialogState::new(DialogKind::SessionRename, "Rename", None, vec![]);
    dialog.query = "Draft".into();
    state.open_dialog(dialog);
    state.chatgpt = Some(ChatGptView {
        title: "Sign in".into(),
        login_link: None,
        hint: "Continue in browser".into(),
        items: vec![],
        selected: 0,
        error: None,
    });

    let screen = draw(&mut state, 24);
    assert!(screen.contains("Sign in"));
    assert!(!screen.contains("Rename"));
    state.chatgpt = None;
    let screen = draw(&mut state, 24);
    assert!(screen.contains("Rename"));
    assert!(screen.contains("Draft▌"));
    assert!(screen.contains("Enter confirm"));
    assert!(screen.contains("Esc cancel"));
}

#[test]
fn delete_confirmation_shows_the_selected_session_and_confirmation_keys() {
    let mut state = TuiState::default();
    state.set_language(Some(Language::En));
    state.open_dialog(DialogState::new(
        DialogKind::SessionDeleteConfirm,
        "Delete session?",
        Some("This cannot be undone".into()),
        vec![DialogItem::new("id", "Draft", None)],
    ));
    let screen = draw(&mut state, 24);
    assert!(screen.contains("Delete session?"));
    assert!(screen.contains("This cannot be undone"));
    assert!(screen.contains("› Draft"));
    assert!(screen.contains("Enter confirm"));
    assert!(screen.contains("Esc cancel"));
    assert!(!screen.contains("↑/↓"));
}

#[test]
fn history_detail_keeps_the_last_line_visible_when_resized() {
    let mut state = TuiState::default();
    let mut item = DialogItem::new("turn", "Selected turn", None);
    item.history_detail = Some(format!("{}last line", "row\n".repeat(18)).into());
    let mut dialog = DialogState::new(DialogKind::HistoryTree, "History", None, vec![item]);
    dialog.detail_focused = true;
    dialog.detail_scroll = u16::MAX;
    state.open_dialog(dialog);

    let screen = draw(&mut state, 18);
    assert!(screen.contains("Selected turn"));
    assert!(screen.contains("last line"));
    let dialog = state.dialog().unwrap();
    assert!(dialog.detail_scroll_max > 0);
    assert_eq!(dialog.detail_scroll, dialog.detail_scroll_max);

    let screen = draw(&mut state, 40);
    assert!(screen.contains("last line"));
    let dialog = state.dialog().unwrap();
    assert_eq!((dialog.detail_scroll, dialog.detail_scroll_max), (0, 0));
}

#[test]
fn context_preview_without_detail_resets_scroll_in_the_rendered_viewport() {
    let mut state = TuiState::default();
    state.set_language(Some(Language::En));
    let mut dialog = DialogState::new(DialogKind::ContextPicker, "Context", None, vec![]);
    dialog.detail_scroll = 12;
    dialog.detail_scroll_max = 20;
    state.open_dialog(dialog);

    let screen = draw(&mut state, 24);
    assert!(screen.contains("No detail available"));
    let dialog = state.dialog().unwrap();
    assert_eq!((dialog.detail_scroll, dialog.detail_scroll_max), (0, 0));
}
