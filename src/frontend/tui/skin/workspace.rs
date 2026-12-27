use super::{Workspace, folio, style::Page};
use crate::frontend::tui::{
    components::{composer, dialog, footer, layout, sidebar, slash_panel, transcript},
    render::{render_dashboard, render_pending_question, render_transcript_toast, render_welcome},
    state::TuiState,
    theme::Theme,
};
use ratatui::{Frame, layout::Rect};

impl Workspace {
    pub(in crate::frontend::tui) fn render(
        self,
        frame: &mut Frame<'_>,
        state: &mut TuiState,
        area: Rect,
        theme: Theme,
    ) {
        match self.page {
            Page::Standard => {
                let regions = layout::split_sidebar_layout(
                    area,
                    state.sidebar_available(area.width),
                    self.sidebar,
                );
                self.render_page(frame, state, area, theme, regions, footer::render_footer);
            }
            Page::Folio => folio::render(frame, state, area, theme),
        }
    }

    pub(super) fn render_page(
        self,
        frame: &mut Frame<'_>,
        state: &mut TuiState,
        area: Rect,
        theme: Theme,
        regions: layout::SidebarLayout,
        render_status: impl FnOnce(&mut Frame<'_>, &TuiState, Rect, Theme),
    ) {
        let workspace = layout::workspace_area(regions.main);
        if workspace.height <= 1 {
            let row = if workspace.height == 0 {
                area
            } else {
                workspace
            };
            render_status(frame, state, row, theme);
            return;
        }

        let dashboard = state.show_dashboard();
        let status = if dashboard {
            let (body, status) = self.status.split(workspace);
            render_dashboard(frame, state, body, theme);
            status
        } else {
            self.render_session(frame, state, workspace, theme)
        };
        render_status(frame, state, status, theme);
        if dashboard {
            render_transcript_toast(frame, state, workspace, theme);
        }
        if let Some(sidebar_area) = regions.sidebar {
            sidebar::render_sidebar(frame, state, sidebar_area, theme);
        }
        dialog::render_dialog(frame, state, area, theme);
    }

    fn render_session(
        self,
        frame: &mut Frame<'_>,
        state: &mut TuiState,
        workspace: Rect,
        theme: Theme,
    ) -> Rect {
        let metrics = layout::workspace_metrics(
            workspace,
            composer::measure(state, workspace, theme),
            slash_panel::slash_panel_reserved_height(state),
        );
        let [messages, _, completions, input, status] =
            layout::split_workspace_layout(workspace, metrics, self.status);

        if state.active_timeline().items().is_empty() {
            render_welcome(frame, state, messages, theme);
        } else {
            transcript::render_transcript(frame, state, messages, state.transcript_theme());
        }
        render_transcript_toast(frame, state, messages, theme);
        slash_panel::render_slash_panel(frame, state, completions, theme);
        if state.pending_question.is_some() {
            render_pending_question(frame, state, input, theme);
        } else {
            composer::render_composer(frame, state, input, theme);
        }
        status
    }
}
