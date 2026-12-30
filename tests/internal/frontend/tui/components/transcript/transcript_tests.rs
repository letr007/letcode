use crate::frontend::tui::components::tool_card;

use super::{
    animated_compact_reasoning_title_at, cached_item_lines, cached_transcript_row_count,
    cached_transcript_row_count_with_reflow, render_timeline_item_document, render_transcript,
    transcript_lines, transcript_row_count, try_render_reviewer_view_item,
    visible_cached_transcript_lines, visible_document_lines, visible_transcript_lines,
};
use crate::{
    agent::{TodoItem, TodoStatus},
    event_store::{TranscriptEvent, TranscriptRecord},
    frontend::tui::{
        FrameComposition, Paint,
        measure::display_width,
        paint_test,
        state::{ContextDetailTarget, TuiState},
        surface,
        theme::{Theme, ThemeName},
        timeline::{
            CompactionView, ErrorView, MessageRole, MessageView, PermissionPromptStatus,
            PermissionView, ReasoningView, Timeline, TimelineItem, TodoView, ToolExecutionStatus,
            ToolView,
        },
    },
    projection::user_content::{UserAttachment, UserMessageContent, UserMessageSubmission},
    session::{
        AssistantDeltaEvent, ErrorEvent, PermissionRequestEvent, ReasoningDeltaEvent,
        ReasoningDoneEvent, SessionEvent, TodoSnapshotEvent, ToolCancelledEvent, ToolFinishedEvent,
        ToolOutcome, ToolStartedEvent, UserMessageEvent,
    },
    tool::ToolResult,
};
use ratatui::{Terminal, backend::TestBackend, layout::Rect};
use serde_json::json;

#[test]
fn live_reasoning_visible_window_tracks_elapsed_layout() {
    use crate::frontend::command::ThoughtsDisplayMode::{Compact, Full, Titles};

    for (display, width) in [(Titles, 80), (Full, 80), (Compact, 18)] {
        for child_view in [false, true] {
            let mut state = TuiState::default();
            let theme = Theme::dark();
            state.set_thoughts_display(display);
            state
                .timeline
                .push_restored_message(MessageRole::Assistant, "parent".into());
            cached_transcript_row_count(&mut state, theme, width);
            let event = SessionEvent::ReasoningDelta(ReasoningDeltaEvent::at(
                "reasoning",
                "B".repeat(64),
                std::time::Instant::now() - std::time::Duration::from_secs(2),
            ));
            if child_view {
                state.replace_child_timeline_from_records(
                    &[],
                    "parent",
                    "child",
                    "explorer",
                    0,
                    1,
                    1,
                );
                state.apply_child_session_event("child", event);
            } else {
                state.apply_event(event);
            }
            cached_transcript_row_count(&mut state, theme, width);
            let index = state.active_timeline().items().len() - 1;

            // Seed a prior frame's millisecond layout using an explicit elapsed
            // sample, without a timing-sensitive sleep around the seconds boundary.
            let previous = render_timeline_item_document(
                &state.active_timeline().items()[index],
                theme,
                width,
                state.status_spinner_frame,
                false,
                false,
                None,
                display,
                false,
                state.tools_display,
                None,
                Some(960),
                std::time::Instant::now(),
                theme.canvas(),
                &state.translator(),
                None,
            );
            let previous_rows = previous.lines.len();
            state.transcript_render_cache.entries[index].document = previous;
            state.transcript_render_cache.invalidate_row_metadata();
            cached_transcript_row_count(&mut state, theme, width);
            assert_eq!(
                state.transcript_render_cache.row_counts[index],
                previous_rows
            );
            let revision = state.active_timeline().mutation_revision();

            // A presentation frame can change without a timeline mutation.
            state.status_spinner_frame += 1;
            let visible = visible_cached_transcript_lines(&mut state, theme, width, 20, 0);
            assert_eq!(state.active_timeline().mutation_revision(), revision);
            assert_eq!(
                state.transcript_render_cache.row_counts[index],
                previous_rows - 1
            );
            assert_eq!(
                state.transcript_render_cache.row_counts[index],
                state.transcript_render_cache.entries[index]
                    .document
                    .lines
                    .len(),
            );
            assert_eq!(visible, transcript_lines(&state, theme, width));
            assert_eq!(visible_document_lines(&state, 20, 0).len(), visible.len());
            assert_eq!(
                cached_transcript_row_count(&mut state, theme, width),
                visible.len()
            );
        }
    }
}

fn test_attachment(id: &str, label: &str) -> UserAttachment {
    UserAttachment {
        id: id.into(),
        label: label.into(),
        mime: "image/png".into(),
        data_url: concat!(
            "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwC",
            "AAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="
        )
        .into(),
    }
}

#[allow(dead_code)]
fn record(sequence: u64, event: TranscriptEvent) -> TranscriptRecord {
    TranscriptRecord {
        session_id: "s".into(),
        sequence,
        timestamp_ms: sequence as u128,
        context_branch_id: None,
        event,
    }
}

#[allow(dead_code)]
fn context_records() -> Vec<TranscriptRecord> {
    vec![
        record(
            1,
            TranscriptEvent::ContextNodeLifecycle {
                node_id: "root".into(),
                status: crate::projection::context_tree::state::ContextNodeStatus::Inactive,
            },
        ),
        record(
            2,
            TranscriptEvent::ContextNodeCreated {
                node_id: "node-a".into(),
                parent_node_id: Some("root".into()),
                label: Some("Investigate".into()),
                purpose: Some("Trace context flow".into()),
                block_ref: None,
                source_ref: Some(crate::projection::context_tree::state::ContextSourceRef {
                    source_kind: "summary".into(),
                    source_id: Some("sum-1".into()),
                }),
            },
        ),
        record(
            3,
            TranscriptEvent::ContextNodeLifecycle {
                node_id: "node-a".into(),
                status: crate::projection::context_tree::state::ContextNodeStatus::Active,
            },
        ),
        record(
            4,
            TranscriptEvent::AssistantMessage {
                content: "Captured note for summary source".into(),
            },
        ),
        record(
            5,
            TranscriptEvent::ContextViewOperationMetadata {
                operation: "pin".into(),
                node_id: None,
                block_id: Some("block-seq-4-note".into()),
                detail: None,
            },
        ),
        record(
            6,
            TranscriptEvent::AssistantMessage {
                content: "Archived block note".into(),
            },
        ),
        record(
            7,
            TranscriptEvent::ContextViewOperationMetadata {
                operation: "archive".into(),
                node_id: None,
                block_id: Some("block-seq-6-note".into()),
                detail: None,
            },
        ),
        record(
            8,
            TranscriptEvent::ToolCallStarted {
                call_id: "call-1".into(),
                name: "shell__exec".into(),
                args: json!({"command": "cargo test --bin letcode"}),
            },
        ),
        record(
            9,
            TranscriptEvent::ToolCallFinished {
                call_id: "call-1".into(),
                name: "shell__exec".into(),
                ok: true,
                output: ToolResult::ok(
                    "shell__exec",
                    json!({
                        "stdout": "x".repeat(5_000),
                        "stdout_truncated": false,
                        "stderr": "",
                        "stderr_truncated": false
                    }),
                ),
            },
        ),
        record(
            10,
            TranscriptEvent::ContextSummaryArtifactMetadata {
                node_id: "node-a".into(),
                artifact_id: "sum-1".into(),
                artifact_kind: "session_summary".into(),
                version: Some(1),
                summary: Some("Short retained summary".into()),
                source_node_id: Some("node-a".into()),
                source_block_id: Some("block-seq-4-note".into()),
                source_start_sequence: Some(4),
                source_end_sequence: Some(4),
            },
        ),
    ]
}

#[test]
fn tool_permission_and_error_cards_wrap_to_target_width() {
    let mut state = TuiState::default();
    state.apply_event(SessionEvent::UserMessage(UserMessageEvent::new("seed")));

    let mut tool_started = ToolStartedEvent::new("call-tool", "shell__exec", "run");
    tool_started.arguments = Some("--really-long-arg ".repeat(20));
    state.apply_event(SessionEvent::ToolStarted(tool_started));
    let mut tool_finished =
        ToolFinishedEvent::new("call-tool", "shell__exec", "run", ToolOutcome::Failure);
    tool_finished.output = Some("output=".to_string() + &"x".repeat(200));
    state.apply_event(SessionEvent::ToolFinished(tool_finished));

    let mut request = PermissionRequestEvent::new("call-perm", "shell__exec", "needs approval");
    request.arguments = Some("arg ".repeat(60));
    request.rationale = Some("because ".repeat(80));
    state.apply_event(SessionEvent::PermissionRequested(request));

    let mut err = ErrorEvent::new("boom");
    err.details = Some("detail ".repeat(90));
    state.apply_event(SessionEvent::Error(err));

    let theme = Theme::dark();
    let width = 44usize;
    let lines = transcript_lines(&state, theme, width);

    // Ensure no generated line exceeds target width in display cells.
    for line in &lines {
        let w = crate::frontend::tui::measure::display_width(&line.to_string());
        assert!(
            w <= width,
            "line width {w} > {width}: {:?}",
            line.to_string()
        );
    }
}

#[test]
fn auto_review_renders_lock_status_and_expanded_rationale() {
    let item = TimelineItem::AutoReview(crate::frontend::tui::timeline::AutoReviewDecisionView {
        call_id: "call-deny".into(),
        tool_name: "shell__exec".into(),
        approval: "deny".into(),
        risk: Some("high".into()),
        rationale: "unsafe command".into(),
        allowed: false,
    });
    let theme = Theme::dark();

    let collapsed = render_timeline_item_document(
        &item,
        theme,
        80,
        0,
        false,
        false,
        None,
        crate::frontend::command::ThoughtsDisplayMode::Full,
        false,
        crate::frontend::command::ToolsDisplayMode::Detailed,
        None,
        None,
        std::time::Instant::now(),
        theme.canvas(),
        &crate::frontend::tui::i18n::Translator::new(crate::frontend::tui::i18n::Language::En),
        None,
    );
    let expanded = render_timeline_item_document(
        &item,
        theme,
        80,
        0,
        true,
        false,
        None,
        crate::frontend::command::ThoughtsDisplayMode::Full,
        false,
        crate::frontend::command::ToolsDisplayMode::Detailed,
        None,
        None,
        std::time::Instant::now(),
        theme.canvas(),
        &crate::frontend::tui::i18n::Translator::new(crate::frontend::tui::i18n::Language::En),
        None,
    );
    let collapsed_text = collapsed
        .lines
        .iter()
        .flat_map(|line| line.spans.iter())
        .map(|span| span.text.as_str())
        .collect::<String>();
    let expanded_text = expanded
        .lines
        .iter()
        .flat_map(|line| line.spans.iter())
        .map(|span| span.text.as_str())
        .collect::<String>();

    assert!(collapsed_text.contains("⛨ Auto-review denied shell__exec · deny · expand"));
    assert!(!collapsed_text.contains("unsafe command"));
    assert!(expanded_text.contains("⛨ Auto-review denied shell__exec · deny · collapse"));
    assert!(expanded_text.contains("risk high · unsafe command · call call-deny"));
    for document in [&collapsed, &expanded] {
        assert!(document.lines.iter().all(|line| {
            let text = line
                .spans
                .iter()
                .map(|span| span.text.as_str())
                .collect::<String>();
            text.starts_with("  ") && !text.starts_with("   ")
        }));
    }
    assert!(expanded.validate());

    let narrow = render_timeline_item_document(
        &item,
        theme,
        24,
        0,
        true,
        false,
        None,
        crate::frontend::command::ThoughtsDisplayMode::Full,
        false,
        crate::frontend::command::ToolsDisplayMode::Detailed,
        None,
        None,
        std::time::Instant::now(),
        theme.canvas(),
        &crate::frontend::tui::i18n::Translator::new(crate::frontend::tui::i18n::Language::En),
        None,
    );
    assert!(narrow.validate());
    assert!(
        narrow.lines.iter().all(|line| {
            crate::frontend::tui::measure::display_width(
                &line
                    .spans
                    .iter()
                    .map(|span| span.text.as_str())
                    .collect::<String>(),
            ) == 24
        }),
        "{narrow:?}"
    );
}

#[test]
fn transcript_cards_use_right_pad_without_narrowing_ordinary_assistant() {
    let theme = Theme::dark();
    let width = 32usize;
    let long_text = "x".repeat(width);
    let cards = [
        TimelineItem::Tool(ToolView {
            timing: Default::default(),
            call_id: "call-tool".into(),
            name: "shell__exec".into(),
            summary: "run command".into(),
            arguments: Some("arg".into()),
            output: Some("output".into()),
            status: ToolExecutionStatus::Failed,
        }),
        TimelineItem::Todo(TodoView {
            items: vec![TodoItem {
                id: "todo-1".into(),
                content: long_text.clone(),
                status: TodoStatus::Pending,
            }],
        }),
        TimelineItem::Permission(PermissionView {
            call_id: "call-perm".into(),
            tool_name: "shell__exec".into(),
            summary: long_text.clone(),
            arguments: None,
            rationale: Some("because".into()),
            origin_label: None,
            can_allow_always: false,
            grant_summary: None,
            status: PermissionPromptStatus::Approved,
            resolution_reason: Some("approved".into()),
        }),
        TimelineItem::Error(ErrorView {
            model_failure: None,
            message: long_text.clone(),
            details: Some("details".into()),
        }),
        TimelineItem::Compaction(CompactionView {
            summary: long_text.clone(),
            streaming: false,
        }),
        TimelineItem::Assistant(MessageView {
            id: None,
            submission_id: None,
            role: MessageRole::Assistant,
            text: json!({
                "status": "completed",
                "summary": long_text.clone(),
                "findings": ["finding"],
            })
            .to_string(),
            attachments: Vec::new(),
            selected_skills: Vec::new(),
            streaming: false,
            queued: false,
            result_text: None,
            reveal_tail: std::collections::VecDeque::new(),
        }),
    ];

    for item in cards {
        let lines = ratatui::text::Text::from(
            crate::frontend::tui::transcript_ratatui::document_to_ratatui(
                &render_timeline_item_document(
                    &item,
                    theme,
                    width,
                    0,
                    false,
                    false,
                    None,
                    crate::frontend::command::ThoughtsDisplayMode::Full,
                    false,
                    crate::frontend::command::ToolsDisplayMode::Detailed,
                    None,
                    None,
                    std::time::Instant::now(),
                    theme.canvas(),
                    &crate::frontend::tui::i18n::Translator::new(
                        crate::frontend::tui::i18n::Language::En,
                    ),
                    None,
                ),
            ),
        );
        assert!(
            lines.lines.iter().all(|line| {
                crate::frontend::tui::measure::display_width(&line.to_string()) == width
            }),
            "card did not fill width {width}: {lines:?}"
        );
    }

    let ordinary = TimelineItem::Assistant(MessageView {
        id: None,
        submission_id: None,
        role: MessageRole::Assistant,
        text: long_text,
        attachments: Vec::new(),
        selected_skills: Vec::new(),
        streaming: false,
        queued: false,
        result_text: None,
        reveal_tail: std::collections::VecDeque::new(),
    });
    let ordinary_lines = crate::frontend::tui::transcript_ratatui::document_to_ratatui(
        &render_timeline_item_document(
            &ordinary,
            theme,
            width,
            0,
            false,
            false,
            None,
            crate::frontend::command::ThoughtsDisplayMode::Full,
            false,
            crate::frontend::command::ToolsDisplayMode::Detailed,
            None,
            None,
            std::time::Instant::now(),
            theme.canvas(),
            &crate::frontend::tui::i18n::Translator::new(crate::frontend::tui::i18n::Language::En),
            None,
        ),
    );
    assert!(
        ordinary_lines.iter().any(|line| {
            crate::frontend::tui::measure::display_width(&line.to_string()) == width
        })
    );

    let review_request = TimelineItem::User(MessageView {
        id: None,
        submission_id: None,
        role: MessageRole::User,
        text: "Approve or deny this tool permission request.\nTool: shell__exec\nClass: tool\nSummary: run command\ncan_allow_always: false".into(),
        attachments: Vec::new(),
        selected_skills: Vec::new(),
        streaming: false,
        queued: false,
        result_text: None,
            reveal_tail: std::collections::VecDeque::new(),
    });
    let review_decision = TimelineItem::Assistant(MessageView {
        id: None,
        submission_id: None,
        role: MessageRole::Assistant,
        text: json!({"decision": "deny", "risk": "high", "rationale": "unsafe"}).to_string(),
        attachments: Vec::new(),
        selected_skills: Vec::new(),
        streaming: false,
        queued: false,
        result_text: None,
        reveal_tail: std::collections::VecDeque::new(),
    });
    for item in [&review_request, &review_decision] {
        let document =
            try_render_reviewer_view_item(item, theme, width).expect("reviewer card should parse");
        assert!(
            crate::frontend::tui::transcript_ratatui::document_to_ratatui(&document)
                .iter()
                .all(
                    |line| crate::frontend::tui::measure::display_width(&line.to_string()) == width
                )
        );
    }
}

#[test]
fn error_card_stays_within_narrow_widths() {
    let mut state = TuiState::default();
    let mut error = ErrorEvent::new("stream stopped");
    error.details = Some("retry after backoff".into());
    state.apply_event(SessionEvent::Error(error));

    for width in 1..=4 {
        for line in transcript_lines(&state, Theme::dark(), width) {
            assert!(
                crate::frontend::tui::measure::display_width(&line.to_string()) <= width,
                "error card overflowed width {width}: {:?}",
                line.to_string()
            );
        }
    }
}

#[test]
fn committed_compaction_renders_durable_block_with_summary() {
    let mut state = TuiState::default();
    state.timeline.push_restored_compaction(
        "## Goal\n\nEarlier context was summarized here.\n\n- keep path `src/agent.rs`",
    );

    let lines = transcript_lines(&state, Theme::dark(), 80)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>();
    let nonempty_lines = lines
        .iter()
        .filter(|line| !line.is_empty())
        .map(String::as_str)
        .collect::<Vec<_>>();

    let rule = "─".repeat(80);
    assert_eq!(
        nonempty_lines.iter().filter(|line| **line == rule).count(),
        2,
        "expected top and bottom drawn rules: {lines:?}"
    );
    assert!(
        nonempty_lines
            .iter()
            .any(|line| line.contains("Earlier context was summarized")),
        "{lines:?}"
    );
    // Markdown body should render (not raw ## markers as the only content).
    assert!(
        nonempty_lines.iter().any(|line| line.contains("Goal")),
        "expected markdown heading content: {lines:?}"
    );
}

#[test]
fn width_reflow_clears_render_line_selection_anchors() {
    let mut state = TuiState::default();
    state.apply_event(SessionEvent::AssistantDelta(AssistantDeltaEvent::new(
        "a line that wraps when the transcript becomes narrower",
    )));
    cached_transcript_row_count(&mut state, Theme::dark(), 80);
    state.text_selection = Some(crate::frontend::tui::state::TextSelection {
        start: crate::frontend::tui::state::SelectionAnchor {
            item_index: 0,
            rendered_line_offset: 0,
            char_offset: 0,
        },
        end: crate::frontend::tui::state::SelectionAnchor {
            item_index: 0,
            rendered_line_offset: 0,
            char_offset: 4,
        },
    });
    state.selection_in_progress = true;

    cached_transcript_row_count(&mut state, Theme::dark(), 40);

    assert!(state.text_selection.is_none());
    assert!(!state.selection_in_progress);
}

#[test]
fn visible_window_clips_transcript_rows_before_rendering() {
    let lines = (0..20)
        .map(|index| ratatui::text::Line::from(format!("row-{index}")))
        .collect::<Vec<_>>();

    let visible = visible_transcript_lines(&lines, 5, 12)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>();

    assert_eq!(
        visible,
        vec!["row-12", "row-13", "row-14", "row-15", "row-16"]
    );

    let bottom = visible_transcript_lines(&lines, 5, 18)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>();
    assert_eq!(bottom, vec!["row-18", "row-19"]);
}

#[test]
fn visible_window_supports_large_document_offsets() {
    let start = 100_000usize;
    let lines = (0..start + 10)
        .map(|index| ratatui::text::Line::from(format!("row-{index}")))
        .collect::<Vec<_>>();

    let visible = visible_transcript_lines(&lines, 4, start)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>();

    assert_eq!(
        visible,
        vec![
            format!("row-{start}"),
            format!("row-{}", start + 1),
            format!("row-{}", start + 2),
            format!("row-{}", start + 3),
        ]
    );
}

#[test]
fn compact_reasoning_cache_refreshes_when_adjacent_item_is_added() {
    let start = std::time::Instant::now() - std::time::Duration::from_secs(2);
    let mut state = TuiState::default();
    state.set_thoughts_display(crate::frontend::command::ThoughtsDisplayMode::Compact);
    state.apply_event(SessionEvent::ReasoningDelta(ReasoningDeltaEvent::at(
        "reasoning-1",
        "First title\nFirst body",
        start,
    )));
    state.apply_event(SessionEvent::ReasoningDone(ReasoningDoneEvent::at(
        "reasoning-1",
        "First title\nFirst body",
        start + std::time::Duration::from_millis(400),
    )));

    let theme = Theme::dark();
    let width = 80;
    cached_transcript_row_count(&mut state, theme, width);
    let before = visible_cached_transcript_lines(&mut state, theme, width, 8, 0)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(before.contains("First title"), "{before}");

    state.apply_event(SessionEvent::ReasoningDelta(ReasoningDeltaEvent::at(
        "reasoning-2",
        "Second title\nSecond body",
        start + std::time::Duration::from_millis(500),
    )));
    cached_transcript_row_count(&mut state, theme, width);
    let after = visible_cached_transcript_lines(&mut state, theme, width, 8, 0)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");

    assert!(!after.contains("First title"), "{after}");
    assert!(after.contains("Second title"), "{after}");
}

#[test]
fn compact_reasoning_accumulates_adjacent_thinking_durations() {
    let start = std::time::Instant::now() - std::time::Duration::from_secs(3);
    let mut state = TuiState::default();
    state.set_thoughts_display(crate::frontend::command::ThoughtsDisplayMode::Compact);
    state.apply_event(SessionEvent::ReasoningDelta(ReasoningDeltaEvent::at(
        "reasoning-1",
        "First title",
        start,
    )));
    state.apply_event(SessionEvent::ReasoningDone(ReasoningDoneEvent::at(
        "reasoning-1",
        "First title",
        start + std::time::Duration::from_millis(600),
    )));
    state.apply_event(SessionEvent::ReasoningDelta(ReasoningDeltaEvent::at(
        "reasoning-2",
        "Second title",
        start + std::time::Duration::from_millis(700),
    )));
    state.apply_event(SessionEvent::ReasoningDone(ReasoningDoneEvent::at(
        "reasoning-2",
        "Second title",
        start + std::time::Duration::from_millis(1_300),
    )));

    let rendered = transcript_lines(&state, Theme::dark(), 80)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(rendered.contains("Thought · 1s"), "{rendered}");
    assert!(!rendered.contains("First title"), "{rendered}");
    assert!(rendered.contains("Second title"), "{rendered}");
}

#[test]
fn compact_reasoning_title_replaces_one_grapheme_per_frame() {
    let start = std::time::Instant::now();
    let reasoning = ReasoningView {
        uid: 1,
        item_id: "reasoning-2".into(),
        text: "新标题".into(),
        streaming: true,
        started_at: Some(start),
        duration_ms: None,
        transition_from: Some("旧文案".into()),
        transition_started_at: Some(start),
    };

    assert_eq!(
        animated_compact_reasoning_title_at(&reasoning, "新标题", 40, start),
        "旧文案"
    );
    assert_eq!(
        animated_compact_reasoning_title_at(
            &reasoning,
            "新标题",
            40,
            start + std::time::Duration::from_millis(20),
        ),
        "新文案"
    );
    assert_eq!(
        animated_compact_reasoning_title_at(
            &reasoning,
            "新标题",
            40,
            start + std::time::Duration::from_millis(40),
        ),
        "新标案"
    );
    assert_eq!(
        animated_compact_reasoning_title_at(
            &reasoning,
            "新标题",
            40,
            start + std::time::Duration::from_millis(60),
        ),
        "新标题"
    );
}

#[test]
fn compact_tools_render_fixed_header_above_latest_call() {
    let mut state = TuiState::default();
    state.set_language(Some(crate::frontend::tui::i18n::Language::En));
    state.set_tools_display(crate::frontend::command::ToolsDisplayMode::Compact);
    let mut first = ToolStartedEvent::new("call-1", "fs__read", "read first");
    first.arguments = Some(json!({"path": "first.rs"}).to_string());
    state.apply_event(SessionEvent::ToolStarted(first));
    state.apply_event(SessionEvent::ToolFinished(ToolFinishedEvent {
        call_id: "call-1".into(),
        name: "fs__read".into(),
        summary: "read first".into(),
        outcome: ToolOutcome::Failure,
        duration_ms: None,
        output: None,
    }));
    let mut second = ToolStartedEvent::new("call-2", "fs__read", "read second");
    second.arguments = Some(json!({"path": "second.rs"}).to_string());
    state.apply_event(SessionEvent::ToolStarted(second));

    let compact = transcript_lines(&state, Theme::dark(), 80)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>();
    let header_index = compact
        .iter()
        .position(|line| line.contains("Tools · 2"))
        .expect("compact tools header");
    assert!(compact[header_index].contains("1 failed"), "{compact:?}");
    assert!(
        compact
            .get(header_index + 1)
            .is_some_and(|line| line.contains("second.rs")),
        "{compact:?}"
    );
    assert!(!compact.iter().any(|line| line.contains("first.rs")));

    state.set_language(Some(crate::frontend::tui::i18n::Language::ZhCn));
    let localized = transcript_lines(&state, Theme::dark(), 80)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>();
    assert!(localized.iter().any(|line| line.contains("Tools · 2")));
    assert!(!localized.iter().any(|line| line.contains("工具 · 2")));

    state.set_tools_display(crate::frontend::command::ToolsDisplayMode::Detailed);
    let detailed = transcript_lines(&state, Theme::dark(), 80)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(detailed.contains("first.rs"), "{detailed}");
    assert!(detailed.contains("second.rs"), "{detailed}");
}

#[test]
fn compact_tool_cache_refreshes_when_an_earlier_call_finishes() {
    let mut state = TuiState::default();
    state.set_language(Some(crate::frontend::tui::i18n::Language::En));
    state.set_tools_display(crate::frontend::command::ToolsDisplayMode::Compact);
    state.apply_event(SessionEvent::ToolStarted(ToolStartedEvent::new(
        "call-1",
        "fs__read",
        "read first",
    )));
    state.apply_event(SessionEvent::ToolStarted(ToolStartedEvent::new(
        "call-2",
        "fs__read",
        "read second",
    )));
    state.apply_event(SessionEvent::ToolFinished(ToolFinishedEvent {
        call_id: "call-2".into(),
        name: "fs__read".into(),
        summary: "read second".into(),
        outcome: ToolOutcome::Success,
        duration_ms: None,
        output: None,
    }));

    cached_transcript_row_count_with_reflow(&mut state, Theme::dark(), 80);
    let before = cached_item_lines(&mut state, 1, Theme::dark(), 80)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!before.contains("failed"), "{before}");

    state.apply_event(SessionEvent::ToolFinished(ToolFinishedEvent {
        call_id: "call-1".into(),
        name: "fs__read".into(),
        summary: "read first".into(),
        outcome: ToolOutcome::Failure,
        duration_ms: None,
        output: None,
    }));
    cached_transcript_row_count_with_reflow(&mut state, Theme::dark(), 80);
    let after = cached_item_lines(&mut state, 1, Theme::dark(), 80)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(after.contains("1 failed"), "{after}");
}

#[test]
fn compact_tool_groups_keep_their_headers_and_expand_independently_as_calls_arrive() {
    let mut state = TuiState::default();
    state.set_tools_display(crate::frontend::command::ToolsDisplayMode::Compact);
    let start = |state: &mut TuiState, id: &str| {
        let mut event = ToolStartedEvent::new(id, "fs__read", "read");
        event.arguments = Some(json!({"path": format!("{id}.rs")}).to_string());
        state.apply_event(SessionEvent::ToolStarted(event));
    };
    let draw = |state: &mut TuiState| draw_transcript_for_test(state, Theme::dark(), 96, 30);
    start(&mut state, "first");
    start(&mut state, "second");
    let closed = draw(&mut state);
    assert!(
        !closed.contains("first.rs") && closed.contains("second.rs"),
        "{closed}"
    );
    state.toggle_tool_group("first", 0);
    let open = draw(&mut state);
    assert!(
        open.contains("Tools · 2") && open.contains("first.rs"),
        "{open}"
    );
    start(&mut state, "third");
    let appended = draw(&mut state);
    let mut lines = appended.lines();
    for text in ["Tools · 3", "first.rs", "second.rs", "third.rs"] {
        assert!(lines.any(|line| line.contains(text)), "{appended}");
    }
    assert_eq!(appended.matches("third.rs").count(), 1);
    let rebuilds = state.transcript_render_cache.row_count_rebuilds;
    state.status_spinner_frame += 1;
    assert!(draw(&mut state).contains("Tools · 3"));
    assert_eq!(state.transcript_render_cache.row_count_rebuilds, rebuilds);

    state.apply_event(SessionEvent::AssistantDelta(AssistantDeltaEvent::new(
        "Next group",
    )));
    start(&mut state, "fourth");
    start(&mut state, "fifth");
    let split = draw(&mut state);
    assert!(
        split.contains("first.rs") && !split.contains("fourth.rs"),
        "{split}"
    );
    state.toggle_tool_group("fourth", 0);
    let both = draw(&mut state);
    assert!(
        both.contains("first.rs") && both.contains("fourth.rs"),
        "{both}"
    );
    state.toggle_tool_group("first", 0);
    let second_only = draw(&mut state);
    assert!(
        !second_only.contains("first.rs") && second_only.contains("fourth.rs"),
        "{second_only}"
    );
}

#[test]
fn compact_tools_render_background_subagents_as_detailed_cards() {
    let mut state = TuiState::default();
    state.set_language(Some(crate::frontend::tui::i18n::Language::En));
    state.set_tools_display(crate::frontend::command::ToolsDisplayMode::Compact);
    state.apply_event(SessionEvent::ToolStarted(ToolStartedEvent::new(
        "call-1",
        "agent__explore",
        "inspect repository",
    )));
    state.apply_event(SessionEvent::ToolFinished(ToolFinishedEvent {
        call_id: "call-1".into(),
        name: "agent__explore".into(),
        summary: "background run started".into(),
        outcome: ToolOutcome::Success,
        duration_ms: None,
        output: Some(
            json!({
                "data": {
                    "run_id": "run-1",
                    "child_session_id": "child-1",
                    "agent_name": "explorer",
                    "status": "running",
                    "background": true,
                    "active": true
                }
            })
            .to_string(),
        ),
    }));

    cached_transcript_row_count_with_reflow(&mut state, Theme::dark(), 80);
    let active = cached_item_lines(&mut state, 0, Theme::dark(), 80)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        active.contains("running [background/active] explorer"),
        "{active}"
    );
    assert!(active.contains("/child child-1"), "{active}");
    assert!(active.contains("explorer · 0s"), "{active}");
    assert!(!active.contains("Tools ·"), "{active}");

    let compact_active = transcript_lines(&state, Theme::dark(), 80)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    state.set_tools_display(crate::frontend::command::ToolsDisplayMode::Detailed);
    let detailed_active = transcript_lines(&state, Theme::dark(), 80)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(compact_active, detailed_active);
    state.set_tools_display(crate::frontend::command::ToolsDisplayMode::Compact);

    state.apply_event(SessionEvent::ToolFinished(ToolFinishedEvent {
        call_id: "call-1".into(),
        name: "agent__explore".into(),
        summary: "background run completed".into(),
        outcome: ToolOutcome::Success,
        duration_ms: None,
        output: Some(
            json!({
                "data": {
                    "run_id": "run-1",
                    "child_session_id": "child-1",
                    "agent_name": "explorer",
                    "status": "completed",
                    "background": true,
                    "active": false
                }
            })
            .to_string(),
        ),
    }));
    cached_transcript_row_count_with_reflow(&mut state, Theme::dark(), 80);
    let completed = cached_item_lines(&mut state, 0, Theme::dark(), 80)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        completed.contains("completed [background] explorer"),
        "{completed}"
    );
    assert!(!completed.contains("Tools ·"), "{completed}");
}

#[test]
fn compact_tools_keep_subagent_cards_between_ordinary_tool_groups() {
    let mut state = TuiState::default();
    state.set_language(Some(crate::frontend::tui::i18n::Language::En));
    state.set_tools_display(crate::frontend::command::ToolsDisplayMode::Compact);

    for (call_id, path) in [("call-1", "first.rs"), ("call-3", "second.rs")] {
        let mut started = ToolStartedEvent::new(call_id, "fs__read", "read file");
        started.arguments = Some(json!({"path": path}).to_string());
        state.apply_event(SessionEvent::ToolStarted(started));
        state.apply_event(SessionEvent::ToolFinished(ToolFinishedEvent {
            call_id: call_id.into(),
            name: "fs__read".into(),
            summary: "read file".into(),
            outcome: ToolOutcome::Success,
            duration_ms: None,
            output: None,
        }));
        if call_id == "call-1" {
            let mut subagent =
                ToolStartedEvent::new("call-2", "agent__explore", "inspect repository");
            subagent.arguments = Some(json!({"task": "inspect repository"}).to_string());
            state.apply_event(SessionEvent::ToolStarted(subagent));
            state.apply_event(SessionEvent::ToolFinished(ToolFinishedEvent {
                call_id: "call-2".into(),
                name: "agent__explore".into(),
                summary: "inspection completed".into(),
                outcome: ToolOutcome::Success,
                duration_ms: None,
                output: Some(
                    json!({
                        "data": {
                            "run_id": "run-1",
                            "child_session_id": "child-1",
                            "agent_name": "explorer",
                            "status": "completed",
                            "summary": "inspection completed",
                            "active": false
                        }
                    })
                    .to_string(),
                ),
            }));
        }
    }

    let compact = transcript_lines(&state, Theme::dark(), 80)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(compact.matches("Tools · 1").count(), 2, "{compact}");
    assert!(!compact.contains("Tools · 3"), "{compact}");
    assert!(compact.contains("first.rs"), "{compact}");
    assert!(
        compact.contains("completed explorer inspection completed"),
        "{compact}"
    );
    assert!(compact.contains("/child child-1"), "{compact}");
    assert!(compact.contains("second.rs"), "{compact}");
}

#[test]
fn compact_tools_render_subagent_control_calls_like_detailed_mode() {
    let mut state = TuiState::default();
    state.set_language(Some(crate::frontend::tui::i18n::Language::En));
    let mut started =
        ToolStartedEvent::new("call-status", "agent__status", "inspect subagent status");
    started.arguments = Some(json!({"run_id": "run-1"}).to_string());
    state.apply_event(SessionEvent::ToolStarted(started));
    state.apply_event(SessionEvent::ToolFinished(ToolFinishedEvent {
        call_id: "call-status".into(),
        name: "agent__status".into(),
        summary: "subagent completed".into(),
        outcome: ToolOutcome::Success,
        duration_ms: None,
        output: Some(json!({"data": {"run_id": "run-1", "active": false}}).to_string()),
    }));

    state.set_tools_display(crate::frontend::command::ToolsDisplayMode::Compact);
    let compact = transcript_lines(&state, Theme::dark(), 80)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    state.set_tools_display(crate::frontend::command::ToolsDisplayMode::Detailed);
    let detailed = transcript_lines(&state, Theme::dark(), 80)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");

    assert_eq!(compact, detailed);
    assert!(compact.contains("status completed"), "{compact}");
    assert!(!compact.contains("Tools ·"), "{compact}");
}

#[test]
fn compact_tools_render_cancelled_subagent_card_despite_stale_active_output() {
    let mut state = TuiState::default();
    state.set_language(Some(crate::frontend::tui::i18n::Language::En));
    state.set_tools_display(crate::frontend::command::ToolsDisplayMode::Compact);
    state.apply_event(SessionEvent::ToolStarted(ToolStartedEvent::new(
        "call-1",
        "agent__explore",
        "inspect repository",
    )));
    assert!(state.timeline.update_active_subagent_tool_live_summary(
        "child-1",
        Some("explorer"),
        Some("call-1"),
        "running",
        "background run started",
    ));
    state.apply_event(SessionEvent::ToolCancelled(ToolCancelledEvent::new(
        "call-1",
        "agent__explore",
    )));

    cached_transcript_row_count_with_reflow(&mut state, Theme::dark(), 80);
    let cancelled = cached_item_lines(&mut state, 0, Theme::dark(), 80)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(cancelled.contains("explorer"), "{cancelled}");
    assert!(!cancelled.contains("Tools ·"), "{cancelled}");

    let compact = transcript_lines(&state, Theme::dark(), 80)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    state.set_tools_display(crate::frontend::command::ToolsDisplayMode::Detailed);
    let detailed = transcript_lines(&state, Theme::dark(), 80)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(compact, detailed);
}

#[test]
fn streaming_reasoning_status_wraps_at_narrow_width() {
    let mut state = TuiState::default();
    state.set_thoughts_display(crate::frontend::command::ThoughtsDisplayMode::Compact);
    state.apply_event(SessionEvent::ReasoningDelta(ReasoningDeltaEvent::new(
        "reasoning-1",
        "检查缓存状态",
    )));

    for width in [8, 12, 18] {
        let lines = transcript_lines(&state, Theme::dark(), width);
        assert!(
            lines
                .iter()
                .all(|line| display_width(&line.to_string()) <= width),
            "width {width}: {lines:?}"
        );
    }
}

#[test]
fn reasoning_display_modes_and_narrow_width_render_cleanly() {
    let start = std::time::Instant::now();
    let mut state = TuiState::default();
    state.apply_event(SessionEvent::ReasoningDelta(ReasoningDeltaEvent::at(
        "reasoning-1",
        "Inspecting cache\nRead the cached document and compare adjacent items.",
        start,
    )));
    state.apply_event(SessionEvent::ReasoningDone(ReasoningDoneEvent::at(
        "reasoning-1",
        "Inspecting cache\nRead the cached document and compare adjacent items.",
        start + std::time::Duration::from_millis(1_250),
    )));

    for mode in [
        crate::frontend::command::ThoughtsDisplayMode::Compact,
        crate::frontend::command::ThoughtsDisplayMode::Titles,
        crate::frontend::command::ThoughtsDisplayMode::Scroll,
        crate::frontend::command::ThoughtsDisplayMode::Full,
    ] {
        state.set_thoughts_display(mode);
        let lines = transcript_lines(&state, Theme::dark(), 18);
        assert!(
            lines
                .iter()
                .all(|line| display_width(&line.to_string()) <= 18)
        );
        let text = lines
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("Inspecting cache"), "{mode:?}: {text}");
        assert_eq!(
            text.contains("Read the cached"),
            mode == crate::frontend::command::ThoughtsDisplayMode::Full,
            "{mode:?}: {text}"
        );
    }
}

#[test]
fn scroll_reasoning_shows_only_the_latest_three_lines() {
    let start = std::time::Instant::now();
    let text = "Title\nline one\nline two\nline three\nline four\nline five";
    let mut state = TuiState::default();
    state.set_thoughts_display(crate::frontend::command::ThoughtsDisplayMode::Scroll);
    state.apply_event(SessionEvent::ReasoningDelta(ReasoningDeltaEvent::at(
        "reasoning-1",
        text,
        start,
    )));
    state.apply_event(SessionEvent::ReasoningDone(ReasoningDoneEvent::at(
        "reasoning-1",
        text,
        start,
    )));

    let rendered = transcript_lines(&state, Theme::dark(), 80)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(rendered.contains("Title"));
    assert!(!rendered.contains("line one"));
    assert!(!rendered.contains("line two"));
    assert!(rendered.contains("line three"));
    assert!(rendered.contains("line four"));
    assert!(rendered.contains("line five"));
}

#[test]
fn result_mode_shows_compact_work_until_each_turn_has_a_final_reply() {
    use crate::frontend::command::DisplayMode;
    use crate::session::TurnOutcome;
    let mut state = TuiState::default();
    state.set_display_mode(DisplayMode::Result);
    let draw = |state: &mut TuiState| draw_transcript_for_test(state, Theme::dark(), 96, 30);
    let start = std::time::Instant::now();
    state.set_language(Some(crate::frontend::tui::i18n::Language::En));
    state.apply_event(SessionEvent::TurnStarted);
    state.apply_event(SessionEvent::UserMessage(UserMessageEvent::new(
        "Check status",
    )));
    state.apply_event(SessionEvent::ReasoningDelta(ReasoningDeltaEvent::at(
        "r-1",
        "Inspecting\nPrivate details",
        start,
    )));
    state.apply_event(SessionEvent::ReasoningDone(ReasoningDoneEvent::at(
        "r-1",
        "Inspecting\nPrivate details",
        start,
    )));
    state.apply_event(SessionEvent::AssistantDelta(AssistantDeltaEvent::new(
        "Reading files.",
    )));
    let mut tool = ToolStartedEvent::new("call-1", "fs__read", "fs__read Cargo.toml");
    tool.arguments = Some(json!({"path": "Cargo.toml"}).to_string());
    state.apply_event(SessionEvent::ToolStarted(tool));
    state.apply_event(SessionEvent::ToolFinished(ToolFinishedEvent {
        call_id: "call-1".into(),
        name: "fs__read".into(),
        summary: "fs__read Cargo.toml".into(),
        outcome: ToolOutcome::Success,
        duration_ms: None,
        output: Some("{}".into()),
    }));
    let working = draw(&mut state);
    for value in ["Inspecting", "Reading files.", "Cargo.toml"] {
        assert!(working.contains(value), "{working}");
    }
    assert!(!working.contains("Private details"));
    state.toggle_tool_group("call-1", 0);
    state.toggle_tool_output("call-1");
    let expanded = draw(&mut state);
    assert!(
        expanded.contains("Tools · 1")
            && expanded.contains("Cargo.toml")
            && expanded.contains("{}"),
        "{expanded}"
    );
    state.push_queued_user_message_preview(
        crate::projection::user_content::UserMessageSubmission::new("next", "Check again".into()),
    );
    state.apply_event(SessionEvent::AssistantDelta(AssistantDeltaEvent::new(
        "Finishing up. All good.",
    )));
    state.apply_event(SessionEvent::AssistantPersisted {
        last_message: Some("All good.".into()),
    });
    state.apply_event(SessionEvent::AssistantDone { message_id: None });
    state.apply_event(SessionEvent::TurnFinished {
        outcome: TurnOutcome::Completed,
    });
    let done = draw(&mut state);
    assert!(
        done.contains("Check status") && done.contains("All good.") && done.contains("Check again"),
        "{done}"
    );
    for value in [
        "Inspecting",
        "Reading files.",
        "Tools · 1",
        "Cargo.toml",
        "{}",
        "Finishing up.",
    ] {
        assert!(!done.contains(value), "{done}");
    }
    let mut lines = done.lines();
    assert!(lines.any(|line| line.contains("Check status")), "{done}");
    let summary_line = lines.find(|line| line.contains("Show work")).unwrap();
    assert!(summary_line.trim_start().starts_with('▸'), "{done}");
    assert!(lines.next().unwrap().contains("All good."), "{done}");
    let summary = state
        .timeline
        .items()
        .iter()
        .position(|item| matches!(item, TimelineItem::TurnSummary(_)))
        .unwrap();
    let row = state.transcript_render_cache.row_starts()[summary] as u16;
    assert_eq!(
        state.transcript_click_target(4, row),
        Some(crate::frontend::tui::state::TranscriptClickTarget::TurnProcess(summary))
    );
    let now = std::time::Instant::now();
    let duration = crate::frontend::tui::skin::panel::DURATION;
    state.toggle_turn_process(summary, now);
    let initial = draw(&mut state);
    assert!(!initial.contains("Reading files."), "{initial}");
    state.begin_live_presentations(now + duration / 2);
    let midway = draw(&mut state);
    assert!(
        midway.contains("Cargo.toml") && !midway.contains("Inspecting"),
        "{midway}"
    );
    let rebuilds = state.transcript_render_cache.row_count_rebuilds;
    state.begin_live_presentations(now + duration);
    let open = draw(&mut state);
    assert_eq!(state.transcript_render_cache.row_count_rebuilds, rebuilds);
    let summary_line = open
        .lines()
        .find(|line| line.contains("Hide work"))
        .unwrap();
    assert!(summary_line.trim_start().starts_with('▴'), "{open}");
    for value in [
        "Inspecting",
        "Reading files.",
        "Tools · 1",
        "Cargo.toml",
        "{}",
        "Finishing up.",
    ] {
        assert!(open.contains(value), "{open}");
    }
    let row = state.transcript_render_cache.row_starts()[summary] as u16;
    assert_eq!(
        state.transcript_click_target(4, row),
        Some(crate::frontend::tui::state::TranscriptClickTarget::TurnProcess(summary))
    );
    assert_eq!(open.matches("All good.").count(), 1);
    state.toggle_turn_process(summary, now + duration);
    assert!(draw(&mut state).contains("Inspecting"));
    state.begin_live_presentations(now + duration + duration / 2);
    let closing = draw(&mut state);
    assert!(
        closing.contains("Cargo.toml") && !closing.contains("Inspecting"),
        "{closing}"
    );
    state.begin_live_presentations(now + duration * 2);
    assert_eq!(draw(&mut state), done);
    state.apply_event(SessionEvent::TurnStarted);
    assert!(state.activate_queued_user_message("next"));
    state.apply_event(SessionEvent::ReasoningDelta(ReasoningDeltaEvent::at(
        "r-2",
        "Reviewing",
        start,
    )));
    state.apply_event(SessionEvent::AssistantDelta(AssistantDeltaEvent::new(
        "Partial reply",
    )));
    state.apply_event(SessionEvent::TurnFinished {
        outcome: TurnOutcome::Interrupted,
    });
    let interrupted = draw(&mut state);
    for value in ["All good.", "Check again", "Partial reply", "interrupted"] {
        assert!(interrupted.contains(value), "{interrupted}");
    }
    assert!(!interrupted.contains("Reviewing"), "{interrupted}");
    assert_eq!(interrupted.matches("Show work").count(), 2);
    state.set_display_mode(DisplayMode::Full);
    let full = draw(&mut state);
    assert!(
        full.contains("Reading files.")
            && full.contains("Private details")
            && full.contains("Finishing up.")
            && full.contains("Reviewing"),
        "{full}"
    );
}

#[test]
fn result_mode_interruption_folds_tool_progress_and_keeps_queued_input() {
    use crate::frontend::command::DisplayMode;
    use crate::projection::user_content::UserMessageSubmission;
    use crate::session::TurnOutcome;
    let mut state = TuiState::default();
    state.set_language(Some(crate::frontend::tui::i18n::Language::En));
    state.set_display_mode(DisplayMode::Result);
    let draw = |state: &mut TuiState| draw_transcript_for_test(state, Theme::dark(), 80, 20);
    state.apply_event(SessionEvent::TurnStarted);
    state.apply_event(SessionEvent::UserMessage(UserMessageEvent::new(
        "First request",
    )));
    state.apply_event(SessionEvent::AssistantDelta(AssistantDeltaEvent::new(
        "Checking files",
    )));
    let mut tool = ToolStartedEvent::new("call", "fs__read", "read config");
    tool.arguments = Some(json!({"path": "config.rs"}).to_string());
    state.apply_event(SessionEvent::ToolStarted(tool));
    state.push_queued_user_message_preview(UserMessageSubmission::new(
        "next",
        "Next request".into(),
    ));
    state.apply_event(SessionEvent::Interrupted);
    let stopping = draw(&mut state);
    assert!(stopping.contains("Checking files") && !stopping.contains("interrupted"));
    state.apply_event(SessionEvent::TurnFinished {
        outcome: TurnOutcome::Interrupted,
    });
    let closed = draw(&mut state);
    assert!(
        closed.contains("First request") && closed.contains("Next request"),
        "{closed}"
    );
    assert!(
        !closed.contains("Checking files") && !closed.contains("config.rs"),
        "{closed}"
    );
    assert!(
        closed
            .lines()
            .any(|line| line.contains("interrupted ") && line.contains("s · Show work")),
        "{closed}"
    );
    let summary = state
        .timeline
        .items()
        .iter()
        .position(|item| matches!(item, TimelineItem::TurnSummary(_)))
        .unwrap();
    let now = std::time::Instant::now();
    state.toggle_turn_process(summary, now);
    state.begin_live_presentations(now + crate::frontend::tui::skin::panel::DURATION);
    let open = draw(&mut state);
    for value in [
        "Checking files",
        "config.rs",
        "Hide work",
        "interrupted",
        "Next request",
    ] {
        assert!(open.contains(value), "{open}");
    }
}

#[test]
fn result_mode_long_failed_work_keeps_the_error_and_toggle_reachable() {
    use crate::frontend::command::DisplayMode;
    use crate::frontend::tui::{skin::panel::DURATION, state::TranscriptClickTarget};
    use crate::session::{ErrorEvent, TurnOutcome};
    for outcome in [TurnOutcome::Failed, TurnOutcome::Aborted] {
        let mut state = TuiState::default();
        state.set_language(Some(crate::frontend::tui::i18n::Language::En));
        state.set_display_mode(DisplayMode::Result);
        let draw = |state: &mut TuiState| draw_transcript_for_test(state, Theme::dark(), 40, 14);
        state.apply_event(SessionEvent::TurnStarted);
        state.apply_event(SessionEvent::UserMessage(UserMessageEvent::new("Request")));
        for i in 0..100 {
            state
                .timeline
                .push_restored_message(MessageRole::Assistant, format!("Step {i}"));
        }
        state.apply_event(SessionEvent::ToolStarted(ToolStartedEvent::new(
            "call", "fs__read", "read",
        )));
        state.apply_event(SessionEvent::Error(ErrorEvent::new("Connection lost")));
        assert!(!draw(&mut state).contains("Hide work"));
        state.apply_event(SessionEvent::TurnFinished { outcome });
        let click = |state: &mut TuiState, text: &str, label: &str| {
            let row = text
                .lines()
                .position(|line| line.contains(label))
                .unwrap_or_else(|| panic!("{text}"));
            let Some(TranscriptClickTarget::TurnProcess(index)) =
                state.transcript_click_target(3, row as u16)
            else {
                panic!("{text}")
            };
            index
        };
        let open = draw(&mut state);
        let summary = click(&mut state, &open, "Hide work");
        assert!(
            open.contains("Step 99") && open.contains("Connection lost"),
            "{open}"
        );
        let now = std::time::Instant::now();
        state.toggle_turn_process(summary, now);
        draw(&mut state);
        state.begin_live_presentations(now + DURATION / 2);
        let closing = draw(&mut state);
        assert_eq!(click(&mut state, &closing, "Show work"), summary);
        state.begin_live_presentations(now + DURATION);
        let closed = draw(&mut state);
        assert!(
            closed.contains("Request")
                && closed.contains("Connection lost")
                && !closed.contains("Step"),
            "{closed}"
        );
        assert_eq!(click(&mut state, &closed, "Show work"), summary);
        state.toggle_turn_process(summary, now + DURATION);
        draw(&mut state);
        state.begin_live_presentations(now + DURATION * 2);
        assert_eq!(draw(&mut state), open);
    }
}

#[test]
fn turn_fold_tracks_visible_rows_in_history_and_can_reverse_in_place() {
    use crate::frontend::command::DisplayMode;
    use crate::frontend::tui::{
        i18n::Language,
        selection::extract_selected_text,
        skin::panel::DURATION,
        state::{TextSelection, TranscriptClickTarget},
        theme::TranscriptStyle,
    };
    let mut cards = Theme::light();
    cards.skin.transcript_style = TranscriptStyle::Cards;
    for (theme, width) in [(Theme::dark(), 32), (cards, 64)] {
        let mut state = TuiState::default();
        state.set_language(Some(Language::ZhCn));
        state.set_display_mode(DisplayMode::Result);
        let timeline = &mut state.timeline;
        for i in 0..8 {
            timeline.push_restored_message(MessageRole::User, format!("history {i}"));
        }
        timeline.push_user_message(UserMessageEvent::new("检查项目"));
        timeline.push_restored_message(MessageRole::Assistant, "hidden early".into());
        timeline.push_user_shell_started("sh".into(), "pwd".into());
        timeline.append_user_shell_output("sh", crate::tool::ToolOutputStream::Stdout, "/project");
        for i in 0..6 {
            timeline.push_restored_message(MessageRole::Assistant, format!("细节 {i}"));
        }
        let summary = timeline.items().len();
        timeline.push_restored_message(MessageRole::Assistant, "检查完毕".into());
        timeline.finish_turn(crate::session::TurnOutcome::Completed, None);
        for i in 0..10 {
            timeline.push_restored_message(MessageRole::User, format!("later {i}"));
        }
        let draw = |state: &mut TuiState| draw_transcript_for_test(state, theme, width, 30);
        draw(&mut state);
        let summary_row = 24;
        state.scroll_transcript_to_top_row(
            state.transcript_render_cache.row_starts()[summary] - summary_row,
        );
        let before = draw(&mut state);
        let now = std::time::Instant::now();
        state.toggle_turn_process(summary, now);
        draw(&mut state);
        state.begin_live_presentations(now + DURATION / 2);
        let mid = draw(&mut state);
        assert!(
            mid.contains("细节 5") && !mid.contains("hidden early") && mid.contains("pwd"),
            "{mid}"
        );
        assert_eq!(
            state.transcript_click_target(3, summary_row as u16),
            Some(TranscriptClickTarget::TurnProcess(summary))
        );
        let row = mid
            .lines()
            .position(|line| line.contains("细节 5"))
            .unwrap() as u16;
        let anchor = |row| {
            (0..width)
                .find_map(|col| state.map_mouse_to_anchor(col, row))
                .unwrap()
        };
        assert_eq!(anchor(row).item_index, summary - 1);
        let start = anchor(
            mid.lines()
                .position(|line| line.contains("/project"))
                .unwrap() as u16,
        );
        let answer = mid
            .lines()
            .position(|line| line.contains("检查完毕"))
            .unwrap() as u16;
        state.text_selection = Some(TextSelection {
            start,
            end: anchor(answer),
        });
        let copied = extract_selected_text(&state);
        assert!(
            copied.contains("细节 5") && !copied.contains("细节 0"),
            "{copied}"
        );
        state.toggle_turn_process(summary, now + DURATION / 2);
        let reversing = draw(&mut state);
        assert_eq!(
            mid.lines().take(summary_row).collect::<Vec<_>>(),
            reversing.lines().take(summary_row).collect::<Vec<_>>()
        );
        state.begin_live_presentations(now + DURATION * 2);
        assert_eq!(draw(&mut state), before);
    }
}

#[test]
fn result_mode_expands_file_changes_until_the_answer_and_folds_peer_traffic() {
    use crate::frontend::command::DisplayMode;
    use crate::session::TurnOutcome;
    let mut state = TuiState::default();
    state.set_display_mode(DisplayMode::Result);
    let draw = |state: &mut TuiState| draw_transcript_for_test(state, Theme::dark(), 96, 180);
    let run = |state: &mut TuiState, name: &str, args: serde_json::Value| {
        let call_id = format!("call-{}", state.active_timeline().items().len());
        let mut tool = ToolStartedEvent::new(call_id.clone(), name, name);
        tool.arguments = Some(args.to_string());
        state.apply_event(SessionEvent::ToolStarted(tool));
        state.apply_event(SessionEvent::ToolFinished(ToolFinishedEvent {
            call_id,
            name: name.into(),
            summary: name.into(),
            outcome: ToolOutcome::Success,
            duration_ms: None,
            output: Some("{}".into()),
        }));
    };
    state.apply_event(SessionEvent::UserMessage(UserMessageEvent::new(
        "Update config",
    )));
    run(&mut state, "fs__read", json!({"path":"before.toml"}));
    run(
        &mut state,
        "edit__apply_patch",
        json!({"edits":[{
            "path":"config.toml", "find":"old_setting", "replace": format!("{}new_setting", "line\n".repeat(125))
        }]}),
    );
    run(
        &mut state,
        "fs__write",
        json!({"path":"report.txt", "content":"report_body"}),
    );
    run(
        &mut state,
        "fs__append",
        json!({"path":"log.txt", "content":"log_entry"}),
    );
    run(&mut state, "fs__read", json!({"path":"after.toml"}));
    let working = draw(&mut state);
    for text in [
        "before.toml",
        "Patch config.toml",
        "old_setting",
        "new_setting",
        "report_body",
        "log_entry",
        "after.toml",
    ] {
        assert!(working.contains(text), "missing {text}");
    }
    state.set_display_mode(DisplayMode::Compact);
    assert!(!draw(&mut state).contains("Patch config.toml"));
    state.set_display_mode(DisplayMode::Result);
    state.apply_event(SessionEvent::AssistantDelta(AssistantDeltaEvent::new(
        "Progress. Updated.",
    )));
    state.apply_event(SessionEvent::AssistantPersisted {
        last_message: Some("Updated.".into()),
    });
    run(&mut state, "peer__discover", json!({}));
    state.apply_event(SessionEvent::AssistantPersisted { last_message: None });
    run(&mut state, "peer__send", json!({"message":"notify_peer"}));
    state.apply_event(SessionEvent::TurnFinished {
        outcome: TurnOutcome::Completed,
    });
    let done = draw(&mut state);
    assert!(done.contains("Update config") && done.contains("Updated."));
    for text in [
        "Progress.",
        "config.toml",
        "report_body",
        "log_entry",
        "after.toml",
        "peer__send",
        "notify_peer",
    ] {
        assert!(!done.contains(text), "unexpected {text}");
    }
    state.set_display_mode(DisplayMode::Full);
    let full = draw(&mut state);
    assert!(full.contains("Patch config.toml") && full.contains("notify_peer"));
}

#[test]
fn consecutive_reasoning_titles_are_separated_outside_compact_mode() {
    let start = std::time::Instant::now() - std::time::Duration::from_secs(1);
    let mut state = TuiState::default();
    for (index, title) in ["First thought", "Second thought", "Third thought"]
        .into_iter()
        .enumerate()
    {
        let observed_at = start + std::time::Duration::from_millis(index as u64 * 100);
        let item_id = format!("reasoning-{index}");
        state.apply_event(SessionEvent::ReasoningDelta(ReasoningDeltaEvent::at(
            &item_id,
            title,
            observed_at,
        )));
        state.apply_event(SessionEvent::ReasoningDone(ReasoningDoneEvent::at(
            item_id,
            title,
            observed_at + std::time::Duration::from_millis(50),
        )));
    }

    for mode in [
        crate::frontend::command::ThoughtsDisplayMode::Titles,
        crate::frontend::command::ThoughtsDisplayMode::Full,
    ] {
        state.set_thoughts_display(mode);
        let lines = transcript_lines(&state, Theme::dark(), 80)
            .into_iter()
            .map(|line| line.to_string())
            .collect::<Vec<_>>();
        let title_rows = lines
            .iter()
            .enumerate()
            .filter_map(|(index, line)| line.contains("Thought:").then_some(index))
            .collect::<Vec<_>>();

        assert_eq!(title_rows.len(), 3, "{mode:?}: {lines:?}");
        assert!(
            title_rows
                .windows(2)
                .all(|rows| lines[rows[0] + 1..rows[1]].iter().any(String::is_empty)),
            "{mode:?}: {lines:?}"
        );

        let total_rows = cached_transcript_row_count(&mut state, Theme::dark(), 80);
        let cached = visible_cached_transcript_lines(
            &mut state,
            Theme::dark(),
            80,
            u16::try_from(total_rows).expect("test transcript fits in u16 rows"),
            0,
        )
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>();
        assert_eq!(cached, lines, "{mode:?}");
    }

    state.set_thoughts_display(crate::frontend::command::ThoughtsDisplayMode::Compact);
    let compact = transcript_lines(&state, Theme::dark(), 80)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!compact.contains("First thought"), "{compact}");
    assert!(!compact.contains("Second thought"), "{compact}");
    assert!(compact.contains("Third thought"), "{compact}");
}

#[test]
fn cached_and_document_visible_windows_share_geometry() {
    let mut state = TuiState::default();
    state.apply_event(SessionEvent::UserMessage(UserMessageEvent::new(
        "first item with enough text to wrap across rows",
    )));
    state.apply_event(SessionEvent::AssistantDelta(AssistantDeltaEvent::new(
        "second item with enough text to wrap across rows",
    )));
    state.apply_event(SessionEvent::AssistantDone { message_id: None });
    state.apply_event(SessionEvent::ToolStarted(ToolStartedEvent::new(
        "call-tail",
        "fs__list",
        "tail item",
    )));

    let theme = Theme::dark();
    let width = 18;
    let total_rows = cached_transcript_row_count(&mut state, theme, width);
    let item_rows = state.transcript_render_cache.row_counts.clone();
    assert!(item_rows.iter().any(|count| *count > 1));
    assert!(total_rows > surface::TRANSCRIPT_TOP_SPACER + 2);

    for (scroll, rows) in [
        (0, 2),
        (surface::TRANSCRIPT_TOP_SPACER, 3),
        (surface::TRANSCRIPT_TOP_SPACER + item_rows[0] + 1, 3),
        (total_rows.saturating_sub(3), 3),
        (total_rows + 100, 3),
    ] {
        let cached = visible_cached_transcript_lines(&mut state, theme, width, rows, scroll)
            .into_iter()
            .map(|line| line.to_string())
            .collect::<Vec<_>>();
        let documents = visible_document_lines(&state, rows, scroll)
            .into_iter()
            .map(|line| {
                line.map(|line| {
                    crate::frontend::tui::transcript_ratatui::line_to_ratatui(line).to_string()
                })
                .unwrap_or_default()
            })
            .collect::<Vec<_>>();
        assert_eq!(cached, documents, "scroll={scroll}, rows={rows}");
        assert!(cached.len() <= rows as usize);
    }
}

#[test]
fn cached_visible_window_reuses_geometry_after_width_reflow() {
    let mut state = TuiState::default();
    state.apply_event(SessionEvent::AssistantDelta(AssistantDeltaEvent::new(
        "a deliberately long transcript item that reflows at a narrower width",
    )));
    state.apply_event(SessionEvent::AssistantDone { message_id: None });
    state.apply_event(SessionEvent::UserMessage(UserMessageEvent::new(
        "a second item follows the reflowed item",
    )));

    let theme = Theme::dark();
    cached_transcript_row_count(&mut state, theme, 80);
    let (total_rows, _) = cached_transcript_row_count_with_reflow(&mut state, theme, 20);
    for scroll in [0, 2, total_rows.saturating_sub(4)] {
        let cached = visible_cached_transcript_lines(&mut state, theme, 20, 4, scroll)
            .into_iter()
            .map(|line| line.to_string())
            .collect::<Vec<_>>();
        let documents = visible_document_lines(&state, 4, scroll)
            .into_iter()
            .map(|line| {
                line.map(|line| {
                    crate::frontend::tui::transcript_ratatui::line_to_ratatui(line).to_string()
                })
                .unwrap_or_default()
            })
            .collect::<Vec<_>>();
        assert_eq!(cached, documents, "scroll={scroll}");
    }
}

#[test]
fn cached_visible_transcript_matches_full_transcript_window() {
    let mut state = TuiState::default();
    state.apply_event(SessionEvent::UserMessage(UserMessageEvent::new("seed")));
    for index in 0..30 {
        state
            .timeline
            .push_assistant_delta(AssistantDeltaEvent::new(format!("history line {index}")));
    }
    state.apply_event(SessionEvent::AssistantDelta(AssistantDeltaEvent::new(
        "# Heading\n```rust\nlet value = 42;\n```\n- done",
    )));
    state.apply_event(SessionEvent::AssistantDone { message_id: None });

    let theme = Theme::dark();
    let width = 72;
    let full = transcript_lines(&state, theme, width);
    let total_rows = cached_transcript_row_count(&mut state, theme, width);
    let visible = visible_cached_transcript_lines(&mut state, theme, width, 9, 12)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>();
    let expected = visible_transcript_lines(&full, 9, 12)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>();

    assert_eq!(total_rows, full.len());
    assert_eq!(visible, expected);
}

#[test]
fn fixed_height_tool_animation_reuses_history_geometry() {
    let mut state = TuiState::default();
    state.set_tools_display(crate::frontend::command::ToolsDisplayMode::Detailed);
    for _ in 0..100 {
        state
            .timeline
            .push_restored_message(MessageRole::Assistant, "history".into());
    }
    state.apply_event(SessionEvent::ToolStarted(ToolStartedEvent::new(
        "call-1",
        "shell__exec",
        "cargo check",
    )));
    let theme = Theme::dark();
    let height = cached_transcript_row_count(&mut state, theme, 100);
    let rebuilds = state.transcript_render_cache.row_count_rebuilds;
    for frame in [1, 4, 8] {
        state.status_spinner_frame = frame;
        let top = height.saturating_sub(8);
        let visible = visible_cached_transcript_lines(&mut state, theme, 100, 8, top);
        assert_eq!(
            visible,
            visible_transcript_lines(&transcript_lines(&state, theme, 100), 8, top)
        );
        assert_eq!(state.transcript_render_cache.row_count_rebuilds, rebuilds);
    }
}

#[test]
fn cached_row_count_refreshes_after_timeline_mutation() {
    let mut state = TuiState::default();
    state.apply_event(SessionEvent::AssistantDelta(AssistantDeltaEvent::new(
        "first",
    )));

    let theme = Theme::dark();
    let width = 80;
    let before_rows = cached_transcript_row_count(&mut state, theme, width);
    let before_rebuilds = state.transcript_render_cache.row_count_rebuilds;

    state.apply_event(SessionEvent::AssistantDelta(AssistantDeltaEvent::new(
        " second",
    )));

    let after_rows = cached_transcript_row_count(&mut state, theme, width);
    assert_eq!(
        state.transcript_render_cache.row_count_rebuilds,
        before_rebuilds + 1
    );
    assert!(after_rows >= before_rows);
    assert_eq!(after_rows, transcript_lines(&state, theme, width).len());
}

#[test]
fn transcript_cache_invalidates_streaming_assistant_item() {
    let mut state = TuiState::default();
    state.apply_event(SessionEvent::AssistantDelta(AssistantDeltaEvent::new(
        "first",
    )));

    let theme = Theme::dark();
    let width = 80;
    let before_rows = cached_transcript_row_count(&mut state, theme, width);
    let before_revision = state.transcript_render_cache.entries[0].revision;

    state.apply_event(SessionEvent::AssistantDelta(AssistantDeltaEvent::new(
        " second",
    )));

    let after_rows = cached_transcript_row_count(&mut state, theme, width);
    let after_revision = state.transcript_render_cache.entries[0].revision;
    let visible = visible_cached_transcript_lines(&mut state, theme, width, 8, 0)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");

    assert_eq!(before_rows, after_rows);
    assert_ne!(before_revision, after_revision);
    assert!(visible.contains("first second"), "{visible}");
}

#[test]
fn transcript_cache_is_namespaced_by_timeline_replacement() {
    let mut state = TuiState::default();
    state
        .timeline
        .push_assistant_delta(AssistantDeltaEvent::new("old timeline"));
    let theme = Theme::dark();
    let width = 80;

    cached_transcript_row_count(&mut state, theme, width);
    assert!(
        visible_cached_transcript_lines(&mut state, theme, width, 8, 0)
            .into_iter()
            .any(|line| line.to_string().contains("old timeline"))
    );

    state.timeline = Timeline::new();
    state
        .timeline
        .push_assistant_delta(AssistantDeltaEvent::new("new timeline"));

    let visible = visible_cached_transcript_lines(&mut state, theme, width, 8, 0)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");

    assert!(visible.contains("new timeline"), "{visible}");
    assert!(!visible.contains("old timeline"), "{visible}");
}

#[test]
fn manual_history_view_stays_anchored_when_streaming_rows_append() {
    let theme = Theme::dark();
    let width = 80;
    let viewport_rows = 5;
    let mut state = TuiState::default();

    for index in 0..24 {
        state
            .timeline
            .push_assistant_delta(AssistantDeltaEvent::new(format!("history line {index}")));
    }

    let before_lines = transcript_lines(&state, theme, width);
    state.sync_transcript_viewport_rows_with_reflow(before_lines.len(), false);
    let target_top = 6usize;
    let before_max_scroll =
        crate::frontend::tui::measure::max_scroll(before_lines.len(), viewport_rows);
    state.transcript_scroll = before_max_scroll.saturating_sub(target_top);
    state.auto_scroll = false;

    let before_top = crate::frontend::tui::measure::resolved_scroll_offset(
        before_lines.len(),
        viewport_rows,
        state.transcript_scroll,
        state.auto_scroll,
    );
    let before_visible = visible_transcript_lines(&before_lines, viewport_rows, before_top);
    let before_first = before_visible
        .first()
        .map(|line| line.to_string())
        .expect("visible row before append");

    state.apply_event(SessionEvent::AssistantDelta(AssistantDeltaEvent::new(
        "streaming row one\nstreaming row two\nstreaming row three",
    )));

    let after_lines = transcript_lines(&state, theme, width);
    state.sync_transcript_viewport_rows_with_reflow(after_lines.len(), false);
    let after_top = crate::frontend::tui::measure::resolved_scroll_offset(
        after_lines.len(),
        viewport_rows,
        state.transcript_scroll,
        state.auto_scroll,
    );
    let after_visible = visible_transcript_lines(&after_lines, viewport_rows, after_top);
    let after_first = after_visible
        .first()
        .map(|line| line.to_string())
        .expect("visible row after append");

    assert_eq!(after_top, before_top);
    assert_eq!(after_first, before_first);
    assert!(!state.auto_scroll);
}

#[test]
fn panel_motion_clips_cached_history_and_reflows_once_at_the_reading_position() {
    let mut state = TuiState::default();
    state.set_transcript_scrollbar_visible(true);
    for index in 0..32 {
        state.timeline.push_restored_message(
            MessageRole::Assistant,
            format!("**history {index}** {}", "正文".repeat(18)),
        );
    }
    let theme = Theme::dark();
    draw_transcript_for_test(&mut state, theme, 96, 8);
    let top = state.transcript_render_cache.row_starts()[12];
    state.scroll_transcript_to_top_row(top);
    draw_transcript_for_test(&mut state, theme, 96, 8);
    let rebuilds = state.transcript_render_cache.row_count_rebuilds;
    let parsed = state.transcript_render_cache.assistant_markdown_chars;
    assert!(parsed > 0);
    state.text_selection = Some(crate::frontend::tui::state::TextSelection {
        start: state.map_mouse_to_anchor(2, 0).unwrap(),
        end: state.map_mouse_to_anchor(5, 0).unwrap(),
    });
    state.selection_in_progress = true;

    let mut terminal = Terminal::new(TestBackend::new(96, 8)).unwrap();
    for width in [81, 67, 48, 35] {
        let area = Rect::new(2, 0, width, 7);
        terminal
            .draw(paint_test(|frame| {
                super::render_transcript_with_motion(frame, &mut state, area, theme, true)
            }))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let bar = area.right() - 1;
        assert_eq!(state.last_scrollbar_area, Rect::new(bar, 0, 1, 7));
        assert_eq!(state.map_mouse_to_anchor(4, 0).unwrap().item_index, 12);
        assert!(state.map_mouse_to_anchor(bar, 0).is_none());
        assert!(state.text_selection.is_none() && !state.selection_in_progress);
        for y in 0..area.height {
            assert_ne!(buffer[(bar, y)].symbol(), " ");
            assert!((area.right()..96).all(|x| buffer[(x, y)].symbol() == " "));
        }
        assert_eq!(state.last_transcript_scroll_top, top);
        assert_eq!(state.transcript_render_cache.row_count_rebuilds, rebuilds);
        assert_eq!(
            state.transcript_render_cache.assistant_markdown_chars,
            parsed
        );
    }

    let settled = draw_transcript_for_test(&mut state, theme, 35, 7);
    assert!(settled.lines().next().unwrap().contains("history 12"));
    assert!(state.last_transcript_scroll_top > top);
    assert!(!state.auto_scroll);
    draw_transcript_for_test(&mut state, theme, 35, 7);
    assert_eq!(
        state.transcript_render_cache.row_count_rebuilds,
        rebuilds + 1
    );
    assert_eq!(
        state.transcript_render_cache.assistant_markdown_chars,
        parsed * 2
    );
}

#[test]
fn panel_motion_follows_new_messages_at_the_bottom() {
    let mut state = TuiState::default();
    let theme = Theme::dark();
    state
        .timeline
        .push_restored_message(MessageRole::Assistant, "history ".repeat(100));
    draw_transcript_for_test(&mut state, theme, 35, 6);
    let parsed = state.transcript_render_cache.assistant_markdown_chars;
    state
        .timeline
        .push_restored_message(MessageRole::Assistant, "latest".into());
    let mut terminal = Terminal::new(TestBackend::new(74, 6)).unwrap();
    terminal
        .draw(paint_test(|frame| {
            super::render_transcript_with_motion(frame, &mut state, frame.area(), theme, true)
        }))
        .unwrap();
    assert_eq!(
        state.transcript_render_cache.assistant_markdown_chars,
        parsed + "latest".len()
    );
    assert_eq!(state.map_mouse_to_anchor(2, 5).unwrap().item_index, 1);
    let settled = draw_transcript_for_test(&mut state, theme, 96, 6);
    assert!(settled.lines().last().unwrap().contains("latest"));
    assert!(state.auto_scroll);
    assert_eq!(state.transcript_scroll, 0);
}

#[test]
fn manual_history_offset_is_stable_across_width_reflow() {
    let theme = Theme::dark();
    let mut state = TuiState::default();
    let content = std::iter::repeat_n("x".repeat(90), 200)
        .collect::<Vec<_>>()
        .join("\n");
    state.apply_event(SessionEvent::AssistantDelta(AssistantDeltaEvent::new(
        content,
    )));
    state.apply_event(SessionEvent::AssistantDone { message_id: None });

    let (wide_rows, wide_reflowed) =
        cached_transcript_row_count_with_reflow(&mut state, theme, 120);
    assert!(!wide_reflowed);
    state.last_transcript_area.height = 10;
    state.sync_transcript_viewport_rows_with_reflow(wide_rows, wide_reflowed);
    state.scroll_transcript_up(25);

    let (narrow_rows, narrow_reflowed) =
        cached_transcript_row_count_with_reflow(&mut state, theme, 60);
    assert!(narrow_reflowed);
    assert!(narrow_rows > wide_rows);
    state.sync_transcript_viewport_rows_with_reflow(narrow_rows, narrow_reflowed);

    assert_eq!(state.transcript_scroll, 25);
    assert!(!state.auto_scroll);
}

#[test]
fn pending_permission_is_hidden_from_transcript_while_panel_is_active() {
    let mut state = TuiState::default();
    let mut request = PermissionRequestEvent::new("call-perm", "shell__exec", "cargo test all");
    request.arguments = Some("cargo test all".into());
    request.rationale = Some("tests need confirmation".into());
    state.apply_event(SessionEvent::PermissionRequested(request));

    let lines = transcript_lines(&state, Theme::dark(), 60)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>();

    assert!(
        !lines
            .iter()
            .any(|line| line.contains("Permission required")),
        "{lines:?}"
    );
    assert!(
        !lines.iter().any(|line| line.contains("cargo test all")),
        "{lines:?}"
    );
}

#[test]
fn running_subagent_status_follows_language_switch_and_refreshes_cache() {
    let mut state = TuiState::default();
    state.set_language(Some(crate::frontend::tui::i18n::Language::En));
    state.apply_event(SessionEvent::ToolStarted(ToolStartedEvent {
        call_id: "run-localized".into(),
        name: "agent__explore".into(),
        summary: "explorer running".into(),
        arguments: Some(serde_json::json!({"task":"inspect localization"}).to_string()),
    }));

    cached_transcript_row_count(&mut state, Theme::dark(), 100);
    let english = state.transcript_render_cache.entries()[0]
        .document
        .lines
        .iter()
        .flat_map(|line| line.spans.iter())
        .map(|span| span.text.as_str())
        .collect::<String>();
    assert!(english.contains("running"), "{english}");
    assert!(!english.contains("运行中"), "{english}");

    state.set_language(Some(crate::frontend::tui::i18n::Language::ZhCn));
    assert!(state.transcript_render_cache.is_empty());
    cached_transcript_row_count(&mut state, Theme::dark(), 100);
    let chinese = state.transcript_render_cache.entries()[0]
        .document
        .lines
        .iter()
        .flat_map(|line| line.spans.iter())
        .map(|span| span.text.as_str())
        .collect::<String>();
    assert!(chinese.contains("运行中"), "{chinese}");
}

#[test]
fn subagent_parent_transcript_stays_compact_and_keeps_child_details_out() {
    let mut state = TuiState::default();
    state.set_language(Some(crate::frontend::tui::i18n::Language::En));
    state.apply_event(SessionEvent::ToolStarted(ToolStartedEvent {
        call_id: "run-1".into(),
        name: "agent__explore".into(),
        summary: "explorer running · child-sessio".into(),
        arguments: Some(serde_json::json!({"task":"inspect runner flow"}).to_string()),
    }));
    state.apply_event(SessionEvent::ToolFinished(ToolFinishedEvent {
        call_id: "run-1".into(),
        name: "agent__explore".into(),
        summary: "explorer completed · child-sessio".into(),
        outcome: ToolOutcome::Success,
        duration_ms: None,
        output: Some(
            serde_json::json!({
                "ok": true,
                "tool": "agent__explore",
                "data": {
                    "agent_name": "Explorer",
                    "status": "completed",
                    "summary": "inspected runner flow and isolated parent timeline noise",
                    "full_summary": "inspected runner flow and isolated parent timeline noise\nlong child body line should stay in child view",
                    "child_session_id": "child-session-1234567890"
                }
            })
            .to_string(),
        ),
    }));

    let lines = transcript_lines(&state, Theme::dark(), 120)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>();

    let non_empty = lines
        .into_iter()
        .filter(|line| !line.trim().is_empty())
        .collect::<Vec<_>>();
    let agent_lines = non_empty
        .iter()
        .filter(|line| line.contains("Explorer") || line.contains("/child"))
        .collect::<Vec<_>>();

    assert_eq!(agent_lines.len(), 1, "{non_empty:?}");
    assert!(
        agent_lines[0].contains(
            "completed Explorer inspected runner flow and isolated parent timeline noise · /child"
        ),
        "{}",
        agent_lines[0]
    );
    assert!(
        !non_empty
            .iter()
            .any(|line| line.contains("long child body line should stay in child view")),
        "{non_empty:?}"
    );
}

#[test]
fn structured_subagent_tags_render_as_compact_card_at_narrow_width() {
    let mut state = TuiState::default();
    state.apply_event(SessionEvent::AssistantDelta(AssistantDeltaEvent::new(
        "<subagent_report><status>completed</status><summary>Updated transcript rendering</summary><finding>Structured results render as a card</finding><file_read>src/tui/components/transcript.rs</file_read><file_changed>src/tui/components/transcript.rs</file_changed><command_run>cargo test transcript</command_run><validation>focused tests passed</validation><next_step>review the card</next_step></subagent_report>",
    )));
    state.apply_event(SessionEvent::AssistantDone { message_id: None });

    let lines = transcript_lines(&state, Theme::dark(), 24)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>();
    let rendered = lines.join("\n");

    assert!(rendered.contains("Subagent"), "{rendered}");
    assert!(rendered.contains("completed"), "{rendered}");
    assert!(rendered.contains("Updated transcript"), "{rendered}");
    assert!(rendered.contains("read"), "{rendered}");
    assert!(rendered.contains("Findings"), "{rendered}");
    assert!(!rendered.contains("<status>"), "{rendered}");
    assert!(!rendered.contains("<subagent_report>"), "{rendered}");
    assert!(
        lines.iter().all(|line| line.chars().count() <= 24),
        "{lines:?}"
    );
}

#[test]
fn structured_subagent_json_accepts_object_summary_and_findings() {
    let mut state = TuiState::default();
    state.apply_event(SessionEvent::AssistantDelta(AssistantDeltaEvent::new(
        json!({
            "status": "completed",
            "summary": {"conclusion": "Reviewed the child result"},
            "findings": [{"evidence": "The child returned structured evidence"}],
            "files_read": [],
        })
        .to_string(),
    )));
    state.apply_event(SessionEvent::AssistantDone { message_id: None });

    let lines = transcript_lines(&state, Theme::dark(), 32)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>();
    let rendered = lines.join("\n");

    assert!(rendered.contains("Subagent"), "{rendered}");
    assert!(rendered.contains("completed"), "{rendered}");
    assert!(rendered.contains("Reviewed the child"), "{rendered}");
    assert!(rendered.contains("Findings"), "{rendered}");
    assert!(!rendered.contains("\"conclusion\""), "{rendered}");
    assert!(!rendered.contains('{'), "{rendered}");
    assert!(
        lines.iter().all(|line| line.chars().count() <= 32),
        "{lines:?}"
    );
}

#[test]
fn non_structured_assistant_json_uses_markdown_fallback() {
    let mut state = TuiState::default();
    state.apply_event(SessionEvent::AssistantDelta(AssistantDeltaEvent::new(
        r#"{"message":"ordinary JSON"}"#,
    )));
    state.apply_event(SessionEvent::AssistantDone { message_id: None });

    let rendered = transcript_lines(&state, Theme::dark(), 80)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");

    assert!(rendered.contains("message"), "{rendered}");
    assert!(rendered.contains("ordinary JSON"), "{rendered}");
    assert!(!rendered.contains("Subagent"), "{rendered}");
}

#[test]
fn streaming_compaction_renders_rules_only_when_summary_text_arrives() {
    let mut state = TuiState::default();
    state.apply_event(SessionEvent::CompactionStarted);

    let rule = "─".repeat(80);
    let started = transcript_lines(&state, Theme::dark(), 80)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>();
    assert_eq!(started.iter().filter(|line| *line == &rule).count(), 0);
    assert!(!started.iter().any(|line| line.contains('…')));

    state.apply_event(SessionEvent::CompactionPreviewDelta {
        delta: "A transient summary preview".into(),
    });
    let streaming = transcript_lines(&state, Theme::dark(), 80)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>();
    let rule_index = streaming
        .iter()
        .position(|line| line == &rule)
        .expect("opening rule");
    let preview_index = streaming
        .iter()
        .position(|line| line.contains("A transient summary preview"))
        .expect("preview body");
    assert_eq!(streaming.iter().filter(|line| *line == &rule).count(), 1);
    assert!(rule_index < preview_index);
    assert!(!streaming.iter().any(|line| line.contains('…')));

    state.apply_event(SessionEvent::CompactionCommitted {
        summary: Some("A transient summary preview".into()),
    });
    let committed = transcript_lines(&state, Theme::dark(), 80)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>();
    assert_eq!(committed.iter().filter(|line| *line == &rule).count(), 2);
    let last_rule = committed
        .iter()
        .rposition(|line| line == &rule)
        .expect("closing rule");
    let body = committed
        .iter()
        .position(|line| line.contains("A transient summary preview"))
        .expect("committed body");
    assert!(body < last_rule);

    let narrow = transcript_lines(&state, Theme::dark(), 10)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>();
    assert!(narrow.iter().all(|line| line.chars().count() <= 10));
}

#[test]
fn assistant_reasoning_and_tool_trace_share_left_indent() {
    let mut state = TuiState::default();
    state.apply_event(SessionEvent::ReasoningDone(ReasoningDoneEvent::new(
        "r-1",
        "Answering\nThinking body",
    )));
    state.apply_event(SessionEvent::AssistantDelta(AssistantDeltaEvent::new(
        "# Title",
    )));
    state.apply_event(SessionEvent::AssistantDone { message_id: None });
    state.apply_event(SessionEvent::ToolStarted(ToolStartedEvent::new(
        "call-list",
        "fs__list",
        "List src",
    )));

    let lines = transcript_lines(&state, Theme::dark(), 80)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>();
    let reasoning = lines
        .iter()
        .find(|line| line.contains("Thought: Answering"))
        .expect("reasoning line renders");
    let markdown = lines
        .iter()
        .find(|line| line.contains("▌ Title"))
        .expect("assistant markdown line renders");
    let tool = lines
        .iter()
        .find(|line| line.contains("List src"))
        .expect("tool trace line renders");

    for line in [reasoning, markdown, tool] {
        assert!(line.starts_with("  "), "{line:?}");
        assert!(!line.starts_with("   "), "{line:?}");
    }
}

#[test]
fn user_card_bar_is_separated_from_card_background() {
    let mut state = TuiState::default();
    state.apply_event(SessionEvent::UserMessage(UserMessageEvent::new("hello")));

    let backend = TestBackend::new(40, 8);
    let mut terminal = Terminal::new(backend).expect("terminal");
    terminal
        .draw(paint_test(|frame| {
            let area = Rect::new(0, 0, 40, 8);
            render_transcript(frame, &mut state, area, Theme::dark());
        }))
        .expect("draw");

    let buffer = terminal.backend().buffer();
    let bar_cell = &buffer[(0, 2)];
    let card_cell = &buffer[(1, 2)];

    assert_eq!(bar_cell.bg, Theme::dark().root_bg);
    assert_eq!(card_cell.bg, Theme::dark().element_bg);
}

#[test]
fn wireframe_user_card_has_a_continuous_box() {
    let mut state = TuiState::default();
    state.apply_event(SessionEvent::UserMessage(UserMessageEvent::new("hello")));

    let lines = transcript_lines(&state, Theme::wireframe(), 40)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>();

    let top = lines
        .iter()
        .position(|line| line.starts_with('┌') && line.ends_with('┐'))
        .expect("top border");
    let content = lines
        .iter()
        .position(|line| line.contains("hello"))
        .expect("message content");
    let bottom = lines
        .iter()
        .position(|line| line.starts_with('└') && line.ends_with('┘'))
        .expect("bottom border");

    assert_eq!(content - top, 2, "{lines:?}");
    assert_eq!(bottom - content, 2, "{lines:?}");
    assert!(lines[content].starts_with('│') && lines[content].ends_with('│'));
}

#[test]
fn queued_user_message_renders_badge() {
    let mut state = TuiState::default();
    state.apply_event(SessionEvent::UserMessage(UserMessageEvent::queued(
        "follow up",
    )));

    let lines = transcript_lines(&state, Theme::dark(), 40)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>();

    assert!(
        lines.iter().any(|line| line.contains("QUEUED")),
        "{lines:?}"
    );
}

#[test]
fn user_message_renders_inline_image_placeholder_and_original_attachment_row() {
    let mut state = TuiState::default();
    state.apply_event(SessionEvent::UserMessage(
        UserMessageEvent::from_submission(UserMessageSubmission::new(
            "user-with-inline-image",
            UserMessageContent::from_parts(vec![
                crate::projection::user_content::UserMessagePart::Text {
                    text: "[Image 1]".into(),
                },
                crate::projection::user_content::UserMessagePart::Attachment {
                    attachment: test_attachment("img-1", "clipboard"),
                },
                crate::projection::user_content::UserMessagePart::Text {
                    text: " 测试消息".into(),
                },
            ]),
        )),
    ));

    let lines = transcript_lines(&state, Theme::dark(), 60)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>();

    let body_index = lines
        .iter()
        .position(|line| line.contains("[Image 1] 测试消息"))
        .expect("inline image placeholder in message body");
    let attachment_index = lines
        .iter()
        .position(|line| line.contains("ATTACHMENTS"))
        .expect("attachment badge line");

    assert!(body_index < attachment_index, "{lines:?}");
    assert!(
        lines
            .iter()
            .any(|line| line.contains("image 1") && line.contains("clipboard")),
        "{lines:?}"
    );
}

#[test]
fn user_message_renders_selected_skills_beneath_body() {
    let mut state = TuiState::default();
    state.apply_event(SessionEvent::UserMessage(
        UserMessageEvent::from_submission(UserMessageSubmission::new(
            "user-with-skill",
            UserMessageContent::from("use this skill")
                .with_selected_skills(vec!["rust-audit".into()]),
        )),
    ));

    let lines = transcript_lines(&state, Theme::dark(), 60)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>();

    let body_index = lines
        .iter()
        .position(|line| line.contains("use this skill"))
        .expect("message body line");
    let skills_index = lines
        .iter()
        .position(|line| line.contains("SKILLS"))
        .expect("skills badge line");

    assert!(skills_index > body_index, "{lines:?}");
    assert!(
        lines
            .iter()
            .any(|line| line.contains("skill 1") && line.contains("rust-audit")),
        "{lines:?}"
    );
}

fn state_with_mixed_attachments() -> TuiState {
    let mut state = TuiState::default();
    state.apply_event(SessionEvent::UserMessage(
        UserMessageEvent::from_submission(UserMessageSubmission::new(
            "user-with-images",
            UserMessageContent::new(
                "describe this",
                vec![
                    test_attachment("img-1", "clipboard"),
                    UserAttachment::from_bytes("spec.pdf", "application/pdf", b"%PDF-"),
                    test_attachment("img-2", "diagram.png"),
                ],
            ),
        )),
    ));
    state
}

fn draw_thumbnails(
    state: &mut TuiState,
    theme: Theme,
    area: Rect,
    motion: bool,
) -> FrameComposition {
    let mut terminal = Terminal::new(TestBackend::new(area.right(), area.bottom())).unwrap();
    let mut composition = FrameComposition::default();
    terminal
        .draw(|frame| {
            let mut frame = Paint::new(frame, &mut composition);
            super::render_transcript_with_motion(&mut frame, state, area, theme, motion);
        })
        .unwrap();
    composition
}

#[test]
fn thumbnails_follow_image_captions_without_changing_copied_text() {
    use crate::frontend::tui::{
        selection::extract_selected_text,
        state::{SelectionAnchor, TextSelection},
        theme::TranscriptStyle,
    };

    let copy_message = |state: &mut TuiState| {
        let last = state.transcript_render_cache.row_counts[0] - 1;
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
        extract_selected_text(state)
    };
    for (style, column) in [(TranscriptStyle::Classic, 3), (TranscriptStyle::Cards, 2)] {
        let mut state = state_with_mixed_attachments();
        let mut theme = Theme::dark();
        theme.skin.transcript_style = style;
        state.transcript_scrollbar_visible = false;
        let area = Rect::new(4, 2, 80, 40);
        let plain = draw_thumbnails(&mut state, theme, area, false);
        assert!(plain.images.is_empty());
        let rows = state.transcript_render_cache.total_rows.unwrap();
        let copied = copy_message(&mut state);
        assert!(copied.contains("spec.pdf"));

        state.graphics_enabled = true;
        let composition = draw_thumbnails(&mut state, theme, area, false);
        assert!(state.text_selection.is_none());
        let lines = transcript_lines(&state, theme, 80);
        assert_eq!(lines.len(), rows + 20);
        assert_eq!(state.transcript_render_cache.total_rows, Some(lines.len()));
        assert_eq!(composition.images.len(), 2);
        for (image, (id, label)) in composition
            .images
            .iter()
            .zip([("img-1", "clipboard"), ("img-2", "diagram.png")])
        {
            assert_eq!(image.id, id);
            let caption = lines
                .iter()
                .position(|line| line.to_string().contains(label))
                .unwrap();
            assert_eq!(
                image.area,
                Rect::new(area.x + column, area.y + caption as u16 + 1, 44, 10)
            );
            assert_eq!(image.size, (44, 10));
            assert_eq!(image.offset, (0, 0));
        }
        assert_eq!(copy_message(&mut state), copied);

        state.graphics_enabled = false;
        assert!(
            draw_thumbnails(&mut state, theme, area, false)
                .images
                .is_empty()
        );
        assert_eq!(state.transcript_render_cache.total_rows, Some(rows));
    }
}

#[test]
fn thumbnails_clip_to_scrolled_viewport_and_keep_layout_during_panel_motion() {
    let mut state = state_with_mixed_attachments();
    state.graphics_enabled = true;
    state.transcript_scrollbar_visible = true;
    let mut theme = Theme::dark();
    theme.skin.transcript_style = crate::frontend::tui::theme::TranscriptStyle::Classic;
    let area = Rect::new(4, 2, 81, 4);
    draw_thumbnails(&mut state, theme, area, false);
    let rebuilds = state.transcript_render_cache.row_count_rebuilds;
    let caption = transcript_lines(&state, theme, 80)
        .iter()
        .position(|line| line.to_string().contains("clipboard"))
        .unwrap();
    state.scroll_transcript_to_top_row(caption);
    let top = draw_thumbnails(&mut state, theme, area, false);
    assert_eq!(top.images.len(), 1);
    assert_eq!(top.images[0].area, Rect::new(7, 3, 44, 3));
    assert_eq!(top.images[0].offset, (0, 0));
    assert_eq!(top.images[0].size, (44, 10));

    state.scroll_transcript_to_top_row(caption + 9);
    let narrow = Rect::new(4, 2, 26, 4);
    let bottom = draw_thumbnails(&mut state, theme, narrow, true);
    assert_eq!(bottom.images.len(), 1);
    assert_eq!(bottom.images[0].area, Rect::new(7, 2, 22, 2));
    assert_eq!(bottom.images[0].offset, (0, 8));
    assert_eq!(bottom.images[0].size, (44, 10));
    assert_eq!(state.transcript_render_cache.row_count_rebuilds, rebuilds);

    let settled = draw_thumbnails(&mut state, theme, narrow, false);
    assert_eq!(settled.images[0].size, (20, 10));
    assert_eq!(settled.images[0].area, Rect::new(7, 2, 20, 2));
}

#[test]
fn user_message_renders_attachment_placeholders_beneath_body() {
    let state = state_with_mixed_attachments();
    let lines = transcript_lines(&state, Theme::dark(), 60)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>();

    let body_index = lines
        .iter()
        .position(|line| line.contains("describe this"))
        .expect("message body line");
    let attachment_index = lines
        .iter()
        .position(|line| line.contains("ATTACHMENTS"))
        .expect("attachment badge line");
    let queued_index = lines.iter().position(|line| line.contains("QUEUED"));

    assert!(attachment_index > body_index, "{lines:?}");
    assert!(queued_index.is_none(), "{lines:?}");
    assert!(
        lines
            .iter()
            .any(|line| line.contains("image 1") && line.contains("clipboard")),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|line| line.contains("file 1") && line.contains("spec.pdf")),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|line| line.contains("image 2") && line.contains("diagram.png")),
        "{lines:?}"
    );
}

#[test]
fn wireframe_todo_card_has_a_continuous_box() {
    let mut state = TuiState::default();
    state.apply_event(SessionEvent::TodoSnapshot(TodoSnapshotEvent::new(vec![
        TodoItem {
            id: "t1".into(),
            content: "Draw the card boundary".into(),
            status: TodoStatus::InProgress,
        },
    ])));

    let theme = Theme::for_name(ThemeName::Wireframe, 0, None);
    let lines = transcript_lines(&state, theme, 60)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>();

    assert!(
        lines
            .iter()
            .any(|line| line.starts_with('┌') && line.ends_with('┐')),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with('└') && line.ends_with('┘')),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|line| line.contains("# Todos") && line.starts_with('│') && line.ends_with('│')),
        "{lines:?}"
    );
}

#[test]
fn tool_card_then_todo_card_keeps_timeline_separator() {
    let mut state = TuiState::default();
    state.apply_event(SessionEvent::ToolStarted(ToolStartedEvent {
        call_id: "call-shell".into(),
        name: "shell__exec".into(),
        summary: "run".into(),
        arguments: Some(json!({"command": "cargo test"}).to_string()),
    }));
    state.apply_event(SessionEvent::ToolFinished(ToolFinishedEvent {
        call_id: "call-shell".into(),
        name: "shell__exec".into(),
        summary: "exit 0 · stdout 3 lines".into(),
        outcome: ToolOutcome::Success,
        duration_ms: None,
        output: Some(
            json!({
                "ok": true,
                "tool": "shell__exec",
                "data": {
                    "status": 0,
                    "success": true,
                    "stdout": "line1\nline2\nline3\n",
                    "stdout_truncated": false,
                    "stderr": "",
                    "stderr_truncated": false
                }
            })
            .to_string(),
        ),
    }));
    state.apply_event(SessionEvent::TodoSnapshot(TodoSnapshotEvent::new(vec![
        TodoItem {
            id: "t1".into(),
            content: "Do something".into(),
            status: TodoStatus::InProgress,
        },
    ])));

    let lines = transcript_lines(&state, Theme::dark(), 80)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>();

    let shell_end = lines
        .iter()
        .position(|line| line.contains("line3"))
        .expect("shell output line");
    let todo_title = lines
        .iter()
        .position(|line| line.contains("# Todos"))
        .expect("todo card title");
    let between = &lines[shell_end + 1..todo_title];
    assert!(
        between.iter().any(|line| line.is_empty()),
        "expected a blank timeline separator between tool output and todo card: {lines:?}"
    );
}

#[test]
fn streaming_assistant_tail_is_faded() {
    let theme = Theme::dark();
    let now = std::time::Instant::now();
    let item = TimelineItem::Assistant(MessageView {
        id: None,
        submission_id: None,
        role: MessageRole::Assistant,
        text: "hello world".into(),
        attachments: Vec::new(),
        selected_skills: Vec::new(),
        streaming: true,
        queued: false,
        result_text: None,
        reveal_tail: std::collections::VecDeque::from([(now, 5u32)]),
    });

    let document = render_timeline_item_document(
        &item,
        theme,
        40,
        0,
        false,
        false,
        None,
        crate::frontend::command::ThoughtsDisplayMode::Full,
        false,
        crate::frontend::command::ToolsDisplayMode::Detailed,
        None,
        None,
        now,
        theme.canvas(),
        &crate::frontend::tui::i18n::Translator::new(crate::frontend::tui::i18n::Language::En),
        None,
    );

    assert!(document.validate());
    let text: String = document.lines[0]
        .spans
        .iter()
        .map(|span| span.text.as_str())
        .collect();
    assert_eq!(text, "  hello world");
    assert_eq!(document.lines[0].spans[1].style.fg, Some(theme.text));
    let trailing = document.lines[0].spans.last().expect("trailing span");
    assert_eq!(trailing.text, "d");
    assert_ne!(trailing.style.fg, Some(theme.text));
}

#[test]
fn reasoning_full_mode_preserves_long_first_line_and_identifiers() {
    let start = std::time::Instant::now();
    let long_first_line = "Checking config__validate, fs__read, shell__exec, and __init__ across the workspace before replying with the final verification summary TAIL_SENTINEL_99.";
    let mut state = TuiState::default();
    state.set_thoughts_display(crate::frontend::command::ThoughtsDisplayMode::Full);
    state.apply_event(SessionEvent::ReasoningDelta(ReasoningDeltaEvent::at(
        "reasoning-long",
        long_first_line,
        start,
    )));
    state.apply_event(SessionEvent::ReasoningDone(ReasoningDoneEvent::at(
        "reasoning-long",
        long_first_line,
        start + std::time::Duration::from_secs(2),
    )));

    let lines = transcript_lines(&state, Theme::dark(), 60)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>();
    let joined_body: String = lines
        .iter()
        .skip_while(|line| line.trim().is_empty() || line.contains("Thought ·"))
        .map(|line| line.strip_prefix("  ").unwrap_or(line.as_str()))
        .collect();
    for needle in [
        "config__validate",
        "fs__read",
        "shell__exec",
        "__init__",
        "TAIL_SENTINEL_99",
    ] {
        assert!(
            joined_body.contains(needle),
            "missing {needle} in:\n{}\njoined: {joined_body}",
            lines.join("\n")
        );
    }

    state.set_thoughts_display(crate::frontend::command::ThoughtsDisplayMode::Titles);
    let titles = transcript_lines(&state, Theme::dark(), 120)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(titles.contains("config__validate"), "{titles}");
    assert!(
        titles.contains('…'),
        "expected bounded preview in Titles mode:\n{titles}"
    );
    assert!(
        !titles.contains("TAIL_SENTINEL_99"),
        "Titles mode should summarize untitled long paragraphs:\n{titles}"
    );
}

#[test]
fn reasoning_heading_parsing_handles_explicit_markdown_and_boundaries() {
    let start = std::time::Instant::now();

    // Explicit ATX and standalone paired bold headings keep double underscores and backticks.
    let mut state = TuiState::default();
    state.set_thoughts_display(crate::frontend::command::ThoughtsDisplayMode::Full);
    let md_thought = "## Inspect `fs__read` output\n\n#include <stdio.h>\nCall config__validate().";
    state.apply_event(SessionEvent::ReasoningDone(ReasoningDoneEvent::at(
        "reasoning-md",
        md_thought,
        start,
    )));
    let rendered = transcript_lines(&state, Theme::dark(), 100)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        rendered.contains("Thought: Inspect `fs__read` output"),
        "{rendered}"
    );
    assert!(rendered.contains("#include <stdio.h>"), "{rendered}");
    assert!(rendered.contains("config__validate()"), "{rendered}");

    // Leading `#include` and multi-span bold on line 1 are not stripped as headings.
    let mut code_state = TuiState::default();
    code_state.set_thoughts_display(crate::frontend::command::ThoughtsDisplayMode::Full);
    code_state.apply_event(SessionEvent::ReasoningDone(ReasoningDoneEvent::at(
        "reasoning-code",
        "#include <stdio.h>\nint main() { return 0; }",
        start,
    )));
    let code_rendered = transcript_lines(&code_state, Theme::dark(), 100)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        code_rendered.contains("Thought: #include <stdio.h>"),
        "{code_rendered}"
    );

    let mut bold_state = TuiState::default();
    bold_state.set_thoughts_display(crate::frontend::command::ThoughtsDisplayMode::Full);
    bold_state.apply_event(SessionEvent::ReasoningDone(ReasoningDoneEvent::at(
        "reasoning-bold-single",
        "**Review `config__validate`**\nDetail line",
        start,
    )));
    let bold_rendered = transcript_lines(&bold_state, Theme::dark(), 100)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        bold_rendered.contains("Thought: Review `config__validate`"),
        "{bold_rendered}"
    );

    let mut multi_bold_state = TuiState::default();
    multi_bold_state.set_thoughts_display(crate::frontend::command::ThoughtsDisplayMode::Full);
    multi_bold_state.apply_event(SessionEvent::ReasoningDone(ReasoningDoneEvent::at(
        "reasoning-bold-multi",
        "**First** and **Second**\nDetail line",
        start,
    )));
    let multi_bold_rendered = transcript_lines(&multi_bold_state, Theme::dark(), 100)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        multi_bold_rendered.contains("Thought: **First** and **Second**"),
        "{multi_bold_rendered}"
    );

    // 80 vs 81 display-column boundary (ASCII and CJK).
    let exact_80 = "a".repeat(80);
    let over_80 = format!("    {}", "b".repeat(81));
    let exact_cjk_80 = "测".repeat(40);
    let over_cjk_80 = "测".repeat(41);

    for (text, expect_inline_title) in [
        (exact_80.as_str(), true),
        (over_80.as_str(), false),
        (exact_cjk_80.as_str(), true),
        (over_cjk_80.as_str(), false),
    ] {
        let mut boundary_state = TuiState::default();
        boundary_state.set_thoughts_display(crate::frontend::command::ThoughtsDisplayMode::Full);
        boundary_state.apply_event(SessionEvent::ReasoningDone(ReasoningDoneEvent::at(
            "reasoning-boundary",
            text,
            start,
        )));
        let out = transcript_lines(&boundary_state, Theme::dark(), 120)
            .into_iter()
            .map(|line| line.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(
            out.contains("Thought: "),
            expect_inline_title,
            "text width={}:\n{out}",
            display_width(text.trim())
        );
        assert!(out.contains(text.trim()), "lost text:\n{out}");
    }

    // Empty streaming reasoning renders status without duplicated "Thought: Thought".
    let mut empty_state = TuiState::default();
    empty_state.set_thoughts_display(crate::frontend::command::ThoughtsDisplayMode::Titles);
    empty_state.apply_event(SessionEvent::ReasoningDelta(ReasoningDeltaEvent::at(
        "reasoning-empty",
        "   ",
        start,
    )));
    let empty_out = transcript_lines(&empty_state, Theme::dark(), 80)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!empty_out.contains("Thought: Thought"), "{empty_out}");
    assert!(!empty_out.contains("Thought: Thinking"), "{empty_out}");
}

#[test]
fn reasoning_selection_copies_full_text_with_cjk_and_double_underscores() {
    use crate::frontend::tui::{
        selection::extract_selected_text,
        state::{SelectionAnchor, TextSelection},
    };

    let start = std::time::Instant::now();
    let raw = "    检查 config__validate 与 fs__read 在超长单行思考段落中的完整渲染和剪贴板复制结果——确保第 80 列之后的内容以及末尾标记 COPY_END_OK 完整保留。\r\n#include <stdio.h>\r\n    let value = __init__();";
    let mut state = TuiState::default();
    state.set_thoughts_display(crate::frontend::command::ThoughtsDisplayMode::Full);
    state.apply_event(SessionEvent::ReasoningDone(ReasoningDoneEvent::at(
        "reasoning-copy",
        raw,
        start,
    )));

    let theme = Theme::dark();
    cached_transcript_row_count(&mut state, theme, 48);
    let entry = &state.transcript_render_cache.entries()[0];
    assert!(entry.document.validate());
    let last_line = entry.document.lines.len().saturating_sub(1);
    state.text_selection = Some(TextSelection {
        start: SelectionAnchor {
            item_index: 0,
            rendered_line_offset: 0,
            char_offset: 0,
        },
        end: SelectionAnchor {
            item_index: 0,
            rendered_line_offset: last_line,
            char_offset: usize::MAX,
        },
    });

    let copied = extract_selected_text(&state);
    assert_eq!(
        copied,
        "    检查 config__validate 与 fs__read 在超长单行思考段落中的完整渲染和剪贴板复制结果——确保第 80 列之后的内容以及末尾标记 COPY_END_OK 完整保留。\n#include <stdio.h>\n    let value = __init__();"
    );
}

fn draw_transcript_for_test(state: &mut TuiState, theme: Theme, width: u16, height: u16) -> String {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("test terminal");
    let area = Rect::new(0, 0, width, height);
    terminal
        .draw(paint_test(|frame| {
            render_transcript(frame, state, area, theme)
        }))
        .expect("draw transcript");
    let buffer = terminal.backend().buffer();
    let mut rows = Vec::with_capacity(usize::from(height));
    for y in 0..height {
        let mut line = String::new();
        let mut x = 0u16;
        while x < width {
            let sym = buffer[(x, y)].symbol();
            line.push_str(sym);
            x = x.saturating_add(display_width(sym).max(1) as u16);
        }
        rows.push(line.trim_end().to_string());
    }
    rows.join("\n")
}

#[test]
fn reasoning_click_toggles_collapse_and_reexpand_via_rendered_coordinates() {
    use crate::frontend::command::ThoughtsDisplayMode::{Compact, Full, Result, Scroll, Titles};
    use crate::frontend::tui::state::TranscriptClickTarget;

    let start = std::time::Instant::now();
    let theme = Theme::dark();
    let mut state = TuiState::default();
    state.set_thoughts_display(Full);
    state.apply_event(SessionEvent::ReasoningDone(ReasoningDoneEvent::at(
        "r-1",
        "Check cache\nfirst detail line\nsecond detail line",
        start,
    )));
    let uid = match &state.active_timeline().items()[0] {
        TimelineItem::Reasoning(reasoning) => reasoning.uid,
        other => panic!("expected reasoning item, got {other:?}"),
    };

    // Full mode: expanded -> click body (no-op) -> click header -> collapsed -> click header -> expanded.
    let expanded = draw_transcript_for_test(&mut state, theme, 80, 12);
    assert!(expanded.contains("▾ Thought: Check cache"), "{expanded}");
    assert!(expanded.contains("first detail line"), "{expanded}");

    let header_row = state.transcript_render_cache.row_starts()[0] as u16;
    assert_eq!(state.transcript_click_target(4, header_row + 1), None);
    assert_eq!(
        state.transcript_click_target(4, header_row),
        Some(TranscriptClickTarget::ReasoningCard(uid))
    );

    state.toggle_reasoning_display(uid);
    let collapsed = draw_transcript_for_test(&mut state, theme, 80, 12);
    assert!(collapsed.contains("▸ Thought: Check cache"), "{collapsed}");
    assert!(collapsed.contains("(+2 lines)"), "{collapsed}");
    assert!(!collapsed.contains("first detail line"), "{collapsed}");

    let collapsed_row = state.transcript_render_cache.row_starts()[0] as u16;
    assert_eq!(
        state.transcript_click_target(4, collapsed_row),
        Some(TranscriptClickTarget::ReasoningCard(uid))
    );
    state.toggle_reasoning_display(uid);
    let reexpanded = draw_transcript_for_test(&mut state, theme, 80, 12);
    assert!(
        reexpanded.contains("▾ Thought: Check cache"),
        "{reexpanded}"
    );
    assert!(reexpanded.contains("second detail line"), "{reexpanded}");

    // Titles mode: collapsed -> click header -> expanded -> click header -> collapsed.
    state.set_thoughts_display(Titles);
    let titles_default = draw_transcript_for_test(&mut state, theme, 80, 12);
    assert!(
        titles_default.contains("▸ Thought: Check cache"),
        "{titles_default}"
    );
    assert!(
        !titles_default.contains("first detail line"),
        "{titles_default}"
    );

    let titles_row = state.transcript_render_cache.row_starts()[0] as u16;
    assert_eq!(
        state.transcript_click_target(4, titles_row),
        Some(TranscriptClickTarget::ReasoningCard(uid))
    );
    state.toggle_reasoning_display(uid);
    let titles_expanded = draw_transcript_for_test(&mut state, theme, 80, 12);
    assert!(
        titles_expanded.contains("▾ Thought: Check cache"),
        "{titles_expanded}"
    );
    assert!(
        titles_expanded.contains("first detail line"),
        "{titles_expanded}"
    );

    let titles_expanded_row = state.transcript_render_cache.row_starts()[0] as u16;
    assert_eq!(
        state.transcript_click_target(4, titles_expanded_row),
        Some(TranscriptClickTarget::ReasoningCard(uid))
    );
    state.toggle_reasoning_display(uid);
    let titles_restored = draw_transcript_for_test(&mut state, theme, 80, 12);
    assert!(
        titles_restored.contains("▸ Thought: Check cache"),
        "{titles_restored}"
    );
    assert!(
        !titles_restored.contains("first detail line"),
        "{titles_restored}"
    );

    // Scroll mode: <=3 body lines is NOT toggleable; >3 body lines IS toggleable.
    state.set_thoughts_display(Scroll);
    let scroll_short = draw_transcript_for_test(&mut state, theme, 80, 12);
    assert!(
        !scroll_short.contains("▸ Thought: Check cache"),
        "{scroll_short}"
    );
    let scroll_short_row = state.transcript_render_cache.row_starts()[0] as u16;
    assert_eq!(state.transcript_click_target(4, scroll_short_row), None);

    let mut scroll_state = TuiState::default();
    scroll_state.set_thoughts_display(Scroll);
    scroll_state.apply_event(SessionEvent::ReasoningDone(ReasoningDoneEvent::at(
        "r-scroll",
        "Scroll title\nline 1\nline 2\nline 3\nline 4\nline 5",
        start,
    )));
    let scroll_uid = match &scroll_state.active_timeline().items()[0] {
        TimelineItem::Reasoning(reasoning) => reasoning.uid,
        other => panic!("expected reasoning item, got {other:?}"),
    };
    let scroll_default = draw_transcript_for_test(&mut scroll_state, theme, 80, 12);
    assert!(
        scroll_default.contains("▸ Thought: Scroll title"),
        "{scroll_default}"
    );
    assert!(!scroll_default.contains("line 1"), "{scroll_default}");
    assert!(scroll_default.contains("line 5"), "{scroll_default}");

    let scroll_row = scroll_state.transcript_render_cache.row_starts()[0] as u16;
    assert_eq!(
        scroll_state.transcript_click_target(4, scroll_row),
        Some(TranscriptClickTarget::ReasoningCard(scroll_uid))
    );
    scroll_state.toggle_reasoning_display(scroll_uid);
    let scroll_expanded = draw_transcript_for_test(&mut scroll_state, theme, 80, 12);
    assert!(
        scroll_expanded.contains("▾ Thought: Scroll title"),
        "{scroll_expanded}"
    );
    assert!(scroll_expanded.contains("line 1"), "{scroll_expanded}");
    assert!(scroll_expanded.contains("line 5"), "{scroll_expanded}");

    // Compact and Result modes ignore clicks and toggles.
    for mode in [Compact, Result] {
        state.set_thoughts_display(mode);
        let _ = draw_transcript_for_test(&mut state, theme, 80, 12);
        let row = state
            .transcript_render_cache
            .row_starts()
            .first()
            .copied()
            .unwrap_or(0) as u16;
        assert_eq!(state.transcript_click_target(4, row), None);
        state.toggle_reasoning_display(uid);
        assert!(state.reasoning_display_overrides.is_empty());
    }
}

#[test]
fn reasoning_narrow_width_and_streaming_collapse_stay_within_bounds() {
    use crate::frontend::command::ThoughtsDisplayMode::Full;

    let start = std::time::Instant::now();
    let theme = Theme::dark();

    // Collapsed streaming thought keeps "Thinking" and never overflows narrow widths.
    let mut streaming = TuiState::default();
    streaming.set_thoughts_display(Full);
    streaming.apply_event(SessionEvent::ReasoningDelta(ReasoningDeltaEvent::at(
        "r-stream",
        "分析中文超长标题与 config__validate\nbody line one\nbody line two",
        start,
    )));
    let uid = match &streaming.active_timeline().items()[0] {
        TimelineItem::Reasoning(reasoning) => reasoning.uid,
        other => panic!("expected reasoning item, got {other:?}"),
    };
    streaming.toggle_reasoning_display(uid);

    for width in [12usize, 18, 24, 36, 60] {
        let lines = transcript_lines(&streaming, theme, width);
        assert!(
            lines
                .iter()
                .all(|line| display_width(&line.to_string()) <= width),
            "width {width} overflowed: {lines:?}"
        );
    }
    let wide = transcript_lines(&streaming, theme, 60)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(wide.contains("▸ Thinking:"), "{wide}");
    assert!(wide.contains("(+2 lines)"), "{wide}");

    // Title-only thought wrapped onto multiple rows at narrow width is NOT toggleable.
    let mut title_only = TuiState::default();
    title_only.set_thoughts_display(Full);
    title_only.apply_event(SessionEvent::ReasoningDone(ReasoningDoneEvent::at(
        "r-title-only",
        "Inspecting workspace cache layout",
        start,
    )));
    let narrow = draw_transcript_for_test(&mut title_only, theme, 18, 8);
    assert!(!narrow.contains('▾'), "{narrow}");
    let row = title_only.transcript_render_cache.row_starts()[0] as u16;
    assert_eq!(title_only.transcript_click_target(4, row), None);

    // Empty streaming thought is NOT toggleable.
    let mut empty = TuiState::default();
    empty.set_thoughts_display(Full);
    empty.apply_event(SessionEvent::ReasoningDelta(ReasoningDeltaEvent::at(
        "r-empty", "", start,
    )));
    let _ = draw_transcript_for_test(&mut empty, theme, 40, 6);
    let empty_row = empty.transcript_render_cache.row_starts()[0] as u16;
    assert_eq!(empty.transcript_click_target(4, empty_row), None);
}

#[test]
fn reasoning_reused_provider_item_ids_and_session_replace_lifecycle() {
    use crate::frontend::command::ThoughtsDisplayMode::Full;

    let start = std::time::Instant::now() - std::time::Duration::from_secs(5);
    let theme = Theme::dark();
    let mut state = TuiState::default();
    state.set_thoughts_display(Full);
    state.apply_event(SessionEvent::ReasoningDelta(ReasoningDeltaEvent::at(
        "rs_same",
        "First block\nfirst body",
        start,
    )));
    state.apply_event(SessionEvent::ReasoningDone(ReasoningDoneEvent::at(
        "rs_same",
        "First block\nfirst body",
        start + std::time::Duration::from_secs(2),
    )));
    state.apply_event(SessionEvent::ReasoningDelta(ReasoningDeltaEvent::at(
        "rs_same",
        "Second block\nsecond body",
        start + std::time::Duration::from_secs(3),
    )));
    state.apply_event(SessionEvent::ReasoningDone(ReasoningDoneEvent::at(
        "rs_same",
        "Second block\nsecond body",
        start + std::time::Duration::from_secs(4),
    )));

    let uid_first = match &state.active_timeline().items()[0] {
        TimelineItem::Reasoning(reasoning) => reasoning.uid,
        other => panic!("expected first reasoning item, got {other:?}"),
    };
    let uid_second = match &state.active_timeline().items()[1] {
        TimelineItem::Reasoning(reasoning) => reasoning.uid,
        other => panic!("expected second reasoning item, got {other:?}"),
    };
    assert_ne!(uid_first, uid_second);

    state.toggle_reasoning_display(uid_first);
    let rendered = transcript_lines(&state, theme, 80)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        rendered.contains("▸ Thought: First block · 2s (+1 line)"),
        "{rendered}"
    );
    assert!(!rendered.contains("first body"), "{rendered}");
    assert!(
        rendered.contains("▾ Thought: Second block · 1s"),
        "{rendered}"
    );
    assert!(rendered.contains("second body"), "{rendered}");

    // Session replacement clears stale overrides.
    state.replace_session_timeline(Vec::new());
    assert!(state.reasoning_display_overrides.is_empty());
}

#[test]
fn reasoning_toggle_preserves_scroll_anchor_when_reading_history() {
    use crate::frontend::command::ThoughtsDisplayMode::Titles;
    use crate::frontend::tui::state::TranscriptClickTarget;

    let start = std::time::Instant::now();
    let theme = Theme::dark();
    let mut state = TuiState::default();
    state.set_thoughts_display(Titles);

    for index in 0..8 {
        state
            .timeline
            .push_restored_message(MessageRole::User, format!("before message {index}"));
    }
    let body = (1..=25)
        .map(|line| format!("detail line {line}"))
        .collect::<Vec<_>>()
        .join("\n");
    state.apply_event(SessionEvent::ReasoningDone(ReasoningDoneEvent::at(
        "r-tall",
        format!("Anchored thought\n{body}"),
        start,
    )));
    let reasoning_item_index = state.active_timeline().items().len() - 1;
    let uid = match &state.active_timeline().items()[reasoning_item_index] {
        TimelineItem::Reasoning(reasoning) => reasoning.uid,
        other => panic!("expected reasoning item, got {other:?}"),
    };
    for index in 0..8 {
        state
            .timeline
            .push_restored_message(MessageRole::Assistant, format!("after message {index}"));
    }

    // Initial render at bottom, then scroll up so the reasoning header sits at screen row 3.
    let _ = draw_transcript_for_test(&mut state, theme, 80, 12);
    let header_abs_row = state.transcript_render_cache.row_starts()[reasoning_item_index];
    let target_top = header_abs_row.saturating_sub(3);
    state.scroll_transcript_to_top_row(target_top);
    let before = draw_transcript_for_test(&mut state, theme, 80, 12);
    assert!(!state.auto_scroll);
    assert_eq!(state.last_transcript_scroll_top, target_top);
    let screen_row = (header_abs_row - state.last_transcript_scroll_top) as u16;
    assert_eq!(screen_row, 3);
    assert!(before.contains("▸ Thought: Anchored thought"), "{before}");

    // Expand via clicked header coordinates: scroll top must remain anchored.
    assert_eq!(
        state.transcript_click_target(4, screen_row),
        Some(TranscriptClickTarget::ReasoningCard(uid))
    );
    state.toggle_reasoning_display(uid);
    let expanded = draw_transcript_for_test(&mut state, theme, 80, 12);
    assert_eq!(state.last_transcript_scroll_top, target_top);
    assert!(
        expanded.contains("▾ Thought: Anchored thought"),
        "{expanded}"
    );
    assert!(expanded.contains("detail line 1"), "{expanded}");

    // Collapse again from the exact same screen row: scroll top stays anchored.
    assert_eq!(
        state.transcript_click_target(4, screen_row),
        Some(TranscriptClickTarget::ReasoningCard(uid))
    );
    state.toggle_reasoning_display(uid);
    let collapsed_back = draw_transcript_for_test(&mut state, theme, 80, 12);
    assert_eq!(state.last_transcript_scroll_top, target_top);
    assert!(
        collapsed_back.contains("▸ Thought: Anchored thought"),
        "{collapsed_back}"
    );
    assert!(
        !collapsed_back.contains("detail line 1"),
        "{collapsed_back}"
    );
}

#[test]
fn rounded_frame_style_uses_rounded_corners_on_user_and_tool_cards() {
    let mut state = TuiState::default();
    state
        .timeline
        .push_restored_message(MessageRole::User, "hello rounded".into());
    state.apply_event(SessionEvent::ToolStarted(ToolStartedEvent::new(
        "call-1",
        "shell__exec",
        "cargo test",
    )));
    let mut finished =
        ToolFinishedEvent::new("call-1", "shell__exec", "cargo test", ToolOutcome::Failure);
    finished.output = Some("line 1\nline 2".into());
    state.apply_event(SessionEvent::ToolFinished(finished));

    let mut rounded = Theme::wireframe();
    rounded.skin.frame_style = crate::frontend::tui::theme::FrameStyle::Rounded;

    let square_out = transcript_lines(&state, Theme::wireframe(), 60)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        square_out.contains('┌') && square_out.contains('└'),
        "{square_out}"
    );
    assert!(
        !square_out.contains('╭') && !square_out.contains('╰'),
        "{square_out}"
    );

    let rounded_out = transcript_lines(&state, rounded, 60)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        rounded_out.contains('╭')
            && rounded_out.contains('╮')
            && rounded_out.contains('╰')
            && rounded_out.contains('╯'),
        "{rounded_out}"
    );
    assert!(
        !rounded_out.contains('┌') && !rounded_out.contains('└'),
        "{rounded_out}"
    );
}

#[test]
fn transcript_cards_render_adaptive_user_bubble_and_assistant_model_card() {
    use crate::frontend::tui::theme::{FrameStyle, TranscriptStyle};

    let mut state = TuiState::default();
    state.set_model("anthropic/claude-sonnet-4", "claude-sonnet-4");
    let mut content = UserMessageContent::new("hi", Vec::new());
    content.selected_skills = vec!["rust-review".into()];
    state.apply_event(SessionEvent::UserMessage(
        UserMessageEvent::from_submission(UserMessageSubmission::new("u-1", content)),
    ));
    state
        .timeline
        .push_restored_message(MessageRole::User, "word ".repeat(30));
    state.apply_event(SessionEvent::AssistantDelta(AssistantDeltaEvent::new(
        "Streaming assistant answer with enough text to wrap inside the card frame cleanly.",
    )));

    let mut rounded_cards = Theme::light();
    rounded_cards.skin.frame_style = FrameStyle::Rounded;
    rounded_cards.skin.transcript_style = TranscriptStyle::Cards;

    let lines = transcript_lines(&state, rounded_cards, 80);
    let rendered = lines
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(rendered.contains("╭─ ❯ You "), "{rendered}");
    assert!(rendered.contains("╭─ ✦ claude-sonnet-4 "), "{rendered}");

    // Short user bubble shrinks to content rather than spanning the full 80-col viewport.
    let short_top = lines
        .iter()
        .find(|line| line.to_string().contains("╭─ ❯ You "))
        .expect("short user bubble top");
    assert!(
        display_width(&short_top.to_string()) < 40,
        "short bubble should stay compact: {}",
        short_top
    );

    // Skills inside a card bubble paint with root_bg rather than element_bg on light themes.
    let skill_line = lines
        .iter()
        .find(|line| line.to_string().contains("skill 1"))
        .expect("skill line");
    assert!(
        skill_line
            .spans
            .iter()
            .all(|span| span.style.bg == Some(rounded_cards.root_bg)),
        "expected root_bg on light card skill line: {:?}",
        skill_line.spans
    );

    // Long user bubble caps at 80% viewport width (64 cols at width 80).
    let bubble_tops: Vec<_> = lines
        .iter()
        .filter(|line| line.to_string().contains("╭─ ❯ You "))
        .collect();
    assert_eq!(bubble_tops.len(), 2);
    assert_eq!(display_width(&bubble_tops[1].to_string()), 64);

    // Streaming assistant card uses inner markdown width so every row stays within 80 cols.
    let _ = cached_transcript_row_count(&mut state, rounded_cards, 80);
    let user_doc = &state.transcript_render_cache.entries()[0].document;
    for line in &user_doc.lines {
        for span in &line.spans {
            if span.source.is_some() {
                assert!(
                    !span.text.contains('╭')
                        && !span.text.contains('│')
                        && !span.text.contains('╰'),
                    "card chrome must stay decoration-only: {:?}",
                    span.text
                );
            }
        }
    }
    let assistant_doc = &state.transcript_render_cache.entries()[2].document;
    for line in &assistant_doc.lines {
        let row_width: usize = line
            .spans
            .iter()
            .map(|span| display_width(&span.text))
            .sum();
        assert_eq!(row_width, 80, "assistant card row width mismatch");
    }

    // FrameStyle::Square switches card corners to square while keeping embedded labels.
    let mut square_cards = Theme::dark();
    square_cards.skin.frame_style = FrameStyle::Square;
    square_cards.skin.transcript_style = TranscriptStyle::Cards;
    let square_out = transcript_lines(&state, square_cards, 80)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(square_out.contains("┌─ ❯ You "), "{square_out}");
    assert!(square_out.contains("┌─ ✦ claude-sonnet-4 "), "{square_out}");
    assert!(!square_out.contains('╭'), "{square_out}");

    // Pending default model falls back to "Assistant".
    let mut default_model_state = TuiState::default();
    default_model_state
        .timeline
        .push_restored_message(MessageRole::Assistant, "ready".into());
    let fallback_out = transcript_lines(&default_model_state, rounded_cards, 60)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(fallback_out.contains("╭─ ✦ Assistant "), "{fallback_out}");
}

#[test]
fn transcript_cards_render_italic_reasoning_cards_and_preserve_toggle() {
    use crate::frontend::command::ThoughtsDisplayMode;
    use crate::frontend::tui::theme::{FrameStyle, SeparatorStyle, TranscriptStyle};
    use ratatui::style::Modifier;

    let mut state = TuiState::default();
    state.set_thoughts_display(ThoughtsDisplayMode::Full);
    let start = std::time::Instant::now() - std::time::Duration::from_secs(2);
    state.apply_event(SessionEvent::ReasoningDelta(ReasoningDeltaEvent::at(
        "r-1",
        "Check cache\n\nline 1\nline 2\nline 3\nline 4",
        start,
    )));
    state.apply_event(SessionEvent::ReasoningDone(ReasoningDoneEvent::at(
        "r-1",
        "Check cache\n\nline 1\nline 2\nline 3\nline 4",
        start + std::time::Duration::from_secs(2),
    )));
    let uid = match &state.timeline.items()[0] {
        TimelineItem::Reasoning(reasoning) => reasoning.uid,
        other => panic!("expected reasoning item, got {other:?}"),
    };

    let mut cards_space = Theme::glass();
    cards_space.skin.frame_style = FrameStyle::Rounded;
    cards_space.skin.transcript_style = TranscriptStyle::Cards;
    cards_space.skin.separator_style = SeparatorStyle::Space;

    let expanded_lines = transcript_lines(&state, cards_space, 70);
    let expanded_text = expanded_lines
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        expanded_text.contains("╭─ ▾ Thought  2s  Check cache "),
        "{expanded_text}"
    );
    let body_line = expanded_lines
        .iter()
        .find(|line| line.to_string().contains("line 1"))
        .expect("reasoning body line");
    assert!(
        body_line.spans.iter().any(|span| {
            span.content.contains("line 1") && span.style.add_modifier.contains(Modifier::ITALIC)
        }),
        "expected italic reasoning body: {:?}",
        body_line.spans
    );

    // SeparatorStyle::Dot composes with card thought headers.
    let mut cards_dot = cards_space;
    cards_dot.skin.separator_style = SeparatorStyle::Dot;
    let dot_text = transcript_lines(&state, cards_dot, 70)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        dot_text.contains("╭─ ▾ Thought · 2s · Check cache "),
        "{dot_text}"
    );

    // Toggling collapses the card to a single toggleable summary line and expands back.
    let _ = draw_transcript_for_test(&mut state, cards_space, 70, 12);
    assert!(state.transcript_render_cache.is_reasoning_toggleable(0));
    state.toggle_reasoning_display(uid);
    let collapsed = draw_transcript_for_test(&mut state, cards_space, 70, 12);
    assert!(
        collapsed.contains("▸ Thought  2s  Check cache (+4 lines)"),
        "{collapsed}"
    );
    assert!(!collapsed.contains("line 1"), "{collapsed}");
    assert!(state.transcript_render_cache.is_reasoning_toggleable(0));
    state.toggle_reasoning_display(uid);
    let reexpanded = draw_transcript_for_test(&mut state, cards_space, 70, 12);
    assert!(reexpanded.contains("line 1"), "{reexpanded}");

    // Scroll mode keeps the last 3 lines and marks overflow toggleable.
    state.set_thoughts_display(ThoughtsDisplayMode::Scroll);
    let scrolled = draw_transcript_for_test(&mut state, cards_space, 70, 12);
    assert!(
        scrolled.contains("╭─ ▸ Thought  2s  Check cache "),
        "{scrolled}"
    );
    assert!(!scrolled.contains("line 1"), "{scrolled}");
    assert!(scrolled.contains("line 4"), "{scrolled}");
    assert!(state.transcript_render_cache.is_reasoning_toggleable(0));
}

#[test]
fn restored_model_errors_follow_the_language_and_keep_the_provider_diagnostic() {
    use crate::frontend::tui::i18n::Language;
    use crate::model::{FailureKind, FailurePhase, ModelFailure};
    let failure = ModelFailure::new(FailurePhase::Transport, FailureKind::RateLimited)
        .with_status(429)
        .with_code("insufficient_quota");
    let event = TranscriptEvent::Error {
        message: "provider diagnostic".into(),
        model_failure: Some(failure.summary()),
    };
    let saved = serde_json::to_string(&event).unwrap();
    let mut state = TuiState::default();
    state.replace_session_timeline_from_records(&[
        record(
            1,
            serde_json::from_str(r#"{"kind":"error","message":"older error"}"#).unwrap(),
        ),
        record(2, serde_json::from_str(&saved).unwrap()),
    ]);
    for (language, expected) in [
        (Language::ZhCn, "可用额度不足"),
        (Language::En, "insufficient quota"),
    ] {
        state.set_language(Some(language));
        let text = draw_transcript_for_test(&mut state, Theme::glass(), 96, 24);
        for value in [expected, "HTTP 429", "provider diagnostic", "older error"] {
            assert!(text.contains(value), "{text}");
        }
    }
}

#[test]
fn transcript_cards_render_error_shell_compaction_and_degrade_at_narrow_width() {
    use crate::frontend::tui::theme::{FrameStyle, TranscriptStyle};

    let mut state = TuiState::default();
    state.set_language(Some(crate::frontend::tui::i18n::Language::En));
    let mut err = ErrorEvent::new("request failed");
    err.details = Some("timeout after 30s".into());
    state.apply_event(SessionEvent::Error(err));
    state
        .timeline
        .push_user_shell_started("sh-1".into(), "cargo test".into());
    state.apply_event(SessionEvent::CompactionStarted);
    state.apply_event(SessionEvent::CompactionCommitted {
        summary: Some("kept recent turns".into()),
    });

    let mut cards = Theme::glass();
    cards.skin.frame_style = FrameStyle::Rounded;
    cards.skin.transcript_style = TranscriptStyle::Cards;

    let rendered = transcript_lines(&state, cards, 60)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(rendered.contains("╭─ ✕ Error "), "{rendered}");
    assert!(rendered.contains("request failed"), "{rendered}");
    assert!(rendered.contains("timeout after 30s"), "{rendered}");
    assert!(rendered.contains("╭─ ! cargo test "), "{rendered}");
    assert!(rendered.contains("running"), "{rendered}");
    assert!(rendered.contains("╭─ Compaction "), "{rendered}");
    assert!(rendered.contains("kept recent turns"), "{rendered}");

    // Narrow viewports fall back cleanly without underflow, panic, or hiding the shell command.
    for narrow_width in [6, 8, 10] {
        let narrow_out = transcript_lines(&state, cards, narrow_width)
            .into_iter()
            .map(|line| line.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(!narrow_out.is_empty());
        assert!(
            narrow_out.contains('!'),
            "shell command prefix should stay visible at width {narrow_width}: {narrow_out}"
        );
    }
}

#[test]
fn finished_assistant_markdown_places_only_explicit_workspace_images() {
    use crate::frontend::tui::theme::TranscriptStyle;
    let text = "日落\n\n![像素风日落](artifacts/letcode-sunset-test.png)\n\n`![code](code.png)`\n\n![remote](https://example.org/s.png)\n\n![external](../photo.jpg)\n\n[普通链接](photo.png)";
    for style in [TranscriptStyle::Classic, TranscriptStyle::Cards] {
        let mut theme = Theme::dark();
        theme.skin.transcript_style = style;
        let mut state = TuiState::default();
        let area = Rect::new(0, 0, 80, 32);
        state.graphics_enabled = true;
        state.apply_event(SessionEvent::AssistantDelta(AssistantDeltaEvent::new(text)));
        assert!(
            draw_thumbnails(&mut state, theme, area, false)
                .images
                .is_empty()
        );
        state.apply_event(SessionEvent::AssistantDone { message_id: None });
        let frame = draw_thumbnails(&mut state, theme, area, false);
        assert_eq!(frame.images.len(), 1);
        assert_eq!(
            frame.images[0].id,
            "workspace:artifacts/letcode-sunset-test.png"
        );
        assert_eq!(frame.images[0].area.height, 10);
        assert_eq!(frame.images[0].area.x, state.last_transcript_area.x + 2);
        state.graphics_enabled = false;
        assert!(
            draw_thumbnails(&mut state, theme, area, false)
                .images
                .is_empty()
        );
    }
}

#[test]
fn result_mode_restores_untimed_active_and_abnormal_interruptions() {
    use crate::frontend::command::DisplayMode;
    let prompt = || TranscriptEvent::UserMessage {
        content: "Question".into(),
    };
    let reply = |text: &str| TranscriptEvent::AssistantMessage {
        content: text.into(),
    };
    let stop = |failed, waiting_ms| TranscriptEvent::TurnInterrupted {
        turn_id: None,
        waiting_ms,
        failed,
    };
    let mut state = TuiState::default();
    state.set_language(Some(crate::frontend::tui::i18n::Language::En));
    state.timeline = Timeline::from_transcript_records(&[
        record(1, prompt()),
        record(2, reply("Progress")),
        record(3, reply("Partial answer")),
        record(4, stop(false, Some(0))),
        record(5, prompt()),
        record(6, reply("Only answer")),
        record(7, stop(false, None)),
        record(8, prompt()),
        record(9, reply("Failed progress")),
        record(10, reply("Failed answer")),
        record(11, stop(true, None)),
        record(12, prompt()),
        record(13, reply("Recovered progress")),
        record(14, reply("Recovered answer")),
        record(15, stop(false, None)),
    ]);
    let draw = |state: &mut TuiState| draw_transcript_for_test(state, Theme::dark(), 80, 40);
    state.set_display_mode(DisplayMode::Result);
    let text = draw(&mut state);
    let rows: Vec<_> = text
        .lines()
        .map(|line| line.trim().trim_start_matches('┃').trim())
        .filter(|s| !s.is_empty())
        .collect();
    assert_eq!(
        rows,
        [
            "Question",
            "▸ interrupted · Show work",
            "Partial answer",
            "Question",
            "interrupted",
            "Only answer",
            "Question",
            "Failed progress",
            "▴ failed · Hide work",
            "Failed answer",
            "Question",
            "Recovered progress",
            "▴ interrupted · Hide work",
            "Recovered answer",
        ]
    );
    let now = std::time::Instant::now();
    let summary = state.timeline.items().len() - 2;
    state.toggle_turn_process(summary, now);
    state.begin_live_presentations(now + crate::frontend::tui::skin::panel::DURATION);
    let closed = draw(&mut state);
    assert!(!closed.contains("Recovered progress") && closed.contains("Recovered answer"));
    for mode in [
        DisplayMode::Compact,
        DisplayMode::Standard,
        DisplayMode::Full,
    ] {
        state.set_display_mode(mode);
        let text = draw(&mut state);
        assert!(
            text.contains("Progress") && !text.contains("Show work") && !text.contains("Hide work"),
            "{text}"
        );
    }
}

#[test]
fn restored_turn_summaries_use_recorded_intervals_and_keep_cached_history_static() {
    use crate::event_store::{TurnFinalizedEvent, TurnStartedEvent};
    use crate::frontend::tui::i18n::Language;
    let start = |turn_id| TranscriptEvent::TurnStarted(TurnStartedEvent { turn_id });
    let end = |turn_id, outcome: &str, waiting_ms| {
        TranscriptEvent::TurnFinalized(TurnFinalizedEvent {
            turn_id,
            outcome: outcome.into(),
            waiting_ms,
            tool_call_count: 0,
            continuation_count: 0,
            write_effects: 0,
            validation_effects: 0,
            failed_validation_effects: 0,
            validation_advisory_emitted: false,
        })
    };
    let mut state = TuiState::default();
    state.set_language(Some(Language::En));
    state.timeline = Timeline::from_transcript_records(&[
        record(1, end(0, "failed", None)),
        record(100, start(1)),
        record(3099, end(1, "completed", None)),
        record(4000, start(2)),
        record(
            6900,
            TranscriptEvent::AssistantMessage {
                content: "Done.".into(),
            },
        ),
        record(7000, end(2, "completed", Some(1200))),
        record(8000, start(3)),
        record(8100, end(3, "failed", None)),
        record(9000, start(4)),
        record(
            69000,
            TranscriptEvent::TurnInterrupted {
                turn_id: Some(4),
                waiting_ms: Some(0),
                failed: false,
            },
        ),
        record(70000, start(5)),
    ]);
    let draw = |state: &mut TuiState| draw_transcript_for_test(state, Theme::dark(), 64, 12);
    let text = draw(&mut state);
    let rows: Vec<_> = text
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    assert_eq!(
        rows,
        [
            "Elapsed 3s · waited 1s",
            "Done.",
            "failed <1s",
            "interrupted 1m 00s"
        ]
    );
    assert!(state.timeline.turn_timing.is_none());
    let rebuilds = state.transcript_render_cache.row_count_rebuilds;
    state.apply_event(SessionEvent::Tick);
    assert_eq!(draw(&mut state), text);
    assert_eq!(state.transcript_render_cache.row_count_rebuilds, rebuilds);
    state.set_language(Some(Language::ZhCn));
    let zh = draw(&mut state);
    assert!(
        zh.find("耗时 3s · 等待 1s").unwrap() < zh.find("Done.").unwrap(),
        "{zh}"
    );
    let narrow = transcript_lines(&state, Theme::dark(), 10);
    assert!(narrow.iter().all(|line| line.width() <= 10));
    assert!(
        narrow
            .iter()
            .any(|line| line.to_string().contains("1m 00s"))
    );
}

#[test]
fn tool_timing_distinguishes_parallel_group_elapsed_from_reported_call_durations() {
    use crate::event_store::ToolExecutionSummaryEvent;
    use crate::frontend::command::ToolsDisplayMode;
    let start = |id: &str| TranscriptEvent::ToolCallStarted {
        call_id: id.into(),
        name: "fs__read".into(),
        args: json!({"path":id}),
    };
    let finish = |id: &str, ok: bool| TranscriptEvent::ToolCallFinished {
        call_id: id.into(),
        name: "fs__read".into(),
        ok,
        output: ToolResult::ok("fs__read", json!({})),
    };
    let mut state = TuiState::default();
    state.set_language(Some(crate::frontend::tui::i18n::Language::En));
    state.set_tools_display(ToolsDisplayMode::Compact);
    state.timeline = Timeline::from_transcript_records(&[
        record(1000, start("a")),
        record(2000, start("b")),
        record(3000, start("c")),
        record(3100, finish("c", false)),
        record(5000, finish("b", true)),
        record(7000, finish("a", true)),
        record(
            7100,
            TranscriptEvent::ToolExecutionSummary(ToolExecutionSummaryEvent {
                turn_id: 1,
                name: "fs__read".into(),
                call_id: "a".into(),
                duration_ms: Some(4200),
                args_json_bytes: None,
                status: "completed".into(),
                rejection: None,
                effect_kind: "read".into(),
                primary_path: None,
                command: None,
            }),
        ),
    ]);
    let draw = |state: &mut TuiState| draw_transcript_for_test(state, Theme::dark(), 80, 20);
    let compact = draw(&mut state);
    assert!(compact.contains("Tools · 3 · 1 failed · 6s"), "{compact}");
    state.toggle_tool_group("a", 0);
    let expanded = draw(&mut state);
    for text in ["a · 4s", "b · 3s", "failed · <1s"] {
        assert!(expanded.contains(text), "{expanded}");
    }
    state.set_tools_display(ToolsDisplayMode::Detailed);
    let detailed = draw(&mut state);
    assert!(
        detailed.contains("a · 4s") && detailed.contains("b · 3s") && detailed.contains("<1s"),
        "{detailed}"
    );
    assert!(!detailed.contains("6s"));
}

#[test]
fn child_turn_fold_survives_streaming_and_stays_in_the_child_view() {
    use crate::frontend::{command::DisplayMode, tui::skin::panel::DURATION};
    let mut state = TuiState::default();
    state.set_display_mode(DisplayMode::Result);
    state
        .timeline
        .push_restored_message(MessageRole::Assistant, "parent reply".into());
    state.replace_child_timeline_from_records(&[], "parent", "child", "explorer", 0, 1, 1);
    let child = state.active_timeline_mut();
    child.push_user_message(UserMessageEvent::new("inspect"));
    for text in ["first step", "last step", "child reply"] {
        child.push_restored_message(MessageRole::Assistant, text.into());
    }
    child.finish_turn(crate::session::TurnOutcome::Completed, None);
    state.apply_child_session_event("child", SessionEvent::TurnStarted);
    let draw = |state: &mut TuiState| draw_transcript_for_test(state, Theme::dark(), 56, 20);
    let now = std::time::Instant::now();
    draw(&mut state);
    state.toggle_turn_process(3, now);
    draw(&mut state);
    state.apply_child_session_event(
        "child",
        SessionEvent::AssistantDelta(AssistantDeltaEvent::new("new reply")),
    );
    state.begin_live_presentations(now + DURATION / 2);
    let mid = draw(&mut state);
    assert!(
        mid.contains("last step") && !mid.contains("first step") && mid.contains("new reply"),
        "{mid}"
    );
    state.restore_parent_timeline_view();
    let parent = draw(&mut state);
    assert!(parent.contains("parent reply") && !parent.contains("last step"));
    assert!(!state.animating_turn_process());
}

#[test]
fn child_snapshot_resumes_in_flight_turn_and_tool_clocks() {
    use crate::projection::timing::{TurnTiming, now_ms};
    use crate::session::TurnOutcome;
    let mut state = TuiState::default();
    state.set_language(Some(crate::frontend::tui::i18n::Language::En));
    state.set_tools_display(crate::frontend::command::ToolsDisplayMode::Detailed);
    state.apply_event(SessionEvent::TurnStarted);
    let parent = state.timeline.turn_timing;
    state.replace_child_timeline_from_records(&[], "parent", "child", "explorer", 0, 1, 1);
    state.apply_child_session_event("child", SessionEvent::TurnStarted);
    state.apply_child_session_event(
        "child",
        SessionEvent::ToolStarted(ToolStartedEvent::new("call", "fs__read", "read")),
    );
    let now = now_ms();
    let mut turn = TurnTiming::new(now - 125_000);
    turn.set_waiting(true, now - 1_000);
    state
        .active_timeline_mut()
        .restore_live_timing(Some(turn), &[("call".to_owned(), now - 65_000)].into());
    assert_eq!(state.active_timeline().turn_timing, Some(turn));
    let draw = |state: &mut TuiState| draw_transcript_for_test(state, Theme::dark(), 72, 12);
    assert!(draw(&mut state).contains("1m "));
    state.apply_child_session_event(
        "child",
        SessionEvent::TurnFinished {
            outcome: TurnOutcome::Interrupted,
        },
    );
    let text = draw(&mut state);
    assert!(
        text.contains("interrupted 2m ") && text.contains("waited"),
        "{text}"
    );
    assert_eq!(state.timeline.turn_timing, parent);
}
