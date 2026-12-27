use crate::frontend::tui::Paint;
use ratatui::{
    layout::{Alignment, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Paragraph},
};

use crate::frontend::tui::{
    i18n::{Language, Translator, system_language},
    measure::display_width,
    state::{
        AppPhase, CacheSample, ModelTokenUsage, OUTPUT_RATE_GRAPH_COLUMNS, OutputRateGraph,
        TuiState,
    },
    surface,
    theme::{MeterStyle, SpinnerStyle, Theme},
};

#[cfg(test)]
pub fn footer_scanner_cells(frame: usize, theme: Theme) -> Vec<(char, Color)> {
    scanner_cells(frame, theme)
}

pub fn footer_spinner_cells(frame: usize, theme: Theme) -> Vec<(char, Color)> {
    match theme.skin.spinner_style {
        SpinnerStyle::Scanner => scanner_cells(frame, theme),
        SpinnerStyle::Ripple => ripple_cells(frame, theme),
    }
}

pub struct FooterView<'a> {
    pub phase: AppPhase,
    pub animation_frame: usize,
    pub git_branch: Option<&'a str>,
    pub context_branch: &'a str,
    pub slash_panel_open: bool,
    pub activity: FooterActivity<'a>,
}

pub enum FooterActivity<'a> {
    Compacting {
        start_frame: usize,
        language: Option<Language>,
    },
    Usage {
        tokens: Option<(&'a ModelTokenUsage, Option<CacheSample>)>,
        graph: &'a OutputRateGraph,
        historian: Option<HistorianStatus>,
    },
}

pub enum HistorianStatus {
    Running,
    Failed,
}

impl<'a> From<&'a TuiState> for FooterView<'a> {
    fn from(state: &'a TuiState) -> Self {
        let activity = if let Some(start_frame) = state.active_compaction_animation_start_frame() {
            FooterActivity::Compacting {
                start_frame,
                language: state.language,
            }
        } else {
            let historian = match &state.historian_status {
                Some((id, running, failed)) if state.session_id.as_ref() == Some(id) => {
                    if *failed {
                        Some(HistorianStatus::Failed)
                    } else {
                        running.then_some(HistorianStatus::Running)
                    }
                }
                _ => None,
            };
            FooterActivity::Usage {
                tokens: state
                    .active_model_token_usage()
                    .map(|usage| (usage, state.active_cache_sample())),
                graph: state.output_rate_graph(),
                historian,
            }
        };
        Self {
            phase: state.active_phase(),
            animation_frame: state.status_spinner_frame,
            git_branch: state.git_branch.as_deref(),
            context_branch: &state.current_context_branch,
            slash_panel_open: state.slash_panel_is_open(),
            activity,
        }
    }
}

pub fn render_footer(frame: &mut Paint<'_>, state: &TuiState, area: Rect, theme: Theme) {
    if !area.is_empty() {
        render_view(frame, &FooterView::from(state), area, theme);
    }
}

pub fn render_view(frame: &mut Paint<'_>, view: &FooterView<'_>, area: Rect, theme: Theme) {
    if area.is_empty() {
        return;
    }

    // Root background.
    frame.render_widget(Block::new().style(theme.app_style()), area);

    let left_line = Line::from(footer_status_spans(view, theme));
    let left_width = left_line.width().min(area.width as usize) as u16;
    let left_padding = u16::from(area.width > left_width);
    let gap_width =
        u16::from(left_width > 0 && area.width > left_padding.saturating_add(left_width));
    let right_max_width = area
        .width
        .saturating_sub(left_padding)
        .saturating_sub(left_width)
        .saturating_sub(gap_width) as usize;
    let right_line = Line::from(footer_hint_spans(view, theme, right_max_width));
    let right_width = right_line.width() as u16;

    if right_width > 0 {
        frame.render_widget(
            Paragraph::new(right_line)
                .style(theme.app_style())
                .alignment(Alignment::Right),
            Rect::new(
                area.right().saturating_sub(right_width),
                area.y,
                right_width,
                1,
            ),
        );
    }

    if left_width > 0 {
        frame.render_widget(
            Paragraph::new(left_line).style(theme.app_style()),
            Rect::new(area.x.saturating_add(left_padding), area.y, left_width, 1),
        );
    }
}

fn footer_hint_spans<'a>(view: &FooterView<'a>, theme: Theme, max_width: usize) -> Vec<Span<'a>> {
    if max_width == 0 {
        return Vec::new();
    }

    let sep = theme.skin.separator_style.inline();
    let sep_width = display_width(sep);
    let status = match &view.activity {
        FooterActivity::Compacting {
            start_frame,
            language,
        } => {
            let animation_frame = view.animation_frame.wrapping_sub(*start_frame);
            let mut spans = compaction_indicator_spans(animation_frame, theme);
            let translator = Translator::new(language.unwrap_or_else(system_language));
            spans.push(Span::styled(
                format!(" {}", translator.t("runtime.compacting_context")),
                footer_dim_style(theme),
            ));
            spans
        }
        FooterActivity::Usage {
            tokens,
            graph,
            historian,
        } => {
            let mut spans = tokens
                .map(|(usage, cache)| token_budget_spans_with_cache_usage(usage, cache, theme))
                .unwrap_or_default();
            if graph.has_rate() {
                if !spans.is_empty() {
                    spans.push(Span::styled(sep, footer_dim_style(theme)));
                }
                spans.push(Span::styled("󰓅 ", footer_dim_style(theme)));
                spans.extend(output_rate_graph_spans(graph, theme));
                spans.push(Span::styled(" ", footer_dim_style(theme)));
                let rate = graph.latest_sample().flatten().unwrap_or(0);
                spans.push(Span::styled(
                    format!("{rate}t/s"),
                    output_token_rate_style(rate, theme),
                ));
            }
            if let Some(historian) = historian {
                let (icon, color) = match historian {
                    HistorianStatus::Running => ("󰁯 ", theme.accent),
                    HistorianStatus::Failed => ("󰁯! ", theme.warning),
                };
                spans.insert(
                    0,
                    Span::styled(icon, Style::default().fg(color).bg(theme.root_bg)),
                );
            }
            spans
        }
    };
    let status_width = spans_width(&status);
    if status_width > max_width {
        return truncate_spans_display_width(status, max_width);
    }

    let metadata_max_width =
        max_width.saturating_sub(status_width.saturating_add(if status_width > 0 {
            sep_width
        } else {
            Default::default()
        }));
    let metadata = footer_metadata_spans(view, theme, metadata_max_width);

    let mut spans = metadata;
    if !status.is_empty() {
        if !spans.is_empty() {
            spans.push(Span::styled(sep, footer_dim_style(theme)));
        }
        spans.extend(status);
    }

    if !view.slash_panel_open {
        append_help_hint(&mut spans, theme, max_width);
    }
    spans
}

fn footer_metadata_spans<'a>(
    view: &FooterView<'a>,
    theme: Theme,
    max_width: usize,
) -> Vec<Span<'a>> {
    if max_width == 0 {
        return Vec::new();
    }

    let sep = theme.skin.separator_style.inline();
    let sep_width = display_width(sep);
    let git = view
        .git_branch
        .map(|branch| labeled_footer_value_spans(" ", branch, theme));
    let context = (!view.context_branch.is_empty())
        .then(|| labeled_footer_value_spans("󰙅 ", view.context_branch, theme));

    match (git, context) {
        (Some(git), Some(context)) => {
            let git_width = spans_width(&git);
            let context_width = spans_width(&context);
            if git_width
                .saturating_add(sep_width)
                .saturating_add(context_width)
                <= max_width
            {
                let mut spans = git;
                spans.push(Span::styled(sep, footer_dim_style(theme)));
                spans.extend(context);
                return spans;
            }
            if context_width >= max_width {
                return truncate_spans_display_width(context, max_width);
            }

            let git_max_width = max_width
                .saturating_sub(context_width)
                .saturating_sub(sep_width);
            let git = truncate_spans_display_width(git, git_max_width);
            if git.is_empty() {
                return context;
            }
            let mut spans = git;
            spans.push(Span::styled(sep, footer_dim_style(theme)));
            spans.extend(context);
            spans
        }
        (Some(git), None) => truncate_spans_display_width(git, max_width),
        (None, Some(context)) => truncate_spans_display_width(context, max_width),
        (None, None) => Vec::new(),
    }
}

fn labeled_footer_value_spans<'a>(
    label: &'static str,
    value: &'a str,
    theme: Theme,
) -> Vec<Span<'a>> {
    vec![
        Span::styled(label, footer_dim_style(theme)),
        Span::styled(value, footer_value_style(theme)),
    ]
}

fn append_help_hint(spans: &mut Vec<Span<'_>>, theme: Theme, max_width: usize) {
    let sep = theme.skin.separator_style.inline();
    let current_width = spans_width(spans);
    let separator_width = usize::from(!spans.is_empty()) * display_width(sep);
    let remaining = max_width
        .saturating_sub(current_width)
        .saturating_sub(separator_width);
    let full_help = vec![
        Span::styled("/help", footer_dim_style(theme)),
        Span::styled(" commands", footer_muted_style(theme)),
    ];
    let compact_help = vec![Span::styled("/help", footer_dim_style(theme))];
    let help = if spans_width(&full_help) <= remaining {
        full_help
    } else if spans_width(&compact_help) <= remaining {
        compact_help
    } else {
        return;
    };

    if !spans.is_empty() {
        spans.push(Span::styled(sep, footer_dim_style(theme)));
    }
    spans.extend(help);
}

fn spans_width(spans: &[Span<'_>]) -> usize {
    spans
        .iter()
        .map(|span| display_width(span.content.as_ref()))
        .sum()
}

fn truncate_spans_display_width(spans: Vec<Span<'_>>, max_width: usize) -> Vec<Span<'_>> {
    let mut remaining = max_width;
    let mut truncated = Vec::new();

    for span in spans {
        if remaining == 0 {
            break;
        }
        let width = crate::frontend::tui::measure::display_width(span.content.as_ref());
        if width <= remaining {
            remaining = remaining.saturating_sub(width);
            truncated.push(span);
            continue;
        }

        let content = crate::frontend::tui::components::tool_card::truncate_display_width(
            span.content.as_ref(),
            remaining,
        );
        if !content.is_empty() {
            truncated.push(Span::styled(content, span.style));
        }
        break;
    }
    truncated
}

#[cfg(test)]
fn token_budget_spans(usage: &ModelTokenUsage, theme: Theme) -> Vec<Span<'static>> {
    token_budget_spans_with_cache_usage(usage, usage.cache_sample(), theme)
}

fn token_budget_spans_with_cache_usage(
    usage: &ModelTokenUsage,
    cache_sample: Option<CacheSample>,
    theme: Theme,
) -> Vec<Span<'static>> {
    const BAR_WIDTH: usize = 10;

    let cached_input_tokens = usage.cached_tokens.min(usage.input_tokens);
    let uncached_input_tokens = usage.input_tokens.saturating_sub(cached_input_tokens);
    let used_tokens = usage.used_tokens;
    let current_output_tokens = used_tokens.saturating_sub(usage.input_tokens);
    let used_percent = token_budget_used_percent(usage.context_window_tokens, used_tokens);

    let [cache_units, input_units, output_units] = token_budget_segment_units(
        usage.context_window_tokens,
        BAR_WIDTH,
        [
            cached_input_tokens,
            uncached_input_tokens,
            current_output_tokens,
        ],
    );

    let mut spans = Vec::with_capacity(10);
    spans.push(Span::styled("󱘲 ", footer_dim_style(theme)));
    spans.extend(token_budget_bar_spans(
        BAR_WIDTH,
        [
            (cache_units, TokenBudgetSegment::Cache),
            (input_units, TokenBudgetSegment::Input),
            (output_units, TokenBudgetSegment::Output),
        ],
        theme,
    ));

    spans.push(Span::styled(" ", footer_dim_style(theme)));
    spans.push(Span::styled(
        format!("↑{}", format_compact_count(usage.input_tokens)),
        token_budget_input_text_style(theme),
    ));
    spans.push(Span::styled(" ", footer_dim_style(theme)));
    spans.push(Span::styled(
        format!("↓{}", format_compact_count(usage.output_tokens)),
        token_budget_output_text_style(theme),
    ));
    if let Some(sample) = cache_sample.or_else(|| usage.cache_sample())
        && let Some(rate) =
            token_budget_cache_hit_percent(sample.input_tokens, sample.cached_tokens)
    {
        spans.push(Span::styled(" ", footer_dim_style(theme)));
        spans.push(Span::styled(
            format!("{rate:.2}%"),
            token_budget_cache_text_style(theme),
        ));
    }
    let usage_prefix = if usage.cache_report.is_none() && used_tokens > 0 {
        "~"
    } else {
        ""
    };
    spans.push(Span::styled(
        format!(" {usage_prefix}{used_percent}%"),
        footer_muted_style(theme),
    ));
    spans
}

fn output_rate_graph_spans(graph: &OutputRateGraph, theme: Theme) -> Vec<Span<'static>> {
    let style = Style::default().fg(theme.accent).bg(theme.root_bg);
    graph
        .levels(OUTPUT_RATE_GRAPH_COLUMNS)
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| Span::styled(output_rate_graph_glyph(pair[0], pair[1]).to_string(), style))
        .collect()
}

fn output_rate_graph_glyph(left: usize, right: usize) -> char {
    const COLUMN_BITS: [[u8; 4]; 2] = [[0x01, 0x02, 0x04, 0x40], [0x08, 0x10, 0x20, 0x80]];
    let mut bits = 0u8;
    for (column, level) in [left, right].into_iter().enumerate() {
        for bit in &COLUMN_BITS[column][(4 - level.clamp(1, 4))..] {
            bits |= bit;
        }
    }
    char::from_u32(0x2800 + u32::from(bits)).unwrap_or(' ')
}

fn output_token_rate_style(rate: u64, theme: Theme) -> Style {
    let color = match rate {
        0..=19 => theme.error,
        20..=39 => theme.approval,
        40..=79 => theme.warning,
        _ => theme.success,
    };
    Style::default().fg(color).bg(theme.root_bg)
}

fn token_budget_cache_hit_percent(input_tokens: u64, cached_input_tokens: u64) -> Option<f64> {
    if input_tokens == 0 {
        return None;
    }

    Some((cached_input_tokens.min(input_tokens) as f64 / input_tokens as f64) * 100.0)
}

fn token_budget_used_percent(context_window_tokens: u64, used_tokens: u64) -> u64 {
    if context_window_tokens == 0 {
        return 0;
    }

    (((used_tokens.min(context_window_tokens) as f64 / context_window_tokens as f64) * 100.0)
        .round() as u64)
        .min(100)
}

fn token_budget_segment_units(
    context_window_tokens: u64,
    width: usize,
    tokens: [u64; 3],
) -> [usize; 3] {
    let total_units = width.saturating_mul(8);
    if context_window_tokens == 0 || total_units == 0 {
        return [0, 0, 0];
    }

    let mut units = [0; 3];
    let total_token_count = tokens
        .into_iter()
        .fold(0u64, |total, token_count| total.saturating_add(token_count))
        .max(1);
    let used_tokens = total_token_count.min(context_window_tokens);
    let segment_denominator = context_window_tokens.max(total_token_count) as f64;
    let target_units = (((used_tokens as f64 / context_window_tokens as f64) * total_units as f64)
        .round() as usize)
        .min(total_units);
    let target_units = if used_tokens > 0 && target_units == 0 {
        1
    } else {
        target_units
    };

    let mut remainders = [(0usize, 0.0f64); 3];
    for (index, token_count) in tokens.into_iter().enumerate() {
        let exact_units = (token_count as f64 / segment_denominator) * total_units as f64;
        let floor_units = exact_units.floor() as usize;
        units[index] = floor_units.min(target_units);
        remainders[index] = (index, exact_units.fract());
    }

    let mut allocated_units = units.iter().sum::<usize>();
    remainders.sort_by(
        |(left_index, left_remainder), (right_index, right_remainder)| {
            right_remainder
                .total_cmp(left_remainder)
                .then_with(|| segment_priority(*right_index).cmp(&segment_priority(*left_index)))
        },
    );
    for (index, _) in remainders {
        if allocated_units >= target_units {
            break;
        }
        if tokens[index] == 0 {
            continue;
        }
        units[index] = units[index].saturating_add(1);
        allocated_units = allocated_units.saturating_add(1);
    }

    if units.iter().sum::<usize>() == 0
        && let Some((index, _)) = tokens
            .iter()
            .enumerate()
            .filter(|(_, token_count)| **token_count > 0)
            .max_by_key(|(_, token_count)| **token_count)
    {
        units[index] = 1;
    }

    units
}

fn segment_priority(index: usize) -> usize {
    match index {
        2 => 3,
        1 => 2,
        _ => 1,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TokenBudgetSegment {
    Cache,
    Input,
    Output,
    Empty,
}

fn token_budget_bar_spans(
    width: usize,
    segments: [(usize, TokenBudgetSegment); 3],
    theme: Theme,
) -> Vec<Span<'static>> {
    let total_units = width.saturating_mul(8);
    let mut cells = Vec::with_capacity(total_units);
    for (units, segment) in segments {
        cells.extend(std::iter::repeat_n(segment, units));
    }
    cells.truncate(total_units);
    cells.resize(total_units, TokenBudgetSegment::Empty);

    let mut spans = Vec::with_capacity(width);
    if theme.skin.meter_style == MeterStyle::Hairline {
        for cell in cells.chunks(8) {
            let empty = cell
                .iter()
                .all(|segment| *segment == TokenBudgetSegment::Empty);
            if empty {
                spans.push(Span::styled(
                    "─",
                    Style::default().fg(theme.border).bg(theme.root_bg),
                ));
            } else {
                let used_count = cell
                    .iter()
                    .filter(|segment| **segment != TokenBudgetSegment::Empty)
                    .count();
                let segment = dominant_used_segment(&cell[..used_count]);
                spans.push(Span::styled(
                    "━",
                    Style::default()
                        .fg(token_budget_segment_color(segment, theme))
                        .bg(theme.root_bg),
                ));
            }
        }
        return spans;
    }

    for cell in cells.chunks(8) {
        let (glyph, foreground, background) = token_budget_cell(cell, theme);
        spans.push(Span::styled(
            glyph.to_string(),
            token_budget_bar_cell_style(foreground, background, theme),
        ));
    }

    spans
}

/// 没有面板时用空格：`█` 会画成终端默认前景的亮块，把空预算读成已占满。
fn token_budget_cell(
    cell: &[TokenBudgetSegment],
    theme: Theme,
) -> (char, TokenBudgetSegment, TokenBudgetSegment) {
    debug_assert_eq!(cell.len(), 8);
    let empty_glyph = if theme.paints_panels() { '█' } else { ' ' };

    if cell.iter().all(|segment| *segment == cell[0]) {
        let glyph = if cell[0] == TokenBudgetSegment::Empty {
            empty_glyph
        } else {
            '█'
        };
        return (glyph, cell[0], TokenBudgetSegment::Empty);
    }

    if cell.contains(&TokenBudgetSegment::Empty) {
        let used_units = cell
            .iter()
            .position(|segment| *segment == TokenBudgetSegment::Empty)
            .unwrap_or(cell.len());
        if used_units == 0 {
            return (
                empty_glyph,
                TokenBudgetSegment::Empty,
                TokenBudgetSegment::Empty,
            );
        }

        let foreground = dominant_used_segment(&cell[..used_units]);
        return (
            partial_block(used_units),
            foreground,
            TokenBudgetSegment::Empty,
        );
    }

    if cell.contains(&TokenBudgetSegment::Output) {
        let input_units = cell
            .iter()
            .take_while(|segment| **segment != TokenBudgetSegment::Output)
            .count();
        return (
            partial_block(input_units),
            TokenBudgetSegment::Input,
            TokenBudgetSegment::Output,
        );
    }

    let cache_units = cell
        .iter()
        .take_while(|segment| **segment == TokenBudgetSegment::Cache)
        .count();
    (
        partial_block(cache_units),
        TokenBudgetSegment::Cache,
        TokenBudgetSegment::Input,
    )
}

fn dominant_used_segment(cell: &[TokenBudgetSegment]) -> TokenBudgetSegment {
    [
        TokenBudgetSegment::Output,
        TokenBudgetSegment::Input,
        TokenBudgetSegment::Cache,
    ]
    .into_iter()
    .max_by_key(|segment| {
        let count = cell
            .iter()
            .filter(|candidate| **candidate == *segment)
            .count();
        let priority = match segment {
            TokenBudgetSegment::Output => 3,
            TokenBudgetSegment::Input => 2,
            TokenBudgetSegment::Cache => 1,
            TokenBudgetSegment::Empty => 0,
        };
        (count, priority)
    })
    .unwrap_or(TokenBudgetSegment::Input)
}

fn partial_block(units: usize) -> char {
    match units.clamp(1, 7) {
        1 => '▏',
        2 => '▎',
        3 => '▍',
        4 => '▌',
        5 => '▋',
        6 => '▊',
        _ => '▉',
    }
}

fn token_budget_bar_cell_style(
    foreground: TokenBudgetSegment,
    background: TokenBudgetSegment,
    theme: Theme,
) -> Style {
    Style::default()
        .fg(token_budget_segment_color(foreground, theme))
        .bg(token_budget_segment_color(background, theme))
}

fn token_budget_segment_color(segment: TokenBudgetSegment, theme: Theme) -> Color {
    match segment {
        TokenBudgetSegment::Cache => theme.approval,
        TokenBudgetSegment::Input => theme.accent,
        TokenBudgetSegment::Output => theme.assistant,
        TokenBudgetSegment::Empty => theme.element_bg,
    }
}

fn format_compact_count(value: u64) -> String {
    const K: f64 = 1_000.0;
    const M: f64 = 1_000_000.0;

    if value >= 1_000_000 {
        format!("{:.1}M", value as f64 / M)
    } else if value >= 1_000 {
        format!("{:.1}K", value as f64 / K)
    } else {
        value.to_string()
    }
}

/// 压缩中指示条动画：开火车式往返扫描。
///
/// 只使用现有分块字形（█▉▊▋▌▍▎▏）与背景空单元，不引入新字符。
/// 四阶段循环：从左到右逐渐填满 → 从左到右逐渐清空 →
/// 从右到左逐渐填满 → 从右到左逐渐清空，类似火车往返开动。
fn compaction_indicator_spans(frame: usize, theme: Theme) -> Vec<Span<'static>> {
    const BAR_WIDTH: usize = 10;
    const UNITS_PER_CELL: usize = 8;
    const UNITS_PER_FRAME: usize = 2;
    const TOTAL_UNITS: usize = BAR_WIDTH * UNITS_PER_CELL;
    const PHASE_FRAMES: usize = TOTAL_UNITS / UNITS_PER_FRAME;

    // 阶段：0 = fill L→R，1 = empty L→R，2 = fill R→L，3 = empty R→L。
    let phase = (frame / PHASE_FRAMES) % 4;
    let progress = frame % PHASE_FRAMES;
    let swept_units = (progress + 1) * UNITS_PER_FRAME;
    let (active_start, active_end) = match phase {
        0 => (0, swept_units),
        1 => (swept_units, TOTAL_UNITS),
        2 => (TOTAL_UNITS - swept_units, TOTAL_UNITS),
        _ => (0, TOTAL_UNITS - swept_units),
    };
    let dimmed = phase.is_multiple_of(2);

    (0..BAR_WIDTH)
        .map(|index| {
            let (level, reverse) = compaction_cell(index, UNITS_PER_CELL, active_start, active_end);
            Span::styled(
                block_glyph(level).to_string(),
                compaction_cell_style(theme, level, reverse, dimmed),
            )
        })
        .collect()
}

/// 将整条 bar 的连续活动区间投影到单格。
///
/// 正向部分格使用左对齐分块字形；活动区间落在格子右侧时，通过反色绘制成
/// 右对齐亮块。边界每帧固定移动 2/8 格，左右方向保持完全对称。
fn compaction_cell(
    index: usize,
    units_per_cell: usize,
    active_start: usize,
    active_end: usize,
) -> (usize, bool) {
    let cell_start = index * units_per_cell;
    let cell_end = cell_start + units_per_cell;
    let overlap_start = active_start.max(cell_start);
    let overlap_end = active_end.min(cell_end);
    let active_units = overlap_end.saturating_sub(overlap_start);

    if active_units == 0 {
        (0, false)
    } else if active_units == units_per_cell {
        (units_per_cell, false)
    } else if overlap_start == cell_start {
        (active_units, false)
    } else {
        // 反色字形覆盖左侧非活动区，背景色露出右侧活动区。
        (units_per_cell - active_units, true)
    }
}

/// 0 = 空单元（背景），1..=8 对应 ▏▎▍▌▋▊▉█。
fn block_glyph(level: usize) -> char {
    match level {
        0 => ' ',
        1 => '▏',
        2 => '▎',
        3 => '▍',
        4 => '▌',
        5 => '▋',
        6 => '▊',
        7 => '▉',
        _ => '█',
    }
}

/// 压缩动画统一使用 accent 单色，与正常多段彩条形成区分。
/// 填充阶段使用明确计算出的暗色，避免终端 `DIM` 对反色背景造成闪烁。
fn compaction_cell_style(theme: Theme, level: usize, reverse: bool, dimmed: bool) -> Style {
    let accent = if dimmed {
        dimmed_compaction_color(theme)
    } else {
        theme.accent
    };
    if reverse {
        Style::default().fg(theme.on_accent).bg(accent)
    } else if level == 0 {
        Style::default().fg(theme.element_bg).bg(theme.root_bg)
    } else {
        Style::default().fg(accent).bg(theme.root_bg)
    }
}

fn dimmed_compaction_color(theme: Theme) -> Color {
    match (theme.accent, theme.root_bg) {
        (Color::Rgb(red, green, blue), Color::Rgb(bg_red, bg_green, bg_blue)) => Color::Rgb(
            ((red as u16 * 2 + bg_red as u16) / 3) as u8,
            ((green as u16 * 2 + bg_green as u16) / 3) as u8,
            ((blue as u16 * 2 + bg_blue as u16) / 3) as u8,
        ),
        _ => theme.dim_text,
    }
}

/// Center-outward ↔ inward 6-level ripple animation driven solely by the
/// existing spinner frame index without extra runtime state or timers.
fn ripple_cells(frame: usize, theme: Theme) -> Vec<(char, Color)> {
    const WIDTH: usize = 7;
    const CENTER: usize = 3;
    const HALF: usize = 4;
    const OUT_FRAMES: usize = HALF * 2;
    const HOLD_END: usize = 9;
    const IN_FRAMES: usize = (HALF - 1) * 2;
    const HOLD_START: usize = 30;
    const TRAIL: usize = 6;

    let cycle = OUT_FRAMES + HOLD_END + IN_FRAMES + HOLD_START;
    let position = frame % cycle;
    let out_end = OUT_FRAMES;
    let hold_end = out_end + HOLD_END;
    let in_end = hold_end + IN_FRAMES;

    let (head_pos, outward, hold_progress) = if position < out_end {
        (position, true, 0usize)
    } else if position < hold_end {
        (out_end - 1, true, position - out_end)
    } else if position < in_end {
        (in_end - 1 - position, false, 0usize)
    } else {
        (0, false, position - in_end)
    };

    let head_color = theme.accent;
    let background = theme.canvas();
    let gradient = [
        blend_toward_background(head_color, background, 0.00),
        blend_toward_background(head_color, background, 0.20),
        blend_toward_background(head_color, background, 0.40),
        blend_toward_background(head_color, background, 0.55),
        blend_toward_background(head_color, background, 0.70),
        blend_toward_background(head_color, background, 0.82),
    ];
    let trail_color = blend_toward_background(head_color, background, 0.88);

    (0..WIDTH)
        .map(|index| {
            let r_pos = index.abs_diff(CENTER) * 2;
            let distance = if outward {
                if r_pos <= head_pos {
                    head_pos - r_pos
                } else {
                    TRAIL
                }
            } else if r_pos >= head_pos {
                r_pos - head_pos
            } else {
                TRAIL
            };
            let distance = distance.saturating_add(hold_progress);
            let active = distance < TRAIL;
            let glyph = if active { '■' } else { '⬝' };
            let color = if active {
                gradient[distance.min(gradient.len() - 1)]
            } else {
                trail_color
            };
            (glyph, color)
        })
        .collect()
}

fn scanner_cells(frame: usize, theme: Theme) -> Vec<(char, Color)> {
    const WIDTH: usize = 8;
    const HOLD_END: usize = 9;
    const HOLD_START: usize = 30;
    const TRAIL: usize = 6;

    let cycle = WIDTH + HOLD_END + (WIDTH - 1) + HOLD_START;
    let position = frame % cycle;
    let forward_end = WIDTH;
    let hold_end = forward_end + HOLD_END;
    let reverse_end = hold_end + WIDTH - 1;

    let (head, forward, hold_progress) = if position < forward_end {
        (position, true, 0usize)
    } else if position < hold_end {
        (WIDTH - 1, true, position - forward_end)
    } else if position < reverse_end {
        (WIDTH - 2 - (position - hold_end), false, 0usize)
    } else {
        (0, false, position - reverse_end)
    };

    let head_color = phase_style(AppPhase::Idle, theme).fg.unwrap_or(theme.user);
    let background = theme.canvas();
    let gradient = [
        blend_toward_background(head_color, background, 0.00),
        blend_toward_background(head_color, background, 0.20),
        blend_toward_background(head_color, background, 0.40),
        blend_toward_background(head_color, background, 0.55),
        blend_toward_background(head_color, background, 0.70),
        blend_toward_background(head_color, background, 0.82),
    ];
    let trail_color = blend_toward_background(head_color, background, 0.88);

    (0..WIDTH)
        .map(|index| {
            let distance = if forward {
                if index <= head { head - index } else { TRAIL }
            } else if index >= head {
                index - head
            } else {
                TRAIL
            };
            let distance = distance.saturating_add(hold_progress);
            let active = distance < TRAIL;
            let glyph = if active { '■' } else { '⬝' };
            let color = if active {
                gradient[distance.min(gradient.len() - 1)]
            } else {
                trail_color
            };
            (glyph, color)
        })
        .collect()
}

fn blend_toward_background(color: Color, background: Color, amount: f64) -> Color {
    match (color, background) {
        (Color::Rgb(red, green, blue), Color::Rgb(bg_red, bg_green, bg_blue)) => {
            let mix = |value: u8, bg_value: u8| {
                (value as f64 * (1.0 - amount) + bg_value as f64 * amount).round() as u8
            };
            Color::Rgb(mix(red, bg_red), mix(green, bg_green), mix(blue, bg_blue))
        }
        _ => color,
    }
}

fn footer_value_style(theme: Theme) -> Style {
    Style::default().fg(theme.text).bg(theme.root_bg)
}

fn footer_muted_style(theme: Theme) -> Style {
    Style::default().fg(theme.muted_text).bg(theme.root_bg)
}

fn footer_dim_style(theme: Theme) -> Style {
    Style::default()
        .fg(theme.dim_text)
        .bg(theme.root_bg)
        .add_modifier(Modifier::DIM)
}

fn token_budget_input_text_style(theme: Theme) -> Style {
    Style::default().fg(theme.accent).bg(theme.root_bg)
}

fn token_budget_cache_text_style(theme: Theme) -> Style {
    Style::default().fg(theme.approval).bg(theme.root_bg)
}

fn token_budget_output_text_style(theme: Theme) -> Style {
    Style::default().fg(theme.assistant).bg(theme.root_bg)
}

fn phase_style(phase: AppPhase, theme: Theme) -> Style {
    match phase {
        AppPhase::Idle | AppPhase::Editing | AppPhase::Completed => {
            Style::default().fg(theme.user).bg(theme.root_bg)
        }
        AppPhase::Running => Style::default().fg(theme.assistant).bg(theme.root_bg),
        AppPhase::WaitingForPermission => Style::default().fg(theme.approval).bg(theme.root_bg),
        AppPhase::Error => footer_muted_style(theme),
        AppPhase::Quitting => footer_muted_style(theme),
    }
}

fn footer_status_spans(view: &FooterView<'_>, theme: Theme) -> Vec<Span<'static>> {
    let phase = view.phase;
    match phase {
        AppPhase::Running => scanner_frame_spans(view.animation_frame, theme),
        AppPhase::Idle | AppPhase::Editing | AppPhase::Completed => {
            vec![Span::styled("◆", phase_style(phase, theme))]
        }
        AppPhase::WaitingForPermission => vec![Span::styled("▲", phase_style(phase, theme))],
        AppPhase::Error => vec![Span::styled("◆", phase_style(phase, theme))],
        AppPhase::Quitting => vec![Span::styled("◇", phase_style(phase, theme))],
    }
}

fn scanner_frame_spans(frame: usize, theme: Theme) -> Vec<Span<'static>> {
    footer_spinner_cells(frame, theme)
        .into_iter()
        .map(|(glyph, color)| {
            Span::styled(
                glyph.to_string(),
                Style::default()
                    .fg(color)
                    .bg(surface::surface_bg(theme, surface::SurfaceKind::Root)),
            )
        })
        .collect()
}

#[cfg(test)]
#[path = "../../../../tests/internal/frontend/tui/components/footer/footer_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "../../../../tests/internal/frontend/tui/components/footer/historian_footer_tests.rs"]
mod historian_footer_tests;
