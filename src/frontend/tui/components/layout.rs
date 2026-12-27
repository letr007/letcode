use ratatui::layout::Rect;

use crate::frontend::tui::surface;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SidebarSide {
    Left,
    #[default]
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StatusPosition {
    Top,
    #[default]
    Bottom,
}

impl StatusPosition {
    pub fn split(self, area: Rect) -> (Rect, Rect) {
        let mut body = area;
        body.height = area.height.saturating_sub(1);
        let mut status = Rect {
            height: area.height.min(1),
            ..area
        };
        match self {
            Self::Top => body.y = status.bottom(),
            Self::Bottom => status.y = body.bottom(),
        }
        (body, status)
    }
}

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

pub fn split_sidebar_layout(area: Rect, visible: bool, side: SidebarSide) -> SidebarLayout {
    if !visible || area.width == 0 || area.height == 0 {
        return SidebarLayout {
            main: area,
            sidebar: None,
            overlay: false,
        };
    }

    let width = SIDEBAR_WIDTH.min(area.width);
    let x = match side {
        SidebarSide::Left => area.x,
        SidebarSide::Right => area.right().saturating_sub(width),
    };
    let sidebar = Rect { x, width, ..area };
    let overlay = area.width <= 120;
    let mut main = area;
    if !overlay {
        main.width -= width;
        if side == SidebarSide::Left {
            main.x = sidebar.right();
        }
    }
    SidebarLayout {
        main,
        sidebar: Some(sidebar),
        overlay,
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

pub fn split_workspace_layout(
    area: Rect,
    metrics: WorkspaceLayoutMetrics,
    position: StatusPosition,
) -> [Rect; 5] {
    let (body, status) = position.split(area);
    let mut y = body.y;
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
        status,
    ]
}

#[cfg(test)]
#[path = "../../../../tests/internal/frontend/tui/components/layout/layout_tests.rs"]
mod tests;
