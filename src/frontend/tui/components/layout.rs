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

pub const SIDEBAR_WIDTH: u16 = 42;
pub const SIDEBAR_MIN_TERMINAL_WIDTH: u16 = SIDEBAR_WIDTH * 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SidebarLayout {
    pub main: Rect,
    pub sidebar: Option<Rect>,
    pub overlay: bool,
}

pub fn split_sidebar_layout(area: Rect, width: u16, side: SidebarSide) -> SidebarLayout {
    if width == 0 || area.is_empty() {
        return SidebarLayout {
            main: area,
            sidebar: None,
            overlay: false,
        };
    }

    let width = width.min(area.width);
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

pub(super) fn workspace_content_height(height: u16, show_status: bool) -> u16 {
    height.saturating_sub(u16::from(show_status) + gap_height(height))
}

pub fn split_workspace_layout(
    area: Rect,
    composer_height: u16,
    slash_panel_height: u16,
    position: Option<StatusPosition>,
) -> [Rect; 5] {
    let (body, status) = position.map_or((area, Rect::default()), |pos| pos.split(area));
    let available = workspace_content_height(area.height, position.is_some());
    let slash_panel_height = slash_panel_height.min(available);
    let composer_height = composer_height.min(available - slash_panel_height);
    let mut y = body.y;
    let mut next = |height: u16| {
        let rect = Rect::new(area.x, y, area.width, height);
        y = y.saturating_add(height);
        rect
    };
    [
        next(available - slash_panel_height - composer_height),
        next(gap_height(area.height)),
        next(slash_panel_height),
        next(composer_height),
        status,
    ]
}

#[cfg(test)]
#[path = "../../../../tests/internal/frontend/tui/components/layout/layout_tests.rs"]
mod tests;
