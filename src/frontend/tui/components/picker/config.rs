use super::*;
use crate::frontend::tui::state::ConfigPanel;

pub(super) fn render_provider_name(
    frame: &mut Paint<'_>,
    translator: &Translator,
    area: Rect,
    theme: Theme,
    dialog: &DialogState,
    edit: &ConfigEditState,
) {
    let query = if edit.buffer.is_empty() {
        Line::styled(translator.t("config.provider_example"), muted_style(theme))
    } else {
        Line::styled(
            config_edit_text(
                edit,
                area.width.saturating_sub(8).min(54) as usize,
                frame.focused(),
            ),
            item_style(theme),
        )
    };
    let hint = match &dialog.config_error {
        Some(error) => Line::styled(error.as_str(), theme.error_style()),
        None => Line::styled(
            translator.t("config.provider_name_hint"),
            muted_style(theme),
        ),
    };
    crate::frontend::tui::components::dialog::render_name_dialog(
        frame,
        translator,
        area,
        theme,
        &translator.t("config.add_provider"),
        query,
        Some(hint),
    );
}

pub(super) fn render_config_editor(
    frame: &mut Paint<'_>,
    state: &TuiState,
    inner: Rect,
    theme: Theme,
    dialog: &DialogState,
) {
    if inner.height < 3 || inner.width < 3 {
        return;
    }
    let confirming = dialog.config_close_selected.is_some();
    let expanded = dialog.config_expanded.is_some();
    let search = dialog.config_searching || !dialog.query.is_empty();
    let wide = inner.width >= 84 && inner.height >= 14;
    let tabs = u16::from(!wide && !confirming && inner.height >= 5);
    let gap = u16::from(inner.height >= 15);
    let help = if confirming {
        0
    } else if inner.height >= 12 {
        4
    } else if inner.height >= 8 {
        2
    } else {
        0
    };
    let [header, top, _, body, info, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(tabs),
        Constraint::Length(gap),
        Constraint::Min(1),
        Constraint::Length(help),
        Constraint::Length(1),
    ])
    .areas(inner);
    let field = dialog.config_fields.get(dialog.selected);
    let title = match &dialog.config_panel {
        Some(ConfigPanel::Changes) => state.t("config.review"),
        Some(ConfigPanel::Remove(_)) => state.t("config.remove_title"),
        Some(ConfigPanel::Import(_)) => state.t("config.import_models"),
        None if confirming => state.t("config.unsaved"),
        None if expanded => dialog
            .selected_item()
            .map(|item| field.map_or_else(|| item.label.clone(), |f| f.label(state, item)))
            .unwrap_or_default(),
        None if search && dialog.query.is_empty() => format!("/ {}", state.t("config.search_hint")),
        None if search && frame.focused() => format!("/ {}▏", dialog.query),
        None if search => format!("/ {}", dialog.query),
        None => dialog.title.clone(),
    };
    let status = if dialog.config_dirty && !confirming {
        if dialog.config_changes.is_empty() {
            state.t("config.unsaved")
        } else {
            state.t_fmt(
                "config.changes",
                &[("count", &dialog.config_changes.len().to_string())],
            )
        }
    } else {
        String::new()
    };
    render_header(frame, header, theme, &title);
    let right = (display_width(&status) as u16).min(header.width / 2);
    let mut rest = header;
    rest.width = rest.width.saturating_sub(5);
    let [left, right] =
        Layout::horizontal([Constraint::Min(1), Constraint::Length(right)]).areas(rest);
    if !expanded && !confirming && !search {
        let start = display_width(&title) as u16 + 2;
        if left.width > start {
            let breadcrumb = format!("·  {}", config_breadcrumb(state, dialog));
            frame.render_widget(
                Paragraph::new(truncate_display_width(
                    &breadcrumb,
                    (left.width - start) as usize,
                ))
                .style(muted_style(theme)),
                Rect::new(left.x + start, left.y, left.width - start, 1),
            );
        }
    }
    frame.render_widget(
        Paragraph::new(status)
            .right_aligned()
            .style(accent_style(theme)),
        right,
    );
    let body = if wide && !confirming {
        let nav_width = ConfigTab::ALL
            .iter()
            .map(|t| display_width(&state.t(t.label_key())) as u16 + 4)
            .max()
            .unwrap_or_default();
        let [nav, gap, content] = Layout::horizontal([
            Constraint::Length(nav_width),
            Constraint::Length(3),
            Constraint::Min(1),
        ])
        .areas(body);
        frame.render_widget(
            Paragraph::new(vec![Line::from("│"); gap.height as usize]).style(muted_style(theme)),
            gap.inner(Margin::new(1, 0)),
        );
        render_categories(frame, nav, state, theme, dialog, true);
        content
    } else {
        if tabs > 0 {
            render_categories(frame, top, state, theme, dialog, false)
        }
        body
    };
    if let Some(selected) = dialog.config_close_selected {
        let rows = body.height as usize;
        let start = selected
            .saturating_add(1)
            .saturating_sub(rows)
            .min(3usize.saturating_sub(rows));
        for (index, key) in [
            "config.save_and_close",
            "config.discard_and_close",
            "config.continue_editing",
        ]
        .into_iter()
        .enumerate()
        .skip(start)
        .take(rows)
        {
            let style = if index == selected {
                selected_item_style(theme)
            } else {
                item_style(theme)
            };
            let marker = if index == selected { "● " } else { "  " };
            let row = Rect::new(body.x, body.y + (index - start) as u16, body.width, 1);
            frame.render_widget(Block::default().style(style), row);
            frame.render_widget(
                Paragraph::new(format!("{marker}{}", state.t(key))).style(style),
                row,
            );
        }
    } else if expanded {
        render_config_detail(frame, body, theme, dialog, state);
    } else {
        let mut list = body;
        if dialog.config_path == ["providers"] && !search && body.height >= 5 {
            let count = dialog
                .config_fields
                .iter()
                .filter(|field| matches!(field, ConfigFieldRef::Table(_)))
                .count();
            let heading = state.t_fmt(
                "config.configured_providers",
                &[("count", &count.to_string())],
            );
            let left = provider_label_width(body.width.saturating_sub(5) as usize) + 4;
            let mut headings = vec![Span::styled(format!("   {heading}"), accent_style(theme))];
            let used = display_width(&heading) + 3;
            if used < left && body.width >= 52 {
                headings.push(Span::raw(" ".repeat(left - used)));
                headings.push(Span::styled(
                    state.t("config.provider_details"),
                    muted_style(theme),
                ));
            }
            frame.render_widget(
                Paragraph::new(Line::from(headings)),
                Rect::new(body.x, body.y, body.width, 1),
            );
            list.y += 1;
            list.height -= 1;
        }
        render_picker_body(frame, list, theme, state, dialog);
    }
    if !info.is_empty() {
        let mut lines = Vec::new();
        if let Some(error) = dialog.config_error.as_deref() {
            lines.push(Line::styled(error, theme.error_style()));
        } else {
            let review = dialog
                .config_detail_items
                .get(dialog.config_detail_selected);
            let description = match &dialog.config_panel {
                Some(ConfigPanel::Changes) => review.map(|i| i.label.as_str()),
                Some(ConfigPanel::Remove(_)) => None,
                _ => dialog.description.as_deref(),
            }
            .unwrap_or_default();
            let (text, meta) = description.rsplit_once('\n').unwrap_or((description, ""));
            if info.height > 2 {
                lines.push(Line::styled(
                    "─".repeat(info.width as usize),
                    muted_style(theme).fg(theme.border),
                ))
            }
            if !meta.is_empty() {
                lines.push(Line::styled(meta.to_string(), accent_style(theme)));
            }
            if state.config_edit.is_some() && field.is_some_and(ConfigFieldRef::sensitive) {
                lines.push(Line::styled(
                    state.t("config.secret_hint"),
                    muted_style(theme),
                ))
            }
            if let Some(ConfigPanel::Remove(path)) = &dialog.config_panel {
                lines.push(Line::styled(path.join("."), accent_style(theme)));
                lines.push(Line::styled(
                    state.t("config.remove_hint"),
                    muted_style(theme),
                ));
            } else {
                lines.push(Line::styled(text, muted_style(theme)));
            }
        }
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), info);
    }
    render_config_footer(frame, footer, theme, state);
}

fn provider_label_width(width: usize) -> usize {
    (width / 3).min(24)
}

fn render_categories(
    frame: &mut Paint<'_>,
    area: Rect,
    state: &TuiState,
    theme: Theme,
    dialog: &DialogState,
    wide: bool,
) {
    let labels = ConfigTab::ALL.map(|t| state.t(t.label_key()));
    let slot = labels
        .iter()
        .map(|s| display_width(s) + 2)
        .max()
        .unwrap_or(1);
    let count = if wide {
        labels.len()
    } else {
        (area.width as usize / slot).max(1).min(labels.len())
    };
    let start = dialog
        .config_tab
        .index()
        .saturating_sub(count / 2)
        .min(labels.len() - count);
    let width = if wide {
        area.width
    } else {
        area.width / count as u16
    };
    for (i, label) in labels.into_iter().enumerate().skip(start).take(count) {
        let active = i == dialog.config_tab.index();
        if wide {
            render_navigation_row(
                frame,
                Rect::new(area.x, area.y + i as u16, width, 1),
                theme,
                &label,
                active,
                dialog.config_nav,
            );
        } else {
            let row = Rect::new(area.x + (i - start) as u16 * width, area.y, width, 1);
            let style = if active && dialog.config_nav {
                selected_item_style(theme)
            } else if active {
                accent_style(theme)
            } else {
                muted_style(theme)
            };
            frame.render_widget(Paragraph::new(label).centered().style(style), row);
        }
    }
}

pub(super) fn render_config_footer(
    frame: &mut Paint<'_>,
    area: Rect,
    theme: Theme,
    state: &TuiState,
) {
    let Some(dialog) = state.dialog() else {
        return;
    };
    let confirming = dialog.config_close_selected.is_some();
    let editing = state.config_edit.is_some();
    let expanded = dialog.config_expanded.is_some();
    let list_content = dialog.config_panel.is_none()
        && dialog.config_detail_target.is_none()
        && dialog.config_expanded.is_some_and(|index| {
            matches!(
                dialog.config_fields.get(index),
                Some(ConfigFieldRef::List(_))
            )
        });
    let mut hints = if dialog.config_nav && !confirming {
        vec![
            ("↑/↓", state.t("config.categories")),
            ("Enter", state.t("ui.select")),
            ("Esc", state.t("ui.close")),
            ("/", state.t("ui.search")),
            ("Ctrl-S", state.t("ui.save")),
        ]
    } else if matches!(dialog.config_panel, Some(ConfigPanel::Import(_))) {
        vec![
            ("Space", state.t("ui.toggle")),
            ("Enter", state.t("config.import")),
            ("Esc", state.t("ui.cancel")),
        ]
    } else if dialog.config_panel == Some(ConfigPanel::Changes) {
        vec![("Ctrl-S", state.t("ui.save")), ("Esc", state.t("ui.back"))]
    } else if confirming || editing || matches!(dialog.config_panel, Some(ConfigPanel::Remove(_))) {
        vec![
            (
                "Enter",
                state.t(if confirming {
                    "ui.select"
                } else {
                    "ui.confirm"
                }),
            ),
            ("Esc", state.t("ui.cancel")),
        ]
    } else {
        vec![
            ("Ctrl-S", state.t("ui.save")),
            (
                "Esc",
                state.t(if dialog.config_searching || !dialog.query.is_empty() {
                    "ui.cancel"
                } else if expanded {
                    "ui.collapse"
                } else if dialog.config_path.is_empty() && dialog.config_tab == ConfigTab::Overview
                {
                    "ui.close"
                } else {
                    "ui.back"
                }),
            ),
            (
                "Enter",
                state.t(
                    if !expanded
                        && matches!(
                            dialog.config_fields.get(dialog.selected),
                            Some(ConfigFieldRef::NewEntry(_))
                        )
                    {
                        "ui.add"
                    } else if expanded && !list_content {
                        "ui.select"
                    } else {
                        "ui.edit"
                    },
                ),
            ),
        ]
    };
    if !confirming && !editing && list_content {
        hints.push(("a", state.t("ui.add")));
        hints.push(("d", state.t("ui.remove")));
    }
    if !confirming && !editing && !expanded && !dialog.config_nav {
        if dialog.config_dirty {
            hints.push(("Ctrl-D", state.t("config.review")));
        } else {
            hints.remove(0);
        }
        let searching = dialog.config_searching || !dialog.query.is_empty();
        if let Some(path) = dialog.config_entry() {
            if !searching && ConfigFieldRef::default_target(path).is_some() {
                hints.push(("d", state.t("config.set_default")))
            }
            hints.push(("Del", state.t("ui.remove")));
            if !searching
                && !matches!(
                    dialog.config_fields.get(dialog.selected),
                    Some(ConfigFieldRef::Table(_))
                )
            {
                hints.push(("r", state.t("ui.reset")))
            }
        }
        if !searching {
            hints.push(("Tab", state.t("config.categories")));
            hints.push(("/", state.t("ui.search")));
        }
    }
    if !editing && !dialog.config_nav {
        hints.push(("↑/↓", state.t("ui.navigate")));
        if expanded && !confirming {
            hints.push(("←", state.t("ui.collapse")));
        }
    }
    let separator = theme.skin.separator_style.wide();
    let mut spans = Vec::new();
    let mut width = 0;
    for (index, (key, label)) in hints.into_iter().enumerate() {
        let hint_width = display_width(key) + 1 + display_width(&label);
        let separator_width = if spans.is_empty() {
            0
        } else {
            display_width(separator)
        };
        if index >= 2 && width + separator_width + hint_width > area.width as usize {
            break;
        }
        if !spans.is_empty() {
            spans.push(Span::styled(separator, muted_style(theme)));
        }
        spans.push(Span::styled(key, accent_style(theme)));
        spans.push(Span::styled(format!(" {label}"), muted_style(theme)));
        width += separator_width + hint_width;
    }
    frame.render_widget(
        Paragraph::new(Line::from(spans)).style(theme.elevated_style()),
        area,
    );
}

fn render_config_detail(
    frame: &mut Paint<'_>,
    area: Rect,
    theme: Theme,
    dialog: &DialogState,
    state: &TuiState,
) {
    if area.is_empty() {
        return;
    }
    let edit = state.config_edit.as_ref();
    if dialog.config_detail_items.is_empty() {
        let key = if matches!(dialog.config_panel, Some(ConfigPanel::Import(_))) {
            "config.import_loading"
        } else if matches!(
            dialog.config_fields.get(dialog.selected),
            Some(ConfigFieldRef::List(_))
        ) {
            "config.empty_list"
        } else {
            "dialog.no_items"
        };
        frame.render_widget(Paragraph::new(state.t(key)).style(muted_style(theme)), area);
    }
    let rows = area.height as usize;
    let start = dialog
        .config_detail_selected
        .saturating_add(1)
        .saturating_sub(rows)
        .min(dialog.config_detail_items.len().saturating_sub(rows));
    for (index, item) in dialog
        .config_detail_items
        .iter()
        .enumerate()
        .skip(start)
        .take(rows)
    {
        let row = area.y.saturating_add((index - start) as u16);
        let selected = index == dialog.config_detail_selected;
        let row_style = if selected {
            selected_item_style(theme)
        } else {
            item_style(theme)
        };
        let row_area = Rect::new(area.x, row, area.width, 1);
        frame.render_widget(Block::default().style(row_style), row_area);
        let marker = if selected { "● " } else { "  " };
        let editing = edit.filter(|edit| {
            matches!(&edit.field, ConfigFieldRef::ListItem(_, selected) if *selected == index)
        });
        let spans = if let Some(edit) = editing {
            let marker = if area.width < 4 { "" } else { marker };
            let width = area.width.saturating_sub(1) as usize - display_width(marker);
            vec![
                Span::styled(marker, row_style),
                Span::styled(config_edit_text(edit, width, frame.focused()), row_style),
            ]
        } else {
            let checkbox = if matches!(dialog.config_panel, Some(ConfigPanel::Import(_))) {
                if item.checked { "[x] " } else { "[ ] " }
            } else {
                ""
            };
            let label = if matches!(dialog.config_panel, Some(ConfigPanel::Import(_)))
                && item.label != item.id
            {
                format!("{} → {}", item.label, item.id)
            } else if let Some(section) = &item.section {
                format!("{section} / {}", item.label)
            } else {
                item.label.clone()
            };
            let detail = item.detail.as_deref().unwrap_or_default();
            let limit = (area.width as usize).saturating_sub(
                4 + display_width(checkbox) + display_width(detail).min(area.width as usize / 2),
            );
            vec![
                Span::styled(marker, row_style),
                Span::styled(checkbox, row_style),
                Span::styled(truncate_display_width(&label, limit), row_style),
                Span::styled(
                    format!("  {detail}"),
                    if selected {
                        row_style
                    } else {
                        muted_style(theme)
                    },
                ),
            ]
        };
        frame.render_widget(
            Paragraph::new(Line::from(spans)).style(row_style),
            Rect::new(
                row_area.x.saturating_add(1),
                row,
                row_area.width.saturating_sub(1),
                1,
            ),
        );
    }
}

fn config_edit_text(edit: &ConfigEditState, width: usize, focused: bool) -> String {
    if width == 0 {
        return String::new();
    }
    let (before, after) = edit.buffer.split_at(edit.cursor.min(edit.buffer.len()));
    let masked;
    let (before, after) = if edit.field.sensitive() {
        masked = (
            "•".repeat(before.chars().count()),
            "•".repeat(after.chars().count()),
        );
        (masked.0.as_str(), masked.1.as_str())
    } else {
        (before, after)
    };
    let before = before
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t");
    let after = after
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t");
    let after_width = display_width(&after).min(width / 3);
    let before_width = width.saturating_sub(1 + after_width);
    let mut used = 0;
    let mut start = before.len();
    for (index, grapheme) in before.grapheme_indices(true).rev() {
        let next = used + display_width(grapheme);
        if next > before_width {
            break;
        }
        used = next;
        start = index;
    }
    let mut text = before[start..].to_string();
    if focused {
        text.push('▏');
        used += 1;
    }
    for grapheme in after.graphemes(true) {
        let next = used + display_width(grapheme);
        if next > width {
            break;
        }
        used = next;
        text.push_str(grapheme);
    }
    text
}

fn config_breadcrumb(state: &TuiState, dialog: &DialogState) -> String {
    let root = dialog.config_tab.root_path();
    let matches_root = dialog.config_path.len() >= root.len()
        && root
            .iter()
            .zip(dialog.config_path.iter())
            .all(|(expected, actual)| *expected == actual.as_str());
    let rest = if matches_root {
        &dialog.config_path[root.len()..]
    } else {
        &dialog.config_path[..]
    };
    let mut parts = vec![state.t(dialog.config_tab.label_key())];
    for (i, part) in rest.iter().enumerate() {
        let depth = dialog.config_path.len() - rest.len() + i + 1;
        let path = &dialog.config_path[..depth];
        if let [root, provider] = path
            && root == "providers"
        {
            parts.push(
                crate::frontend::tui::presentation::provider_display_name(provider).into_owned(),
            );
        } else if ConfigFieldRef::is_named_entry(path)
            || matches!(path, [root, _] if root == "agents")
        {
            parts.push(part.clone())
        } else {
            parts.push(
                state
                    .t_opt(&format!("config.field.{part}"))
                    .unwrap_or_else(|| part.clone()),
            )
        }
    }
    parts.join(" › ")
}

pub(super) fn render_config_row(
    frame: &mut Paint<'_>,
    area: Rect,
    theme: Theme,
    item: &DialogItem,
    selected: bool,
    field: Option<&ConfigFieldRef>,
    state: &TuiState,
) {
    let style = if selected {
        selected_item_style(theme)
    } else {
        item_style(theme)
    };
    let dim = if selected {
        selected_muted_style(theme)
    } else {
        muted_style(theme)
    };
    frame.render_widget(Block::default().style(style), area);
    let area = area.inner(Margin::new(1, 0));
    let marker = if selected {
        "● "
    } else if item.modified {
        "• "
    } else {
        "  "
    };
    let label = field.map_or_else(|| item.label.clone(), |f| f.label(state, item));
    let edit = state.config_edit.as_ref().filter(|e| {
        selected
            && (field == Some(&e.field)
                || field
                    .and_then(ConfigFieldRef::path)
                    .is_some_and(|p| e.field.path() == Some(p)))
    });
    let width = area.width.saturating_sub(3) as usize;
    let column = if matches!(field.and_then(ConfigFieldRef::path),Some([root,_]) if root=="providers")
    {
        provider_label_width(width)
    } else {
        (width * 2 / 5).min(24)
    };
    let mut spans = vec![Span::styled(
        marker,
        if !selected && item.modified {
            accent_style(theme)
        } else {
            style
        },
    )];
    if let Some(edit) = edit {
        let column = column.min(width.saturating_sub(16));
        let label = truncate_display_width(&label, column);
        let space = column.saturating_sub(display_width(&label));
        spans.push(Span::styled(label, style));
        spans.push(Span::raw(" ".repeat(space + 1)));
        let text = config_edit_text(edit, width.saturating_sub(column + 1), frame.focused());
        spans.push(Span::styled(text, dim));
        if edit.buffer.is_empty() && item.label == "base_url" {
            spans.push(Span::styled("https://api.example.com/v1", dim))
        }
    } else {
        let icon = item.right_detail.as_deref().unwrap_or("");
        let value = match item.detail.as_deref() {
            Some("true") => state.t("config.enabled"),
            Some("false") => state.t("config.disabled"),
            Some("auto")
                if field
                    .and_then(ConfigFieldRef::path)
                    .is_some_and(|p| p.iter().any(|s| s == "capabilities")) =>
            {
                state.t("config.auto")
            }
            Some(text) => text.to_string(),
            None if matches!(
                field,
                Some(ConfigFieldRef::NewField(_) | ConfigFieldRef::Choice(_))
            ) =>
            {
                state.t("config.unset")
            }
            None => String::new(),
        };
        let label_width = if value.is_empty() && item.config_source.is_none() {
            width.saturating_sub(3 + display_width(icon))
        } else {
            column
        };
        let label = truncate_display_width(&label, label_width);
        let padding = label_width.saturating_sub(display_width(&label));
        let label_style = if !selected && matches!(field, Some(ConfigFieldRef::NewEntry(_))) {
            accent_style(theme)
        } else {
            style
        };
        spans.push(Span::styled(label, label_style));
        spans.push(Span::raw(" ".repeat(padding + 1)));
        let source = item.config_source.as_deref().unwrap_or("");
        let available = width.saturating_sub(label_width + display_width(icon) + 3);
        let source = truncate_display_width(source, available / 2);
        let value_width = available.saturating_sub(display_width(&source));
        let value = truncate_display_width(&value, value_width);
        let padding = value_width.saturating_sub(display_width(&value));
        spans.push(Span::styled(value, dim));
        spans.push(Span::raw(" ".repeat(padding + 1)));
        spans.push(Span::styled(
            source,
            if !selected && matches!(field.and_then(ConfigFieldRef::path),Some([root,_]) if root=="providers") {
                dim.fg(theme.success)
            } else {
                dim
            },
        ));
        spans.push(Span::styled(format!(" {icon}"), dim));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)).style(style), area);
}
