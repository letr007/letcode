use ratatui::{
    Frame,
    layout::{Margin, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Clear, Paragraph, Wrap},
};

use crate::frontend::tui::{
    components::{help_reader, picker, usage_stats},
    measure::{display_width, wrapped_row_count},
    state::{DialogItem, DialogKind, DialogState, TuiState},
    theme::Theme,
};

const DIALOG_MIN_WIDTH: u16 = 36;
const DIALOG_MAX_WIDTH: u16 = 72;

pub fn render_dialog(frame: &mut Frame<'_>, state: &mut TuiState, area: Rect, theme: Theme) {
    if state.chatgpt.is_some() {
        picker::render_chatgpt(frame, state, area, theme);
        return;
    }
    if state
        .dialog()
        .is_some_and(|dialog| dialog.kind == DialogKind::Help)
    {
        help_reader::render_help_reader(frame, state, area, theme);
        return;
    }
    if state
        .dialog()
        .is_some_and(|dialog| dialog.kind == DialogKind::UsageStats)
    {
        usage_stats::render_usage_stats(frame, state, area, theme);
        return;
    }
    let Some(dialog) = state.dialog().cloned() else {
        return;
    };

    if dialog.kind == DialogKind::SessionRename {
        render_rename_dialog(frame, state, area, theme, &dialog);
        return;
    }

    if matches!(
        dialog.kind,
        DialogKind::ModelPicker
            | DialogKind::AgentPicker
            | DialogKind::ExpertModelPicker(_)
            | DialogKind::SessionPicker
            | DialogKind::ChildPicker
            | DialogKind::HistoryTree
            | DialogKind::ContextPicker
            | DialogKind::PermissionPicker
            | DialogKind::ReasoningPicker
            | DialogKind::DisplayPicker
            | DialogKind::ThemePicker
            | DialogKind::FakePicker
            | DialogKind::FastPicker
            | DialogKind::McpPicker
            | DialogKind::McpToolsPicker
            | DialogKind::SkillPicker
            | DialogKind::ConfigEditor
            | DialogKind::LanguagePicker
    ) {
        picker::render_picker(frame, state, area, theme, &dialog);
        return;
    }

    let dialog_area = centered_dialog_area(area, &dialog);
    frame.render_widget(Clear, dialog_area);
    frame.render_widget(Block::default().style(theme.elevated_style()), dialog_area);

    let inner = dialog_area.inner(Margin::new(3, 2));
    if inner.is_empty() {
        return;
    }

    let mut lines = vec![
        Line::from(Span::styled(
            dialog.title.clone(),
            dialog_title_style(theme),
        )),
        Line::default(),
    ];
    if let Some(description) = &dialog.description {
        lines.push(Line::from(Span::styled(
            description.clone(),
            muted_style(theme),
        )));
        lines.push(Line::default());
    }

    for (index, item) in dialog.items.iter().enumerate() {
        lines.push(render_item_line(item, index == dialog.selected, theme));
    }

    if !dialog.items.is_empty() {
        lines.push(Line::default());
    }

    let sep = theme.skin.separator_style.bullet();
    let footer = match &dialog.kind {
        DialogKind::SessionDeleteConfirm => Line::from(vec![
            Span::styled("Enter", accent_style(theme)),
            Span::styled(format!(" {}", state.t("ui.confirm")), muted_style(theme)),
            Span::styled(sep, muted_style(theme)),
            Span::styled("Esc", accent_style(theme)),
            Span::styled(format!(" {}", state.t("ui.cancel")), muted_style(theme)),
        ]),
        _ => Line::from(vec![
            Span::styled("↑/↓", accent_style(theme)),
            Span::styled(format!(" {}", state.t("ui.navigate")), muted_style(theme)),
            Span::styled(sep, muted_style(theme)),
            Span::styled("Enter", accent_style(theme)),
            Span::styled(format!(" {}", state.t("ui.confirm")), muted_style(theme)),
            Span::styled(sep, muted_style(theme)),
            Span::styled("Esc", accent_style(theme)),
            Span::styled(format!(" {}", state.t("ui.cancel")), muted_style(theme)),
        ]),
    };
    lines.push(footer);

    frame.render_widget(
        Paragraph::new(lines)
            .style(Style::default().bg(theme.elevated_bg).fg(theme.text))
            .wrap(Wrap { trim: false }),
        inner,
    );

    picker::render_three_sided_frame(frame, dialog_area, theme);
}

fn render_rename_dialog(
    frame: &mut Frame<'_>,
    state: &TuiState,
    area: Rect,
    theme: Theme,
    dialog: &DialogState,
) {
    let query = if dialog.query.is_empty() {
        Line::from(Span::styled(
            state.t("dialog.rename_placeholder"),
            muted_style(theme),
        ))
    } else {
        Line::from(vec![
            Span::styled(dialog.query.clone(), item_style(theme)),
            Span::styled("▌", accent_style(theme)),
        ])
    };
    render_name_dialog(frame, state, area, theme, &dialog.title, query, None);
}

pub(super) fn render_name_dialog(
    frame: &mut Frame<'_>,
    state: &TuiState,
    area: Rect,
    theme: Theme,
    title: &str,
    query: Line<'_>,
    hint: Option<Line<'_>>,
) {
    let width = 60.min(area.width.saturating_sub(2)).max(1);
    let height = (if hint.is_some() { 12 } else { 9 })
        .min(area.height.saturating_sub(2))
        .max(1);
    let dialog_area = Rect::new(
        area.x + area.width.saturating_sub(width) / 2,
        area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    );
    frame.render_widget(Clear, dialog_area);
    frame.render_widget(Block::default().style(theme.elevated_style()), dialog_area);

    let inner = dialog_area.inner(Margin::new(3, if height < 9 { 1 } else { 2 }));
    if inner.is_empty() {
        return;
    }

    let mut lines = vec![Line::styled(title.to_owned(), dialog_title_style(theme))];
    if inner.height >= 5 {
        lines.push(Line::default())
    }
    lines.push(query);
    let next = if hint.is_some() {
        "config.provider_next"
    } else {
        "ui.confirm"
    };
    if let Some(hint) = hint
        && inner.height > 5
    {
        lines.push(Line::default());
        lines.push(hint);
    }
    if inner.height >= 5 {
        lines.push(Line::default())
    }
    let footer = Line::from(vec![
        Span::styled("Enter", accent_style(theme)),
        Span::styled(format!(" {}", state.t(next)), muted_style(theme)),
        Span::styled(theme.skin.separator_style.wide(), muted_style(theme)),
        Span::styled("Esc", accent_style(theme)),
        Span::styled(format!(" {}", state.t("ui.cancel")), muted_style(theme)),
    ]);
    frame.render_widget(
        Paragraph::new(lines).wrap(Wrap { trim: false }),
        Rect::new(
            inner.x,
            inner.y,
            inner.width,
            inner.height.saturating_sub(1),
        ),
    );
    frame.render_widget(
        Paragraph::new(footer),
        Rect::new(inner.x, inner.bottom() - 1, inner.width, 1),
    );
    picker::render_three_sided_frame(frame, dialog_area, theme);
}

fn centered_dialog_area(area: Rect, dialog: &DialogState) -> Rect {
    let desired_width = dialog_width(dialog).clamp(DIALOG_MIN_WIDTH, DIALOG_MAX_WIDTH);
    let width = desired_width.min(area.width.saturating_sub(2)).max(1);
    let description_rows = if dialog.description.is_some() { 2 } else { 0 };
    let content_rows = dialog
        .items
        .iter()
        .map(|item| {
            let text = item
                .detail
                .as_ref()
                .map(|detail| format!("{} · {detail}", item.label))
                .unwrap_or_else(|| item.label.clone());
            text.lines()
                .map(|line| wrapped_row_count(line, 68).max(1))
                .sum::<usize>() as u16
        })
        .sum::<u16>();
    let footer_rows = 2;
    let height = (description_rows + content_rows + footer_rows + 6)
        .min(area.height.saturating_sub(2))
        .max(1);

    Rect::new(
        area.x + area.width.saturating_sub(width) / 2,
        area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    )
}

fn dialog_width(dialog: &DialogState) -> u16 {
    let title_width = display_width(&dialog.title);
    let description_width = dialog
        .description
        .as_ref()
        .map(|text| display_width(text))
        .unwrap_or(0);
    let item_width = dialog.items.iter().map(item_width).max().unwrap_or(0) + 6;
    title_width.max(description_width).max(item_width) as u16
}

fn item_width(item: &DialogItem) -> usize {
    display_width(&item.label)
        + item
            .detail
            .as_ref()
            .map(|detail| display_width(detail) + 3)
            .unwrap_or(0)
}

fn render_item_line(item: &DialogItem, selected: bool, theme: Theme) -> Line<'static> {
    let marker = if selected { "› " } else { "  " };
    let selected_style = theme.selection_style();
    let mut spans = vec![Span::styled(
        marker,
        if selected {
            selected_style
        } else {
            muted_style(theme)
        },
    )];

    spans.push(Span::styled(
        item.label.clone(),
        if selected {
            selected_item_style(theme)
        } else {
            item_style(theme)
        },
    ));

    if let Some(detail) = &item.detail {
        let detail_style = if selected {
            selected_style
        } else {
            muted_style(theme)
        };
        spans.push(Span::styled(
            theme.skin.separator_style.inline(),
            detail_style,
        ));
        spans.push(Span::styled(detail.clone(), detail_style));
    }

    Line::from(spans)
}

fn dialog_title_style(theme: Theme) -> Style {
    Style::default()
        .fg(theme.text)
        .bg(theme.elevated_bg)
        .add_modifier(Modifier::BOLD)
}

fn item_style(theme: Theme) -> Style {
    Style::default().fg(theme.text).bg(theme.elevated_bg)
}

fn selected_item_style(theme: Theme) -> Style {
    theme.selection_style().add_modifier(Modifier::BOLD)
}

fn muted_style(theme: Theme) -> Style {
    Style::default().fg(theme.muted_text).bg(theme.elevated_bg)
}

fn accent_style(theme: Theme) -> Style {
    Style::default()
        .fg(theme.accent)
        .bg(theme.elevated_bg)
        .add_modifier(Modifier::BOLD)
}
