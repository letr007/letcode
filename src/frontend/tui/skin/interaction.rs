use std::time::Instant;

use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;

use crate::frontend::tui::{
    components::sidebar::{Sidebar, SidebarAction},
    state::TuiState,
};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SkinState {
    pub sidebar: Sidebar,
    pub panel: super::panel::Panel,
    pub(super) folio: super::folio::Margin,
    pub welcome_logo: Rect,
    pub welcome_intro_started_at: Option<Instant>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkinAction {
    Sidebar(SidebarAction),
    TurnPage,
    ReplayWelcomeIntro,
}

impl SkinState {
    pub fn reset_geometry(&mut self) {
        self.sidebar.reset_geometry();
        self.folio.reset_geometry();
        self.welcome_logo = Rect::default();
    }

    pub fn apply(
        &mut self,
        action: SkinAction,
        session_id: Option<&str>,
    ) -> Option<(String, &'static str)> {
        match action {
            SkinAction::Sidebar(action) => self.sidebar.apply(action, session_id),
            SkinAction::TurnPage => {
                self.folio.turn_page();
                self.sidebar.reset_geometry();
                None
            }
            SkinAction::ReplayWelcomeIntro => {
                self.welcome_intro_started_at = Some(Instant::now());
                None
            }
        }
    }
}

pub fn mouse_action(state: &TuiState, mouse: MouseEvent) -> Option<SkinAction> {
    if state.sidebar_available(state.last_terminal_width) {
        if state.skin.folio.tab_clicked(mouse) {
            return Some(SkinAction::TurnPage);
        }
        if let Some(action) = state.skin.sidebar.map_mouse_event(mouse) {
            return Some(SkinAction::Sidebar(action));
        }
    }
    if mouse.kind == MouseEventKind::Down(MouseButton::Left)
        && state
            .skin
            .welcome_logo
            .contains((mouse.column, mouse.row).into())
    {
        return Some(SkinAction::ReplayWelcomeIntro);
    }
    None
}
