use std::collections::HashMap;

use ratatui::{
    Frame,
    layout::{Alignment, Margin, Rect},
    style::{Color, Style},
    text::{Line, Span},
    widgets::{Block, Clear, Paragraph, Wrap},
};

use super::{
    composer::mix_color, picker, semantic_spans::truncate_display_width, sidebar::compact_count,
};
use crate::frontend::tui::{
    measure::display_width,
    state::{SessionPickerScope, TuiState},
    theme::Theme,
};
use crate::observability::usage::{REPORT_WEEKS, UsageReport, UsageStats};

const PANEL_MAX_WIDTH: u16 = 116;
const PANEL_MAX_HEIGHT: u16 = 34;
const HEATMAP_LEVELS: [u8; 4] = [40, 60, 80, 100];
const DAILY_SLOT: i64 = 3;
const SUMMARY_GAP: usize = 3;
const DAILY_BAR_ROWS: u16 = 3;
const EIGHTHS: [char; 9] = [' ', '▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
const RANKED_MAX_ROWS: u16 = 8;

pub fn render_usage_stats(frame: &mut Frame<'_>, state: &TuiState, area: Rect, theme: Theme) {
    let Some(dialog) = state.dialog() else {
        return;
    };
    let Some(view) = dialog.usage_stats.as_deref() else {
        return;
    };
    let (stats, scope) = match (dialog.session_scope, &view.workspace) {
        (SessionPickerScope::Workspace, Some(stats)) => (stats, SessionPickerScope::Workspace),
        _ => (&view.all, SessionPickerScope::All),
    };

    let panel = panel_area(area);
    frame.render_widget(Clear, panel);
    frame.render_widget(Block::default().style(theme.elevated_style()), panel);
    let inner = panel.inner(if theme.frame_style.is_framed() {
        Margin::new(2, 1)
    } else {
        Margin::new(3, 2)
    });
    if inner.is_empty() {
        picker::render_three_sided_frame(frame, panel, theme);
        return;
    }

    let row = |y: u16| Rect::new(inner.x, y, inner.width, 1);
    let footer_y = inner.bottom().saturating_sub(1);
    picker::render_header(frame, row(inner.y), theme, &dialog.title);
    let scope_label = format!(
        "{}{}{}",
        state.t(match scope {
            SessionPickerScope::All => "ui.session_scope_all",
            SessionPickerScope::Workspace => "ui.session_scope_this",
        }),
        theme.separator_style.inline(),
        state.t("usage.range_year")
    );
    frame.render_widget(
        Paragraph::new(scope_label)
            .alignment(Alignment::Right)
            .style(picker::muted_style(theme)),
        row(inner.y),
    );

    let mut y = inner.y.saturating_add(2);
    if stats.total.requests == 0 && stats.turns == 0 {
        if y < footer_y {
            frame.render_widget(
                Paragraph::new(state.t("usage.empty")).style(picker::muted_style(theme)),
                row(y),
            );
        }
    } else {
        for line in summary_lines(state, stats, theme, inner.width) {
            let paragraph = Paragraph::new(line)
                .style(theme.elevated_style())
                .wrap(Wrap { trim: true });
            let rows = (paragraph.line_count(inner.width) as u16).min(footer_y.saturating_sub(y));
            frame.render_widget(paragraph, Rect::new(inner.x, y, inner.width, rows));
            y += rows;
        }
        y += 1;
        let heatmap_rows = 9;
        if y + heatmap_rows <= footer_y {
            render_heatmap(
                frame,
                Rect::new(inner.x, y, inner.width, heatmap_rows),
                state,
                stats,
                view.today,
                theme,
            );
            y += heatmap_rows + 1;
        }
        let daily_rows = DAILY_BAR_ROWS + 1;
        // Rankings below keep at least their title and two rows.
        if y + daily_rows + 4 < footer_y {
            let (label_width, weeks) = heatmap_columns(state, inner.width);
            render_daily_bars(
                frame,
                Rect::new(
                    inner.x + label_width,
                    y,
                    (weeks * 2).saturating_sub(1) as u16,
                    daily_rows,
                ),
                state,
                stats,
                view.today,
                theme,
            );
            y += daily_rows + 1;
        }
        if y + 1 < footer_y {
            let height = footer_y.saturating_sub(y + 1).min(RANKED_MAX_ROWS + 1);
            render_rankings(
                frame,
                Rect::new(inner.x, y, inner.width, height),
                state,
                stats,
                theme,
            );
        }
    }

    if footer_y > inner.y {
        render_footer(frame, row(footer_y), state, scope, view, theme);
    }
    picker::render_three_sided_frame(frame, panel, theme);
}

/// Wider and taller than a picker so a full year of spaced heatmap squares fits.
fn panel_area(area: Rect) -> Rect {
    let width = area.width.saturating_sub(2).clamp(1, PANEL_MAX_WIDTH);
    let height = area.height.saturating_sub(2).clamp(1, PANEL_MAX_HEIGHT);
    Rect::new(
        area.x + area.width.saturating_sub(width) / 2,
        area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    )
}

/// Two rows of four columns. Labels pad to their column and values align
/// right, so both rows line up; the streak trails the second row when it fits
/// and takes its own line otherwise.
fn summary_lines(
    state: &TuiState,
    stats: &UsageStats,
    theme: Theme,
    width: u16,
) -> Vec<Line<'static>> {
    let total = &stats.total;
    let rows = [
        [
            ("usage.tokens", compact_count(total.total_tokens())),
            ("usage.input", compact_count(total.input_tokens)),
            ("usage.cached", compact_count(total.cached_input_tokens)),
            ("usage.output", compact_count(total.output_tokens)),
        ],
        [
            ("usage.requests", grouped(total.requests)),
            ("usage.turns", grouped(stats.turns)),
            ("usage.sessions", grouped(stats.sessions)),
            ("usage.active_days", grouped(stats.active_days)),
        ],
    ]
    .map(|row| row.map(|(key, value)| (state.t(key), value)));
    let column_width = |column: usize, part: fn(&(String, String)) -> &str| {
        rows.iter()
            .map(|row| display_width(part(&row[column])))
            .max()
            .unwrap_or(0)
    };
    let label_widths: [usize; 4] =
        std::array::from_fn(|column| column_width(column, |cell| &cell.0));
    let value_widths: [usize; 4] =
        std::array::from_fn(|column| column_width(column, |cell| &cell.1));
    let gap = " ".repeat(SUMMARY_GAP);

    let mut lines = rows
        .iter()
        .map(|row| {
            let mut spans = Vec::new();
            for (column, (label, value)) in row.iter().enumerate() {
                if column > 0 {
                    spans.push(Span::styled(gap.clone(), picker::muted_style(theme)));
                }
                let label_padding = label_widths[column] - display_width(label) + 1;
                let value_padding = value_widths[column] - display_width(value);
                spans.push(Span::styled(
                    format!("{label}{}", " ".repeat(label_padding + value_padding)),
                    picker::muted_style(theme),
                ));
                spans.push(Span::styled(value.clone(), picker::item_style(theme)));
            }
            spans
        })
        .collect::<Vec<_>>();

    let row_width = label_widths.iter().sum::<usize>()
        + value_widths.iter().sum::<usize>()
        + label_widths.len()
        + SUMMARY_GAP * (label_widths.len() - 1);
    let streak = state.t_fmt(
        "usage.streak",
        &[
            ("current", &stats.current_streak_days.to_string()),
            ("longest", &stats.longest_streak_days.to_string()),
        ],
    );
    if row_width + SUMMARY_GAP + display_width(&streak) <= usize::from(width) {
        lines[1].push(Span::styled(gap, picker::muted_style(theme)));
        lines[1].push(Span::styled(streak, picker::muted_style(theme)));
    } else {
        lines.push(vec![Span::styled(streak, picker::muted_style(theme))]);
    }
    lines.into_iter().map(Line::from).collect()
}

/// Weekday label width and week count; the daily bars align to the same grid.
fn heatmap_columns(state: &TuiState, width: u16) -> (u16, usize) {
    let label_width = state
        .t("usage.weekdays")
        .split(',')
        .map(display_width)
        .max()
        .unwrap_or(0) as u16
        + 1;
    let weeks = usize::from(width.saturating_sub(label_width))
        .div_ceil(2)
        .min(REPORT_WEEKS as usize);
    (label_width, weeks)
}

/// Each day is one `▀`, roughly square in a terminal cell. The empty lower
/// half and a blank column between weeks keep the squares apart. Weeks start
/// on Monday.
fn render_heatmap(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &TuiState,
    stats: &UsageStats,
    today: i64,
    theme: Theme,
) {
    let weekdays = state.t("usage.weekdays");
    let weekdays = weekdays.split(',').collect::<Vec<_>>();
    let (label_width, weeks) = heatmap_columns(state, area.width);
    if weeks == 0 {
        return;
    }
    let grid_x = area.x + label_width;
    let grid_width = weeks * 2 - 1;
    let label_room = usize::from(area.width.saturating_sub(label_width));
    let last_monday = today - (today + 3).rem_euclid(7);
    let first_monday = last_monday - 7 * (weeks as i64 - 1);
    let tokens: HashMap<i64, u64> = stats
        .days
        .iter()
        .filter(|daily| daily.day >= first_monday)
        .map(|daily| (daily.day, daily.usage.total_tokens()))
        .collect();
    let max = tokens.values().copied().max().unwrap_or(0);
    let colors = heat_colors(theme);
    let color = |day: i64| -> Option<Color> {
        (day <= today).then(|| colors[heat_level(tokens.get(&day).copied().unwrap_or(0), max)])
    };

    let months = state.t("usage.months");
    let months = months.split(',').collect::<Vec<_>>();
    let mut labels = Vec::new();
    let mut next_free = 0;
    let mut previous_month = None;
    for week in 0..weeks {
        let (_, month, day) = civil_date(first_monday + 7 * week as i64);
        let starts_month = previous_month.is_some_and(|previous| previous != month) || day <= 7;
        previous_month = Some(month);
        let Some(label) = months.get(month as usize - 1) else {
            continue;
        };
        let column = week * 2;
        if starts_month && column >= next_free && column + display_width(label) <= label_room {
            labels.push(Span::styled(
                " ".repeat(column - labels_width(&labels)),
                picker::muted_style(theme),
            ));
            labels.push(Span::styled(
                (*label).to_string(),
                picker::muted_style(theme),
            ));
            next_free = column + display_width(label) + 1;
        }
    }
    frame.render_widget(
        Paragraph::new(Line::from(labels)).style(theme.elevated_style()),
        Rect::new(grid_x, area.y, label_room as u16, 1),
    );

    for weekday in [0, 2, 4] {
        if let Some(label) = weekdays.get(weekday) {
            frame.render_widget(
                Paragraph::new(*label).style(picker::muted_style(theme)),
                Rect::new(area.x, area.y + 1 + weekday as u16, label_width, 1),
            );
        }
    }
    let buffer = frame.buffer_mut();
    for weekday in 0..7u16 {
        for week in 0..weeks {
            let Some(color) = color(first_monday + 7 * week as i64 + i64::from(weekday)) else {
                continue;
            };
            if let Some(cell) = buffer.cell_mut((grid_x + week as u16 * 2, area.y + 1 + weekday)) {
                cell.set_char('▀')
                    .set_style(Style::default().fg(color).bg(theme.elevated_bg));
            }
        }
    }

    let mut legend = vec![Span::styled(
        format!("{} ", state.t("usage.less")),
        picker::muted_style(theme),
    )];
    for color in colors {
        legend.push(Span::styled(
            "▀ ",
            Style::default().fg(color).bg(theme.elevated_bg),
        ));
    }
    legend.push(Span::styled(
        state.t("usage.more"),
        picker::muted_style(theme),
    ));
    let legend_width = (labels_width(&legend)).min(grid_width) as u16;
    let legend_x = grid_x + grid_width as u16 - legend_width;
    let legend_y = area.y + 8;
    frame.render_widget(
        Paragraph::new(Line::from(legend)).style(theme.elevated_style()),
        Rect::new(legend_x, legend_y, legend_width, 1),
    );
    let missing = [
        ("usage.unreported", stats.total.unreported_requests),
        (
            "usage.unknown_cache",
            stats.total.unknown_cache_input_tokens,
        ),
    ]
    .into_iter()
    .filter(|(_, count)| *count > 0)
    .map(|(key, count)| state.t_fmt(key, &[("count", &grouped(count))]))
    .collect::<Vec<_>>();
    if !missing.is_empty() {
        frame.render_widget(
            Paragraph::new(missing.join(" · ")).style(picker::muted_style(theme)),
            Rect::new(grid_x, legend_y, legend_x.saturating_sub(grid_x + 1), 1),
        );
    }
}

/// Empty days sit just above the panel so the active days carry the contrast.
fn heat_colors(theme: Theme) -> [Color; 5] {
    let mut colors = [mix_color(theme.elevated_bg, theme.border, 50); 5];
    for (color, percent) in colors[1..].iter_mut().zip(HEATMAP_LEVELS) {
        *color = mix_color(theme.border, theme.accent, percent);
    }
    colors
}

/// Bars two columns wide with a one-column gap, as many days as the heatmap
/// grid width holds. Heights use eighth blocks and days without usage keep a
/// dim baseline.
fn render_daily_bars(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &TuiState,
    stats: &UsageStats,
    today: i64,
    theme: Theme,
) {
    let days = (i64::from(area.width) + 1).div_euclid(DAILY_SLOT);
    if days == 0 {
        return;
    }
    let first = today - (days - 1);
    let tokens: HashMap<i64, u64> = stats
        .days
        .iter()
        .filter(|daily| daily.day >= first)
        .map(|daily| (daily.day, daily.usage.total_tokens()))
        .collect();
    let max = tokens.values().copied().max().unwrap_or(0).max(1);
    let levels = u64::from(DAILY_BAR_ROWS) * 8;
    let bar_style = Style::default().fg(theme.accent).bg(theme.elevated_bg);
    let baseline_style = Style::default().fg(theme.border).bg(theme.elevated_bg);
    let buffer = frame.buffer_mut();
    for index in 0..days {
        let value = tokens.get(&(first + index)).copied().unwrap_or(0);
        let height = (value * levels).div_ceil(max);
        let x = area.x + (index * DAILY_SLOT) as u16;
        for row in 0..DAILY_BAR_ROWS {
            let fill = height.saturating_sub(u64::from(row) * 8).min(8) as usize;
            let (symbol, style) = if value == 0 && row == 0 {
                (EIGHTHS[1], baseline_style)
            } else {
                (EIGHTHS[fill], bar_style)
            };
            for column in 0..DAILY_SLOT as u16 - 1 {
                if let Some(cell) = buffer.cell_mut((x + column, area.y + DAILY_BAR_ROWS - 1 - row))
                {
                    cell.set_char(symbol).set_style(style);
                }
            }
        }
    }

    let width = (days * DAILY_SLOT - 1) as usize;
    let start = short_date(state, first);
    let end = short_date(state, today);
    let title = state.t_fmt("usage.daily", &[("days", &days.to_string())]);
    let fixed = display_width(&start) + display_width(&end);
    let label = if fixed + display_width(&title) + 2 <= width {
        let gap = width - fixed - display_width(&title);
        format!(
            "{start}{}{title}{}{end}",
            " ".repeat(gap / 2),
            " ".repeat(gap - gap / 2)
        )
    } else {
        format!("{start}{}{end}", " ".repeat(width.saturating_sub(fixed)))
    };
    frame.render_widget(
        Paragraph::new(label).style(picker::muted_style(theme)),
        Rect::new(area.x, area.y + DAILY_BAR_ROWS, width as u16, 1),
    );
}

fn short_date(state: &TuiState, day: i64) -> String {
    let (_, month, day) = civil_date(day);
    let months = state.t("usage.months");
    let month = months
        .split(',')
        .nth(month as usize - 1)
        .unwrap_or_default();
    state.t_fmt("usage.date", &[("month", month), ("day", &day.to_string())])
}

fn grouped(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

fn labels_width(spans: &[Span<'_>]) -> usize {
    spans
        .iter()
        .map(|span| display_width(span.content.as_ref()))
        .sum()
}

/// Square-root scaling keeps a few heavy days from flattening the rest.
fn heat_level(value: u64, max: u64) -> usize {
    if value == 0 || max == 0 {
        return 0;
    }
    let ratio = (value as f64 / max as f64).sqrt();
    ((ratio * HEATMAP_LEVELS.len() as f64).ceil() as usize).clamp(1, HEATMAP_LEVELS.len())
}

struct RankedRow {
    name: String,
    value: u64,
    failed: u64,
}

fn render_rankings(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &TuiState,
    stats: &UsageStats,
    theme: Theme,
) {
    let models = stats
        .models
        .iter()
        .map(|model| RankedRow {
            name: model.model.clone(),
            value: model.usage.total_tokens(),
            failed: 0,
        })
        .collect::<Vec<_>>();
    let tools = stats
        .tools
        .iter()
        .map(|tool| RankedRow {
            name: tool.name.clone(),
            value: tool.calls,
            failed: tool.failed,
        })
        .collect::<Vec<_>>();
    let gap = 3;
    let column = area.width.saturating_sub(gap) / 2;
    render_ranked_column(
        frame,
        Rect::new(area.x, area.y, column, area.height),
        &state.t("usage.models"),
        &models,
        theme,
    );
    render_ranked_column(
        frame,
        Rect::new(area.x + column + gap, area.y, column, area.height),
        &state.t("usage.tools"),
        &tools,
        theme,
    );
}

fn render_ranked_column(
    frame: &mut Frame<'_>,
    area: Rect,
    title: &str,
    rows: &[RankedRow],
    theme: Theme,
) {
    if area.is_empty() {
        return;
    }
    frame.render_widget(
        Paragraph::new(title.to_string()).style(picker::muted_style(theme)),
        Rect::new(area.x, area.y, area.width, 1),
    );
    let width = usize::from(area.width);
    let name_width = (width * 2 / 5).min(24);
    let value_width = 7;
    let bar_width = width.saturating_sub(name_width + value_width + 2);
    let max = rows.iter().map(|row| row.value).max().unwrap_or(0).max(1);
    for (index, row) in rows
        .iter()
        .take(usize::from(area.height.saturating_sub(1)))
        .enumerate()
    {
        let filled = (row.value as usize * bar_width).div_ceil(max as usize);
        let failed = (row.failed as usize * bar_width)
            .div_ceil(max as usize)
            .min(filled);
        let line = Line::from(vec![
            Span::styled(fit_width(&row.name, name_width), picker::item_style(theme)),
            Span::styled(" ", picker::muted_style(theme)),
            Span::styled(
                "▆".repeat(filled - failed),
                Style::default().fg(theme.accent).bg(theme.elevated_bg),
            ),
            Span::styled(
                "▆".repeat(failed),
                Style::default().fg(theme.error).bg(theme.elevated_bg),
            ),
            Span::styled(
                "▁".repeat(bar_width - filled),
                Style::default().fg(theme.border).bg(theme.elevated_bg),
            ),
            Span::styled(" ", picker::muted_style(theme)),
            Span::styled(
                format!("{:>value_width$}", compact_count(row.value)),
                picker::muted_style(theme),
            ),
        ]);
        frame.render_widget(
            Paragraph::new(line).style(theme.elevated_style()),
            Rect::new(area.x, area.y + 1 + index as u16, area.width, 1),
        );
    }
}

fn fit_width(text: &str, width: usize) -> String {
    let fitted = truncate_display_width(text, width);
    let padding = width.saturating_sub(display_width(&fitted));
    fitted + &" ".repeat(padding)
}

fn render_footer(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &TuiState,
    scope: SessionPickerScope,
    view: &UsageReport,
    theme: Theme,
) {
    let mut spans = Vec::new();
    if view.workspace.is_some() {
        let target = match scope {
            SessionPickerScope::All => state.t("ui.session_scope_this"),
            SessionPickerScope::Workspace => state.t("ui.session_scope_all"),
        };
        spans.push(Span::styled("←/→", picker::accent_style(theme)));
        spans.push(Span::styled(
            format!(" {target}"),
            picker::muted_style(theme),
        ));
        spans.push(Span::styled(
            theme.separator_style.wide(),
            picker::muted_style(theme),
        ));
    }
    spans.push(Span::styled("Esc", picker::accent_style(theme)));
    spans.push(Span::styled(
        format!(" {}", state.t("ui.close")),
        picker::muted_style(theme),
    ));
    frame.render_widget(
        Paragraph::new(Line::from(spans)).style(theme.elevated_style()),
        area,
    );
}

/// Proleptic Gregorian `(year, month, day)` for days since 1970-01-01.
fn civil_date(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(month <= 2), month, day)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frontend::tui::i18n::Language;
    use crate::frontend::tui::state::{DialogKind, DialogState};
    use crate::frontend::tui::theme::{FrameStyle, SeparatorStyle};
    use ratatui::{Terminal, backend::TestBackend};

    #[test]
    fn usage_stats_respects_frame_style_and_separator_style() {
        let mut state = TuiState::default();
        state.set_language(Some(Language::En));
        let mut dialog = DialogState::new(DialogKind::UsageStats, "Usage", None, Vec::new());
        dialog.usage_stats = Some(Box::new(UsageReport {
            all: UsageStats::default(),
            workspace: Some(UsageStats::default()),
            today: 20_000,
        }));
        dialog.session_scope = SessionPickerScope::All;
        state.open_dialog(dialog);

        let mut theme = Theme::wireframe();
        theme.frame_style = FrameStyle::Rounded;
        theme.separator_style = SeparatorStyle::Space;

        let area = Rect::new(0, 0, 100, 28);
        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).expect("term");
        terminal
            .draw(|frame| render_usage_stats(frame, &state, area, theme))
            .expect("draw");
        let buffer = terminal.backend().buffer();
        let panel = panel_area(area);
        assert_eq!(buffer[(panel.x, panel.y)].symbol(), "╭");
        assert_eq!(buffer[(panel.right() - 1, panel.y)].symbol(), "╮");

        let rendered: String = (0..area.height)
            .map(|y| {
                (0..area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(rendered.contains("←/→"), "{rendered}");
        assert!(rendered.contains("Esc"), "{rendered}");
        assert!(
            !rendered.contains('·'),
            "SeparatorStyle::Space should remove dot separators from header and footer: {rendered}"
        );
    }
}
