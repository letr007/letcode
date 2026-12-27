use ratatui::layout::Rect;

use crate::frontend::tui::{state::TuiState, surface};

use super::slash_panel;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WorkspaceLayoutMetrics {
    pub transcript_viewport_height: u16,
    pub slash_panel_height: u16,
    pub composer_height: u16,
}

pub const SIDEBAR_WIDTH: u16 = 42;
pub const SIDEBAR_MIN_TERMINAL_WIDTH: u16 = SIDEBAR_WIDTH * 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SidebarLayout {
    pub main: Rect,
    pub sidebar: Option<Rect>,
    pub overlay: bool,
}

pub fn split_sidebar_layout(area: Rect, visible: bool) -> SidebarLayout {
    if !visible || area.width == 0 || area.height == 0 {
        return SidebarLayout {
            main: area,
            sidebar: None,
            overlay: false,
        };
    }

    let sidebar_width = SIDEBAR_WIDTH.min(area.width);
    if area.width > 120 {
        SidebarLayout {
            main: Rect::new(area.x, area.y, area.width - sidebar_width, area.height),
            sidebar: Some(Rect::new(
                area.right().saturating_sub(sidebar_width),
                area.y,
                sidebar_width,
                area.height,
            )),
            overlay: false,
        }
    } else {
        SidebarLayout {
            main: area,
            sidebar: Some(Rect::new(
                area.right().saturating_sub(sidebar_width),
                area.y,
                sidebar_width,
                area.height,
            )),
            overlay: true,
        }
    }
}

pub fn workspace_area(area: Rect) -> Rect {
    if area.width <= surface::OUTER_PAD_X * 2 + 4 {
        return area;
    }

    Rect::new(
        area.x + surface::OUTER_PAD_X,
        area.y,
        area.width.saturating_sub(surface::OUTER_PAD_X * 2),
        area.height.saturating_sub(surface::SESSION_PAD_BOTTOM),
    )
}

pub fn slash_panel_height(state: &TuiState) -> u16 {
    slash_panel::slash_panel_reserved_height(state)
}

fn gap_height(height: u16) -> u16 {
    if height >= 7 { surface::CONTENT_GAP } else { 0 }
}

pub(super) fn workspace_content_height(height: u16) -> u16 {
    height.saturating_sub(1 + gap_height(height))
}

pub fn workspace_metrics(
    workspace: Rect,
    composer_height: u16,
    slash_panel_height: u16,
) -> WorkspaceLayoutMetrics {
    let available = workspace_content_height(workspace.height);
    let slash_panel_height = slash_panel_height.min(available);
    let composer_height = composer_height.min(available - slash_panel_height);
    WorkspaceLayoutMetrics {
        transcript_viewport_height: available - slash_panel_height - composer_height,
        slash_panel_height,
        composer_height,
    }
}

pub fn split_workspace_layout(area: Rect, metrics: WorkspaceLayoutMetrics) -> [Rect; 5] {
    let mut y = area.y;
    let mut next = |height: u16| {
        let rect = Rect::new(area.x, y, area.width, height);
        y = y.saturating_add(height);
        rect
    };
    [
        next(metrics.transcript_viewport_height),
        next(gap_height(area.height)),
        next(metrics.slash_panel_height),
        next(metrics.composer_height),
        next(u16::from(area.height > 0)),
    ]
}

#[cfg(test)]
#[path = "../../../../tests/internal/frontend/tui/components/layout/layout_tests.rs"]
mod tests;
