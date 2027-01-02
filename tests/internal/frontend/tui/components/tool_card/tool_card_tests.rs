use super::*;
use crate::frontend::tui::timeline::{PermissionPromptStatus, ToolExecutionStatus};
use serde_json::json;

fn question_tool(arguments: Option<serde_json::Value>, data: serde_json::Value) -> ToolView {
    ToolView {
        timing: Default::default(),
        call_id: "question-1".into(),
        name: crate::tool::names::TOOL_QUESTION.into(),
        summary: "Question 2 fields".into(),
        arguments: arguments.map(|value| value.to_string()),
        output: Some(json!({"ok": true, "data": data}).to_string()),
        status: ToolExecutionStatus::Succeeded,
    }
}

fn copy_card_document(document: Document<Style>) -> String {
    use crate::frontend::tui::{
        components::transcript::TranscriptRenderCacheEntry,
        state::{SelectionAnchor, TextSelection, TuiState},
    };
    let last = document.lines.len().saturating_sub(1);
    let mut state = TuiState::default();
    state
        .transcript_render_cache
        .set_entries_for_test(vec![TranscriptRenderCacheEntry {
            revision: None,
            document,
        }]);
    state.text_selection = Some(TextSelection {
        start: SelectionAnchor {
            item_index: 0,
            rendered_line_offset: 0,
            char_offset: 0,
        },
        end: SelectionAnchor {
            item_index: 0,
            rendered_line_offset: last,
            char_offset: usize::MAX,
        },
    });
    crate::frontend::tui::selection::extract_selected_text(&state)
}

fn rendered_question(tool: &ToolView, width: usize) -> Vec<String> {
    render_tool_card_lines(tool, Theme::dark(), width)
        .into_iter()
        .map(|line| line.to_string())
        .collect()
}

fn plain_question_lines(tool: &ToolView, width: usize) -> Vec<String> {
    let prefix = format!("{TOOL_GUIDE_GLYPH}  ");
    rendered_question(tool, width)
        .into_iter()
        .map(|line| {
            line.strip_prefix(&prefix)
                .unwrap_or(&line)
                .trim_end()
                .to_string()
        })
        .collect()
}

fn assert_question_padding_frame(tool: &ToolView, width: usize) {
    let lines = render_tool_card_lines(tool, Theme::dark(), width);
    let surface = Theme::dark().element_bg;
    for line in [
        lines.first().expect("top padding"),
        lines.last().expect("bottom padding"),
    ] {
        assert_eq!(line.spans[0].content, TOOL_GUIDE_GLYPH);
        assert!(
            line.spans[0].style
                == Style::default()
                    .fg(Theme::dark().card_guide())
                    .bg(Theme::dark().root_bg)
                && line.spans[1].content == "  "
                && line.spans[1].style.bg == Some(surface)
                && line.spans[2..]
                    .iter()
                    .all(|span| span.style.bg == Some(surface))
        );
        assert_eq!(display_width(&line.to_string()), width);
    }
}

#[test]
fn truncation_uses_display_width_and_preserves_graphemes() {
    assert_eq!(truncate_display_width("abcdef", 0), "");
    assert_eq!(truncate_display_width("你好吗", 5), "你好…");
    assert_eq!(truncate_display_width("e\u{301}xy", 2), "e\u{301}…");
    assert_eq!(truncate_display_width("👩‍💻xy", 3), "👩‍💻…");
}

#[test]
fn non_successful_question_does_not_render_the_response_card() {
    let mut tool = question_tool(
        Some(
            json!({"questions": [{"header": "Mode", "question": "Which mode should we use?", "options": [], "multiple": false}]}),
        ),
        json!({"answers": [["Fast"]]}),
    );
    tool.status = ToolExecutionStatus::Running;

    let rendered = rendered_question(&tool, 80).join("\n");
    assert!(rendered.contains("Waiting for answer"), "{rendered}");
    assert!(!rendered.contains("# User response"), "{rendered}");
    assert!(
        !rendered.contains("Which mode should we use?"),
        "{rendered}"
    );
    assert!(!rendered.contains("Fast"), "{rendered}");
}

#[test]
fn question_card_wraps_without_overflow_at_narrow_width() {
    let tool = question_tool(
        Some(
            json!({"questions": [{"question": "A long question that must wrap safely in a narrow terminal", "header": "Mode", "options": [], "multiple": false}]}),
        ),
        json!({"answers": [["A custom answer that must also wrap safely"]]}),
    );
    let lines = rendered_question(&tool, 24);

    assert!(
        lines.iter().any(|line| line.contains("custom")),
        "{lines:?}"
    );
    assert!(
        lines.iter().all(|line| display_width(line) <= 24),
        "{lines:?}"
    );
}

#[test]
fn malformed_question_output_falls_back_to_a_human_trace_without_field_noise() {
    let tool = question_tool(None, json!({"answers": "bad"}));
    let rendered = rendered_question(&tool, 60).join("\n");

    assert!(rendered.contains("Question answered"), "{rendered}");
    assert!(!rendered.contains("fields"), "{rendered}");
}

#[test]
fn question_label_aware_wrapping_preserves_long_ascii_and_cjk_text() {
    let ascii = "The complete ASCII question must survive a long header on the first line";
    let cjk = "完整的中文问题与回答不能因为标签而丢失";
    let tool = question_tool(
        Some(json!({"questions": [
            {"header": "A deliberately long header label", "question": ascii, "options": [], "multiple": false},
            {"header": "中文标签很长", "question": cjk, "options": [], "multiple": false}
        ]})),
        json!({"answers": [["The complete ASCII answer must also survive wrapping"], [cjk]]}),
    );
    let rendered = rendered_question(&tool, 32)
        .iter()
        .map(String::as_str)
        .collect::<String>();
    let compact = rendered
        .chars()
        .filter(|ch| !ch.is_whitespace() && *ch != TOOL_GUIDE_GLYPH.chars().next().unwrap())
        .collect::<String>();

    assert!(
        compact.contains(
            &ascii
                .chars()
                .filter(|ch| !ch.is_whitespace())
                .collect::<String>()
        ),
        "{rendered}"
    );
    assert!(compact.contains(cjk), "{rendered}");
    assert!(
        compact.contains("ThecompleteASCIIanswermustalsosurvivewrapping"),
        "{rendered}"
    );
}

#[test]
fn question_card_is_safe_at_extremely_narrow_widths() {
    let tool = question_tool(
        Some(
            json!({"questions": [{"header": "Mode", "question": "你好", "options": [], "multiple": false}]}),
        ),
        json!({"answers": [["好的"]]}),
    );
    for width in 0..=2 {
        assert!(rendered_question(&tool, width).len() <= 1);
    }
}

#[test]
fn question_card_preserves_complete_responses_across_widths() {
    let cases = [
        (
            "Implementation preferences",
            "Which changes should be included in the implementation?".to_string(),
            vec![
                (1..=16)
                    .map(|index| {
                        format!(
                            "Step {index}: review the changes and verify the observable behavior."
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n"),
                "Keep unrelated code unchanged.".to_string(),
            ],
        ),
        (
            "验证范围",
            "是否需要在不同终端宽度下核对完整内容和复制结果？".to_string(),
            vec!["需要。\n保留原始换行和空格。".to_string()],
        ),
    ];
    let questions = cases
        .iter()
        .map(|(header, question, _)| {
            json!({
                "header": header, "question": question, "options": [], "multiple": false
            })
        })
        .collect::<Vec<_>>();
    let answers = cases
        .iter()
        .map(|(_, _, answers)| answers)
        .collect::<Vec<_>>();
    let expected = cases
        .iter()
        .map(|(header, question, answers)| format!("{header}\n{question}\n{}", answers.join(" · ")))
        .collect::<Vec<_>>()
        .join("\n");
    let tool = question_tool(
        Some(json!({"questions": questions})),
        json!({"answers": answers}),
    );
    let translator =
        crate::frontend::tui::i18n::Translator::new(crate::frontend::tui::i18n::Language::En);
    for width in [18, 40, 100] {
        for expanded in [false, true] {
            let document =
                render_tool_card_document(&tool, Theme::dark(), width, 0, expanded, &translator);
            assert!(document.validate());
            let lines = crate::frontend::tui::transcript_ratatui::document_to_ratatui(&document);
            assert!(
                lines
                    .iter()
                    .all(|line| display_width(&line.to_string()) <= width)
            );
            assert_eq!(
                copy_card_document(document),
                expected,
                "{width}, expanded={expanded}"
            );
        }
    }
}

#[test]
fn question_card_styles_questions_muted_and_answers_as_body_text() {
    let tool = question_tool(
        Some(
            json!({"questions": [{"header": "Mode", "question": "Which mode should we use?", "options": [], "multiple": false}]}),
        ),
        json!({"answers": [["Fast mode"]]}),
    );
    let theme = Theme::dark();
    let lines = render_tool_card_lines(&tool, theme, 80);
    let style_of = |needle: &str| {
        lines
            .iter()
            .flat_map(|line| &line.spans)
            .find(|span| span.content.contains(needle))
            .map(|span| span.style)
            .unwrap_or_else(|| panic!("missing {needle}"))
    };

    let question = style_of("Which mode should we use?");
    assert_eq!(question.fg, Some(theme.muted_text));
    assert!(
        !question
            .add_modifier
            .contains(ratatui::style::Modifier::BOLD)
    );
    assert_eq!(style_of("Fast mode").fg, Some(theme.text));
    assert_eq!(style_of("# User response").fg, Some(theme.accent));
}

#[test]
fn waiting_subagent_card_shows_foreground_state() {
    let tool = ToolView {
        timing: Default::default(),
        call_id: "background-call".into(),
        name: "agent__explore".into(),
        summary: "search__rg — searching wait flow".into(),
        arguments: Some(json!({"task": "inspect wait flow"}).to_string()),
        output: Some(
            json!({
                "run_id": "run-bg",
                "child_session_id": "child-bg",
                "agent_name": "explorer",
                "status": "running",
                "summary": "search__rg — searching wait flow",
                "waiting": true,
                "active": true,
                "background": false
            })
            .to_string(),
        ),
        status: ToolExecutionStatus::Running,
    };

    let rendered = render_tool_card_lines_with_frame(&tool, Theme::dark(), 120, 0, false)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");

    assert!(rendered.contains("waiting explorer"), "{rendered}");
    assert!(rendered.contains("search__rg"), "{rendered}");
    assert!(!rendered.contains("background"), "{rendered}");
    assert!(!rendered.contains("active"), "{rendered}");
    assert!(!rendered.contains("agent__wait"), "{rendered}");
}

#[test]
fn subagent_card_falls_back_for_missing_or_invalid_structured_results() {
    for structured_result in [
        serde_json::json!("not an object"),
        serde_json::json!({"status": "completed", "summary": "partial"}),
    ] {
        let tool = ToolView {
            timing: Default::default(),
            call_id: "run-fallback".into(),
            name: "agent__explore".into(),
            summary: "explorer completed".into(),
            arguments: None,
            output: Some(
                serde_json::json!({
                    "data": {
                        "agent_name": "explorer",
                        "status": "completed",
                        "summary": "fallback summary",
                        "child_session_id": "child-fallback",
                        "structured_result": structured_result
                    }
                })
                .to_string(),
            ),
            status: ToolExecutionStatus::Succeeded,
        };

        let rendered = render_tool_card_lines(&tool, Theme::dark(), 120)
            .into_iter()
            .map(|line| line.to_string())
            .collect::<Vec<_>>();
        assert_eq!(rendered.len(), 1, "{rendered:?}");
        assert!(
            rendered[0].contains("completed explorer fallback summary"),
            "{rendered:?}"
        );
        assert!(!rendered[0].contains("run run-fallback"), "{rendered:?}");
    }
}

#[test]
fn subagent_card_shows_a_child_verdict_that_differs_from_the_run_status() {
    let tool = ToolView {
        timing: Default::default(),
        call_id: "run-verdict".into(),
        name: "agent__oracle".into(),
        summary: "oracle completed".into(),
        arguments: None,
        output: Some(
            serde_json::json!({
                "data": {
                    "agent_name": "oracle",
                    "status": "completed",
                    "summary": "gate not passed",
                    "child_session_id": "child-verdict",
                    "structured_result": {
                        "status": "changes_requested",
                        "summary": "Gate1 not passed",
                        "malformed": false,
                        "run_id": "run-verdict",
                        "child_session_id": "child-verdict"
                    }
                }
            })
            .to_string(),
        ),
        status: ToolExecutionStatus::Succeeded,
    };

    let rendered = render_tool_card_lines(&tool, Theme::dark(), 120)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>();
    assert!(
        rendered[0].contains("completed · changes_requested"),
        "{rendered:?}"
    );
}

#[test]
fn subagent_card_collapsed_and_expanded_render_all_structured_items() {
    let tool = ToolView {
        timing: Default::default(),
        call_id: "run-expanded".into(),
        name: "agent__explore".into(),
        summary: "explorer completed".into(),
        arguments: None,
        output: Some(
            serde_json::json!({
                "data": {
                    "agent_name": "explorer",
                    "status": "completed",
                    "summary": "short card summary",
                    "child_session_id": "child-expanded",
                    "structured_result": {
                        "status": "completed",
                        "summary": "The complete expanded summary survives across transcript rows.",
                        "malformed": false,
                        "blockers": ["blocker one", "blocker two"],
                        "findings": ["finding one", "finding two"],
                        "next_steps": ["next step one", "next step two"],
                        "validation": ["validation one", "validation two"],
                        "files_changed": ["changed one", "changed two"],
                        "files_read": ["read one", "read two"],
                        "commands_run": ["command one", "command two"],
                        "run_id": "run-expanded",
                        "child_session_id": "child-expanded"
                    }
                }
            })
            .to_string(),
        ),
        status: ToolExecutionStatus::Succeeded,
    };

    let collapsed = render_tool_card_lines_with_frame(&tool, Theme::dark(), 80, 0, false)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>();
    let expanded = render_tool_card_lines_with_frame(&tool, Theme::dark(), 80, 0, true)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>();
    let collapsed_text = collapsed.join("\n");
    let expanded_text = expanded.join("\n");

    assert_ne!(collapsed, expanded);
    assert!(collapsed_text.contains("expand"), "{collapsed_text}");
    assert!(!collapsed_text.contains("blocker one"), "{collapsed_text}");
    assert!(!collapsed_text.contains("command two"), "{collapsed_text}");
    assert!(
        expanded_text.contains("The complete expanded summary survives across transcript rows."),
        "{expanded_text}"
    );
    for item in [
        "blocker one",
        "blocker two",
        "finding one",
        "finding two",
        "next step one",
        "next step two",
        "validation one",
        "validation two",
        "changed one",
        "changed two",
        "read one",
        "read two",
        "command one",
        "command two",
    ] {
        assert!(
            expanded_text.contains(item),
            "missing {item}: {expanded_text}"
        );
    }
}

#[test]
fn send_card_shows_queue_acceptance_and_copyable_message() {
    let message = "完整消息，保留空格  和换行\nsecond line";
    let tool = ToolView {
        timing: Default::default(),
        call_id: "send-call".into(),
        name: crate::tool::names::TOOL_AGENT_SEND.into(),
        summary: "agent__send completed".into(),
        arguments: Some(serde_json::json!({"session_id": "child-target", "message": message}).to_string()),
        output: Some(serde_json::json!({"data": {"session_id": "child-target", "accepted": true, "queued": 1}}).to_string()),
        status: ToolExecutionStatus::Succeeded,
    };
    let translator =
        crate::frontend::tui::i18n::Translator::new(crate::frontend::tui::i18n::Language::En);
    for width in [0, 1, 2, 3, 4, 5, 10, 32, 80] {
        for expanded in [false, true] {
            let document =
                render_tool_card_document(&tool, Theme::dark(), width, 0, expanded, &translator);
            assert!(document.validate());
            for span in document.lines.iter().flat_map(|line| &line.spans) {
                if let Some(source) = span.source {
                    assert_eq!(
                        span.text,
                        document.source_blocks[source.block_index]
                            .source
                            .chars()
                            .skip(source.start)
                            .take(source.end - source.start)
                            .collect::<String>()
                    );
                }
            }
            let lines = crate::frontend::tui::transcript_ratatui::document_to_ratatui(&document);
            assert!(
                lines
                    .iter()
                    .all(
                        |line| crate::frontend::tui::measure::display_width(&line.to_string())
                            <= width
                    )
            );
            if width == 80 {
                let rendered = lines
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("\n");
                assert!(rendered.contains("queued send child-target"), "{rendered}");
                assert!(!rendered.contains("completed"), "{rendered}");
                if expanded {
                    assert!(
                        document
                            .source_blocks
                            .iter()
                            .any(|block| block.source == message)
                    );
                    assert!(
                        document
                            .breaks
                            .contains(&crate::frontend::tui::transcript_render::Break::HardBreak)
                    );
                } else {
                    assert!(rendered.contains("expand"), "{rendered}");
                }
            }
        }
    }
}

#[test]
fn peer_send_card_shows_tool_status_and_copyable_message() {
    let message = "完整消息，保留空格  和换行\nsecond line";
    let translator =
        crate::frontend::tui::i18n::Translator::new(crate::frontend::tui::i18n::Language::En);
    for status in [ToolExecutionStatus::Succeeded, ToolExecutionStatus::Failed] {
        let tool = ToolView {
        timing: Default::default(),
            call_id: "peer-send-call".into(),
            name: crate::tool::names::TOOL_PEER_SEND.into(),
            summary: "peer__send completed".into(),
            arguments: Some(serde_json::json!({
                "to": {"instance_id": "peer-instance", "session_id": "peer-target", "generation": 7},
                "message": message
            }).to_string()),
            output: Some(if status == ToolExecutionStatus::Succeeded {
                serde_json::json!({"data": {"status": "written"}}).to_string()
            } else {
                serde_json::json!({"error": {"message": "connection refused"}}).to_string()
            }),
            status,
        };
        for width in [0, 1, 2, 3, 4, 5, 10, 32, 80] {
            for expanded in [false, true] {
                let document = render_tool_card_document(
                    &tool,
                    Theme::dark(),
                    width,
                    0,
                    expanded,
                    &translator,
                );
                assert!(document.validate());
                let lines =
                    crate::frontend::tui::transcript_ratatui::document_to_ratatui(&document);
                assert!(
                    lines
                        .iter()
                        .all(|line| display_width(&line.to_string()) <= width)
                );
                if width == 80 {
                    let rendered = lines
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join("\n");
                    assert!(rendered.contains("send peer-target"), "{rendered}");
                    assert!(!rendered.contains("queued"), "{rendered}");
                    if status == ToolExecutionStatus::Succeeded {
                        assert!(rendered.contains("completed"), "{rendered}");
                    } else {
                        assert!(rendered.contains("failed"), "{rendered}");
                        if expanded {
                            assert!(rendered.contains("connection refused"), "{rendered}");
                        }
                    }
                    if expanded {
                        assert!(
                            document
                                .source_blocks
                                .iter()
                                .any(|block| block.source == message)
                        );
                    } else {
                        assert!(rendered.contains("expand"), "{rendered}");
                    }
                }
            }
        }
    }
}

#[test]
fn subagent_card_summary_only_expands_and_remains_copyable() {
    let tool = ToolView {
        timing: Default::default(),
        call_id: "run-summary-only".into(),
        name: "agent__explore".into(),
        summary: "explorer completed".into(),
        arguments: None,
        output: Some(
            serde_json::json!({
                "data": {
                    "agent_name": "explorer",
                    "status": "completed",
                    "summary": "fallback summary",
                    "child_session_id": "child-summary-only",
                    "structured_result": {
                        "status": "completed",
                        "summary": "A summary-only structured result expands in full.",
                        "malformed": false,
                        "blockers": [],
                        "findings": [],
                        "next_steps": [],
                        "validation": [],
                        "files_changed": [],
                        "files_read": [],
                        "commands_run": [],
                        "run_id": "run-summary-only",
                        "child_session_id": "child-summary-only"
                    }
                }
            })
            .to_string(),
        ),
        status: ToolExecutionStatus::Succeeded,
    };

    let collapsed = render_tool_card_lines_with_frame(&tool, Theme::dark(), 80, 0, false)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>();
    let expanded_document = render_tool_card_document(
        &tool,
        Theme::dark(),
        80,
        0,
        true,
        &crate::frontend::tui::i18n::Translator::new(crate::frontend::tui::i18n::Language::En),
    );
    let expanded = render_tool_card_lines_with_frame(&tool, Theme::dark(), 80, 0, true)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>();

    assert!(
        collapsed
            .join("\n")
            .contains("completed explorer fallback summary")
    );
    assert!(collapsed.join("\n").contains("expand"));
    assert!(
        expanded
            .join("\n")
            .contains("A summary-only structured result expands in full.")
    );
    assert!(
        expanded_document
            .lines
            .iter()
            .flat_map(|line| &line.spans)
            .any(|span| {
                span.source.is_some() && span.text.contains("A summary-only structured result")
            })
    );
    assert!(expanded_document.validate());
}

#[test]
fn subagent_card_keeps_structured_details_width_safe_and_truncated() {
    let tool = ToolView {
        timing: Default::default(),
        call_id: "run-narrow".into(),
        name: "agent__fixer".into(),
        summary: "fixer completed".into(),
        arguments: None,
        output: Some(
            serde_json::json!({
                "data": {
                    "run_id": "run-narrow-with-a-long-identifier",
                    "child_session_id": "child-narrow-with-a-long-identifier",
                    "agent_name": "fixer",
                    "status": "completed",
                    "summary": "a very long summary that must be clipped",
                    "structured_result": {
                        "status": "completed",
                        "summary": "a very long summary that must be clipped",
                        "malformed": false,
                        "findings": ["a very long finding that must be clipped"],
                        "files_read": ["src/one.rs", "src/two.rs"],
                        "files_changed": ["src/changed.rs"],
                        "commands_run": ["cargo test --all-targets"],
                        "validation": ["cargo test passed"],
                        "blockers": [],
                        "next_steps": ["a very long next step that must be clipped"],
                        "run_id": "run-narrow-with-a-long-identifier",
                        "child_session_id": "child-narrow-with-a-long-identifier"
                    }
                }
            })
            .to_string(),
        ),
        status: ToolExecutionStatus::Succeeded,
    };

    for expanded_output in [false, true] {
        let rendered =
            render_tool_card_lines_with_frame(&tool, Theme::dark(), 32, 0, expanded_output);
        assert!(rendered.iter().any(|line| line.to_string().contains('…')));
        assert!(
            rendered
                .iter()
                .all(|line| display_width(&line.to_string()) <= 32),
            "{rendered:?}"
        );
    }
}

#[test]
fn subagent_card_distinguishes_hard_and_logical_failures() {
    for (status, status_label, failure_kind, summary) in [
        ("failed", "failed", "hard", "provider connection failed"),
        (
            "failed",
            "failed",
            "logical",
            "out-of-scope changes detected",
        ),
        ("timed_out", "timed out", "hard", "provider timed out"),
        (
            "cancelled",
            "cancelled",
            "logical",
            "task was cancelled by the delegate",
        ),
    ] {
        let tool = ToolView {
            timing: Default::default(),
            call_id: "run-failure".into(),
            name: "agent__fixer".into(),
            summary: summary.into(),
            arguments: None,
            output: Some(
                serde_json::json!({
                    "data": {
                        "agent_name": "fixer",
                        "status": status,
                        "failure_kind": failure_kind,
                        "summary": summary,
                        "child_session_id": "child-session-1234567890"
                    }
                })
                .to_string(),
            ),
            status: ToolExecutionStatus::Failed,
        };

        let rendered = render_tool_card_lines(&tool, Theme::dark(), 140)
            .into_iter()
            .map(|line| line.to_string())
            .collect::<Vec<_>>();

        assert_eq!(rendered.len(), 1, "{rendered:?}");
        assert!(
            rendered[0].contains(&format!("{status_label} [{failure_kind}] fixer {summary}")),
            "{}",
            rendered[0]
        );
    }
}

#[test]
fn permission_card_lines_use_composer_style_status_guide() {
    let permission = PermissionView {
        call_id: "perm-fill".into(),
        tool_name: "shell__exec".into(),
        summary: "echo ok".into(),
        arguments: Some("echo ok".into()),
        rationale: None,
        origin_label: None,
        can_allow_always: false,
        grant_summary: None,
        status: PermissionPromptStatus::Pending,
        resolution_reason: None,
    };

    let theme = Theme::dark();
    let width = 72usize;
    let lines = render_permission_card_lines(&permission, theme, width);
    assert!(!lines.is_empty());

    for line in &lines {
        assert!(display_width(&line.to_string()) <= width, "{line:?}");
        let guide = line.spans.first().expect("line has guide span");
        assert_eq!(guide.content.as_ref(), TOOL_GUIDE_GLYPH);
        assert_eq!(guide.style.fg, Some(theme.approval));
        assert_eq!(guide.style.bg, Some(theme.root_bg));
    }
    assert_eq!(lines.len(), 1);
    let rendered = lines[0].to_string();
    assert!(
        (rendered.contains("待处理") || rendered.contains("pending"))
            && rendered.contains("shell__exec echo ok"),
        "{rendered}"
    );
}

#[test]
fn tool_card_render_truncates_snippet_by_display_width_cjk() {
    let theme = Theme::dark();
    let tool = ToolView {
        timing: Default::default(),
        call_id: "call-cjk".into(),
        name: "shell__exec".into(),
        summary: "run".into(),
        arguments: Some("你好吗你好吗你好吗".into()),
        output: None,
        status: ToolExecutionStatus::Running,
    };
    let width = 24usize;
    let lines = render_tool_card_lines(&tool, theme, width);
    assert!(!lines.is_empty());
    for line in &lines {
        let w = display_width(&line.to_string());
        assert!(w <= width, "line width {w} > {width}: {}", line);
    }
}

fn segment_texts(segments: &[(String, Style)]) -> Vec<&str> {
    segments.iter().map(|(text, _)| text.as_str()).collect()
}

fn assert_segments_have_no_controls(segments: &[(String, Style)]) {
    for (text, _) in segments {
        assert!(
            !text.chars().any(|ch| ch.is_control()),
            "control leaked into segment text: {text:?}"
        );
    }
}

#[test]
fn shell_output_drops_non_sgr_csi_from_visible_text() {
    let base = root_text_style(Theme::dark()).bg(Theme::dark().card_bg());
    let cases = [
        ("keep\u{1b}[2Kdone", "keepdone"),
        ("up\u{1b}[1Aline", "upline"),
        ("clear\u{1b}[2Jscreen", "clearscreen"),
        ("hide\u{1b}[?25lcursor", "hidecursor"),
    ];
    for (input, expected) in cases {
        let segments = ansi_sgr_segments(input, base, false);
        assert_segments_have_no_controls(&segments);
        assert_eq!(
            segment_texts(&segments).join(""),
            expected,
            "input={input:?}"
        );
    }
}

#[test]
fn shell_output_strips_osc8_hyperlink_wrappers() {
    let base = root_text_style(Theme::dark()).bg(Theme::dark().card_bg());
    let segments = ansi_sgr_segments(
        "\u{1b}]8;;http://example.test\u{07}link\u{1b}]8;;\u{07}",
        base,
        false,
    );
    assert_segments_have_no_controls(&segments);
    assert_eq!(segment_texts(&segments), vec!["link"]);
}

#[test]
fn shell_output_drops_truncated_escape_without_leaking_esc() {
    let base = root_text_style(Theme::dark()).bg(Theme::dark().card_bg());
    let truncated = ansi_sgr_segments("plain\u{1b}[3", base, false);
    assert_segments_have_no_controls(&truncated);
    assert_eq!(segment_texts(&truncated), vec!["plain"]);

    let completed = ansi_sgr_segments("plain\u{1b}[31mred", base, false);
    assert_segments_have_no_controls(&completed);
    assert_eq!(segment_texts(&completed), vec!["plain", "red"]);
    assert_eq!(completed[1].1.fg, Some(Color::Rgb(205, 49, 49)));
}

#[test]
fn user_memory_diff_shows_the_source_only_for_cited_entries() {
    let translator =
        crate::frontend::tui::i18n::Translator::new(crate::frontend::tui::i18n::Language::En);
    let args = json!({"scope": "user", "edits": [
        {"find": "", "replace": "first", "cite_session": true},
        {"find": "", "replace": "second", "cite_session": false},
        {"find": "expired", "replace": "", "cite_session": true}
    ]});
    let tool = ToolView {
        timing: Default::default(),
        call_id: "edit".into(),
        name: "memory__edit".into(),
        summary: "changed".into(),
        arguments: Some(args.to_string()),
        output: Some(json!({"data": {"citation": "[source]"}}).to_string()),
        status: ToolExecutionStatus::Succeeded,
    };
    let document = render_tool_card_document(&tool, Theme::dark(), 80, 0, true, &translator);
    let rendered = document
        .lines
        .iter()
        .flat_map(|line| &line.spans)
        .map(|span| span.text.as_str())
        .collect::<String>();
    assert!(rendered.contains("first [source]"), "{rendered}");
    assert!(rendered.contains("second"));
    assert_eq!(rendered.matches("[source]").count(), 1);
}

#[test]
fn file_diff_cards_respect_output_expansion() {
    let translator =
        crate::frontend::tui::i18n::Translator::new(crate::frontend::tui::i18n::Language::En);
    for name in ["fs__write", "fs__append", "edit__apply_patch"] {
        let deleted_lines = usize::from(name == "edit__apply_patch");
        for body_lines in [max_body_lines(), max_body_lines() + 1] {
            let content = "line\n".repeat(body_lines - deleted_lines - 1) + "tail-line";
            let arguments = if name == "edit__apply_patch" {
                json!({"edits": [{"path": "one.rs", "find": "old line", "replace": content}]})
            } else {
                json!({"path": "one.rs", "content": content})
            };
            let tool = ToolView {
                timing: Default::default(),
                call_id: name.into(),
                name: name.into(),
                summary: "changed".into(),
                arguments: Some(arguments.to_string()),
                output: None,
                status: ToolExecutionStatus::Succeeded,
            };
            for expanded in [false, true] {
                let document =
                    render_tool_card_document(&tool, Theme::dark(), 40, 0, expanded, &translator);
                let rendered = document
                    .lines
                    .iter()
                    .flat_map(|line| &line.spans)
                    .map(|span| span.text.as_str())
                    .collect::<String>();
                let clipped = !expanded && body_lines > max_body_lines();
                assert_eq!(
                    rendered.contains("tail-line"),
                    !clipped,
                    "{name} {body_lines} {expanded}"
                );
                assert_eq!(
                    rendered.contains("click to expand"),
                    clipped,
                    "{name} {body_lines} {expanded}"
                );
                assert!(
                    !document
                        .lines
                        .iter()
                        .flat_map(|line| &line.spans)
                        .any(|span| {
                            span.source.is_some() && span.text.contains("click to expand")
                        })
                );
            }
        }
    }
}

#[test]
fn content_cards_preserve_code_columns_and_copy_source() {
    let content = "start\r\n\tfirst\r\n\r\na\tb\r\n中文\tx\r\n123456789012345678901234567890\tz\r\n++counter\r\n---\r\n@@ -1 +1 @@";
    let translator =
        crate::frontend::tui::i18n::Translator::new(crate::frontend::tui::i18n::Language::En);
    for name in ["fs__write", "fs__append"] {
        let tool = ToolView {
            timing: Default::default(),
            call_id: "code-content".into(),
            name: name.into(),
            summary: "written".into(),
            arguments: Some(json!({"path": "file.rs", "content": content}).to_string()),
            output: None,
            status: ToolExecutionStatus::Succeeded,
        };
        for width in [12, 40, 100] {
            let document =
                render_tool_card_document(&tool, Theme::dark(), width, 0, false, &translator);
            assert!(document.validate());
            let lines = crate::frontend::tui::transcript_ratatui::document_to_ratatui(&document);
            let text = lines
                .iter()
                .map(Line::to_string)
                .collect::<Vec<_>>()
                .join("\n");
            assert!(!text.contains(DIFF_SIDE_BY_SIDE_SEPARATOR), "{text}");
            assert!(
                lines
                    .iter()
                    .all(|line| display_width(&line.to_string()) <= width)
            );
            if width >= 40 {
                for expected in [
                    "+     first",
                    "+ a   b",
                    "+ 中文    x",
                    "+ ++counter",
                    "+ ---",
                    "+ @@ -1 +1 @@",
                ] {
                    assert!(text.contains(expected), "missing {expected:?}: {text}");
                }
                let column_of = |needle: &str| {
                    let line = lines
                        .iter()
                        .map(Line::to_string)
                        .find(|line| line.contains(needle))
                        .unwrap();
                    display_width(&line[..line.find(needle).unwrap()])
                };
                assert_eq!(column_of("first") - column_of("start"), 4);
            }
            assert_eq!(
                copy_card_document(document),
                content.replace("\r\n", "\n"),
                "{width}: {text}"
            );
        }
    }
}

#[test]
fn patch_cards_render_context_and_changes() {
    let mut tool = ToolView {
        timing: Default::default(),
        call_id: "code-patch".into(), name: "edit__apply_patch".into(), summary: "patched".into(),
        arguments: Some(json!({"edits": [{"path": "file.rs", "find": "    keep\n--old\n    tail", "replace": "    keep\n++new\n    tail"}]}).to_string()),
        output: None, status: ToolExecutionStatus::Succeeded,
    };
    for width in [40, 100] {
        let document = render_tool_card_document(
            &tool,
            Theme::dark(),
            width,
            0,
            false,
            &crate::frontend::tui::i18n::Translator::new(crate::frontend::tui::i18n::Language::En),
        );
        assert!(document.validate());
        let lines = crate::frontend::tui::transcript_ratatui::document_to_ratatui(&document);
        let text = lines
            .iter()
            .map(Line::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("- --old"), "{text}");
        assert!(text.contains("+ ++new"), "{text}");
        let unchanged = document
            .lines
            .iter()
            .flat_map(|line| &line.spans)
            .filter(|span| span.text.contains("keep"))
            .collect::<Vec<_>>();
        assert_eq!(
            text.matches("keep").count(),
            if width == 40 { 1 } else { 2 }
        );
        assert!(
            unchanged
                .iter()
                .all(|span| span.style.bg == Some(Theme::dark().card_bg()))
        );
        assert_eq!(text.contains(DIFF_SIDE_BY_SIDE_SEPARATOR), width == 100);
        if width == 40 {
            assert_eq!(
                copy_card_document(document),
                "    keep\n--old\n++new\n    tail"
            );
        }
    }
    tool.arguments = Some(
        json!({"edits": [{"path": "file.rs", "find": "line", "replace": "line\n"}]}).to_string(),
    );
    let lines = render_tool_card_lines(&tool, Theme::dark(), 40);
    let text = lines
        .iter()
        .map(Line::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("- line"), "{text}");
    assert!(text.contains("+ line"), "{text}");
}

#[test]
fn diff_uses_single_column_layout_at_narrow_width_without_overflow() {
    let tool = ToolView {
        timing: Default::default(),
        call_id: "call-narrow-edit".into(),
        name: "edit__apply_patch".into(),
        summary: "patched".into(),
        arguments: Some(
            json!({
                "edits": [{
                    "path": "src/main.rs",
                    "find": "old line",
                    "replace": "new line"
                }]
            })
            .to_string(),
        ),
        output: None,
        status: ToolExecutionStatus::Succeeded,
    };
    let lines = render_tool_card_lines(&tool, Theme::dark(), 40);
    let rendered = lines
        .iter()
        .map(Line::to_string)
        .collect::<Vec<_>>()
        .join("\n");

    assert!(
        !rendered.contains(DIFF_SIDE_BY_SIDE_SEPARATOR),
        "{rendered}"
    );
    assert!(rendered.contains("- old line"), "{rendered}");
    assert!(rendered.contains("+ new line"), "{rendered}");
    assert!(
        lines
            .iter()
            .all(|line| display_width(&line.to_string()) <= 40),
        "{rendered}"
    );
}

#[test]
fn patch_diff_soft_wraps_long_lines_without_clipping() {
    let long = "ABCDEFGHIJ".repeat(12);
    let tool = ToolView {
        timing: Default::default(),
        call_id: "call-long-line".into(),
        name: "edit__apply_patch".into(),
        summary: "patched".into(),
        arguments: Some(
            json!({
                "edits": [{
                    "path": "src/main.rs",
                    "find": "old line",
                    "replace": long.as_str()
                }]
            })
            .to_string(),
        ),
        output: None,
        status: ToolExecutionStatus::Succeeded,
    };

    for width in [40, 100] {
        let lines = render_tool_card_lines(&tool, Theme::dark(), width);
        let rendered = lines
            .iter()
            .map(Line::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        let alphabetic = rendered
            .chars()
            .filter(char::is_ascii_alphabetic)
            .collect::<String>();

        assert!(alphabetic.contains(&long), "{width}: {rendered}");
        assert!(!rendered.contains('…'), "{width}: {rendered}");
        assert!(
            lines
                .iter()
                .all(|line| display_width(&line.to_string()) <= width),
            "{width}: {rendered}"
        );
    }
}

#[test]
fn patch_diff_renders_each_file_in_its_own_card() {
    let tool = ToolView {
        timing: Default::default(),
        call_id: "call-multi-file-edit".into(),
        name: "edit__apply_patch".into(),
        summary: "patched".into(),
        arguments: Some(
            json!({
                "edits": [
                    {
                        "path": "src/one.rs",
                        "find": "old one",
                        "replace": "new one"
                    },
                    {
                        "path": "src/two.rs",
                        "find": "old two",
                        "replace": "new two"
                    },
                    {
                        "path": "src/one.rs",
                        "find": "old three",
                        "replace": "new three"
                    }
                ]
            })
            .to_string(),
        ),
        output: None,
        status: ToolExecutionStatus::Succeeded,
    };
    let rendered_lines = render_tool_card_lines(&tool, Theme::dark(), 40)
        .iter()
        .map(Line::to_string)
        .collect::<Vec<_>>();
    let rendered = rendered_lines.join("\n");
    let one_header = rendered_lines
        .iter()
        .position(|line| line.contains("← Patch src/one.rs"))
        .unwrap();
    let two_header = rendered_lines
        .iter()
        .position(|line| line.contains("← Patch src/two.rs"))
        .unwrap();

    assert_eq!(
        rendered_lines
            .iter()
            .filter(|line| line.contains("← Patch "))
            .count(),
        2,
        "{rendered}"
    );
    assert!(one_header < two_header, "{rendered}");

    let one_card = rendered_lines[one_header..two_header].join("\n");
    let old_one = one_card.find("- old one").unwrap();
    let new_one = one_card.find("+ new one").unwrap();
    let old_three = one_card.find("- old three").unwrap();
    let new_three = one_card.find("+ new three").unwrap();
    assert!(
        old_one < new_one && new_one < old_three && old_three < new_three,
        "{rendered}"
    );
    assert!(!one_card.contains("old two"), "{rendered}");
    assert!(!one_card.contains("new two"), "{rendered}");

    let two_card = rendered_lines[two_header..].join("\n");
    assert!(two_card.contains("- old two"), "{rendered}");
    assert!(two_card.contains("+ new two"), "{rendered}");
    assert!(!two_card.contains("old one"), "{rendered}");
    assert!(!two_card.contains("new three"), "{rendered}");
}

#[test]
fn patch_diff_sanitizes_terminal_controls_in_side_by_side_layout() {
    let tool = ToolView {
        timing: Default::default(),
        call_id: "call-safe-edit".into(),
        name: "edit__apply_patch".into(),
        summary: "patched".into(),
        arguments: Some(
            json!({
                "edits": [{
                    "path": "src/\u{1b}[2Kmain.rs",
                    "find": "\told value\u{1b}[2K",
                    "replace": "\tnew value\u{1b}]8;;https://example.test\u{07}"
                }]
            })
            .to_string(),
        ),
        output: None,
        status: ToolExecutionStatus::Succeeded,
    };
    let width = 100;
    let lines = render_tool_card_lines(&tool, Theme::dark(), width);
    let rendered = lines
        .iter()
        .map(Line::to_string)
        .collect::<Vec<_>>()
        .join("\n");

    assert!(rendered.contains(DIFF_SIDE_BY_SIDE_SEPARATOR), "{rendered}");
    assert!(rendered.contains("old value"), "{rendered}");
    assert!(rendered.contains("new value"), "{rendered}");
    assert!(
        lines
            .iter()
            .all(|line| !line.to_string().chars().any(char::is_control)),
        "control leaked into patch card: {rendered:?}"
    );
    assert!(
        lines
            .iter()
            .all(|line| display_width(&line.to_string()) <= width),
        "{rendered}"
    );
}

#[test]
fn write_diff_sanitizes_terminal_controls_across_layouts() {
    // fs__write renders its full content as a diff (render_write_diff_lines);
    // the body previously bypassed ansi_sgr_segments and could tear the TUI
    // when the written text carried ANSI/control characters. The on-disk
    // content is untouched — filtering is presentation-only.
    let tool = ToolView {
        timing: Default::default(),
        call_id: "call-safe-write".into(),
        name: "fs__write".into(),
        summary: "wrote file".into(),
        arguments: Some(
            json!({
                "path": "notes/\u{1b}[2Kreadme.txt",
                "content": "line one\n\tline two\u{1b}[2K\ncolor\u{1b}[31m red\u{1b}[0m\n"
            })
            .to_string(),
        ),
        output: None,
        status: ToolExecutionStatus::Succeeded,
    };
    let width = 100;
    let lines = render_tool_card_lines(&tool, Theme::dark(), width);
    let rendered = lines
        .iter()
        .map(Line::to_string)
        .collect::<Vec<_>>()
        .join("\n");

    assert!(
        lines
            .iter()
            .all(|line| !line.to_string().chars().any(char::is_control)),
        "control leaked into write card: {rendered:?}"
    );
    assert!(rendered.contains("line one"), "{rendered}");
    assert!(rendered.contains("line two"), "{rendered}");
    assert!(rendered.contains("red"), "{rendered}");
    assert!(
        lines
            .iter()
            .all(|line| display_width(&line.to_string()) <= width),
        "{rendered}"
    );
}

#[test]
fn permission_denied_shows_resolution_as_error_snippet() {
    let permission = PermissionView {
        call_id: "perm-1".into(),
        tool_name: "shell__exec".into(),
        summary: "dangerous".into(),
        arguments: None,
        rationale: None,
        origin_label: None,
        can_allow_always: false,
        grant_summary: None,
        status: PermissionPromptStatus::Denied,
        resolution_reason: Some("not allowed by policy".into()),
    };

    let details = permission_card_details(&permission);
    assert_eq!(details.status, ToolCardStatus::Denied);
    assert!(
        details
            .fields
            .iter()
            .any(|(k, v)| k == "resolution" && v.contains("not allowed"))
    );
}

#[test]
fn permission_cards_show_pending_approved_denied_and_context_fields() {
    let theme = Theme::dark();

    let pending = PermissionView {
        call_id: "perm-p".into(),
        tool_name: "shell__exec".into(),
        summary: "rm -rf /".into(),
        arguments: Some("rm -rf /".into()),
        rationale: Some("requested by user".into()),
        origin_label: None,
        can_allow_always: false,
        grant_summary: None,
        status: PermissionPromptStatus::Pending,
        resolution_reason: None,
    };
    let approved = PermissionView {
        call_id: "perm-a".into(),
        tool_name: "shell__exec".into(),
        summary: "touch file".into(),
        arguments: Some("touch a.txt".into()),
        rationale: Some("needed".into()),
        origin_label: None,
        can_allow_always: false,
        grant_summary: None,
        status: PermissionPromptStatus::Approved,
        resolution_reason: None,
    };
    let denied = PermissionView {
        call_id: "perm-d".into(),
        tool_name: "shell__exec".into(),
        summary: "format disk".into(),
        arguments: Some("mkfs".into()),
        rationale: Some("unsafe".into()),
        origin_label: None,
        can_allow_always: false,
        grant_summary: None,
        status: PermissionPromptStatus::Denied,
        resolution_reason: Some("policy".into()),
    };

    let p = render_permission_card_lines(&pending, theme, 80)
        .iter()
        .map(|l| l.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    let a = render_permission_card_lines(&approved, theme, 80)
        .iter()
        .map(|l| l.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    let d = render_permission_card_lines(&denied, theme, 80)
        .iter()
        .map(|l| l.to_string())
        .collect::<Vec<_>>()
        .join("\n");

    assert!(p.contains("待处理") || p.contains("pending"), "{p}");
    assert!(a.contains("已批准") || a.contains("approved"), "{a}");
    assert!(d.contains("已拒绝") || d.contains("denied"), "{d}");

    assert!(p.contains("shell__exec"), "{p}");
    assert!(p.contains("rm -rf /"), "{p}");
    assert!(p.contains("requested by user"), "{p}");
    assert!(d.contains("policy"), "{d}");
    assert!(!p.contains("call"), "{p}");
    assert!(!p.contains("perm-p"), "{p}");
    assert!(!p.contains("args"), "{p}");
    assert!(!p.contains("why"), "{p}");

    let auto = PermissionView {
        call_id: "perm-auto".into(),
        tool_name: "fs__write".into(),
        summary: "fs__write a.txt".into(),
        arguments: Some(r#"{"path":"a.txt"}"#.into()),
        rationale: None,
        origin_label: Some("reviewer".into()),
        can_allow_always: false,
        grant_summary: None,
        status: PermissionPromptStatus::Approved,
        resolution_reason: Some("safe edit".into()),
    };
    let auto_line = render_permission_card_lines(&auto, theme, 80)
        .iter()
        .map(|l| l.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(auto_line.contains("reviewer"), "{auto_line}");
    assert!(auto_line.contains("fs__write"), "{auto_line}");
    assert!(auto_line.contains("safe edit"), "{auto_line}");
}

#[test]
fn permission_card_lines_are_width_safe_at_narrow_and_normal_widths() {
    let theme = Theme::dark();

    let denied = PermissionView {
        call_id: "perm-w".into(),
        tool_name: "shell__exec".into(),
        summary: "danger".into(),
        arguments: Some("--flag ".repeat(20)),
        rationale: Some("because ".repeat(30)),
        origin_label: None,
        can_allow_always: false,
        grant_summary: None,
        status: PermissionPromptStatus::Denied,
        resolution_reason: Some("resolution reason ".repeat(20)),
    };

    for width in [12usize, 18, 26, 44, 80] {
        let lines = render_permission_card_lines(&denied, theme, width);
        assert!(!lines.is_empty());
        for line in &lines {
            let w = display_width(&line.to_string());
            assert!(
                w <= width,
                "permission line width {w} > {width}: {:?}",
                line.to_string()
            );
        }
    }
}

#[test]
fn permission_pending_and_approved_are_width_safe_with_args_and_rationale() {
    let theme = Theme::dark();

    let pending = PermissionView {
        call_id: "perm-pw".into(),
        tool_name: "shell__exec".into(),
        summary: "pending".into(),
        arguments: Some("arg ".repeat(60)),
        rationale: Some("why ".repeat(80)),
        origin_label: None,
        can_allow_always: false,
        grant_summary: None,
        status: PermissionPromptStatus::Pending,
        resolution_reason: None,
    };
    let approved = PermissionView {
        call_id: "perm-aw".into(),
        tool_name: "shell__exec".into(),
        summary: "approved".into(),
        arguments: Some("arg ".repeat(60)),
        rationale: Some("why ".repeat(80)),
        origin_label: None,
        can_allow_always: false,
        grant_summary: None,
        status: PermissionPromptStatus::Approved,
        resolution_reason: None,
    };

    for width in [12usize, 18, 26, 44, 80] {
        for p in [&pending, &approved] {
            let lines = render_permission_card_lines(p, theme, width);
            assert!(!lines.is_empty());
            for line in &lines {
                let w = display_width(&line.to_string());
                assert!(
                    w <= width,
                    "permission line width {w} > {width}: {:?}",
                    line.to_string()
                );
            }
        }
    }
}

#[test]
fn tool_document_registers_shell_semantic_leaves() {
    let tool = ToolView {
        timing: Default::default(),
        call_id: "shell-1".into(),
        name: "shell__exec".into(),
        summary: "run echo".into(),
        arguments: Some(json!({"command": "echo hello"}).to_string()),
        output: Some(json!({"data": {"stdout": "hello", "stderr": "warn"}}).to_string()),
        status: ToolExecutionStatus::Succeeded,
    };
    let document = render_tool_card_document(
        &tool,
        Theme::dark(),
        80,
        0,
        false,
        &crate::frontend::tui::i18n::Translator::new(crate::frontend::tui::i18n::Language::En),
    );
    let copied = document
        .lines
        .iter()
        .flat_map(|line| line.spans.iter())
        .filter(|span| span.source.is_some())
        .map(|span| span.text.as_str())
        .collect::<String>();
    assert!(copied.contains("echo hello"));
    assert!(copied.contains("hello"));
    assert!(copied.contains("warn"));
    assert!(!copied.contains("$ "));
    assert!(!copied.contains("stdout"));
    assert!(!copied.contains("stderr"));
    assert!(document.validate());
}

#[test]
fn permission_document_excludes_fixed_labels() {
    let permission = PermissionView {
        call_id: "perm-1".into(),
        tool_name: "shell__exec".into(),
        summary: "Run echo hello".into(),
        arguments: None,
        rationale: Some("needed for validation".into()),
        origin_label: None,
        can_allow_always: false,
        grant_summary: None,
        status: PermissionPromptStatus::Approved,
        resolution_reason: None,
    };
    let document = render_permission_card_document(&permission, Theme::dark(), 80);
    let copied = document
        .lines
        .iter()
        .flat_map(|line| line.spans.iter())
        .filter(|span| span.source.is_some())
        .map(|span| span.text.as_str())
        .collect::<String>();
    assert!(copied.contains("Run echo hello"));
    assert!(copied.contains("needed for validation"));
    assert!(!copied.contains("approved"));
    assert!(!copied.contains("shell__exec"));
    assert!(document.validate());
}

#[test]
fn clipped_semantic_spans_preserve_copy_join() {
    let style = Style::default();
    let clipped = clip_semantic_spans(
        vec![SemanticSpan::source_with_join(
            "reason text",
            style,
            CopyJoin::Space,
        )],
        7,
    );

    assert_eq!(clipped[0].text, "reason");
    assert_eq!(clipped[0].copy_join, CopyJoin::Space);
    assert!(clipped[0].copy);
}

#[test]
fn shell_document_marks_semantic_section_boundaries() {
    let tool = ToolView {
        timing: Default::default(),
        call_id: "shell-boundaries".into(),
        name: "shell__exec".into(),
        summary: "run".into(),
        arguments: Some(json!({"command": "printf test"}).to_string()),
        output: Some(
            json!({"data": {"stdout": "out one\nout two", "stderr": "err one\nerr two"}})
                .to_string(),
        ),
        status: ToolExecutionStatus::Succeeded,
    };
    let document = render_tool_card_document(
        &tool,
        Theme::dark(),
        80,
        0,
        false,
        &crate::frontend::tui::i18n::Translator::new(crate::frontend::tui::i18n::Language::En),
    );
    let source_lines = document
        .lines
        .iter()
        .enumerate()
        .filter(|(_, line)| line.spans.iter().any(|span| span.source.is_some()))
        .map(|(index, line)| {
            (
                line.spans
                    .iter()
                    .filter(|span| span.source.is_some())
                    .map(|span| span.text.as_str())
                    .collect::<String>(),
                document.break_after(index),
            )
        })
        .collect::<Vec<_>>();

    assert_eq!(
        source_lines[0],
        ("printf test".into(), Some(Break::BlockBreak))
    );
    assert_eq!(source_lines[1], ("out one".into(), Some(Break::HardBreak)));
    assert_eq!(source_lines[2], ("out two".into(), Some(Break::BlockBreak)));
    assert_eq!(source_lines[3], ("err one".into(), Some(Break::HardBreak)));
    assert_eq!(source_lines[4].0, "err two");
}
