use std::time::Instant;

use crate::frontend::tui::{assistant_fade::faded_style, skin::panel::Slide};
use ratatui::text::Line;

#[derive(Debug, Clone)]
pub(super) struct Fold {
    pub summary: usize,
    pub revision: u64,
    pub opening: bool,
    slide: Option<Slide>,
    progress: u16,
    spans: Vec<Span>,
}

#[derive(Debug, Clone)]
struct Span {
    start: usize,
    end: usize,
    before: usize,
}

impl Span {
    fn through(&self) -> usize {
        self.before + (self.end - self.start)
    }
}

impl Fold {
    pub fn start(
        previous: Option<Self>,
        summary: usize,
        revision: u64,
        opening: bool,
        now: Instant,
    ) -> Self {
        let mut fold = previous
            .filter(|fold| fold.summary == summary)
            .unwrap_or(Self {
                summary,
                revision,
                opening,
                slide: None,
                progress: if opening { 0 } else { u16::MAX },
                spans: Vec::new(),
            });
        fold.revision = revision;
        fold.opening = opening;
        fold.advance(now);
        fold
    }

    pub fn advance(&mut self, now: Instant) -> bool {
        let target = if self.opening { u16::MAX } else { 0 };
        self.progress = Slide::advance(&mut self.slide, self.progress, target, now);
        self.slide.is_some()
    }

    pub fn reset_rows(&mut self) {
        self.spans.clear();
    }

    pub fn add_rows(&mut self, start: usize, end: usize) {
        if let Some(last) = self.spans.last_mut()
            && last.end == start
        {
            last.end = end;
        } else {
            let before = self.spans.last().map_or(0, Span::through);
            self.spans.push(Span { start, end, before });
        }
    }

    fn fraction(&self) -> f32 {
        f32::from(self.progress) / f32::from(u16::MAX)
    }

    pub fn hidden(&self) -> usize {
        let rows = self.spans.last().map_or(0, Span::through);
        let remaining = f64::from(u16::MAX - self.progress) / f64::from(u16::MAX);
        (rows as f64 * remaining).round() as usize
    }

    // 用户命令和错误行可能把同一回合的过程分成多段。
    pub fn for_each_range(&self, start: usize, end: usize, mut emit: impl FnMut(usize, usize)) {
        let hidden = self.hidden();
        let mut source = self.source_row(start);
        let mut left = end.saturating_sub(start);
        let first = self.spans.partition_point(|span| span.start <= source);
        for span in &self.spans[first..] {
            if span.before >= hidden || span.start >= source + left {
                break;
            }
            emit(source, span.start);
            left -= span.start - source;
            source = span.start + (hidden - span.before).min(span.end - span.start);
        }
        if left > 0 {
            emit(source, source + left);
        }
    }

    pub fn fade(&self, lines: &mut [Line<'_>], scroll: usize, backdrop: (u8, u8, u8)) {
        let weight = 0.35 + 0.65 * self.fraction();
        for (offset, line) in lines.iter_mut().enumerate() {
            let row = self.source_row(scroll + offset);
            let i = self.spans.partition_point(|span| span.end <= row);
            if self.spans.get(i).is_some_and(|span| span.start <= row) {
                for span in &mut line.spans {
                    span.style = faded_style(span.style, backdrop, weight);
                }
            }
        }
    }

    pub fn source_row(&self, row: usize) -> usize {
        let n = self
            .spans
            .partition_point(|span| span.start - span.before <= row);
        row + self.spans[..n]
            .last()
            .map_or(0, |span| self.hidden().min(span.through()))
    }

    pub fn display_row(&self, row: usize) -> usize {
        let n = self.spans.partition_point(|span| span.start <= row);
        row - self.spans[..n].last().map_or(0, |span| {
            self.hidden()
                .min(span.before + (row.min(span.end) - span.start))
        })
    }
}
