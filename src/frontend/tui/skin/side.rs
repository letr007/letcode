use super::panel;
use crate::frontend::tui::{
    Paint,
    components::layout::{SidebarSide, StatusPosition},
    render,
    state::TuiState,
    surface,
    theme::Theme,
};
use ratatui::{
    layout::{Alignment, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::Block,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    Columns(SidebarSide),
    Rows(StatusPosition),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SideStyle {
    pub placement: Placement,
    pub preferred: Option<u16>,
    pub min_span: u16,
    pub min_main: u16,
    pub min_side: u16,
    pub main_title: StatusPosition,
    pub side_title: StatusPosition,
    pub title_alignment: Alignment,
    pub focus_modifier: Modifier,
    pub close: SidebarSide,
}

impl Default for SideStyle {
    fn default() -> Self {
        Self::DEFAULT
    }
}

#[derive(Default, Clone, Copy)]
pub(in crate::frontend::tui) struct SideRegions {
    pub main: Rect,
    pub side: Rect,
    pub divider: Rect,
}

pub(in crate::frontend::tui) struct PaneRegions {
    pub body: Rect,
    pub close: Rect,
}

impl SideStyle {
    pub const DEFAULT: Self = Self {
        placement: Placement::Columns(SidebarSide::Right),
        preferred: None,
        min_span: 81,
        min_main: 40,
        min_side: 20,
        main_title: StatusPosition::Top,
        side_title: StatusPosition::Top,
        title_alignment: Alignment::Left,
        focus_modifier: Modifier::BOLD,
        close: SidebarSide::Right,
    };

    pub const STACKED: Self = Self {
        placement: Placement::Rows(StatusPosition::Bottom),
        min_span: 21,
        min_main: 10,
        min_side: 10,
        side_title: StatusPosition::Bottom,
        title_alignment: Alignment::Center,
        close: SidebarSide::Left,
        ..Self::DEFAULT
    };

    pub(in crate::frontend::tui) fn stacked(self) -> bool {
        matches!(self.placement, Placement::Rows(_))
    }

    pub(in crate::frontend::tui) fn side_first(self) -> bool {
        matches!(
            self.placement,
            Placement::Columns(SidebarSide::Left) | Placement::Rows(StatusPosition::Top)
        )
    }

    pub(in crate::frontend::tui) fn available(self, area: Rect) -> u16 {
        match self.placement {
            Placement::Columns(_) => area.width,
            Placement::Rows(_) => area.height,
        }
        .saturating_sub(1)
    }

    pub(in crate::frontend::tui) fn extent(self, area: Rect, requested: Option<u16>) -> u16 {
        let available = self.available(area);
        if area.is_empty()
            || available < self.min_span.saturating_sub(1)
            || available < self.min_side.saturating_add(self.min_main)
        {
            return 0;
        }
        requested
            .or(self.preferred)
            .unwrap_or_else(|| match self.placement {
                Placement::Columns(_) => render::welcome_width() + 2 * surface::OUTER_PAD_X,
                Placement::Rows(_) => available / 2,
            })
            .clamp(self.min_side, available - self.min_main)
    }

    pub(in crate::frontend::tui) fn extent_at(self, area: Rect, column: u16, row: u16) -> u16 {
        let offset = match self.placement {
            Placement::Columns(_) => column.saturating_sub(area.x),
            Placement::Rows(_) => row.saturating_sub(area.y),
        };
        let size = if self.side_first() {
            offset
        } else {
            self.available(area).saturating_sub(offset)
        };
        self.extent(area, Some(size))
    }

    pub(in crate::frontend::tui) fn regions(
        self,
        area: Rect,
        extent: u16,
        side_focused: bool,
    ) -> SideRegions {
        if extent == 0 {
            return if side_focused {
                SideRegions {
                    side: area,
                    ..Default::default()
                }
            } else {
                SideRegions {
                    main: area,
                    ..Default::default()
                }
            };
        }
        let slice = |start, size| match self.placement {
            Placement::Columns(_) => Rect::new(area.x + start, area.y, size, area.height),
            Placement::Rows(_) => Rect::new(area.x, area.y + start, area.width, size),
        };
        let rest = self.available(area) - extent;
        if self.side_first() {
            SideRegions {
                side: slice(0, extent),
                divider: slice(extent, 1),
                main: slice(extent + 1, rest),
            }
        } else {
            SideRegions {
                main: slice(0, rest),
                divider: slice(rest, 1),
                side: slice(rest + 1, extent),
            }
        }
    }

    pub(in crate::frontend::tui) fn draw_divider(
        self,
        frame: &mut Paint<'_>,
        area: Rect,
        theme: Theme,
        dragging: bool,
    ) {
        if area.is_empty() {
            return;
        }
        frame.render_widget(Block::new().style(theme.app_style()), area);
        match self.placement {
            Placement::Columns(_) => panel::draw_divider(frame, area, theme, dragging, false),
            Placement::Rows(_) => {
                let color = if dragging { theme.accent } else { theme.border };
                for x in area.left()..area.right() {
                    let grip = x.abs_diff(area.x + area.width / 2) <= 1;
                    let glyph = if dragging {
                        "━"
                    } else if grip {
                        "┄"
                    } else {
                        "─"
                    };
                    frame.buffer_mut()[(x, area.y)]
                        .set_symbol(glyph)
                        .set_fg(color);
                }
            }
        }
    }

    pub(in crate::frontend::tui) fn draw_pane(
        self,
        frame: &mut Paint<'_>,
        area: Rect,
        state: &TuiState,
        focused: bool,
        hidden_waiting: bool,
    ) -> PaneRegions {
        let position = if state.is_side {
            self.side_title
        } else {
            self.main_title
        };
        let (body, mut header) = position.split(area);
        let mut regions = PaneRegions {
            body,
            close: Rect::default(),
        };
        if header.is_empty() {
            return regions;
        }
        let theme = state.theme();
        frame.render_widget(Block::new().style(theme.app_style()), header);
        let style = if focused {
            Style::default()
                .fg(theme.accent)
                .add_modifier(self.focus_modifier)
        } else {
            Style::default().fg(theme.muted_text)
        };
        let (title, other) = if state.is_side {
            ("side.title", "side.main")
        } else {
            ("side.main", "side.title")
        };
        let mut line = Line::from(Span::styled(state.t(title), style));
        let notice = Style::default().fg(theme.notice);
        if hidden_waiting {
            line.spans.push(Span::styled(
                format!("  {} {}", state.t(other), state.t("side.waiting")),
                notice,
            ));
        } else if !focused
            && (state.pending_permission.is_some() || state.pending_question.is_some())
        {
            line.spans.push(Span::styled(
                format!("  {}", state.t("side.waiting")),
                notice,
            ));
        }
        if state.is_side && header.width >= 5 {
            let left = self.close == SidebarSide::Left;
            let x = if left {
                header.x + 1
            } else {
                header.right() - 4
            };
            regions.close = Rect::new(x, header.y, 3, 1);
            frame.render_widget(Line::styled(" × ", style), regions.close);
            header.width -= 4;
            if left {
                header.x += 4;
            }
        }
        let space = header.width.saturating_sub(line.width() as u16);
        let pad = match self.title_alignment {
            Alignment::Left => space.min(surface::OUTER_PAD_X),
            Alignment::Center => space / 2,
            Alignment::Right => space.saturating_sub(surface::OUTER_PAD_X),
        };
        header.x += pad;
        header.width -= pad;
        frame.render_widget(line, header);
        regions
    }
}
