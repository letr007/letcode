use std::time::Instant;

use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::Block,
};

use crate::frontend::tui::{
    Paint, components::layout::StatusPosition, skin::panel, state::TuiState, surface,
};

const MIN_MAIN: u16 = 40;
const MIN_SIDE: u16 = 20;
const NARROW: u16 = 80;
const MAIN: &str = "side.main";
const SIDE: &str = "side.title";

#[derive(Default)]
pub(in crate::frontend::tui) struct Split {
    area: Rect,
    divider: Option<u16>,
    ratio: Option<(u16, u16)>,
    width: u16,
    slide: Option<panel::Slide>,
    dragging: bool,
    side_focused: bool,
    close_button: Rect,
}

impl Split {
    pub(in crate::frontend::tui) fn animating(&self) -> bool {
        self.slide.is_some()
    }

    pub(in crate::frontend::tui) fn visible(&self) -> bool {
        self.width > 0 || self.animating()
    }

    pub(in crate::frontend::tui) fn layout(&mut self, area: Rect, open: bool, now: Instant) {
        let resized = self.area != area;
        if resized {
            self.reset_drag();
        }
        self.area = area;
        if area.width <= NARROW || area.is_empty() {
            self.width = 0;
            self.slide = None;
            self.divider = None;
            return;
        }
        let available = area.width - 1;
        let target = if open {
            let width = match self.ratio {
                None => super::welcome_width() + 2 * surface::OUTER_PAD_X,
                Some((columns, total)) => {
                    let total = u32::from(total);
                    ((u32::from(columns) * u32::from(available) + total / 2) / total) as u16
                }
            };
            width.clamp(MIN_SIDE, available - MIN_MAIN)
        } else {
            0
        };
        if (resized && self.visible()) || self.dragging {
            self.width = target;
            self.slide = None;
        } else {
            self.width = panel::Slide::advance(&mut self.slide, self.width, target, now);
        }
        self.divider = (self.width > 0).then(|| area.right() - self.width - 1);
    }

    pub(in crate::frontend::tui) fn paint(
        &mut self,
        frame: &mut Paint<'_>,
        main: &mut TuiState,
        side: &mut TuiState,
        side_focused: bool,
    ) {
        let area = frame.area();
        self.side_focused = side_focused;
        let mut left = area;
        let mut right = area;
        if let Some(x) = self.divider {
            left.width = x - area.x;
            right.x = x + 1;
            right.width = self.width;
            let divider = Rect::new(x, area.y, 1, area.height);
            let theme = main.theme();
            frame.render_widget(Block::new().style(theme.app_style()), divider);
            panel::draw_divider(frame, divider, theme, self.dragging, false);
        } else if side_focused && area.width <= NARROW {
            left = Rect::default();
        } else {
            right = Rect::default();
        }
        self.close_button = if right.width >= 5 && !right.is_empty() {
            Rect::new(right.right() - 4, right.y, 3, 1)
        } else {
            Rect::default()
        };
        let main_hint = (right.is_empty() && waiting(side)).then_some(SIDE);
        let side_hint = (left.is_empty() && waiting(main)).then_some(MAIN);
        self.paint_pane(frame, main, left, MAIN, !side_focused, main_hint);
        self.paint_pane(frame, side, right, SIDE, side_focused, side_hint);
    }

    fn paint_pane(
        &self,
        frame: &mut Paint<'_>,
        state: &mut TuiState,
        area: Rect,
        title: &str,
        focused: bool,
        hidden_waiting: Option<&str>,
    ) {
        let (body, header) = StatusPosition::Top.split(area);
        if !header.is_empty() {
            let theme = state.theme();
            frame.render_widget(Block::new().style(theme.app_style()), header);
            let style = if focused {
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.muted_text)
            };
            let mut line = Line::from(Span::styled(state.t(title), style));
            if let Some(other) = hidden_waiting {
                line.spans.push(Span::styled(
                    format!("  {} {}", state.t(other), state.t("side.waiting")),
                    Style::default().fg(theme.notice),
                ));
            } else if !focused && waiting(state) {
                line.spans.push(Span::styled(
                    format!("  {}", state.t("side.waiting")),
                    Style::default().fg(theme.notice),
                ));
            }
            let mut label = header;
            if state.is_side && !self.close_button.is_empty() {
                frame.render_widget(Line::styled(" × ", style), self.close_button);
                label.width = self.close_button.x - label.x;
            }
            let pad = surface::OUTER_PAD_X.min(label.width.saturating_sub(line.width() as u16));
            frame.render_widget(
                line,
                Rect::new(label.x + pad, label.y, label.width - pad, 1),
            );
        }
        let body = if self.animating() && body.width < 12 {
            frame.render_widget(Block::new().style(state.theme().app_style()), body);
            Rect::default()
        } else {
            body
        };
        super::paint(
            &mut frame.pane(body, focused, self.dragging || self.animating()),
            state,
        );
    }

    pub(in crate::frontend::tui) fn close_clicked(&self, mouse: MouseEvent) -> bool {
        !self.dragging
            && mouse.kind == MouseEventKind::Down(MouseButton::Left)
            && self.close_button.contains((mouse.column, mouse.row).into())
    }

    pub(in crate::frontend::tui) fn side_at(&self, column: u16) -> bool {
        self.divider.map_or(self.side_focused, |x| column > x)
    }

    pub(in crate::frontend::tui) fn handle_divider(&mut self, mouse: MouseEvent) -> bool {
        let Some(divider) = self.divider else {
            return false;
        };
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left)
                if mouse.column == divider
                    && self.area.contains((mouse.column, mouse.row).into()) =>
            {
                if self.animating() {
                    self.ratio = Some((self.width, self.area.width - 1));
                }
                self.dragging = true;
            }
            MouseEventKind::Drag(MouseButton::Left) | MouseEventKind::Up(MouseButton::Left)
                if self.dragging =>
            {
                let width = self.area.width - 1;
                let columns = mouse
                    .column
                    .saturating_sub(self.area.x)
                    .clamp(MIN_MAIN, width - MIN_SIDE);
                self.width = width - columns;
                self.ratio = Some((self.width, width));
                self.dragging = matches!(mouse.kind, MouseEventKind::Drag(_));
            }
            _ => return false,
        }
        true
    }

    pub(in crate::frontend::tui) fn reset_drag(&mut self) {
        self.dragging = false;
        self.close_button = Rect::default();
    }
}

fn waiting(state: &TuiState) -> bool {
    state.pending_permission.is_some() || state.pending_question.is_some()
}

#[cfg(test)]
#[path = "../../../../tests/internal/frontend/tui/render/side/side_tests.rs"]
mod tests;
