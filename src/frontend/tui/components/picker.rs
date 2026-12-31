use crate::frontend::tui::Paint;
use ratatui::{
    layout::{Constraint, Direction, Layout, Margin, Rect},
    style::{Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, Paragraph, Wrap},
};
use unicode_segmentation::UnicodeSegmentation;

use crate::frontend::tui::{
    components::tool_card::truncate_display_width,
    i18n::Translator,
    measure::{display_width, wrap_text_to_width},
    state::{
        ConfigEditState, ConfigFieldRef, ConfigTab, DialogItem, DialogKind, DialogState,
        SessionPickerScope, TuiState,
    },
    theme::Theme,
    timeline::ContextOpenDetailView,
};

const PICKER_MIN_WIDTH: u16 = 64;
const PICKER_MAX_WIDTH: u16 = 96;
mod config;
#[cfg(test)]
use config::render_config_footer;
use config::{render_config_editor, render_config_row};
const PICKER_MIN_HEIGHT: u16 = 18;
const PICKER_MAX_HEIGHT: u16 = 28;
// Right-aligned details (session timestamps, status labels) never squeeze the row's
// label below this width; longer details are truncated instead.
const MIN_LEFT_LABEL_WIDTH: u16 = 18;
// Expert rows wrap their model list onto continuation rows instead of truncating it.
const AGENT_MODEL_INDENT: u16 = 4;
const MODEL_SEPARATOR: &str = " · ";

pub(in crate::frontend::tui) fn render_chatgpt(
    frame: &mut Paint<'_>,
    state: &mut TuiState,
    area: Rect,
    theme: Theme,
) {
    let translator = state.translator();
    let Some(view) = &mut state.chatgpt else {
        return;
    };
    if let Some(link) = &mut view.login_link {
        link.copy_targets.clear();
    }
    let panel = centered_picker_area(area);
    frame.clear(panel);
    frame.render_widget(Block::default().style(theme.elevated_style()), panel);
    render_three_sided_frame(frame, panel, theme);
    let inner = panel.inner(Margin::new(2, 1));
    if inner.height < 3 || inner.width == 0 {
        return;
    }
    let [header, body, footer] = Layout::vertical([
        Constraint::Length(if inner.height > 8 { 2 } else { 1 }),
        Constraint::Min(1),
        Constraint::Length(1),
    ])
    .areas(inner);
    render_header(frame, header, theme, &view.title);
    let body = if view.login_link.is_some() {
        let hint = Paragraph::new(translator.t("chatgpt.callback_hint"))
            .style(muted_style(theme))
            .wrap(Wrap { trim: true });
        let height = (hint.line_count(body.width) as u16).min(body.height.saturating_sub(3));
        let [content, help] =
            Layout::vertical([Constraint::Min(0), Constraint::Length(height)]).areas(body);
        frame.render_widget(hint, help);
        content
    } else {
        body
    };
    let (message, style) = if let Some(error) = &view.error {
        (error, theme.error_style())
    } else {
        (&view.hint, muted_style(theme))
    };
    let text = Paragraph::new(message.as_str())
        .style(style)
        .wrap(Wrap { trim: false });
    let reserve = if view.login_link.is_some() {
        2
    } else {
        u16::from(!view.items.is_empty())
    };
    let height = (text.line_count(body.width) as u16).min(body.height.saturating_sub(reserve));
    let [hint, list] =
        Layout::vertical([Constraint::Length(height), Constraint::Min(0)]).areas(body);
    frame.render_widget(text, hint);
    if let Some(link) = &mut view.login_link {
        let (key, style) = match link.copy_result {
            None => ("chatgpt.browser", muted_style(theme)),
            Some(Ok(())) => ("runtime.copied_clipboard", accent_style(theme)),
            Some(Err(key)) => (key, theme.error_style()),
        };
        let notice = Paragraph::new(translator.t(key))
            .style(style)
            .wrap(Wrap { trim: false });
        let height = (notice.line_count(list.width) as u16).min(list.height.saturating_sub(1));
        let [status, links] =
            Layout::vertical([Constraint::Length(height), Constraint::Min(1)]).areas(list);
        frame.render_widget(notice, status);
        let link_style = accent_style(theme).add_modifier(Modifier::UNDERLINED);
        let rows = wrap_text_to_width(&link.url, links.width as usize);
        for (y, row) in (links.y..links.bottom()).zip(rows) {
            let line = Line::styled(row, link_style);
            let area = Rect::new(links.x, y, links.width.min(line.width() as u16), 1);
            frame.render_widget(line, area);
            link.copy_targets.push(area);
        }
    }
    let start = view
        .selected
        .saturating_add(1)
        .saturating_sub(list.height as usize);
    for (i, label) in view
        .items
        .iter()
        .enumerate()
        .skip(start)
        .take(list.height as usize)
    {
        render_navigation_row(
            frame,
            Rect::new(list.x, list.y + (i - start) as u16, list.width, 1),
            theme,
            label,
            i == view.selected,
            true,
        )
    }
    let mut hints = Vec::new();
    if view.login_link.is_some() {
        let paste = if cfg!(target_os = "macos") {
            "Cmd+V"
        } else {
            "Ctrl+V"
        };
        hints.extend([
            Span::styled(paste, accent_style(theme)),
            Span::styled(
                format!(" {}", translator.t("chatgpt.callback_input")),
                muted_style(theme),
            ),
            Span::styled(theme.skin.separator_style.wide(), muted_style(theme)),
        ]);
    } else if !view.items.is_empty() {
        hints.extend([
            Span::styled("Enter", accent_style(theme)),
            Span::styled(
                format!(" {}", translator.t("ui.select")),
                muted_style(theme),
            ),
            Span::styled(theme.skin.separator_style.wide(), muted_style(theme)),
        ]);
    }
    hints.extend([
        Span::styled("Esc", accent_style(theme)),
        Span::styled(format!(" {}", translator.t("ui.back")), muted_style(theme)),
    ]);
    frame.render_widget(Paragraph::new(Line::from(hints)), footer);
}

pub(super) fn render_picker(frame: &mut Paint<'_>, state: &mut TuiState, area: Rect, theme: Theme) {
    let Some(dialog) = state.dialog() else {
        return;
    };
    let translator = state.translator();
    if dialog.kind == DialogKind::ConfigEditor
        && let Some(edit) = state.config_edit.as_ref()
        && matches!(&edit.field, ConfigFieldRef::NewEntry(table) if table == "providers")
    {
        config::render_provider_name(frame, &translator, area, theme, dialog, edit);
        return;
    }
    let picker_area = if dialog.kind == DialogKind::ConfigEditor {
        let w = area.width.saturating_sub(2).min(PICKER_MAX_WIDTH);
        let h = area.height.saturating_sub(2).min(PICKER_MAX_HEIGHT);
        Rect::new(
            area.x + (area.width - w) / 2,
            area.y + (area.height - h) / 2,
            w,
            h,
        )
    } else {
        centered_picker_area(area)
    };
    frame.clear(picker_area);
    frame.render_widget(Block::default().style(theme.elevated_style()), picker_area);

    let inner = if dialog.kind == DialogKind::ConfigEditor && picker_area.height < 16 {
        picker_area.inner(Margin::new(2, u16::from(picker_area.height >= 6)))
    } else if theme.skin.frame_style.is_framed() {
        picker_area.inner(Margin::new(2, 1))
    } else {
        picker_area.inner(Margin::new(3, 2))
    };
    if inner.is_empty() {
        return;
    }

    if dialog.kind == DialogKind::ConfigEditor {
        render_config_editor(frame, state, inner, theme, dialog);
        render_three_sided_frame(frame, picker_area, theme);
        return;
    }
    if dialog.kind == DialogKind::HistoryTree
        && dialog.detail_focused
        && let Some(item) = dialog.selected_item()
        && let Some(text) = item.history_detail.as_deref()
    {
        let [title, body, footer] = Layout::vertical([
            Constraint::Length(2),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .areas(inner);
        render_header(frame, title, theme, &item.label);
        let content = Paragraph::new(text)
            .style(item_style(theme))
            .wrap(Wrap { trim: false });
        let max_scroll = content
            .line_count(body.width)
            .saturating_sub(body.height as usize);
        let max_scroll = u16::try_from(max_scroll).unwrap_or(u16::MAX);
        let scroll = dialog.detail_scroll.min(max_scroll);
        frame.render_widget(content.scroll((scroll, 0)), body);
        if let Some(active) = state.dialog_mut() {
            active.detail_scroll_max = max_scroll;
            active.detail_scroll = scroll;
        }
        let hint = format!(
            "↑/↓ {}  ·  Esc {}",
            translator.t("ui.scroll"),
            translator.t("ui.back")
        );
        frame.render_widget(Paragraph::new(hint).style(muted_style(theme)), footer);
        render_three_sided_frame(frame, picker_area, theme);
        return;
    }

    if let Some(preview) = render_picker_list(frame, inner, theme, state, dialog, &translator) {
        state.update_context_picker_detail_viewport(preview.width, preview.height);
        if let Some(dialog) = state.dialog() {
            render_context_preview(
                frame,
                preview,
                theme,
                &translator,
                state.active_context_open_detail(),
                dialog.detail_scroll,
            );
        }
    }
    render_three_sided_frame(frame, picker_area, theme);
}

fn render_picker_list(
    frame: &mut Paint<'_>,
    inner: Rect,
    theme: Theme,
    state: &TuiState,
    dialog: &DialogState,
    translator: &Translator,
) -> Option<Rect> {
    render_header(
        frame,
        Rect::new(inner.x, inner.y, inner.width, 1),
        theme,
        &dialog.title,
    );

    let footer_y = inner.bottom().saturating_sub(1);
    let body_y = if dialog.kind == DialogKind::McpToolsPicker {
        let description_y = inner.y.saturating_add(2);
        if let Some(description) = mcp_tools_description(dialog)
            && description_y < footer_y
        {
            render_description(
                frame,
                Rect::new(inner.x, description_y, inner.width, 1),
                theme,
                description,
            );
        }

        let search_y = description_y.saturating_add(2);
        if search_y < footer_y {
            render_search(
                frame,
                Rect::new(inner.x, search_y, inner.width, 1),
                theme,
                translator,
                &dialog.query,
            );
        }

        search_y.saturating_add(2)
    } else if picker_has_search(dialog) {
        let search_y = inner.y.saturating_add(3);
        if search_y < inner.bottom() {
            render_search(
                frame,
                Rect::new(inner.x, search_y, inner.width, 1),
                theme,
                translator,
                &dialog.query,
            );
        }

        search_y.saturating_add(2)
    } else if let Some(description) = dialog.description.as_deref() {
        let description_y = inner.y.saturating_add(2);
        if description_y < footer_y {
            render_description(
                frame,
                Rect::new(inner.x, description_y, inner.width, 1),
                theme,
                description,
            );
        }

        description_y.saturating_add(2)
    } else {
        inner.y.saturating_add(3)
    };

    let body_height = footer_y.saturating_sub(body_y).saturating_sub(1);
    let body_area = Rect::new(inner.x, body_y, inner.width, body_height);
    let mut preview = None;
    if body_height > 0 {
        if dialog.kind == DialogKind::ContextPicker {
            preview = render_context_list(frame, body_area, theme, state, dialog);
        } else {
            render_picker_body(frame, body_area, theme, state, dialog);
        }
    }

    if footer_y > inner.y {
        let footer_area = Rect::new(inner.x, footer_y, inner.width, 1);
        if dialog.kind == DialogKind::ContextPicker {
            render_context_picker_footer(frame, footer_area, theme, dialog);
        } else if matches!(
            dialog.kind,
            DialogKind::McpPicker | DialogKind::McpToolsPicker
        ) {
            render_mcp_picker_footer(frame, footer_area, theme, translator, &dialog.kind);
        } else if matches!(dialog.kind, DialogKind::ExpertModelPicker(_)) {
            render_expert_model_picker_footer(frame, footer_area, theme, translator);
        } else if dialog.kind == DialogKind::SessionPicker {
            render_session_picker_footer(frame, footer_area, theme, translator, dialog);
        } else if dialog.kind == DialogKind::HistoryTree {
            let mut hints = Vec::new();
            if let Some(item) = dialog.selected_item() {
                if !item.detail_only {
                    hints.push(format!("Enter {}", translator.t("ui.navigate")));
                }
                if item.history_detail.is_some() {
                    hints.push(format!("→ {}", translator.t("subagent.details")));
                }
            }
            hints.push(format!("Esc {}", translator.t("ui.close")));
            frame.render_widget(
                Paragraph::new(hints.join("  ·  ")).style(muted_style(theme)),
                footer_area,
            );
        } else {
            frame.render_widget(Block::default().style(theme.elevated_style()), footer_area);
        }
    }

    preview
}

pub(super) fn render_three_sided_frame(frame: &mut Paint<'_>, area: Rect, theme: Theme) {
    if !theme.skin.frame_style.is_framed() || area.width < 3 || area.height < 3 {
        return;
    }

    let (tl, tr, bl, br) = theme.skin.frame_style.corners();
    let style = Style::default().fg(theme.border).bg(theme.root_bg);
    let horizontal = "─".repeat(area.width.saturating_sub(2) as usize);
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            format!("{tl}{horizontal}{tr}"),
            style,
        ))),
        Rect::new(area.x, area.y, area.width, 1),
    );

    let side_lines = (0..area.height.saturating_sub(2))
        .map(|_| Line::from(Span::styled("│", style)))
        .collect::<Vec<_>>();
    frame.render_widget(
        Paragraph::new(Text::from(side_lines.clone())),
        Rect::new(area.x, area.y + 1, 1, area.height.saturating_sub(2)),
    );
    frame.render_widget(
        Paragraph::new(Text::from(side_lines)),
        Rect::new(
            area.right().saturating_sub(1),
            area.y + 1,
            1,
            area.height.saturating_sub(2),
        ),
    );

    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            format!("{bl}{horizontal}{br}"),
            style,
        ))),
        Rect::new(area.x, area.bottom().saturating_sub(1), area.width, 1),
    );
}

fn mcp_tools_description(dialog: &DialogState) -> Option<&str> {
    let description = dialog.description.as_deref()?;
    if description.starts_with("Offline") {
        Some("Offline")
    } else if description.starts_with("Online") || description.starts_with("Disabled") {
        Some(description)
    } else {
        None
    }
}

fn picker_has_search(dialog: &DialogState) -> bool {
    dialog.kind.is_searchable() || dialog.kind == DialogKind::AgentPicker
}

fn render_description(frame: &mut Paint<'_>, area: Rect, theme: Theme, description: &str) {
    frame.render_widget(
        Paragraph::new(description)
            .style(theme.elevated_style())
            .wrap(Wrap { trim: true }),
        area,
    );
}

pub(super) fn render_header(frame: &mut Paint<'_>, area: Rect, theme: Theme, title: &str) {
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            title,
            Style::default()
                .fg(theme.text)
                .bg(theme.elevated_bg)
                .add_modifier(Modifier::BOLD),
        )))
        .style(theme.elevated_style()),
        area,
    );

    let esc_width = 3.min(area.width);
    let esc_area = Rect::new(
        area.right().saturating_sub(esc_width),
        area.y,
        esc_width,
        area.height,
    );
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled("esc", muted_style(theme))))
            .style(theme.elevated_style()),
        esc_area,
    );
}

fn render_search(
    frame: &mut Paint<'_>,
    area: Rect,
    theme: Theme,
    translator: &Translator,
    query: &str,
) {
    let text = if query.is_empty() {
        Span::styled(translator.t("config.search_hint"), muted_style(theme))
    } else {
        Span::styled(query, item_style(theme))
    };

    frame.render_widget(
        Paragraph::new(Line::from(text)).style(theme.elevated_style()),
        area,
    );
}

fn render_picker_body(
    frame: &mut Paint<'_>,
    area: Rect,
    theme: Theme,
    state: &TuiState,
    dialog: &DialogState,
) {
    let mut y = area.y;
    let rows = area.bottom().saturating_sub(y) as usize;
    if rows == 0 {
        return;
    }

    let mut rendered_any = false;
    for entry in visible_picker_entries(dialog, rows, area.width) {
        if y >= area.bottom() {
            break;
        }
        let entry_rows = entry.rows();
        match entry {
            PickerEntry::Heading(section) => {
                render_section_heading(
                    frame,
                    Rect::new(area.x, y, area.width, 1),
                    theme,
                    section,
                    theme.accent,
                );
            }
            PickerEntry::Item { index, item, .. } => {
                rendered_any = true;
                let row = Rect::new(
                    area.x,
                    y,
                    area.width,
                    entry_rows.min(area.bottom().saturating_sub(y)),
                );
                let selected = index == dialog.selected;
                match dialog.kind {
                    DialogKind::ModelPicker => render_model_row(
                        frame,
                        row,
                        theme,
                        item,
                        selected,
                        item.id == state.model_id,
                    ),
                    DialogKind::AgentPicker => render_agent_row(frame, row, theme, item, selected),
                    DialogKind::ExpertModelPicker(_) => {
                        render_model_row(frame, row, theme, item, selected, item.checked)
                    }
                    DialogKind::SessionPicker
                    | DialogKind::ChildPicker
                    | DialogKind::HistoryTree
                    | DialogKind::ContextPicker
                    | DialogKind::SkillPicker
                    | DialogKind::McpToolsPicker => {
                        render_session_row(frame, row, theme, item, selected, None)
                    }
                    DialogKind::McpPicker => render_session_row(
                        frame,
                        row,
                        theme,
                        item,
                        selected,
                        Some(mcp_status_color(item, theme, state.language())),
                    ),
                    DialogKind::PermissionPicker => render_permission_row(
                        frame,
                        row,
                        theme,
                        item,
                        selected,
                        item.id == state.permission_mode_label,
                    ),
                    DialogKind::ThemePicker => render_permission_row(
                        frame,
                        row,
                        theme,
                        item,
                        selected,
                        item.id == state.theme_id,
                    ),
                    DialogKind::FakePicker => render_permission_row(
                        frame,
                        row,
                        theme,
                        item,
                        selected,
                        item.id
                            == state
                                .fake_client
                                .map(|client| client.as_str())
                                .unwrap_or("off"),
                    ),
                    DialogKind::FastPicker => render_permission_row(
                        frame,
                        row,
                        theme,
                        item,
                        selected,
                        item.id == state.fast_mode_tier.as_deref().unwrap_or("off"),
                    ),
                    DialogKind::LanguagePicker => render_permission_row(
                        frame,
                        row,
                        theme,
                        item,
                        selected,
                        item.id == state.language().id(),
                    ),
                    DialogKind::ReasoningPicker => render_reasoning_row(
                        frame,
                        row,
                        theme,
                        item,
                        selected,
                        reasoning_item_is_current(
                            state.reasoning_effort_label.as_deref(),
                            &item.id,
                        ),
                    ),
                    DialogKind::DisplayPicker => render_reasoning_row(
                        frame,
                        row,
                        theme,
                        item,
                        selected,
                        item.id == state.display_mode.as_str(),
                    ),
                    DialogKind::Help => unreachable!("help uses the document reader"),
                    DialogKind::UsageStats => {
                        unreachable!("usage statistics use their own panel")
                    }
                    DialogKind::SessionDeleteConfirm => {
                        unreachable!("session delete confirmation uses the plain dialog")
                    }
                    DialogKind::SessionRename => {
                        unreachable!("session rename dialog has no items")
                    }
                    DialogKind::ConfigEditor => render_config_row(
                        frame,
                        row,
                        theme,
                        item,
                        selected && !dialog.config_nav,
                        dialog.config_fields.get(index),
                        state,
                    ),
                }
            }
        }
        y = y.saturating_add(entry_rows);
    }

    if !rendered_any && y < area.bottom() {
        let empty_label = match dialog.kind {
            DialogKind::ConfigEditor => state.t("config.search_empty"),
            DialogKind::LanguagePicker => state.t("language.no_match"),
            DialogKind::SessionPicker => match dialog.session_scope {
                SessionPickerScope::Workspace => state.t("dialog.no_workspace_sessions"),
                SessionPickerScope::All => state.t("dialog.no_sessions"),
            },
            DialogKind::HistoryTree => state.t("dialog.no_history"),
            DialogKind::ContextPicker => state.t("dialog.no_context"),
            DialogKind::McpPicker => dialog
                .description
                .clone()
                .unwrap_or_else(|| state.t("dialog.no_mcp_tools")),
            DialogKind::McpToolsPicker => state.t("dialog.no_server_tools"),
            DialogKind::SkillPicker => state.t("dialog.no_skills"),
            DialogKind::PermissionPicker => state.t("dialog.no_permission_modes"),
            DialogKind::ThemePicker => state.t("dialog.no_themes"),
            DialogKind::FakePicker => state.t("dialog.no_fake_clients"),
            DialogKind::ReasoningPicker => state.t("dialog.no_reasoning"),
            DialogKind::DisplayPicker => state.t("dialog.no_items"),
            DialogKind::AgentPicker => state.t("dialog.no_experts"),
            DialogKind::ExpertModelPicker(_) | DialogKind::ModelPicker => {
                state.t("dialog.no_models")
            }
            _ => state.t("dialog.no_items"),
        };
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(empty_label, muted_style(theme))))
                .style(theme.elevated_style()),
            Rect::new(area.x, y, area.width, 1),
        );
    }
}

fn render_session_picker_footer(
    frame: &mut Paint<'_>,
    area: Rect,
    theme: Theme,
    translator: &Translator,
    dialog: &DialogState,
) {
    let target = match dialog.session_scope {
        SessionPickerScope::Workspace => translator.t("ui.session_scope_all"),
        SessionPickerScope::All => translator.t("ui.session_scope_this"),
    };
    let sep = theme.skin.separator_style.wide();
    let spans = vec![
        Span::styled("←/→", accent_style(theme)),
        Span::styled(format!(" {target}"), muted_style(theme)),
        Span::styled(sep, muted_style(theme)),
        Span::styled("Enter", accent_style(theme)),
        Span::styled(
            format!(" {}", translator.t("ui.select")),
            muted_style(theme),
        ),
        Span::styled(sep, muted_style(theme)),
        Span::styled("Ctrl-D", accent_style(theme)),
        Span::styled(
            format!(" {}", translator.t("ui.delete")),
            muted_style(theme),
        ),
        Span::styled(sep, muted_style(theme)),
        Span::styled("Esc", accent_style(theme)),
        Span::styled(format!(" {}", translator.t("ui.close")), muted_style(theme)),
    ];
    frame.render_widget(
        Paragraph::new(Line::from(spans)).style(theme.elevated_style()),
        area,
    );
}

fn render_expert_model_picker_footer(
    frame: &mut Paint<'_>,
    area: Rect,
    theme: Theme,
    translator: &Translator,
) {
    let sep = theme.skin.separator_style.wide();
    let spans = vec![
        Span::styled("Space", accent_style(theme)),
        Span::styled(
            format!(" {}", translator.t("ui.toggle")),
            muted_style(theme),
        ),
        Span::styled(sep, muted_style(theme)),
        Span::styled("Enter", accent_style(theme)),
        Span::styled(
            format!(" {}", translator.t("ui.confirm")),
            muted_style(theme),
        ),
        Span::styled(sep, muted_style(theme)),
        Span::styled("Esc", accent_style(theme)),
        Span::styled(format!(" {}", translator.t("ui.back")), muted_style(theme)),
    ];
    frame.render_widget(
        Paragraph::new(Line::from(spans)).style(theme.elevated_style()),
        area,
    );
}

fn render_mcp_picker_footer(
    frame: &mut Paint<'_>,
    area: Rect,
    theme: Theme,
    translator: &Translator,
    kind: &DialogKind,
) {
    let sep = theme.skin.separator_style.wide();
    let spans = match kind {
        DialogKind::McpPicker => vec![
            Span::styled("Space", accent_style(theme)),
            Span::styled(
                format!(" {}", translator.t("ui.toggle")),
                muted_style(theme),
            ),
            Span::styled(sep, muted_style(theme)),
            Span::styled("Enter", accent_style(theme)),
            Span::styled(format!(" {}", translator.t("ui.tools")), muted_style(theme)),
            Span::styled(sep, muted_style(theme)),
            Span::styled("Esc", accent_style(theme)),
            Span::styled(format!(" {}", translator.t("ui.close")), muted_style(theme)),
        ],
        DialogKind::McpToolsPicker => vec![
            Span::styled("Esc", accent_style(theme)),
            Span::styled(format!(" {}", translator.t("ui.back")), muted_style(theme)),
        ],
        _ => unreachable!("MCP picker footer only renders MCP picker kinds"),
    };
    frame.render_widget(
        Paragraph::new(Line::from(spans)).style(theme.elevated_style()),
        area,
    );
}

fn render_context_list(
    frame: &mut Paint<'_>,
    area: Rect,
    theme: Theme,
    state: &TuiState,
    dialog: &DialogState,
) -> Option<Rect> {
    let [list_area, gap_area, preview_area] = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage(46),
            Constraint::Length(2),
            Constraint::Percentage(54),
        ])
        .split(area)
        .as_ref()
        .try_into()
        .unwrap_or([
            area,
            Rect::new(area.x, area.y, 0, 0),
            Rect::new(area.x, area.y, 0, 0),
        ]);

    render_picker_body(frame, list_area, theme, state, dialog);

    if gap_area.width > 0 {
        frame.render_widget(
            Paragraph::new(vec![
                Line::from(Span::styled("│", muted_style(theme)));
                gap_area.height as usize
            ])
            .style(theme.elevated_style()),
            Rect::new(
                gap_area
                    .x
                    .saturating_add(gap_area.width.saturating_sub(1) / 2),
                gap_area.y,
                1.min(gap_area.width),
                gap_area.height,
            ),
        );
    }

    (!preview_area.is_empty()).then_some(preview_area)
}

fn render_context_preview(
    frame: &mut Paint<'_>,
    area: Rect,
    theme: Theme,
    translator: &Translator,
    detail: Option<ContextOpenDetailView>,
    detail_scroll: u16,
) {
    let mut lines = Vec::new();
    if let Some(detail) = detail {
        lines.push(Line::from(Span::styled(
            detail.title,
            Style::default()
                .fg(theme.text)
                .bg(theme.elevated_bg)
                .add_modifier(Modifier::BOLD),
        )));
        if !detail.badges.is_empty() {
            lines.push(Line::from(Span::styled(
                detail.badges.join(theme.skin.separator_style.inline()),
                muted_style(theme),
            )));
        }
        if !detail.lines.is_empty() {
            lines.push(Line::default());
            lines.extend(
                detail
                    .lines
                    .into_iter()
                    .map(|line| Line::from(Span::styled(line, item_style(theme)))),
            );
        }
    } else {
        lines.push(Line::from(Span::styled(
            translator.t("ui.no_detail"),
            muted_style(theme),
        )));
    }

    frame.render_widget(
        Paragraph::new(lines)
            .style(theme.elevated_style())
            .wrap(Wrap { trim: false })
            .scroll((detail_scroll, 0)),
        area,
    );
}

fn render_context_picker_footer(
    frame: &mut Paint<'_>,
    area: Rect,
    theme: Theme,
    dialog: &DialogState,
) {
    let sep = theme.skin.separator_style.bullet();
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("↑/↓", accent_style(theme)),
            Span::styled(
                if dialog.detail_focused {
                    " scroll"
                } else {
                    " browse"
                },
                muted_style(theme),
            ),
            Span::styled(sep, muted_style(theme)),
            if dialog.detail_focused {
                Span::styled("Esc", accent_style(theme))
            } else {
                Span::styled("Enter", accent_style(theme))
            },
            Span::styled(
                if dialog.detail_focused {
                    " back"
                } else {
                    " detail"
                },
                muted_style(theme),
            ),
            if dialog.detail_focused {
                Span::styled("", muted_style(theme))
            } else {
                Span::styled(sep, muted_style(theme))
            },
            if dialog.detail_focused {
                Span::styled("", muted_style(theme))
            } else {
                Span::styled("Esc", accent_style(theme))
            },
            Span::styled(
                if dialog.detail_focused { "" } else { " close" },
                muted_style(theme),
            ),
        ]))
        .style(theme.elevated_style()),
        area,
    );
}

enum PickerEntry<'a> {
    Heading(&'a str),
    Item {
        index: usize,
        item: &'a DialogItem,
        rows: u16,
    },
}

impl PickerEntry<'_> {
    fn rows(&self) -> u16 {
        match self {
            Self::Heading(_) => 1,
            Self::Item { rows, .. } => *rows,
        }
    }
}

fn visible_picker_entries<'a>(
    dialog: &'a DialogState,
    rows: usize,
    body_width: u16,
) -> Vec<PickerEntry<'a>> {
    if rows == 0 {
        return Vec::new();
    }

    let entries = picker_entries(dialog, body_width);
    let total_rows: usize = entries.iter().map(|entry| entry.rows() as usize).sum();
    if total_rows <= rows {
        return entries;
    }

    let selected_position = entries
        .iter()
        .position(
            |entry| matches!(entry, PickerEntry::Item { index, .. } if *index == dialog.selected),
        )
        .unwrap_or(0);
    let mut start = selected_position;
    let mut used_rows = 0usize;
    for position in (0..=selected_position).rev() {
        let height = entries[position].rows() as usize;
        if used_rows + height > rows {
            break;
        }
        used_rows += height;
        start = position;
    }

    entries.into_iter().skip(start).collect()
}

fn picker_entries<'a>(dialog: &'a DialogState, body_width: u16) -> Vec<PickerEntry<'a>> {
    let mut entries = Vec::new();
    let mut previous_section: Option<&str> = None;

    for (index, item) in dialog.visible_items() {
        if matches!(
            dialog.kind,
            DialogKind::ModelPicker
                | DialogKind::AgentPicker
                | DialogKind::ExpertModelPicker(_)
                | DialogKind::SessionPicker
                | DialogKind::HistoryTree
                | DialogKind::ContextPicker
        ) || (dialog.kind == DialogKind::ConfigEditor && item.section.is_some())
        {
            let section = item.section.as_deref().unwrap_or_else(|| {
                if dialog.kind == DialogKind::HistoryTree {
                    "Branches"
                } else if dialog.kind == DialogKind::ContextPicker {
                    "Context"
                } else if dialog.kind == DialogKind::AgentPicker {
                    "Experts"
                } else if matches!(
                    dialog.kind,
                    DialogKind::ModelPicker | DialogKind::ExpertModelPicker(_)
                ) {
                    "Models"
                } else {
                    "Sessions"
                }
            });
            if previous_section != Some(section) {
                entries.push(PickerEntry::Heading(section));
                previous_section = Some(section);
            }
        }

        entries.push(PickerEntry::Item {
            index,
            item,
            rows: picker_item_rows(dialog, item, body_width),
        });
    }

    entries
}

fn picker_item_rows(dialog: &DialogState, item: &DialogItem, body_width: u16) -> u16 {
    if dialog.kind != DialogKind::AgentPicker {
        return 1;
    }
    let Some(models) = item.right_detail.as_deref() else {
        return 1;
    };
    let text_width = agent_model_text_width(body_width) as usize;
    if text_width == 0 {
        return 1;
    }
    1 + wrap_model_list(models, text_width).len() as u16
}

fn agent_model_text_width(body_width: u16) -> u16 {
    body_width
        .saturating_sub(2)
        .saturating_sub(AGENT_MODEL_INDENT)
}

pub(super) fn render_navigation_row(
    frame: &mut Paint<'_>,
    row_area: Rect,
    theme: Theme,
    label: &str,
    selected: bool,
    focused: bool,
) {
    let style = if selected && focused {
        selected_item_style(theme)
    } else if selected {
        item_style(theme).add_modifier(Modifier::BOLD)
    } else {
        item_style(theme)
    };
    frame.render_widget(Block::default().style(style), row_area);
    frame.render_widget(
        Paragraph::new(format!("{}{}", if selected { "● " } else { "  " }, label)).style(style),
        row_area.inner(Margin::new(1, 0)),
    );
}

fn render_section_heading(
    frame: &mut Paint<'_>,
    area: Rect,
    theme: Theme,
    heading: &str,
    color: ratatui::style::Color,
) {
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            heading.to_string(),
            Style::default()
                .fg(color)
                .bg(theme.elevated_bg)
                .add_modifier(Modifier::BOLD),
        )))
        .style(theme.elevated_style()),
        area,
    );
}

fn render_model_row(
    frame: &mut Paint<'_>,
    area: Rect,
    theme: Theme,
    item: &DialogItem,
    selected: bool,
    current: bool,
) {
    let row_style = if selected {
        selected_item_style(theme)
    } else {
        item_style(theme)
    };
    frame.render_widget(Block::default().style(row_style), area);

    let content = area.inner(Margin::new(1, 0));
    if content.is_empty() {
        return;
    }

    let marker = if current {
        "● "
    } else if item.checked {
        "✓ "
    } else {
        "  "
    };
    let mut spans = vec![Span::styled(marker, row_style)];
    spans.push(Span::styled(item.label.as_str(), row_style));

    if let Some(detail) = &item.detail {
        spans.push(Span::styled(" ", row_style));
        spans.push(Span::styled(
            detail.as_str(),
            if selected {
                selected_muted_style(theme)
            } else {
                muted_style(theme)
            },
        ));
    }

    frame.render_widget(Paragraph::new(Line::from(spans)).style(row_style), content);
}

fn render_permission_row(
    frame: &mut Paint<'_>,
    area: Rect,
    theme: Theme,
    item: &DialogItem,
    selected: bool,
    current: bool,
) {
    render_model_row(frame, area, theme, item, selected, current);
}

fn render_reasoning_row(
    frame: &mut Paint<'_>,
    area: Rect,
    theme: Theme,
    item: &DialogItem,
    selected: bool,
    current: bool,
) {
    render_model_row(frame, area, theme, item, selected, current);
}

fn reasoning_item_is_current(current: Option<&str>, item_id: &str) -> bool {
    match current {
        Some("off") => item_id == "none",
        Some(value) => value == item_id,
        None => item_id == "none",
    }
}

fn render_agent_row(
    frame: &mut Paint<'_>,
    area: Rect,
    theme: Theme,
    item: &DialogItem,
    selected: bool,
) {
    let row_style = if selected {
        selected_item_style(theme)
    } else {
        item_style(theme)
    };
    frame.render_widget(Block::default().style(row_style), area);

    let content = area.inner(Margin::new(1, 0));
    if content.is_empty() {
        return;
    }

    let marker = if selected { "● " } else { "  " };
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(marker, row_style),
            Span::styled(item.label.as_str(), row_style),
        ]))
        .style(row_style),
        Rect::new(content.x, content.y, content.width, 1),
    );

    let Some(models) = item.right_detail.as_deref() else {
        return;
    };
    let indent = AGENT_MODEL_INDENT.min(content.width);
    let text_width = content.width.saturating_sub(indent);
    if text_width == 0 {
        return;
    }

    let detail_style = if selected {
        theme.selection_style()
    } else {
        muted_style(theme)
    };
    for (offset, line) in wrap_model_list(models, text_width as usize)
        .into_iter()
        .enumerate()
    {
        let y = content.y.saturating_add(1).saturating_add(offset as u16);
        if y >= area.bottom() {
            break;
        }
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(line, detail_style))).style(row_style),
            Rect::new(content.x + indent, y, text_width, 1),
        );
    }
}

/// Packs an expert's model list into rows without splitting a route name; only a single
/// route wider than the row falls back to a hard wrap.
fn wrap_model_list(models: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return Vec::new();
    }

    let mut rows: Vec<String> = Vec::new();
    let mut current = String::new();
    for model in models.split(MODEL_SEPARATOR) {
        let candidate_width = if current.is_empty() {
            display_width(model)
        } else {
            display_width(&current) + display_width(MODEL_SEPARATOR) + display_width(model)
        };
        if !current.is_empty() && candidate_width > width {
            rows.push(std::mem::take(&mut current));
        }
        if !current.is_empty() {
            current.push_str(MODEL_SEPARATOR);
        }
        current.push_str(model);
    }
    if !current.is_empty() {
        rows.push(current);
    }
    if rows.is_empty() {
        rows.push(String::new());
    }

    rows.into_iter()
        .flat_map(|row| wrap_text_to_width(&row, width))
        .collect()
}

fn render_session_row(
    frame: &mut Paint<'_>,
    area: Rect,
    theme: Theme,
    item: &DialogItem,
    selected: bool,
    status_color: Option<ratatui::style::Color>,
) {
    let row_style = if selected {
        selected_item_style(theme)
    } else {
        item_style(theme)
    };
    frame.render_widget(Block::default().style(row_style), area);

    let content = area.inner(Margin::new(1, 0));
    if content.is_empty() {
        return;
    }

    let right_width = item
        .right_detail
        .as_ref()
        .map(|detail| display_width(detail) as u16)
        .unwrap_or(0)
        .min(content.width.saturating_sub(MIN_LEFT_LABEL_WIDTH));
    let left_width = content.width.saturating_sub(right_width.saturating_add(2));
    let left_area = Rect::new(content.x, content.y, left_width, content.height);
    let right_area = Rect::new(
        content.right().saturating_sub(right_width),
        content.y,
        right_width,
        content.height,
    );

    let marker = if selected { "● " } else { "  " };
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(marker, row_style),
            Span::styled(item.label.as_str(), row_style),
        ]))
        .style(row_style),
        left_area,
    );

    if let Some(right_detail) = &item.right_detail
        && right_width > 0
    {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                truncate_display_width(right_detail, right_width as usize),
                if let Some(color) = status_color {
                    Style::default().fg(color).bg(if selected {
                        theme.accent
                    } else {
                        theme.elevated_bg
                    })
                } else if selected {
                    selected_item_style(theme)
                } else {
                    muted_style(theme)
                },
            )))
            .style(row_style),
            right_area,
        );
    }
}

fn mcp_status_color(
    item: &DialogItem,
    theme: Theme,
    language: crate::frontend::tui::i18n::Language,
) -> ratatui::style::Color {
    let translator = crate::frontend::tui::i18n::Translator::new(language);
    match item.right_detail.as_deref() {
        Some(status) if status.contains(&translator.t("status.online")) => theme.success,
        Some(status) if status.contains(&translator.t("status.offline")) => theme.error,
        _ => theme.muted_text,
    }
}

fn centered_picker_area(area: Rect) -> Rect {
    let target_width = area.width.saturating_mul(3) / 4;
    let width = target_width
        .clamp(PICKER_MIN_WIDTH, PICKER_MAX_WIDTH)
        .min(area.width.saturating_sub(2))
        .max(1);
    let target_height = area.height.saturating_mul(4) / 5;
    let height = target_height
        .clamp(PICKER_MIN_HEIGHT, PICKER_MAX_HEIGHT)
        .min(area.height.saturating_sub(2))
        .max(1);

    Rect::new(
        area.x + area.width.saturating_sub(width) / 2,
        area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    )
}

pub(super) fn item_style(theme: Theme) -> Style {
    Style::default().fg(theme.text).bg(theme.elevated_bg)
}

pub(super) fn selected_item_style(theme: Theme) -> Style {
    theme.selection_style().add_modifier(Modifier::BOLD)
}

pub(super) fn muted_style(theme: Theme) -> Style {
    Style::default().fg(theme.muted_text).bg(theme.elevated_bg)
}

pub(super) fn accent_style(theme: Theme) -> Style {
    Style::default()
        .fg(theme.accent)
        .bg(theme.elevated_bg)
        .add_modifier(Modifier::BOLD)
}

fn selected_muted_style(theme: Theme) -> Style {
    theme.selection_style()
}

#[cfg(test)]
#[path = "../../../../tests/internal/frontend/tui/components/picker/picker_tests.rs"]
mod tests;
