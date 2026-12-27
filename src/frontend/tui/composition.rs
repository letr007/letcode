use ratatui::{
    Frame,
    buffer::Buffer,
    layout::Rect,
    widgets::{Clear, Widget},
};

use super::graphics::PreviewSource;
use super::{graphics::PreviewCache, transcript_ratatui::HyperlinkCell};
use crate::projection::user_content::UserAttachment;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ImagePlacement {
    pub id: String,
    pub area: Rect,
    pub size: (u16, u16),
    pub offset: (u16, u16),
}

impl ImagePlacement {
    fn fragment(&self, area: Rect) -> Self {
        Self {
            id: self.id.clone(),
            size: self.size,
            offset: (
                self.offset.0 + (area.x - self.area.x),
                self.offset.1 + (area.y - self.area.y),
            ),
            area,
        }
    }
}

#[derive(Default)]
pub struct FrameComposition {
    pub(super) images: Vec<ImagePlacement>,
    pub(super) links: Vec<HyperlinkCell>,
}

impl FrameComposition {
    fn clear(&mut self, area: Rect) {
        self.links.retain(|link| !area.intersects(link.area()));
        for i in (0..self.images.len()).rev() {
            let a = self.images[i].area;
            let cut = a.intersection(area);
            if cut.is_empty() {
                continue;
            }
            let image = self.images.swap_remove(i);
            for part in [
                Rect::new(a.x, a.y, a.width, cut.y - a.y),
                Rect::new(a.x, cut.bottom(), a.width, a.bottom() - cut.bottom()),
                Rect::new(a.x, cut.y, cut.x - a.x, cut.height),
                Rect::new(cut.right(), cut.y, a.right() - cut.right(), cut.height),
            ] {
                if !part.is_empty() {
                    self.images.push(image.fragment(part));
                }
            }
        }
    }
}

pub struct Paint<'a> {
    buffer: &'a mut Buffer,
    composition: &'a mut FrameComposition,
    cache: Option<&'a mut PreviewCache>,
    area: Rect,
    pub(super) pane_focus: Option<bool>,
    pub(super) resizing: bool,
}

impl<'a> Paint<'a> {
    pub fn new(frame: &'a mut Frame<'_>, composition: &'a mut FrameComposition) -> Self {
        *composition = FrameComposition::default();
        Self {
            area: frame.area(),
            buffer: frame.buffer_mut(),
            composition,
            cache: None,
            pane_focus: None,
            resizing: false,
        }
    }

    pub(super) fn with_cache(mut self, cache: &'a mut PreviewCache) -> Self {
        self.cache = Some(cache);
        self
    }

    pub(super) fn pane(&mut self, area: Rect, focused: bool, resizing: bool) -> Paint<'_> {
        Paint {
            area,
            buffer: self.buffer,
            composition: self.composition,
            cache: self.cache.as_deref_mut(),
            pane_focus: Some(focused),
            resizing,
        }
    }

    pub(super) fn focused(&self) -> bool {
        self.pane_focus.unwrap_or(true)
    }

    pub fn area(&self) -> Rect {
        self.area
    }

    pub fn buffer_mut(&mut self) -> &mut Buffer {
        self.buffer
    }

    pub fn render_widget(&mut self, widget: impl Widget, area: Rect) {
        let area = self.area.intersection(area);
        if !area.is_empty() {
            widget.render(area, self.buffer);
        }
    }

    /// 不透明浮层先清空覆盖区域，包括字符以外的内容。
    pub fn clear(&mut self, area: Rect) {
        let area = self.area().intersection(area);
        if area.is_empty() {
            return;
        }
        self.composition.clear(area);
        self.render_widget(Clear, area);
    }

    pub fn image(
        &mut self,
        attachment: &UserAttachment,
        area: Rect,
        size: (u16, u16),
        offset: (u16, u16),
    ) {
        self.place(PreviewSource::Attachment(attachment), area, size, offset);
    }

    pub(super) fn workspace_image(
        &mut self,
        path: &str,
        area: Rect,
        size: (u16, u16),
        offset: (u16, u16),
    ) {
        self.place(PreviewSource::Workspace(path), area, size, offset);
    }

    fn place(
        &mut self,
        source: PreviewSource<'_>,
        area: Rect,
        size: (u16, u16),
        offset: (u16, u16),
    ) {
        let clipped = area.intersection(self.area());
        if clipped.is_empty() {
            return;
        }
        self.clear(clipped);
        let id = source.id();
        if let Some(cache) = &mut self.cache {
            cache.request(&id, source, size);
        }
        self.composition.images.push(ImagePlacement {
            id,
            area: clipped,
            size,
            offset: (
                offset.0 + (clipped.x - area.x),
                offset.1 + (clipped.y - area.y),
            ),
        });
    }

    pub fn links(&mut self, links: Vec<HyperlinkCell>) {
        self.composition.links.extend(links);
    }
}

#[cfg(test)]
pub(super) fn paint_test(draw: impl FnOnce(&mut Paint<'_>)) -> impl FnOnce(&mut Frame<'_>) {
    move |frame| draw(&mut Paint::new(frame, &mut FrameComposition::default()))
}

#[cfg(test)]
#[path = "../../../tests/internal/frontend/tui/composition/composition_tests.rs"]
mod tests;
