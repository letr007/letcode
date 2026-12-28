use super::{
    PreviewCache,
    capability::{self, Protocol},
    kitty, sixel,
};
use crate::frontend::tui::{FrameComposition, transcript_ratatui::leading_cells_intersecting};
use ratatui::{
    backend::{Backend, CrosstermBackend},
    buffer::{Buffer, Cell},
    layout::Rect,
};
use std::{
    collections::HashSet,
    io::{self, Write},
};

#[derive(Clone, Copy, PartialEq, Eq)]
struct Tile {
    number: u32,
    area: Rect,
    source: (u32, u32, u32, u32),
}

pub(crate) struct Graphics {
    protocol: Option<Protocol>,
    measured_cell: Option<(u16, u16)>,
    dimensions: Option<Rect>,
    pub(crate) cache: PreviewCache,
    uploaded: HashSet<u32>,
    visible: Vec<Tile>,
    resized: bool,
}

pub(crate) struct Plan {
    restore: Vec<((u16, u16), Cell)>,
    tiles: Vec<Tile>,
}

impl Graphics {
    pub(crate) fn new(
        workspace: &std::path::Path,
        protocol: Option<Protocol>,
        measured_cell: Option<(u16, u16)>,
    ) -> Self {
        Self {
            protocol,
            measured_cell,
            dimensions: None,
            cache: PreviewCache::new(workspace),
            uploaded: HashSet::new(),
            visible: Vec::new(),
            resized: false,
        }
    }

    pub(crate) fn begin_frame(&mut self, area: Rect) -> bool {
        let Some(protocol) = self.protocol else {
            return false;
        };
        self.resized = self.dimensions != Some(area);
        self.dimensions = Some(area);
        let cell = if self.resized {
            capability::cell_size(protocol, self.measured_cell).unwrap_or_default()
        } else {
            self.cache.cell
        };
        self.cache.begin_frame(cell);
        cell != (0, 0)
    }

    pub(crate) fn plan(&self, frame: &FrameComposition, buffer: &Buffer) -> Plan {
        let (cw, ch) = self.cache.cell;
        let px = |n: u16| u32::from(n) * u32::from(cw);
        let py = |n: u16| u32::from(n) * u32::from(ch);
        let tiles: Vec<_> = frame
            .images
            .iter()
            .filter_map(|image| {
                let area = image.area;
                let mut height = py(area.height);
                if self.protocol == Some(Protocol::Sixel) {
                    // 终端用完整的六像素带判断滚屏，末带不能超出屏幕。
                    let available = py(buffer.area.bottom() - area.y);
                    height = height.min(available / 6 * 6);
                    if height == 0 {
                        return None;
                    }
                }
                Some(Tile {
                    number: self.cache.find(&image.id, image.size)?,
                    area,
                    source: (
                        px(image.offset.0),
                        py(image.offset.1),
                        px(area.width),
                        height,
                    ),
                })
            })
            .collect();
        let mut restore = Vec::new();
        if self.protocol == Some(Protocol::Sixel) && (self.resized || self.visible != tiles) {
            for old in &self.visible {
                if !self.resized && tiles.contains(old) {
                    continue;
                }
                let area = old.area.intersection(buffer.area);
                for y in area.y..area.bottom() {
                    restore.extend(leading_cells_intersecting(buffer, area.x, area.right(), y));
                }
            }
        }
        Plan { restore, tiles }
    }

    pub(crate) fn restore<W: Write>(
        backend: &mut CrosstermBackend<W>,
        plan: &Plan,
    ) -> io::Result<()> {
        if !plan.restore.is_empty() {
            backend.draw(plan.restore.iter().map(|((x, y), cell)| (*x, *y, cell)))?;
        }
        Ok(())
    }

    pub(crate) fn commit(&mut self, out: &mut impl Write, plan: Plan) -> io::Result<()> {
        let Some(protocol) = self.protocol else {
            return Ok(());
        };
        if protocol == Protocol::Kitty {
            for id in self
                .uploaded
                .iter()
                .copied()
                .filter(|id| self.cache.pixels(*id).is_none())
            {
                kitty::release(out, id)?;
            }
            self.uploaded.retain(|id| self.cache.pixels(*id).is_some());
        }
        if !self.resized && plan.tiles == self.visible {
            return Ok(());
        }
        if protocol == Protocol::Kitty {
            for (i, old) in self.visible.iter().enumerate() {
                if self.uploaded.contains(&old.number)
                    && (self.resized || plan.tiles.get(i) != Some(old))
                {
                    kitty::remove(out, old.number, i as u32 + 1)?;
                }
            }
        }
        for (i, tile) in plan.tiles.iter().enumerate() {
            let pixels = self.cache.pixels(tile.number).unwrap();
            match protocol {
                Protocol::Kitty => {
                    if !self.resized && self.visible.get(i) == Some(tile) {
                        continue;
                    }
                    if self.uploaded.insert(tile.number) {
                        kitty::upload(out, tile.number, pixels)?;
                    }
                    kitty::place(out, tile.number, i as u32 + 1, tile.area, tile.source)?;
                }
                Protocol::Sixel => {
                    if self.resized || !self.visible.contains(tile) {
                        sixel::draw(out, tile.area, pixels, tile.source)?;
                    }
                }
            }
        }
        self.visible = plan.tiles;
        Ok(())
    }

    pub(crate) fn release(&mut self, out: &mut impl Write) -> io::Result<()> {
        for number in self.uploaded.drain() {
            kitty::release(out, number)?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../../../tests/internal/frontend/tui/graphics/output_tests.rs"]
mod tests;
