use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use ratatui::{
    Frame,
    layout::{Alignment, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Paragraph},
};

use super::{
    ComposerLayout, MeterStyle, SeparatorStyle, Skin, SpinnerStyle, Workspace, style::Page,
};
use crate::agent::{TodoItem, TodoStatus};
use crate::frontend::tui::{
    components::{
        footer::{self, FooterView},
        layout::{SidebarLayout, SidebarSide},
        semantic_spans::truncate_display_width,
    },
    i18n::Translator,
    palette::Palette,
    state::{ModelTokenUsage, TuiState},
    theme::Theme,
};

pub(super) const SKIN: Skin = Skin {
    workspace: Workspace {
        page: Page::Folio,
        sidebar: SidebarSide::Left,
        ..Skin::DEFAULT.workspace
    },
    composer_layout: ComposerLayout::Compact,
    separator_style: SeparatorStyle::Space,
    meter_style: MeterStyle::Hairline,
    spinner_style: SpinnerStyle::Ripple,
    ..Skin::DEFAULT
};

const MARGIN_WIDTH: u16 = 34;
const TAB_ROWS: u16 = 3;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Margin {
    tab: Rect,
    details: bool,
}

impl Margin {
    pub(super) fn tab_clicked(&self, mouse: MouseEvent) -> bool {
        mouse.kind == MouseEventKind::Down(MouseButton::Left)
            && self.tab.contains((mouse.column, mouse.row).into())
    }

    pub(super) fn turn_page(&mut self) {
        self.details = !self.details;
    }

    pub(super) fn reset_geometry(&mut self) {
        self.tab = Rect::default();
    }
}

struct Index<'a> {
    branch: Option<&'a str>,
    model: &'a str,
    permission: &'a str,
    usage: Option<&'a ModelTokenUsage>,
    tasks: &'a [TodoItem],
    translator: Translator,
}

fn tasks(state: &TuiState) -> &[TodoItem] {
    state.latest_todo.as_ref().map_or(&[], |todo| &todo.items)
}

pub(super) fn render(frame: &mut Frame<'_>, state: &mut TuiState, area: Rect, theme: Theme) {
    let has_margin = state.sidebar_available(area.width) && area.height >= 18;
    let mut regions = SidebarLayout {
        main: area,
        sidebar: None,
        overlay: false,
    };
    if has_margin {
        draw_margin(frame, state, &mut regions, theme);
    }
    theme.skin.workspace.render_page(
        frame,
        state,
        area,
        theme,
        regions,
        |frame, state, area, theme| {
            render_status(frame, state, area, theme, has_margin);
        },
    );
}

fn draw_margin(
    frame: &mut Frame<'_>,
    state: &mut TuiState,
    regions: &mut SidebarLayout,
    theme: Theme,
) {
    let area = regions.main;
    regions.main.width -= MARGIN_WIDTH;
    let margin_x = match theme.skin.workspace.sidebar {
        SidebarSide::Left => {
            regions.main.x += MARGIN_WIDTH;
            area.x
        }
        SidebarSide::Right => regions.main.right(),
    };
    let margin = Rect::new(margin_x, area.y, MARGIN_WIDTH, area.height);
    let tab = Rect {
        height: TAB_ROWS,
        ..margin
    };
    state.skin.folio.tab = tab;
    let details = state.skin.folio.details;
    let paper = theme.palette;
    frame.render_widget(
        Block::new().style(Style::default().bg(paper.element_bg)),
        margin,
    );
    draw_tab(frame, tab, details, state.t("sidebar.title"), paper);
    let body = Rect::new(
        margin.x,
        tab.bottom(),
        margin.width,
        margin.height - TAB_ROWS,
    );
    if details {
        regions.sidebar = Some(body);
    } else {
        let index = Index {
            branch: state.git_branch.as_deref(),
            model: &state.model_label,
            permission: &state.permission_mode_label,
            usage: state.active_model_token_usage(),
            tasks: tasks(state),
            translator: state.translator(),
        };
        index.draw(frame, body, paper);
    }
}

fn draw_tab(frame: &mut Frame<'_>, area: Rect, details: bool, title: String, p: Palette) {
    let row = Rect::new(area.x + 2, area.y + 1, area.width - 4, 1);
    let mark = if details {
        "‹ F O L I O"
    } else {
        "▌ F O L I O"
    };
    let emphasis = Style::default()
        .fg(p.sidebar_title.unwrap_or(p.accent))
        .add_modifier(Modifier::BOLD);
    let quiet = Style::default().fg(p.muted_text);
    frame.render_widget(
        Line::styled(mark, if details { quiet } else { emphasis }),
        row,
    );
    let title = if details {
        title
    } else {
        format!("{title} ›")
    };
    frame.render_widget(
        Paragraph::new(Span::styled(title, if details { emphasis } else { quiet }))
            .alignment(Alignment::Right),
        row,
    );
}

fn progress(tasks: &[TodoItem]) -> String {
    let done = tasks
        .iter()
        .filter(|item| item.status == TodoStatus::Completed)
        .count();
    let total = tasks
        .iter()
        .filter(|item| item.status != TodoStatus::Cancelled)
        .count();
    if total == 0 {
        String::new()
    } else {
        format!("{done}/{total}")
    }
}

impl Index<'_> {
    fn draw(&self, frame: &mut Frame<'_>, area: Rect, p: Palette) {
        let width = area.width - 4;
        let row = |y| Rect::new(area.x + 2, area.y + y, width, 1);
        let label = |key: &str| self.translator.t(key);
        let ink = Style::default().fg(p.text);
        let muted = Style::default().fg(p.muted_text);
        let accent = Style::default().fg(p.accent).add_modifier(Modifier::BOLD);
        let rule = || {
            Line::styled(
                "─".repeat(usize::from(width)),
                Style::default().fg(p.border),
            )
        };
        let short = |text: &str| truncate_display_width(text, usize::from(width));
        frame.render_widget(rule(), row(0));
        let compact = area.height < 20;
        let mut y = if compact { 1 } else { 2 };
        for (key, text) in [
            ("sidebar.model", Some(self.model)),
            ("sidebar.git", self.branch),
        ] {
            let Some(text) = text else { continue };
            if compact {
                let prefix = Span::styled(format!("{}  ", label(key)), muted);
                let value =
                    truncate_display_width(text, usize::from(width).saturating_sub(prefix.width()));
                frame.render_widget(Line::from(vec![prefix, Span::styled(value, ink)]), row(y));
                y += 1;
            } else {
                frame.render_widget(Line::styled(label(key), muted), row(y));
                frame.render_widget(Line::styled(short(text), ink), row(y + 1));
                y += 3;
            }
        }
        let mut end = area.height - 1;
        if let Some(usage) = self.usage.filter(|usage| usage.context_window_tokens > 0) {
            let ratio = (usage.used_tokens as f64 / usage.context_window_tokens as f64).min(1.0);
            let used = (ratio * f64::from(width)).round() as usize;
            let color = if ratio >= 0.9 { p.warning } else { p.accent };
            end -= 3;
            frame.render_widget(
                Line::styled(label("sidebar.context_usage"), muted),
                row(end),
            );
            frame.render_widget(
                Paragraph::new(Span::styled(
                    format!("{:.0}%", ratio * 100.0),
                    Style::default().fg(color),
                ))
                .alignment(Alignment::Right),
                row(end),
            );
            frame.render_widget(
                Line::from(vec![
                    Span::styled("━".repeat(used), Style::default().fg(color)),
                    Span::styled(
                        "─".repeat(usize::from(width) - used),
                        Style::default().fg(p.border),
                    ),
                ]),
                row(end + 1),
            );
        }
        frame.render_widget(rule(), row(y));
        y += 2;
        if self.tasks.is_empty() {
            frame.render_widget(Line::styled(label("sidebar.permission"), muted), row(y));
            frame.render_widget(
                Line::styled(
                    short(self.permission),
                    ink.fg(p.permission_color(self.permission)),
                ),
                row(y + 1),
            );
            return;
        }
        frame.render_widget(Line::styled(label("sidebar.todos"), muted), row(y));
        frame.render_widget(
            Paragraph::new(Span::styled(progress(self.tasks), accent)).alignment(Alignment::Right),
            row(y),
        );
        y += 1;
        let slots = usize::from(end.saturating_sub(y + 1).max(1));
        let focus = self
            .tasks
            .iter()
            .position(|t| t.status == TodoStatus::InProgress)
            .or_else(|| {
                self.tasks
                    .iter()
                    .position(|t| matches!(t.status, TodoStatus::Pending | TodoStatus::Blocked))
            })
            .unwrap_or(self.tasks.len() - 1);
        let first = focus
            .saturating_sub(slots / 3)
            .min(self.tasks.len().saturating_sub(slots));
        for task in self.tasks.iter().skip(first).take(slots) {
            let (marker, color) = task_mark(&task.status, p);
            let text = truncate_display_width(
                task.content.lines().next().unwrap_or_default(),
                usize::from(width) - 3,
            );
            let style = match task.status {
                TodoStatus::InProgress => ink.add_modifier(Modifier::BOLD),
                TodoStatus::Completed | TodoStatus::Cancelled => muted,
                _ => ink,
            };
            frame.render_widget(
                Line::from(vec![
                    Span::styled(marker, Style::default().fg(color)),
                    Span::styled(text, style),
                ]),
                row(y),
            );
            y += 1;
        }
    }
}

fn task_mark(status: &TodoStatus, p: Palette) -> (&'static str, Color) {
    match status {
        TodoStatus::Completed => ("✓  ", p.success),
        TodoStatus::InProgress => ("›  ", p.user),
        TodoStatus::Pending => ("·  ", p.muted_text),
        TodoStatus::Blocked => ("!  ", p.warning),
        TodoStatus::Cancelled => ("–  ", p.dim_text),
    }
}

fn render_status(
    frame: &mut Frame<'_>,
    state: &TuiState,
    mut area: Rect,
    theme: Theme,
    has_margin: bool,
) {
    let mut footer = FooterView::from(state);
    if has_margin {
        footer.git_branch = None;
    } else if area.width >= 40 {
        let count = if !state.is_read_only_child_view() && area.width >= 64 {
            progress(tasks(state))
        } else {
            String::new()
        };
        let tag = Line::from(vec![
            Span::styled(
                " FOLIO ",
                theme.selection_style().add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                if count.is_empty() {
                    count
                } else {
                    format!("  {count}")
                },
                Style::default().fg(theme.user),
            ),
        ]);
        let width = tag.width() as u16;
        frame.render_widget(tag, area);
        area.x += width;
        area.width -= width;
    }
    footer::render_view(frame, &footer, area, theme);
}

#[cfg(test)]
#[path = "../../../../tests/internal/frontend/tui/skin/folio_tests.rs"]
mod tests;
