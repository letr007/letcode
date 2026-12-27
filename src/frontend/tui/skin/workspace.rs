use super::Workspace;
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
        let mut regions = layout::split_sidebar_layout(area, state.sidebar_available(area.width));
        match self {
            Self::Standard => render_workspace(frame, state, area, theme, regions),
            Self::LeftSidebar => {
                if let Some(sidebar) = &mut regions.sidebar {
                    sidebar.x = area.x;
                    if !regions.overlay {
                        regions.main.x = sidebar.right();
                    }
                }
                render_workspace(frame, state, area, theme, regions);
            }
        }
    }
}

fn render_workspace(
    frame: &mut Frame<'_>,
    state: &mut TuiState,
    area: Rect,
    theme: Theme,
    sidebar_layout: layout::SidebarLayout,
) {
    let workspace = layout::workspace_area(sidebar_layout.main);
    if workspace.height == 0 {
        // If bottom padding collapses the workspace, still render a 1-row footer.
        footer::render_footer(frame, state, area, theme);
        return;
    }
    if workspace.height == 1 {
        footer::render_footer(frame, state, workspace, theme);
        return;
    }

    if state.show_dashboard() {
        render_dashboard(frame, state, workspace, theme);
        render_transcript_toast(frame, state, workspace, theme);
        if let Some(sidebar_area) = sidebar_layout.sidebar {
            sidebar::render_sidebar(frame, state, sidebar_area, theme);
        }
        dialog::render_dialog(frame, state, area, theme);
        render_pending_question(frame, state, area, theme);
        return;
    }

    let metrics = layout::workspace_metrics(
        workspace,
        composer::measure(state, workspace, theme),
        layout::slash_panel_height(state),
    );
    let [
        transcript_area,
        _gap_area,
        slash_panel_area,
        composer_area,
        footer_area,
    ] = layout::split_workspace_layout(workspace, metrics);

    if state.active_timeline().items().is_empty() {
        render_welcome(frame, state, transcript_area, theme);
    } else {
        transcript::render_transcript(frame, state, transcript_area, state.transcript_theme());
    }
    render_transcript_toast(frame, state, transcript_area, theme);

    slash_panel::render_slash_panel(frame, state, slash_panel_area, theme);
    if state.pending_question.is_some() {
        render_pending_question(frame, state, composer_area, theme);
    } else {
        composer::render_composer(frame, state, composer_area, theme);
    }
    footer::render_footer(frame, state, footer_area, theme);
    if let Some(sidebar_area) = sidebar_layout.sidebar {
        sidebar::render_sidebar(frame, state, sidebar_area, theme);
    }
    dialog::render_dialog(frame, state, area, theme);
}
