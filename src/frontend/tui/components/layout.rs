use ratatui::layout::Rect;

use crate::frontend::tui::measure::display_width;
use crate::frontend::tui::state::{ComposerToken, ComposerTokenLabeler, TuiState};
use crate::frontend::tui::theme::{ComposerLayout, FrameStyle};

use super::super::surface;
use super::{
    composer::{composer_textarea_width, composer_textarea_width_for},
    slash_panel,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WorkspaceLayoutMetrics {
    pub transcript_viewport_height: u16,
    pub slash_panel_height: u16,
    pub composer_height: u16,
}

pub const SIDEBAR_WIDTH: u16 = 42;
pub const SIDEBAR_MIN_TERMINAL_WIDTH: u16 = SIDEBAR_WIDTH * 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SidebarLayout {
    pub main: Rect,
    pub sidebar: Option<Rect>,
    pub overlay: bool,
}

pub fn split_sidebar_layout(area: Rect, visible: bool) -> SidebarLayout {
    if !visible || area.width == 0 || area.height == 0 {
        return SidebarLayout {
            main: area,
            sidebar: None,
            overlay: false,
        };
    }

    let sidebar_width = SIDEBAR_WIDTH.min(area.width);
    if area.width > 120 {
        SidebarLayout {
            main: Rect::new(area.x, area.y, area.width - sidebar_width, area.height),
            sidebar: Some(Rect::new(
                area.right().saturating_sub(sidebar_width),
                area.y,
                sidebar_width,
                area.height,
            )),
            overlay: false,
        }
    } else {
        SidebarLayout {
            main: area,
            sidebar: Some(Rect::new(
                area.right().saturating_sub(sidebar_width),
                area.y,
                sidebar_width,
                area.height,
            )),
            overlay: true,
        }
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

pub fn composer_height_for_layout(
    total_height: u16,
    input: &str,
    tokens: &[ComposerToken],
    width: usize,
    layout: ComposerLayout,
) -> u16 {
    match layout {
        ComposerLayout::Standard => match total_height {
            0..=2 => 0,
            3..=5 => 1,
            6..=8 => 3,
            _ => {
                let text_width = composer_textarea_width(u16::try_from(width).unwrap_or(u16::MAX));
                let rows = composer_inline_row_count(tokens, input, text_width.max(1)) as u16;
                let clamped = rows.clamp(surface::TEXTAREA_MIN_ROWS, surface::TEXTAREA_MAX_ROWS);
                (surface::PROMPT_INNER_PAD_TOP
                    + clamped
                    + surface::PROMPT_METADATA_PAD_TOP
                    + 1
                    + surface::PROMPT_INNER_PAD_BOTTOM)
                    .min(total_height.saturating_sub(2))
            }
        },
        ComposerLayout::Compact => match total_height {
            0..=2 => 0,
            3..=4 => 1,
            5 => 2,
            _ => {
                let text_width = composer_textarea_width_for(
                    u16::try_from(width).unwrap_or(u16::MAX),
                    ComposerLayout::Compact,
                );
                let rows = composer_inline_row_count(tokens, input, text_width.max(1)) as u16;
                let clamped = rows.clamp(surface::TEXTAREA_MIN_ROWS, surface::TEXTAREA_MAX_ROWS);
                clamped
                    .saturating_add(2)
                    .min(total_height.saturating_sub(2))
            }
        },
    }
}

fn composer_inline_row_count(tokens: &[ComposerToken], input: &str, width: usize) -> usize {
    let markers = input
        .chars()
        .filter(|ch| *ch == crate::frontend::tui::state::COMPOSER_ATTACHMENT_MARKER)
        .count();
    assert_eq!(
        markers,
        tokens.len(),
        "composer token markers must match tokens"
    );
    let mut tokens = tokens.iter();
    let mut labeler = ComposerTokenLabeler::default();
    let mut rows = 1usize;
    let mut column = 0usize;
    let mut ended_by_exact_fill = false;
    for ch in input.chars() {
        if ch == crate::frontend::tui::state::COMPOSER_ATTACHMENT_MARKER {
            let token = tokens.next().expect("composer marker has matching token");
            let token_width = display_width(&labeler.label(token));
            if column > 0 && column + token_width > width {
                rows += 1;
                column = 0;
            }
            column += token_width;
        } else if ch == '\n' {
            rows += 1;
            column = 0;
        } else {
            let ch_width = display_width(&ch.to_string());
            if ch_width > 0 && column > 0 && column + ch_width > width {
                rows += 1;
                column = 0;
            }
            column += ch_width;
        }
        ended_by_exact_fill = ch != '\n' && column >= width;
    }
    rows + usize::from(ended_by_exact_fill)
}

pub fn child_read_only_composer_height(total_height: u16) -> u16 {
    match total_height {
        0..=2 => 0,
        3..=6 => 1,
        7 => 4,
        _ => 5,
    }
}

pub fn slash_panel_height(state: &TuiState) -> u16 {
    slash_panel::slash_panel_reserved_height(state)
}

pub fn approval_composer_height(total_height: u16) -> u16 {
    match total_height {
        0..=2 => 0,
        3..=6 => 2,
        7..=10 => 5,
        11..=16 => 7,
        _ => 9,
    }
}

const QUESTION_SHELL_ROWS: u16 = 4;
const QUESTION_MIN_COMPOSER_ROWS: u16 = 6;

pub fn question_composer_height(total_height: u16, framed: bool) -> u16 {
    question_composer_height_for_content(total_height, 2, framed)
}

/// Height for the connected question surface: content, its padding/cap, and its action row.
/// The caller supplies the already display-width-aware number of content rows.
pub fn question_composer_height_for_content(
    total_height: u16,
    content_rows: usize,
    framed: bool,
) -> u16 {
    let requested = u16::try_from(content_rows)
        .unwrap_or(u16::MAX)
        .saturating_add(QUESTION_SHELL_ROWS)
        .saturating_add(u16::from(framed))
        .max(QUESTION_MIN_COMPOSER_ROWS + u16::from(framed));
    // The connected prompt shares the workspace with the content gap and global footer.
    // Never request more rows than that stack can physically contain.
    requested.min(total_height.saturating_sub(question_workspace_overhead(total_height)))
}

fn question_workspace_overhead(total_height: u16) -> u16 {
    1 + u16::from(total_height >= 7) * surface::CONTENT_GAP
}

pub fn split_workspace_layout(area: Rect, metrics: WorkspaceLayoutMetrics) -> [Rect; 5] {
    let gap_height = if area.height >= 7 {
        surface::CONTENT_GAP
    } else {
        0
    };

    let footer_height = u16::from(area.height > 0);
    let available = area.height.saturating_sub(footer_height);
    let fixed_height = gap_height.saturating_add(metrics.slash_panel_height);
    let composer_height = metrics
        .composer_height
        .min(available.saturating_sub(fixed_height));
    let transcript_height = metrics.transcript_viewport_height.min(
        available
            .saturating_sub(fixed_height)
            .saturating_sub(composer_height),
    );
    let gap_height = gap_height.min(available.saturating_sub(transcript_height));
    let slash_height = metrics.slash_panel_height.min(
        available
            .saturating_sub(transcript_height)
            .saturating_sub(gap_height),
    );
    let composer_height = composer_height.min(
        available
            .saturating_sub(transcript_height)
            .saturating_sub(gap_height)
            .saturating_sub(slash_height),
    );
    let mut y = area.y;
    let next = |height: u16, y: &mut u16| {
        let rect = Rect::new(area.x, *y, area.width, height);
        *y = y.saturating_add(height);
        rect
    };
    let transcript = next(transcript_height, &mut y);
    let gap = next(gap_height, &mut y);
    let slash = next(slash_height, &mut y);
    let composer = next(composer_height, &mut y);
    let footer = Rect::new(
        area.x,
        area.bottom().saturating_sub(footer_height),
        area.width,
        footer_height,
    );
    [transcript, gap, slash, composer, footer]
}

#[allow(clippy::too_many_arguments)]
pub fn workspace_metrics(
    area: Rect,
    input: &str,
    tokens: &[ComposerToken],
    has_permission: bool,
    has_question: bool,
    is_read_only_child_view: bool,
    slash_panel_height: u16,
    frame_style: FrameStyle,
    composer_layout: ComposerLayout,
) -> WorkspaceLayoutMetrics {
    let framed = frame_style.is_framed();
    let slash_panel_height = if has_permission || has_question {
        0
    } else {
        slash_panel_height
    };
    let (composer_height, add_frame_row) = if has_permission {
        (approval_composer_height(area.height), framed)
    } else if has_question {
        (question_composer_height(area.height, framed), framed)
    } else if is_read_only_child_view && input.is_empty() {
        (child_read_only_composer_height(area.height), framed)
    } else {
        (
            composer_height_for_layout(
                area.height,
                input,
                tokens,
                area.width as usize,
                composer_layout,
            )
            .min(area.height.saturating_sub(1)),
            framed && composer_layout == ComposerLayout::Standard,
        )
    };
    let composer_height = if add_frame_row && composer_height > 0 {
        composer_height
            .saturating_add(1)
            .min(area.height.saturating_sub(1))
    } else {
        composer_height
    };
    let gap_height = if area.height >= 7 {
        surface::CONTENT_GAP
    } else {
        0
    };

    WorkspaceLayoutMetrics {
        transcript_viewport_height: area
            .height
            .saturating_sub(slash_panel_height)
            .saturating_sub(composer_height)
            .saturating_sub(gap_height)
            .saturating_sub(1),
        slash_panel_height,
        composer_height,
    }
}

#[cfg(test)]
#[path = "../../../../tests/internal/frontend/tui/components/layout/layout_tests.rs"]
mod tests;
