use std::time::Instant;

use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use ratatui::{layout::Rect, widgets::Block};

use crate::frontend::tui::{
    Paint,
    skin::{
        panel,
        side::{SideRegions, SideStyle},
    },
    state::TuiState,
};

#[derive(Default)]
pub(in crate::frontend::tui) struct Split {
    area: Rect,
    style: SideStyle,
    regions: SideRegions,
    ratio: Option<(u16, u16)>,
    extent: u16,
    slide: Option<panel::Slide>,
    dragging: bool,
    close_button: Rect,
}

impl Split {
    pub(in crate::frontend::tui) fn animating(&self) -> bool {
        self.slide.is_some()
    }

    pub(in crate::frontend::tui) fn visible(&self) -> bool {
        self.extent > 0 || self.animating()
    }

    pub(in crate::frontend::tui) fn layout(
        &mut self,
        area: Rect,
        style: SideStyle,
        open: bool,
        now: Instant,
    ) {
        let changed = self.style != style;
        let resized = self.area != area;
        if changed || resized {
            self.reset_drag();
        }
        if changed {
            self.ratio = None;
        }
        self.style = style;
        self.area = area;
        let requested = self.ratio.map(|(extent, total)| {
            let total = u32::from(total);
            ((u32::from(extent) * u32::from(style.available(area)) + total / 2) / total) as u16
        });
        let size = style.extent(area, requested);
        let target = if open { size } else { 0 };
        if size == 0 || ((resized || changed) && self.visible()) || self.dragging {
            self.extent = target;
            self.slide = None;
        } else {
            self.extent = panel::Slide::advance(&mut self.slide, self.extent, target, now);
        }
    }

    pub(in crate::frontend::tui) fn paint(
        &mut self,
        frame: &mut Paint<'_>,
        main: &mut TuiState,
        side: &mut TuiState,
        side_focused: bool,
    ) {
        let regions = self.style.regions(self.area, self.extent, side_focused);
        self.regions = regions;
        self.style
            .draw_divider(frame, regions.divider, main.theme(), self.dragging);
        let main_hint = regions.side.is_empty() && waiting(side);
        let side_hint = regions.main.is_empty() && waiting(main);
        self.paint_pane(frame, main, regions.main, !side_focused, main_hint);
        self.close_button = self.paint_pane(frame, side, regions.side, side_focused, side_hint);
    }

    fn paint_pane(
        &self,
        frame: &mut Paint<'_>,
        state: &mut TuiState,
        area: Rect,
        focused: bool,
        hidden_waiting: bool,
    ) -> Rect {
        let pane = self
            .style
            .draw_pane(frame, area, state, focused, hidden_waiting);
        let body = if self.animating() && pane.body.width < 12 {
            frame.render_widget(Block::new().style(state.theme().app_style()), pane.body);
            Rect::default()
        } else {
            pane.body
        };
        super::paint(
            &mut frame.pane(body, focused, self.dragging || self.animating()),
            state,
        );
        pane.close
    }

    pub(in crate::frontend::tui) fn close_clicked(&self, mouse: MouseEvent) -> bool {
        !self.dragging
            && mouse.kind == MouseEventKind::Down(MouseButton::Left)
            && self.close_button.contains((mouse.column, mouse.row).into())
    }

    pub(in crate::frontend::tui) fn side_at(&self, column: u16, row: u16) -> bool {
        self.regions.side.contains((column, row).into())
    }

    pub(in crate::frontend::tui) fn handle_divider(&mut self, mouse: MouseEvent) -> bool {
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left)
                if self
                    .regions
                    .divider
                    .contains((mouse.column, mouse.row).into()) =>
            {
                if self.animating() {
                    self.ratio = Some((self.extent, self.style.available(self.area)));
                }
                self.dragging = true;
            }
            MouseEventKind::Drag(MouseButton::Left) | MouseEventKind::Up(MouseButton::Left)
                if self.dragging =>
            {
                let size = self.style.extent_at(self.area, mouse.column, mouse.row);
                self.ratio = Some((size, self.style.available(self.area)));
                self.extent = size;
                self.dragging = matches!(mouse.kind, MouseEventKind::Drag(_));
            }
            _ => return false,
        }
        true
    }

    pub(in crate::frontend::tui) fn reset_drag(&mut self) {
        self.dragging = false;
        self.close_button = Rect::default();
        self.regions = SideRegions::default();
    }
}

fn waiting(state: &TuiState) -> bool {
    state.pending_permission.is_some() || state.pending_question.is_some()
}

#[cfg(test)]
#[path = "../../../../tests/internal/frontend/tui/render/side/side_tests.rs"]
mod tests;
