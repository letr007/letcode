//! Shell/command tool card output rendering.

use ratatui::style::{Modifier, Style};

use super::semantic_spans::*;
use crate::frontend::tui::{
    measure::wrap_text_to_width,
    theme::Theme,
    timeline::{ToolExecutionStatus, ToolView},
    transcript_render::{Break, SemanticLine, SemanticSpan},
};

pub(super) fn render_shell_output_lines(
    tool: &ToolView,
    theme: Theme,
    width: usize,
    frame: usize,
    expanded_output: bool,
) -> Vec<SemanticLine<Style>> {
    let Some(data) = tool_output_data(tool) else {
        return Vec::new();
    };

    if let Some(error) = data.get("error").and_then(serde_json::Value::as_str) {
        return render_output_section(
            "error",
            error,
            theme.error_style().bg(theme.root_bg),
            theme,
            width,
            expanded_output,
        );
    }

    let stdout = data
        .get("stdout")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    let stderr = data
        .get("stderr")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    if stdout.trim().is_empty() && stderr.trim().is_empty() {
        return Vec::new();
    }

    let show_expand_hint = !expanded_output
        && [stdout, stderr]
            .into_iter()
            .any(|output| output.lines().count() > COMPACT_SHELL_BODY_LINES);
    let mut lines = render_shell_card_header_lines(tool, theme, width, frame);
    if !stdout.trim().is_empty() || !stderr.trim().is_empty() {
        mark_last_source_boundary(&mut lines, Break::BlockBreak);
    }
    if !stdout.trim().is_empty() {
        lines.extend(render_shell_output_section(
            output_title("stdout", data.get("stdout_truncated")),
            stdout,
            root_text_style(theme),
            theme,
            width,
            expanded_output,
        ));
    }
    if !stderr.trim().is_empty() {
        if !stdout.trim().is_empty() {
            mark_last_source_boundary(&mut lines, Break::BlockBreak);
        }
        if lines.len() > 4 {
            lines.push(render_card_line(
                &[],
                Style::default().bg(theme.card_bg()),
                theme,
                width,
            ));
        }
        lines.extend(render_shell_output_section(
            output_title("stderr", data.get("stderr_truncated")),
            stderr,
            root_text_style(theme),
            theme,
            width,
            expanded_output,
        ));
    }
    if show_expand_hint {
        lines.push(render_card_line(
            &[(
                "… click to expand for details".to_string(),
                root_muted_style(theme).bg(theme.card_bg()),
            )],
            Style::default().bg(theme.card_bg()),
            theme,
            width,
        ));
        lines.push(render_card_line(
            &[],
            Style::default().bg(theme.card_bg()),
            theme,
            width,
        ));
    }
    lines
}

pub(super) fn mark_last_source_boundary(lines: &mut [SemanticLine<Style>], boundary: Break) {
    if let Some(line) = lines
        .iter_mut()
        .rev()
        .find(|line| line.spans.iter().any(|span| span.copy))
    {
        line.boundary = boundary;
    }
}

pub(super) fn render_shell_card_header_lines(
    tool: &ToolView,
    theme: Theme,
    width: usize,
    frame: usize,
) -> Vec<SemanticLine<Style>> {
    let mut lines = Vec::new();
    let command = shell_command(tool);
    let title = shell_card_title(tool, command.as_deref());
    let glyph = if tool.status == ToolExecutionStatus::Running {
        PROCESS_FRAMES[frame % PROCESS_FRAMES.len()]
    } else {
        "#"
    };

    lines.push(render_card_line(
        &[],
        Style::default().bg(theme.card_bg()),
        theme,
        width,
    ));
    lines.push(render_card_line(
        &[(format!("{glyph} {title}"), shell_card_title_style(theme))],
        Style::default().bg(theme.card_bg()),
        theme,
        width,
    ));
    lines.push(render_card_line(
        &[],
        Style::default().bg(theme.card_bg()),
        theme,
        width,
    ));

    if let Some(command) = command {
        let command_width = shell_card_content_width(width).saturating_sub(2).max(1);
        for (index, wrapped) in wrap_text_to_width(&command, command_width)
            .into_iter()
            .enumerate()
        {
            let prompt = if index == 0 { "$ " } else { "  " };
            lines.push(render_card_line_with_guide(
                &[
                    SemanticSpan::decoration(prompt, shell_card_command_style(theme)),
                    SemanticSpan::source(wrapped, shell_card_command_style(theme)),
                ],
                Style::default().bg(theme.card_bg()),
                theme.card_guide(),
                theme,
                width,
                Break::SoftWrap,
            ));
        }
        lines.push(render_card_line(
            &[],
            Style::default().bg(theme.card_bg()),
            theme,
            width,
        ));
    }

    lines
}

pub(super) fn render_shell_output_section(
    title: &str,
    text: &str,
    text_style: Style,
    theme: Theme,
    width: usize,
    expanded_output: bool,
) -> Vec<SemanticLine<Style>> {
    let mut lines = Vec::new();
    lines.push(render_card_line(
        &[(
            title.to_string(),
            root_muted_style(theme)
                .bg(theme.card_bg())
                .add_modifier(Modifier::BOLD),
        )],
        Style::default().bg(theme.card_bg()),
        theme,
        width,
    ));
    lines.push(render_card_line(
        &[],
        Style::default().bg(theme.card_bg()),
        theme,
        width,
    ));
    lines.extend(render_tail_limited_text_lines(
        text,
        text_style,
        theme,
        width,
        expanded_output,
    ));
    lines.push(render_card_line(
        &[],
        Style::default().bg(theme.card_bg()),
        theme,
        width,
    ));
    lines
}

pub(super) fn shell_command(tool: &ToolView) -> Option<String> {
    tool_arguments(tool)
        .as_ref()
        .and_then(|args| value_str(Some(args), "command"))
        .map(ToOwned::to_owned)
}

pub(super) fn shell_card_title(tool: &ToolView, command: Option<&str>) -> String {
    if let Some(title) = tool_arguments(tool)
        .as_ref()
        .and_then(|args| value_str(Some(args), "title"))
        .map(str::trim)
        .filter(|title| !title.is_empty())
    {
        return title.to_string();
    }
    command
        .map(str::trim)
        .filter(|command| !command.is_empty())
        .map(str::to_string)
        .or_else(|| {
            let summary = tool.summary.trim();
            (!summary.is_empty()).then(|| summary.to_string())
        })
        .unwrap_or_else(|| "Runs command".to_string())
}

pub(super) fn shell_card_title_style(theme: Theme) -> Style {
    Style::default()
        .fg(theme.accent)
        .bg(theme.card_bg())
        .add_modifier(Modifier::BOLD)
}

pub(super) fn shell_card_command_style(theme: Theme) -> Style {
    Style::default().fg(theme.text).bg(theme.card_bg())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shell_tool(arguments: &str) -> ToolView {
        ToolView {
            call_id: "call-1".into(),
            name: "shell__exec".into(),
            summary: "shell__exec fallback".into(),
            arguments: Some(arguments.into()),
            output: None,
            status: ToolExecutionStatus::Succeeded,
        }
    }

    #[test]
    fn shell_card_header_prefers_the_command_title() {
        let tool = shell_tool(r#"{"command":"cargo test","title":"运行测试"}"#);
        assert_eq!(shell_card_title(&tool, Some("cargo test")), "运行测试");
    }

    #[test]
    fn shell_card_header_keeps_the_raw_command_without_a_title() {
        let tool = shell_tool(r#"{"command":"[Console]::OutputEncoding.WebName; chcp"}"#);
        assert_eq!(
            shell_card_title(&tool, Some("[Console]::OutputEncoding.WebName; chcp")),
            "[Console]::OutputEncoding.WebName; chcp"
        );
    }
}
