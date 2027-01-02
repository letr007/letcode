use ratatui::{
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, Paragraph, Wrap},
};
use serde_json::Value;

use super::{choice, layout, picker};
use crate::frontend::tui::{
    Paint, graphics,
    i18n::Translator,
    measure::{display_width, wrap_text_to_width},
    presentation::provider_display_name,
    render::question_full_row_count,
    state::{
        COMPOSER_ATTACHMENT_MARKER, ComposerToken, ComposerTokenLabeler, PendingQuestionState,
        PermissionChoice, TranscriptViewState, TuiState,
    },
    surface,
    theme::{ComposerLayout, Theme},
    timeline::PermissionView,
};
use crate::projection::user_content::UserAttachment;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ConnectedPromptShell {
    pub content_area: Rect,
    pub footer_area: Option<Rect>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ComposerCursor {
    pub row: usize,
    pub column: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ComposerMetrics {
    pub row_count: usize,
    pub cursor: ComposerCursor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ComposerCursorPulse {
    bg: Color,
    fg: Color,
}

const THUMBNAIL_WIDTH: u16 = 10;
const THUMBNAIL_HEIGHT: u16 = 4;
const CURSOR_FRAME_INTERVAL_MS: usize = 33;
const CURSOR_CYCLE_DURATION_MS: usize = 1_000;

#[cfg(test)]
impl From<crate::frontend::tui::measure::CursorVisualPosition> for ComposerCursor {
    fn from(value: crate::frontend::tui::measure::CursorVisualPosition) -> Self {
        Self {
            row: value.row,
            column: value.column,
        }
    }
}

#[cfg(test)]
pub(crate) fn composer_row_count(input: &str, width: usize) -> usize {
    crate::frontend::tui::measure::wrapped_row_count(input, width)
}

#[cfg(test)]
pub(crate) fn composer_cursor_position(
    input: &str,
    width: usize,
    cursor_byte_index: usize,
) -> ComposerCursor {
    crate::frontend::tui::measure::cursor_visual_position(input, width, cursor_byte_index).into()
}

#[cfg(test)]
pub(crate) fn composer_metrics(
    input: &str,
    width: usize,
    cursor_byte_index: usize,
) -> ComposerMetrics {
    let cursor = composer_cursor_position(input, width, cursor_byte_index);
    let row_count = composer_row_count(input, width).max(cursor.row.saturating_add(1));

    ComposerMetrics { row_count, cursor }
}

#[derive(Clone, Copy)]
pub struct ComposerChild<'a> {
    pub agent_name: &'a str,
    pub pool_ordinal: u32,
    pub index: usize,
    pub total: usize,
    pub model: Option<&'a str>,
}

pub struct ComposerView<'a> {
    pub input_buffer: &'a str,
    pub input_cursor: usize,
    pub composer_tokens: &'a [ComposerToken],
    pub graphics_enabled: bool,
    pub pending_queue: &'a str,
    pub pending_question: Option<&'a PendingQuestionState>,
    pub pending_permission: Option<(&'a PermissionView, usize)>,
    pub read_only_child: bool,
    pub child: Option<ComposerChild<'a>>,
    pub slash_panel_open: bool,
    pub dialog_open: bool,
    pub child_navigation_prefix: bool,
    pub is_side: bool,
    pub shell_mode: bool,
    pub redact_enabled: bool,
    pub model_label: &'a str,
    pub provider_label: &'a str,
    pub reasoning_effort_label: Option<&'a str>,
    pub permission_mode_label: &'a str,
    pub fast_mode_tier: Option<&'a str>,
    pub fake_client: Option<&'a str>,
    pub animation_frame: usize,
    pub translator: Translator,
}

impl<'a> From<&'a TuiState> for ComposerView<'a> {
    fn from(state: &'a TuiState) -> Self {
        let child = match &state.transcript_view {
            TranscriptViewState::Parent => None,
            TranscriptViewState::Child {
                pool_ordinal,
                index,
                total,
                ..
            } => state
                .child_presentation()
                .map(|(agent_name, model)| ComposerChild {
                    agent_name,
                    model,
                    pool_ordinal: *pool_ordinal,
                    index: *index,
                    total: *total,
                }),
        };
        Self {
            input_buffer: &state.input_buffer,
            input_cursor: state.input_cursor,
            composer_tokens: &state.composer_tokens,
            graphics_enabled: state.graphics_enabled,
            pending_queue: &state.pending_queue,
            pending_question: state.pending_question.as_ref(),
            pending_permission: state
                .pending_permission
                .as_ref()
                .map(|permission| (permission, state.pending_permission_choice.index())),
            read_only_child: state.is_read_only_child_view(),
            child,
            slash_panel_open: state.slash_panel_is_open(),
            dialog_open: state.dialog_is_open(),
            child_navigation_prefix: state.child_navigation_prefix,
            is_side: state.is_side,
            shell_mode: state.shell_mode,
            redact_enabled: state.redact_enabled,
            model_label: &state.model_label,
            provider_label: &state.provider_label,
            reasoning_effort_label: state.reasoning_effort_label.as_deref(),
            permission_mode_label: &state.permission_mode_label,
            fast_mode_tier: state
                .fast_mode_enabled
                .then_some(state.fast_mode_tier.as_deref().unwrap_or("fast")),
            fake_client: state.fake_client.map(|client| client.as_str()),
            animation_frame: state.status_spinner_frame,
            translator: state.translator(),
        }
    }
}

pub fn measure(state: &TuiState, workspace: Rect, theme: Theme) -> u16 {
    measure_view(&ComposerView::from(state), workspace, theme)
}

pub fn measure_dashboard(state: &TuiState, width: u16, height: u16, theme: Theme) -> u16 {
    measure_dashboard_view(&ComposerView::from(state), width, height, theme)
}

pub fn render_composer(frame: &mut Paint<'_>, state: &mut TuiState, area: Rect, theme: Theme) {
    state.composer_cursor_position = render_view(frame, &ComposerView::from(&*state), area, theme)
        .filter(|&position| frame.focused() && frame.area().contains(position.into()));
}

pub fn measure_view(view: &ComposerView<'_>, workspace: Rect, theme: Theme) -> u16 {
    let height = workspace.height;
    let content_height = layout::workspace_content_height(height, !view.is_side);
    let framed = theme.skin.frame_style.is_framed();
    if let Some(question) = view.pending_question {
        let width = composer_textarea_width(workspace.width)
            .saturating_sub(usize::from(framed))
            .max(1);
        let rows = question_full_row_count(question, width, &view.translator.t("question.confirm"));
        return question_height(content_height, rows, framed);
    }

    let with_frame =
        |base: u16| (base + u16::from(framed && base > 0)).min(height.saturating_sub(1));
    if view.pending_permission.is_some() {
        return with_frame(approval_height(height));
    }
    if view.read_only_child && view.input_buffer.is_empty() {
        return with_frame(read_only_height(height));
    }

    let available = content_height.saturating_sub(1);
    if let Some(rows) = height_with_previews(view, workspace.width, available, theme) {
        return rows;
    }
    let layout = theme.skin.composer_layout;
    let mut base = input_height(view, workspace.width, height, layout);
    if layout == ComposerLayout::Standard {
        base = with_frame(base);
    }
    let queue = pending_queue_rows(view, workspace.width, layout);
    let spare = available.saturating_sub(base);
    base + (queue.len() as u16).min(spare)
}

pub fn measure_dashboard_view(
    view: &ComposerView<'_>,
    width: u16,
    height: u16,
    theme: Theme,
) -> u16 {
    let logo = if width >= 52 && height >= 4 { 4 } else { 1 };
    let gap = if height >= 12 { 2 } else { 1 };
    if let Some(rows) = height_with_previews(view, width, height.saturating_sub(logo + gap), theme)
    {
        return rows;
    }
    let layout = theme.skin.composer_layout;
    let framed = theme.skin.frame_style.is_framed() && layout == ComposerLayout::Standard;
    let queue = pending_queue_rows(view, width, layout);
    (input_height(view, width, height, layout) + u16::from(framed) + queue.len() as u16)
        .clamp(1, height)
}

fn preview_images<'a>(view: &ComposerView<'a>) -> impl Iterator<Item = &'a UserAttachment> {
    view.composer_tokens.iter().filter_map(|token| match token {
        ComposerToken::Attachment(attachment) if graphics::previewable(attachment) => {
            Some(attachment)
        }
        _ => None,
    })
}

fn height_with_previews(
    view: &ComposerView<'_>,
    width: u16,
    available: u16,
    theme: Theme,
) -> Option<u16> {
    if !view.graphics_enabled
        || width < 16
        || available <= THUMBNAIL_HEIGHT
        || preview_images(view).next().is_none()
    {
        return None;
    }
    let layout = theme.skin.composer_layout;
    let frame_rows =
        u16::from(layout == ComposerLayout::Standard && theme.skin.frame_style.is_framed());
    let input = full_input_height(view, width - frame_rows, layout) + frame_rows;
    let queue = pending_queue_rows(view, width, layout);
    let rows = input + queue.len() as u16 + THUMBNAIL_HEIGHT;
    (rows <= available).then_some(rows)
}

fn input_height(view: &ComposerView<'_>, width: u16, height: u16, layout: ComposerLayout) -> u16 {
    match (layout, height) {
        (_, 0..=2) => 0,
        (ComposerLayout::Standard, 3..=5) | (ComposerLayout::Compact, 3..=4) => 1,
        (ComposerLayout::Standard, 6..=8) => 3,
        (ComposerLayout::Compact, 5) => 2,
        _ => full_input_height(view, width, layout).min(height - 2),
    }
}

fn full_input_height(view: &ComposerView<'_>, width: u16, layout: ComposerLayout) -> u16 {
    let chrome = match layout {
        ComposerLayout::Standard => {
            surface::PROMPT_INNER_PAD_TOP
                + surface::PROMPT_METADATA_PAD_TOP
                + 1
                + surface::PROMPT_INNER_PAD_BOTTOM
        }
        ComposerLayout::Compact => 2,
    };
    let width = composer_textarea_width_for(width, layout).max(1);
    let rows = input_rows(view, width) as u16;
    let rows = rows.clamp(surface::TEXTAREA_MIN_ROWS, surface::TEXTAREA_MAX_ROWS);
    chrome + rows
}

fn input_rows(view: &ComposerView<'_>, width: usize) -> usize {
    let mut tokens = view.composer_tokens.iter();
    let mut labeler = ComposerTokenLabeler::default();
    let mut rows = 1;
    let mut column = 0;
    for ch in view.input_buffer.chars() {
        let cell_width = match ch {
            '\n' => {
                rows += 1;
                column = 0;
                continue;
            }
            COMPOSER_ATTACHMENT_MARKER => {
                let token = tokens.next().expect("composer marker has matching token");
                display_width(&labeler.label(token))
            }
            _ => display_width(&ch.to_string()),
        };
        if cell_width > 0 && column > 0 && column + cell_width > width {
            rows += 1;
            column = 0;
        }
        column += cell_width;
    }
    rows + usize::from(column >= width)
}

fn read_only_height(height: u16) -> u16 {
    match height {
        0..=2 => 0,
        3..=6 => 1,
        7 => 4,
        _ => 5,
    }
}

fn approval_height(height: u16) -> u16 {
    match height {
        0..=2 => 0,
        3..=6 => 2,
        7..=10 => 5,
        11..=16 => 7,
        _ => 9,
    }
}

fn question_height(available: u16, content_rows: usize, framed: bool) -> u16 {
    const SHELL_ROWS: u16 = 4;
    const MIN_ROWS: u16 = 6;
    u16::try_from(content_rows)
        .unwrap_or(u16::MAX)
        .saturating_add(SHELL_ROWS)
        .max(MIN_ROWS)
        .saturating_add(u16::from(framed))
        .min(available)
}

pub(crate) fn composer_textarea_width(area_width: u16) -> usize {
    composer_textarea_width_for(area_width, ComposerLayout::Standard)
}

pub(crate) fn composer_textarea_width_for(area_width: u16, layout: ComposerLayout) -> usize {
    match layout {
        ComposerLayout::Standard => area_width
            .saturating_sub(surface::ACCENT_BAR_WIDTH)
            .saturating_sub(surface::PROMPT_INNER_PAD_X)
            .saturating_sub(surface::CARD_PAD_RIGHT) as usize,
        ComposerLayout::Compact => area_width.saturating_sub(2) as usize,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CompactComposerGeometry {
    pub textarea_area: Rect,
    pub metadata_area: Option<Rect>,
}

pub(crate) fn compact_composer_geometry(
    area: Rect,
    slash_panel_open: bool,
) -> CompactComposerGeometry {
    let show_metadata = !slash_panel_open && area.height >= 2;
    let metadata_rows: u16 = if show_metadata {
        if area.height >= 3 { 2 } else { 1 }
    } else {
        0
    };
    let textarea_width = u16::try_from(composer_textarea_width_for(
        area.width,
        ComposerLayout::Compact,
    ))
    .unwrap_or(u16::MAX)
    .max(1);
    let textarea_height = area.height.saturating_sub(metadata_rows).max(1);
    let textarea_area = Rect::new(
        area.x.saturating_add(2),
        area.y,
        textarea_width,
        textarea_height,
    );
    let metadata_area = show_metadata.then(|| {
        Rect::new(
            area.x.saturating_add(2),
            area.y.saturating_add(area.height.saturating_sub(1)),
            textarea_width,
            1,
        )
    });
    CompactComposerGeometry {
        textarea_area,
        metadata_area,
    }
}

fn composer_metrics_with_attachments(view: &ComposerView<'_>, width: usize) -> ComposerMetrics {
    let width = width.max(1);
    let mut row = 0usize;
    let mut col = 0usize;
    let mut cursor = None;
    let mut tokens = view.composer_tokens.iter();
    let mut labeler = ComposerTokenLabeler::default();
    let mut byte_index = 0usize;
    let mut ended_by_exact_fill = false;

    for ch in view.input_buffer.chars() {
        if byte_index == view.input_cursor && cursor.is_none() {
            cursor = Some(ComposerCursor { row, column: col });
        }

        if ch == COMPOSER_ATTACHMENT_MARKER {
            let token = tokens.next().expect("composer marker has matching token");
            let token_width = display_width(&labeler.label(token));
            if col > 0 && col + token_width > width {
                row = row.saturating_add(1);
                col = 0;
            }
            col += token_width;
        } else if ch == '\n' {
            if !ended_by_exact_fill {
                row = row.saturating_add(1);
            }
            col = 0;
        } else {
            let ch_width = display_width(&ch.to_string());
            if ch_width > 0 && col > 0 && col + ch_width > width {
                row = row.saturating_add(1);
                col = 0;
            }
            col += ch_width;
        }

        byte_index += ch.len_utf8();
        ended_by_exact_fill = ch != '\n' && col >= width;
        if col >= width {
            row = row.saturating_add(1);
            col = 0;
        }
    }

    if byte_index == view.input_cursor && cursor.is_none() {
        cursor = Some(ComposerCursor { row, column: col });
    }
    let cursor = cursor.unwrap_or(ComposerCursor { row, column: col });
    ComposerMetrics {
        row_count: row.saturating_add(1).max(cursor.row.saturating_add(1)),
        cursor,
    }
}

fn composer_scroll_row(metrics: ComposerMetrics, visible_rows: u16) -> usize {
    let visible_rows = visible_rows.max(1) as usize;
    metrics
        .cursor
        .row
        .saturating_sub(visible_rows.saturating_sub(1))
}

/// Returns the absolute terminal cursor position for IME pre-editing.
pub fn render_view(
    frame: &mut Paint<'_>,
    view: &ComposerView<'_>,
    area: Rect,
    theme: Theme,
) -> Option<(u16, u16)> {
    if area.is_empty() {
        return None;
    }

    if let Some((permission, highlighted)) = view.pending_permission {
        return if area.height < 3 || area.width < 16 {
            render_pending_approval_tiny(frame, permission, area, theme, &view.translator)
        } else {
            render_pending_approval_panel(
                frame,
                permission,
                highlighted,
                area,
                theme,
                &view.translator,
            )
        };
    }

    if view.read_only_child && view.input_buffer.is_empty() {
        if area.height < 4 || area.width < 16 {
            render_child_read_only_tiny(frame, view.child, area, theme);
        } else {
            render_child_read_only_panel(frame, view.child, area, theme);
        }
        return None;
    }

    let mut theme = theme;
    theme.palette.user = theme.composer_accent.unwrap_or(theme.user);
    match theme.skin.composer_layout {
        ComposerLayout::Compact if area.height >= 2 && area.width >= 16 => {
            render_compact_composer(frame, view, area, theme)
        }
        ComposerLayout::Standard if area.height >= 3 && area.width >= 16 => {
            render_composer_panel(frame, view, area, theme)
        }
        _ => render_composer_tiny(frame, view, area, theme),
    }
}

// Paint::image 会清空目标单元格，两种布局都要在铺底色前放图。
fn render_previews(
    frame: &mut Paint<'_>,
    view: &ComposerView<'_>,
    area: Rect,
    theme: Theme,
    mut content: Rect,
) -> Rect {
    if height_with_previews(view, area.width, area.height, theme).is_none() {
        return content;
    }
    let mut x = content.x;
    for attachment in preview_images(view) {
        if content.right().saturating_sub(x) < THUMBNAIL_WIDTH {
            break;
        }
        let target = Rect::new(x, content.y, THUMBNAIL_WIDTH, THUMBNAIL_HEIGHT);
        frame.image(attachment, target, (target.width, target.height), (0, 0));
        x = target.right().saturating_add(1);
    }
    content.y += THUMBNAIL_HEIGHT;
    content.height -= THUMBNAIL_HEIGHT;
    content
}

fn composer_prompt_emphasis(view: &ComposerView<'_>) -> surface::SurfaceEmphasis {
    if view.child_navigation_prefix || view.shell_mode {
        surface::SurfaceEmphasis::Notice
    } else {
        surface::SurfaceEmphasis::User
    }
}

fn input_border_theme(frame: &Paint<'_>, mut theme: Theme) -> Theme {
    if let Some(focused) = frame.pane_focus {
        let color = if focused {
            theme.accent
        } else {
            theme.muted_text
        };
        theme.palette.border = color;
        theme.palette.user = color;
        theme.palette.notice = color;
    }
    theme
}

fn render_compact_composer(
    frame: &mut Paint<'_>,
    view: &ComposerView<'_>,
    area: Rect,
    theme: Theme,
) -> Option<(u16, u16)> {
    let mut pending = pending_queue_rows(view, area.width, theme.skin.composer_layout);
    pending.truncate(area.height.saturating_sub(3) as usize);
    let mut geometry = compact_composer_geometry(
        Rect {
            height: area.height - pending.len() as u16,
            ..area
        },
        view.slash_panel_open,
    );
    geometry.textarea_area = render_previews(frame, view, area, theme, geometry.textarea_area);
    let root_style = theme.app_style();
    frame.render_widget(Block::new().style(root_style), area);

    let lead_style = surface::accent_style(
        input_border_theme(frame, theme),
        composer_prompt_emphasis(view),
        surface::SurfaceKind::Root,
    );
    if frame.pane_focus.is_some() {
        render_accent_bar(frame, area, lead_style);
    } else {
        let arrow = Span::styled("❯ ", lead_style.add_modifier(Modifier::BOLD));
        frame.render_widget(
            Paragraph::new(Line::from(arrow)).style(root_style),
            Rect::new(area.x, geometry.textarea_area.y, 2, 1),
        );
    }

    let metrics = composer_metrics_with_attachments(view, geometry.textarea_area.width as usize);
    let scroll_row = composer_scroll_row(metrics, geometry.textarea_area.height);
    let content = Text::from(composer_inline_lines_on(
        view,
        geometry.textarea_area.width as usize,
        theme,
        surface::SurfaceKind::Root,
    ));
    frame.render_widget(
        Paragraph::new(content)
            .style(root_style)
            .scroll((u16::try_from(scroll_row).unwrap_or(u16::MAX), 0))
            .wrap(Wrap { trim: false }),
        geometry.textarea_area,
    );

    let cursor = render_composer_cursor_block(
        frame,
        view,
        panel_composer_cursor_area(metrics, scroll_row, geometry.textarea_area),
        theme,
        surface::SurfaceKind::Root,
    );

    if let Some(mut metadata_area) = geometry.metadata_area {
        metadata_area.height += pending.len() as u16;
        let metadata = prompt_metadata_lines(
            view,
            theme,
            surface::SurfaceKind::Root,
            metadata_area.width,
            pending,
        );
        frame.render_widget(Paragraph::new(metadata).style(root_style), metadata_area);
    }
    cursor
}

fn render_composer_tiny(
    frame: &mut Paint<'_>,
    view: &ComposerView<'_>,
    area: Rect,
    theme: Theme,
) -> Option<(u16, u16)> {
    let compact = theme.skin.composer_layout == ComposerLayout::Compact;
    let surface_kind = if compact {
        surface::SurfaceKind::Root
    } else {
        surface::SurfaceKind::Element
    };
    let arrow = compact && frame.pane_focus.is_none();
    let mut bar_style = surface::accent_style(
        input_border_theme(frame, theme),
        composer_prompt_emphasis(view),
        surface::SurfaceKind::Root,
    );
    if arrow {
        bar_style = bar_style.add_modifier(Modifier::BOLD);
    }
    let surface_style = surface::surface_style(theme, surface_kind);

    let inline = composer_inline_lines_on(
        view,
        area.width.saturating_sub(2) as usize,
        theme,
        surface_kind,
    )
    .into_iter()
    .next()
    .unwrap_or_else(|| {
        Line::from(Span::styled(
            view.translator.t("ui.message_placeholder"),
            surface_style,
        ))
    });
    let lead = if arrow {
        "❯"
    } else {
        surface::ACCENT_BAR_GLYPH
    };
    let mut spans = vec![
        Span::styled(lead, bar_style),
        Span::styled(" ", surface_style),
    ];
    spans.extend(inline.spans);
    let line = Line::from(spans);
    frame.render_widget(Paragraph::new(line).style(surface_style), area);

    render_composer_cursor_block(
        frame,
        view,
        tiny_composer_cursor_area(view, area),
        theme,
        surface_kind,
    )
}

fn pending_queue_rows(view: &ComposerView<'_>, width: u16, layout: ComposerLayout) -> Vec<String> {
    if view.pending_queue.is_empty() || view.slash_panel_open || view.read_only_child {
        return Vec::new();
    }
    let mut rows = wrap_text_to_width(
        view.pending_queue,
        composer_textarea_width_for(width, layout).max(1),
    );
    rows.truncate(surface::TEXTAREA_MAX_ROWS as usize);
    rows
}

fn render_composer_panel(
    frame: &mut Paint<'_>,
    view: &ComposerView<'_>,
    area: Rect,
    theme: Theme,
) -> Option<(u16, u16)> {
    let framed = theme.skin.frame_style.is_framed() && area.width >= 3 && area.height >= 3;
    let top_pad = surface::PROMPT_INNER_PAD_TOP;

    // Accent bar at the left edge.
    let prompt_emphasis = composer_prompt_emphasis(view);
    let edge = input_border_theme(frame, theme);
    let bar_style = surface::accent_style(edge, prompt_emphasis, surface::SurfaceKind::Root);
    render_accent_bar(frame, area, bar_style);

    // Element background excluding the bottom cap row.
    let element_style = surface::surface_style(theme, surface::SurfaceKind::Element);
    let surface_area = Rect::new(
        area.x + surface::ACCENT_BAR_WIDTH,
        area.y + u16::from(framed),
        area.width
            .saturating_sub(surface::ACCENT_BAR_WIDTH)
            .saturating_sub(u16::from(framed)),
        area.height
            .saturating_sub(1)
            .saturating_sub(u16::from(framed)),
    );

    let mut pending = pending_queue_rows(view, area.width, theme.skin.composer_layout);
    pending.truncate(area.height.saturating_sub(5 + u16::from(framed)) as usize);

    let content_area = Rect::new(
        area.x + surface::ACCENT_BAR_WIDTH + surface::PROMPT_INNER_PAD_X,
        area.y + top_pad + u16::from(framed),
        u16::try_from(composer_textarea_width(area.width))
            .unwrap_or(u16::MAX)
            .saturating_sub(u16::from(framed))
            .max(1),
        area.height
            .saturating_sub(1)
            .saturating_sub(u16::from(framed))
            .saturating_sub(top_pad)
            .saturating_sub(pending.len() as u16)
            .saturating_sub(surface::PROMPT_INNER_PAD_BOTTOM)
            .max(1),
    );
    let textarea_area = render_previews(frame, view, area, theme, content_area);
    frame.render_widget(Block::new().style(element_style), surface_area);

    let metrics = composer_metrics_with_attachments(view, textarea_area.width as usize);
    let scroll_row = composer_scroll_row(metrics, textarea_area.height);
    let content = Text::from(composer_inline_lines(
        view,
        textarea_area.width as usize,
        theme,
    ));

    frame.render_widget(
        Paragraph::new(content)
            .style(element_style)
            .scroll((u16::try_from(scroll_row).unwrap_or(u16::MAX), 0))
            .wrap(Wrap { trim: false }),
        textarea_area,
    );

    let cursor = render_composer_cursor_block(
        frame,
        view,
        panel_composer_cursor_area(metrics, scroll_row, textarea_area),
        theme,
        surface::SurfaceKind::Element,
    );

    if !view.slash_panel_open {
        render_prompt_metadata(frame, view, area, theme, pending);
    }
    render_prompt_cap(frame, area, edge, prompt_emphasis);
    picker::render_three_sided_frame(frame, area, edge);
    cursor
}

pub(crate) fn render_connected_prompt_shell(
    frame: &mut Paint<'_>,
    area: Rect,
    theme: Theme,
    emphasis: surface::SurfaceEmphasis,
    footer_height: u16,
) -> Option<ConnectedPromptShell> {
    render_connected_prompt_shell_with_bar(frame, area, theme, emphasis, footer_height, true)
}

pub(crate) fn render_connected_prompt_shell_without_bar(
    frame: &mut Paint<'_>,
    area: Rect,
    theme: Theme,
    emphasis: surface::SurfaceEmphasis,
    footer_height: u16,
) -> Option<ConnectedPromptShell> {
    render_connected_prompt_shell_with_bar(frame, area, theme, emphasis, footer_height, false)
}

fn render_connected_prompt_shell_with_bar(
    frame: &mut Paint<'_>,
    area: Rect,
    theme: Theme,
    emphasis: surface::SurfaceEmphasis,
    footer_height: u16,
    show_accent_bar: bool,
) -> Option<ConnectedPromptShell> {
    if area.is_empty() {
        return None;
    }

    let framed = theme.skin.frame_style.is_framed() && area.width >= 3 && area.height >= 3;
    let top_pad = surface::PROMPT_INNER_PAD_TOP;
    let bar_width = if show_accent_bar {
        surface::ACCENT_BAR_WIDTH
    } else {
        0
    };
    if show_accent_bar {
        let bar_style = surface::accent_style(theme, emphasis, surface::SurfaceKind::Root)
            .add_modifier(Modifier::BOLD);
        render_accent_bar(frame, area, bar_style);
    }

    let panel_style = surface::surface_style(theme, surface::SurfaceKind::Element);
    let surface_area = Rect::new(
        area.x + bar_width,
        area.y + u16::from(framed),
        area.width
            .saturating_sub(bar_width)
            .saturating_sub(u16::from(framed)),
        area.height
            .saturating_sub(1)
            .saturating_sub(u16::from(framed)),
    );
    frame.render_widget(Block::new().style(panel_style), surface_area);

    render_prompt_cap_with_bar(frame, area, theme, emphasis, show_accent_bar);
    picker::render_three_sided_frame(frame, area, theme);

    let inner_x = area.x + bar_width + surface::PROMPT_INNER_PAD_X;
    let inner_y = area.y + top_pad + u16::from(framed);
    let inner_width = area
        .width
        .saturating_sub(bar_width)
        .saturating_sub(surface::PROMPT_INNER_PAD_X)
        .saturating_sub(surface::CARD_PAD_RIGHT)
        .saturating_sub(u16::from(framed))
        .max(1);
    let inner_height = area
        .height
        .saturating_sub(1)
        .saturating_sub(u16::from(framed))
        .saturating_sub(top_pad)
        .saturating_sub(surface::PROMPT_INNER_PAD_BOTTOM)
        .max(1);

    // A two-row connected prompt only has one usable inner row after the cap and top padding.
    // Keep that row for the question content (and, critically, an active custom-input cursor)
    // instead of placing content and the footer on top of one another.
    let footer_height = if inner_height >= 2 {
        footer_height.min(inner_height - 1)
    } else {
        0
    };
    let content_height = inner_height.saturating_sub(footer_height);
    let content_area = Rect::new(inner_x, inner_y, inner_width, content_height);
    let footer_area = if footer_height > 0 {
        Some(Rect::new(
            inner_x,
            inner_y + inner_height.saturating_sub(footer_height),
            inner_width,
            footer_height,
        ))
    } else {
        None
    };

    Some(ConnectedPromptShell {
        content_area,
        footer_area,
    })
}

fn render_pending_approval_tiny(
    frame: &mut Paint<'_>,
    permission: &PermissionView,
    area: Rect,
    theme: Theme,
    translator: &crate::frontend::tui::i18n::Translator,
) -> Option<(u16, u16)> {
    let bar_style = surface::accent_style(
        theme,
        surface::SurfaceEmphasis::Approval,
        surface::SurfaceKind::Root,
    )
    .add_modifier(Modifier::BOLD);
    let element_style = surface::surface_style(theme, surface::SurfaceKind::Element);

    let line = Line::from(vec![
        Span::styled(surface::ACCENT_BAR_GLYPH, bar_style),
        Span::styled(" ", element_style),
        Span::styled(
            compact_permission_summary(permission, area.width as usize, translator),
            element_style,
        ),
    ]);
    frame.render_widget(Paragraph::new(line).style(element_style), area);
    Some((area.x.saturating_add(2), area.y))
}

fn render_pending_approval_panel(
    frame: &mut Paint<'_>,
    permission: &PermissionView,
    highlighted: usize,
    area: Rect,
    theme: Theme,
    translator: &crate::frontend::tui::i18n::Translator,
) -> Option<(u16, u16)> {
    let shell =
        render_connected_prompt_shell(frame, area, theme, surface::SurfaceEmphasis::Approval, 1)?;

    let pending_style = surface::surface_style(theme, surface::SurfaceKind::Element);
    let heading = approval_heading_line(
        permission,
        theme,
        shell.content_area.width as usize,
        translator,
    );
    let summary = approval_primary_line(
        permission,
        theme,
        shell.content_area.width as usize,
        translator,
    );
    let mut lines = vec![heading, summary];
    lines.extend(approval_detail_lines(
        permission,
        theme,
        shell.content_area.width as usize,
        translator,
    ));

    frame.render_widget(
        Paragraph::new(Text::from(lines))
            .style(pending_style)
            .wrap(Wrap { trim: false }),
        shell.content_area,
    );

    if let Some(footer_area) = shell.footer_area {
        render_pending_approval_footer(
            frame,
            footer_area,
            permission,
            highlighted,
            theme,
            translator,
        );
    }
    Some((shell.content_area.x, shell.content_area.y))
}

fn render_child_read_only_tiny(
    frame: &mut Paint<'_>,
    child: Option<ComposerChild<'_>>,
    area: Rect,
    theme: Theme,
) {
    let element_style = surface::surface_style(theme, surface::SurfaceKind::Element);
    let bar_style = surface::accent_style(
        theme,
        surface::SurfaceEmphasis::Notice,
        surface::SurfaceKind::Root,
    );
    let summary = child_read_only_primary_text(child, area.width.saturating_sub(2) as usize);

    let line = Line::from(vec![
        Span::styled(surface::ACCENT_BAR_GLYPH, bar_style),
        Span::styled(" ", element_style),
        Span::styled(summary, element_style),
    ]);
    frame.render_widget(Paragraph::new(line).style(element_style), area);
}

fn render_child_read_only_panel(
    frame: &mut Paint<'_>,
    child: Option<ComposerChild<'_>>,
    area: Rect,
    theme: Theme,
) {
    let emphasis = surface::SurfaceEmphasis::Notice;
    let bar_style = surface::accent_style(theme, emphasis, surface::SurfaceKind::Root);
    let symmetric_caps = area.height >= 5;
    if symmetric_caps {
        render_child_prompt_top_cap(frame, area, theme, emphasis);
    } else {
        render_accent_bar(frame, area, bar_style);
    }

    let element_style = surface::surface_style(theme, surface::SurfaceKind::Element);
    let surface_y = area.y + u16::from(symmetric_caps);
    let surface_area = Rect::new(
        area.x + surface::ACCENT_BAR_WIDTH,
        surface_y,
        area.width.saturating_sub(surface::ACCENT_BAR_WIDTH),
        area.height
            .saturating_sub(1)
            .saturating_sub(u16::from(symmetric_caps)),
    );
    frame.render_widget(Block::new().style(element_style), surface_area);
    if symmetric_caps {
        render_accent_bar(
            frame,
            Rect::new(area.x, surface_y, area.width, surface_area.height),
            bar_style,
        );
    }

    let content_area = Rect::new(
        area.x + surface::ACCENT_BAR_WIDTH + surface::PROMPT_INNER_PAD_X,
        surface_area.y,
        area.width
            .saturating_sub(surface::ACCENT_BAR_WIDTH)
            .saturating_sub(surface::PROMPT_INNER_PAD_X)
            .saturating_sub(surface::CARD_PAD_RIGHT)
            .max(1),
        surface_area.height,
    );
    let lines = child_read_only_lines(child, theme);
    let line_y = content_area.y + content_area.height / 2;
    let (left_area, right_area) = if content_area.width >= 48 {
        let right_width = content_area.width.min(28);
        let left_width = content_area.width.saturating_sub(right_width);
        (
            Rect::new(content_area.x, line_y, left_width, 1),
            Rect::new(content_area.x + left_width, line_y, right_width, 1),
        )
    } else {
        (
            Rect::new(content_area.x, line_y, content_area.width, 1),
            Rect::new(content_area.x, line_y, 0, 0),
        )
    };

    if let Some(top) = lines.first() {
        frame.render_widget(Paragraph::new(top.clone()).style(element_style), left_area);
    }
    if right_area.width > 0
        && let Some(bottom) = lines.get(1)
    {
        frame.render_widget(
            Paragraph::new(bottom.clone())
                .style(element_style)
                .alignment(ratatui::layout::Alignment::Right),
            right_area,
        );
    }

    render_prompt_cap(frame, area, theme, emphasis);
}

fn render_child_prompt_top_cap(
    frame: &mut Paint<'_>,
    area: Rect,
    theme: Theme,
    emphasis: surface::SurfaceEmphasis,
) {
    let cap_area = Rect::new(area.x, area.y, area.width, 1);
    frame.render_widget(
        Block::new().style(surface::surface_style(theme, surface::SurfaceKind::Root)),
        cap_area,
    );
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            surface::PROMPT_TOP_LEFT_GLYPH,
            surface::accent_style(theme, emphasis, surface::SurfaceKind::Root),
        ))),
        Rect::new(area.x, area.y, 1.min(area.width), 1),
    );

    let cap_width = area.width.saturating_sub(1);
    if cap_width > 0 && theme.paints_panels() {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                surface::PROMPT_TOP_CAP_GLYPH.repeat(cap_width as usize),
                Style::default()
                    .fg(surface::surface_bg(theme, surface::SurfaceKind::Element))
                    .bg(surface::surface_bg(theme, surface::SurfaceKind::Root)),
            ))),
            Rect::new(area.x + 1, area.y, cap_width, 1),
        );
    }
}

fn child_read_only_lines(child: Option<ComposerChild<'_>>, theme: Theme) -> Vec<Line<'_>> {
    let Some(child) = child else {
        return vec![Line::from(Span::raw("Child transcript"))];
    };

    let sep = theme.skin.separator_style.inline();
    let mut top = vec![
        Span::styled(child.agent_name, muted_pending(theme)),
        Span::styled(sep, muted_pending(theme)),
        Span::styled(
            format!(
                "#{}{sep}{}/{}",
                child.pool_ordinal,
                child.index + 1,
                child.total
            ),
            inline_pending(theme),
        ),
    ];
    if let Some(model) = child.model {
        top.push(Span::styled(sep, muted_pending(theme)));
        top.push(Span::styled(model, inline_pending(theme)));
    }

    let bottom = Line::from(vec![
        Span::styled("↑", inline_pending(theme).add_modifier(Modifier::BOLD)),
        Span::styled(" Parent", muted_pending(theme)),
        Span::styled("   ", muted_pending(theme)),
        Span::styled("←", inline_pending(theme).add_modifier(Modifier::BOLD)),
        Span::styled(" Prev", muted_pending(theme)),
        Span::styled("   ", muted_pending(theme)),
        Span::styled("→", inline_pending(theme).add_modifier(Modifier::BOLD)),
        Span::styled(" Next", muted_pending(theme)),
    ]);

    if top.is_empty() {
        vec![bottom]
    } else {
        vec![Line::from(std::mem::take(&mut top)), bottom]
    }
}

fn child_read_only_primary_text(child: Option<ComposerChild<'_>>, width: usize) -> String {
    let Some(child) = child else {
        return "Child transcript".into();
    };

    one_line_snippet(
        &format!(
            "{} {}/{} · ↑ Parent ← Prev → Next",
            child.agent_name,
            child.index + 1,
            child.total,
        ),
        width.max(1),
    )
}

fn composer_inline_lines<'a>(view: &ComposerView<'a>, width: usize, theme: Theme) -> Vec<Line<'a>> {
    composer_inline_lines_on(view, width, theme, surface::SurfaceKind::Element)
}

fn composer_inline_lines_on<'a>(
    view: &ComposerView<'a>,
    width: usize,
    theme: Theme,
    surface_kind: surface::SurfaceKind,
) -> Vec<Line<'a>> {
    let width = width.max(1);
    let surface_style = surface::surface_style(theme, surface_kind);
    let placeholder_style =
        surface::muted_style(theme, surface_kind).add_modifier(Modifier::ITALIC);
    if view.input_buffer.is_empty() && view.composer_tokens.is_empty() {
        return vec![Line::from(Span::styled(
            view.translator.t("ui.message_placeholder"),
            placeholder_style,
        ))];
    }

    let mut lines = vec![Vec::new()];
    let mut line_width = 0usize;
    let mut start = 0;
    let mut tokens = view.composer_tokens.iter();
    let mut labeler = ComposerTokenLabeler::default();
    let flush_text = |lines: &mut Vec<Vec<Span<'a>>>, start: usize, end: usize| {
        if start < end {
            lines
                .last_mut()
                .expect("composer line")
                .push(Span::styled(&view.input_buffer[start..end], surface_style));
        }
    };

    for (index, ch) in view.input_buffer.char_indices() {
        if ch == COMPOSER_ATTACHMENT_MARKER {
            flush_text(&mut lines, start, index);
            start = index + ch.len_utf8();
            let token = tokens.next().expect("composer marker has matching token");
            let token_text = labeler.label(token);
            let token_width = display_width(&token_text);
            if line_width > 0 && line_width + token_width > width {
                lines.push(Vec::new());
                line_width = 0;
            }
            lines.last_mut().expect("composer line").push(Span::styled(
                token_text,
                attachment_chip_style(theme, surface_kind),
            ));
            line_width += token_width;
        } else if ch == '\n' {
            flush_text(&mut lines, start, index);
            start = index + ch.len_utf8();
            lines.push(Vec::new());
            line_width = 0;
        } else {
            let ch_width = display_width(&ch.to_string());
            if ch_width > 0 && line_width > 0 && line_width + ch_width > width {
                flush_text(&mut lines, start, index);
                start = index;
                lines.push(Vec::new());
                line_width = 0;
            }
            line_width += ch_width;
        }
    }
    flush_text(&mut lines, start, view.input_buffer.len());
    if line_width >= width {
        lines.push(Vec::new());
    }

    lines.into_iter().map(Line::from).collect()
}

fn attachment_chip_style(theme: Theme, kind: surface::SurfaceKind) -> Style {
    Style::default()
        .fg(theme.on_accent)
        .bg(mix_color(surface::surface_bg(theme, kind), theme.user, 70))
        .add_modifier(Modifier::BOLD)
}

fn panel_composer_cursor_area(
    metrics: ComposerMetrics,
    scroll_row: usize,
    textarea_area: Rect,
) -> Option<Rect> {
    if textarea_area.is_empty() {
        return None;
    }

    // Clamp to the visible textarea so we never set an out-of-bounds cursor.
    let max_row = textarea_area.height.saturating_sub(1) as usize;
    let row = metrics.cursor.row.saturating_sub(scroll_row).min(max_row);
    let max_col = textarea_area.width.saturating_sub(1) as usize;
    let col = metrics.cursor.column.min(max_col);

    Some(Rect::new(
        textarea_area.x + col as u16,
        textarea_area.y + row as u16,
        1,
        1,
    ))
}

fn tiny_composer_cursor_area(view: &ComposerView<'_>, area: Rect) -> Option<Rect> {
    if area.width < 3 || area.height == 0 {
        return None;
    }

    // Layout is: [bar][space][content...]. Cursor starts in the content region.
    let available = area.width.saturating_sub(2) as usize;
    let cursor = composer_metrics_with_attachments(view, available).cursor;
    let desired_x = area
        .x
        .saturating_add(2)
        .saturating_add(cursor.column.min(available.saturating_sub(1)) as u16);
    let max_x = area.x.saturating_add(area.width.saturating_sub(1));
    Some(Rect::new(desired_x.min(max_x), area.y, 1, 1))
}

fn render_composer_cursor_block(
    frame: &mut Paint<'_>,
    view: &ComposerView<'_>,
    cursor_area: Option<Rect>,
    theme: Theme,
    surface_kind: surface::SurfaceKind,
) -> Option<(u16, u16)> {
    if view.dialog_open || !frame.focused() {
        return None;
    }
    let area = cursor_area?;
    let position = (area.x, area.y);
    if let Some(cell) = frame.buffer_mut().cell_mut(position) {
        let pulse = composer_cursor_pulse_on(theme, view.animation_frame, surface_kind);
        cell.set_style(Style::default().bg(pulse.bg).fg(pulse.fg));
    }
    Some(position)
}

/// Soft pulse driven by the shared tick clock. Spinner only advances on Tick now,
/// so Running can breathe at the same rate as Idle without event-storm flicker.
#[cfg(test)]
fn composer_cursor_pulse(theme: Theme, animation_frame: usize) -> ComposerCursorPulse {
    composer_cursor_pulse_on(theme, animation_frame, surface::SurfaceKind::Element)
}

fn composer_cursor_pulse_on(
    theme: Theme,
    animation_frame: usize,
    surface_kind: surface::SurfaceKind,
) -> ComposerCursorPulse {
    const LIT: f32 = 0.5;

    let intensity = cursor_pulse_intensity(animation_frame);
    let cursor_bg = composer_cursor_target_color(theme);
    let base_bg = surface::surface_bg(theme, surface_kind);
    if matches!(base_bg, Color::Reset) {
        // `Color::Reset` cannot be interpolated, so a caret without a painted backdrop blinks.
        return if intensity >= LIT {
            ComposerCursorPulse {
                bg: cursor_bg,
                fg: mix_color_f32(theme.text, theme.canvas(), 0.82),
            }
        } else {
            ComposerCursorPulse {
                bg: Color::Reset,
                fg: theme.text,
            }
        };
    }

    ComposerCursorPulse {
        bg: mix_color_f32(base_bg, cursor_bg, intensity),
        fg: mix_color_f32(theme.text, base_bg, intensity * 0.82),
    }
}

fn composer_cursor_target_color(theme: Theme) -> Color {
    let target = if theme.light {
        Color::Rgb(0, 0, 0)
    } else {
        Color::Rgb(255, 255, 255)
    };
    mix_color(theme.text, target, 24)
}

fn cursor_pulse_intensity(animation_frame: usize) -> f32 {
    let cycle_frames = (CURSOR_CYCLE_DURATION_MS / CURSOR_FRAME_INTERVAL_MS).max(1);
    let phase = (animation_frame % cycle_frames) as f32 / cycle_frames as f32;

    match phase {
        phase if phase < 0.18 => 0.0,
        phase if phase < 0.62 => ease_in_out_sine((phase - 0.18) / 0.44),
        phase if phase < 0.76 => 1.0,
        _ => 1.0 - ease_in_out_sine((phase - 0.76) / 0.24),
    }
}

fn ease_in_out_sine(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub(super) fn mix_color(from: Color, to: Color, mix_percent: u8) -> Color {
    mix_color_f32(from, to, f32::from(mix_percent.min(100)) / 100.0)
}

fn mix_color_f32(from: Color, to: Color, mix: f32) -> Color {
    match (from, to) {
        (Color::Rgb(fr, fg, fb), Color::Rgb(tr, tg, tb)) => Color::Rgb(
            mix_channel_f32(fr, tr, mix),
            mix_channel_f32(fg, tg, mix),
            mix_channel_f32(fb, tb, mix),
        ),
        _ => to,
    }
}

fn mix_channel_f32(from: u8, to: u8, mix: f32) -> u8 {
    let mix = mix.clamp(0.0, 1.0);
    let from = f32::from(from);
    let to = f32::from(to);
    (from + ((to - from) * mix)).round() as u8
}

fn reasoning_effort_style(effort: &str, theme: Theme, bg: Color) -> Style {
    let (fg, bold) = match effort.trim().to_ascii_lowercase().as_str() {
        "off" | "none" => (theme.dim_text, false),
        "minimal" => (theme.muted_text, false),
        "low" => (theme.user, false),
        "medium" => (theme.accent, false),
        "high" => (theme.warning, false),
        "xhigh" => (mix_color(theme.warning, theme.error, 50), false),
        "max" | "ultra" => (theme.error, true),
        "persistent" => (theme.accent, true),
        _ => (theme.muted_text, false),
    };
    let style = Style::default().fg(fg).bg(bg);
    if bold {
        style.add_modifier(Modifier::BOLD)
    } else {
        style
    }
}

fn prompt_metadata_lines<'a>(
    view: &ComposerView<'a>,
    theme: Theme,
    surface_kind: surface::SurfaceKind,
    width: u16,
    pending: Vec<String>,
) -> Vec<Line<'a>> {
    let bg = surface::surface_bg(theme, surface_kind);
    let base_style = surface::surface_style(theme, surface_kind);
    let pending_style = Style::default()
        .fg(theme.dim_text)
        .bg(bg)
        .add_modifier(Modifier::DIM);
    let accent = surface::accent_style(theme, surface::SurfaceEmphasis::User, surface_kind)
        .add_modifier(Modifier::BOLD);
    let dim = surface::muted_style(theme, surface_kind);
    let sep = theme.skin.separator_style.inline();

    let permission_style = Style::default()
        .fg(theme.permission_color(view.permission_mode_label))
        .bg(bg)
        .add_modifier(Modifier::BOLD);
    let mut spans = Vec::new();
    if !view.is_side || view.shell_mode || view.redact_enabled {
        let mode = if view.shell_mode {
            "ui.shell"
        } else if view.redact_enabled {
            "ui.redact"
        } else {
            "ui.prompt"
        };
        spans.push(Span::styled(view.translator.t(mode), accent));
        spans.push(Span::styled(sep, dim));
    }
    if view.is_side {
        let reserved = spans.iter().map(Span::width).sum::<usize>()
            + display_width(view.permission_mode_label)
            + display_width(sep);
        let model = super::semantic_spans::truncate_display_width(
            view.model_label,
            usize::from(width).saturating_sub(reserved),
        );
        if !model.is_empty() {
            spans.push(Span::styled(model, base_style));
            spans.push(Span::styled(sep, dim));
        }
    } else {
        spans.extend([
            Span::styled(view.model_label, base_style),
            Span::styled(sep, dim),
            Span::styled(provider_display_name(view.provider_label), base_style),
            Span::styled(sep, dim),
        ]);
        if let Some(label) = view.reasoning_effort_label {
            spans.push(Span::styled(
                label,
                reasoning_effort_style(label, theme, bg),
            ));
            spans.push(Span::styled(sep, dim));
        }
    }
    spans.push(Span::styled(view.permission_mode_label, permission_style));
    if !view.is_side
        && let Some(tier) = view.fast_mode_tier
    {
        spans.push(Span::styled(sep, dim));
        spans.push(Span::styled(tier, accent));
    }
    if !view.is_side
        && let Some(client) = view.fake_client
    {
        let fake_style = Style::default()
            .fg(theme.fake)
            .bg(bg)
            .add_modifier(Modifier::BOLD);
        spans.push(Span::styled(sep, dim));
        spans.push(Span::styled(client, fake_style));
    }

    let mut metadata = vec![Line::from(spans)];
    metadata.extend(
        pending
            .into_iter()
            .map(|row| Line::styled(row, pending_style)),
    );
    metadata
}

fn render_prompt_metadata(
    frame: &mut Paint<'_>,
    view: &ComposerView<'_>,
    area: Rect,
    theme: Theme,
    pending: Vec<String>,
) {
    if area.height < 5 {
        return;
    }

    let metadata_y = area.y + area.height.saturating_sub(2 + pending.len() as u16);
    if metadata_y <= area.y {
        return;
    }

    let element_style = surface::surface_style(theme, surface::SurfaceKind::Element);
    let metadata_area = Rect::new(
        area.x + surface::ACCENT_BAR_WIDTH + surface::PROMPT_INNER_PAD_X,
        metadata_y,
        area.width
            .saturating_sub(surface::ACCENT_BAR_WIDTH)
            .saturating_sub(surface::PROMPT_INNER_PAD_X)
            .saturating_sub(surface::CARD_PAD_RIGHT)
            .max(1),
        1 + pending.len() as u16,
    );
    let metadata = prompt_metadata_lines(
        view,
        theme,
        surface::SurfaceKind::Element,
        metadata_area.width,
        pending,
    );
    frame.render_widget(Paragraph::new(metadata).style(element_style), metadata_area);
}

pub(crate) fn render_prompt_cap(
    frame: &mut Paint<'_>,
    area: Rect,
    theme: Theme,
    emphasis: surface::SurfaceEmphasis,
) {
    render_prompt_cap_with_bar(frame, area, theme, emphasis, true);
}

fn render_prompt_cap_with_bar(
    frame: &mut Paint<'_>,
    area: Rect,
    theme: Theme,
    emphasis: surface::SurfaceEmphasis,
    show_accent_bar: bool,
) {
    if area.height == 0 || area.width == 0 {
        return;
    }

    let cap_y = area.y + area.height.saturating_sub(1);
    let cap_area = Rect::new(area.x, cap_y, area.width, 1);

    frame.render_widget(
        Block::new().style(surface::surface_style(theme, surface::SurfaceKind::Root)),
        cap_area,
    );

    let cap_width = if show_accent_bar {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                surface::PROMPT_BOTTOM_LEFT_GLYPH,
                surface::accent_style(theme, emphasis, surface::SurfaceKind::Root),
            ))),
            Rect::new(area.x, cap_y, 1.min(area.width), 1),
        );
        area.width.saturating_sub(1)
    } else {
        area.width
    };
    if cap_width > 0 && theme.paints_panels() {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                surface::PROMPT_BOTTOM_CAP_GLYPH.repeat(cap_width as usize),
                Style::default()
                    .fg(surface::surface_bg(theme, surface::SurfaceKind::Element))
                    .bg(surface::surface_bg(theme, surface::SurfaceKind::Root)),
            ))),
            Rect::new(area.x + u16::from(show_accent_bar), cap_y, cap_width, 1),
        );
    }
}

pub(crate) fn render_accent_bar(frame: &mut Paint<'_>, area: Rect, style: Style) {
    if area.is_empty() {
        return;
    }

    let bar_area = Rect::new(
        area.x,
        area.y,
        surface::ACCENT_BAR_WIDTH.min(area.width),
        area.height,
    );
    frame.clear(bar_area);
    let lines =
        vec![Line::from(Span::styled(surface::ACCENT_BAR_GLYPH, style)); area.height as usize];
    frame.render_widget(Paragraph::new(Text::from(lines)).style(style), bar_area);
}

fn compact_permission_summary(
    permission: &PermissionView,
    width: usize,
    translator: &crate::frontend::tui::i18n::Translator,
) -> String {
    one_line_snippet(
        &approval_primary_text(permission, translator),
        width.saturating_sub(2).max(1),
    )
}

fn approval_primary_line(
    permission: &PermissionView,
    theme: Theme,
    width: usize,
    translator: &crate::frontend::tui::i18n::Translator,
) -> Line<'static> {
    let label = approval_action_label(permission, translator);
    let label_width = display_width(&label);
    let subject = one_line_snippet(
        &approval_subject(permission),
        width.saturating_sub(label_width + 3).max(1),
    );

    Line::from(vec![
        Span::styled(label, theme.approval_style()),
        Span::styled(theme.skin.separator_style.inline(), muted_pending(theme)),
        Span::styled(subject, inline_pending(theme)),
    ])
}

fn approval_heading_line(
    permission: &PermissionView,
    theme: Theme,
    width: usize,
    translator: &crate::frontend::tui::i18n::Translator,
) -> Line<'static> {
    let title = approval_action_label(permission, translator);
    let origin = permission
        .origin_label
        .as_deref()
        .unwrap_or("needs approval");
    let detail = one_line_snippet(
        origin,
        width.saturating_sub(display_width(&title) + 4).max(1),
    );

    Line::from(vec![
        Span::styled("⚠ ", theme.approval_style().add_modifier(Modifier::BOLD)),
        Span::styled(title, theme.approval_style().add_modifier(Modifier::BOLD)),
        Span::styled("  ", muted_pending(theme)),
        Span::styled(detail, muted_pending(theme)),
    ])
}

fn approval_detail_lines(
    permission: &PermissionView,
    theme: Theme,
    width: usize,
    translator: &crate::frontend::tui::i18n::Translator,
) -> Vec<Line<'static>> {
    let mut lines = Vec::new();

    if let Some(arguments) = permission.arguments.as_deref() {
        lines.push(section_heading(&translator.t("permission.patterns"), theme));
        lines.push(section_value(one_line_snippet(arguments, width), theme));
    }

    if let Some(rationale) = permission.rationale.as_deref() {
        lines.push(section_heading(&translator.t("permission.values"), theme));
        lines.push(section_value(one_line_snippet(rationale, width), theme));
    }

    if permission.can_allow_always
        && let Some(scope) = permission.grant_summary.as_deref()
    {
        lines.push(section_heading(
            &translator.t("permission.session_scope"),
            theme,
        ));
        lines.push(section_value(one_line_snippet(scope, width), theme));
    }

    if lines.is_empty() {
        lines.push(section_heading(&translator.t("permission.summary"), theme));
        lines.push(section_value(
            one_line_snippet(&permission.summary, width),
            theme,
        ));
    }

    lines
}

fn section_heading(label: &str, theme: Theme) -> Line<'static> {
    Line::from(Span::styled(
        label.to_string(),
        muted_pending(theme).add_modifier(Modifier::BOLD),
    ))
}

fn section_value(value: String, theme: Theme) -> Line<'static> {
    Line::from(Span::styled(value, inline_pending(theme)))
}

fn render_pending_approval_footer(
    frame: &mut Paint<'_>,
    area: Rect,
    permission: &PermissionView,
    highlighted: usize,
    theme: Theme,
    translator: &crate::frontend::tui::i18n::Translator,
) {
    if area.is_empty() {
        return;
    }
    let can_allow_always = permission.can_allow_always;

    let (left_area, right_area) = if area.width >= 56 {
        let right_width = area.width.min(34);
        let left_width = area.width.saturating_sub(right_width).max(24);
        (
            Rect::new(area.x, area.y, left_width, area.height),
            Rect::new(
                area.x + left_width,
                area.y,
                area.width.saturating_sub(left_width),
                area.height,
            ),
        )
    } else {
        (area, Rect::new(area.x, area.y, 0, 0))
    };

    let choices = PermissionChoice::options(can_allow_always);
    let active = highlighted.min(choices.len().saturating_sub(1));
    let mut left_spans = Vec::new();
    for (index, choice) in choices.iter().enumerate() {
        if index > 0 {
            left_spans.push(Span::styled(" ", inline_pending(theme)));
        }
        let label = translator.t(approval_choice_label(*choice));
        let chip_style = if index == active {
            choice::highlighted_choice_style(theme, theme.approval)
        } else {
            muted_pending(theme)
        };
        left_spans.push(Span::styled(
            format!(" {} {label} ", choice::choice_marker(index == active)),
            chip_style,
        ));
    }
    // The options never truncate; the navigation hint only joins them when the
    // remaining width can hold it without spilling into the shortcut hints.
    let nav_spans = [
        Span::styled("  ", inline_pending(theme)),
        Span::styled("←→", muted_pending(theme).add_modifier(Modifier::BOLD)),
        Span::styled(
            format!(" {}  ", translator.t("ui.select")),
            muted_pending(theme),
        ),
        Span::styled("enter", muted_pending(theme).add_modifier(Modifier::BOLD)),
    ];
    if spans_width(&left_spans) + spans_width(&nav_spans) <= left_area.width as usize {
        left_spans.extend(nav_spans);
    }
    let left = Line::from(left_spans);
    frame.render_widget(Paragraph::new(left).style(inline_pending(theme)), left_area);

    if right_area.width > 0 {
        let mut hint_spans = vec![
            Span::styled("y/o", muted_pending(theme).add_modifier(Modifier::BOLD)),
            Span::styled(
                format!(" {}  ", translator.t("ui.once")),
                muted_pending(theme),
            ),
        ];
        if can_allow_always {
            hint_spans.push(Span::styled(
                "a",
                muted_pending(theme).add_modifier(Modifier::BOLD),
            ));
            hint_spans.push(Span::styled(
                format!(" {}  ", translator.t("ui.always")),
                muted_pending(theme),
            ));
        }
        hint_spans.extend([
            Span::styled("n/d", muted_pending(theme).add_modifier(Modifier::BOLD)),
            Span::styled(
                format!(" {}  ", translator.t("ui.reject")),
                muted_pending(theme),
            ),
            Span::styled("esc", muted_pending(theme).add_modifier(Modifier::BOLD)),
            Span::styled(
                format!(" {}", translator.t("ui.interrupt")),
                muted_pending(theme),
            ),
        ]);
        let hints = Line::from(hint_spans);
        frame.render_widget(
            Paragraph::new(hints)
                .style(inline_pending(theme))
                .alignment(ratatui::layout::Alignment::Right),
            right_area,
        );
    }
}

fn spans_width(spans: &[Span<'_>]) -> usize {
    spans
        .iter()
        .map(|span| display_width(span.content.as_ref()))
        .sum()
}

fn approval_choice_label(choice: PermissionChoice) -> &'static str {
    match choice {
        PermissionChoice::AllowOnce => "permission.allow_once",
        PermissionChoice::AllowAlways => "permission.allow_always",
        PermissionChoice::Reject => "permission.reject",
    }
}

fn approval_primary_text(
    permission: &PermissionView,
    translator: &crate::frontend::tui::i18n::Translator,
) -> String {
    format!(
        "{} · {}",
        approval_action_label(permission, translator),
        approval_subject(permission)
    )
}

fn approval_action_label(
    permission: &PermissionView,
    translator: &crate::frontend::tui::i18n::Translator,
) -> String {
    let key = match permission.tool_name.as_str() {
        "shell__exec" => "permission.run_command",
        "fs__read" => "permission.read_file",
        "fs__write" => "permission.write_file",
        "fs__append" => "permission.append_file",
        "fs__mkdir" => "permission.create_directory",
        "search__rg" => "permission.search_text",
        "web__fetch" => "permission.fetch_url",
        "web__search" => "permission.search_web",
        "code__ast_search" => "permission.search_code",
        "edit__apply_patch" => "permission.apply_patch",
        _ => "permission.approve_tool",
    };
    translator.t(key)
}

fn approval_subject(permission: &PermissionView) -> String {
    let subject = match permission.tool_name.as_str() {
        "shell__exec" => extract_json_argument(permission, &["command"]),
        "fs__read" | "fs__write" | "fs__append" | "fs__mkdir" => {
            extract_json_argument(permission, &["path", "filePath"])
        }
        "search__rg" => extract_json_argument(permission, &["pattern"]),
        "web__fetch" => extract_json_argument(permission, &["url"]),
        "web__search" => extract_json_argument(permission, &["query"]),
        "code__ast_search" => extract_json_argument(permission, &["pattern", "query"]),
        _ => None,
    }
    .unwrap_or_else(|| permission.summary.clone());

    if let Some(origin) = permission.origin_label.as_deref() {
        format!("{origin} · {subject}")
    } else {
        subject
    }
}

fn extract_json_argument(permission: &PermissionView, keys: &[&str]) -> Option<String> {
    let raw = permission.arguments.as_deref()?;
    let value = serde_json::from_str::<Value>(raw).ok()?;

    keys.iter().find_map(|key| {
        value
            .get(*key)
            .and_then(Value::as_str)
            .map(ToString::to_string)
    })
}

pub(crate) fn one_line_snippet(value: &str, width: usize) -> String {
    let compact = value.split_whitespace().collect::<Vec<_>>().join(" ");
    if compact.is_empty() {
        return String::new();
    }

    let wrapped = wrap_text_to_width(&compact, width.max(1));
    let mut first = wrapped.first().cloned().unwrap_or_default();
    if (wrapped.len() > 1 || display_width(&compact) > width.max(1)) && !first.ends_with('…') {
        first.push('…');
    }
    first
}

fn inline_pending(theme: Theme) -> Style {
    Style::default().fg(theme.text).bg(theme.element_bg)
}

fn muted_pending(theme: Theme) -> Style {
    Style::default().fg(theme.muted_text).bg(theme.element_bg)
}

#[cfg(test)]
#[path = "../../../../tests/internal/frontend/tui/components/composer/composer_tests.rs"]
mod tests;
