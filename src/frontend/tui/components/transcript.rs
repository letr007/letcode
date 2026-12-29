//! Render the active `Timeline` into the terminal frame.
//!
//! The terminal-facing transcript component: takes the already model-ized
//! `Timeline` plus markdown/theme, and draws the transcript viewport to the
//! `Paint`. Layout primitives come from `transcript_render` via the
//! `transcript_ratatui` bridge; the model itself comes from
//! `transcript_read_model`.

mod fold;

use fold::Fold;
use unicode_segmentation::UnicodeSegmentation;

use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, Paragraph},
};

use crate::frontend::command::{ThoughtsDisplayMode, ToolsDisplayMode};
use crate::frontend::tui::{
    Paint,
    assistant_fade::{self, AssistantFade},
    graphics,
    i18n::Translator,
    markdown::{MarkdownRenderOptions, StreamingMarkdownRenderer, render_markdown_document},
    measure::{display_width, wrap_text_to_width, wrap_text_to_width_with_offsets},
    scrollbar::ScrollbarGeometry,
    surface,
    theme::Theme,
    timeline::{
        ErrorView, MessageView, PermissionPromptStatus, PermissionView, ReasoningView,
        TimelineItem, ToolExecutionStatus, ToolView,
    },
    transcript_ratatui,
    transcript_render::{
        Break, Component, CopyJoin, Document, Line as RenderLine, SourceRange, Span as RenderSpan,
        inclusive_grapheme_bounds,
    },
};
use crate::projection::user_content::UserAttachment;
use crate::session::subagent::try_parse_structured_subagent_result;

use super::super::state::{AttachmentNumbering, AttachmentOrdinal, TextSelection, TuiState};
use super::super::timeline::Timeline;
use super::{
    composer::one_line_snippet, delegation_card, historian_report, reviewer_cards,
    structured_subagent, todo_card, tool_card,
};

pub struct TranscriptView<'a> {
    pub timeline: &'a Timeline,
    closing: Option<usize>,
    pub model_label: &'a str,
    pub thoughts_display: ThoughtsDisplayMode,
    pub tools_display: ToolsDisplayMode,
    pub translator: Translator,
    reviewer_view: bool,
    historian_view: Option<historian_report::ReportOptions>,
    status_spinner_frame: usize,
    tool_output_expanded: bool,
    tool_output_overrides: &'a std::collections::HashMap<String, bool>,
    expanded_tool_groups: &'a std::collections::HashSet<String>,
    reasoning_toggles: &'a std::collections::HashSet<u64>,
    terminal_bg: Option<crate::frontend::tui::terminal_bg::Rgb>,
}

impl<'a> TranscriptView<'a> {
    pub fn new(state: &'a TuiState) -> Self {
        let (agent, model) = state.child_presentation().unwrap_or_default();
        Self {
            timeline: state.active_timeline(),
            closing: None,
            model_label: model.unwrap_or(&state.model_label),
            thoughts_display: state.thoughts_display,
            tools_display: state.tools_display,
            translator: state.translator(),
            reviewer_view: agent == "reviewer",
            historian_view: (agent == "historian").then_some(state.historian_report_options),
            status_spinner_frame: state.status_spinner_frame,
            tool_output_expanded: state.tool_output_expanded,
            tool_output_overrides: &state.tool_output_overrides,
            expanded_tool_groups: &state.expanded_tool_groups,
            reasoning_toggles: &state.reasoning_display_overrides,
            terminal_bg: state.terminal_background(),
        }
    }

    pub fn tool_output_is_expanded(&self, call_id: &str) -> bool {
        self.tool_output_overrides
            .get(call_id)
            .copied()
            .unwrap_or_else(|| {
                self.tool_output_expanded
                    || (self.tools_display == ToolsDisplayMode::Result
                        && self.timeline.is_file_change(call_id))
            })
    }
}

#[derive(Debug, Clone, Default)]
pub struct TranscriptRenderCache {
    fold: Option<Fold>,
    width: Option<usize>,
    viewport: Rect,
    panel_in_motion: bool,
    theme: Option<Theme>,
    timeline_cache_id: Option<u64>,
    row_metadata_revision: Option<u64>,
    animated_items: Vec<usize>,
    total_rows: Option<usize>,
    entries: Vec<TranscriptRenderCacheEntry>,
    graphics_enabled: bool,
    thumbnails: Vec<Vec<Thumbnail>>,
    row_starts: Vec<usize>,
    row_counts: Vec<usize>,
    last_animation_frame: usize,
    live_render_frames: Vec<Option<usize>>,
    reasoning_toggleable: Vec<bool>,
    tool_group_headers: std::collections::HashMap<usize, ToolGroup>,
    #[cfg(test)]
    row_count_rebuilds: usize,
    /// Characters of assistant text handed to the markdown renderer.
    #[cfg(test)]
    assistant_markdown_chars: usize,
    streaming_markdown: Option<StreamingMarkdownSlot>,
}

#[derive(Debug, Clone)]
struct StreamingMarkdownSlot {
    item_index: usize,
    width: usize,
    theme: Theme,
    renderer: StreamingMarkdownRenderer,
}

impl TranscriptRenderCache {
    pub(crate) fn start_fold(
        &mut self,
        index: usize,
        revision: u64,
        opening: bool,
        now: std::time::Instant,
    ) {
        self.fold = Some(Fold::start(self.fold.take(), index, revision, opening, now));
    }

    pub(crate) fn folding(&self) -> bool {
        self.fold.is_some()
    }

    pub(crate) fn advance_fold(&mut self, now: std::time::Instant) -> usize {
        let Some(fold) = &mut self.fold else { return 0 };
        let before = fold.hidden();
        let moving = fold.advance(now);
        let revealed = before.saturating_sub(fold.hidden());
        if !moving {
            if !fold.opening {
                self.row_metadata_revision = None;
            }
            self.fold = None;
        }
        revealed
    }

    pub(crate) fn source_row(&self, row: usize) -> usize {
        self.fold.as_ref().map_or(row, |fold| fold.source_row(row))
    }

    fn display_row(&self, row: usize) -> usize {
        self.fold.as_ref().map_or(row, |fold| fold.display_row(row))
    }

    pub(crate) fn folded_lines(&self, index: usize) -> usize {
        self.fold
            .as_ref()
            .zip(self.row_starts.get(index))
            .map_or(0, |(fold, &start)| {
                fold.source_row(fold.display_row(start)) - start
            })
    }

    pub fn clear(&mut self) {
        self.fold = None;
        self.width = None;
        self.viewport = Rect::default();
        self.panel_in_motion = false;
        self.theme = None;
        self.timeline_cache_id = None;
        self.row_metadata_revision = None;
        self.animated_items.clear();
        self.total_rows = None;
        self.entries.clear();
        self.graphics_enabled = false;
        self.thumbnails.clear();
        self.row_starts.clear();
        self.row_counts.clear();
        self.live_render_frames.clear();
        self.reasoning_toggleable.clear();
        self.tool_group_headers.clear();
        self.streaming_markdown = None;
    }

    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.width.is_none()
            && self.viewport.is_empty()
            && !self.panel_in_motion
            && self.theme.is_none()
            && self.timeline_cache_id.is_none()
            && self.row_metadata_revision.is_none()
            && self.total_rows.is_none()
            && self.entries.is_empty()
            && self.thumbnails.is_empty()
            && self.row_starts.is_empty()
            && self.row_counts.is_empty()
            && self.live_render_frames.is_empty()
            && self.reasoning_toggleable.is_empty()
            && self.tool_group_headers.is_empty()
            && self.streaming_markdown.is_none()
    }

    pub(crate) fn prepare(
        &mut self,
        width: usize,
        theme: Theme,
        timeline_cache_id: u64,
        graphics_enabled: bool,
    ) -> bool {
        let reflow = self.width.is_some()
            && (self.width != Some(width) || self.graphics_enabled != graphics_enabled);
        if self.width != Some(width)
            || self.graphics_enabled != graphics_enabled
            || self.theme != Some(theme)
            || self.timeline_cache_id != Some(timeline_cache_id)
        {
            self.clear();
            self.width = Some(width);
            self.graphics_enabled = graphics_enabled;
            self.theme = Some(theme);
            self.timeline_cache_id = Some(timeline_cache_id);
        }
        reflow
    }

    fn reading_anchor(&self, scroll_from_bottom: usize) -> Option<(usize, usize, usize)> {
        let top = crate::frontend::tui::measure::resolved_scroll_offset(
            self.display_row(self.total_rows?),
            self.viewport.height,
            scroll_from_bottom,
            false,
        );
        transcript_viewport_ranges(self, self.viewport.height, top)
            .into_iter()
            .find_map(|range| match range {
                TranscriptViewportRange::Item {
                    index, line_start, ..
                } => Some((
                    index,
                    line_start,
                    self.display_row(self.row_starts[index]).saturating_sub(top),
                )),
                _ => None,
            })
    }

    /// 获取缓存条目的引用（用于文本选择）
    pub fn entries(&self) -> &[TranscriptRenderCacheEntry] {
        &self.entries
    }

    pub(crate) fn item_at_row(&self, row: usize) -> Option<usize> {
        self.row_starts
            .partition_point(|&start| start <= row)
            .checked_sub(1)
    }

    pub(crate) fn tool_group_click(&self, index: usize, line: usize) -> Option<usize> {
        let group = self.tool_group_headers.get(&index)?;
        (line == 0 || !group.expanded).then_some(group.first)
    }

    pub(crate) fn is_reasoning_toggleable(&self, index: usize) -> bool {
        self.reasoning_toggleable
            .get(index)
            .copied()
            .unwrap_or(false)
    }

    #[cfg(test)]
    pub(crate) fn set_entries_for_test(&mut self, entries: Vec<TranscriptRenderCacheEntry>) {
        self.live_render_frames.resize(entries.len(), None);
        self.reasoning_toggleable.resize(entries.len(), false);
        self.entries = entries;
    }

    #[cfg(test)]
    pub(crate) fn set_row_metadata_for_test(
        &mut self,
        row_starts: Vec<usize>,
        row_counts: Vec<usize>,
    ) {
        self.row_starts = row_starts;
        self.row_counts = row_counts;
    }

    /// 获取行起始位置的引用（用于坐标映射）
    pub fn row_starts(&self) -> &[usize] {
        &self.row_starts
    }

    /// Invalidate row geometry while retaining item documents for incremental updates.
    pub(crate) fn invalidate_row_metadata(&mut self) {
        self.row_metadata_revision = None;
        self.animated_items.clear();
        self.total_rows = None;
        self.row_starts.clear();
        self.row_counts.clear();
    }
}

impl PartialEq for TranscriptRenderCache {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl Eq for TranscriptRenderCache {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranscriptRenderCacheEntry {
    pub(crate) revision: Option<u64>,
    /// The engine document is the sole display and copy-mapping artifact.
    pub document: Document<Style>,
}

pub fn render_transcript(frame: &mut Paint<'_>, state: &mut TuiState, area: Rect, theme: Theme) {
    let panel_in_motion = frame.resizing || state.skin.panel.in_motion();
    render_transcript_with_motion(frame, state, area, theme, panel_in_motion);
}

fn render_transcript_with_motion(
    frame: &mut Paint<'_>,
    state: &mut TuiState,
    area: Rect,
    theme: Theme,
    panel_in_motion: bool,
) {
    if area.is_empty() {
        return;
    }

    if state.active_timeline().items().is_empty() {
        // Welcome rendering is handled at a higher level.
        frame.render_widget(Block::new().style(theme.app_style()), area);
        return;
    }

    let has_scrollbar = state.transcript_scrollbar_visible && area.width >= 24;
    let (content_area, scrollbar_area) = if has_scrollbar {
        let chunks = Layout::horizontal([Constraint::Min(1), Constraint::Length(1)]).split(area);
        (chunks[0], Some(chunks[1]))
    } else {
        (area, None)
    };

    // 存储实际文本渲染区域（不含 scrollbar 列）与解析后的 top-relative 滚动偏移，
    // 供鼠标坐标映射与选择高亮使用——三者必须共用同一坐标系。
    state.last_transcript_area = content_area;
    state.last_scrollbar_area = scrollbar_area.unwrap_or_default();

    let cache = &state.transcript_render_cache;
    let panel_resize = (panel_in_motion || cache.panel_in_motion)
        && cache.theme == Some(theme)
        && cache.timeline_cache_id == Some(state.active_timeline().cache_id());
    let width = cache
        .width
        .filter(|_| panel_resize && panel_in_motion)
        .unwrap_or(usize::from(content_area.width));
    let visible_rows = content_area.height;
    let anchor = if panel_resize
        && !state.auto_scroll
        && (cache.width != Some(width) || cache.viewport.height != visible_rows)
    {
        cache.reading_anchor(state.transcript_scroll)
    } else {
        None
    };
    if panel_resize && cache.viewport != content_area {
        state.on_timeline_changed();
    }
    let (rows, width_reflowed) = cached_transcript_row_count_with_reflow(state, theme, width);
    let total_rows = state.transcript_render_cache.display_row(rows);
    state.sync_transcript_viewport_rows_with_reflow(total_rows, width_reflowed);
    let cache = &mut state.transcript_render_cache;
    cache.viewport = content_area;
    cache.panel_in_motion = panel_in_motion;
    if let Some((index, line, leading_rows)) = anchor
        && let Some(last_line) = cache.row_counts.get(index).and_then(|n| n.checked_sub(1))
    {
        let top = cache.display_row(cache.row_starts[index] + line.min(last_line));
        state.scroll_transcript_to_top_row(top.saturating_sub(leading_rows));
    }
    let scroll = crate::frontend::tui::measure::resolved_scroll_offset(
        total_rows,
        visible_rows,
        state.transcript_scroll,
        state.auto_scroll,
    );
    state.last_transcript_scroll_top = scroll;

    let ranges = transcript_viewport_ranges(&state.transcript_render_cache, visible_rows, scroll);
    let mut visible_lines = visible_cached_transcript_lines_with_ranges(
        &state.transcript_render_cache,
        state.text_selection.as_ref(),
        theme,
        &ranges,
        visible_rows,
        scroll,
    );
    if let Some(fold) = &state.transcript_render_cache.fold
        && state.text_selection.is_none()
        && let Color::Rgb(r, g, b) =
            assistant_fade::fade_backdrop(theme, state.terminal_background())
    {
        fold.fade(&mut visible_lines, scroll, (r, g, b));
    }
    let paragraph = Paragraph::new(Text::from(visible_lines)).style(theme.app_style());

    frame.render_widget(paragraph, content_area);
    let visible_lines =
        visible_document_lines_with_ranges(&state.transcript_render_cache, &ranges, visible_rows);
    let links = transcript_ratatui::collect_hyperlink_cells(
        frame.buffer_mut(),
        content_area,
        &visible_lines,
    );
    frame.links(links);
    if state.graphics_enabled {
        render_visible_thumbnails(frame, state, content_area, &ranges);
    }

    if let Some(scrollbar_area) = scrollbar_area
        && visible_rows > 0
        && let Some(geometry) = ScrollbarGeometry::new(
            usize::from(scrollbar_area.height),
            total_rows,
            usize::from(visible_rows),
            scroll,
        )
    {
        let backdrop = assistant_fade::fade_backdrop(theme, state.terminal_background());
        let active = state.transcript_scrollbar_drag.is_some();
        let buffer = frame.buffer_mut();
        for row in 0..scrollbar_area.height {
            let (symbol, style) = geometry.cell(usize::from(row), theme, backdrop, active);
            if let Some(cell) = buffer.cell_mut((scrollbar_area.x, scrollbar_area.y + row)) {
                cell.set_char(symbol).set_style(style);
            }
        }
    }
}

const THUMBNAIL_WIDTH: usize = 44;
const THUMBNAIL_HEIGHT: usize = 10;

#[derive(Debug, Clone)]
enum ThumbnailSource {
    Attachment(usize),
    Workspace(String),
}

#[derive(Debug, Clone)]
struct Thumbnail {
    source: ThumbnailSource,
    line: usize,
    column: u16,
    width: u16,
}

fn render_visible_thumbnails(
    frame: &mut Paint<'_>,
    state: &TuiState,
    area: Rect,
    ranges: &[TranscriptViewportRange],
) {
    let cache = &state.transcript_render_cache;
    let items = state.active_timeline().items();
    for &range in ranges {
        let TranscriptViewportRange::Item {
            index,
            line_start,
            line_end,
        } = range
        else {
            continue;
        };
        let thumbnails = &cache.thumbnails[index];
        let first = thumbnails.partition_point(|image| image.line + THUMBNAIL_HEIGHT <= line_start);
        for image in &thumbnails[first..] {
            if image.line >= line_end {
                break;
            }
            let width = image.width.min(area.width.saturating_sub(image.column));
            if width == 0 {
                continue;
            }
            let start = image.line.max(line_start);
            let end = (image.line + THUMBNAIL_HEIGHT).min(line_end);
            let row = cache.display_row(cache.row_starts[index] + start)
                - state.last_transcript_scroll_top;
            let visible = Rect::new(
                area.x + image.column,
                area.y + row as u16,
                width,
                (end - start) as u16,
            );
            let size = (image.width, THUMBNAIL_HEIGHT as u16);
            let offset = (0, (start - image.line) as u16);
            match &image.source {
                ThumbnailSource::Attachment(i) => {
                    let TimelineItem::User(message) = &items[index] else {
                        unreachable!()
                    };
                    frame.image(&message.attachments[*i], visible, size, offset);
                }
                ThumbnailSource::Workspace(path) => {
                    frame.workspace_image(path, visible, size, offset)
                }
            }
        }
    }
}

#[cfg(test)]
fn visible_transcript_lines(
    lines: &[Line<'static>],
    visible_rows: u16,
    top_scroll: usize,
) -> Vec<Line<'static>> {
    let visible_rows = visible_rows as usize;
    if visible_rows == 0 {
        return Vec::new();
    }

    let start = top_scroll.min(lines.len());
    let end = start.saturating_add(visible_rows).min(lines.len());
    lines[start..end].to_vec()
}

#[cfg(test)]
pub fn transcript_row_count(state: &TuiState, theme: Theme, width: usize) -> usize {
    transcript_lines(state, theme, width).len()
}

#[cfg(test)]
pub(crate) fn transcript_lines(state: &TuiState, theme: Theme, width: usize) -> Vec<Line<'static>> {
    let view = &TranscriptView::new(state);
    let mut lines = Vec::new();
    let items = view.timeline.items();

    if !items.is_empty() {
        lines.extend((0..surface::TRANSCRIPT_TOP_SPACER).map(|_| Line::from("")));
    }

    for (index, layout) in view.item_layouts().enumerate() {
        let item = &items[index];
        if !layout.visible {
            continue;
        }
        if layout.separator {
            lines.push(Line::from(""));
        }

        let next_reasoning =
            index + 1 < items.len() && matches!(items[index + 1], TimelineItem::Reasoning(_));
        let reasoning_toggled = match item {
            TimelineItem::Reasoning(reasoning) => view.reasoning_toggles.contains(&reasoning.uid),
            _ => false,
        };
        let (document, _) = render_timeline_item(
            item,
            theme,
            width,
            view.status_spinner_frame,
            tool_output_expanded_for_item(view, item),
            view.reviewer_view,
            view.historian_view,
            view.thoughts_display_for(index),
            reasoning_toggled,
            next_reasoning,
            view.tools_display,
            layout.header,
            if matches!(
                view.thoughts_display,
                ThoughtsDisplayMode::Compact | ThoughtsDisplayMode::Result
            ) && !next_reasoning
            {
                compact_reasoning_group_elapsed_ms(items, index)
            } else {
                None
            },
            std::time::Instant::now(),
            theme.canvas(),
            &view.translator,
            None,
            Some(view.model_label),
            state.graphics_enabled.then_some(&mut Vec::new()),
        );
        lines.extend(transcript_ratatui::document_to_ratatui(&document));
    }

    lines
}

#[cfg(test)]
fn cached_transcript_row_count(state: &mut TuiState, theme: Theme, width: usize) -> usize {
    cached_transcript_row_count_with_reflow(state, theme, width).0
}

fn cached_transcript_row_count_with_reflow(
    state: &mut TuiState,
    theme: Theme,
    width: usize,
) -> (usize, bool) {
    let timeline = state.active_timeline();
    if timeline.items().is_empty() {
        return (0, false);
    }
    let revision = timeline.mutation_revision();
    let id = timeline.cache_id();
    let cache = &mut state.transcript_render_cache;
    let reflow = cache.prepare(width, theme, id, state.graphics_enabled);
    let current_rows = cache
        .total_rows
        .filter(|_| cache.row_metadata_revision == Some(revision));
    if let Some(rows) = current_rows
        && (cache.animated_items.is_empty()
            || cache.last_animation_frame == state.status_spinner_frame)
    {
        return (rows, reflow);
    }
    if reflow {
        state.on_timeline_changed();
    }
    let mut cache = std::mem::take(&mut state.transcript_render_cache);
    let mut view = TranscriptView::new(state);
    if let Some(fold) = &cache.fold {
        if view.timeline.item_revisions().get(fold.summary) != Some(&fold.revision) {
            cache.fold = None;
        } else if !fold.opening {
            view.closing = Some(fold.summary);
        }
    }
    let rows = match current_rows {
        Some(rows) if refresh_animations(&view, &mut cache, theme, width) => rows,
        _ => rebuild_rows(&view, &mut cache, theme, width),
    };
    cache.last_animation_frame = view.status_spinner_frame;
    state.transcript_render_cache = cache;
    (rows, reflow)
}

fn refresh_animations(
    view: &TranscriptView<'_>,
    cache: &mut TranscriptRenderCache,
    theme: Theme,
    width: usize,
) -> bool {
    let mut animated = std::mem::take(&mut cache.animated_items);
    let mut same_heights = true;
    animated.retain(|&index| {
        refresh_cached_item_document(view, cache, index, theme, width, true);
        same_heights &= cache.entries[index].document.lines.len() == cache.row_counts[index];
        cache.live_render_frames[index].is_some()
    });
    cache.animated_items = animated;
    same_heights
}

fn rebuild_rows(
    view: &TranscriptView<'_>,
    cache: &mut TranscriptRenderCache,
    theme: Theme,
    width: usize,
) -> usize {
    let items = view.timeline.items();
    let item_count = items.len();
    #[cfg(test)]
    {
        cache.row_count_rebuilds += 1;
    }

    cache
        .entries
        .resize_with(item_count, || TranscriptRenderCacheEntry {
            revision: None,
            document: Document::default(),
        });
    cache.live_render_frames.resize(item_count, None);
    cache.reasoning_toggleable.resize(item_count, false);
    if cache.graphics_enabled {
        cache.thumbnails.resize_with(item_count, Vec::new);
    }

    cache.animated_items.clear();
    if let Some(fold) = &mut cache.fold {
        fold.reset_rows();
    }
    let mut rows = surface::TRANSCRIPT_TOP_SPACER;
    cache.row_starts.clear();
    cache.row_counts.clear();
    cache
        .tool_group_headers
        .retain(|&index, _| index < item_count);
    for (index, layout) in view.item_layouts().enumerate() {
        let start = rows;
        if layout.separator {
            rows = rows.saturating_add(1);
        }
        cache.row_starts.push(rows);
        let previous = match layout.header {
            Some(header) => cache.tool_group_headers.insert(index, header),
            None => cache.tool_group_headers.remove(&index),
        };
        if previous != layout.header {
            cache.entries[index].revision = None;
        }
        refresh_cached_item_document(view, cache, index, theme, width, layout.visible);
        let line_count = cache.entries[index].document.lines.len();
        cache.row_counts.push(line_count);
        rows = rows.saturating_add(line_count);
        if let Some(fold) = &mut cache.fold
            && start < rows
            && view.timeline.process_summary(index) == Some(fold.summary)
        {
            fold.add_rows(start, rows);
        }
        if cache.live_render_frames[index].is_some() {
            cache.animated_items.push(index);
        }
    }

    cache.row_metadata_revision = Some(view.timeline.mutation_revision());
    cache.total_rows = Some(rows);
    rows
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TranscriptViewportRange {
    Spacer {
        start: usize,
        end: usize,
    },
    Separator,
    Item {
        index: usize,
        line_start: usize,
        line_end: usize,
    },
}

fn transcript_viewport_ranges(
    cache: &TranscriptRenderCache,
    visible_rows: u16,
    top_scroll: usize,
) -> Vec<TranscriptViewportRange> {
    let visible_rows = visible_rows as usize;
    if visible_rows == 0 {
        return Vec::new();
    }

    let total_rows = cache.display_row(cache.total_rows.unwrap_or(0));
    let end = top_scroll.saturating_add(visible_rows).min(total_rows);
    let mut ranges = Vec::new();
    if let Some(fold) = &cache.fold {
        fold.for_each_range(top_scroll, end, |start, end| {
            append_viewport_range(cache, start, end, &mut ranges);
        });
    } else if top_scroll < end {
        append_viewport_range(cache, top_scroll, end, &mut ranges);
    }
    ranges
}

fn append_viewport_range(
    cache: &TranscriptRenderCache,
    start: usize,
    end: usize,
    ranges: &mut Vec<TranscriptViewportRange>,
) {
    let spacer_end = surface::TRANSCRIPT_TOP_SPACER.min(end);
    if start < spacer_end {
        ranges.push(TranscriptViewportRange::Spacer {
            start,
            end: spacer_end,
        });
    }

    let first_item = cache
        .row_starts
        .partition_point(|row_start| *row_start < start)
        .saturating_sub(1);
    for index in first_item..cache.row_starts.len() {
        let item_start = cache.row_starts[index];
        let item_count = cache.row_counts[index];
        let separator_rows = usize::from(
            index > 0 && item_start > cache.row_starts[index - 1] + cache.row_counts[index - 1],
        );
        let separator_start = item_start.saturating_sub(separator_rows);
        let item_end = item_start.saturating_add(item_count);

        if separator_start >= end {
            break;
        }
        if separator_rows > 0 && separator_start >= start {
            ranges.push(TranscriptViewportRange::Separator);
        }
        if item_end <= start {
            continue;
        }

        let line_start = start.saturating_sub(item_start).min(item_count);
        let line_end = end.saturating_sub(item_start).min(item_count);
        if line_start < line_end {
            ranges.push(TranscriptViewportRange::Item {
                index,
                line_start,
                line_end,
            });
        }
    }
}

#[cfg(test)]
fn visible_cached_transcript_lines(
    state: &mut TuiState,
    theme: Theme,
    width: usize,
    visible_rows: u16,
    top_scroll: usize,
) -> Vec<Line<'static>> {
    cached_transcript_row_count(state, theme, width);
    let ranges =
        transcript_viewport_ranges(&state.transcript_render_cache, visible_rows, top_scroll);
    visible_cached_transcript_lines_with_ranges(
        &state.transcript_render_cache,
        state.text_selection.as_ref(),
        theme,
        &ranges,
        visible_rows,
        top_scroll,
    )
}

fn visible_cached_transcript_lines_with_ranges(
    cache: &TranscriptRenderCache,
    selection: Option<&TextSelection>,
    theme: Theme,
    ranges: &[TranscriptViewportRange],
    visible_rows: u16,
    top_scroll: usize,
) -> Vec<Line<'static>> {
    if ranges.is_empty() {
        return Vec::new();
    }
    let mut visible = Vec::with_capacity(visible_rows as usize);
    for &range in ranges {
        match range {
            TranscriptViewportRange::Spacer { start, end } => {
                visible.extend((start..end).map(|_| Line::from("")));
            }
            TranscriptViewportRange::Separator => visible.push(Line::from("")),
            TranscriptViewportRange::Item {
                index,
                line_start,
                line_end,
            } => {
                // Slice the same document used to calculate the viewport geometry.
                let document = &cache.entries[index].document;
                if line_start == 0 && line_end == document.lines.len() {
                    visible.extend(transcript_ratatui::document_to_ratatui(document));
                } else {
                    visible.extend(
                        document.lines[line_start..line_end]
                            .iter()
                            .map(transcript_ratatui::line_to_ratatui),
                    );
                }
            }
        }
    }

    // 应用选择高亮
    if let Some(selection) = selection {
        apply_selection_highlight(&mut visible, selection, cache, theme, top_scroll);
    }

    visible
}

#[cfg(test)]
fn visible_document_lines(
    state: &TuiState,
    visible_rows: u16,
    top_scroll: usize,
) -> Vec<Option<&RenderLine<Style>>> {
    let ranges =
        transcript_viewport_ranges(&state.transcript_render_cache, visible_rows, top_scroll);
    visible_document_lines_with_ranges(&state.transcript_render_cache, &ranges, visible_rows)
}

fn visible_document_lines_with_ranges<'a>(
    cache: &'a TranscriptRenderCache,
    ranges: &[TranscriptViewportRange],
    visible_rows: u16,
) -> Vec<Option<&'a RenderLine<Style>>> {
    let mut rows = Vec::with_capacity(visible_rows as usize);
    for &range in ranges {
        match range {
            TranscriptViewportRange::Spacer { start, end } => {
                rows.extend((start..end).map(|_| None));
            }
            TranscriptViewportRange::Separator => rows.push(None),
            TranscriptViewportRange::Item {
                index,
                line_start,
                line_end,
            } => rows.extend(
                cache.entries[index].document.lines[line_start..line_end]
                    .iter()
                    .map(Some),
            ),
        }
    }
    rows
}

fn grouped_tool(tool: &ToolView, mode: ToolsDisplayMode) -> bool {
    mode != ToolsDisplayMode::Detailed
        && !(mode == ToolsDisplayMode::Result && tool.is_file_change())
        && !crate::agent::is_subagent_tool_name(&tool.name)
        && !crate::agent::is_subagent_control_tool_name(&tool.name)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ToolGroup {
    first: usize,
    expanded: bool,
    stats: tool_card::ToolGroupStats,
    revision: u64,
}

impl ToolGroup {
    fn new(view: &TranscriptView<'_>, first: usize, call_id: &str) -> Self {
        let mut stats = tool_card::ToolGroupStats::default();
        let mut revision = 0;
        for (index, item) in view.timeline.items().iter().enumerate().skip(first) {
            let TimelineItem::Tool(tool) = item else {
                break;
            };
            if !grouped_tool(tool, view.tools_display) || view.hidden_in_result(index) {
                break;
            }
            revision = revision.max(view.timeline.item_revisions()[index]);
            if stats.call_count == 0 {
                stats.timing = tool.timing;
                if stats.timing.started_at_ms.is_some() && stats.timing.finished_at_ms.is_some() {
                    stats.timing.duration_ms = None;
                }
            } else {
                stats.timing.include(tool.timing);
            }
            stats.call_count += 1;
            stats.failed_count += usize::from(tool.status == ToolExecutionStatus::Failed);
            stats.cancelled_count += usize::from(tool.status == ToolExecutionStatus::Cancelled);
            stats.active |= tool_card::tool_is_active(tool);
        }
        Self {
            first,
            expanded: view.expanded_tool_groups.contains(call_id),
            stats,
            revision,
        }
    }

    fn last(self) -> usize {
        self.first + self.stats.call_count - 1
    }
}

#[derive(Default)]
struct ItemLayout {
    visible: bool,
    separator: bool,
    header: Option<ToolGroup>,
}

impl TranscriptView<'_> {
    fn hidden_in_result(&self, index: usize) -> bool {
        self.thoughts_display == ThoughtsDisplayMode::Result
            && self.timeline.hidden_in_result(index)
            && self.timeline.process_summary(index) != self.closing
    }

    fn thoughts_display_for(&self, index: usize) -> ThoughtsDisplayMode {
        if self.thoughts_display == ThoughtsDisplayMode::Result
            && self.timeline.expanded_answer(index)
        {
            ThoughtsDisplayMode::Compact
        } else {
            self.thoughts_display
        }
    }

    pub(crate) fn is_grouped_tool(&self, index: usize) -> bool {
        matches!(self.timeline.items().get(index), Some(TimelineItem::Tool(tool)) if grouped_tool(tool, self.tools_display))
    }

    fn item_layouts(&self) -> impl Iterator<Item = ItemLayout> {
        let items = self.timeline.items();
        let mut group: Option<ToolGroup> = None;
        let mut previous: Option<&TimelineItem> = None;
        items.iter().enumerate().map(move |(index, item)| {
            if self.hidden_in_result(index) {
                return ItemLayout::default();
            }
            let continuation = group.is_some_and(|group| group.expanded);
            let mut header = None;
            let visible = match item {
                TimelineItem::TurnSummary(summary) => {
                    summary.show_duration()
                        || (self.thoughts_display == ThoughtsDisplayMode::Result
                            && summary.has_process)
                }
                TimelineItem::Reasoning(_)
                    if matches!(
                        self.thoughts_display,
                        ThoughtsDisplayMode::Compact | ThoughtsDisplayMode::Result
                    ) =>
                {
                    !matches!(items.get(index + 1), Some(TimelineItem::Reasoning(_)))
                }
                TimelineItem::Tool(tool) if grouped_tool(tool, self.tools_display) => {
                    let current =
                        *group.get_or_insert_with(|| ToolGroup::new(self, index, &tool.call_id));
                    let last = index == current.last();
                    if last {
                        group = None;
                    }
                    if (current.expanded && index == current.first) || (!current.expanded && last) {
                        header = Some(current);
                    }
                    current.expanded || last
                }
                _ => true,
            };
            let separator = visible
                && !continuation
                && previous.is_some_and(|prev| {
                    !matches!(
                        (prev, item),
                        (TimelineItem::Todo(_), TimelineItem::Todo(_))
                            | (TimelineItem::TurnSummary(_), TimelineItem::Assistant(_))
                    )
                });
            if visible {
                previous = Some(item);
            }
            ItemLayout {
                visible,
                separator,
                header,
            }
        })
    }
}

fn compact_reasoning_group_elapsed_ms(items: &[TimelineItem], index: usize) -> Option<u64> {
    if !matches!(items.get(index), Some(TimelineItem::Reasoning(_))) {
        return None;
    }
    let now = std::time::Instant::now();
    let mut total = 0u64;
    let mut found = false;
    for item in items[..=index].iter().rev() {
        let TimelineItem::Reasoning(reasoning) = item else {
            break;
        };
        let elapsed = reasoning.duration_ms.or_else(|| {
            reasoning.started_at.map(|started_at| {
                u64::try_from(now.saturating_duration_since(started_at).as_millis())
                    .unwrap_or(u64::MAX)
            })
        });
        if let Some(elapsed) = elapsed {
            total = total.saturating_add(elapsed);
            found = true;
        }
    }
    found.then_some(total)
}

fn compact_reasoning_group_revision(
    items: &[TimelineItem],
    revisions: &[u64],
    index: usize,
) -> Option<u64> {
    if !matches!(items.get(index), Some(TimelineItem::Reasoning(_))) {
        return revisions.get(index).copied();
    }
    let start = (0..index)
        .rev()
        .take_while(|previous| matches!(items[*previous], TimelineItem::Reasoning(_)))
        .last()
        .unwrap_or(index);
    revisions.get(start..=index)?.iter().copied().max()
}

fn tool_output_expanded_for_item(view: &TranscriptView<'_>, item: &TimelineItem) -> bool {
    match item {
        TimelineItem::Tool(tool) => view.tool_output_is_expanded(&tool.call_id),
        TimelineItem::AutoReview(decision) => {
            view.tool_output_is_expanded(&format!("auto-review:{}", decision.call_id))
        }
        _ => view.tool_output_expanded,
    }
}

#[cfg(test)]
fn cached_item_lines(
    state: &mut TuiState,
    index: usize,
    theme: Theme,
    width: usize,
) -> Vec<Line<'static>> {
    cached_transcript_row_count(state, theme, width);
    transcript_ratatui::document_to_ratatui(&state.transcript_render_cache.entries[index].document)
}

fn refresh_cached_item_document(
    view: &TranscriptView<'_>,
    cache: &mut TranscriptRenderCache,
    index: usize,
    theme: Theme,
    width: usize,
    visible: bool,
) {
    let mut thumbnails = cache.thumbnails.get_mut(index);
    if !visible {
        if let Some(images) = thumbnails {
            images.clear();
        }
        cache.entries[index].revision = None;
        cache.entries[index].document = Document::default();
        cache.live_render_frames[index] = None;
        cache.reasoning_toggleable[index] = false;
        return;
    }

    let streaming = matches!(
        view.timeline.items().get(index),
        Some(TimelineItem::Assistant(message)) if message.streaming
    );
    let mut streaming_slot = cache.streaming_markdown.take();
    if streaming {
        let md_width = assistant_markdown_content_width(width, theme);
        let slot = streaming_slot.get_or_insert_with(|| StreamingMarkdownSlot {
            item_index: index,
            width,
            theme,
            renderer: StreamingMarkdownRenderer::new(theme, MarkdownRenderOptions::new(md_width)),
        });
        if slot.item_index != index || slot.width != width || slot.theme != theme {
            slot.item_index = index;
            slot.width = width;
            slot.theme = theme;
            slot.renderer =
                StreamingMarkdownRenderer::new(theme, MarkdownRenderOptions::new(md_width));
        }
    }

    let now = std::time::Instant::now();
    let fade_backdrop = assistant_fade::fade_backdrop(theme, view.terminal_bg);
    let header = cache.tool_group_headers.get(&index).copied();
    let (revision, live, item, next_reasoning) = {
        let timeline = view.timeline;
        let items = timeline.items();
        let revisions = timeline.item_revisions();
        let item = &items[index];
        let next_reasoning =
            index + 1 < items.len() && matches!(items[index + 1], TimelineItem::Reasoning(_));
        let revision = if let Some(group) = header {
            Some(group.revision)
        } else if matches!(
            view.thoughts_display,
            ThoughtsDisplayMode::Compact | ThoughtsDisplayMode::Result
        ) && matches!(item, TimelineItem::Reasoning(_))
            && !next_reasoning
        {
            compact_reasoning_group_revision(items, revisions, index)
        } else {
            revisions.get(index).copied()
        };
        let live = if let Some(group) = header {
            group.stats.active
        } else {
            matches!(
                item,
                TimelineItem::Tool(tool)
                    if tool.timing.live || matches!(
                        tool.status,
                        crate::frontend::tui::timeline::ToolExecutionStatus::Pending
                            | crate::frontend::tui::timeline::ToolExecutionStatus::Running
                    )
            ) || matches!(
                item,
                TimelineItem::Reasoning(reasoning)
                    if reasoning.streaming || reasoning.transition_started_at.is_some()
            ) || matches!(item, TimelineItem::Assistant(message) if message.is_fading(now))
        };
        (revision, live, item, next_reasoning)
    };
    let frame = match item {
        TimelineItem::Tool(tool)
            if tool.timing.live && tool.status == ToolExecutionStatus::Succeeded =>
        {
            (crate::projection::timing::now_ms()
                .saturating_sub(tool.timing.started_at_ms.unwrap_or_default())
                / 1000) as usize
        }
        _ => view.status_spinner_frame,
    };
    if cache.entries[index].revision == revision
        && cache.live_render_frames[index] == live.then_some(frame)
    {
        cache.streaming_markdown = streaming_slot;
        return;
    }
    let reasoning_toggled = match item {
        TimelineItem::Reasoning(reasoning) => view.reasoning_toggles.contains(&reasoning.uid),
        _ => false,
    };
    if let Some(images) = &mut thumbnails {
        images.clear();
    }
    let (document, reasoning_toggleable) = render_timeline_item(
        item,
        theme,
        width,
        view.status_spinner_frame,
        tool_output_expanded_for_item(view, item),
        view.reviewer_view,
        view.historian_view,
        view.thoughts_display_for(index),
        reasoning_toggled,
        next_reasoning,
        view.tools_display,
        header,
        if matches!(
            view.thoughts_display,
            ThoughtsDisplayMode::Compact | ThoughtsDisplayMode::Result
        ) && !next_reasoning
        {
            compact_reasoning_group_elapsed_ms(view.timeline.items(), index)
        } else {
            None
        },
        now,
        fade_backdrop,
        &view.translator,
        streaming_slot.as_mut().map(|slot| &mut slot.renderer),
        Some(view.model_label),
        thumbnails,
    );
    #[cfg(test)]
    let assistant_markdown_chars = match item {
        TimelineItem::Assistant(message) if message.streaming => streaming_slot
            .as_ref()
            .map(|slot| slot.renderer.last_parse_chars())
            .unwrap_or_else(|| message_text(message).len()),
        TimelineItem::Assistant(message) => message_text(message).len(),
        _ => 0,
    };
    cache.streaming_markdown = streaming_slot;
    #[cfg(test)]
    {
        cache.assistant_markdown_chars += assistant_markdown_chars;
    }
    let entry = &mut cache.entries[index];
    entry.revision = revision;
    entry.document = document;
    cache.live_render_frames[index] = live.then_some(frame);
    cache.reasoning_toggleable[index] = reasoning_toggleable;
}

struct TimelineDocument {
    document: Document<Style>,
}

impl TimelineDocument {
    fn add_source(&mut self, source: impl Into<String>) -> usize {
        self.document.add_source(source)
    }

    fn push_content(
        &mut self,
        prefix: impl Into<String>,
        prefix_style: Style,
        text: impl Into<String>,
        text_style: Style,
        source: SourceRange,
        suffix: impl Into<String>,
        suffix_style: Style,
        boundary: Break,
    ) {
        self.document.push_line(
            RenderLine {
                spans: vec![
                    RenderSpan::decoration(prefix, prefix_style),
                    RenderSpan::source(text, text_style, source),
                    RenderSpan::decoration(suffix, suffix_style),
                ],
            },
            normalize_boundary(boundary),
        );
    }

    fn push_decoration(&mut self, line: Line<'static>, boundary: Break) {
        self.document.push_line(
            RenderLine {
                spans: line
                    .spans
                    .into_iter()
                    .map(|span| RenderSpan::decoration(span.content.into_owned(), span.style))
                    .collect(),
            },
            normalize_boundary(boundary),
        );
    }

    fn push_line(&mut self, line: RenderLine<Style>, boundary: Break) {
        self.document.push_line(line, normalize_boundary(boundary));
    }
}

fn normalize_boundary(boundary: Break) -> Break {
    match boundary {
        Break::End => Break::SoftWrap,
        boundary => boundary,
    }
}

struct TimelineItemComponent<'a> {
    item: &'a TimelineItem,
    theme: Theme,
    width: usize,
    frame: usize,
    expanded_output: bool,
    reviewer_view: bool,
    historian_view: Option<historian_report::ReportOptions>,
    thoughts_display: ThoughtsDisplayMode,
    reasoning_toggled: bool,
    reasoning_toggleable: bool,
    next_reasoning: bool,
    tools_display: ToolsDisplayMode,
    tool_group: Option<ToolGroup>,
    compact_reasoning_elapsed_ms: Option<u64>,
    now: std::time::Instant,
    fade_backdrop: Color,
    translator: &'a Translator,
    streaming_markdown: Option<&'a mut StreamingMarkdownRenderer>,
    model_label: Option<&'a str>,
    thumbnails: Option<&'a mut Vec<Thumbnail>>,
}

impl Component<Style> for TimelineItemComponent<'_> {
    fn render(&mut self, document: &mut Document<Style>) {
        if self.reviewer_view
            && let Some(specialized) =
                try_render_reviewer_view_item(self.item, self.theme, self.width)
        {
            *document = specialized;
            return;
        }

        if let Some(options) = self.historian_view
            && let TimelineItem::Assistant(message) = self.item
            && let Some(report) = historian_report::parse_report(message_text(message))
        {
            *document = pad_card_document(
                historian_report::render_report(
                    &report,
                    options,
                    self.theme,
                    card_content_width(self.width, self.theme),
                    self.translator,
                ),
                self.width,
                self.theme,
            );
            return;
        }
        let mut out = TimelineDocument {
            document: std::mem::take(document),
        };
        match self.item {
            TimelineItem::User(message) => build_user_message(
                &mut out,
                message,
                self.theme,
                self.width,
                self.thumbnails.as_deref_mut(),
            ),
            TimelineItem::Reasoning(reasoning) => {
                self.reasoning_toggleable = build_reasoning_lines(
                    &mut out,
                    reasoning,
                    self.theme,
                    self.width,
                    self.thoughts_display,
                    self.reasoning_toggled,
                    self.next_reasoning,
                    self.compact_reasoning_elapsed_ms,
                );
            }
            TimelineItem::Assistant(message) => {
                let fade = message.is_fading(self.now).then_some(AssistantFade {
                    reveals: &message.reveal_tail,
                    now: self.now,
                    backdrop: self.fade_backdrop,
                });
                build_assistant_message_lines(
                    &mut out,
                    if self.thoughts_display == ThoughtsDisplayMode::Result {
                        message
                            .result_text
                            .as_deref()
                            .unwrap_or_else(|| message_text(message))
                    } else {
                        message_text(message)
                    },
                    message.streaming,
                    self.theme,
                    self.width,
                    self.streaming_markdown.as_deref_mut(),
                    fade,
                    self.model_label,
                    self.thumbnails.as_deref_mut(),
                )
            }
            TimelineItem::Tool(tool) => {
                if let Some(group) = self.tool_group {
                    out.document = tool_card::render_tool_group_document(
                        (!group.expanded).then_some(tool),
                        group.stats,
                        self.theme,
                        self.width,
                        self.frame,
                        self.translator,
                    );
                }
                if self.tool_group.is_none_or(|group| group.expanded) {
                    let grouped = grouped_tool(tool, self.tools_display);
                    append_tool_document(
                        &mut out,
                        tool_card::render_tool_document(
                            tool,
                            self.theme,
                            card_content_width(self.width, self.theme),
                            self.frame,
                            self.expanded_output,
                            self.translator,
                            grouped,
                        ),
                        self.width,
                        self.theme,
                    );
                }
            }
            TimelineItem::Delegation(delegation) => {
                append_card_document(
                    &mut out,
                    delegation_card::render_delegation_card_document(
                        delegation,
                        self.theme,
                        card_content_width(self.width, self.theme),
                        self.translator,
                    ),
                    self.width,
                    self.theme,
                );
            }
            TimelineItem::Todo(todo) => build_todo_card(&mut out, todo, self.theme, self.width),
            TimelineItem::Permission(permission) => {
                build_permission_lines(&mut out, permission, self.theme, self.width)
            }
            TimelineItem::AutoReview(decision) => build_auto_review_lines(
                &mut out,
                decision,
                self.theme,
                self.width,
                self.expanded_output,
            ),
            TimelineItem::Error(error) => {
                build_error_lines(&mut out, error, self.theme, self.width, self.translator)
            }
            TimelineItem::TurnSummary(summary) => {
                let indent = if self.width >= 12 { "  " } else { "" };
                let label = summary.label(
                    self.thoughts_display == ThoughtsDisplayMode::Result,
                    self.translator,
                    self.width - indent.len(),
                );
                let text =
                    tool_card::truncate_display_width(&format!("{indent}{label}"), self.width);
                out.push_decoration(
                    Line::from(Span::styled(
                        text,
                        self.theme.app_style().fg(self.theme.muted_text),
                    )),
                    Break::End,
                );
            }
            TimelineItem::UserShell(shell) => {
                build_user_shell_lines(&mut out, shell, self.theme, self.width)
            }
            TimelineItem::Compaction(view) => build_compaction_block_lines(
                &mut out,
                &view.summary,
                view.streaming,
                self.translator,
                self.theme,
                self.width,
            ),
        }
        *document = out.document;
    }
}

fn try_render_reviewer_view_item(
    item: &TimelineItem,
    theme: Theme,
    width: usize,
) -> Option<Document<Style>> {
    let document = match item {
        TimelineItem::User(message) => {
            let card = reviewer_cards::parse_review_request(message_text(message))?;
            reviewer_cards::render_review_request_card_document(
                &card,
                theme,
                card_content_width(width, theme),
            )
        }
        TimelineItem::Assistant(message) => {
            let card = reviewer_cards::parse_review_decision(message_text(message))?;
            reviewer_cards::render_review_decision_card_document(
                &card,
                theme,
                card_content_width(width, theme),
            )
        }
        _ => return None,
    };
    Some(pad_card_document(document, width, theme))
}

#[allow(clippy::too_many_arguments)]
fn render_timeline_item(
    item: &TimelineItem,
    theme: Theme,
    width: usize,
    frame: usize,
    expanded_output: bool,
    reviewer_view: bool,
    historian_view: Option<historian_report::ReportOptions>,
    thoughts_display: ThoughtsDisplayMode,
    reasoning_toggled: bool,
    next_reasoning: bool,
    tools_display: ToolsDisplayMode,
    tool_group: Option<ToolGroup>,
    compact_reasoning_elapsed_ms: Option<u64>,
    now: std::time::Instant,
    fade_backdrop: Color,
    translator: &Translator,
    streaming_markdown: Option<&mut StreamingMarkdownRenderer>,
    model_label: Option<&str>,
    thumbnails: Option<&mut Vec<Thumbnail>>,
) -> (Document<Style>, bool) {
    let mut document = Document::default();
    let mut component = TimelineItemComponent {
        item,
        theme,
        width,
        frame,
        expanded_output,
        reviewer_view,
        historian_view,
        thoughts_display,
        reasoning_toggled,
        reasoning_toggleable: false,
        next_reasoning,
        tools_display,
        tool_group,
        compact_reasoning_elapsed_ms,
        now,
        fade_backdrop,
        translator,
        streaming_markdown,
        model_label,
        thumbnails,
    };
    component.render(&mut document);
    document.finish();
    debug_assert!(document.validate());
    (document, component.reasoning_toggleable)
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn render_timeline_item_document(
    item: &TimelineItem,
    theme: Theme,
    width: usize,
    frame: usize,
    expanded_output: bool,
    reviewer_view: bool,
    historian_view: Option<historian_report::ReportOptions>,
    thoughts_display: ThoughtsDisplayMode,
    next_reasoning: bool,
    tools_display: ToolsDisplayMode,
    tool_group: Option<ToolGroup>,
    compact_reasoning_elapsed_ms: Option<u64>,
    now: std::time::Instant,
    fade_backdrop: Color,
    translator: &Translator,
    streaming_markdown: Option<&mut StreamingMarkdownRenderer>,
) -> Document<Style> {
    render_timeline_item(
        item,
        theme,
        width,
        frame,
        expanded_output,
        reviewer_view,
        historian_view,
        thoughts_display,
        false,
        next_reasoning,
        tools_display,
        tool_group,
        compact_reasoning_elapsed_ms,
        now,
        fade_backdrop,
        translator,
        streaming_markdown,
        None,
        None,
    )
    .0
}

/// Compaction lifecycle: opening rule, streamed markdown body, then a closing
/// rule only after the compaction has committed.
fn build_compaction_block_lines(
    out: &mut TimelineDocument,
    summary: &str,
    streaming: bool,
    translator: &Translator,
    theme: Theme,
    width: usize,
) {
    if width == 0 {
        return;
    }
    if theme.skin.transcript_style.is_cards() && width >= 8 {
        let inner_width = width.saturating_sub(4).max(1);
        let mut doc = if summary.is_empty() {
            let mut empty = Document::default();
            empty.push_line(
                RenderLine {
                    spans: vec![RenderSpan::decoration("…", root_muted_style(theme))],
                },
                Break::End,
            );
            empty
        } else {
            render_markdown_document(summary, theme, MarkdownRenderOptions::new(inner_width))
        };
        let label = vec![RenderSpan::decoration(
            translator.t(if streaming {
                "runtime.compacting"
            } else {
                "runtime.compaction"
            }),
            Style::default()
                .fg(theme.notice)
                .bg(theme.root_bg)
                .add_modifier(Modifier::BOLD),
        )];
        wrap_document_in_labeled_frame(&mut doc, width, theme.notice, Some(label), theme);
        out.document.append(doc);
        return;
    }
    push_drawn_horizontal_rule(out, theme, width);

    if !summary.is_empty() {
        let start = out.document.lines.len();
        build_assistant_message_lines(
            out,
            summary,
            streaming,
            theme,
            card_content_width(width, theme),
            None,
            None,
            None,
            None,
        );
        pad_card_lines(&mut out.document, start, width);
    }

    if !streaming {
        push_drawn_horizontal_rule(out, theme, width);
    }
}

fn card_content_width(width: usize, theme: Theme) -> usize {
    width
        .saturating_sub(surface::CARD_PAD_RIGHT as usize)
        .saturating_sub(usize::from(theme.skin.frame_style.is_framed()))
}

fn pad_card_document(mut document: Document<Style>, width: usize, theme: Theme) -> Document<Style> {
    if theme.skin.frame_style.is_framed() {
        frame_card_document(&mut document, width, theme);
    } else {
        pad_card_lines(&mut document, 0, width);
    }
    document
}

fn pad_card_lines(document: &mut Document<Style>, start: usize, width: usize) {
    for line in document.lines.iter_mut().skip(start) {
        let used = line
            .spans
            .iter()
            .map(|span| display_width(&span.text))
            .sum::<usize>();
        if width > used {
            let style = line.spans.last().map(|span| span.style).unwrap_or_default();
            line.spans
                .push(RenderSpan::decoration(" ".repeat(width - used), style));
        }
    }
}

fn frame_card_document(document: &mut Document<Style>, width: usize, theme: Theme) {
    if document.lines.is_empty() || width < 2 {
        pad_card_lines(document, 0, width);
        return;
    }

    let border_style = Style::default().fg(theme.border).bg(theme.root_bg);
    let content_width = width.saturating_sub(1);
    let line_count = document.lines.len();
    for line in document.lines.iter_mut().take(line_count) {
        if let Some(first) = line.spans.first_mut()
            && first.text == surface::ACCENT_BAR_GLYPH
        {
            first.text = "│".into();
            first.style = border_style;
        } else {
            line.spans
                .insert(0, RenderSpan::decoration("│", border_style));
        }

        let used = line
            .spans
            .iter()
            .map(|span| display_width(&span.text))
            .sum::<usize>();
        if content_width > used {
            let style = line.spans.last().map(|span| span.style).unwrap_or_default();
            line.spans.push(RenderSpan::decoration(
                " ".repeat(content_width - used),
                style,
            ));
        }
        line.spans.push(RenderSpan::decoration("│", border_style));
    }

    let previous_final_break = document.breaks.last().copied().unwrap_or(Break::End);
    if let Some(boundary) = document.breaks.last_mut() {
        *boundary = Break::BlockBreak;
    }
    let (tl, tr, bl, br) = theme.skin.frame_style.corners();
    let horizontal = "─".repeat(width.saturating_sub(2));
    document.lines.insert(
        0,
        RenderLine {
            spans: vec![RenderSpan::decoration(
                format!("{tl}{horizontal}{tr}"),
                border_style,
            )],
        },
    );
    document.breaks.insert(0, Break::HardBreak);
    document.lines.push(RenderLine {
        spans: vec![RenderSpan::decoration(
            format!("{bl}{horizontal}{br}"),
            border_style,
        )],
    });
    document.breaks.push(previous_final_break);
}

fn labeled_top_line(
    width: usize,
    border_color: Color,
    label: Option<Vec<RenderSpan<Style>>>,
    theme: Theme,
) -> RenderLine<Style> {
    let (tl, tr, _, _) = theme.skin.frame_style.corners();
    let border_style = Style::default().fg(border_color).bg(theme.root_bg);
    let inner = width.saturating_sub(2);
    let Some(label_spans) = label else {
        return RenderLine {
            spans: vec![RenderSpan::decoration(
                format!("{tl}{}{tr}", "─".repeat(inner)),
                border_style,
            )],
        };
    };
    let label_width: usize = label_spans
        .iter()
        .map(|span| display_width(&span.text))
        .sum();
    // `{tl}─ ` (3) + label + ` ` (1) + at least 1 `─` + `{tr}` (1) = label_width + 6
    if label_width == 0 || width < label_width + 6 {
        return RenderLine {
            spans: vec![RenderSpan::decoration(
                format!("{tl}{}{tr}", "─".repeat(inner)),
                border_style,
            )],
        };
    }
    let tail_dashes = width - label_width - 5;
    let mut spans = Vec::with_capacity(label_spans.len() + 2);
    spans.push(RenderSpan::decoration(format!("{tl}─ "), border_style));
    spans.extend(label_spans);
    spans.push(RenderSpan::decoration(
        format!(" {}{tr}", "─".repeat(tail_dashes)),
        border_style,
    ));
    RenderLine { spans }
}

fn labeled_bottom_line(width: usize, border_color: Color, theme: Theme) -> RenderLine<Style> {
    let (_, _, bl, br) = theme.skin.frame_style.corners();
    let border_style = Style::default().fg(border_color).bg(theme.root_bg);
    RenderLine {
        spans: vec![RenderSpan::decoration(
            format!("{bl}{}{br}", "─".repeat(width.saturating_sub(2))),
            border_style,
        )],
    }
}

fn wrap_document_in_labeled_frame(
    document: &mut Document<Style>,
    width: usize,
    border_color: Color,
    label: Option<Vec<RenderSpan<Style>>>,
    theme: Theme,
) {
    if document.lines.is_empty() || width < 4 {
        return;
    }
    let border_style = Style::default().fg(border_color).bg(theme.root_bg);
    let inner_width = width.saturating_sub(4);
    for line in &mut document.lines {
        let used: usize = line
            .spans
            .iter()
            .map(|span| display_width(&span.text))
            .sum();
        line.spans
            .insert(0, RenderSpan::decoration("│ ", border_style));
        if inner_width > used {
            line.spans.push(RenderSpan::decoration(
                " ".repeat(inner_width - used),
                theme.app_style(),
            ));
        }
        line.spans.push(RenderSpan::decoration(" │", border_style));
    }

    let previous_final_break = document.breaks.last().copied().unwrap_or(Break::End);
    if let Some(boundary) = document.breaks.last_mut() {
        *boundary = Break::BlockBreak;
    }
    document
        .lines
        .insert(0, labeled_top_line(width, border_color, label, theme));
    document.breaks.insert(0, Break::HardBreak);
    document
        .lines
        .push(labeled_bottom_line(width, border_color, theme));
    document.breaks.push(previous_final_break);
}

fn frame_user_card_lines(document: &mut Document<Style>, start: usize, width: usize, theme: Theme) {
    if !theme.skin.frame_style.is_framed() || width < 3 {
        return;
    }

    let Some(end) = document.lines.len().checked_sub(1) else {
        return;
    };
    if start > end {
        return;
    }

    let (tl, tr, bl, br) = theme.skin.frame_style.corners();
    let border_style = Style::default().fg(theme.border).bg(theme.root_bg);
    let horizontal = "─".repeat(width.saturating_sub(2));
    let top = RenderLine {
        spans: vec![RenderSpan::decoration(
            format!("{tl}{horizontal}{tr}"),
            border_style,
        )],
    };
    let bottom = RenderLine {
        spans: vec![RenderSpan::decoration(
            format!("{bl}{horizontal}{br}"),
            border_style,
        )],
    };
    document.lines[start] = top;
    document.lines[end] = bottom;
}

/// Full-width drawn divider (box-drawing line), not a character label string.
fn push_drawn_horizontal_rule(out: &mut TimelineDocument, theme: Theme, width: usize) {
    if width == 0 {
        return;
    }
    out.push_decoration(
        Line::from(Span::styled("─".repeat(width), root_muted_style(theme))),
        Break::SoftWrap,
    );
}

const REASONING_SCROLL_LINES: usize = 3;
const REASONING_PLAIN_TITLE_MAX_COLS: usize = 80;

#[allow(clippy::too_many_arguments)]
fn build_reasoning_lines(
    out: &mut TimelineDocument,
    reasoning: &ReasoningView,
    theme: Theme,
    width: usize,
    display: ThoughtsDisplayMode,
    toggled: bool,
    next_reasoning: bool,
    compact_group_elapsed_ms: Option<u64>,
) -> bool {
    let content_width = width.saturating_sub(2).max(1);
    let parsed = parse_reasoning(&reasoning.text);
    let fallback_title = if reasoning.streaming {
        "Thinking"
    } else {
        "Thought"
    };
    let preview_title = if parsed.preview.is_empty() {
        fallback_title
    } else {
        parsed.preview
    };
    let elapsed = compact_group_elapsed_ms
        .map(format_elapsed_duration)
        .unwrap_or_else(|| format_reasoning_elapsed(reasoning));

    let display = match display {
        ThoughtsDisplayMode::Result => ThoughtsDisplayMode::Compact,
        mode => mode,
    };

    let collapsed = display == ThoughtsDisplayMode::Full && toggled;
    let effective_display = if toggled
        && matches!(
            display,
            ThoughtsDisplayMode::Titles | ThoughtsDisplayMode::Scroll
        ) {
        ThoughtsDisplayMode::Full
    } else {
        display
    };

    if theme.skin.transcript_style.is_cards() {
        if effective_display == ThoughtsDisplayMode::Compact && next_reasoning {
            return false;
        }
        let sep = theme.skin.separator_style.inline();
        let sep_width = display_width(sep);
        let marker_style = Style::default().fg(theme.warning).bg(theme.root_bg);
        let dim_style = Style::default().fg(theme.dim_text).bg(theme.root_bg);
        let title_style = Style::default()
            .fg(theme.muted_text)
            .bg(theme.root_bg)
            .add_modifier(Modifier::ITALIC);
        let label_prefix = if reasoning.streaming {
            "Thinking"
        } else {
            "Thought"
        };
        let status_label = if elapsed == "—" {
            label_prefix.to_string()
        } else {
            format!("{label_prefix}{sep}{elapsed}")
        };

        let max_inline = width.saturating_sub(display_width(&status_label) + 5 + sep_width);
        let max_header = width.saturating_sub(display_width(&status_label) + 9 + sep_width);
        let (header_title, frame_body) = match (parsed.title, parsed.body.trim().is_empty()) {
            (Some(title), true) if display_width(title) <= max_inline => {
                (Some(title), String::new())
            }
            (Some(title), true) => (None, title.to_string()),
            (Some(title), false) if display_width(title) <= max_header => {
                (Some(title), parsed.body.as_ref().to_string())
            }
            (Some(title), false) => (None, format!("{title}\n{}", parsed.body)),
            (None, _) => (None, parsed.body.as_ref().to_string()),
        };
        let has_frame_body = !frame_body.trim().is_empty();

        if collapsed
            || matches!(
                effective_display,
                ThoughtsDisplayMode::Compact | ThoughtsDisplayMode::Titles
            )
            || !has_frame_body
        {
            let toggleable =
                collapsed || (effective_display == ThoughtsDisplayMode::Titles && has_frame_body);
            let marker = if toggleable { " ▸ " } else { " • " };
            let badge = if collapsed && has_frame_body {
                let inner_width = width.saturating_sub(4).max(1);
                let count = wrapped_non_empty_line_count(&frame_body, inner_width).max(1);
                format_hidden_lines_badge(count)
            } else {
                String::new()
            };
            let mut spans = vec![
                RenderSpan::decoration(marker, marker_style),
                RenderSpan::decoration(status_label.clone(), dim_style),
            ];
            let preview_source = if !has_frame_body {
                header_title.map(str::to_string)
            } else if !parsed.preview.is_empty() {
                let source = if effective_display == ThoughtsDisplayMode::Compact {
                    animated_compact_reasoning_title(reasoning, preview_title, content_width)
                } else {
                    collapse_inline_whitespace(preview_title)
                };
                Some(source)
            } else {
                None
            };
            if let Some(preview_text) = preview_source {
                let reserved = 3 + display_width(&status_label) + sep_width + display_width(&badge);
                if width > reserved {
                    let max_title = width - reserved;
                    let shown = if !has_frame_body && !collapsed {
                        preview_text
                    } else {
                        tool_card::truncate_display_width(&preview_text, max_title)
                    };
                    let title_block = out.add_source(shown.clone());
                    let title_len = shown.chars().count();
                    spans.push(RenderSpan::decoration(sep, dim_style));
                    spans.push(RenderSpan::source(
                        shown,
                        title_style,
                        SourceRange::new(title_block, 0, title_len),
                    ));
                }
            } else if reasoning.streaming {
                spans.push(RenderSpan::decoration(" …", dim_style));
            }
            if !badge.is_empty() {
                spans.push(RenderSpan::decoration(badge, dim_style));
            }
            out.push_line(RenderLine { spans }, Break::End);
            return toggleable;
        }
        if width >= 8 {
            let inner_width = width.saturating_sub(4).max(1);
            let mut inner = TimelineDocument {
                document: Document::default(),
            };
            let body_block = inner.add_source(frame_body.clone());
            let chunks = wrap_text_to_width_with_offsets(&frame_body, inner_width);
            let visible = chunks
                .iter()
                .enumerate()
                .filter(|(_, chunk)| chunk.source_start_char != chunk.source_end_char)
                .map(|(index, _)| index)
                .collect::<Vec<_>>();
            let first = if effective_display == ThoughtsDisplayMode::Scroll {
                visible.len().saturating_sub(REASONING_SCROLL_LINES)
            } else {
                0
            };
            for &index in &visible[first..] {
                let chunk = &chunks[index];
                inner.push_line(
                    RenderLine {
                        spans: vec![RenderSpan::source(
                            chunk.text.clone(),
                            reasoning_text_style(theme),
                            SourceRange::new(
                                body_block,
                                chunk.source_start_char,
                                chunk.source_end_char,
                            ),
                        )],
                    },
                    chunk_boundary(&chunks, index),
                );
            }
            if !inner.document.lines.is_empty() {
                let (toggleable, chevron) = if effective_display == ThoughtsDisplayMode::Scroll {
                    let has_hidden = visible.len() > REASONING_SCROLL_LINES;
                    (has_hidden, if has_hidden { "▸ " } else { "" })
                } else {
                    (true, "▾ ")
                };
                let mut label = Vec::new();
                if !chevron.is_empty() {
                    label.push(RenderSpan::decoration(chevron, marker_style));
                }
                label.push(RenderSpan::decoration(status_label, marker_style));
                if let Some(title) = header_title {
                    label.push(RenderSpan::decoration(sep, dim_style));
                    label.push(RenderSpan::decoration(title.to_string(), title_style));
                }
                wrap_document_in_labeled_frame(
                    &mut inner.document,
                    width,
                    theme.border,
                    Some(label),
                    theme,
                );
                out.document.append(inner.document);
                return toggleable;
            }
        }
    }

    if display == ThoughtsDisplayMode::Compact {
        if next_reasoning {
            return false;
        }
        let compact_title =
            animated_compact_reasoning_title(reasoning, preview_title, content_width);
        push_reasoning_status_line(out, reasoning.streaming, &elapsed, theme, width);
        push_wrapped_reasoning_title(out, &compact_title, theme, width, Break::End);
        return false;
    }

    let suffix = format!(" · {elapsed}");
    let has_body = !parsed.body.trim().is_empty();

    if collapsed {
        let hidden_lines = wrapped_non_empty_line_count(&parsed.body, content_width).max(1);
        let badge = format_hidden_lines_badge(hidden_lines);
        let full_suffix = format!("{suffix}{badge}");
        let status_word = if reasoning.streaming {
            "Thinking"
        } else {
            "Thought"
        };
        let label = format!("▸ {status_word}: ");
        let compact_preview = collapse_inline_whitespace(parsed.preview);
        let available =
            width.saturating_sub(2 + display_width(&label) + display_width(&full_suffix));
        if available > 0 && !compact_preview.is_empty() {
            let shown = tool_card::truncate_display_width(&compact_preview, available);
            push_reasoning_title_line(out, &label, &shown, &full_suffix, theme, Break::End);
        } else {
            let fallback = tool_card::truncate_display_width(
                &format!("▸ {status_word}{full_suffix}"),
                content_width,
            );
            out.push_decoration(
                Line::from(Span::styled(
                    format!("  {fallback}"),
                    reasoning_label_style(theme),
                )),
                Break::End,
            );
        }
        return true;
    }

    if effective_display == ThoughtsDisplayMode::Titles {
        let chevron = if has_body { "▸ " } else { "" };
        if let Some(title) = parsed.title {
            push_reasoning_header(
                out,
                chevron,
                Some(title),
                reasoning.streaming,
                &elapsed,
                &suffix,
                theme,
                width,
            );
        } else if !parsed.preview.is_empty() {
            let summary =
                tool_card::truncate_display_width(parsed.preview, REASONING_PLAIN_TITLE_MAX_COLS);
            push_reasoning_header(
                out,
                chevron,
                Some(&summary),
                reasoning.streaming,
                &elapsed,
                &suffix,
                theme,
                width,
            );
        } else {
            push_reasoning_status_line(out, reasoning.streaming, &elapsed, theme, width);
        }
        return has_body;
    }

    let body = parsed.body.into_owned();
    let chunks = wrap_text_to_width_with_offsets(&body, content_width);
    let visible = chunks
        .iter()
        .enumerate()
        .filter(|(_, chunk)| chunk.source_start_char != chunk.source_end_char)
        .map(|(index, _)| index)
        .collect::<Vec<_>>();

    let (toggleable, chevron) = if effective_display == ThoughtsDisplayMode::Scroll {
        let has_hidden = visible.len() > REASONING_SCROLL_LINES;
        (has_hidden, if has_hidden { "▸ " } else { "" })
    } else if has_body {
        (true, "▾ ")
    } else {
        (toggled, "")
    };

    push_reasoning_header(
        out,
        chevron,
        parsed.title,
        reasoning.streaming,
        &elapsed,
        &suffix,
        theme,
        width,
    );

    let body_block = out.add_source(body);
    let first = if effective_display == ThoughtsDisplayMode::Scroll {
        visible.len().saturating_sub(REASONING_SCROLL_LINES)
    } else {
        0
    };
    let mut pushed = false;
    for &index in &visible[first..] {
        let chunk = &chunks[index];
        pushed = true;
        out.push_content(
            "  ",
            theme.app_style(),
            chunk.text.clone(),
            reasoning_text_style(theme),
            SourceRange::new(body_block, chunk.source_start_char, chunk.source_end_char),
            "",
            reasoning_text_style(theme),
            chunk_boundary(&chunks, index),
        );
    }

    if !pushed && reasoning.streaming {
        out.push_decoration(
            Line::from(Span::styled("  …", root_dim_style(theme))),
            Break::End,
        );
    }

    toggleable
}

#[allow(clippy::too_many_arguments)]
fn push_reasoning_header(
    out: &mut TimelineDocument,
    chevron: &str,
    title: Option<&str>,
    streaming: bool,
    elapsed: &str,
    suffix: &str,
    theme: Theme,
    width: usize,
) {
    if let Some(title) = title {
        let label = format!("{chevron}Thought: ");
        if 2 + display_width(&label) + display_width(title) + display_width(suffix) <= width {
            push_reasoning_title_line(out, &label, title, suffix, theme, Break::HardBreak);
        } else {
            push_reasoning_status_line_with_prefix(out, chevron, streaming, elapsed, theme, width);
            push_wrapped_reasoning_title(out, title, theme, width, Break::HardBreak);
        }
    } else {
        push_reasoning_status_line_with_prefix(out, chevron, streaming, elapsed, theme, width);
    }
}

fn collapse_inline_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for word in text.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

fn wrapped_non_empty_line_count(text: &str, width: usize) -> usize {
    if text.trim().is_empty() {
        return 0;
    }
    wrap_text_to_width_with_offsets(text, width.max(1))
        .into_iter()
        .filter(|chunk| chunk.source_start_char != chunk.source_end_char)
        .count()
}

fn format_hidden_lines_badge(hidden_lines: usize) -> String {
    if hidden_lines == 1 {
        " (+1 line)".to_string()
    } else {
        format!(" (+{hidden_lines} lines)")
    }
}

fn animated_compact_reasoning_title(
    reasoning: &ReasoningView,
    title: &str,
    width: usize,
) -> String {
    animated_compact_reasoning_title_at(reasoning, title, width, std::time::Instant::now())
}

fn animated_compact_reasoning_title_at(
    reasoning: &ReasoningView,
    title: &str,
    width: usize,
    now: std::time::Instant,
) -> String {
    let target = tool_card::truncate_display_width(title, width);
    let (Some(previous), Some(started_at)) = (
        reasoning.transition_from.as_deref(),
        reasoning.transition_started_at,
    ) else {
        return target;
    };
    let previous = {
        let parsed = parse_reasoning(previous);
        if parsed.preview.is_empty() {
            previous
        } else {
            parsed.preview
        }
    };
    let previous = tool_card::truncate_display_width(previous, width);
    let elapsed_ms = now.saturating_duration_since(started_at).as_millis();
    let frame = usize::try_from(
        elapsed_ms / u128::from(crate::frontend::tui::timeline::REASONING_TRANSITION_FRAME_MS),
    )
    .unwrap_or(usize::MAX);

    let previous = previous.graphemes(true).collect::<Vec<_>>();
    let target = target.graphemes(true).collect::<Vec<_>>();
    let positions = previous.len().max(target.len());
    let replaced = frame.min(positions);
    if replaced >= positions {
        return target.concat();
    }
    let mut rendered = String::new();
    for index in 0..positions {
        if index < replaced {
            if let Some(grapheme) = target.get(index) {
                rendered.push_str(grapheme);
            }
        } else if let Some(grapheme) = previous.get(index) {
            rendered.push_str(grapheme);
        }
    }
    tool_card::truncate_display_width(&rendered, width)
}

fn push_reasoning_status_line(
    out: &mut TimelineDocument,
    streaming: bool,
    elapsed: &str,
    theme: Theme,
    width: usize,
) {
    push_reasoning_status_line_with_prefix(out, "", streaming, elapsed, theme, width);
}

fn push_reasoning_status_line_with_prefix(
    out: &mut TimelineDocument,
    prefix: &str,
    streaming: bool,
    elapsed: &str,
    theme: Theme,
    width: usize,
) {
    let label = if streaming { "Thinking…" } else { "Thought" };
    let status = format!("  {prefix}{label} · {elapsed}");
    for line in wrap_text_to_width(&status, width) {
        out.push_decoration(
            Line::from(Span::styled(line, reasoning_label_style(theme))),
            Break::HardBreak,
        );
    }
}

fn push_reasoning_title_line(
    out: &mut TimelineDocument,
    label: &str,
    title: &str,
    suffix: &str,
    theme: Theme,
    boundary: Break,
) {
    let title_block = out.add_source(title.to_string());
    let title_len = title.chars().count();
    out.push_content(
        format!("  {label}"),
        reasoning_label_style(theme),
        title.to_string(),
        reasoning_label_style(theme),
        SourceRange::new(title_block, 0, title_len),
        suffix.to_string(),
        reasoning_label_style(theme),
        boundary,
    );
}

fn push_wrapped_reasoning_title(
    out: &mut TimelineDocument,
    title: &str,
    theme: Theme,
    width: usize,
    boundary: Break,
) {
    let title_block = out.add_source(title.to_string());
    let chunks = wrap_text_to_width_with_offsets(title, width.saturating_sub(2).max(1));
    let last_chunk = chunks.len().saturating_sub(1);

    for (index, chunk) in chunks.into_iter().enumerate() {
        if chunk.source_start_char == chunk.source_end_char {
            continue;
        }
        out.push_content(
            "  ",
            reasoning_label_style(theme),
            chunk.text,
            reasoning_label_style(theme),
            SourceRange::new(title_block, chunk.source_start_char, chunk.source_end_char),
            "",
            reasoning_label_style(theme),
            if index == last_chunk {
                boundary
            } else {
                Break::SoftWrap
            },
        );
    }
}

fn format_reasoning_elapsed(reasoning: &ReasoningView) -> String {
    let elapsed_ms = reasoning.duration_ms.or_else(|| {
        reasoning.started_at.map(|started_at| {
            u64::try_from(
                std::time::Instant::now()
                    .saturating_duration_since(started_at)
                    .as_millis(),
            )
            .unwrap_or(u64::MAX)
        })
    });
    elapsed_ms
        .map(format_elapsed_duration)
        .unwrap_or_else(|| "—".into())
}

fn format_elapsed_duration(elapsed_ms: u64) -> String {
    if elapsed_ms < 1_000 {
        format!("{elapsed_ms}ms")
    } else if elapsed_ms < 60_000 {
        format!("{}s", elapsed_ms / 1_000)
    } else {
        let total_seconds = elapsed_ms / 1_000;
        let minutes = total_seconds / 60;
        let seconds = total_seconds % 60;
        if seconds == 0 {
            format!("{minutes}m")
        } else {
            format!("{minutes}m {seconds}s")
        }
    }
}

struct ParsedReasoning<'a> {
    title: Option<&'a str>,
    body: std::borrow::Cow<'a, str>,
    preview: &'a str,
}

fn extract_explicit_reasoning_heading(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&hashes)
        && trimmed[hashes..]
            .chars()
            .next()
            .is_some_and(|ch| ch == ' ' || ch == '\t')
    {
        let heading = trimmed[hashes..].trim();
        if !heading.is_empty() {
            return Some(heading);
        }
    }
    if let Some(inner) = trimmed
        .strip_prefix("**")
        .and_then(|rest| rest.strip_suffix("**"))
    {
        let inner = inner.trim();
        if !inner.is_empty() && !inner.contains("**") {
            return Some(inner);
        }
    }
    None
}

fn normalize_reasoning_body(slice: &str) -> std::borrow::Cow<'_, str> {
    if slice.contains('\r') {
        std::borrow::Cow::Owned(slice.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        std::borrow::Cow::Borrowed(slice)
    }
}

fn parse_reasoning(text: &str) -> ParsedReasoning<'_> {
    let mut offset = 0;
    let mut first_span = None;
    for segment in text.split_inclusive('\n') {
        let line = segment.strip_suffix('\n').unwrap_or(segment);
        let line = line.strip_suffix('\r').unwrap_or(line);
        if !line.trim().is_empty() {
            first_span = Some((offset, line, offset + segment.len()));
            break;
        }
        offset += segment.len();
    }

    let Some((first_start, first_line, after_first)) = first_span else {
        return ParsedReasoning {
            title: None,
            body: std::borrow::Cow::Borrowed(""),
            preview: "",
        };
    };

    let mut body_after_title = &text[after_first..];
    while let Some(line_len) = body_after_title.find('\n') {
        if body_after_title[..line_len].trim().is_empty() {
            body_after_title = &body_after_title[line_len + 1..];
        } else {
            break;
        }
    }
    if body_after_title.trim().is_empty() {
        body_after_title = "";
    }

    if let Some(heading) = extract_explicit_reasoning_heading(first_line) {
        return ParsedReasoning {
            title: Some(heading),
            body: normalize_reasoning_body(body_after_title),
            preview: heading,
        };
    }

    let first_trimmed = first_line.trim();
    if display_width(first_trimmed) <= REASONING_PLAIN_TITLE_MAX_COLS {
        return ParsedReasoning {
            title: Some(first_trimmed),
            body: normalize_reasoning_body(body_after_title),
            preview: first_trimmed,
        };
    }

    ParsedReasoning {
        title: None,
        body: normalize_reasoning_body(&text[first_start..]),
        preview: first_trimmed,
    }
}

fn message_text(message: &MessageView) -> &str {
    if message.text.is_empty() && message.streaming {
        "…"
    } else {
        &message.text
    }
}

fn build_user_message(
    out: &mut TimelineDocument,
    message: &MessageView,
    theme: Theme,
    width: usize,
    mut thumbnails: Option<&mut Vec<Thumbnail>>,
) {
    if theme.skin.transcript_style.is_cards() && width >= 12 {
        build_card_user_message(out, message, theme, width, thumbnails);
        return;
    }
    let text = message_text(message);
    let card_start = out.document.lines.len();
    let content_width = width.saturating_sub(5).max(1);

    // 整段 text 一次 wrap，得到每个视觉行对应原文的字符区间。
    let chunks = wrap_text_to_width_with_offsets(text, content_width);
    let block_index = out.add_source(text.to_string());

    // 顶部空 card 行（decoration）
    push_user_card_line_into(out, "", None, width, theme, None);
    if theme.skin.frame_style.is_framed() {
        push_user_card_line_into(out, "", None, width, theme, None);
    }
    // 内容行：每个 chunk 一行
    let mut pushed = false;
    for (index, chunk) in chunks.iter().enumerate() {
        pushed = true;
        let boundary = chunk_boundary(&chunks, index);
        push_user_card_content_line_into(
            out,
            vec![if chunk.source_start_char < chunk.source_end_char {
                (
                    RenderSpan::source(
                        chunk.text.clone(),
                        user_prompt_panel_style(theme),
                        SourceRange::new(
                            block_index,
                            chunk.source_start_char,
                            chunk.source_end_char,
                        ),
                    ),
                    true,
                )
            } else {
                (
                    RenderSpan::decoration("", user_prompt_panel_style(theme)),
                    false,
                )
            }],
            None,
            width,
            theme,
            boundary,
        );
    }
    if !pushed && message.attachments.is_empty() && message.selected_skills.is_empty() {
        push_user_card_content_line_into(
            out,
            vec![(
                RenderSpan::decoration("", user_prompt_panel_style(theme)),
                false,
            )],
            None,
            width,
            theme,
            Break::SoftWrap,
        );
    }

    if !message.selected_skills.is_empty() {
        push_user_card_line_into(out, "", Some("SKILLS"), width, theme, None);
    }

    for (index, name) in message.selected_skills.iter().enumerate() {
        let skill_text = transcript_skill_text(index, name, content_width);
        let skill_block = out.add_source(skill_text.clone());
        push_user_card_content_line_into(
            out,
            transcript_skill_item_render_spans(
                index,
                &skill_text,
                skill_block,
                theme,
                theme.element_bg,
            ),
            None,
            width,
            theme,
            Break::SoftWrap,
        );
    }

    if !message.attachments.is_empty() {
        push_user_card_line_into(out, "", Some("ATTACHMENTS"), width, theme, None);
    }

    let mut numbering = AttachmentNumbering::default();
    for (attachment_index, attachment) in message.attachments.iter().enumerate() {
        let title = transcript_attachment_title(numbering.next(attachment));
        let attachment_text = transcript_attachment_text(&title, attachment, content_width);
        let attachment_block = out.add_source(attachment_text.clone());
        push_user_card_content_line_into(
            out,
            transcript_attachment_item_render_spans(
                title,
                &attachment_text,
                attachment_block,
                theme,
                theme.element_bg,
            ),
            None,
            width,
            theme,
            Break::SoftWrap,
        );
        if let Some(images) = &mut thumbnails
            && width > 5
            && graphics::previewable(attachment)
        {
            images.push(Thumbnail {
                source: ThumbnailSource::Attachment(attachment_index),
                line: out.document.lines.len(),
                column: 3,
                width: content_width.min(THUMBNAIL_WIDTH) as u16,
            });
            for _ in 0..THUMBNAIL_HEIGHT {
                push_user_card_line_into(out, "", None, width, theme, None);
            }
        }
    }

    if message.queued {
        push_user_card_line_into(out, "", Some("QUEUED"), width, theme, None);
    }

    // 底部空 card 行（decoration）
    push_user_card_line_into(out, "", None, width, theme, None);
    if theme.skin.frame_style.is_framed() {
        push_user_card_line_into(out, "", None, width, theme, None);
    }
    frame_user_card_lines(&mut out.document, card_start, width, theme);
}

/// 与 `push_user_card_line` 等价的构造，并同时记录 Span 级来源。
/// `origin` 为 `None` 表示装饰行（顶部 spacer / QUEUED badge / 底部 spacer），
/// 否则为 `(block_index, content_prefix_chars, source_start, source_end)`。
fn push_user_card_line_into(
    out: &mut TimelineDocument,
    content: &str,
    badge: Option<&str>,
    width: usize,
    theme: Theme,
    origin: Option<(usize, usize, usize, usize)>,
) {
    let content = match origin {
        Some((block_index, _, start, end)) if start < end => (
            RenderSpan::source(
                content,
                user_prompt_panel_style(theme),
                SourceRange::new(block_index, start, end),
            ),
            true,
        ),
        _ => (
            RenderSpan::decoration(content, user_prompt_panel_style(theme)),
            false,
        ),
    };
    push_user_card_content_line_into(out, vec![content], badge, width, theme, Break::SoftWrap);
}

fn chunk_boundary(chunks: &[crate::frontend::tui::measure::WrappedChunk], index: usize) -> Break {
    let Some(current) = chunks.get(index) else {
        return Break::SoftWrap;
    };
    let Some(next) = chunks.get(index + 1) else {
        return Break::SoftWrap;
    };
    if next.source_start_char > current.source_end_char {
        Break::HardBreak
    } else {
        Break::SoftWrap
    }
}

fn push_user_card_content_line_into(
    out: &mut TimelineDocument,
    content_spans: Vec<(RenderSpan<ratatui::style::Style>, bool)>,
    badge: Option<&str>,
    width: usize,
    theme: Theme,
    boundary: Break,
) {
    let framed = theme.skin.frame_style.is_framed() && width >= 3;
    let bar_style = if framed {
        Style::default().fg(theme.border).bg(theme.root_bg)
    } else {
        surface::accent_style(
            theme,
            surface::SurfaceEmphasis::User,
            surface::SurfaceKind::Root,
        )
    };
    let pad_style = user_prompt_padding_style(theme);
    let badge_style = queued_badge_style(theme);
    let left_edge = if framed {
        "│"
    } else {
        surface::ACCENT_BAR_GLYPH
    };

    let mut spans = vec![
        RenderSpan::decoration(left_edge, bar_style),
        RenderSpan::decoration("  ", pad_style),
    ];

    if let Some(badge) = badge {
        spans.push(RenderSpan::decoration(" ", badge_style));
        spans.push(RenderSpan::decoration(badge, badge_style));
        spans.push(RenderSpan::decoration(" ", badge_style));
        spans.push(RenderSpan::decoration(" ", pad_style));
    }

    let has_source = content_spans.iter().any(|(_, source)| *source);
    spans.extend(content_spans.into_iter().map(|(span, _)| span));

    let used = spans.iter().map(|span| display_width(&span.text)).sum();
    let target_width = width.saturating_sub(usize::from(framed));
    if target_width > used {
        spans.push(RenderSpan::decoration(
            " ".repeat(target_width - used),
            pad_style,
        ));
    } else if !framed {
        spans.push(RenderSpan::decoration("  ", pad_style));
    }
    if framed {
        spans.push(RenderSpan::decoration(
            "│",
            Style::default().fg(theme.border).bg(theme.root_bg),
        ));
    }

    out.push_line(
        RenderLine { spans },
        if has_source {
            boundary
        } else {
            Break::SoftWrap
        },
    );
}

fn build_card_user_message(
    out: &mut TimelineDocument,
    message: &MessageView,
    theme: Theme,
    width: usize,
    mut thumbnails: Option<&mut Vec<Thumbnail>>,
) {
    let text = message_text(message);
    let max_box_width = ((width * 4) / 5).max(32).min(width);
    let max_content_width = max_box_width.saturating_sub(4).max(1);

    let chunks = wrap_text_to_width_with_offsets(text, max_content_width);
    let mut inner = TimelineDocument {
        document: Document::default(),
    };
    let block_index = inner.add_source(text.to_string());
    let text_style = Style::default().fg(theme.text).bg(theme.root_bg);
    let badge_style = Style::default()
        .fg(theme.user)
        .bg(theme.root_bg)
        .add_modifier(Modifier::BOLD);

    let mut pushed = false;
    for (index, chunk) in chunks.iter().enumerate() {
        pushed = true;
        let boundary = chunk_boundary(&chunks, index);
        if chunk.source_start_char < chunk.source_end_char {
            inner.push_line(
                RenderLine {
                    spans: vec![RenderSpan::source(
                        chunk.text.clone(),
                        text_style,
                        SourceRange::new(
                            block_index,
                            chunk.source_start_char,
                            chunk.source_end_char,
                        ),
                    )],
                },
                boundary,
            );
        } else {
            inner.push_line(
                RenderLine {
                    spans: vec![RenderSpan::decoration("", text_style)],
                },
                Break::SoftWrap,
            );
        }
    }
    if !pushed && message.attachments.is_empty() && message.selected_skills.is_empty() {
        inner.push_line(
            RenderLine {
                spans: vec![RenderSpan::decoration("", text_style)],
            },
            Break::SoftWrap,
        );
    }

    if !message.selected_skills.is_empty() {
        inner.push_line(
            RenderLine {
                spans: vec![RenderSpan::decoration("SKILLS", badge_style)],
            },
            Break::HardBreak,
        );
        for (index, name) in message.selected_skills.iter().enumerate() {
            let skill_text = transcript_skill_text(index, name, max_content_width);
            let skill_block = inner.add_source(skill_text.clone());
            let spans = transcript_skill_item_render_spans(
                index,
                &skill_text,
                skill_block,
                theme,
                theme.root_bg,
            )
            .into_iter()
            .map(|(span, _)| span)
            .collect();
            inner.push_line(RenderLine { spans }, Break::SoftWrap);
        }
    }

    if !message.attachments.is_empty() {
        inner.push_line(
            RenderLine {
                spans: vec![RenderSpan::decoration("ATTACHMENTS", badge_style)],
            },
            Break::HardBreak,
        );
        let mut numbering = AttachmentNumbering::default();
        for (attachment_index, attachment) in message.attachments.iter().enumerate() {
            let title = transcript_attachment_title(numbering.next(attachment));
            let attachment_text = transcript_attachment_text(&title, attachment, max_content_width);
            let attachment_block = inner.add_source(attachment_text.clone());
            let spans = transcript_attachment_item_render_spans(
                title,
                &attachment_text,
                attachment_block,
                theme,
                theme.root_bg,
            )
            .into_iter()
            .map(|(span, _)| span)
            .collect();
            inner.push_line(RenderLine { spans }, Break::SoftWrap);
            if let Some(images) = &mut thumbnails
                && graphics::previewable(attachment)
            {
                let width = max_content_width.min(THUMBNAIL_WIDTH);
                images.push(Thumbnail {
                    source: ThumbnailSource::Attachment(attachment_index),
                    line: out.document.lines.len() + 1 + inner.document.lines.len(),
                    column: 2,
                    width: width as u16,
                });
                for _ in 0..THUMBNAIL_HEIGHT {
                    inner.push_line(
                        RenderLine {
                            spans: vec![RenderSpan::decoration(" ".repeat(width), text_style)],
                        },
                        Break::SoftWrap,
                    );
                }
            }
        }
    }

    if message.queued {
        inner.push_line(
            RenderLine {
                spans: vec![RenderSpan::decoration("QUEUED", queued_badge_style(theme))],
            },
            Break::HardBreak,
        );
    }

    let max_line_width = inner
        .document
        .lines
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| display_width(&span.text))
                .sum::<usize>()
        })
        .max()
        .unwrap_or(0);
    let label = vec![
        RenderSpan::decoration(
            "❯ ",
            Style::default()
                .fg(theme.user)
                .bg(theme.root_bg)
                .add_modifier(Modifier::BOLD),
        ),
        RenderSpan::decoration(
            "You",
            Style::default()
                .fg(theme.muted_text)
                .bg(theme.root_bg)
                .add_modifier(Modifier::BOLD),
        ),
    ];
    let label_width: usize = label.iter().map(|span| display_width(&span.text)).sum();
    let min_box_width = (label_width + 6).max(12);
    let box_width = (max_line_width + 4).max(min_box_width).min(max_box_width);
    wrap_document_in_labeled_frame(
        &mut inner.document,
        box_width,
        theme.border,
        Some(label),
        theme,
    );
    out.document.append(inner.document);
}

fn assistant_markdown_content_width(width: usize, theme: Theme) -> usize {
    if theme.skin.transcript_style.is_cards() && width >= 8 {
        width.saturating_sub(4).max(1)
    } else {
        width.saturating_sub(2).max(1)
    }
}

#[allow(clippy::too_many_arguments)]
fn build_assistant_message_lines(
    out: &mut TimelineDocument,
    text: &str,
    streaming: bool,
    theme: Theme,
    width: usize,
    streaming_markdown: Option<&mut StreamingMarkdownRenderer>,
    fade: Option<AssistantFade<'_>>,
    model_label: Option<&str>,
    thumbnails: Option<&mut Vec<Thumbnail>>,
) {
    if text.is_empty() {
        out.push_decoration(
            Line::from(Span::styled("  …", root_muted_style(theme))),
            Break::End,
        );
        return;
    }

    if let Some(result) = try_parse_structured_subagent_result(text) {
        out.document.append(pad_card_document(
            structured_subagent::render_structured_subagent_result_document(
                &result,
                theme,
                card_content_width(width, theme),
            ),
            width,
            theme,
        ));
        return;
    }

    let content_width = assistant_markdown_content_width(width, theme);
    let mut document = match streaming_markdown {
        Some(renderer) if streaming => renderer.render(text),
        _ if !streaming && thumbnails.is_some() && text.contains("![") => {
            let (document, slots) = crate::frontend::tui::markdown::render_assistant_images(
                text,
                theme,
                content_width,
                THUMBNAIL_HEIGHT,
            );
            let top = out.document.lines.len()
                + usize::from(theme.skin.transcript_style.is_cards() && width >= 8);
            thumbnails
                .unwrap()
                .extend(slots.into_iter().map(|(line, path)| Thumbnail {
                    source: ThumbnailSource::Workspace(path),
                    line: top + line,
                    column: 2,
                    width: content_width.min(THUMBNAIL_WIDTH) as u16,
                }));
            document
        }
        _ => render_markdown_document(text, theme, MarkdownRenderOptions::new(content_width)),
    };
    if let Some(fade) = fade {
        assistant_fade::apply_fade(&mut document, fade);
    }
    if theme.skin.transcript_style.is_cards() && width >= 8 {
        let name = model_label
            .map(str::trim)
            .filter(|label| !label.is_empty() && *label != "pending runtime model")
            .unwrap_or("Assistant");
        let max_label = width.saturating_sub(9).max(1);
        let clipped_name = one_line_snippet(name, max_label);
        let accent_style = Style::default()
            .fg(theme.accent)
            .bg(theme.root_bg)
            .add_modifier(Modifier::BOLD);
        let label = vec![
            RenderSpan::decoration("✦ ", accent_style),
            RenderSpan::decoration(clipped_name, accent_style),
        ];
        wrap_document_in_labeled_frame(&mut document, width, theme.border, Some(label), theme);
        out.document.append(document);
        return;
    }
    for line in &mut document.lines {
        line.spans
            .insert(0, RenderSpan::decoration("  ", theme.app_style()));
    }
    out.document.append(document);
}

fn append_card_document(
    out: &mut TimelineDocument,
    document: Document<Style>,
    width: usize,
    theme: Theme,
) {
    out.document
        .append(pad_card_document(document, width, theme));
}

fn append_tool_document(
    out: &mut TimelineDocument,
    mut document: Document<Style>,
    width: usize,
    theme: Theme,
) {
    if theme.skin.frame_style.is_framed() && document.lines.len() <= 1 {
        pad_card_lines(&mut document, 0, width);
        out.document.append(document);
    } else {
        append_card_document(out, document, width, theme);
    }
}

fn build_todo_card(
    out: &mut TimelineDocument,
    todo: &crate::frontend::tui::timeline::TodoView,
    theme: Theme,
    width: usize,
) {
    append_card_document(
        out,
        todo_card::render_todo_card_document(todo, theme, card_content_width(width, theme)),
        width,
        theme,
    );
}

fn build_permission_lines(
    out: &mut TimelineDocument,
    permission: &PermissionView,
    theme: Theme,
    width: usize,
) {
    if permission.status != PermissionPromptStatus::Pending {
        append_card_document(
            out,
            tool_card::render_permission_card_document(
                permission,
                theme,
                card_content_width(width, theme),
            ),
            width,
            theme,
        );
    }
}

const AUTO_REVIEW_INDENT: &str = "  ";

fn build_auto_review_lines(
    out: &mut TimelineDocument,
    decision: &crate::frontend::tui::timeline::AutoReviewDecisionView,
    theme: Theme,
    width: usize,
    expanded: bool,
) {
    let card_width = width;
    let width = card_content_width(width, theme);
    let content_width = width.saturating_sub(display_width(AUTO_REVIEW_INDENT));
    if content_width == 0 {
        return;
    }
    let start = out.document.lines.len();
    let status = if decision.allowed {
        "approved"
    } else {
        "denied"
    };
    let title = format!(
        "⛨ Auto-review {status} {} · {}{}",
        decision.tool_name,
        decision.approval,
        if expanded {
            " · collapse"
        } else {
            " · expand"
        },
    );
    let status_style = auto_review_status_style(decision.allowed, theme);
    for line in wrap_text_to_width(&title, content_width) {
        out.push_decoration(
            Line::from(vec![
                Span::styled(AUTO_REVIEW_INDENT, status_style),
                Span::styled(line, status_style),
            ]),
            Break::HardBreak,
        );
    }
    if expanded {
        let risk = decision.risk.as_deref().unwrap_or("unknown");
        let detail = format!(
            "risk {risk} · {} · call {}",
            decision.rationale, decision.call_id,
        );
        push_auto_review_text(
            out,
            &detail,
            root_dim_style(theme),
            content_width,
            Break::HardBreak,
        );
    }
    pad_card_lines(&mut out.document, start, card_width);
}

fn auto_review_status_style(allowed: bool, theme: Theme) -> Style {
    Style::default()
        .fg(if allowed { theme.success } else { theme.error })
        .bg(theme.root_bg)
}

fn push_auto_review_text(
    out: &mut TimelineDocument,
    text: &str,
    style: Style,
    width: usize,
    final_boundary: Break,
) {
    let block = out.add_source(text);
    let chunks = wrap_text_to_width_with_offsets(text, width.max(1));
    for (index, chunk) in chunks.iter().enumerate() {
        if chunk.source_start_char < chunk.source_end_char {
            out.push_line(
                RenderLine {
                    spans: vec![
                        RenderSpan::decoration(AUTO_REVIEW_INDENT, style),
                        RenderSpan::source(
                            chunk.text.clone(),
                            style,
                            SourceRange::new(block, chunk.source_start_char, chunk.source_end_char),
                        ),
                    ],
                },
                if index + 1 < chunks.len() {
                    chunk_boundary(&chunks, index)
                } else {
                    final_boundary
                },
            );
        }
    }
}

fn build_error_lines(
    out: &mut TimelineDocument,
    error: &ErrorView,
    theme: Theme,
    width: usize,
    translator: &Translator,
) {
    let localized = error
        .model_failure
        .map(|failure| translator.model_failure_message(failure));
    let message = localized.as_deref().unwrap_or(&error.message);
    let details = error
        .details
        .as_deref()
        .or_else(|| localized.as_ref().map(|_| error.message.as_str()))
        .filter(|text| !text.is_empty());
    if theme.skin.transcript_style.is_cards() && width >= 8 {
        let inner_width = width.saturating_sub(4).max(1);
        let mut inner = TimelineDocument {
            document: Document::default(),
        };
        let msg_style = Style::default()
            .fg(theme.error)
            .bg(theme.root_bg)
            .add_modifier(Modifier::BOLD);
        let detail_style = Style::default().fg(theme.muted_text).bg(theme.root_bg);
        push_card_text(&mut inner, message, msg_style, inner_width);
        if let Some(details) = details {
            inner.push_line(
                RenderLine {
                    spans: vec![RenderSpan::decoration("", theme.app_style())],
                },
                Break::HardBreak,
            );
            push_card_text(&mut inner, details, detail_style, inner_width);
        }
        let label = vec![
            RenderSpan::decoration("✕ ", msg_style),
            RenderSpan::decoration(translator.t("error.title"), msg_style),
        ];
        wrap_document_in_labeled_frame(&mut inner.document, width, theme.error, Some(label), theme);
        out.document.append(inner.document);
        return;
    }
    let card_width = width;
    let width = card_content_width(width, theme);
    if width == 0 {
        return;
    }
    let start = out.document.lines.len();
    let bar = card_bar_style(theme.error, theme.root_bg);
    let fill = ratatui::style::Style::default().bg(theme.elevated_bg);
    push_error_decoration(out, width, bar, fill);
    push_error_content(
        out,
        message,
        elevated_error_message_style(theme),
        bar,
        width,
    );
    if let Some(details) = details {
        push_error_decoration(out, width, bar, fill);
        push_error_content(out, details, elevated_error_detail_style(theme), bar, width);
    }
    push_error_decoration(out, width, bar, fill);
    pad_card_lines(&mut out.document, start, card_width);
}

fn build_user_shell_lines(
    out: &mut TimelineDocument,
    shell: &crate::frontend::tui::timeline::UserShellView,
    theme: Theme,
    width: usize,
) {
    if theme.skin.transcript_style.is_cards() && width >= 10 {
        let inner_width = width.saturating_sub(4).max(1);
        let mut inner = TimelineDocument {
            document: Document::default(),
        };
        let body_style = Style::default().fg(theme.text).bg(theme.root_bg);
        let stderr_style = Style::default().fg(theme.error).bg(theme.root_bg);
        let muted_style = Style::default().fg(theme.muted_text).bg(theme.root_bg);
        let mut has_body = false;
        for (text, style) in [
            (shell.stdout.as_str(), body_style),
            (shell.stderr.as_str(), stderr_style),
        ] {
            let text = text.trim_end_matches('\n');
            if text.is_empty() {
                continue;
            }
            if has_body {
                inner.push_line(
                    RenderLine {
                        spans: vec![RenderSpan::decoration("", theme.app_style())],
                    },
                    Break::HardBreak,
                );
            }
            has_body = true;
            push_card_text(&mut inner, text, style, inner_width);
        }
        let status = match &shell.result {
            None => Some(("running".to_string(), muted_style)),
            Some(Ok(result)) if result.cancelled => Some(("cancelled".to_string(), muted_style)),
            Some(Ok(result)) => {
                let mut status = result.exit_code.map_or_else(
                    || format!("{} finished", result.shell),
                    |code| format!("exit {code}"),
                );
                if result.stdout.truncated || result.stderr.truncated {
                    status.push_str(theme.skin.separator_style.inline());
                    status.push_str("output truncated");
                }
                Some((status, muted_style))
            }
            Some(Err(error)) => Some((format!("failed: {error}"), stderr_style)),
        };
        if let Some((status, style)) = status {
            if has_body {
                inner.push_line(
                    RenderLine {
                        spans: vec![RenderSpan::decoration("", theme.app_style())],
                    },
                    Break::HardBreak,
                );
            }
            push_card_text(&mut inner, &status, style, inner_width);
        }
        let cmd_style = Style::default()
            .fg(theme.user)
            .bg(theme.root_bg)
            .add_modifier(Modifier::BOLD);
        let max_cmd = width.saturating_sub(9).max(1);
        let label = vec![
            RenderSpan::decoration("! ", cmd_style),
            RenderSpan::decoration(one_line_snippet(&shell.command, max_cmd), cmd_style),
        ];
        wrap_document_in_labeled_frame(&mut inner.document, width, theme.user, Some(label), theme);
        out.document.append(inner.document);
        return;
    }
    let card_width = width;
    let width = card_content_width(width, theme);
    if width == 0 {
        return;
    }
    let start = out.document.lines.len();
    let bar = card_bar_style(theme.user, theme.root_bg);
    let fill = ratatui::style::Style::default().bg(theme.elevated_bg);
    let heading_style = ratatui::style::Style::default()
        .fg(theme.user)
        .bg(theme.elevated_bg)
        .add_modifier(ratatui::style::Modifier::BOLD);
    let body_style = ratatui::style::Style::default()
        .fg(theme.text)
        .bg(theme.elevated_bg);
    let stderr_style = ratatui::style::Style::default()
        .fg(theme.error)
        .bg(theme.elevated_bg);
    let muted_style = ratatui::style::Style::default()
        .fg(theme.muted_text)
        .bg(theme.elevated_bg);

    push_error_decoration(out, width, bar, fill);
    push_error_content(
        out,
        &format!("! {}", shell.command),
        heading_style,
        bar,
        width,
    );

    for (text, style) in [
        (shell.stdout.as_str(), body_style),
        (shell.stderr.as_str(), stderr_style),
    ] {
        let text = text.trim_end_matches('\n');
        if text.is_empty() {
            continue;
        }
        push_error_decoration(out, width, bar, fill);
        push_error_content(out, text, style, bar, width);
    }

    let status = match &shell.result {
        None => Some(("running".to_string(), muted_style)),
        Some(Ok(result)) if result.cancelled => Some(("cancelled".to_string(), muted_style)),
        Some(Ok(result)) => {
            let mut status = result.exit_code.map_or_else(
                || format!("{} finished", result.shell),
                |code| format!("exit {code}"),
            );
            if result.stdout.truncated || result.stderr.truncated {
                status.push_str(" · output truncated");
            }
            Some((status, muted_style))
        }
        Some(Err(error)) => Some((format!("failed: {error}"), stderr_style)),
    };
    if let Some((status, style)) = status {
        push_error_decoration(out, width, bar, fill);
        push_error_content(out, &status, style, bar, width);
    }
    push_error_decoration(out, width, bar, fill);
    pad_card_lines(&mut out.document, start, card_width);
}

fn push_card_text(out: &mut TimelineDocument, content: &str, style: Style, width: usize) {
    let block = out.add_source(content);
    let chunks = wrap_text_to_width_with_offsets(content, width.max(1));
    for (index, chunk) in chunks.iter().enumerate() {
        let boundary = chunk_boundary(&chunks, index);
        if chunk.source_start_char < chunk.source_end_char {
            out.push_line(
                RenderLine {
                    spans: vec![RenderSpan::source(
                        chunk.text.clone(),
                        style,
                        SourceRange::new(block, chunk.source_start_char, chunk.source_end_char),
                    )],
                },
                boundary,
            );
        } else {
            out.push_line(
                RenderLine {
                    spans: vec![RenderSpan::decoration("", style)],
                },
                Break::SoftWrap,
            );
        }
    }
}

fn push_error_decoration(
    out: &mut TimelineDocument,
    width: usize,
    bar: ratatui::style::Style,
    fill: ratatui::style::Style,
) {
    let mut spans = vec![RenderSpan::decoration(surface::ACCENT_BAR_GLYPH, bar)];
    if width > 1 {
        spans.push(RenderSpan::decoration(" ".repeat(width - 1), fill));
    }
    out.push_line(RenderLine { spans }, Break::SoftWrap);
}

fn push_error_content(
    out: &mut TimelineDocument,
    content: &str,
    value_style: ratatui::style::Style,
    bar: ratatui::style::Style,
    width: usize,
) {
    if width == 1 {
        out.push_line(
            RenderLine {
                spans: vec![RenderSpan::decoration(surface::ACCENT_BAR_GLYPH, bar)],
            },
            Break::SoftWrap,
        );
        return;
    }
    let has_padding = width > 2;
    let content_width = width.saturating_sub(1 + usize::from(has_padding)).max(1);
    let block = out.add_source(content);
    let chunks = wrap_text_to_width_with_offsets(content, content_width);
    for (index, chunk) in chunks.iter().enumerate() {
        let mut spans = vec![RenderSpan::decoration(surface::ACCENT_BAR_GLYPH, bar)];
        if has_padding {
            spans.push(RenderSpan::decoration(" ", value_style));
        }
        if chunk.source_start_char < chunk.source_end_char {
            spans.push(RenderSpan::source(
                chunk.text.clone(),
                value_style,
                SourceRange::new(block, chunk.source_start_char, chunk.source_end_char),
            ));
        }
        let used = spans.iter().map(|span| display_width(&span.text)).sum();
        if width > used {
            spans.push(RenderSpan::decoration(
                " ".repeat(width - used),
                value_style,
            ));
        }
        out.push_line(RenderLine { spans }, chunk_boundary(&chunks, index));
    }
}

fn card_bar_style(
    accent: ratatui::style::Color,
    bg: ratatui::style::Color,
) -> ratatui::style::Style {
    ratatui::style::Style::default().fg(accent).bg(bg)
}

fn transcript_skill_text(index: usize, name: &str, content_width: usize) -> String {
    let title = format!("skill {}", index + 1);
    let prefix_width = display_width(&format!("{title} · "));
    let detail = one_line_snippet(
        name.trim(),
        content_width.saturating_sub(prefix_width + 2).max(1),
    );

    if detail.is_empty() {
        title
    } else {
        format!("{title} · {detail}")
    }
}

fn transcript_skill_item_render_spans(
    index: usize,
    skill_text: &str,
    block_index: usize,
    theme: Theme,
    bg: Color,
) -> Vec<(RenderSpan<ratatui::style::Style>, bool)> {
    let title = format!("skill {}", index + 1);
    let detail = skill_text
        .strip_prefix(&title)
        .unwrap_or(skill_text)
        .trim_start()
        .trim_start_matches('·')
        .trim_start()
        .to_string();

    let title_len = title.chars().count();
    let pad_style = Style::default().fg(theme.muted_text).bg(bg);
    let title_style = Style::default()
        .fg(theme.user)
        .bg(bg)
        .add_modifier(Modifier::BOLD);
    let item_style = Style::default().fg(theme.text).bg(bg);
    let mut spans = vec![
        (RenderSpan::decoration("↳ ", pad_style), false),
        (
            RenderSpan::source(
                title,
                title_style,
                SourceRange::new(block_index, 0, title_len),
            ),
            true,
        ),
    ];
    if !detail.is_empty() {
        let detail_start = skill_text
            .chars()
            .count()
            .saturating_sub(detail.chars().count());
        spans.push((RenderSpan::decoration(" · ", pad_style), false));
        spans.push((
            RenderSpan::source_with_join(
                detail.clone(),
                item_style,
                SourceRange::new(
                    block_index,
                    detail_start,
                    detail_start + detail.chars().count(),
                ),
                CopyJoin::Space,
            ),
            true,
        ));
    }
    spans
}

fn transcript_attachment_title(ordinal: AttachmentOrdinal) -> String {
    match ordinal {
        AttachmentOrdinal::Image(number) => format!("image {number}"),
        AttachmentOrdinal::File(number) => format!("file {number}"),
    }
}

fn transcript_attachment_text(
    title: &str,
    attachment: &UserAttachment,
    content_width: usize,
) -> String {
    let prefix_width = display_width(&format!("{title} · "));
    let detail = one_line_snippet(
        &attachment_source_label(attachment),
        content_width.saturating_sub(prefix_width + 2).max(1),
    );

    if detail.is_empty() {
        title.to_string()
    } else {
        format!("{title} · {detail}")
    }
}

fn transcript_attachment_item_render_spans(
    title: String,
    attachment_text: &str,
    block_index: usize,
    theme: Theme,
    bg: Color,
) -> Vec<(RenderSpan<ratatui::style::Style>, bool)> {
    let detail = attachment_text
        .strip_prefix(&title)
        .unwrap_or(attachment_text)
        .trim_start()
        .trim_start_matches('·')
        .trim_start()
        .to_string();

    let title_len = title.chars().count();
    let pad_style = Style::default().fg(theme.muted_text).bg(bg);
    let title_style = Style::default()
        .fg(theme.user)
        .bg(bg)
        .add_modifier(Modifier::BOLD);
    let item_style = Style::default().fg(theme.text).bg(bg);
    let mut spans = vec![
        (RenderSpan::decoration("↳ ", pad_style), false),
        (
            RenderSpan::source(
                title,
                title_style,
                SourceRange::new(block_index, 0, title_len),
            ),
            true,
        ),
    ];
    if !detail.is_empty() {
        let detail_start = attachment_text
            .chars()
            .count()
            .saturating_sub(detail.chars().count());
        spans.push((RenderSpan::decoration(" · ", pad_style), false));
        spans.push((
            RenderSpan::source_with_join(
                detail.clone(),
                item_style,
                SourceRange::new(
                    block_index,
                    detail_start,
                    detail_start + detail.chars().count(),
                ),
                CopyJoin::Space,
            ),
            true,
        ));
    }
    spans
}

fn attachment_source_label(attachment: &UserAttachment) -> String {
    let label = attachment.label.trim();
    if !label.is_empty() {
        return label.to_string();
    }

    let mime = attachment.mime.trim();
    if !mime.is_empty() {
        return mime.to_string();
    }

    "attachment".into()
}

fn user_prompt_panel_style(theme: Theme) -> ratatui::style::Style {
    ratatui::style::Style::default()
        .fg(theme.text)
        .bg(theme.element_bg)
}

fn user_prompt_padding_style(theme: Theme) -> ratatui::style::Style {
    ratatui::style::Style::default()
        .fg(theme.muted_text)
        .bg(theme.element_bg)
}

fn queued_badge_style(theme: Theme) -> ratatui::style::Style {
    ratatui::style::Style::default()
        .fg(theme.on_accent)
        .bg(theme.user)
        .add_modifier(Modifier::BOLD)
}

fn elevated_error_message_style(theme: Theme) -> ratatui::style::Style {
    ratatui::style::Style::default()
        .fg(theme.error)
        .bg(theme.elevated_bg)
        .add_modifier(Modifier::BOLD)
}

fn elevated_error_detail_style(theme: Theme) -> ratatui::style::Style {
    ratatui::style::Style::default()
        .fg(theme.muted_text)
        .bg(theme.elevated_bg)
}

fn root_muted_style(theme: Theme) -> ratatui::style::Style {
    ratatui::style::Style::default()
        .fg(theme.muted_text)
        .bg(theme.root_bg)
}

fn root_dim_style(theme: Theme) -> ratatui::style::Style {
    ratatui::style::Style::default()
        .fg(theme.dim_text)
        .bg(theme.root_bg)
}

fn reasoning_label_style(theme: Theme) -> ratatui::style::Style {
    ratatui::style::Style::default()
        .fg(theme.user)
        .bg(theme.root_bg)
}

fn reasoning_text_style(theme: Theme) -> ratatui::style::Style {
    let style = ratatui::style::Style::default()
        .fg(theme.muted_text)
        .bg(theme.root_bg);
    if theme.skin.transcript_style.is_cards() {
        style.add_modifier(Modifier::ITALIC)
    } else {
        style
    }
}

/// 应用选择高亮到可见行
fn apply_selection_highlight(
    lines: &mut [Line<'static>],
    selection: &crate::frontend::tui::state::TextSelection,
    cache: &TranscriptRenderCache,
    theme: Theme,
    scroll_offset: usize,
) {
    use ratatui::style::Style;

    let (start, end) = selection.normalize();

    // 计算选择范围的绝对行号
    if start.item_index >= cache.row_starts().len() || end.item_index >= cache.row_starts().len() {
        return;
    }

    let sel_start_row = cache.row_starts()[start.item_index] + start.rendered_line_offset;
    let sel_end_row = cache.row_starts()[end.item_index] + end.rendered_line_offset;

    // 选择高亮样式：亮色背景 + 深色文字。
    // 注意不要叠加 `Modifier::REVERSED`——它会在终端层面互换 fg/bg 显示，
    // 使本应做背景的 accent 反相到文字上、背景反而变成 root_bg（与正常背景同色），
    // 视觉上表现为"背景没变、文字变蓝"。
    let selection_style = Style::default().bg(theme.accent).fg(theme.on_accent);

    // 遍历可见行，应用高亮
    for (idx, line) in lines.iter_mut().enumerate() {
        let absolute_row = cache.source_row(scroll_offset + idx);

        if absolute_row < sel_start_row || absolute_row > sel_end_row {
            continue;
        }

        let item_index = match cache.row_starts().binary_search(&absolute_row) {
            Ok(idx) => idx,
            Err(idx) => idx.saturating_sub(1),
        };
        if item_index >= cache.entries().len() {
            continue;
        }
        let item_start_row = cache.row_starts()[item_index];
        let local_line_index = absolute_row.saturating_sub(item_start_row);
        let Some(document_line) = cache.entries()[item_index]
            .document
            .lines
            .get(local_line_index)
        else {
            continue;
        };
        if !document_line.spans.iter().any(|span| span.source.is_some()) {
            continue;
        }

        let visual_len = document_line
            .spans
            .iter()
            .map(|span| span.text.chars().count())
            .sum::<usize>();
        let (char_start, char_end) = if absolute_row == sel_start_row && absolute_row == sel_end_row
        {
            (start.char_offset, end.char_offset)
        } else if absolute_row == sel_start_row {
            (start.char_offset, visual_len)
        } else if absolute_row == sel_end_row {
            (0, end.char_offset)
        } else {
            (0, visual_len)
        };
        if char_start > char_end {
            continue;
        }

        *line = highlight_line_spans(
            line.clone(),
            document_line,
            char_start,
            char_end,
            selection_style,
        );
    }
}

/// 高亮 Line 中指定字符范围的 Spans
fn highlight_line_spans(
    line: Line<'static>,
    document_line: &RenderLine<Style>,
    char_start: usize,
    char_end: usize,
    selection_style: ratatui::style::Style,
) -> Line<'static> {
    use ratatui::text::Span;

    let mut new_spans = Vec::new();
    let mut current_offset = 0;

    for (span, document_span) in line.spans.into_iter().zip(&document_line.spans) {
        let span_len = span.content.chars().count();
        let span_end = current_offset + span_len;

        if document_span.source.is_none() || span_end <= char_start || current_offset > char_end {
            // Chrome is never selected or highlighted.
            new_spans.push(span);
        } else {
            let requested_start = char_start.saturating_sub(current_offset).min(span_len);
            let requested_end = char_end.saturating_sub(current_offset).min(span_len);
            let (hl_start, hl_end) =
                inclusive_grapheme_bounds(&span.content, requested_start, requested_end);
            if hl_start >= hl_end {
                new_spans.push(span);
            } else {
                let (prefix, highlighted, suffix) =
                    split_grapheme_span(&span.content, hl_start, hl_end);
                if !prefix.is_empty() {
                    new_spans.push(Span::styled(prefix, span.style));
                }
                new_spans.push(Span::styled(highlighted, span.style.patch(selection_style)));
                if !suffix.is_empty() {
                    new_spans.push(Span::styled(suffix, span.style));
                }
            }
        }

        current_offset = span_end;
    }

    Line::from(new_spans)
}

fn split_grapheme_span(text: &str, start: usize, end: usize) -> (String, String, String) {
    let mut char_offset = 0;
    let mut start_byte = 0;
    let mut end_byte = text.len();
    for (byte, grapheme) in unicode_segmentation::UnicodeSegmentation::grapheme_indices(text, true)
    {
        if char_offset == start {
            start_byte = byte;
        }
        char_offset += grapheme.chars().count();
        if char_offset == end {
            end_byte = byte + grapheme.len();
            break;
        }
    }
    (
        text[..start_byte].to_string(),
        text[start_byte..end_byte].to_string(),
        text[end_byte..].to_string(),
    )
}

#[cfg(test)]
#[path = "../../../../tests/internal/frontend/tui/components/transcript/transcript_tests.rs"]
mod tests;
