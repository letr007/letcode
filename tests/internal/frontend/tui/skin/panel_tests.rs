use super::*;
use crate::frontend::tui::{
    input::{InputAction, map_mouse_event},
    skin::Skin,
    state::TuiState,
};
use ratatui::{Terminal, backend::TestBackend};

#[test]
fn reversing_a_slide_starts_at_the_painted_column() {
    let mut panel = Panel::default();
    let start = Instant::now();
    let mut sample = |open, ms| {
        panel.layout(
            Rect::new(0, 0, 160, 25),
            SidebarSide::Right,
            42,
            open,
            start + Duration::from_millis(ms),
        )
    };
    assert_eq!(sample(true, 0), 42);
    assert_eq!(sample(false, 0), 42);
    assert_eq!(sample(false, 90), 21);
    assert_eq!(sample(true, 91), 21);
    assert_eq!(sample(true, 271), 42);
    assert!(!panel.animating());
}

#[test]
fn dragging_takes_over_an_opening_panel_and_scales_at_other_widths() {
    let now = Instant::now();
    let mut panel = Panel::default();
    let area = Rect::new(0, 0, 160, 30);
    let side = SidebarSide::Left;
    panel.layout(area, side, 34, false, now);
    panel.layout(area, side, 34, true, now);
    assert_eq!(panel.layout(area, side, 34, true, now + DURATION / 2), 17);
    panel.apply(PanelAction::Press(16), now + DURATION / 2);
    panel.apply(PanelAction::Move(45), now + DURATION / 2);
    assert_eq!(panel.layout(area, side, 34, true, now + DURATION), 46);
    assert_eq!(
        panel.apply(PanelAction::Release(50), now + DURATION),
        Some(true)
    );
    assert_eq!(panel.layout(area, side, 34, true, now + DURATION), 51);
    assert_eq!(
        panel.layout(Rect { width: 320, ..area }, side, 34, true, now + DURATION),
        102
    );
    assert_eq!(panel.layout(area, side, 34, true, now + DURATION), 51);
    for _ in 0..2 {
        panel.apply(PanelAction::Press(50), now + DURATION);
        panel.apply(PanelAction::Release(50), now + DURATION);
    }
    assert!(panel.preferred.is_none());
}

#[test]
fn both_sides_push_the_workspace_and_keep_the_divider_draggable() {
    for name in ["default", "left-sidebar", "folio"] {
        let mut state = TuiState::default();
        let mut theme = Theme::dark();
        theme.skin = Skin::parse(name).unwrap();
        state.set_active_theme("test".into(), Some(theme));
        state.mark_session_active();
        state.set_input("草稿");
        state.apply_event(crate::session::SessionEvent::Error(
            crate::session::ErrorEvent::new("message"),
        ));
        let mut terminal = Terminal::new(TestBackend::new(140, 26)).unwrap();
        let start = Instant::now();
        let mut draw = |state: &mut TuiState, ms| {
            let frame = terminal
                .draw(crate::frontend::tui::paint_test(|frame| {
                    state.last_terminal_width = frame.area().width;
                    state.skin.reset_geometry();
                    theme.skin.workspace.render_at(
                        frame,
                        state,
                        frame.area(),
                        theme,
                        start + Duration::from_millis(ms),
                    );
                }))
                .unwrap();
            let x = state.skin.panel.divider().unwrap().x;
            assert_eq!(frame.buffer[(x, 13)].symbol(), "┆");
            assert_eq!(
                map_mouse_event(
                    state,
                    MouseEvent {
                        kind: MouseEventKind::Down(MouseButton::Left),
                        column: x,
                        row: 13,
                        modifiers: crossterm::event::KeyModifiers::NONE
                    }
                ),
                InputAction::ResizePanel(PanelAction::Press(x))
            );
            assert!(state.map_mouse_to_anchor(x, 13).is_none());
            state.last_transcript_area.width
        };
        let initial = draw(&mut state, 0);
        state.toggle_sidebar();
        draw(&mut state, 1);
        let middle = draw(&mut state, 91);
        let closed = draw(&mut state, 181);
        assert!(initial < middle && middle < closed);
        state.toggle_sidebar();
        for ms in (190..=370).step_by(9) {
            draw(&mut state, ms);
        }
        assert_eq!(state.last_transcript_area.width, initial);
        assert!(!state.skin.panel.in_motion());
    }
}
