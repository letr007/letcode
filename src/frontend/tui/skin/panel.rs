use std::time::{Duration, Instant};

use crate::frontend::tui::Paint;
use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;

use crate::frontend::tui::{components::layout::SidebarSide, theme::Theme};

const DURATION: Duration = Duration::from_millis(180);
const MIN_WIDTH: u16 = 24;
const SNAP: u16 = MIN_WIDTH / 2;
const DOUBLE_CLICK: Duration = Duration::from_millis(400);

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PanelSize {
    columns: u16,
    terminal_width: std::num::NonZeroU16,
}

impl PanelSize {
    fn scaled(self, width: u16) -> u16 {
        let total = u64::from(self.terminal_width.get());
        let columns = (u64::from(self.columns) * u64::from(width) + total / 2) / total;
        columns.clamp(u64::from(MIN_WIDTH), u64::from(max_width(width))) as u16
    }
}

fn max_width(width: u16) -> u16 {
    (width / 2).min(width.saturating_sub(64))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Slide {
    start: Instant,
    from: u16,
    to: u16,
}

impl Slide {
    fn sample(self, now: Instant) -> u16 {
        let t = (now.saturating_duration_since(self.start).as_secs_f64() / DURATION.as_secs_f64())
            .min(1.0);
        let progress = t * t * (3.0 - 2.0 * t);
        let from = f64::from(self.from);
        (from + (f64::from(self.to) - from) * progress).round() as u16
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Geometry {
    area: Rect,
    side: SidebarSide,
    default_width: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Drag {
    column: u16,
    width: u16,
    moved: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelAction {
    Press(u16),
    Move(u16),
    Release(u16),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Panel {
    pub preferred: Option<PanelSize>,
    geometry: Option<Geometry>,
    width: u16,
    slide: Option<Slide>,
    drag: Option<Drag>,
    last_click: Option<(Instant, u16)>,
}

impl Panel {
    pub fn in_motion(&self) -> bool {
        self.slide.is_some() || self.drag.is_some()
    }

    pub fn animating(&self) -> bool {
        self.slide.is_some()
    }

    pub fn cancel_drag(&mut self) {
        self.drag = None;
        self.last_click = None;
    }

    pub fn suspend(&mut self) {
        *self = Self {
            preferred: self.preferred,
            ..Self::default()
        };
    }

    pub(super) fn layout(
        &mut self,
        area: Rect,
        side: SidebarSide,
        default_width: u16,
        open: bool,
        now: Instant,
    ) -> u16 {
        let geometry = Geometry {
            area,
            side,
            default_width,
        };
        let target = if open {
            self.preferred
                .map_or(default_width, |size| size.scaled(area.width))
        } else {
            0
        };
        if self.geometry != Some(geometry) {
            self.suspend();
            self.geometry = Some(geometry);
            self.width = target;
        } else if self.drag.is_none() {
            if self.slide.map_or(self.width, |slide| slide.to) != target {
                self.slide = (self.width != target).then_some(Slide {
                    start: now,
                    from: self.width,
                    to: target,
                });
            }
            if let Some(slide) = self.slide {
                self.width = slide.sample(now);
                if now.saturating_duration_since(slide.start) >= DURATION {
                    self.slide = None;
                } else if target > 0 {
                    self.width = self.width.max(1);
                }
            }
        }
        self.width
    }

    fn divider(&self) -> Option<Rect> {
        let Geometry { area, side, .. } = self.geometry?;
        let offset = self.width.max(1);
        let x = match side {
            SidebarSide::Left => area.x + offset - 1,
            SidebarSide::Right => area.right() - offset,
        };
        Some(Rect::new(x, area.y, 1, area.height))
    }

    pub(super) fn draw_divider(&self, frame: &mut Paint<'_>, theme: Theme) {
        let Some(divider) = self.divider() else {
            return;
        };
        let active = self.drag.is_some();
        let color = if active { theme.accent } else { theme.border };
        for row in divider.top()..divider.bottom() {
            let grip = row.abs_diff(divider.y + divider.height / 2) <= 1;
            if self.width == 0 && !grip {
                continue;
            }
            let glyph = if active {
                "┃"
            } else if grip {
                "┆"
            } else {
                "│"
            };
            frame.buffer_mut()[(divider.x, row)]
                .set_symbol(glyph)
                .set_fg(color);
        }
    }

    pub fn mouse_action(&self, mouse: MouseEvent) -> Option<PanelAction> {
        let col = mouse.column;
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left)
                if self.divider()?.contains((col, mouse.row).into()) =>
            {
                Some(PanelAction::Press(col))
            }
            MouseEventKind::Drag(MouseButton::Left) if self.drag.is_some() => {
                Some(PanelAction::Move(col))
            }
            MouseEventKind::Up(MouseButton::Left) if self.drag.is_some() => {
                Some(PanelAction::Release(col))
            }
            _ => None,
        }
    }

    pub fn apply(&mut self, action: PanelAction, now: Instant) -> Option<bool> {
        let geometry = self.geometry?;
        match action {
            PanelAction::Press(column) => {
                self.drag = Some(Drag {
                    column,
                    width: self.width,
                    moved: false,
                });
                self.slide = None;
                None
            }
            PanelAction::Move(column) | PanelAction::Release(column) => {
                let drag = self.drag.as_mut()?;
                let delta = match geometry.side {
                    SidebarSide::Left => i32::from(column) - i32::from(drag.column),
                    SidebarSide::Right => i32::from(drag.column) - i32::from(column),
                };
                drag.moved |= delta != 0;
                if drag.moved {
                    self.width = (i32::from(drag.width.max(1)) + delta)
                        .clamp(0, i32::from(max_width(geometry.area.width)))
                        as u16;
                }
                if matches!(action, PanelAction::Move(_)) {
                    return None;
                }
                let moved = drag.moved;
                self.drag = None;
                let last_click = self.last_click.take();
                if !moved {
                    if last_click.is_some_and(|(at, col)| {
                        col == column && now.saturating_duration_since(at) <= DOUBLE_CLICK
                    }) {
                        self.preferred = None;
                        return Some(true);
                    }
                    self.last_click = Some((now, column));
                    return None;
                }
                if self.width < SNAP {
                    return Some(false);
                }
                self.preferred = Some(PanelSize {
                    columns: self.width.max(MIN_WIDTH),
                    terminal_width: std::num::NonZeroU16::new(geometry.area.width)?,
                });
                Some(true)
            }
        }
    }
}

#[cfg(test)]
#[path = "../../../../tests/internal/frontend/tui/skin/panel_tests.rs"]
mod tests;
