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
use crate::transcript::usage_stats::UsageStats;
use crate::tui::{
    measure::display_width,
    state::{SessionPickerScope, TuiState},
    theme::Theme,
};

const HEATMAP_MAX_WEEKS: usize = 53;
const HEATMAP_LEVELS: [u8; 4] = [40, 60, 80, 100];
const RANKED_ROWS: usize = 5;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageStatsView {
    pub all: UsageStats,
    /// Absent when the TUI has no workspace.
    pub workspace: Option<UsageStats>,
    /// Local days since 1970-01-01.
    pub today: i64,
}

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

    let panel = picker::centered_picker_area(area);
    frame.render_widget(Clear, panel);
    frame.render_widget(Block::default().style(theme.elevated_style()), panel);
    let inner = panel.inner(if theme.card_frame {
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
        "{} · {}",
        state.t(match scope {
            SessionPickerScope::All => "ui.session_scope_all",
            SessionPickerScope::Workspace => "ui.session_scope_this",
        }),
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
        for line in summary_lines(state, stats, theme) {
            let paragraph = Paragraph::new(line)
                .style(theme.elevated_style())
                .wrap(Wrap { trim: true });
            let rows = (paragraph.line_count(inner.width) as u16).min(footer_y.saturating_sub(y));
            frame.render_widget(paragraph, Rect::new(inner.x, y, inner.width, rows));
            y += rows;
        }
        y += 1;
        let heatmap_rows = 6;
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
        if y + 1 < footer_y {
            let height = footer_y.saturating_sub(y + 1).min(RANKED_ROWS as u16 + 1);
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

fn summary_lines(state: &TuiState, stats: &UsageStats, theme: Theme) -> [Line<'static>; 2] {
    let pair = |label: String, value: String| {
        [
            Span::styled(format!("{label} "), picker::muted_style(theme)),
            Span::styled(value, picker::item_style(theme)),
            Span::styled("   ", picker::muted_style(theme)),
        ]
    };
    let total = &stats.total;
    let first = [
        pair(state.t("usage.tokens"), compact_count(total.total_tokens())),
        pair(state.t("usage.input"), compact_count(total.input_tokens)),
        pair(
            state.t("usage.cached"),
            compact_count(total.cached_input_tokens),
        ),
        pair(state.t("usage.output"), compact_count(total.output_tokens)),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>();
    let mut second = [
        pair(state.t("usage.requests"), total.requests.to_string()),
        pair(state.t("usage.turns"), stats.turns.to_string()),
        pair(state.t("usage.sessions"), stats.sessions.to_string()),
        pair(state.t("usage.active_days"), stats.active_days.to_string()),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>();
    second.push(Span::styled(
        state.t_fmt(
            "usage.streak",
            &[
                ("current", &stats.current_streak_days.to_string()),
                ("longest", &stats.longest_streak_days.to_string()),
            ],
        ),
        picker::muted_style(theme),
    ));
    [Line::from(first), Line::from(second)]
}

/// One text row covers two days: `▀` paints the upper day as foreground and
/// the lower day as background. Weeks start on Monday.
fn render_heatmap(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &TuiState,
    stats: &UsageStats,
    today: i64,
    theme: Theme,
) {
    let weeks = usize::from(area.width).min(HEATMAP_MAX_WEEKS);
    if weeks == 0 {
        return;
    }
    let last_monday = today - (today + 3).rem_euclid(7);
    let first_monday = last_monday - 7 * (weeks as i64 - 1);
    let tokens: HashMap<i64, u64> = stats
        .days
        .iter()
        .filter(|daily| daily.day >= first_monday)
        .map(|daily| (daily.day, daily.usage.total_tokens()))
        .collect();
    let max = tokens.values().copied().max().unwrap_or(0);
    let color = |day: i64| -> Option<Color> {
        if day > today {
            return None;
        }
        let value = tokens.get(&day).copied().unwrap_or(0);
        Some(match heat_level(value, max) {
            0 => theme.border,
            level => mix_color(theme.border, theme.accent, HEATMAP_LEVELS[level - 1]),
        })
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
        if starts_month
            && week >= next_free
            && week + display_width(label) <= usize::from(area.width)
        {
            labels.push(Span::styled(
                " ".repeat(week - labels_width(&labels)),
                picker::muted_style(theme),
            ));
            labels.push(Span::styled(
                (*label).to_string(),
                picker::muted_style(theme),
            ));
            next_free = week + display_width(label) + 1;
        }
    }
    frame.render_widget(
        Paragraph::new(Line::from(labels)).style(theme.elevated_style()),
        Rect::new(area.x, area.y, area.width, 1),
    );

    let buffer = frame.buffer_mut();
    for pair in 0..4u16 {
        let y = area.y + 1 + pair;
        for week in 0..weeks {
            let monday = first_monday + 7 * week as i64;
            let upper = color(monday + i64::from(pair) * 2);
            let lower = (pair < 3)
                .then(|| color(monday + i64::from(pair) * 2 + 1))
                .flatten();
            let style = Style::default()
                .fg(upper.unwrap_or(theme.elevated_bg))
                .bg(lower.unwrap_or(theme.elevated_bg));
            if let Some(cell) = buffer.cell_mut((area.x + week as u16, y)) {
                cell.set_char(if upper.is_some() { '▀' } else { ' ' })
                    .set_style(style);
            }
        }
    }

    let mut legend = vec![Span::styled(
        format!("{} ", state.t("usage.less")),
        picker::muted_style(theme),
    )];
    legend.push(Span::styled(
        "█",
        Style::default().fg(theme.border).bg(theme.elevated_bg),
    ));
    for percent in HEATMAP_LEVELS {
        legend.push(Span::styled(
            "█",
            Style::default()
                .fg(mix_color(theme.border, theme.accent, percent))
                .bg(theme.elevated_bg),
        ));
    }
    legend.push(Span::styled(
        format!(" {}", state.t("usage.more")),
        picker::muted_style(theme),
    ));
    let legend_area = Rect::new(area.x, area.y + 5, weeks as u16, 1);
    frame.render_widget(
        Paragraph::new(Line::from(legend))
            .alignment(Alignment::Right)
            .style(theme.elevated_style()),
        legend_area,
    );
    if stats.total.unreported_requests > 0 {
        frame.render_widget(
            Paragraph::new(state.t_fmt(
                "usage.unreported",
                &[("count", &stats.total.unreported_requests.to_string())],
            ))
            .style(picker::muted_style(theme)),
            legend_area,
        );
    }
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
                "█".repeat(filled - failed),
                Style::default().fg(theme.accent).bg(theme.elevated_bg),
            ),
            Span::styled(
                "█".repeat(failed),
                Style::default().fg(theme.error).bg(theme.elevated_bg),
            ),
            Span::styled(
                " ".repeat(bar_width - filled + 1),
                picker::muted_style(theme),
            ),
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
    view: &UsageStatsView,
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
        spans.push(Span::styled("  ·  ", picker::muted_style(theme)));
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
