use super::assistant::{
    ASSISTANT_TYPEWRITER_INITIAL_RATE, ASSISTANT_TYPEWRITER_MAX_RATE, AssistantDeltaStream,
};
use super::*;
use crate::agent::Agent;
use crate::agent::{CacheUsageReport, TodoItem, TodoStatus, TurnStartedEvent};
use crate::context_tree::{ContextNodeId, ContextTreeOp, ContextTreeState};
use crate::context_view::{
    ContextBlock, ContextBlockId, ContextBlockKind, ContextBlockSource, ContextViewProjection,
};
use crate::event_store::{ROOT_CONTEXT_BRANCH_ID, TranscriptEvent, TranscriptRecord, read_records};
use crate::request_builder::HistoryItem;
use crate::runtime_context::RuntimeActiveContext;
use crate::session::TranscriptRecorder;
use crate::session::engine::{
    ActiveSessionOperation, InterruptRequest, ManualCompactionNavigation,
    ManualCompactionOperation, SessionEngineCommand, SessionEngineControl,
    derive_interrupt_request, enqueue_deferred_command, flush_parked_commands,
    format_background_subagent_completion, initial_session_metadata,
    manual_compaction_session_token_usage, next_idle_session_operation, park_active_turn_command,
    record_interrupt_transcript, rehydrate_agent_from_transcript, run_manual_compaction,
    select_active_session_operation, select_manual_compaction_operation,
};
use crate::session::restore::restored_session_token_usage;
use crate::session::runner::{ModelCatalogEntry, ModelCatalogReasoning, ModelCatalogUpdatedEvent};
use crate::session::sync_recorder_branch;
use crate::session::{ErrorId, NoticeId, ProcessIssueEvent};
use crate::session::{
    InteractionOutcome, PermissionResponse, SessionTransportEvent, TokenUsageEvent, TurnOutcome,
};
use crate::tui::events::{ErrorEvent, NoticeEvent};
use crate::tui::help::HelpAction;
use crate::tui::runtime::session_cleanup::{empty_session_path, remove_current_empty_session};
use crate::tui::state::MAX_CACHED_CHILD_TIMELINES;
use crate::tui::{
    AppPhase, AssistantDeltaEvent, PermissionDecision, PermissionRequestEvent,
    PermissionResolutionEvent, ReasoningDeltaEvent, ReasoningDoneEvent, SessionEvent, TimelineItem,
    ToolFinishedEvent, ToolOutcome, ToolStartedEvent, UserMessageEvent,
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{Terminal, backend::TestBackend};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::sync::{mpsc, oneshot};

fn event_context(session_id: &str, leaf_sequence: u64) -> RuntimeActiveContext {
    let mut snapshot =
        crate::runtime_context::RuntimeSnapshot::new(crate::event_store::ROOT_CONTEXT_BRANCH_ID)
            .with_session_id(session_id)
            .with_leaf_sequence(leaf_sequence);
    snapshot.active_context.active_node_id = snapshot
        .context_tree
        .active_node_id()
        .map(|node_id| node_id.as_str().to_string());
    RuntimeActiveContext::try_from(&snapshot).expect("test runtime context")
}

fn cache_report(actual_cached_tokens: Option<u64>) -> CacheUsageReport {
    CacheUsageReport {
        configured: true,
        hint_serialized: true,
        retention_sent: None,
        stable_prefix_segments: 2,
        stable_prompt_tokens: 400,
        volatile_prompt_tokens: 60,
        cacheable_prefix_tokens: 350,
        stable_after_boundary_tokens: 50,
        local_prefix_fingerprint: Some("prefix-a".into()),
        routing_key: Some("route-a".into()),
        actual_cached_tokens,
    }
}

fn sample_context_state() -> crate::tui::state::ContextPaneState {
    let tree = ContextTreeState::replay(&[ContextTreeOp::CreateNode {
        node_id: ContextNodeId::new("node-1").expect("node id"),
        parent_node_id: Some(ContextNodeId::root()),
        label: Some("Active task".into()),
        purpose: Some("Track current work".into()),
        block_ref: None,
        source_ref: None,
    }])
    .expect("tree");
    let mut blocks = BTreeMap::new();
    let block_id = ContextBlockId::new("block-1").expect("block id");
    blocks.insert(
        block_id.clone(),
        ContextBlock {
            block_id,
            node_id: Some("node-1".into()),
            kind: ContextBlockKind::Note,
            title: "Current plan".into(),
            detail: "Outline next steps".into(),
            source: ContextBlockSource::TranscriptSpan {
                start_sequence: 1,
                end_sequence: 2,
            },
            source_start_sequence: Some(1),
            available_sequence: Some(2),
            protected_reasons: Vec::new(),
        },
    );

    crate::tui::state::ContextPaneState {
        tree,
        view: ContextViewProjection {
            blocks,
            ..ContextViewProjection::default()
        },
        runtime_context: None,
        open_detail: None,
    }
}

fn sample_question_request(multiple: bool) -> crate::tool::QuestionRequest {
    crate::tool::QuestionRequest {
        questions: vec![crate::tool::QuestionSpec {
            question: if multiple {
                "Choose several".into()
            } else {
                "Choose one".into()
            },
            header: "Mode".into(),
            options: vec![
                crate::tool::QuestionOption {
                    label: "Fast".into(),
                    description: "Fast path".into(),
                },
                crate::tool::QuestionOption {
                    label: "Safe".into(),
                    description: "Safe path".into(),
                },
            ],
            multiple,
        }],
    }
}

fn question_event(
    manager: &SessionManager,
    sender: oneshot::Sender<std::result::Result<crate::tool::QuestionResponse, String>>,
    child: Option<&str>,
) -> SessionTransportEvent {
    let request = sample_question_request(false);
    let id = manager.test_question(sender, &request);
    match child {
        Some(child_session_id) => SessionTransportEvent::ChildQuestionRequested {
            child_session_id: child_session_id.into(),
            request,
            id,
        },
        None => SessionTransportEvent::QuestionRequested { request, id },
    }
}

fn sample_multi_question_request() -> crate::tool::QuestionRequest {
    crate::tool::QuestionRequest {
        questions: vec![
            crate::tool::QuestionSpec {
                question: "Choose one".into(),
                header: "Mode".into(),
                options: vec![crate::tool::QuestionOption {
                    label: "Fast".into(),
                    description: "Fast path".into(),
                }],
                multiple: false,
            },
            crate::tool::QuestionSpec {
                question: "Choose tone".into(),
                header: "Tone".into(),
                options: vec![crate::tool::QuestionOption {
                    label: "Warm".into(),
                    description: "Warm path".into(),
                }],
                multiple: false,
            },
        ],
    }
}

fn runtime_with_experts(available_experts: Vec<AvailableExpert>) -> TuiRuntime {
    static NEXT_RUNTIME_DIR: AtomicU64 = AtomicU64::new(0);

    let (_tx, rx) = mpsc::unbounded_channel();
    let base = std::env::temp_dir().join(format!(
        "letcode-tui-runtime-test-{}-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("time ok")
            .as_nanos(),
        NEXT_RUNTIME_DIR.fetch_add(1, Ordering::Relaxed)
    ));
    TuiRuntime::new(
        crate::session::SessionManager::default(),
        TuiState::new("gpt-5.5", "GPT-5.5", "default"),
        rx,
        vec![AvailableModel::with_context_window_and_reasoning(
            "gpt-5.5",
            "GPT-5.5",
            None,
            None,
            vec![
                ModelReasoningEffort::None,
                ModelReasoningEffort::Minimal,
                ModelReasoningEffort::Low,
                ModelReasoningEffort::Medium,
                ModelReasoningEffort::High,
                ModelReasoningEffort::Xhigh,
            ],
        )],
        available_experts,
        std::env::temp_dir(),
        base,
    )
}

fn runtime() -> TuiRuntime {
    runtime_with_experts(Vec::new())
}

fn runtime_with_config(contents: &str) -> TuiRuntime {
    runtime_with_config_path(contents).0
}

fn search_config(runtime: &mut TuiRuntime, query: &str) {
    for ch in query.chars() {
        runtime
            .handle_input_action(InputAction::DialogInsert(ch))
            .expect("type the query");
    }
}

fn enter_config_table(runtime: &mut TuiRuntime, name: &str) {
    let index = runtime
        .state()
        .dialog()
        .expect("config dialog")
        .items
        .iter()
        .position(|item| item.label == name)
        .unwrap_or_else(|| panic!("{name} entry"));
    runtime
        .state_mut()
        .dialog_mut()
        .expect("config dialog")
        .selected = index;
    runtime
        .handle_input_action(InputAction::DialogAccept)
        .expect("enter the table");
}

fn runtime_with_config_path(contents: &str) -> (TuiRuntime, std::path::PathBuf) {
    static NEXT_CONFIG_DIR: AtomicU64 = AtomicU64::new(0);
    let mut runtime = runtime();
    let dir = std::env::temp_dir().join(format!(
        "letcode-tui-config-test-{}-{}",
        std::process::id(),
        NEXT_CONFIG_DIR.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).expect("create config dir");
    let path = dir.join("letcode.toml");
    std::fs::write(&path, contents).expect("write config");
    runtime.set_config_path(path.clone());
    (runtime, path)
}

#[test]
fn copying_a_missing_session_id_leaves_no_toast() {
    let mut runtime = runtime();
    runtime.state_mut().session_id = None;

    runtime
        .handle_input_action(InputAction::CopySessionId)
        .expect("copy session id");

    assert!(runtime.state().toast.is_none());
}

#[test]
fn dragging_the_scrollbar_moves_the_transcript() {
    let mut runtime = runtime();
    runtime.state_mut().set_transcript_scrollbar_for_test(
        ratatui::layout::Rect::new(40, 0, 1, 10),
        ratatui::layout::Rect::new(0, 0, 40, 10),
        100,
        0,
    );

    runtime
        .handle_input_action(InputAction::ScrollbarDragStart(40, 0))
        .expect("grab the thumb");
    assert!(runtime.state().transcript_scrollbar_drag.is_some());

    runtime
        .handle_input_action(InputAction::ScrollbarDragMove(40, 9))
        .expect("drag to the bottom");
    assert_eq!(runtime.state().transcript_scroll, 0);
    assert!(runtime.state().auto_scroll);

    runtime
        .handle_input_action(InputAction::ScrollbarDragMove(40, 0))
        .expect("drag to the top");
    assert_eq!(runtime.state().transcript_scroll, 90);
    assert!(!runtime.state().auto_scroll);

    runtime
        .handle_input_action(InputAction::ScrollbarDragEnd)
        .expect("release the thumb");
    assert!(runtime.state().transcript_scrollbar_drag.is_none());
}

#[test]
fn scrollbar_draws_a_single_line_track_and_a_block_thumb() {
    let mut runtime = runtime();
    runtime
        .state_mut()
        .timeline
        .push_assistant_delta(AssistantDeltaEvent::new("paragraph\n\n".repeat(60)));

    let backend = TestBackend::new(120, 40);
    let mut terminal = Terminal::new(backend).expect("create test terminal");
    terminal
        .draw(|frame| crate::tui::render::render(frame, runtime.state_mut()))
        .expect("render transcript");

    let area = runtime.state().last_scrollbar_area;
    assert!(area.height > 0, "a long transcript reserves a scrollbar");
    let column = (area.y..area.bottom())
        .filter_map(|row| terminal.backend().buffer().cell((area.x, row)))
        .map(|cell| cell.symbol().to_string())
        .collect::<Vec<_>>();
    assert!(column.iter().any(|symbol| symbol == "│"), "{column:?}");
    assert!(column.iter().any(|symbol| symbol == "█"), "{column:?}");
}

struct ReasoningTransitionProbe {
    started_at: Option<std::time::Instant>,
}

impl RuntimeDrawer for ReasoningTransitionProbe {
    fn draw(&mut self, state: &mut TuiState) -> std::io::Result<()> {
        self.started_at = state.active_timeline().items().last().and_then(|item| {
            let TimelineItem::Reasoning(reasoning) = item else {
                return None;
            };
            reasoning.transition_started_at
        });
        Ok(())
    }
}

fn render_runtime_transcript(runtime: &mut TuiRuntime) {
    let backend = TestBackend::new(120, 40);
    let mut terminal = Terminal::new(backend).expect("create test terminal");
    terminal
        .draw(|frame| crate::tui::render::render(frame, runtime.state_mut()))
        .expect("render transcript");
}

#[test]
fn plain_theme_keeps_the_void_transparent_and_fills_panels() {
    let mut runtime = runtime();
    runtime.state_mut().set_theme_name(ThemeName::Plain);

    let backend = TestBackend::new(120, 40);
    let mut terminal = Terminal::new(backend).expect("create test terminal");
    terminal
        .draw(|frame| crate::tui::render::render(frame, runtime.state_mut()))
        .expect("render transcript");

    let cells = terminal.backend().buffer().content();
    let transparent = cells
        .iter()
        .filter(|cell| cell.bg == ratatui::style::Color::Reset)
        .count();

    assert!(transparent > 0, "空白区必须保留终端背景");
    assert!(
        cells
            .iter()
            .any(|cell| cell.bg == crate::tui::Theme::plain_for(None).element_bg),
        "卡片需要有近黑填充才能从终端背景里区分出来"
    );
}

#[test]
fn glass_theme_paints_only_the_caret_background() {
    let mut runtime = runtime();
    runtime.state_mut().set_theme_name(ThemeName::Glass);

    let backend = TestBackend::new(120, 40);
    let mut terminal = Terminal::new(backend).expect("create test terminal");
    terminal
        .draw(|frame| crate::tui::render::render(frame, runtime.state_mut()))
        .expect("render transcript");

    let painted: Vec<_> = terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .filter(|cell| cell.bg != ratatui::style::Color::Reset)
        .collect();
    assert!(painted.len() <= 1, "只该画出光标底色: {painted:?}");
}

#[test]
fn plain_theme_shades_panels_with_the_detected_terminal_background() {
    let background = (26_u8, 27_u8, 38_u8);
    let mut runtime = runtime();
    runtime.state_mut().set_theme_name(ThemeName::Plain);
    runtime.state_mut().set_terminal_bg(Some(background));

    let backend = TestBackend::new(120, 40);
    let mut terminal = Terminal::new(backend).expect("create test terminal");
    terminal
        .draw(|frame| crate::tui::render::render(frame, runtime.state_mut()))
        .expect("render transcript");

    let shaded = crate::tui::Theme::plain_for(Some(background)).element_bg;
    let cells = terminal.backend().buffer().content();

    assert!(
        cells.iter().any(|cell| cell.bg == shaded),
        "面板填充应该落在探测到的终端背景之下"
    );
}

#[test]
fn draw_starts_reasoning_transition_at_first_presentation() {
    let mut runtime = runtime();
    runtime
        .state_mut()
        .set_thoughts_display(ThoughtsDisplayMode::Compact);
    let observed_at = std::time::Instant::now() - std::time::Duration::from_secs(5);
    runtime
        .state_mut()
        .apply_event(SessionEvent::ReasoningDelta(ReasoningDeltaEvent::at(
            "reasoning-1",
            "First",
            observed_at,
        )));
    runtime
        .state_mut()
        .apply_event(SessionEvent::ReasoningDone(ReasoningDoneEvent::at(
            "reasoning-1",
            "First",
            observed_at + std::time::Duration::from_millis(10),
        )));
    runtime
        .state_mut()
        .apply_event(SessionEvent::ReasoningDelta(ReasoningDeltaEvent::at(
            "reasoning-2",
            "Second",
            observed_at + std::time::Duration::from_millis(20),
        )));
    runtime
        .state_mut()
        .apply_event(SessionEvent::ReasoningDone(ReasoningDoneEvent::at(
            "reasoning-2",
            "Second",
            observed_at + std::time::Duration::from_millis(30),
        )));
    assert!(matches!(
        runtime.state().active_timeline().items().last(),
        Some(TimelineItem::Reasoning(reasoning))
            if reasoning.transition_from.as_deref() == Some("First")
                && reasoning.transition_started_at.is_none()
    ));

    let before_draw = std::time::Instant::now();
    let mut drawer = ReasoningTransitionProbe { started_at: None };
    runtime.draw(&mut drawer).expect("draw runtime");
    let after_draw = std::time::Instant::now();
    assert!(
        drawer
            .started_at
            .is_some_and(|started_at| started_at >= before_draw && started_at <= after_draw)
    );
}

#[test]
fn pending_question_terminal_title_uses_question_marker_before_session_title() {
    let mut runtime = runtime();
    runtime.session_title = Some("Review plan".into());
    runtime.session_turn_active = true;
    let (tx, _rx) = oneshot::channel();
    runtime.apply_session_transport_event(question_event(&runtime.manager, tx, None));

    assert_eq!(runtime.terminal_title(), "? LetCode | Review plan");
}

#[test]
fn parent_token_usage_does_not_merge_prompt_composition_from_viewed_child() {
    let mut runtime = runtime();
    runtime.state_mut().model_token_usage = Some(
        TokenUsageEvent::with_breakdown(100, 1_000, 100, 0, 0)
            .with_prompt_composition(vec![crate::agent::PromptCompositionEntry {
                category: "parent".into(),
                estimated_tokens: 100,
                segments: 1,
            }])
            .into(),
    );
    runtime.state_mut().replace_child_timeline_from_records(
        &[],
        "parent",
        "child",
        "explorer",
        1,
        1,
        1,
    );
    runtime.state_mut().apply_child_session_event(
        "child",
        SessionEvent::TokenUsage(
            TokenUsageEvent::with_breakdown(50, 1_000, 50, 0, 0).with_prompt_composition(vec![
                crate::agent::PromptCompositionEntry {
                    category: "child".into(),
                    estimated_tokens: 50,
                    segments: 1,
                },
            ]),
        ),
    );
    runtime.apply_session_transport_event(SessionTransportEvent::ChildSessionEvent {
        child_session_id: "child".into(),
        agent_name: Some("explorer".into()),
        parent_tool_call_id: None,
        event: SessionEvent::TokenUsage(TokenUsageEvent::with_breakdown(60, 1_000, 60, 0, 0)),
    });

    runtime.apply_session_transport_event(SessionTransportEvent::TokenUsage(
        TokenUsageEvent::with_breakdown(120, 1_000, 120, 0, 0),
    ));

    assert_eq!(
        runtime
            .state()
            .model_token_usage
            .as_ref()
            .unwrap()
            .prompt_composition[0]
            .category,
        "parent"
    );
    assert_eq!(
        runtime
            .state()
            .active_model_token_usage()
            .unwrap()
            .prompt_composition[0]
            .category,
        "child"
    );
    assert_eq!(
        runtime
            .state()
            .active_model_token_usage()
            .unwrap()
            .used_tokens,
        60
    );
}

#[test]
fn sidebar_usage_ignores_prepared_estimate_until_provider_response() {
    let mut runtime = runtime();
    runtime.state_mut().set_token_usage(
        TokenUsageEvent::with_breakdown(100, 1_000, 100, 0, 0)
            .with_prompt_composition(vec![crate::agent::PromptCompositionEntry {
                category: "messages".into(),
                estimated_tokens: 100,
                segments: 1,
            }])
            .into(),
    );

    runtime.apply_session_transport_event(SessionTransportEvent::PreparedTokenUsage(
        TokenUsageEvent::with_breakdown(330, 1_000, 330, 0, 0).with_prompt_composition(vec![
            crate::agent::PromptCompositionEntry {
                category: "messages".into(),
                estimated_tokens: 330,
                segments: 1,
            },
        ]),
    ));

    assert_eq!(
        runtime
            .state()
            .active_model_token_usage()
            .unwrap()
            .input_tokens,
        330
    );
    assert_eq!(
        runtime
            .state()
            .active_sidebar_model_token_usage()
            .unwrap()
            .input_tokens,
        100
    );

    runtime.apply_session_transport_event(SessionTransportEvent::TokenUsage(
        TokenUsageEvent::with_breakdown(300, 1_000, 300, 0, 0),
    ));
    assert_eq!(
        runtime
            .state()
            .active_sidebar_model_token_usage()
            .unwrap()
            .input_tokens,
        300
    );
}

#[test]
fn prepared_usage_does_not_regress_the_current_context_snapshot() {
    let mut runtime = runtime();
    runtime.apply_session_transport_event(SessionTransportEvent::TokenUsage(
        TokenUsageEvent::with_breakdown(140, 1_000, 120, 20, 60)
            .with_cache_report(Some(cache_report(Some(60)))),
    ));
    runtime.apply_session_transport_event(SessionTransportEvent::TokenUsage(
        TokenUsageEvent::with_breakdown(130, 1_000, 130, 0, 0).with_prompt_composition(vec![
            crate::agent::PromptCompositionEntry {
                category: "messages".into(),
                estimated_tokens: 130,
                segments: 1,
            },
        ]),
    ));

    let usage = runtime.state().model_token_usage.as_ref().unwrap();
    assert_eq!(usage.used_tokens, 140);
    assert_eq!(usage.input_tokens, 140);
    assert_eq!(usage.output_tokens, 20);
    assert_eq!(usage.cached_tokens, 0);
    assert_eq!(usage.cache_report, None);
    assert_eq!(usage.prompt_composition[0].category, "messages");

    runtime.apply_session_transport_event(SessionTransportEvent::TokenUsage(
        TokenUsageEvent::with_breakdown(135, 1_000, 125, 10, 0),
    ));
    let provider_usage = runtime.state().model_token_usage.as_ref().unwrap();
    assert_eq!(provider_usage.used_tokens, 135);
    assert_eq!(provider_usage.input_tokens, 125);
    assert_eq!(provider_usage.prompt_composition[0].category, "messages");
}

#[test]
fn sidebar_section_toggle_actions_update_expansion_state() {
    let mut runtime = runtime();

    runtime
        .handle_input_action(InputAction::ToggleSidebarContext)
        .expect("toggle context");
    runtime
        .handle_input_action(InputAction::ToggleSidebarMcp)
        .expect("toggle mcp");
    runtime
        .handle_input_action(InputAction::ToggleSidebarTodos)
        .expect("toggle todos");

    assert!(!runtime.state().sidebar_context_expanded);
    assert!(!runtime.state().sidebar_mcp_expanded);
    assert!(!runtime.state().sidebar_todos_expanded);
}

#[test]
fn sidebar_scroll_actions_update_independent_offset() {
    let mut runtime = runtime();
    runtime.state_mut().sidebar_max_scroll = 20;
    runtime.state_mut().sidebar_scroll = 10;
    runtime.state_mut().transcript_scroll = 7;

    runtime
        .handle_input_action(InputAction::SidebarScrollDown)
        .expect("sidebar scroll down");
    assert_eq!(runtime.state().sidebar_scroll, 11);
    assert_eq!(runtime.state().transcript_scroll, 7);

    runtime
        .handle_input_action(InputAction::SidebarScrollUp)
        .expect("sidebar scroll up");
    assert_eq!(runtime.state().sidebar_scroll, 10);
}

#[test]
fn session_title_updates_replace_the_current_terminal_title() {
    let mut runtime = runtime();
    runtime.state_mut().session_id = Some("session".into());
    for title in ["First user message", "Generated title"] {
        runtime.apply_session_transport_event(SessionTransportEvent::SessionTitleUpdated {
            session_id: "session".into(),
            title: title.into(),
        });
        assert_eq!(runtime.session_title.as_deref(), Some(title));
        assert!(runtime.terminal_title().ends_with(title));
    }
    runtime.apply_session_transport_event(SessionTransportEvent::SessionTitleUpdated {
        session_id: "another-session".into(),
        title: "Other title".into(),
    });
    assert_eq!(runtime.session_title.as_deref(), Some("Generated title"));
}

#[test]
fn pending_approval_terminal_title_marks_attention_before_session_title() {
    let mut runtime = runtime();
    runtime.session_title = Some("Review plan".into());
    runtime.session_turn_active = true;
    runtime.spinner_frame = 0;
    runtime.state_mut().pending_permission = Some(crate::tui::PermissionView::from_request(
        PermissionRequestEvent::new("call-1", "shell__exec", "cargo test"),
    ));

    assert_eq!(runtime.terminal_title(), "! LetCode | Review plan");
}

#[test]
fn zero_distance_drag_does_not_swallow_auto_review_toggle() {
    let mut runtime = runtime();
    runtime.apply_session_transport_event(SessionTransportEvent::PermissionResolved(
        PermissionResolutionEvent {
            call_id: "call-review".into(),
            decision: PermissionDecision::Denied,
            reason: Some("unsafe command".into()),
            tool_name: Some("shell__exec".into()),
            summary: Some("run command".into()),
            origin_label: Some("reviewer".into()),
            approval: Some("deny".into()),
            risk: Some("high".into()),
            reviewer_child_session_id: Some("reviewer-child".into()),
        },
    ));
    runtime
        .state_mut()
        .toggle_tool_output("auto-review:call-review");
    render_runtime_transcript(&mut runtime);

    let state = runtime.state();
    let item_row = state.transcript_render_cache.row_starts()[0] + 1;
    let area = state.last_transcript_area;
    let visible_item_row = u16::try_from(item_row.saturating_sub(state.last_transcript_scroll_top))
        .expect("auto-review row fits in terminal coordinates");
    let row = area.y + visible_item_row;
    let col = area.x + 3;
    assert!(row < area.bottom());

    runtime.handle_selection_start(col, row);
    assert!(runtime.state().selection_in_progress);
    runtime.handle_selection_drag(col, row);
    assert!(!runtime.state().selection_dragged);
    runtime.handle_selection_end(col, row, false);

    assert_eq!(
        runtime
            .state()
            .tool_output_overrides
            .get("auto-review:call-review"),
        Some(&false)
    );

    render_runtime_transcript(&mut runtime);
    let text = runtime.state().transcript_render_cache.entries()[0]
        .document
        .lines
        .iter()
        .flat_map(|line| line.spans.iter())
        .map(|span| span.text.as_str())
        .collect::<String>();
    assert!(text.contains(" · expand"));
    assert!(!text.contains("unsafe command"));
}

#[test]
fn clicking_a_long_write_diff_reveals_and_hides_the_tail() {
    let mut runtime = runtime();
    runtime.state_mut().set_tool_output_expanded(false);
    let content = "body line\n".repeat(120) + "tail-121";
    runtime.apply_session_transport_event(SessionTransportEvent::ToolStarted(ToolStartedEvent {
        call_id: "call-write".into(),
        name: "fs__write".into(),
        summary: "write file".into(),
        arguments: Some(serde_json::json!({"path": "big.rs", "content": content}).to_string()),
    }));
    runtime.apply_session_transport_event(SessionTransportEvent::ToolFinished(
        ToolFinishedEvent::new(
            "call-write",
            "fs__write",
            "write file",
            ToolOutcome::Success,
        ),
    ));
    let transcript_text = |runtime: &TuiRuntime| {
        runtime.state().transcript_render_cache.entries()[0]
            .document
            .lines
            .iter()
            .flat_map(|line| &line.spans)
            .map(|span| span.text.as_str())
            .collect::<String>()
    };

    render_runtime_transcript(&mut runtime);
    let collapsed = transcript_text(&runtime);
    assert!(!collapsed.contains("tail-121"));
    assert!(collapsed.contains("click to expand for details"));

    for expanded in [true, false] {
        let area = runtime.state().last_transcript_area;
        runtime.handle_selection_start(area.x + 3, area.y);
        runtime.handle_selection_end(area.x + 3, area.y, false);
        render_runtime_transcript(&mut runtime);
        let text = transcript_text(&runtime);
        assert_eq!(text.contains("tail-121"), expanded);
        assert_eq!(text.contains("click to expand for details"), !expanded);
    }
}

#[test]
fn model_catalog_update_refreshes_open_picker_without_toast() {
    let mut runtime = runtime();
    let mut dialog = DialogState::new(
        DialogKind::ModelPicker,
        "Select model",
        None,
        vec![
            DialogItem::new("gpt-5.5", "GPT-5.5", None),
            DialogItem::new("gpt-4", "GPT-4", None),
        ],
    );
    dialog.query = "gpt".into();
    dialog.selected = 0;
    runtime.state_mut().open_dialog(dialog);

    let removed = ModelCatalogUpdatedEvent {
        models: vec![ModelCatalogEntry {
            id: "gpt-4".into(),
            label: "GPT-4 refreshed".into(),
            provider: "openai".into(),
            context_window_tokens: Some(128_000),
            supports_input_images: false,
            supports_input_pdf: false,
            reasoning: ModelCatalogReasoning {
                effort: None,
                efforts: Vec::new(),
            },
        }],
    };
    runtime.apply_session_transport_event(SessionTransportEvent::ModelCatalogUpdated(removed));

    assert_eq!(runtime.state().model_id, "gpt-5.5");
    assert_eq!(runtime.available_models().len(), 1);
    assert_eq!(runtime.available_models()[0].label, "GPT-4 refreshed");
    assert!(runtime.state().toast().is_none());
    assert_eq!(
        runtime.state().dialog().map(|dialog| dialog.query.as_str()),
        Some("gpt")
    );
    assert_eq!(
        runtime
            .state()
            .dialog()
            .and_then(|dialog| dialog.selected_item())
            .map(|item| item.id.as_str()),
        Some("gpt-4")
    );

    let first_toast = runtime.state().toast().cloned();
    runtime.apply_session_transport_event(SessionTransportEvent::ModelCatalogUpdated(
        ModelCatalogUpdatedEvent {
            models: vec![ModelCatalogEntry {
                id: "gpt-4".into(),
                label: "GPT-4 refreshed".into(),
                provider: "openai".into(),
                context_window_tokens: Some(128_000),
                supports_input_images: false,
                supports_input_pdf: false,
                reasoning: ModelCatalogReasoning {
                    effort: None,
                    efforts: Vec::new(),
                },
            }],
        },
    ));
    assert_eq!(runtime.state().toast().cloned(), first_toast);

    runtime.state_mut().toast = None;
    runtime.apply_session_transport_event(SessionTransportEvent::ModelCatalogUpdated(
        ModelCatalogUpdatedEvent {
            models: vec![
                ModelCatalogEntry {
                    id: "gpt-5.5".into(),
                    label: "GPT-5.5 updated".into(),
                    provider: "openai".into(),
                    context_window_tokens: Some(200_000),
                    supports_input_images: false,
                    supports_input_pdf: false,
                    reasoning: ModelCatalogReasoning {
                        effort: Some("high".into()),
                        efforts: vec!["none".into(), "high".into()],
                    },
                },
                ModelCatalogEntry {
                    id: "gpt-4".into(),
                    label: "GPT-4 refreshed".into(),
                    provider: "openai".into(),
                    context_window_tokens: Some(128_000),
                    supports_input_images: false,
                    supports_input_pdf: false,
                    reasoning: ModelCatalogReasoning {
                        effort: None,
                        efforts: Vec::new(),
                    },
                },
            ],
        },
    ));

    assert!(runtime.state().toast().is_none());
    assert_eq!(runtime.state().model_id, "gpt-5.5");
    assert_eq!(
        runtime
            .state()
            .dialog()
            .and_then(|dialog| dialog.selected_item())
            .map(|item| item.id.as_str()),
        Some("gpt-4")
    );
    assert_eq!(
        runtime.available_models()[0].context_window_tokens,
        Some(200_000)
    );
    assert_eq!(
        runtime.available_models()[0].reasoning_effort,
        Some(ModelReasoningEffort::High)
    );

    runtime.apply_session_transport_event(SessionTransportEvent::ModelCatalogUpdated(
        ModelCatalogUpdatedEvent {
            models: vec![ModelCatalogEntry {
                id: "gpt-4".into(),
                label: "GPT-4 refreshed".into(),
                provider: "openai".into(),
                context_window_tokens: Some(128_000),
                supports_input_images: false,
                supports_input_pdf: false,
                reasoning: ModelCatalogReasoning {
                    effort: None,
                    efforts: Vec::new(),
                },
            }],
        },
    ));
    assert!(runtime.state().toast().is_none());
}

#[test]
fn model_catalog_update_preserves_expert_allowlist_checks() {
    let mut runtime = runtime_with_experts(vec![AvailableExpert {
        agent_name: "explorer".into(),
        route_id: "gpt-5.5".into(),
        allowed_models: vec!["gpt-5.5".into()],
    }]);
    runtime.state_mut().set_input("/agents");
    runtime
        .handle_input_action(InputAction::Submit)
        .expect("agents picker opens");
    runtime
        .handle_input_action(InputAction::DialogAccept)
        .expect("expert picker opens");

    runtime.apply_session_transport_event(SessionTransportEvent::ModelCatalogUpdated(
        ModelCatalogUpdatedEvent {
            models: vec![ModelCatalogEntry {
                id: "gpt-5.5".into(),
                label: "GPT-5.5 refreshed".into(),
                provider: "openai".into(),
                context_window_tokens: None,
                supports_input_images: false,
                supports_input_pdf: false,
                reasoning: ModelCatalogReasoning {
                    effort: None,
                    efforts: Vec::new(),
                },
            }],
        },
    ));

    assert!(matches!(
        runtime.state().dialog(),
        Some(dialog)
            if matches!(dialog.kind, DialogKind::ExpertModelPicker(_))
                && dialog.items.first().is_some_and(|item| item.checked)
    ));
}

#[test]
fn expert_allowlist_event_syncs_the_open_picker() {
    let mut runtime = runtime_with_experts(vec![AvailableExpert {
        agent_name: "explorer".into(),
        route_id: "gpt-5.5".into(),
        allowed_models: Vec::new(),
    }]);
    runtime.state_mut().set_input("/agents");
    runtime
        .handle_input_action(InputAction::Submit)
        .expect("agents picker opens");
    runtime
        .handle_input_action(InputAction::DialogAccept)
        .expect("expert picker opens");

    runtime.apply_session_transport_event(SessionTransportEvent::ExpertAllowedModelsChanged {
        agent_name: "explorer".into(),
        model_ids: vec!["gpt-5.5".into()],
    });

    assert!(matches!(
        runtime.state().dialog(),
        Some(dialog)
            if matches!(dialog.kind, DialogKind::ExpertModelPicker(_))
                && dialog.items.first().is_some_and(|item| item.checked)
    ));
}

#[test]
fn agent_picker_shows_the_default_route_until_models_are_selected() {
    let mut runtime = runtime_with_experts(vec![AvailableExpert {
        agent_name: "explorer".into(),
        route_id: "deepseek/deepseek-v4".into(),
        allowed_models: Vec::new(),
    }]);
    runtime.state_mut().set_input("/agents");
    runtime
        .handle_input_action(InputAction::Submit)
        .expect("agents picker opens");

    let dialog = runtime.state().dialog().expect("dialog");
    assert_eq!(dialog.kind, DialogKind::AgentPicker);
    assert_eq!(
        dialog.items[0].right_detail.as_deref(),
        Some("deepseek/deepseek-v4")
    );
}

#[test]
fn agent_picker_lists_selected_models_instead_of_the_default_route() {
    let mut runtime = runtime_with_experts(vec![AvailableExpert {
        agent_name: "explorer".into(),
        route_id: "deepseek/deepseek-v4".into(),
        allowed_models: vec!["zhipu/glm-5".into(), "moonshot/kimi-k2".into()],
    }]);
    runtime.state_mut().set_input("/agents");
    runtime
        .handle_input_action(InputAction::Submit)
        .expect("agents picker opens");

    let dialog = runtime.state().dialog().expect("dialog");
    assert_eq!(
        dialog.items[0].right_detail.as_deref(),
        Some("zhipu/glm-5 · moonshot/kimi-k2")
    );
}

#[test]
fn expert_allowlist_event_refreshes_the_open_agent_picker() {
    let mut runtime = runtime_with_experts(vec![AvailableExpert {
        agent_name: "explorer".into(),
        route_id: "gpt-5.5".into(),
        allowed_models: Vec::new(),
    }]);
    runtime.state_mut().set_input("/agents");
    runtime
        .handle_input_action(InputAction::Submit)
        .expect("agents picker opens");

    runtime.apply_session_transport_event(SessionTransportEvent::ExpertAllowedModelsChanged {
        agent_name: "explorer".into(),
        model_ids: vec!["zhipu/glm-5".into()],
    });

    let dialog = runtime.state().dialog().expect("dialog");
    assert_eq!(dialog.kind, DialogKind::AgentPicker);
    assert_eq!(dialog.items[0].right_detail.as_deref(), Some("zhipu/glm-5"));
}

#[test]
fn clipboard_image_becomes_a_png_attachment_without_inserting_text() {
    use base64::{Engine as _, engine::general_purpose::STANDARD};

    let mut runtime = runtime();
    runtime.state_mut().set_input("describe ");
    let pixels = vec![255, 0, 0, 255, 0, 255, 0, 255];
    runtime
        .apply_clipboard_content(
            Some("image description".into()),
            Some(arboard::ImageData {
                width: 2,
                height: 1,
                bytes: pixels.clone().into(),
            }),
            &[],
        )
        .unwrap();
    let content = runtime.state().composer_content();
    assert_eq!(content.text, "describe [Image 1]");
    assert_eq!(content.attachments.len(), 1);
    let png = STANDARD
        .decode(
            content.attachments[0]
                .data_url
                .strip_prefix("data:image/png;base64,")
                .unwrap(),
        )
        .unwrap();
    let decoded = image::load_from_memory(&png).unwrap().into_rgba8();
    assert_eq!(decoded.dimensions(), (2, 1));
    assert_eq!(decoded.as_raw(), &pixels);
    assert!(!runtime.state().quit_requested);
}

#[test]
fn clipboard_large_text_is_one_token_and_never_submits_commands() {
    let mut runtime = runtime();
    let paste = "中文😀\r\n/quit\r\n\r\n".repeat(20_000);
    let expected = paste.replace("\r\n", "\n");
    runtime
        .apply_clipboard_content(Some(paste), None, &[])
        .unwrap();
    assert_eq!(runtime.state().composer_tokens.len(), 1);
    assert_eq!(runtime.state().input_buffer.chars().count(), 1);
    assert_eq!(runtime.state().composer_content().text, expected);
    assert!(!runtime.state().quit_requested);
}

#[test]
fn invalid_clipboard_image_does_not_change_the_composer() {
    let mut runtime = runtime();
    runtime.state_mut().set_input("keep draft");
    assert!(
        runtime
            .apply_clipboard_content(
                None,
                Some(arboard::ImageData {
                    width: 2,
                    height: 2,
                    bytes: vec![0; 3].into(),
                }),
                &[],
            )
            .is_err()
    );
    assert_eq!(runtime.state().input_buffer, "keep draft");
    assert!(runtime.state().composer_content().attachments.is_empty());
}

fn temp_clipboard_dir() -> PathBuf {
    let directory = std::env::temp_dir().join(format!(
        "letcode-clipboard-files-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("time ok")
            .as_nanos()
    ));
    std::fs::create_dir_all(&directory).expect("temp dir");
    directory
}

#[test]
fn clipboard_files_become_attachments() {
    let directory = temp_clipboard_dir();
    let image_path = directory.join("shot.png");
    image::RgbaImage::from_pixel(2, 1, image::Rgba([10, 20, 30, 255]))
        .save(&image_path)
        .expect("write png");
    let notes_path = directory.join("notes.txt");
    std::fs::write(&notes_path, "plain notes").expect("write notes");

    let mut runtime = runtime();
    runtime.state_mut().set_input("describe ");
    runtime
        .apply_clipboard_content(
            None,
            None,
            &[
                image_path.clone(),
                notes_path,
                directory.join("missing.png"),
            ],
        )
        .unwrap();

    let content = runtime.state().composer_content();
    assert_eq!(content.text, "describe [Image 1][File 1]");
    assert_eq!(content.attachments.len(), 2);
    assert_eq!(content.attachments[0].label, "shot.png");
    assert_eq!(content.attachments[0].mime, "image/png");
    assert!(
        content.attachments[0]
            .data_url
            .starts_with("data:image/png;base64,")
    );
    assert_eq!(content.attachments[1].label, "notes.txt");
    assert_eq!(content.attachments[1].mime, "text/plain");

    std::fs::remove_dir_all(&directory).ok();
}

#[test]
fn dropped_file_paths_become_attachments() {
    let directory = temp_clipboard_dir();
    let notes_path = directory.join("my notes.txt");
    std::fs::write(&notes_path, "notes").expect("write notes");
    let pdf_path = directory.join("spec.pdf");
    std::fs::write(&pdf_path, b"%PDF-1.4\n").expect("write pdf");

    let mut runtime = runtime();
    let dropped = format!("'{}' \"{}\" ", notes_path.display(), pdf_path.display());
    assert!(runtime.paste_text(dropped).unwrap().is_none());

    let content = runtime.state().composer_content();
    assert_eq!(content.text, "[File 1][File 2]");
    assert_eq!(content.attachments[0].label, "my notes.txt");
    assert_eq!(content.attachments[1].mime, "application/pdf");

    std::fs::remove_dir_all(&directory).ok();
}

#[test]
fn dropped_paths_that_cannot_be_attached_paste_as_text() {
    let directory = temp_clipboard_dir();
    let archive_path = directory.join("bundle.zip");
    std::fs::write(&archive_path, b"PK").expect("write zip");
    let missing = directory.join("missing.txt");

    for text in [
        archive_path.display().to_string(),
        missing.display().to_string(),
        "notes.txt".to_string(),
    ] {
        let mut runtime = runtime();
        runtime.paste_text(text.clone()).unwrap();
        assert!(runtime.state().composer_tokens.is_empty());
        assert_eq!(runtime.state().input_buffer, text);
    }

    std::fs::remove_dir_all(&directory).ok();
}

#[test]
fn clipboard_image_files_take_precedence_over_their_paths_as_text() {
    let directory = temp_clipboard_dir();
    let image_path = directory.join("diagram.png");
    image::RgbaImage::from_pixel(1, 1, image::Rgba([1, 2, 3, 255]))
        .save(&image_path)
        .expect("write png");
    let path_text = image_path.to_string_lossy().into_owned();

    let mut runtime = runtime();
    runtime
        .apply_clipboard_content(
            Some(path_text.clone()),
            None,
            std::slice::from_ref(&image_path),
        )
        .unwrap();

    let content = runtime.state().composer_content();
    assert_eq!(content.attachments.len(), 1);
    assert_eq!(content.attachments[0].label, "diagram.png");
    assert_eq!(content.text, "[Image 1]");
    assert!(!content.text.contains(&path_text));

    std::fs::remove_dir_all(&directory).ok();
}

#[test]
fn clipboard_paste_choice_follows_context_and_available_content() {
    for (context, has_image, has_text, expected) in [
        (
            ClipboardPasteContext::Composer,
            true,
            true,
            ClipboardPasteChoice::Image,
        ),
        (
            ClipboardPasteContext::Composer,
            false,
            true,
            ClipboardPasteChoice::Image,
        ),
        (
            ClipboardPasteContext::Composer,
            true,
            false,
            ClipboardPasteChoice::Text,
        ),
        (
            ClipboardPasteContext::Composer,
            false,
            false,
            ClipboardPasteChoice::None,
        ),
        (
            ClipboardPasteContext::Dialog,
            true,
            true,
            ClipboardPasteChoice::Text,
        ),
        (
            ClipboardPasteContext::Dialog,
            false,
            true,
            ClipboardPasteChoice::None,
        ),
        (
            ClipboardPasteContext::Question,
            true,
            true,
            ClipboardPasteChoice::Text,
        ),
        (
            ClipboardPasteContext::Question,
            false,
            true,
            ClipboardPasteChoice::None,
        ),
        (
            ClipboardPasteContext::Permission,
            true,
            true,
            ClipboardPasteChoice::Text,
        ),
        (
            ClipboardPasteContext::Permission,
            false,
            true,
            ClipboardPasteChoice::None,
        ),
    ] {
        assert_eq!(
            choose_clipboard_paste(context, has_image, has_text),
            expected,
            "{context:?} image={has_image} text={has_text}"
        );
    }
}

#[test]
fn mcp_toggle_is_deferred_while_a_turn_is_running() {
    let mut runtime = runtime();
    runtime
        .state_mut()
        .set_mcp_servers(vec![crate::tool::mcp::McpServerCatalogEntry {
            name: "docs".into(),
            enabled: true,
            status: crate::tool::mcp::McpServerStatus::online_for_test(1),
        }]);
    runtime.show_mcp_dialog().expect("opens picker");
    runtime.session_turn_active = true;

    let command = runtime
        .handle_input_action(InputAction::DialogToggle)
        .expect("toggle is deferred");

    assert_eq!(
        command,
        Some(RuntimeCommand::ToggleMcpServer("docs".into()))
    );
    assert!(!runtime.state().mcp_updating.contains("docs"));
}

#[test]
fn mcp_toggle_is_rejected_while_the_server_is_updating() {
    let mut runtime = runtime();
    runtime
        .state_mut()
        .set_mcp_servers(vec![crate::tool::mcp::McpServerCatalogEntry {
            name: "docs".into(),
            enabled: true,
            status: crate::tool::mcp::McpServerStatus::online_for_test(1),
        }]);
    runtime.show_mcp_dialog().expect("opens picker");

    let first_command = runtime
        .handle_input_action(InputAction::DialogToggle)
        .expect("toggle submitted");
    assert!(!runtime.state().mcp_updating.contains("docs"));
    runtime.apply_session_transport_event(SessionTransportEvent::McpServerUpdating {
        name: "docs".into(),
        updating: true,
    });
    let second_command = runtime
        .handle_input_action(InputAction::DialogToggle)
        .expect("duplicate toggle is rejected");

    assert_eq!(
        first_command,
        Some(RuntimeCommand::ToggleMcpServer("docs".into()))
    );
    assert_eq!(second_command, None);
    assert!(runtime.state().mcp_updating.contains("docs"));
    assert!(matches!(
        runtime.state().dialog(),
        Some(dialog) if dialog.kind == DialogKind::McpPicker
    ));
}

#[test]
fn submit_question_with_dropped_receiver_clears_ui_without_error() {
    let mut runtime = runtime();
    let (tx, rx) = oneshot::channel();
    drop(rx);
    runtime.apply_session_transport_event(question_event(&runtime.manager, tx, None));

    assert!(
        runtime
            .handle_input_action(InputAction::QuestionPickOption(1))
            .is_ok()
    );
    assert!(runtime.state().pending_question.is_none());
}

#[tokio::test]
async fn cancel_question_delivers_cancellation() {
    let mut runtime = runtime();
    let (tx, rx) = oneshot::channel();
    runtime.apply_session_transport_event(question_event(&runtime.manager, tx, None));

    runtime
        .handle_input_action(InputAction::QuestionCancel)
        .expect("cancel succeeds");

    assert_eq!(
        rx.await.expect("cancellation received"),
        Err("question dismissed by user".into())
    );
    assert!(runtime.state().pending_question.is_none());
}

#[test]
fn history_tree_acceptance_rechecks_pending_running_queued_question_and_inflight_state() {
    for state in ["running", "permission", "queued", "question", "inflight"] {
        let mut runtime = runtime();
        runtime.state_mut().open_dialog(DialogState::new(
            DialogKind::HistoryTree,
            "Session history",
            None,
            vec![DialogItem::new("entry-1", "You: first", None)],
        ));
        match state {
            "running" => runtime.session_turn_active = true,
            "permission" => {
                let (reply_tx, _reply_rx) = oneshot::channel();
                runtime.apply_session_transport_event(SessionTransportEvent::PermissionRequested {
                    event: PermissionRequestEvent::new("call-1", "shell__exec", "Run command"),
                    id: runtime.manager.test_permission(reply_tx, false),
                });
            }
            "queued" => runtime
                .queued_prompts
                .push_back(UserMessageSubmission::from("queued")),
            "question" => {
                let (reply_tx, _reply_rx) = oneshot::channel();
                runtime.apply_session_transport_event(question_event(
                    &runtime.manager,
                    reply_tx,
                    None,
                ));
            }
            "inflight" => runtime
                .queued_prompt_lifecycle
                .accept(UserMessageSubmission::from("inflight")),
            _ => unreachable!(),
        }

        assert_eq!(
            runtime
                .handle_dialog_accept()
                .expect("accept history dialog"),
            None,
            "{state} state must reject navigation"
        );
        assert!(!runtime.state().dialog_is_open());
    }
}

#[test]
fn matching_child_stream_event_updates_child_view_without_touching_parent() {
    let mut runtime = runtime();
    runtime.state_mut().replace_child_timeline_from_records(
        &[],
        "parent-session",
        "child-session",
        "explorer",
        0,
        1,
        1,
    );

    runtime.apply_session_transport_event(SessionTransportEvent::ChildSessionEvent {
        child_session_id: "child-session".into(),
        agent_name: None,
        parent_tool_call_id: None,
        event: SessionEvent::AssistantDelta(crate::tui::events::AssistantDeltaEvent::new("hello")),
    });

    assert!(runtime.state().timeline.items().is_empty());
    assert!(matches!(
        runtime.state().active_timeline().items().last(),
        Some(crate::tui::TimelineItem::Assistant(message)) if message.text == "hello"
    ));
}

#[test]
fn non_matching_child_stream_event_does_not_mutate_current_view() {
    let mut runtime = runtime();
    runtime.state_mut().replace_child_timeline_from_records(
        &[],
        "parent-session",
        "child-session",
        "explorer",
        0,
        1,
        1,
    );

    runtime.apply_session_transport_event(SessionTransportEvent::ChildSessionEvent {
        child_session_id: "other-child".into(),
        agent_name: None,
        parent_tool_call_id: None,
        event: SessionEvent::AssistantDelta(crate::tui::events::AssistantDeltaEvent::new("hello")),
    });

    assert!(runtime.state().timeline.items().is_empty());
    assert!(runtime.state().active_timeline().items().is_empty());
}

#[test]
fn child_interrupted_event_updates_child_view_without_touching_parent() {
    let mut runtime = runtime();
    runtime.state_mut().phase = AppPhase::Running;
    runtime.state_mut().replace_child_timeline_from_records(
        &[],
        "parent-session",
        "child-session",
        "explorer",
        0,
        1,
        1,
    );
    runtime
        .state_mut()
        .set_child_view_phase_for_test(AppPhase::Running);

    runtime.apply_session_transport_event(SessionTransportEvent::ChildSessionEvent {
        child_session_id: "child-session".into(),
        agent_name: None,
        parent_tool_call_id: None,
        event: SessionEvent::Interrupted,
    });

    assert_eq!(
        runtime.state().child_view_phase(),
        Some(AppPhase::Completed)
    );
    assert_eq!(runtime.state().phase, AppPhase::Running);
    assert!(runtime.state().timeline.items().is_empty());
    assert!(runtime.state().toast().is_none());
}

#[test]
fn agent_model_picker_multiselect_confirms_and_returns_to_agent_picker() {
    let mut runtime = runtime_with_experts(vec![AvailableExpert {
        agent_name: "explorer".into(),
        route_id: "gpt-5.5".into(),
        allowed_models: vec!["gpt-5.5".into()],
    }]);
    runtime.state_mut().set_input("/agents");

    assert_eq!(
        runtime
            .handle_input_action(InputAction::Submit)
            .expect("agents picker opens"),
        None
    );
    assert!(matches!(
        runtime.state().dialog(),
        Some(dialog) if dialog.kind == DialogKind::AgentPicker
    ));

    runtime
        .handle_input_action(InputAction::DialogAccept)
        .expect("expert model picker opens");
    assert!(matches!(
        runtime.state().dialog(),
        Some(dialog)
            if matches!(dialog.kind, DialogKind::ExpertModelPicker(ref name) if name == "explorer")
                && dialog.items.first().is_some_and(|item| item.checked)
    ));

    runtime
        .handle_input_action(InputAction::DialogToggle)
        .expect("toggle allowed model");
    let command = runtime
        .handle_input_action(InputAction::DialogAccept)
        .expect("confirm allowed models");

    assert_eq!(
        command,
        Some(RuntimeCommand::SetExpertAllowedModels {
            fallback_to_main: None,
            agent_name: "explorer".into(),
            model_ids: Vec::new(),
        })
    );
    assert!(matches!(
        runtime.state().dialog(),
        Some(dialog)
            if dialog.kind == DialogKind::AgentPicker
                && dialog.selected_item().map(|item| item.id.as_str()) == Some("explorer")
    ));
}

#[test]
fn historian_picker_discards_or_saves_the_fallback_separately_from_models() {
    let mut runtime = runtime_with_experts(vec![AvailableExpert {
        agent_name: "historian".into(),
        route_id: "gpt-5.5".into(),
        allowed_models: vec!["gpt-5.5".into()],
    }]);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("letcode.toml");
    std::fs::write(&path, "[agents.historian]\nfallback_to_main = true\n").unwrap();
    runtime.set_config_path(path);
    runtime.state_mut().set_input("/agents");
    runtime.handle_input_action(InputAction::Submit).unwrap();
    for (action, save) in [
        (InputAction::DialogCancel, false),
        (InputAction::DialogAccept, true),
    ] {
        runtime
            .handle_input_action(InputAction::DialogAccept)
            .unwrap();
        let item = runtime.state().dialog().unwrap().selected_item().unwrap();
        assert_eq!(item.id, "fallback_to_main");
        assert!(item.checked);
        runtime
            .handle_input_action(InputAction::DialogToggle)
            .unwrap();
        let command = runtime.handle_input_action(action).unwrap();
        assert_eq!(
            command,
            save.then(|| RuntimeCommand::SetExpertAllowedModels {
                agent_name: "historian".into(),
                model_ids: vec!["gpt-5.5".into()],
                fallback_to_main: Some(false),
            })
        );
    }
}

#[test]
fn agent_model_picker_escape_discards_changes_and_returns_to_agent_picker() {
    let mut runtime = runtime_with_experts(vec![AvailableExpert {
        agent_name: "explorer".into(),
        route_id: "gpt-5.5".into(),
        allowed_models: vec!["gpt-5.5".into()],
    }]);
    runtime.state_mut().set_input("/agents");
    runtime
        .handle_input_action(InputAction::Submit)
        .expect("agents picker opens");
    runtime
        .handle_input_action(InputAction::DialogAccept)
        .expect("expert model picker opens");
    runtime
        .handle_input_action(InputAction::DialogToggle)
        .expect("toggle draft");
    runtime
        .handle_input_action(InputAction::DialogCancel)
        .expect("return to agents picker");

    assert!(matches!(
        runtime.state().dialog(),
        Some(dialog)
            if dialog.kind == DialogKind::AgentPicker
                && dialog.selected_item().map(|item| item.id.as_str()) == Some("explorer")
    ));
    assert_eq!(runtime.available_experts[0].allowed_models, vec!["gpt-5.5"]);
}

#[test]
fn notice_messages_follow_the_active_language() {
    let mut runtime = runtime();
    runtime
        .state_mut()
        .set_language(Some(crate::tui::i18n::Language::ZhCn));

    runtime.apply_session_transport_event(SessionTransportEvent::Notice(
        NoticeEvent::info("Turn still running").with_message_id(NoticeId::TurnRunning),
    ));
    assert_eq!(
        runtime.state().toast().map(|toast| toast.message.as_str()),
        Some("回合仍在运行")
    );

    runtime.apply_session_transport_event(SessionTransportEvent::Notice(NoticeEvent::info(
        "Turn still running",
    )));
    assert_eq!(
        runtime.state().toast().map(|toast| toast.message.as_str()),
        Some("Turn still running")
    );
}

#[test]
fn mcp_diagnostics_follow_the_active_language() {
    use crate::tui::i18n::Language;

    let cases = [
        (
            NoticeId::McpToolsUnavailable,
            "Could not load tools from MCP server 'search'.\nconnection refused",
            "无法加载 MCP 服务“search”的工具。\nconnection refused",
        ),
        (
            NoticeId::McpServerNotConfigured,
            "No configuration found for MCP server 'search'. Check the MCP settings.",
            "找不到 MCP 服务“search”的配置，请检查 MCP 设置。",
        ),
        (
            NoticeId::McpSettingsSaveFailed,
            "Could not save settings for MCP server 'search'. The change was not applied.\nconnection refused",
            "无法保存 MCP 服务“search”的设置，更改未生效。\nconnection refused",
        ),
        (
            NoticeId::McpToolRegistrationFailed,
            "MCP tool 'mcp__search__query' could not be loaded and is unavailable.\nconnection refused",
            "MCP 工具“mcp__search__query”加载失败，暂时无法调用。\nconnection refused",
        ),
    ];
    let mut runtime = runtime();
    for (message_id, english, chinese) in cases {
        for (language, expected) in [(Language::En, english), (Language::ZhCn, chinese)] {
            runtime.state_mut().set_language(Some(language));
            runtime.apply_session_transport_event(SessionTransportEvent::McpDiagnostic(
                NoticeEvent::new(english, crate::session::NoticeKind::RecoverableError)
                    .with_message_id(message_id)
                    .with_args([
                        ("server", "search"),
                        ("tool", "mcp__search__query"),
                        ("error", "connection refused"),
                    ]),
            ));
            let toast = runtime.state().toast().expect("MCP error notification");
            assert_eq!(toast.kind, ToastKind::Error);
            assert_eq!(toast.message, expected);
        }
    }
}

#[test]
fn error_and_process_issue_messages_follow_the_active_language() {
    fn error_event() -> ErrorEvent {
        let mut error = ErrorEvent::new("raw error")
            .with_message_id(ErrorId::MissingApiKey)
            .with_args([("hint", "run /login")]);
        error.details = Some("trace".into());
        error
    }

    fn issue_event() -> ProcessIssueEvent {
        ProcessIssueEvent {
            message: "raw issue".into(),
            message_id: Some(NoticeId::StreamRecovering),
        }
    }

    fn child_event(event: SessionEvent) -> SessionTransportEvent {
        SessionTransportEvent::ChildSessionEvent {
            child_session_id: "child-session".into(),
            agent_name: Some("explorer".into()),
            parent_tool_call_id: None,
            event,
        }
    }

    fn localized_error(event: SessionTransportEvent) -> ErrorEvent {
        match event {
            SessionTransportEvent::Error(error) => error,
            _ => panic!("expected an error event"),
        }
    }

    fn localized_issue(event: SessionTransportEvent) -> ProcessIssueEvent {
        match event {
            SessionTransportEvent::ProcessIssue(issue) => issue,
            _ => panic!("expected a process issue event"),
        }
    }

    fn localized_child_error(event: SessionTransportEvent) -> ErrorEvent {
        match event {
            SessionTransportEvent::ChildSessionEvent {
                event: SessionEvent::Error(error),
                ..
            } => error,
            _ => panic!("expected a child error event"),
        }
    }

    fn localized_child_issue(event: SessionTransportEvent) -> ProcessIssueEvent {
        match event {
            SessionTransportEvent::ChildSessionEvent {
                event: SessionEvent::ProcessIssue(issue),
                ..
            } => issue,
            _ => panic!("expected a child process issue event"),
        }
    }

    let mut runtime = runtime();
    runtime
        .state_mut()
        .set_language(Some(crate::tui::i18n::Language::ZhCn));

    let error =
        localized_error(runtime.localized_notice(SessionTransportEvent::Error(error_event())));
    assert_eq!(error.message, "当前服务商未配置 API 密钥。run /login");
    assert_eq!(error.details.as_deref(), Some("trace"));

    let child_error = localized_child_error(
        runtime.localized_notice(child_event(SessionEvent::Error(error_event()))),
    );
    assert_eq!(child_error.message, error.message);
    assert_eq!(child_error.details.as_deref(), Some("trace"));

    let issue = localized_issue(
        runtime.localized_notice(SessionTransportEvent::ProcessIssue(issue_event())),
    );
    assert_eq!(
        issue.message,
        "模型响应中断，已保留部分输出，正在继续生成。"
    );

    let child_issue = localized_child_issue(
        runtime.localized_notice(child_event(SessionEvent::ProcessIssue(issue_event()))),
    );
    assert_eq!(child_issue.message, issue.message);

    runtime
        .state_mut()
        .set_language(Some(crate::tui::i18n::Language::En));

    let error =
        localized_error(runtime.localized_notice(SessionTransportEvent::Error(error_event())));
    assert_eq!(
        error.message,
        "No API key is configured for the selected provider. run /login"
    );

    let child_error = localized_child_error(
        runtime.localized_notice(child_event(SessionEvent::Error(error_event()))),
    );
    assert_eq!(child_error.message, error.message);

    let issue = localized_issue(
        runtime.localized_notice(SessionTransportEvent::ProcessIssue(issue_event())),
    );
    assert_eq!(
        issue.message,
        "The model response was interrupted. Partial output was preserved; continuing generation."
    );

    let child_issue = localized_child_issue(
        runtime.localized_notice(child_event(SessionEvent::ProcessIssue(issue_event()))),
    );
    assert_eq!(child_issue.message, issue.message);

    let plain = localized_error(
        runtime.localized_notice(SessionTransportEvent::Error(ErrorEvent::new("raw error"))),
    );
    assert_eq!(plain.message, "raw error");
}

#[test]
fn running_turn_opens_session_setting_dialogs() {
    for command_text in ["/model", "/agents", "/permission", "/reasoning"] {
        let mut runtime = runtime();
        runtime.session_turn_active = true;
        runtime.state_mut().phase = AppPhase::Running;
        runtime.state_mut().set_input(command_text);

        let command = runtime
            .handle_input_action(InputAction::Submit)
            .expect("dialog command succeeds");

        assert_eq!(command, None, "{command_text}");
        assert!(runtime.state().dialog_is_open(), "{command_text}");
        assert_eq!(runtime.state().input_buffer, "", "{command_text}");
    }
}

#[test]
fn display_command_is_available_during_active_turn_and_child_view() {
    let mut runtime = runtime();
    runtime.session_turn_active = true;
    runtime.state_mut().phase = AppPhase::Running;
    runtime.state_mut().set_input("/display compact");

    assert_eq!(
        runtime
            .handle_input_action(InputAction::Submit)
            .expect("active turn accepts local display command"),
        None
    );
    assert_eq!(runtime.state().display_mode, DisplayMode::Compact);

    runtime.state_mut().replace_child_timeline_from_records(
        &[],
        "parent-session",
        "child-session",
        "explorer",
        0,
        1,
        1,
    );
    runtime.state_mut().set_input("/display full");
    assert_eq!(
        runtime
            .handle_input_action(InputAction::Submit)
            .expect("child view accepts local display command"),
        None
    );
    assert_eq!(runtime.state().display_mode, DisplayMode::Full);
}

#[test]
fn reasoning_shortcut_waits_for_backend_confirmation() {
    let mut runtime = runtime();
    let previous = runtime.state().reasoning_effort_label.clone();

    assert!(matches!(
        runtime
            .handle_input_action(InputAction::CycleReasoningEffort)
            .expect("reasoning shortcut succeeds"),
        Some(RuntimeCommand::SetReasoningEffort(_))
    ));
    assert_eq!(runtime.state().reasoning_effort_label, previous);
}

#[test]
fn queued_settings_keep_order_across_identical_changes_and_failures() {
    let mut runtime = runtime();
    let safe = SessionQueueItem::Setting(Arc::new(SessionSetting::SetPermissionMode(
        PermissionMode::Safe,
    )));
    let changes = vec![
        safe.clone(),
        SessionQueueItem::Prompt(Arc::new(UserMessageSubmission::from("next"))),
        SessionQueueItem::Setting(Arc::new(SessionSetting::SetPermissionMode(
            PermissionMode::Auto,
        ))),
        SessionQueueItem::Configuration,
        safe,
    ];
    runtime.apply_session_transport_event(SessionTransportEvent::QueueChanged(Arc::new(
        changes.clone(),
    )));
    assert!(
        runtime
            .state()
            .pending_queue
            .ends_with("/permission safe → “next” → /permission auto → /config → /permission safe")
    );
    runtime.apply_session_transport_event(SessionTransportEvent::SettingChangeFailed {
        command: RuntimeCommand::SetPermissionMode(PermissionMode::Safe),
    });
    runtime.apply_session_transport_event(SessionTransportEvent::QueueChanged(Arc::new(
        changes[1..].to_vec(),
    )));
    assert_eq!(runtime.state().permission_mode_label, "default");
    assert!(
        runtime
            .state()
            .pending_queue
            .ends_with("“next” → /permission auto → /config → /permission safe")
    );
    runtime.show_permission_dialog().unwrap();
    assert_eq!(runtime.state().dialog().unwrap().selected, 0);
}

#[test]
fn parent_view_refresh_preserves_pending_setting_projection() {
    let mut runtime = runtime();
    runtime.apply_session_transport_event(SessionTransportEvent::QueueChanged(Arc::new(vec![
        SessionQueueItem::Setting(Arc::new(SessionSetting::SetReasoningEffort(
            ModelReasoningEffort::High,
        ))),
    ])));

    runtime.apply_session_transport_event(SessionTransportEvent::ParentSessionViewed {
        session_id: "parent-session".into(),
        branch_id: ROOT_CONTEXT_BRANCH_ID.into(),
        records: vec![],
        model_id: None,
        token_usage: None,
        runtime_context: event_context("parent-session", 1),
    });

    assert_eq!(
        runtime.current_reasoning_effort(),
        Some(ModelReasoningEffort::High)
    );
    assert!(runtime.state().pending_queue.ends_with("/reasoning high"));
}

#[test]
fn parent_view_refresh_without_usage_preserves_confirmed_parent_state() {
    for model_id in [None, Some("gpt-5.5".into())] {
        let mut runtime = runtime();
        runtime
            .state_mut()
            .set_token_usage(TokenUsageEvent::with_breakdown(700, 1_000, 600, 100, 0).into());
        runtime.state_mut().set_output_token_rate(Some(60));
        runtime
            .state_mut()
            .set_reasoning_effort_label(Some("high".into()));
        runtime.apply_session_transport_event(SessionTransportEvent::ChildSessionViewed {
            parent_session_id: "parent-session".into(),
            child_session_id: "child-session".into(),
            agent_name: "explorer".into(),
            index: 0,
            total: 1,
            pool_ordinal: 1,
            in_progress_assistant_text: None,
            records: vec![],
            runtime_context: event_context("child-session", 1),
        });

        runtime.apply_session_transport_event(SessionTransportEvent::ParentSessionViewed {
            session_id: "parent-session".into(),
            branch_id: ROOT_CONTEXT_BRANCH_ID.into(),
            records: vec![],
            model_id,
            token_usage: None,
            runtime_context: event_context("parent-session", 1),
        });

        assert_eq!(
            runtime
                .state()
                .active_model_token_usage()
                .map(|usage| (usage.used_tokens, usage.context_window_tokens)),
            Some((700, 1_000))
        );
        assert_eq!(runtime.state().active_output_token_rate(), Some(60));
        assert_eq!(
            runtime.state().reasoning_effort_label.as_deref(),
            Some("high")
        );
    }
}

#[test]
fn running_turn_blocks_exit_and_quit_commands() {
    for command_text in ["exit", "quit", "/exit", "/quit"] {
        let mut runtime = runtime();
        runtime.apply_session_transport_event(SessionTransportEvent::TurnStarted);
        runtime.state_mut().set_input(command_text);

        let command = runtime
            .handle_input_action(InputAction::Submit)
            .expect("command is blocked while running");

        assert_eq!(command, None, "{command_text}");
        assert!(!runtime.state().quit_requested, "{command_text}");
        assert_eq!(runtime.queued_prompts.len(), 0, "{command_text}");
        assert!(runtime.submitted_prompts().is_empty(), "{command_text}");
        assert_eq!(runtime.state().input_buffer, command_text, "{command_text}");
    }
}

#[test]
fn redaction_preparation_only_blocks_prompt_submission() {
    for command in ["/help", "/exit", "/redact"] {
        assert!(
            !redaction_blocks_prompt(true, &parse_command(command)),
            "{command}"
        );
    }
    assert!(redaction_blocks_prompt(true, &parse_command("hello")));
    assert!(!redaction_blocks_prompt(false, &parse_command("hello")));
}

#[test]
fn double_escape_confirms_running_turn_interrupt() {
    let mut runtime = runtime();
    runtime.apply_session_transport_event(SessionTransportEvent::TurnFinished {
        outcome: TurnOutcome::Interrupted,
    });
    runtime.state.phase = AppPhase::Running;
    assert!(!runtime.engine_turn_is_active());

    runtime.apply_session_transport_event(SessionTransportEvent::TurnStarted);
    assert!(runtime.engine_turn_is_active());
    assert_eq!(runtime.state.phase, AppPhase::Running);
    assert!(runtime.state.timeline.items().is_empty());

    let first = runtime
        .handle_input_action(InputAction::Interrupt)
        .expect("first interrupt hint succeeds");
    assert_eq!(first, None);

    let second = runtime
        .handle_input_action(InputAction::Interrupt)
        .expect("second interrupt returns command");
    assert_eq!(second, Some(RuntimeCommand::Interrupt));

    runtime.apply_session_transport_event(SessionTransportEvent::ToolStarted(
        ToolStartedEvent::new("call-1", "shell__exec", "run ls"),
    ));
    assert_eq!(runtime.state.active_tool_call_id.as_deref(), Some("call-1"));
    runtime.state.set_input("follow up");
    assert!(matches!(
        runtime.handle_input_action(InputAction::Submit).unwrap(),
        Some(RuntimeCommand::SubmitPrompt(prompt)) if prompt.text() == "follow up"
    ));
    assert_eq!(runtime.queued_prompts.len(), 1);
}

#[test]
fn background_children_do_not_hold_parent_turn_open() {
    for outcome in [TurnOutcome::Completed, TurnOutcome::Interrupted] {
        let mut runtime = runtime();
        runtime.apply_session_transport_event(SessionTransportEvent::TurnStarted);
        runtime.apply_session_transport_event(SessionTransportEvent::ChildSessionEvent {
            child_session_id: "background-child".into(),
            agent_name: Some("explorer".into()),
            parent_tool_call_id: None,
            event: SessionEvent::UserMessage(UserMessageEvent::new("background work")),
        });
        runtime.apply_session_transport_event(SessionTransportEvent::TurnFinished { outcome });

        assert!(!runtime.engine_turn_is_active());
        assert!(runtime.state.has_running_child_session());
        assert_eq!(runtime.state.phase, AppPhase::Completed);
        assert_eq!(
            runtime.handle_input_action(InputAction::Interrupt).unwrap(),
            None
        );
        assert_eq!(
            runtime.handle_input_action(InputAction::Interrupt).unwrap(),
            Some(RuntimeCommand::Interrupt)
        );
        assert!(!runtime.engine_turn_is_active());

        runtime.state.set_input("next prompt");
        assert!(matches!(
            runtime.handle_input_action(InputAction::Submit).unwrap(),
            Some(RuntimeCommand::SubmitPrompt(prompt)) if prompt.text() == "next prompt"
        ));
        assert!(runtime.queued_prompts.is_empty());
    }
}

#[test]
fn failed_turn_releases_history_navigation_after_turn_finished() {
    let mut runtime = runtime();
    runtime.apply_session_transport_event(SessionTransportEvent::TurnStarted);
    runtime.apply_session_transport_event(SessionTransportEvent::Error(ErrorEvent::new(
        "model Http failure during Transport (status 400), code http_status, retry hint Never",
    )));
    assert!(runtime.engine_turn_is_active());

    runtime.apply_session_transport_event(SessionTransportEvent::TurnFinished {
        outcome: TurnOutcome::Failed,
    });

    assert!(!runtime.engine_turn_is_active());
    assert_eq!(runtime.state().phase, AppPhase::Error);

    runtime.state_mut().set_input("/tree");
    assert!(matches!(
        runtime.handle_input_action(InputAction::Submit).unwrap(),
        Some(RuntimeCommand::ShowHistoryTree)
    ));
}

fn timeline_has_streaming_reasoning(runtime: &TuiRuntime) -> bool {
    runtime
        .state()
        .timeline
        .items()
        .iter()
        .any(|item| matches!(item, TimelineItem::Reasoning(reasoning) if reasoning.streaming))
}

fn timeline_assistant_text(runtime: &TuiRuntime) -> String {
    runtime
        .state()
        .timeline
        .items()
        .iter()
        .filter_map(|item| match item {
            TimelineItem::Assistant(message) => Some(message.text.as_str()),
            _ => None,
        })
        .collect()
}

#[test]
fn second_escape_stops_pacing_and_seals_reasoning_before_interrupt() {
    let mut runtime = runtime();
    runtime.session_turn_active = true;
    runtime.state.phase = AppPhase::Running;
    runtime
        .state_mut()
        .apply_event(SessionEvent::ReasoningDelta(ReasoningDeltaEvent::new(
            "reasoning-1",
            "thinking",
        )));
    runtime.consume_session_transport_event(SessionTransportEvent::AssistantDelta(
        AssistantDeltaEvent::new("streamed text"),
    ));

    assert!(!runtime.assistant_typewriters.is_empty());
    assert!(timeline_has_streaming_reasoning(&runtime));

    let first = runtime
        .handle_input_action(InputAction::Interrupt)
        .expect("first esc succeeds");
    assert_eq!(first, None);

    let second = runtime
        .handle_input_action(InputAction::Interrupt)
        .expect("second esc confirms");
    assert_eq!(second, Some(RuntimeCommand::Interrupt));

    assert!(runtime.assistant_typewriters.is_empty());
    assert!(!timeline_has_streaming_reasoning(&runtime));

    let revealed = timeline_assistant_text(&runtime);
    assert_eq!(revealed, "streamed text");
    runtime.advance_assistant_typewriter_by(Duration::from_secs(2));
    assert_eq!(timeline_assistant_text(&runtime), revealed);
}

#[test]
fn real_interrupted_after_second_escape_is_idempotent() {
    let mut runtime = runtime();
    runtime.session_turn_active = true;
    runtime.state.phase = AppPhase::Running;
    runtime
        .state_mut()
        .apply_event(SessionEvent::ReasoningDelta(ReasoningDeltaEvent::new(
            "reasoning-1",
            "thinking",
        )));
    runtime.consume_session_transport_event(SessionTransportEvent::AssistantDelta(
        AssistantDeltaEvent::new("streamed text"),
    ));

    runtime
        .handle_input_action(InputAction::Interrupt)
        .expect("first esc succeeds");
    let second = runtime
        .handle_input_action(InputAction::Interrupt)
        .expect("second esc confirms");
    assert_eq!(second, Some(RuntimeCommand::Interrupt));

    let items_before = runtime.state().timeline.items().len();
    let text_before = timeline_assistant_text(&runtime);

    runtime.apply_session_transport_event(SessionTransportEvent::TurnFinished {
        outcome: TurnOutcome::Interrupted,
    });

    assert_eq!(runtime.state().phase, AppPhase::Completed);
    assert!(runtime.assistant_typewriters.is_empty());
    assert!(!timeline_has_streaming_reasoning(&runtime));
    assert_eq!(runtime.state().timeline.items().len(), items_before);
    assert_eq!(timeline_assistant_text(&runtime), text_before);
}

#[test]
fn ctrl_c_arms_interrupt_confirmation_while_turn_is_running() {
    let mut runtime = runtime();
    runtime.apply_session_transport_event(SessionTransportEvent::TurnStarted);

    let first = runtime
        .handle_input_action(InputAction::Quit)
        .expect("first ctrl-c hint succeeds");
    assert_eq!(first, None);
    assert!(!runtime.state().quit_requested);

    let second = runtime
        .handle_input_action(InputAction::Quit)
        .expect("second ctrl-c returns interrupt");
    assert_eq!(second, Some(RuntimeCommand::Interrupt));
    assert!(!runtime.state().quit_requested);
}

#[test]
fn ctrl_c_quits_once_the_session_is_idle() {
    let mut runtime = runtime();

    let command = runtime
        .handle_input_action(InputAction::Quit)
        .expect("idle ctrl-c quits");
    assert_eq!(command, None);
    assert!(runtime.state().quit_requested);
}

#[test]
fn reused_child_session_becomes_interruptible_again() {
    let mut runtime = runtime();
    let terminal_event = |event| SessionTransportEvent::ChildSessionEvent {
        child_session_id: "child-session".into(),
        agent_name: Some("explorer".into()),
        parent_tool_call_id: None,
        event,
    };

    runtime.apply_session_transport_event(terminal_event(SessionEvent::Done));
    assert!(!runtime.state().has_running_child_session());
    runtime.apply_session_transport_event(terminal_event(SessionEvent::UserMessage(
        UserMessageEvent::new("new turn"),
    )));
    assert!(runtime.state().has_running_child_session());
}

#[test]
fn ctrl_c_quits_when_only_a_stale_child_session_phase_is_running() {
    let mut runtime = runtime();
    runtime.apply_session_transport_event(SessionTransportEvent::ChildSessionViewed {
        parent_session_id: "parent-session".into(),
        child_session_id: "child-session".into(),
        agent_name: "explorer".into(),
        index: 0,
        total: 1,
        pool_ordinal: 1,
        in_progress_assistant_text: None,
        records: vec![],
        runtime_context: event_context("child-session", 1),
    });
    runtime
        .state_mut()
        .set_child_view_phase_for_test(AppPhase::Running);
    assert!(runtime.state().has_running_child_session());

    let command = runtime
        .handle_input_action(InputAction::Quit)
        .expect("ctrl-c quits the idle engine");
    assert_eq!(command, None);
    assert!(runtime.state().quit_requested);
}

#[test]
fn interrupt_confirmation_survives_tick() {
    let mut runtime = runtime();
    runtime.apply_session_transport_event(SessionTransportEvent::TurnStarted);

    assert_eq!(
        runtime
            .handle_input_action(InputAction::Interrupt)
            .expect("first interrupt hint succeeds"),
        None
    );
    runtime
        .handle_input_action(InputAction::Tick)
        .expect("tick succeeds");

    let second = runtime
        .handle_input_action(InputAction::Interrupt)
        .expect("second interrupt still confirms");
    assert_eq!(second, Some(RuntimeCommand::Interrupt));
}

#[test]
fn interrupt_uses_runner_active_after_non_terminal_error() {
    let mut runtime = runtime();
    runtime.session_turn_active = true;
    runtime.state.phase = AppPhase::Running;
    runtime.state_mut().set_input("follow up");
    runtime
        .handle_input_action(InputAction::Submit)
        .expect("queue succeeds");

    runtime.apply_session_transport_event(SessionTransportEvent::Error(ErrorEvent::new(
        "failed to view child transcript",
    )));
    assert_eq!(runtime.state().phase, AppPhase::Running);

    let first = runtime
        .handle_input_action(InputAction::Interrupt)
        .expect("first interrupt hint succeeds");
    assert_eq!(first, None);

    let second = runtime
        .handle_input_action(InputAction::Interrupt)
        .expect("second interrupt returns command");
    assert_eq!(second, Some(RuntimeCommand::Interrupt));
}

#[test]
fn interrupted_session_transport_event_returns_to_prompt_ready_state() {
    let mut runtime = runtime();
    runtime.state.phase = AppPhase::Running;

    runtime.apply_session_transport_event(SessionTransportEvent::TurnFinished {
        outcome: TurnOutcome::Interrupted,
    });

    assert_eq!(runtime.state().phase, AppPhase::Completed);

    assert!(runtime.state().pending_permission.is_none());
}

#[test]
fn interrupted_clears_only_its_progress_toast() {
    let mut runtime = runtime();
    runtime.state.phase = AppPhase::Running;
    runtime
        .state_mut()
        .show_toast("Setting changed; preference not saved", ToastKind::Info);

    runtime.apply_session_transport_event(SessionTransportEvent::TurnFinished {
        outcome: TurnOutcome::Interrupted,
    });

    assert_eq!(
        runtime.state().toast().map(|toast| toast.message.as_str()),
        Some("Setting changed; preference not saved")
    );
}

#[test]
fn queued_and_visible_cancellations_preserve_the_current_edit_until_it_ends() {
    let mut runtime = runtime();
    let (tx, _rx) = oneshot::channel();
    let request = sample_question_request(false);
    let active = runtime.manager.test_question(tx, &request);
    runtime.apply_session_transport_event(SessionTransportEvent::ChildQuestionRequested {
        child_session_id: "child".into(),
        request,
        id: active,
    });
    runtime
        .handle_input_action(InputAction::QuestionPrevOption)
        .unwrap();
    runtime
        .handle_input_action(InputAction::QuestionActivate)
        .unwrap();
    runtime
        .handle_input_action(InputAction::QuestionInsert('x'))
        .unwrap();
    let question = runtime.state().pending_question.clone().unwrap();
    assert_eq!(question.questions[0].custom_edit_text, "x");
    let (tx, _rx) = oneshot::channel();
    let queued = runtime.manager.test_permission(tx, false);
    runtime.apply_session_transport_event(SessionTransportEvent::PermissionRequested {
        event: PermissionRequestEvent::new("call", "shell__exec", "first"),
        id: queued,
    });
    let (tx, mut rx) = oneshot::channel();
    runtime.apply_session_transport_event(SessionTransportEvent::PermissionRequested {
        event: PermissionRequestEvent::new("call", "shell__exec", "next"),
        id: runtime.manager.test_permission(tx, false),
    });
    runtime.apply_session_transport_event(SessionTransportEvent::InteractionEnded {
        id: queued,
        outcome: InteractionOutcome::Cancelled,
    });
    runtime.apply_session_transport_event(SessionTransportEvent::TurnFinished {
        outcome: TurnOutcome::Interrupted,
    });
    runtime.apply_session_transport_event(SessionTransportEvent::TurnStarted);
    runtime.apply_session_transport_event(SessionTransportEvent::UserMessage(
        UserMessageEvent::new("next turn"),
    ));
    assert_eq!(runtime.state().pending_question.as_ref(), Some(&question));
    assert!(runtime.state().pending_permission.is_none());
    let ended = SessionTransportEvent::InteractionEnded {
        id: active,
        outcome: InteractionOutcome::Cancelled,
    };
    runtime.apply_session_transport_event(ended.clone());
    runtime.apply_session_transport_event(ended);
    assert!(runtime.state().pending_question.is_none());
    assert_eq!(
        runtime.state().pending_permission.as_ref().unwrap().summary,
        "next"
    );
    runtime
        .handle_input_action(InputAction::DenyPermission)
        .unwrap();
    assert_eq!(rx.try_recv().unwrap(), PermissionResponse::Deny);
    assert_eq!(runtime.state().phase, AppPhase::Running);
}

#[test]
fn permission_prompt_requires_double_esc_to_interrupt() {
    let mut runtime = runtime();
    runtime.session_turn_active = true;
    runtime
        .state_mut()
        .apply_event(SessionEvent::PermissionRequested(
            crate::tui::events::PermissionRequestEvent::new("call-1", "shell__exec", "run ls"),
        ));

    let first = runtime
        .handle_input_action(InputAction::Interrupt)
        .expect("first esc succeeds");
    assert_eq!(first, None);

    assert!(runtime.state().pending_permission.is_some());

    let second = runtime
        .handle_input_action(InputAction::Interrupt)
        .expect("second esc succeeds");
    assert_eq!(second, Some(RuntimeCommand::Interrupt));
}

#[test]
fn child_transcript_view_blocks_parent_mutating_submit_paths() {
    for input in [
        "ask the parent agent",
        "@explorer inspect src/agent.rs",
        "@fixer wire agent__fixer tool",
        "@oracle review src/main.rs",
        "/new",
        "/resume abc123",
        "/model gpt-5.5-mini",
        "/permission safe",
    ] {
        let mut runtime = runtime();
        runtime.state_mut().replace_child_timeline_from_records(
            &[],
            "parent-session",
            "child-session",
            "explorer",
            0,
            1,
            1,
        );
        runtime.state_mut().set_input(input);

        let command = runtime
            .handle_input_action(InputAction::Submit)
            .expect("submit succeeds");

        assert_eq!(command, None, "{input}");
        assert!(runtime.submitted_prompts().is_empty(), "{input}");
    }
}

#[test]
fn help_commands_open_a_local_reader_while_idle_or_running() {
    for running in [false, true] {
        for input in ["/help", "/?"] {
            let mut runtime = runtime();
            runtime.session_turn_active = running;
            if running {
                runtime.state_mut().phase = AppPhase::Running;
            }
            let phase = runtime.state().phase;
            runtime.state_mut().set_input(input);
            let timeline_len = runtime.state().timeline.items().len();

            assert_eq!(
                runtime
                    .handle_input_action(InputAction::Submit)
                    .expect("submit help"),
                None
            );
            let dialog = runtime.state().dialog().expect("help reader");
            assert_eq!(dialog.kind, DialogKind::Help);
            let help = dialog.help.as_ref().expect("help state");
            assert_eq!(help.selected, 0);
            assert!(!help.contents_focused);
            assert!(runtime.state().input_buffer.is_empty());
            assert!(runtime.state().toast().is_none());
            assert_eq!(runtime.state().timeline.items().len(), timeline_len);
            assert!(runtime.submitted_prompts().is_empty());
            assert_eq!(runtime.state().phase, phase);
            assert_eq!(runtime.session_turn_active, running);
        }
    }
}

#[test]
fn help_shortcut_and_exit_preserve_the_composer_draft() {
    for exit in [KeyCode::Esc, KeyCode::Char('q')] {
        let mut runtime = runtime();
        runtime.state_mut().set_input("original draft");
        runtime
            .state_mut()
            .add_composer_pasted_text("attached text".into());
        runtime.state_mut().input_cursor = 3;
        let draft = runtime.state().input_buffer.clone();
        let tokens = runtime.state().composer_tokens.clone();
        let content = runtime.state().composer_content();

        let prefix = map_key_event(
            runtime.state(),
            KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL),
        );
        assert_eq!(prefix, InputAction::ChildPrefix);
        assert_eq!(
            runtime
                .handle_input_action(prefix)
                .expect("shortcut prefix"),
            None
        );
        let shortcut = map_key_event(
            runtime.state(),
            KeyEvent::new(KeyCode::Char('H'), KeyModifiers::SHIFT),
        );
        assert_eq!(shortcut, InputAction::ShowHelp);
        assert_eq!(
            runtime.handle_input_action(shortcut).expect("open help"),
            None
        );
        assert_eq!(runtime.state().dialog().unwrap().kind, DialogKind::Help);

        for code in [
            KeyCode::Char('x'),
            KeyCode::Backspace,
            KeyCode::Delete,
            KeyCode::Enter,
        ] {
            let action = map_key_event(runtime.state(), KeyEvent::new(code, KeyModifiers::NONE));
            assert_eq!(
                runtime.handle_input_action(action).expect("reader key"),
                None
            );
        }
        let paste = map_paste_event(runtime.state(), "pasted\ntext".into());
        assert_eq!(
            runtime.handle_input_action(paste).expect("reader paste"),
            None
        );
        let action = map_key_event(runtime.state(), KeyEvent::new(exit, KeyModifiers::NONE));
        assert_eq!(action, InputAction::DialogCancel);
        assert_eq!(
            runtime.handle_input_action(action).expect("close help"),
            None
        );

        assert!(runtime.state().dialog().is_none());
        assert_eq!(runtime.state().input_buffer, draft);
        assert_eq!(runtime.state().input_cursor, 3);
        assert_eq!(runtime.state().composer_tokens, tokens);
        assert_eq!(runtime.state().composer_content(), content);
        assert!(runtime.state().toast().is_none());
        assert!(runtime.state().timeline.items().is_empty());
        assert!(runtime.submitted_prompts().is_empty());
    }
}

#[test]
fn help_commands_and_chapter_navigation_preserve_the_child_view() {
    let mut runtime = runtime();
    runtime.state_mut().replace_child_timeline_from_records(
        &[],
        "parent-session",
        "child-session",
        "explorer",
        0,
        1,
        1,
    );
    let view = runtime.state().transcript_view.clone();
    runtime.state_mut().set_input("/help");
    assert_eq!(
        runtime
            .handle_input_action(InputAction::Submit)
            .expect("child help"),
        None
    );
    runtime
        .handle_input_action(InputAction::Help(HelpAction::NextChapter))
        .expect("next chapter");
    assert_eq!(
        runtime
            .state()
            .dialog()
            .unwrap()
            .help
            .as_ref()
            .unwrap()
            .selected,
        1
    );
    assert_eq!(runtime.state().transcript_view, view);
    assert!(runtime.submitted_prompts().is_empty());
}

#[test]
fn help_reader_reflows_in_a_live_child_view_and_yields_to_questions() {
    let mut runtime = runtime();
    let (tx, rx) = mpsc::unbounded_channel();
    runtime.session_transport_rx = rx;
    runtime
        .state_mut()
        .set_language(Some(crate::tui::i18n::Language::En));
    runtime.apply_session_transport_event(SessionTransportEvent::ChildSessionViewed {
        parent_session_id: "parent-session".into(),
        child_session_id: "child-session".into(),
        agent_name: "explorer".into(),
        index: 0,
        total: 1,
        pool_ordinal: 1,
        in_progress_assistant_text: Some("Child output\n\n".repeat(60)),
        records: vec![],
        runtime_context: event_context("child-session", 1),
    });
    runtime.state_mut().set_input("original draft");
    let view = runtime.state().transcript_view.clone();
    runtime
        .handle_input_action(InputAction::ShowHelp)
        .expect("open help");
    runtime
        .handle_input_action(InputAction::Help(HelpAction::NextChapter))
        .expect("commands chapter");
    render_runtime_transcript(&mut runtime);
    runtime
        .handle_input_action(InputAction::Help(HelpAction::PageDown))
        .expect("page help");
    assert!(
        runtime
            .state()
            .dialog()
            .unwrap()
            .help
            .as_ref()
            .unwrap()
            .scroll
            > 0
    );

    for (width, height) in [(70, 24), (120, 40)] {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("terminal");
        terminal
            .draw(|frame| crate::tui::render::render(frame, runtime.state_mut()))
            .expect("render help");
        let help = runtime.state().dialog().unwrap().help.as_ref().unwrap();
        assert_eq!(help.selected, 1);
        assert!(help.scroll <= help.scroll_max);
        assert!(help.viewport_rows > 0);
        assert_eq!(runtime.state().transcript_view, view);
    }
    runtime
        .handle_input_action(InputAction::DialogCancel)
        .expect("close help");
    render_runtime_transcript(&mut runtime);
    let action = map_key_event(
        runtime.state(),
        KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE),
    );
    assert_eq!(action, InputAction::ScrollPageUp);
    runtime
        .handle_input_action(action)
        .expect("scroll transcript");
    assert!(runtime.state().transcript_scroll > 0);
    assert_eq!(runtime.state().input_buffer, "original draft");

    runtime
        .handle_input_action(InputAction::ShowHelp)
        .expect("reopen help");
    tx.send(SessionTransportEvent::ChildSessionEvent {
        child_session_id: "child-session".into(),
        agent_name: Some("explorer".into()),
        parent_tool_call_id: None,
        event: SessionEvent::AssistantDelta(AssistantDeltaEvent::new("Continued output")),
    })
    .expect("queue child output");
    let (answer_tx, _answer_rx) = oneshot::channel();
    tx.send(question_event(
        &runtime.manager,
        answer_tx,
        Some("child-session"),
    ))
    .expect("queue child question");
    runtime.try_drain_session_events();
    runtime.advance_assistant_typewriter_by(Duration::from_secs(2));
    render_runtime_transcript(&mut runtime);
    assert!(runtime.state().dialog().is_none());
    assert!(runtime.state().pending_question.is_some());
    assert_eq!(runtime.state().transcript_view, view);
    assert_eq!(runtime.state().input_buffer, "original draft");
    assert!(
        runtime
            .state()
            .active_timeline()
            .items()
            .iter()
            .any(|item| matches!(
                item, TimelineItem::Assistant(message) if message.text.contains("Continued output")
            ))
    );
    assert_eq!(
        map_key_event(
            runtime.state(),
            KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)
        ),
        InputAction::QuestionNextOption
    );
}

#[test]
fn new_questions_close_help_without_closing_other_dialogs() {
    for child in [false, true] {
        for help in [false, true] {
            let mut runtime = runtime();
            runtime.state_mut().set_input("original draft");
            runtime
                .handle_input_action(if help {
                    InputAction::ShowHelp
                } else {
                    InputAction::ShowModel
                })
                .expect("open dialog");
            let (tx, _rx) = oneshot::channel();
            runtime.apply_session_transport_event(question_event(
                &runtime.manager,
                tx,
                child.then_some("child-session"),
            ));

            assert!(runtime.state().pending_question.is_some());
            assert_eq!(
                runtime.state().dialog().map(|dialog| &dialog.kind),
                if help {
                    None
                } else {
                    Some(&DialogKind::ModelPicker)
                }
            );
            assert_eq!(runtime.state().input_buffer, "original draft");
            assert_eq!(
                map_key_event(
                    runtime.state(),
                    KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)
                ),
                InputAction::QuestionNextOption
            );
        }
    }
}

#[test]
fn new_permissions_close_help_without_closing_other_dialogs() {
    for child in [false, true] {
        for help in [false, true] {
            let mut runtime = runtime();
            runtime.state_mut().set_input("original draft");
            runtime
                .handle_input_action(if help {
                    InputAction::ShowHelp
                } else {
                    InputAction::ShowModel
                })
                .expect("open dialog");
            let (tx, _rx) = oneshot::channel();
            let event = PermissionRequestEvent::new("call-1", "shell__exec", "cargo test");
            let id = runtime.manager.test_permission(tx, false);
            runtime.apply_session_transport_event(if child {
                SessionTransportEvent::ChildPermissionRequested {
                    child_session_id: "child-session".into(),
                    agent_name: Some("explorer".into()),
                    parent_tool_call_id: Some("parent-call".into()),
                    event,
                    id,
                }
            } else {
                SessionTransportEvent::PermissionRequested { event, id }
            });

            assert!(runtime.state().pending_permission.is_some());
            assert_eq!(
                runtime.state().dialog().map(|dialog| &dialog.kind),
                if help {
                    None
                } else {
                    Some(&DialogKind::ModelPicker)
                }
            );
            assert_eq!(runtime.state().input_buffer, "original draft");
            assert_eq!(
                map_key_event(
                    runtime.state(),
                    KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)
                ),
                InputAction::PermissionActivate
            );
        }
    }
}

#[test]
fn model_shortcut_opens_model_picker() {
    let mut runtime = runtime();

    assert_eq!(
        runtime
            .handle_input_action(InputAction::ShowModel)
            .expect("model shortcut"),
        None
    );
    assert_eq!(
        runtime.state().dialog().map(|dialog| &dialog.kind),
        Some(&DialogKind::ModelPicker)
    );
}

#[test]
fn child_view_navigation_and_read_only_actions_do_not_show_toasts() {
    let mut runtime = runtime();
    runtime.state_mut().replace_child_timeline_from_records(
        &[],
        "parent-session",
        "child-session",
        "explorer",
        0,
        1,
        1,
    );

    assert_eq!(
        runtime
            .handle_input_action(InputAction::CycleReasoningEffort)
            .expect("read-only reasoning action"),
        None
    );
    assert!(runtime.state().toast().is_none());

    runtime
        .handle_input_action(InputAction::ChildPrefix)
        .expect("child navigation prefix");
    assert!(runtime.state().toast().is_none());
    for _ in 0..CHILD_NAVIGATION_PREFIX_TIMEOUT_TICKS - 1 {
        runtime
            .handle_input_action(InputAction::Tick)
            .expect("prefix timeout tick");
    }
    assert!(runtime.state().child_navigation_prefix);
    runtime
        .handle_input_action(InputAction::Tick)
        .expect("final prefix timeout tick");
    assert!(!runtime.state().child_navigation_prefix);
    assert!(runtime.state().toast().is_none());

    runtime.state_mut().set_input("/model gpt-5.5");
    assert_eq!(
        runtime
            .handle_input_action(InputAction::Submit)
            .expect("read-only command"),
        None
    );
    assert!(runtime.state().toast().is_none());

    assert_eq!(
        runtime
            .handle_input_action(InputAction::ChildParent)
            .expect("return to parent"),
        Some(RuntimeCommand::ViewParent)
    );
    assert!(runtime.state().toast().is_none());
    assert!(!runtime.state().transcript_view.is_child());
}

#[test]
fn child_view_transport_navigation_does_not_show_toasts() {
    let mut runtime = runtime();
    runtime.apply_session_transport_event(SessionTransportEvent::ChildSessionViewed {
        parent_session_id: "parent-session".into(),
        child_session_id: "child-session".into(),
        agent_name: "explorer".into(),
        index: 0,
        total: 1,
        pool_ordinal: 1,
        in_progress_assistant_text: None,
        records: vec![],
        runtime_context: event_context("child-session", 1),
    });
    assert!(runtime.state().toast().is_none());

    runtime.apply_session_transport_event(SessionTransportEvent::ParentSessionViewed {
        session_id: "parent-session".into(),
        branch_id: ROOT_CONTEXT_BRANCH_ID.into(),
        records: vec![],
        model_id: None,
        token_usage: None,
        runtime_context: event_context("parent-session", 1),
    });
    assert!(runtime.state().toast().is_none());
}

#[test]
fn running_turn_queues_plain_prompts() {
    let mut runtime = runtime();
    runtime
        .state_mut()
        .show_toast("stale notice", ToastKind::Info);
    runtime.apply_session_transport_event(SessionTransportEvent::TurnStarted);
    runtime.state_mut().set_input("follow up");

    let command = runtime
        .handle_input_action(InputAction::Submit)
        .expect("submit succeeds");

    assert!(matches!(command, Some(RuntimeCommand::SubmitPrompt(_))));
    assert!(runtime.state().input_buffer.is_empty());
    assert_eq!(runtime.state().phase, AppPhase::Running);
    assert_eq!(runtime.submitted_prompts(), &["follow up".to_string()]);
    assert_eq!(runtime.queued_prompts.len(), 1);
    assert!(runtime
            .state()
            .timeline
            .items()
            .iter()
            .any(|item| matches!(item, TimelineItem::User(message) if message.text == "follow up" && message.queued)));
    assert!(runtime.state().toast().is_none());
}

#[test]
fn ctrl_backspace_removes_latest_queued_prompt_without_changing_draft_or_active_turn() {
    let mut runtime = runtime();
    runtime.session_turn_active = true;
    runtime.state_mut().phase = AppPhase::Running;
    runtime.state_mut().active_tool_call_id = Some("tool-1".into());
    for text in ["first", "same", "same"] {
        runtime.state_mut().set_input(text);
        runtime
            .handle_input_action(InputAction::Submit)
            .expect("queue succeeds");
    }
    let submission_ids: Vec<_> = runtime
        .queued_prompts
        .iter()
        .map(|prompt| prompt.id.clone())
        .collect();

    runtime.state_mut().set_input("draft in progress");
    assert!(runtime.state_mut().add_composer_skill("rust-audit".into()));
    runtime.state_mut().add_composer_attachment(UserAttachment {
        id: "draft-image".into(),
        label: "screen.png".into(),
        mime: "image/png".into(),
        data_url: "data:image/png;base64,AAAA".into(),
    });
    runtime.state_mut().input_cursor = 4;
    let draft = runtime.state().input_buffer.clone();
    let tokens = runtime.state().composer_tokens.clone();
    let lifecycle = runtime.queued_prompt_lifecycle.clone();
    let action = map_key_event(
        runtime.state(),
        KeyEvent::new(KeyCode::Backspace, KeyModifiers::CONTROL),
    );

    assert_eq!(
        runtime
            .handle_input_action(action)
            .expect("remove succeeds"),
        Some(RuntimeCommand::CancelQueuedPrompt(
            submission_ids[2].clone()
        ))
    );
    assert_eq!(runtime.queued_prompts.len(), 3);
    runtime.apply_session_transport_event(SessionTransportEvent::PromptCancelled {
        submission_id: submission_ids[2].clone(),
    });
    assert_eq!(
        runtime
            .queued_prompts
            .iter()
            .map(|prompt| prompt.id.clone())
            .collect::<Vec<_>>(),
        submission_ids[..2]
    );
    assert_eq!(
        runtime
            .state()
            .timeline
            .items()
            .iter()
            .filter_map(|item| match item {
                TimelineItem::User(message) if message.queued => message.submission_id.clone(),
                _ => None,
            })
            .collect::<Vec<_>>(),
        submission_ids[..2]
    );
    assert_eq!(runtime.state().input_buffer, draft);
    assert_eq!(runtime.state().input_cursor, 4);
    assert_eq!(runtime.state().composer_tokens, tokens);
    assert_eq!(runtime.state().phase, AppPhase::Running);
    assert_eq!(
        runtime.state().active_tool_call_id.as_deref(),
        Some("tool-1")
    );
    assert!(runtime.session_turn_active);
    assert_eq!(runtime.queued_prompt_lifecycle, lifecycle);

    runtime
        .handle_input_action(InputAction::HistoryPrev)
        .expect("history navigation succeeds");
    assert_eq!(runtime.state().input_buffer, "same");
    runtime
        .handle_input_action(InputAction::HistoryNext)
        .expect("draft restore succeeds");
    assert_eq!(runtime.state().input_buffer, draft);
    assert_eq!(runtime.state().input_cursor, 4);
    assert_eq!(runtime.state().composer_tokens, tokens);

    runtime.apply_session_transport_event(SessionTransportEvent::Done);
    assert_eq!(runtime.queued_prompts[0].id, submission_ids[0]);
}

#[test]
fn removing_last_queued_prompt_is_idle_when_queue_is_empty() {
    let mut runtime = runtime();
    runtime.state_mut().set_input("draft");
    let phase = runtime.state().phase;
    assert_eq!(
        runtime
            .handle_input_action(InputAction::RemoveLastQueuedPrompt)
            .expect("empty queue is unchanged"),
        None
    );
    assert_eq!(runtime.state().input_buffer, "draft");
    assert_eq!(runtime.state().phase, phase);
    assert!(runtime.state().timeline.items().is_empty());
    assert!(!runtime.session_turn_active);
}

#[test]
fn child_view_preserves_parent_queued_prompts_on_remove_action() {
    let mut runtime = runtime();
    runtime.apply_session_transport_event(SessionTransportEvent::TurnStarted);
    runtime.state_mut().set_input("follow up");
    runtime
        .handle_input_action(InputAction::Submit)
        .expect("queue succeeds");
    let submission_id = runtime.queued_prompts[0].id.clone();
    runtime.apply_session_transport_event(SessionTransportEvent::ChildSessionViewed {
        parent_session_id: "parent-session".into(),
        child_session_id: "child-session".into(),
        agent_name: "explorer".into(),
        index: 0,
        total: 1,
        pool_ordinal: 1,
        in_progress_assistant_text: None,
        records: vec![],
        runtime_context: event_context("child-session", 1),
    });
    assert_eq!(
        runtime
            .handle_input_action(InputAction::RemoveLastQueuedPrompt)
            .expect("parent queue is unchanged"),
        None
    );
    assert_eq!(runtime.queued_prompts.len(), 1);
    assert_eq!(runtime.queued_prompts[0].id, submission_id);
}

#[test]
fn panel_command_toggles_visibility() {
    let mut runtime = runtime();
    let width = crate::tui::components::layout::SIDEBAR_MIN_TERMINAL_WIDTH;
    runtime.state_mut().last_terminal_width = width;
    runtime.state_mut().set_input("/panel off");
    assert_eq!(
        runtime
            .handle_input_action(InputAction::Submit)
            .expect("panel off"),
        None
    );
    assert!(!runtime.state().sidebar_visible(width));

    runtime.state_mut().set_input("/panel on");
    assert_eq!(
        runtime
            .handle_input_action(InputAction::Submit)
            .expect("panel on"),
        None
    );
    assert!(runtime.state().sidebar_visible(width));
    assert!(!runtime.state().sidebar_visible(width - 1));
}

#[test]
fn submitted_long_paste_is_restored_as_a_composer_token_from_history() {
    let mut runtime = runtime();
    runtime
        .handle_input_action(InputAction::PasteLongText("one\ntwo\nthree".into()))
        .expect("paste succeeds");
    let command = runtime
        .handle_input_action(InputAction::Submit)
        .expect("submit succeeds");
    assert!(matches!(command, Some(RuntimeCommand::SubmitPrompt(_))));

    runtime
        .handle_input_action(InputAction::HistoryPrev)
        .expect("history navigation succeeds");
    assert_eq!(runtime.state().composer_tokens.len(), 1);
    assert_eq!(runtime.state().composer_content().text, "one\ntwo\nthree");
}

#[test]
fn submitted_long_paste_history_matches_trimmed_prompt_content() {
    let mut runtime = runtime();
    runtime
        .handle_input_action(InputAction::PasteLongText("  one\ntwo\nthree  ".into()))
        .expect("paste succeeds");
    let command = runtime
        .handle_input_action(InputAction::Submit)
        .expect("submit succeeds")
        .expect("submit command");
    let RuntimeCommand::SubmitPrompt(prompt) = command else {
        panic!("expected prompt");
    };
    assert_eq!(prompt.content.text, "one\ntwo\nthree");

    runtime
        .handle_input_action(InputAction::HistoryPrev)
        .expect("history navigation succeeds");
    assert_eq!(runtime.state().composer_content().text, prompt.content.text);
}

#[test]
fn running_turn_preserves_selected_skills_in_queued_prompt() {
    let mut runtime = runtime();
    runtime.apply_session_transport_event(SessionTransportEvent::TurnStarted);
    runtime.state_mut().set_input("follow up");
    assert!(runtime.state_mut().add_composer_skill("rust-audit".into()));

    let command = runtime
        .handle_input_action(InputAction::Submit)
        .expect("submit succeeds");

    assert!(matches!(command, Some(RuntimeCommand::SubmitPrompt(_))));
    assert_eq!(
        runtime.queued_prompts[0].content.selected_skills,
        vec!["rust-audit"]
    );
    assert!(runtime.state().composer_tokens.is_empty());
}

#[test]
fn recalled_skill_submission_keeps_committed_material_through_edits_and_withdrawal() {
    let mut runtime = runtime();
    runtime.state_mut().add_composer_skill("review".into());
    let Some(RuntimeCommand::SubmitPrompt(mut submitted)) =
        runtime.handle_input_action(InputAction::Submit).unwrap()
    else {
        panic!("a skill alone is a prompt");
    };
    assert_eq!(submitted.content.selected_skills, ["review"]);
    assert!(submitted.content.skill_material.is_empty());
    runtime
        .handle_input_action(InputAction::HistoryPrev)
        .unwrap();
    runtime
        .handle_input_action(InputAction::Insert('x'))
        .unwrap();

    submitted
        .content
        .skill_material
        .push(crate::user_content::UserSkillMaterial {
            name: "review".into(),
            content: Some("saved instructions".into()),
        });
    runtime.apply_session_transport_event(SessionTransportEvent::UserMessage(
        UserMessageEvent::from_submission(submitted.clone()),
    ));
    runtime.handle_input_action(InputAction::Undo).unwrap();
    assert_eq!(runtime.state().composer_content(), submitted.content);
    runtime.handle_input_action(InputAction::Redo).unwrap();
    let Some(RuntimeCommand::SubmitPrompt(queued)) =
        runtime.handle_input_action(InputAction::Submit).unwrap()
    else {
        panic!("the edited prompt should be queued");
    };
    assert_eq!(queued.content.text, "x");
    assert_eq!(
        queued.content.skill_material,
        submitted.content.skill_material
    );
    assert_eq!(
        runtime
            .handle_input_action(InputAction::RemoveLastQueuedPrompt)
            .unwrap(),
        Some(RuntimeCommand::CancelQueuedPrompt(queued.id.clone()))
    );
    runtime.apply_session_transport_event(SessionTransportEvent::PromptCancelled {
        submission_id: queued.id,
    });
    runtime
        .handle_input_action(InputAction::HistoryPrev)
        .unwrap();
    assert_eq!(runtime.state().composer_content(), queued.content);
}

#[test]
fn running_turn_queues_at_prefixed_prompts() {
    let mut runtime = runtime();
    runtime.apply_session_transport_event(SessionTransportEvent::TurnStarted);
    runtime.state_mut().set_input("@fixer fix failing test");

    let command = runtime
        .handle_input_action(InputAction::Submit)
        .expect("submit succeeds");

    assert!(matches!(command, Some(RuntimeCommand::SubmitPrompt(_))));
    assert_eq!(runtime.queued_prompts.len(), 1);
    assert_eq!(
        runtime.queued_prompts[0].content.text,
        "@fixer fix failing test"
    );
    assert_eq!(runtime.submitted_prompts(), &["@fixer fix failing test"]);
    assert!(runtime.state().input_buffer.is_empty());
}

#[test]
fn queued_prompt_confirmation_matches_submission_id() {
    let mut runtime = runtime();
    runtime.session_turn_active = true;
    runtime.state_mut().phase = AppPhase::Running;
    runtime.state_mut().set_input("same");

    runtime
        .handle_input_action(InputAction::Submit)
        .expect("queue succeeds");

    runtime.apply_session_transport_event(SessionTransportEvent::UserMessage(
        UserMessageEvent::new("same"),
    ));

    assert_eq!(
        runtime.queued_prompts.iter().cloned().collect::<Vec<_>>(),
        vec!["same".to_string()]
    );
    assert_eq!(
        runtime
            .state()
            .timeline
            .items()
            .iter()
            .filter(|item| matches!(item, TimelineItem::User(message) if message.text == "same"))
            .count(),
        2
    );
    assert!(runtime
            .state()
            .timeline
            .items()
            .iter()
            .any(|item| matches!(item, TimelineItem::User(message) if message.text == "same" && message.queued)));
}

#[test]
fn queued_prompt_preview_does_not_reset_active_turn_state_until_ack() {
    let mut runtime = runtime();
    runtime.session_turn_active = true;
    runtime.state_mut().phase = AppPhase::Running;
    runtime.state_mut().active_tool_call_id = Some("tool-1".into());
    runtime.state_mut().latest_todo = Some(crate::tui::timeline::TodoView {
        items: vec![TodoItem {
            id: "todo-1".into(),
            content: "keep working".into(),
            status: TodoStatus::InProgress,
        }],
    });
    runtime.state_mut().set_input("follow up");

    runtime
        .handle_input_action(InputAction::Submit)
        .expect("queue succeeds");

    assert_eq!(
        runtime.state().active_tool_call_id.as_deref(),
        Some("tool-1")
    );
    assert!(runtime.state().latest_todo.is_some());

    runtime.apply_session_transport_event(SessionTransportEvent::Done);
    let submission = runtime.queued_prompts[0].clone();
    runtime.apply_session_transport_event(SessionTransportEvent::UserMessage(
        UserMessageEvent::from_submission(submission),
    ));

    assert_eq!(runtime.state().active_tool_call_id, None);
    assert_eq!(
        runtime
            .state()
            .latest_todo
            .as_ref()
            .map(|todo| todo.items.len()),
        Some(1)
    );
    assert!(matches!(
        runtime.state().timeline.items().last(),
        Some(TimelineItem::User(message)) if message.text == "follow up" && !message.queued
    ));
}

#[test]
fn queued_prompt_survives_parent_view_navigation() {
    let mut runtime = runtime();
    runtime.session_turn_active = true;
    runtime.state_mut().phase = AppPhase::Running;
    runtime.state_mut().set_input("follow up with attachment");
    runtime.state_mut().add_composer_attachment(UserAttachment {
        id: "img-queued".into(),
        label: "screen.png".into(),
        mime: "image/png".into(),
        data_url: "data:image/png;base64,AAAA".into(),
    });

    runtime
        .handle_input_action(InputAction::Submit)
        .expect("queue succeeds");

    assert_eq!(runtime.queued_prompts.len(), 1);
    assert_eq!(runtime.queued_prompts[0].content.attachments.len(), 1);

    // Parent view navigation reprojects the parent timeline from transcript
    // records; it must not reset the queued submission or its preview.
    runtime.apply_session_transport_event(SessionTransportEvent::ParentSessionViewed {
        session_id: "session-1".into(),
        branch_id: "root".into(),
        records: Vec::new(),
        model_id: Some("gpt-5.5".into()),
        token_usage: None,
        runtime_context: event_context("session-1", 0),
    });

    assert_eq!(
        runtime.queued_prompts.len(),
        1,
        "queued prompt must survive parent view navigation"
    );
    assert_eq!(
        runtime.queued_prompts[0].content.attachments[0].id,
        "img-queued"
    );
    assert_eq!(
        runtime.queued_prompt_lifecycle.accepted_submission_id(),
        None
    );
    assert!(runtime.session_turn_active);
    assert!(runtime.state().timeline.items().iter().any(|item| {
        matches!(
            item,
            TimelineItem::User(message)
                if message.queued
                    && message.attachments.first().is_some_and(|attachment| {
                        attachment.id == "img-queued"
                    })
        )
    }));

    runtime.apply_session_transport_event(SessionTransportEvent::Done);
    assert_eq!(
        runtime.queued_prompts[0].content.attachments[0].id,
        "img-queued"
    );
}

#[test]
fn parent_view_navigation_preserves_accepted_prompt_and_confirmation_activates_preview() {
    let mut runtime = runtime();
    runtime.session_turn_active = true;
    runtime.state_mut().phase = AppPhase::Running;
    runtime.state_mut().set_input("follow up");

    runtime
        .handle_input_action(InputAction::Submit)
        .expect("queue succeeds");

    runtime.apply_session_transport_event(SessionTransportEvent::Done);
    let submission = runtime.queued_prompts[0].clone();
    runtime.apply_session_transport_event(SessionTransportEvent::QueuedPromptAccepted {
        prompt: submission.clone(),
    });
    assert_eq!(
        runtime.queued_prompt_lifecycle.accepted_submission_id(),
        Some(submission.id.as_str())
    );

    runtime.apply_session_transport_event(SessionTransportEvent::ParentSessionViewed {
        session_id: "session-1".into(),
        branch_id: "root".into(),
        records: Vec::new(),
        model_id: Some("gpt-5.5".into()),
        token_usage: None,
        runtime_context: event_context("session-1", 0),
    });

    assert_eq!(
        runtime.queued_prompt_lifecycle.accepted_submission_id(),
        Some(submission.id.as_str())
    );
    assert_eq!(runtime.queued_prompts.len(), 1);
    assert!(runtime.state().timeline.items().iter().any(|item| {
        matches!(
            item,
            TimelineItem::User(message) if message.text == "follow up" && message.queued
        )
    }));

    runtime.apply_session_transport_event(SessionTransportEvent::UserMessage(
        UserMessageEvent::from_submission(submission),
    ));
    assert_eq!(
        runtime.queued_prompt_lifecycle.accepted_submission_id(),
        None
    );
    assert!(runtime.queued_prompts.is_empty());
    assert_eq!(
        runtime
            .state()
            .timeline
            .items()
            .iter()
            .filter(
                |item| matches!(item, TimelineItem::User(message) if message.text == "follow up")
            )
            .count(),
        1,
        "republished preview must be activated, not duplicated"
    );
}

#[test]
fn parent_view_navigation_preserves_pending_permission_projection() {
    let mut runtime = runtime();
    runtime.session_turn_active = true;
    runtime.state_mut().phase = AppPhase::Running;
    let (reply_tx, _reply_rx) = oneshot::channel();
    runtime.apply_session_transport_event(SessionTransportEvent::PermissionRequested {
        event: PermissionRequestEvent::new("call-1", "shell__exec", "Run command"),
        id: runtime.manager.test_permission(reply_tx, false),
    });
    assert!(runtime.state().pending_permission.is_some());
    assert_eq!(runtime.state().phase, AppPhase::WaitingForPermission);

    // Parent view navigation reprojects the parent timeline; the pending
    // permission request must remain visible and resolvable.
    runtime.apply_session_transport_event(SessionTransportEvent::ParentSessionViewed {
        session_id: "session-1".into(),
        branch_id: "root".into(),
        records: Vec::new(),
        model_id: Some("gpt-5.5".into()),
        token_usage: None,
        runtime_context: event_context("session-1", 0),
    });

    assert!(
        runtime.state().pending_permission.is_some(),
        "pending permission must survive parent view navigation"
    );
    assert_eq!(runtime.state().phase, AppPhase::WaitingForPermission);
}

#[test]
fn parent_view_navigation_preserves_pending_question_projection() {
    for child_origin in [false, true] {
        let mut runtime = runtime();
        runtime.session_turn_active = true;
        runtime.state_mut().phase = AppPhase::Running;
        let (tx, mut rx) = oneshot::channel();
        runtime.apply_session_transport_event(question_event(
            &runtime.manager,
            tx,
            child_origin.then_some("child-1"),
        ));
        assert!(runtime.state().pending_question.is_some());
        assert_eq!(runtime.state().phase, AppPhase::WaitingForPermission);

        // Parent view navigation reprojects the parent timeline; the
        // unanswered question dialog must remain visible and answerable.
        runtime.apply_session_transport_event(SessionTransportEvent::ParentSessionViewed {
            session_id: "session-1".into(),
            branch_id: "root".into(),
            records: Vec::new(),
            model_id: Some("gpt-5.5".into()),
            token_usage: None,
            runtime_context: event_context("session-1", 0),
        });

        assert!(
            runtime.state().pending_question.is_some(),
            "pending question must survive parent view navigation (child_origin={child_origin})"
        );
        assert_eq!(runtime.state().phase, AppPhase::WaitingForPermission);

        runtime
            .handle_input_action(InputAction::QuestionPickOption(1))
            .expect("pick succeeds");
        assert!(runtime.state().pending_question.is_none());
        assert_eq!(
            rx.try_recv(),
            Ok(Ok(crate::tool::QuestionResponse {
                answers: vec![vec!["Fast".into()]],
            })),
            "answer must reach the engine after parent view navigation (child_origin={child_origin})"
        );
    }
}

#[test]
fn parent_view_navigation_projection_failure_restores_pending_question() {
    let mut runtime = runtime();
    runtime.session_turn_active = true;
    runtime.state_mut().phase = AppPhase::Running;
    let (tx, _rx) = oneshot::channel();
    runtime.apply_session_transport_event(question_event(&runtime.manager, tx, None));
    assert!(runtime.state().pending_question.is_some());

    // Records whose session id conflicts with the projected runtime context
    // make the timeline projection fail; the pending question must be
    // restored untouched and the error surfaced.
    let conflicting_records = vec![TranscriptRecord {
        session_id: "other-session".into(),
        sequence: 1,
        timestamp_ms: 0,
        context_branch_id: None,
        event: TranscriptEvent::SessionStarted {
            model: "gpt-test".into(),
        },
    }];
    runtime.apply_session_transport_event(SessionTransportEvent::ParentSessionViewed {
        session_id: "session-1".into(),
        branch_id: "root".into(),
        records: conflicting_records,
        model_id: Some("gpt-5.5".into()),
        token_usage: None,
        runtime_context: event_context("session-1", 0),
    });

    assert!(
        runtime.state().pending_question.is_some(),
        "pending question must be restored when the projection fails"
    );
    assert!(matches!(
        runtime.state().toast(),
        Some(toast) if (toast.message.contains("Context projection failed") || toast.message.contains("上下文投影失败")) && toast.kind == ToastKind::Error
    ));
}

#[test]
fn session_transport_events_continue_updating_parent_timeline_while_viewing_child() {
    let mut runtime = runtime();
    runtime
        .state_mut()
        .replace_session_timeline_from_records(&[TranscriptRecord {
            session_id: "parent-session".into(),
            sequence: 1,
            timestamp_ms: 0,
            context_branch_id: None,
            event: TranscriptEvent::UserMessage {
                content: "parent prompt".into(),
            },
        }]);
    runtime.state_mut().replace_child_timeline_from_records(
        &[TranscriptRecord {
            session_id: "child-session".into(),
            sequence: 1,
            timestamp_ms: 1,
            context_branch_id: None,
            event: TranscriptEvent::AssistantMessage {
                content: "child response".into(),
            },
        }],
        "parent-session",
        "child-session",
        "explorer",
        0,
        1,
        1,
    );

    runtime.apply_session_transport_event(SessionTransportEvent::ToolStarted(
        crate::tui::events::ToolStartedEvent {
            call_id: "call-1".into(),
            name: "shell__exec".into(),
            summary: "run ls".into(),
            arguments: Some("ls".into()),
        },
    ));
    runtime.apply_session_transport_event(SessionTransportEvent::Done);

    assert!(matches!(
        runtime.state().active_timeline().items(),
        [crate::tui::TimelineItem::Assistant(message)] if message.text == "child response"
    ));
    assert!(matches!(
        runtime.state().timeline.items().last(),
        Some(crate::tui::TimelineItem::Tool(tool)) if tool.call_id == "call-1"
    ));

    runtime.state_mut().restore_parent_timeline_view();

    assert!(matches!(
        runtime.state().active_timeline().items().first(),
        Some(crate::tui::TimelineItem::User(message)) if message.text == "parent prompt"
    ));
    assert!(matches!(
        runtime.state().active_timeline().items().last(),
        Some(crate::tui::TimelineItem::Tool(tool)) if tool.call_id == "call-1"
    ));
}

#[test]
fn tree_dispatches_session_history_and_retired_branch_commands_are_invalid() {
    let mut runtime = runtime();
    runtime.state_mut().set_input("/branches");
    assert_eq!(
        runtime
            .handle_input_action(InputAction::Submit)
            .expect("branches command"),
        None
    );

    runtime.state_mut().set_input("/tree");
    assert_eq!(
        runtime
            .handle_input_action(InputAction::Submit)
            .expect("tree command"),
        Some(RuntimeCommand::ShowHistoryTree)
    );
}

#[test]
fn session_drafts_preserve_parent_input_edits_and_history_until_deletion() {
    let mut runtime = runtime();
    runtime.state_mut().session_id = Some("a".into());
    runtime.state_mut().set_input("inspect");
    runtime
        .state_mut()
        .add_composer_attachment(UserAttachment::from_bytes(
            "notes.md",
            "text/markdown",
            b"notes",
        ));
    runtime.state_mut().add_composer_skill("review".into());
    let Some(RuntimeCommand::SubmitPrompt(mut submitted)) =
        runtime.handle_input_action(InputAction::Submit).unwrap()
    else {
        panic!()
    };
    runtime
        .handle_input_action(InputAction::HistoryPrev)
        .unwrap();
    runtime
        .handle_input_action(InputAction::Insert('x'))
        .unwrap();
    let cursor = runtime.state().input_cursor;
    runtime.apply_session_transport_event(SessionTransportEvent::ChildSessionViewed {
        parent_session_id: "a".into(),
        child_session_id: "child".into(),
        agent_name: "explorer".into(),
        index: 0,
        total: 1,
        pool_ordinal: 1,
        in_progress_assistant_text: None,
        records: vec![],
        runtime_context: event_context("child", 0),
    });
    runtime.apply_session_transport_event(SessionTransportEvent::SessionStarted {
        session_id: "b".into(),
        records: vec![],
        runtime_context: event_context("b", 0),
        expert_models: indexmap::IndexMap::new(),
    });
    runtime
        .handle_input_action(InputAction::HistoryPrev)
        .unwrap();
    assert!(runtime.state().composer_content().is_empty());
    runtime
        .handle_input_action(InputAction::Insert('!'))
        .unwrap();
    runtime
        .handle_input_action(InputAction::Insert('x'))
        .unwrap();
    submitted
        .content
        .skill_material
        .push(crate::user_content::UserSkillMaterial {
            name: "review".into(),
            content: Some("saved".into()),
        });
    runtime.apply_session_transport_event(SessionTransportEvent::UserMessage(
        UserMessageEvent::from_submission(submitted.clone()),
    ));
    assert!(!runtime.session_turn_active);
    assert_eq!(runtime.state().input_buffer, "!x");
    let load = |id: &str| SessionTransportEvent::SessionResumed {
        session_id: id.into(),
        source: SessionResumeSource::Loaded,
        branch_id: ROOT_CONTEXT_BRANCH_ID.into(),
        messages: Vec::new(),
        records: Vec::new(),
        model_id: None,
        token_usage: None,
        runtime_context: event_context(id, 0),
        expert_models: indexmap::IndexMap::new(),
    };
    runtime.apply_session_transport_event(load("a"));
    assert_eq!(runtime.state().input_cursor, cursor);
    assert!(!runtime.state().shell_mode);
    runtime.handle_input_action(InputAction::Undo).unwrap();
    assert_eq!(runtime.state().composer_content(), submitted.content);
    runtime.handle_input_action(InputAction::Redo).unwrap();
    assert!(runtime.state().input_buffer.ends_with('x'));
    runtime.apply_session_transport_event(load("b"));
    assert!(runtime.state().shell_mode);
    assert_eq!(runtime.state().input_buffer, "!x");
    runtime.apply_session_transport_event(SessionTransportEvent::SessionDeletionFinished {
        session_id: "a".into(),
        result: Err("file is busy".into()),
    });
    assert!(
        runtime
            .state()
            .toast()
            .unwrap()
            .message
            .contains("file is busy")
    );
    runtime.apply_session_transport_event(load("a"));
    assert_eq!(runtime.state().input_cursor, cursor);
    runtime.apply_session_transport_event(load("b"));
    runtime.apply_session_transport_event(SessionTransportEvent::SessionDeletionFinished {
        session_id: "a".into(),
        result: Ok(()),
    });
    runtime.apply_session_transport_event(load("a"));
    runtime
        .handle_input_action(InputAction::HistoryPrev)
        .unwrap();
    assert!(runtime.state().composer_content().is_empty());
    assert!(!runtime.state_mut().undo_composer_edit());
}

#[test]
fn deleting_another_session_forgets_its_draft_when_refresh_fails() {
    let mut runtime = runtime();
    runtime.select_session_draft("old");
    runtime.state_mut().set_input("obsolete");
    runtime.select_session_draft("current");
    runtime.state_mut().set_input("keep");
    let (tx, rx) = mpsc::unbounded_channel();
    runtime.session_delete_rx = Some(rx);
    tx.send(SessionDeleteOutcome::Deleted {
        session_id: "old".into(),
        sessions: Err("cannot read directory".into()),
    })
    .unwrap();
    runtime.poll_session_delete();
    let message = &runtime.state().toast().unwrap().message;
    assert!(message.contains(&runtime.state().t("runtime.session_deleted")));
    assert!(message.contains("cannot read directory"));
    assert_eq!(runtime.state().input_buffer, "keep");
    runtime.select_session_draft("old");
    assert!(runtime.state().input_buffer.is_empty());
}

#[test]
fn session_resumed_event_replaces_timeline_not_appends() {
    let mut runtime = runtime();
    runtime.session_resume_pending = true;
    runtime
        .state_mut()
        .timeline
        .push_assistant_delta(AssistantDeltaEvent::new("current session notice"));

    runtime.apply_session_transport_event(SessionTransportEvent::SessionResumed {
        session_id: "session-1".into(),
        source: SessionResumeSource::Loaded,
        branch_id: crate::event_store::ROOT_CONTEXT_BRANCH_ID.into(),
        messages: vec![crate::agent::ConversationMessage {
            role: crate::agent::ConversationRole::User,
            content: "old prompt".into(),
        }],
        records: vec![crate::event_store::TranscriptRecord {
            session_id: "session-1".into(),
            sequence: 1,
            timestamp_ms: 0,
            context_branch_id: None,
            event: crate::event_store::TranscriptEvent::UserMessage {
                content: "old prompt".into(),
            },
        }],
        model_id: None,
        token_usage: None,
        runtime_context: event_context("session-1", 1),
        expert_models: indexmap::IndexMap::new(),
    });

    assert!(matches!(
        runtime.state().timeline.items().first(),
        Some(crate::tui::TimelineItem::User(message)) if message.text == "old prompt"
    ));

    assert!(runtime.state().active_session);
    assert!(!runtime.session_resume_pending);
}

#[test]
fn history_navigation_keeps_live_tasks_and_child_questions_until_session_replacement() {
    let mut runtime = runtime();
    runtime.state_mut().session_id = Some("s".into());
    runtime.apply_session_transport_event(SessionTransportEvent::BackgroundShellStarted {
        session_id: Some("s".into()),
        task_id: "bg".into(),
        command: "check".into(),
        title: None,
    });
    runtime.apply_session_transport_event(SessionTransportEvent::ChildSessionEvent {
        child_session_id: "child".into(),
        agent_name: Some("explorer".into()),
        parent_tool_call_id: None,
        event: SessionEvent::UserMessage(UserMessageEvent::new("background work")),
    });
    runtime.state_mut().set_input("/undo");
    assert_eq!(
        runtime.handle_input_action(InputAction::Submit).unwrap(),
        Some(RuntimeCommand::Undo)
    );
    let (tx, mut rx) = oneshot::channel();
    runtime.apply_session_transport_event(question_event(&runtime.manager, tx, Some("child")));
    let resume = |source| SessionTransportEvent::SessionResumed {
        session_id: "s".into(),
        source,
        branch_id: ROOT_CONTEXT_BRANCH_ID.into(),
        messages: Vec::new(),
        records: Vec::new(),
        model_id: None,
        token_usage: None,
        runtime_context: event_context("s", 0),
        expert_models: indexmap::IndexMap::new(),
    };
    runtime.apply_session_transport_event(resume(SessionResumeSource::Current { draft: None }));
    assert!(runtime.state().has_running_child_session());
    assert_eq!(runtime.state().background_shells[0].task_id, "bg");
    assert_eq!(runtime.state().phase, AppPhase::WaitingForPermission);
    runtime
        .handle_input_action(InputAction::QuestionPickOption(1))
        .unwrap();
    assert_eq!(rx.try_recv().unwrap().unwrap().answers, vec![vec!["Fast"]]);

    runtime.apply_session_transport_event(resume(SessionResumeSource::Loaded));
    assert!(!runtime.state().has_running_child_session());
    assert!(runtime.state().background_shells.is_empty());
}

#[test]
fn session_error_clears_pending_idle_resume() {
    let mut runtime = runtime();
    runtime.session_resume_pending = true;

    runtime.apply_session_transport_event(SessionTransportEvent::Error(ErrorEvent::new(
        "resume failed",
    )));

    assert!(!runtime.session_resume_pending);
    assert!(runtime.state().timeline.items().iter().any(|item| matches!(
        item,
        TimelineItem::Error(error) if error.message == "resume failed"
    )));
}

#[test]
fn session_resume_projection_failure_clears_pending_and_reports_error() {
    let mut runtime = runtime();
    runtime.state_mut().set_input("keep this draft");
    runtime.session_resume_pending = true;

    runtime.apply_session_transport_event(SessionTransportEvent::SessionResumed {
        session_id: "session-1".into(),
        source: SessionResumeSource::Loaded,
        branch_id: crate::event_store::ROOT_CONTEXT_BRANCH_ID.into(),
        messages: Vec::new(),
        records: vec![TranscriptRecord {
            session_id: "different-session".into(),
            sequence: 1,
            timestamp_ms: 0,
            context_branch_id: None,
            event: TranscriptEvent::UserMessage {
                content: "old prompt".into(),
            },
        }],
        model_id: None,
        token_usage: None,
        runtime_context: event_context("session-1", 1),
        expert_models: indexmap::IndexMap::new(),
    });

    assert!(!runtime.session_resume_pending);
    assert_eq!(runtime.state().input_buffer, "keep this draft");
    assert!(runtime.state().toast.as_ref().is_some_and(|toast| {
        toast.kind == ToastKind::Error
            && (toast.message.starts_with("Context projection failed:")
                || toast.message.starts_with("上下文投影失败："))
    }));
}

#[test]
fn session_resumed_event_restores_recorded_model() {
    let (_tx, rx) = mpsc::unbounded_channel();
    let mut runtime = TuiRuntime::new(
        crate::session::SessionManager::default(),
        TuiState::new("gpt-5.5", "GPT-5.5", "default"),
        rx,
        vec![
            AvailableModel::with_context_window("gpt-5.5", "GPT-5.5", Some(128_000)),
            AvailableModel::with_context_window("gpt-5.5-mini", "GPT-5.5 Mini", Some(64_000)),
        ],
        Vec::new(),
        std::env::temp_dir(),
        std::env::temp_dir(),
    );

    runtime.apply_session_transport_event(SessionTransportEvent::SessionResumed {
        session_id: "session-1".into(),
        source: SessionResumeSource::Loaded,
        branch_id: "feature-a".into(),
        messages: Vec::new(),
        records: vec![crate::event_store::TranscriptRecord {
            session_id: "session-1".into(),
            sequence: 1,
            timestamp_ms: 0,
            context_branch_id: None,
            event: crate::event_store::TranscriptEvent::ContextBranchCreated {
                branch_id: "feature-a".into(),
                parent_branch_id: crate::event_store::ROOT_CONTEXT_BRANCH_ID.into(),
                base_sequence: 0,
                label: None,
            },
        }],
        model_id: Some("gpt-5.5-mini".into()),
        token_usage: Some(TokenUsageEvent::new(12_345, 64_000)),
        runtime_context: event_context("session-1", 1),
        expert_models: indexmap::IndexMap::new(),
    });

    assert_eq!(runtime.state().model_id, "gpt-5.5-mini");
    assert_eq!(runtime.state().current_context_branch, "feature-a");
    assert_eq!(runtime.state().model_label, "GPT-5.5 Mini");
    assert_eq!(
        runtime
            .state()
            .model_token_usage
            .as_ref()
            .map(|usage| usage.context_window_tokens),
        Some(64_000)
    );
    assert_eq!(
        runtime
            .state()
            .model_token_usage
            .as_ref()
            .map(|usage| usage.used_tokens),
        Some(12_345)
    );
    assert_eq!(
        runtime
            .state()
            .model_token_usage
            .as_ref()
            .and_then(|usage| usage.cache_report.as_ref()),
        None
    );
}

#[test]
fn session_resume_expert_snapshot_clears_previous_session_route() {
    let mut runtime = runtime_with_experts(vec![
        AvailableExpert {
            agent_name: "explorer".into(),
            route_id: "p/previous".into(),
            allowed_models: Vec::new(),
        },
        AvailableExpert {
            agent_name: "reviewer".into(),
            route_id: "p/previous-reviewer".into(),
            allowed_models: Vec::new(),
        },
    ]);

    runtime.apply_session_transport_event(SessionTransportEvent::SessionResumed {
        session_id: "session-1".into(),
        source: SessionResumeSource::Loaded,
        branch_id: crate::event_store::ROOT_CONTEXT_BRANCH_ID.into(),
        messages: Vec::new(),
        records: Vec::new(),
        model_id: Some("p/main".into()),
        token_usage: None,
        runtime_context: event_context("session-1", 1),
        expert_models: indexmap::IndexMap::from([("explorer".into(), "p/session".into())]),
    });

    assert_eq!(runtime.available_experts[0].route_id, "p/session");
    assert_eq!(runtime.available_experts[1].route_id, "p/main");
}

#[test]
fn session_started_event_uses_complete_expert_snapshot() {
    let mut runtime = runtime_with_experts(vec![AvailableExpert {
        agent_name: "explorer".into(),
        route_id: "p/previous".into(),
        allowed_models: Vec::new(),
    }]);

    runtime.apply_session_transport_event(SessionTransportEvent::SessionStarted {
        session_id: "new-session".into(),
        records: Vec::new(),
        runtime_context: event_context("new-session", 1),
        expert_models: indexmap::IndexMap::from([("explorer".into(), "p/new".into())]),
    });

    assert_eq!(runtime.available_experts[0].route_id, "p/new");
}

#[test]
fn session_started_event_preserves_fake_state_until_fake_event_arrives() {
    let mut runtime = runtime();
    runtime
        .state_mut()
        .set_fake_client(Some(crate::fake::FakeClient::Codex));

    runtime.apply_session_transport_event(SessionTransportEvent::SessionStarted {
        session_id: "new-session".into(),
        records: Vec::new(),
        runtime_context: event_context("new-session", 1),
        expert_models: indexmap::IndexMap::new(),
    });

    assert_eq!(
        runtime.state().fake_client,
        Some(crate::fake::FakeClient::Codex)
    );

    runtime
        .apply_session_transport_event(SessionTransportEvent::FakeClientChanged { client: None });
    assert_eq!(runtime.state().fake_client, None);
}

#[test]
fn session_started_event_clears_timeline_for_new_session() {
    let mut runtime = runtime();
    runtime
        .state_mut()
        .timeline
        .push_assistant_delta(AssistantDeltaEvent::new("current session notice"));

    runtime.apply_session_transport_event(SessionTransportEvent::SessionStarted {
        session_id: "new-session".into(),
        records: Vec::new(),
        runtime_context: event_context("new-session", 1),
        expert_models: indexmap::IndexMap::new(),
    });

    assert_eq!(runtime.state().timeline.items().len(), 0);
    assert!(!runtime.state().active_session);
    assert!(runtime.state().show_dashboard());
    assert_eq!(runtime.session_title, None);
}

#[test]
fn invalid_lifecycle_timeline_does_not_clear_parent_permission() {
    let mut runtime = runtime();
    let (tx, _rx) = oneshot::channel();
    runtime.apply_session_transport_event(SessionTransportEvent::PermissionRequested {
        event: PermissionRequestEvent::new("call-1", "shell__exec", "cargo test"),
        id: runtime.manager.test_permission(tx, false),
    });
    let timeline_len = runtime.state().timeline.items().len();

    runtime.apply_session_transport_event(SessionTransportEvent::SessionResumed {
        session_id: "new-session".into(),
        source: SessionResumeSource::Loaded,
        branch_id: crate::event_store::ROOT_CONTEXT_BRANCH_ID.into(),
        messages: Vec::new(),
        records: vec![TranscriptRecord {
            session_id: "wrong-session".into(),
            sequence: 1,
            timestamp_ms: 0,
            context_branch_id: None,
            event: TranscriptEvent::UserMessage {
                content: "malformed lifecycle timeline".into(),
            },
        }],
        model_id: None,
        token_usage: None,
        runtime_context: event_context("new-session", 1),
        expert_models: indexmap::IndexMap::new(),
    });

    assert!(runtime.state().pending_permission.is_some());
    assert_eq!(runtime.state().phase, AppPhase::WaitingForPermission);
    assert_eq!(runtime.state().timeline.items().len(), timeline_len);
}

#[test]
fn permission_resolution_updates_the_timeline_and_only_the_matching_interaction_ends() {
    let mut runtime = runtime();
    let (tx, _rx) = oneshot::channel();
    let id = runtime.manager.test_permission(tx, false);
    runtime
        .state_mut()
        .show_toast("stale notice", ToastKind::Info);

    runtime.apply_session_transport_event(SessionTransportEvent::PermissionRequested {
        event: PermissionRequestEvent::new("call-1", "shell__exec", "cargo test"),
        id,
    });

    assert_eq!(runtime.state().phase, AppPhase::WaitingForPermission);
    assert!(runtime.state().pending_permission.is_some());
    assert!(runtime.state().toast().is_none());

    runtime.apply_session_transport_event(SessionTransportEvent::PermissionResolved(
        PermissionResolutionEvent::approved("call-1"),
    ));

    assert!(runtime.state().pending_permission.is_some());
    runtime.apply_session_transport_event(SessionTransportEvent::InteractionEnded {
        id,
        outcome: InteractionOutcome::Permission(PermissionResponse::AllowOnce),
    });
    assert_eq!(runtime.state().pending_permission, None);
    let permission = runtime
        .state()
        .timeline
        .items()
        .iter()
        .find_map(|item| match item {
            crate::tui::TimelineItem::Permission(permission) => Some(permission),
            _ => None,
        })
        .expect("permission item exists");
    assert_eq!(
        permission.status,
        crate::tui::PermissionPromptStatus::Approved
    );
}

#[test]
fn child_session_viewed_does_not_clear_runtime_pending_permission() {
    let mut runtime = runtime();
    let (tx, _rx) = oneshot::channel();
    let id = runtime.manager.test_permission(tx, false);

    runtime.apply_session_transport_event(SessionTransportEvent::ChildPermissionRequested {
        child_session_id: "child-session".into(),
        agent_name: Some("explorer".into()),
        parent_tool_call_id: Some("parent-call".into()),
        event: PermissionRequestEvent::new("call-1", "shell__exec", "cargo test"),
        id,
    });
    runtime.apply_session_transport_event(SessionTransportEvent::ChildSessionViewed {
        parent_session_id: "parent-session".into(),
        child_session_id: "child-session".into(),
        agent_name: "explorer".into(),
        index: 0,
        total: 1,
        pool_ordinal: 1,
        in_progress_assistant_text: None,
        records: vec![],
        runtime_context: event_context("child-session", 1),
    });

    assert!(runtime.state().pending_permission.is_some());
    assert_eq!(runtime.state().phase, AppPhase::WaitingForPermission);
}

#[tokio::test]
async fn approve_and_deny_actions_respond_to_the_current_request() {
    let mut approve_runtime = runtime();
    let (approve_tx, approve_rx) = oneshot::channel();
    approve_runtime.apply_session_transport_event(SessionTransportEvent::PermissionRequested {
        event: PermissionRequestEvent::new("call-a", "shell__exec", "ls"),
        id: approve_runtime.manager.test_permission(approve_tx, false),
    });

    approve_runtime
        .handle_input_action(InputAction::ApprovePermission)
        .expect("approve succeeds");
    assert_eq!(
        approve_rx.await.expect("approval received"),
        PermissionResponse::AllowOnce
    );
    assert!(approve_runtime.state().pending_permission.is_none());

    let mut deny_runtime = runtime();
    let (deny_tx, deny_rx) = oneshot::channel();
    deny_runtime.apply_session_transport_event(SessionTransportEvent::PermissionRequested {
        event: PermissionRequestEvent::new("call-b", "shell__exec", "rm"),
        id: deny_runtime.manager.test_permission(deny_tx, false),
    });

    deny_runtime
        .handle_input_action(InputAction::DenyPermission)
        .expect("deny succeeds");
    assert_eq!(
        deny_rx.await.expect("denial received"),
        PermissionResponse::Deny
    );
    assert!(deny_runtime.state().pending_permission.is_none());
}

#[tokio::test]
async fn permission_horizontal_keys_move_highlight_and_enter_confirms_it() {
    let mut runtime = runtime();
    let (tx, rx) = oneshot::channel();
    let mut request = PermissionRequestEvent::new("call-a", "shell__exec", "cargo test");
    request.can_allow_always = true;
    runtime.apply_session_transport_event(SessionTransportEvent::PermissionRequested {
        id: runtime
            .manager
            .test_permission(tx, request.can_allow_always),
        event: request,
    });

    let right = map_key_event(
        runtime.state(),
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
    );
    assert_eq!(right, InputAction::PermissionNextOption);
    runtime
        .handle_input_action(right)
        .expect("move highlight right");
    assert_eq!(
        runtime.state().highlighted_permission_choice(),
        Some(crate::tui::state::PermissionChoice::AllowAlways)
    );

    let enter = map_key_event(
        runtime.state(),
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
    );
    assert_eq!(enter, InputAction::PermissionActivate);
    runtime
        .handle_input_action(enter)
        .expect("confirm highlighted choice");

    assert_eq!(
        rx.await.expect("approval received"),
        PermissionResponse::AllowAlways
    );
}

#[tokio::test]
async fn permission_highlight_reaches_reject_when_allow_always_is_unavailable() {
    let mut runtime = runtime();
    let (tx, rx) = oneshot::channel();
    runtime.apply_session_transport_event(SessionTransportEvent::PermissionRequested {
        event: PermissionRequestEvent::new("call-b", "shell__exec", "cargo test"),
        id: runtime.manager.test_permission(tx, false),
    });

    let right = map_key_event(
        runtime.state(),
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
    );
    runtime
        .handle_input_action(right)
        .expect("move highlight right");
    assert_eq!(
        runtime.state().highlighted_permission_choice(),
        Some(crate::tui::state::PermissionChoice::Reject)
    );

    let enter = map_key_event(
        runtime.state(),
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
    );
    runtime
        .handle_input_action(enter)
        .expect("confirm highlighted choice");

    assert_eq!(
        rx.await.expect("approval received"),
        PermissionResponse::Deny
    );
}

#[tokio::test]
async fn child_permission_request_survives_view_switch_and_can_be_approved() {
    let mut runtime = runtime();
    let (tx, rx) = oneshot::channel();

    runtime.apply_session_transport_event(SessionTransportEvent::ChildPermissionRequested {
        child_session_id: "child-session".into(),
        agent_name: Some("explorer".into()),
        parent_tool_call_id: Some("parent-call".into()),
        event: PermissionRequestEvent::new("call-1", "shell__exec", "cargo test"),
        id: runtime.manager.test_permission(tx, false),
    });
    runtime.state_mut().restore_parent_timeline_view();
    assert_eq!(runtime.state.phase, AppPhase::WaitingForPermission);
    assert!(!runtime.engine_turn_is_active());
    runtime.state.set_input("next prompt");
    assert_eq!(
        runtime.handle_input_action(InputAction::Submit).unwrap(),
        None
    );
    assert!(runtime.queued_prompts.is_empty());
    assert_eq!(runtime.state.input_buffer, "next prompt");

    runtime
        .handle_input_action(InputAction::ApprovePermission)
        .expect("approve succeeds");

    assert_eq!(
        rx.await.expect("approval received"),
        PermissionResponse::AllowOnce
    );
    assert!(runtime.state().pending_permission.is_none());
}

#[test]
fn rejected_answer_keeps_the_request_available_for_correction() {
    let mut runtime = runtime();
    let (tx, mut rx) = oneshot::channel();
    runtime.apply_session_transport_event(SessionTransportEvent::PermissionRequested {
        event: PermissionRequestEvent::new("call-1", "shell__exec", "cargo test"),
        id: runtime.manager.test_permission(tx, false),
    });
    runtime
        .handle_input_action(InputAction::ApprovePermissionAlways)
        .unwrap();
    assert_eq!(runtime.state().toast().unwrap().kind, ToastKind::Error);
    assert!(runtime.state().pending_permission.is_some());
    runtime
        .handle_input_action(InputAction::ApprovePermission)
        .unwrap();
    assert_eq!(rx.try_recv().unwrap(), PermissionResponse::AllowOnce);
}

#[test]
fn non_terminal_session_error_does_not_clear_pending_permission() {
    let mut runtime = runtime();
    let (tx, _rx) = oneshot::channel();
    runtime.apply_session_transport_event(SessionTransportEvent::PermissionRequested {
        event: PermissionRequestEvent::new("call-1", "shell__exec", "cargo test"),
        id: runtime.manager.test_permission(tx, false),
    });

    runtime.apply_session_transport_event(SessionTransportEvent::Error(ErrorEvent::new(
        "failed to view child transcript",
    )));

    assert!(runtime.state().pending_permission.is_some());
    assert_eq!(runtime.state().phase, AppPhase::WaitingForPermission);
}

#[test]
fn parent_and_child_interactions_share_one_arrival_order() {
    let mut runtime = runtime();
    runtime.apply_session_transport_event(SessionTransportEvent::TurnStarted);
    let (tx, mut first) = oneshot::channel();
    let id = runtime.manager.test_permission(tx, false);
    runtime.apply_session_transport_event(SessionTransportEvent::PermissionRequested {
        event: PermissionRequestEvent::new("shared", "shell__exec", "parent"),
        id,
    });
    let (tx, mut question) = oneshot::channel();
    runtime.apply_session_transport_event(question_event(&runtime.manager, tx, Some("child")));
    let (tx, mut last) = oneshot::channel();
    runtime.apply_session_transport_event(SessionTransportEvent::ChildPermissionRequested {
        child_session_id: "other-child".into(),
        agent_name: Some("fixer".into()),
        parent_tool_call_id: None,
        event: PermissionRequestEvent::new("shared", "shell__exec", "child"),
        id: runtime.manager.test_permission(tx, false),
    });
    assert_eq!(
        runtime.state().pending_permission.as_ref().unwrap().summary,
        "parent"
    );
    assert!(runtime.state().pending_question.is_none());
    runtime
        .handle_input_action(InputAction::PermissionNextOption)
        .unwrap();
    runtime
        .handle_input_action(InputAction::PermissionActivate)
        .unwrap();
    assert_eq!(first.try_recv().unwrap(), PermissionResponse::Deny);
    runtime.apply_session_transport_event(SessionTransportEvent::InteractionEnded {
        id,
        outcome: InteractionOutcome::Permission(PermissionResponse::Deny),
    });
    assert!(runtime.state().pending_permission.is_none());
    assert!(runtime.state().pending_question.is_some());
    runtime
        .handle_input_action(InputAction::QuestionPickOption(1))
        .unwrap();
    assert_eq!(
        question.try_recv().unwrap().unwrap().answers,
        vec![vec!["Fast"]]
    );
    runtime.apply_session_transport_event(SessionTransportEvent::PermissionResolved(
        PermissionResolutionEvent::denied("shared", None),
    ));
    runtime.apply_session_transport_event(SessionTransportEvent::TurnFinished {
        outcome: TurnOutcome::Completed,
    });
    assert_eq!(
        runtime.state().pending_permission.as_ref().unwrap().summary,
        "child"
    );
    assert_eq!(
        runtime.state().highlighted_permission_choice(),
        Some(PermissionChoice::AllowOnce)
    );
    runtime
        .handle_input_action(InputAction::PermissionActivate)
        .unwrap();
    assert_eq!(last.try_recv().unwrap(), PermissionResponse::AllowOnce);
    assert!(runtime.state().pending_permission.is_none());
    assert_eq!(runtime.state().phase, AppPhase::Completed);
}

#[test]
fn draining_session_transport_events_is_bounded_so_input_can_make_progress() {
    let (tx, rx) = mpsc::unbounded_channel();
    let mut runtime = TuiRuntime::new(
        crate::session::SessionManager::default(),
        TuiState::default(),
        rx,
        vec![AvailableModel::new("gpt-5.5", "GPT-5.5")],
        Vec::new(),
        std::env::temp_dir(),
        std::env::temp_dir(),
    );
    for index in 0..300 {
        tx.send(SessionTransportEvent::UserMessage(UserMessageEvent::new(
            format!("message-{index}"),
        )))
        .expect("queue session transport event");
    }

    runtime.try_drain_session_events();

    assert!(runtime.session_transport_rx.try_recv().is_ok());
    assert_eq!(
        runtime
            .handle_input_action(InputAction::Interrupt)
            .expect("input is processed after bounded drain"),
        None
    );
}

#[test]
fn resumed_session_restores_latest_todo_state_from_records() {
    let mut runtime = runtime();
    let records = vec![
        TranscriptRecord {
            session_id: "s".into(),
            sequence: 1,
            timestamp_ms: 0,
            context_branch_id: None,
            event: TranscriptEvent::AutoContinueChanged {
                state: crate::event_store::AutoContinueState { enabled: true },
            },
        },
        TranscriptRecord {
            session_id: "s".into(),
            sequence: 2,
            timestamp_ms: 1,
            context_branch_id: None,
            event: TranscriptEvent::TodoSnapshot {
                items: vec![TodoItem {
                    id: "t1".into(),
                    content: "inspect".into(),
                    status: TodoStatus::InProgress,
                }],
            },
        },
    ];

    runtime.apply_session_transport_event(SessionTransportEvent::SessionResumed {
        session_id: "s".into(),
        source: SessionResumeSource::Loaded,
        branch_id: crate::event_store::ROOT_CONTEXT_BRANCH_ID.into(),
        messages: Vec::new(),
        records,
        model_id: None,
        token_usage: None,
        runtime_context: event_context("s", 2),
        expert_models: indexmap::IndexMap::new(),
    });

    let todo = runtime
        .state()
        .latest_todo
        .as_ref()
        .expect("todo state restored");
    assert_eq!(todo.items.len(), 1);
    assert_eq!(todo.items[0].status, TodoStatus::InProgress);
}

#[test]
fn empty_todo_snapshot_clears_restored_todo_state() {
    let mut runtime = runtime();
    let records = vec![
        TranscriptRecord {
            session_id: "s".into(),
            sequence: 1,
            timestamp_ms: 0,
            context_branch_id: None,
            event: TranscriptEvent::TodoSnapshot {
                items: vec![TodoItem {
                    id: "t1".into(),
                    content: "inspect".into(),
                    status: TodoStatus::InProgress,
                }],
            },
        },
        TranscriptRecord {
            session_id: "s".into(),
            sequence: 2,
            timestamp_ms: 1,
            context_branch_id: None,
            event: TranscriptEvent::TodoSnapshot { items: Vec::new() },
        },
    ];
    runtime.apply_session_transport_event(SessionTransportEvent::SessionResumed {
        session_id: "s".into(),
        source: SessionResumeSource::Loaded,
        branch_id: crate::event_store::ROOT_CONTEXT_BRANCH_ID.into(),
        messages: Vec::new(),
        records,
        model_id: None,
        token_usage: None,
        runtime_context: event_context("s", 2),
        expert_models: indexmap::IndexMap::new(),
    });
    assert!(runtime.state().latest_todo.is_none());
}

#[test]
fn repeated_child_view_projection_does_not_reset_live_child_state() {
    let mut runtime = runtime();
    let event = SessionTransportEvent::ChildSessionViewed {
        parent_session_id: "parent-session".into(),
        child_session_id: "child-session".into(),
        agent_name: "explorer".into(),
        index: 0,
        total: 1,
        pool_ordinal: 1,
        in_progress_assistant_text: Some("live child output".into()),
        records: vec![],
        runtime_context: event_context("child-session", 1),
    };

    runtime.apply_session_transport_event(event.clone());
    runtime.state_mut().apply_child_session_event(
        "child-session",
        SessionEvent::AssistantDelta(AssistantDeltaEvent::new("live child output")),
    );
    runtime.apply_session_transport_event(event);

    // The projection is the complete current state, so re-applying it restores
    // the live output instead of resetting it.
    let live_outputs = runtime
        .state()
        .active_timeline()
        .items()
        .iter()
        .filter(|item| {
            matches!(item, TimelineItem::Assistant(message) if message.text == "live child output")
        })
        .count();
    assert_eq!(live_outputs, 1);
}

#[test]
fn child_view_keeps_the_stream_and_ends_with_the_recorded_report() {
    let mut runtime = runtime();
    runtime.apply_session_transport_event(SessionTransportEvent::ChildSessionViewed {
        parent_session_id: "parent-session".into(),
        child_session_id: "child-session".into(),
        agent_name: "historian".into(),
        index: 0,
        total: 1,
        pool_ordinal: 1,
        in_progress_assistant_text: None,
        records: vec![],
        runtime_context: event_context("child-session", 1),
    });
    let child_event = |event| SessionTransportEvent::ChildSessionEvent {
        child_session_id: "child-session".into(),
        agent_name: Some("historian".into()),
        parent_tool_call_id: None,
        event,
    };

    for event in [
        SessionEvent::AssistantDelta(AssistantDeltaEvent::new("{\"compartments\":[{\"end\":3}")),
        SessionEvent::AssistantDone { message_id: None },
    ] {
        runtime.apply_session_transport_event(child_event(event));
    }
    runtime.advance_assistant_typewriter_by(Duration::from_secs(2));

    let report =
        serde_json::to_string(&crate::tui::components::historian_report::tests::sample_report())
            .expect("serializable report");
    for event in [
        SessionEvent::AssistantDelta(AssistantDeltaEvent::new(report.clone())),
        SessionEvent::AssistantDone { message_id: None },
        SessionEvent::Done,
    ] {
        runtime.apply_session_transport_event(child_event(event));
    }
    runtime.advance_assistant_typewriter_by(Duration::from_secs(2));

    let assistant: Vec<&str> = runtime
        .state()
        .active_timeline()
        .items()
        .iter()
        .filter_map(|item| match item {
            TimelineItem::Assistant(message) => Some(message.text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(assistant.len(), 2);
    assert!(assistant[0].contains("\"compartments\""));
    assert!(
        crate::tui::components::historian_report::parse_report(assistant[1]).is_some(),
        "the recorded report is the last assistant item, so the child view renders it"
    );
}

#[test]
fn adjacent_child_transport_events_merge_only_within_the_same_scope() {
    let mut queue = VecDeque::new();
    for (child, delta) in [("child-a", "a"), ("child-a", "b"), ("child-b", "c")] {
        enqueue_merged_event(
            &mut queue,
            SessionTransportEvent::ChildSessionEvent {
                child_session_id: child.into(),
                agent_name: Some("explorer".into()),
                parent_tool_call_id: Some(format!("tool-{child}")),
                event: SessionEvent::AssistantDelta(AssistantDeltaEvent::new(delta)),
            },
        );
    }

    assert_eq!(queue.len(), 2);
    assert!(matches!(
        &queue[0],
        SessionTransportEvent::ChildSessionEvent {
            child_session_id,
            event: SessionEvent::AssistantDelta(event),
            ..
        } if child_session_id == "child-a" && event.delta == "ab"
    ));
    assert!(matches!(
        &queue[1],
        SessionTransportEvent::ChildSessionEvent {
            child_session_id,
            event: SessionEvent::AssistantDelta(event),
            ..
        } if child_session_id == "child-b" && event.delta == "c"
    ));
}

#[test]
fn adjacent_transport_events_merge_without_crossing_barriers() {
    let mut queue = VecDeque::new();
    enqueue_merged_event(
        &mut queue,
        SessionTransportEvent::AssistantDelta(AssistantDeltaEvent::new("a")),
    );
    enqueue_merged_event(
        &mut queue,
        SessionTransportEvent::AssistantDelta(AssistantDeltaEvent::new("b")),
    );
    enqueue_merged_event(
        &mut queue,
        SessionTransportEvent::AssistantDone { message_id: None },
    );
    enqueue_merged_event(
        &mut queue,
        SessionTransportEvent::AssistantDelta(AssistantDeltaEvent::new("c")),
    );

    assert_eq!(queue.len(), 3);
    assert!(matches!(
        &queue[0],
        SessionTransportEvent::AssistantDelta(event) if event.delta == "ab"
    ));
    assert!(matches!(
        queue[1],
        SessionTransportEvent::AssistantDone { .. }
    ));
    assert!(matches!(
        &queue[2],
        SessionTransportEvent::AssistantDelta(event) if event.delta == "c"
    ));
}

#[test]
fn deferred_transport_events_are_bounded_per_drain() {
    let (tx, rx) = mpsc::unbounded_channel();
    let mut runtime = TuiRuntime::new(
        crate::session::SessionManager::default(),
        TuiState::default(),
        rx,
        Vec::new(),
        Vec::new(),
        std::env::temp_dir(),
        std::env::temp_dir(),
    );
    runtime.session_turn_active = true;
    runtime.state_mut().phase = AppPhase::Running;
    for index in 0..(MAX_SESSION_EVENTS_PER_FRAME * 2) {
        runtime.enqueue_deferred_session_event(SessionTransportEvent::ToolStarted(
            ToolStartedEvent::new(
                format!("tool-{index}"),
                "shell__exec",
                format!("run command {index}"),
            ),
        ));
    }
    let queued = runtime.deferred_session_events.len();
    assert_eq!(queued, MAX_SESSION_EVENTS_PER_FRAME * 2);
    runtime.try_drain_session_events();
    let remaining = runtime.deferred_session_events.len();
    assert!(remaining < queued, "the drain makes forward progress");
    assert!(
        remaining > 0,
        "an open stream does not flush the backlog at once"
    );
    assert!(
        queued - remaining <= MAX_SESSION_EVENTS_PER_FRAME,
        "deferred application is frame-bounded"
    );

    drop(tx);
    for _ in 0..(MAX_SESSION_EVENTS_PER_FRAME * 2) {
        runtime.try_drain_session_events();
        if runtime.state().phase == AppPhase::Error {
            break;
        }
    }
    assert!(runtime.deferred_session_events.is_empty());
    assert_eq!(runtime.state().phase, AppPhase::Error);
    assert_eq!(
        runtime
            .state()
            .timeline
            .items()
            .iter()
            .filter(|item| matches!(item, TimelineItem::Tool(_)))
            .count(),
        queued
    );
}

#[test]
fn high_rate_incremental_backlog_preserves_done_and_tool_order() {
    let (tx, rx) = mpsc::unbounded_channel();
    let mut runtime = TuiRuntime::new(
        crate::session::SessionManager::default(),
        TuiState::default(),
        rx,
        vec![AvailableModel::new("m1", "M1")],
        Vec::new(),
        std::env::temp_dir(),
        std::env::temp_dir(),
    );
    runtime.session_turn_active = true;
    runtime.state_mut().phase = AppPhase::Running;

    const DELTAS: usize = 300;
    for index in 0..DELTAS {
        tx.send(SessionTransportEvent::AssistantDelta(
            AssistantDeltaEvent::new(format!("delta-{index}")),
        ))
        .expect("queue assistant delta");
        tx.send(SessionTransportEvent::AssistantDone { message_id: None })
            .expect("queue assistant done");
    }
    tx.send(SessionTransportEvent::ToolStarted(ToolStartedEvent::new(
        "tool-1",
        "shell__exec",
        "run command",
    )))
    .expect("queue tool start");
    tx.send(SessionTransportEvent::ToolFinished(ToolFinishedEvent::new(
        "tool-1",
        "shell__exec",
        "command completed",
        ToolOutcome::Success,
    )))
    .expect("queue tool finish");
    tx.send(SessionTransportEvent::Done)
        .expect("queue session done");

    // The sender stays alive: this test covers backlog order, not engine shutdown.
    for _ in 0..1024 {
        runtime.try_drain_session_events();
        runtime.advance_assistant_typewriter_by(Duration::from_secs(2));
        if runtime.assistant_typewriters.is_empty()
            && runtime.deferred_session_events.is_empty()
            && runtime.session_transport_rx.is_empty()
        {
            break;
        }
    }

    let assistant_texts: Vec<&str> = runtime
        .state()
        .timeline
        .items()
        .iter()
        .filter_map(|item| match item {
            TimelineItem::Assistant(message) => Some(message.text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(assistant_texts.len(), DELTAS);
    assert_eq!(assistant_texts.first().copied(), Some("delta-0"));
    assert_eq!(assistant_texts.last().copied(), Some("delta-299"));
    assert!(
        runtime
            .state()
            .timeline
            .items()
            .iter()
            .all(|item| { !matches!(item, TimelineItem::Assistant(message) if message.streaming) })
    );
    let tool_index = runtime
        .state()
        .timeline
        .items()
        .iter()
        .position(|item| matches!(item, TimelineItem::Tool(tool) if tool.call_id == "tool-1"))
        .expect("tool is retained after the assistant barriers");
    assert!(
        runtime.state().timeline.items()[..tool_index]
            .iter()
            .all(|item| matches!(item, TimelineItem::Assistant(_)))
    );
    assert!(matches!(
        runtime.state().timeline.items().iter().find_map(|item| match item {
            TimelineItem::Tool(tool) if tool.call_id == "tool-1" => Some(tool),
            _ => None,
        }),
        Some(tool) if tool.status == crate::tui::timeline::ToolExecutionStatus::Succeeded
    ));
    assert_eq!(runtime.state().phase, AppPhase::Completed);
}

#[test]
fn output_token_rate_updates_during_streaming_and_uses_final_provider_usage() {
    let mut runtime = runtime();
    let started_at = Instant::now();

    runtime.update_output_rate_sample(None, "a", started_at);
    runtime.update_output_rate_sample(None, &"a".repeat(179), started_at + Duration::from_secs(2));
    assert_eq!(runtime.state().active_output_token_rate(), Some(30));

    runtime.finish_output_rate_for_transport_event(
        &SessionTransportEvent::TokenUsage(TokenUsageEvent::with_breakdown(120, 1_000, 0, 120, 0)),
        started_at + Duration::from_secs(2),
    );

    assert_eq!(runtime.state().active_output_token_rate(), Some(60));
    assert!(runtime.output_rate_samples.is_empty());
}

#[test]
fn output_token_rate_tracks_parent_and_child_streams_independently() {
    let mut runtime = runtime();
    let started_at = Instant::now();
    runtime.update_output_rate_sample(None, "a", started_at);
    runtime.update_output_rate_sample(Some("child"), "b", started_at);
    runtime.update_output_rate_sample(None, &"a".repeat(179), started_at + Duration::from_secs(2));
    runtime.update_output_rate_sample(
        Some("child"),
        &"b".repeat(359),
        started_at + Duration::from_secs(2),
    );

    assert_eq!(runtime.state().output_token_rate, Some(30));
    runtime.state_mut().replace_child_timeline_from_records(
        &[],
        "parent",
        "child",
        "explorer",
        0,
        1,
        1,
    );
    assert_eq!(runtime.state().active_output_token_rate(), Some(60));
    assert_eq!(runtime.output_rate_samples.len(), 2);
}

#[test]
fn output_token_rate_ignores_short_tool_call_spikes() {
    let mut runtime = runtime();
    runtime.state_mut().set_output_token_rate(Some(60));
    let started_at = Instant::now();

    runtime.observe_output_rate_transport_event(
        &SessionTransportEvent::ToolPending(crate::session::ToolPendingEvent::new(
            "call-1",
            "shell__exec",
        )),
        started_at,
    );
    runtime.observe_output_rate_transport_event(
        &SessionTransportEvent::ToolStarted(crate::session::ToolStartedEvent {
            call_id: "call-1".into(),
            name: "shell__exec".into(),
            summary: "run command".into(),
            arguments: Some("x".repeat(1_500)),
        }),
        started_at + Duration::from_millis(20),
    );

    assert_eq!(runtime.state().active_output_token_rate(), Some(60));
    runtime.observe_output_rate_transport_event(
        &SessionTransportEvent::TokenUsage(TokenUsageEvent::with_breakdown(500, 1_000, 0, 500, 0)),
        started_at + Duration::from_millis(20),
    );
    assert_eq!(runtime.state().active_output_token_rate(), Some(60));
    assert!(runtime.output_rate_samples.is_empty());

    for duration_ms in [0, 20, 499] {
        runtime.update_output_rate_sample(None, "a", started_at);
        runtime.observe_output_rate_transport_event(
            &SessionTransportEvent::TokenUsage(
                TokenUsageEvent::with_breakdown(500, 1_000, 0, 500, 0)
                    .with_output_duration_ms(Some(duration_ms)),
            ),
            started_at + Duration::from_secs(2),
        );
        assert_eq!(runtime.state().active_output_token_rate(), Some(60));
        assert!(runtime.output_rate_samples.is_empty());
    }

    runtime.observe_output_rate_transport_event(
        &SessionTransportEvent::TokenUsage(
            TokenUsageEvent::with_breakdown(50, 1_000, 0, 50, 0).with_output_duration_ms(Some(500)),
        ),
        started_at + Duration::from_secs(2),
    );
    assert_eq!(runtime.state().active_output_token_rate(), Some(100));
}

#[test]
fn output_token_rate_uses_source_duration_with_or_without_visible_output() {
    for child_session_id in [None, Some("child")] {
        for visible_output in [false, true] {
            let mut runtime = runtime();
            let started_at = Instant::now();
            if visible_output {
                runtime.update_output_rate_sample(child_session_id, "a", started_at);
            }
            let usage = TokenUsageEvent::with_breakdown(800, 1_000, 0, 800, 0)
                .with_output_duration_ms(Some(8_000));
            let event = if let Some(child_session_id) = child_session_id {
                SessionTransportEvent::ChildSessionEvent {
                    child_session_id: child_session_id.into(),
                    agent_name: None,
                    parent_tool_call_id: None,
                    event: SessionEvent::TokenUsage(usage),
                }
            } else {
                SessionTransportEvent::TokenUsage(usage)
            };

            runtime
                .observe_output_rate_transport_event(&event, started_at + Duration::from_millis(5));

            let rate = if let Some(child_session_id) = child_session_id {
                runtime.state().child_output_token_rate(child_session_id)
            } else {
                runtime.state().output_token_rate
            };
            assert_eq!(rate, Some(100));
            assert!(runtime.output_rate_samples.is_empty());
        }
    }
}

#[test]
fn output_token_rate_clears_request_samples_before_applying_a_batch() {
    let events = [
        SessionTransportEvent::TokenUsage(TokenUsageEvent::with_breakdown(0, 1_000, 0, 0, 0)),
        SessionTransportEvent::RetryScheduled(crate::session::RetryLifecycleEvent {
            attempt: 1,
            max_attempts: 3,
            delay_secs: 1,
            failure: crate::model::ModelFailure::new(
                crate::model::FailurePhase::Transport,
                crate::model::FailureKind::Timeout,
            ),
        }),
        SessionTransportEvent::TurnFinished {
            outcome: TurnOutcome::Completed,
        },
        SessionTransportEvent::TurnFinished {
            outcome: TurnOutcome::Interrupted,
        },
        SessionTransportEvent::Error(ErrorEvent::new("request failed")),
        SessionTransportEvent::Done,
    ];
    for event in events {
        for child_session_id in [None, Some("child")] {
            let mut runtime = runtime();
            let started_at = Instant::now();
            runtime.update_output_rate_sample(None, "old parent", started_at);
            runtime.update_output_rate_sample(Some("child"), "old child", started_at);
            let event = if let Some(child_session_id) = child_session_id {
                SessionTransportEvent::ChildSessionEvent {
                    child_session_id: child_session_id.into(),
                    agent_name: None,
                    parent_tool_call_id: None,
                    event: event.session_event().expect("scoped session event"),
                }
            } else {
                event.clone()
            };

            runtime
                .observe_output_rate_transport_event(&event, started_at + Duration::from_secs(1));
            assert_eq!(runtime.output_rate_samples.len(), 1);
            assert_ne!(
                runtime.output_rate_samples[0].child_session_id.as_deref(),
                child_session_id
            );

            runtime.update_output_rate_sample(
                child_session_id,
                "next request",
                started_at + Duration::from_secs(2),
            );
            runtime.apply_session_transport_event(event);
            runtime.finish_output_rate_sample(
                child_session_id,
                100,
                None,
                started_at + Duration::from_millis(2_500),
            );

            let rate = if let Some(child_session_id) = child_session_id {
                runtime.state().child_output_token_rate(child_session_id)
            } else {
                runtime.state().output_token_rate
            };
            assert_eq!(rate, Some(200));
            assert_eq!(runtime.output_rate_samples.len(), 1);
        }
    }
}

#[test]
fn output_token_rate_anchors_buffered_first_chunk_to_request_start() {
    for child_session_id in [None, Some("child")] {
        let mut runtime = runtime();
        let started_at = Instant::now();
        let prepared =
            TokenUsageEvent::with_breakdown(1_000, 100_000, 1_000, 0, 0).with_prepared(true);
        let prepared_event = if let Some(child_session_id) = child_session_id {
            SessionTransportEvent::ChildSessionEvent {
                child_session_id: child_session_id.into(),
                agent_name: None,
                parent_tool_call_id: None,
                event: SessionEvent::TokenUsage(prepared),
            }
        } else {
            SessionTransportEvent::PreparedTokenUsage(prepared)
        };
        let burst_event = if let Some(child_session_id) = child_session_id {
            SessionTransportEvent::ChildSessionEvent {
                child_session_id: child_session_id.into(),
                agent_name: None,
                parent_tool_call_id: None,
                event: SessionEvent::AssistantDelta(crate::session::AssistantDeltaEvent::new(
                    "x".repeat(30_000),
                )),
            }
        } else {
            SessionTransportEvent::AssistantDelta(crate::session::AssistantDeltaEvent::new(
                "x".repeat(30_000),
            ))
        };
        let tail_event = if let Some(child_session_id) = child_session_id {
            SessionTransportEvent::ChildSessionEvent {
                child_session_id: child_session_id.into(),
                agent_name: None,
                parent_tool_call_id: None,
                event: SessionEvent::AssistantDelta(crate::session::AssistantDeltaEvent::new("!")),
            }
        } else {
            SessionTransportEvent::AssistantDelta(crate::session::AssistantDeltaEvent::new("!"))
        };

        runtime.observe_output_rate_transport_event(&prepared_event, started_at);
        runtime.observe_output_rate_transport_event(
            &burst_event,
            started_at + Duration::from_secs(10),
        );
        let rate_at_burst = if let Some(child_session_id) = child_session_id {
            runtime.state().child_output_token_rate(child_session_id)
        } else {
            runtime.state().output_token_rate
        };
        assert_eq!(rate_at_burst, Some(1_000));

        runtime.observe_output_rate_transport_event(
            &tail_event,
            started_at + Duration::from_millis(10_500),
        );
        let rate_at_tail = if let Some(child_session_id) = child_session_id {
            runtime.state().child_output_token_rate(child_session_id)
        } else {
            runtime.state().output_token_rate
        };
        assert_eq!(rate_at_tail, Some(988));
    }
}

#[test]
fn output_token_rate_limits_first_update_of_a_new_request() {
    let mut runtime = runtime();
    runtime.state_mut().set_output_token_rate(Some(60));
    let started_at = Instant::now();

    runtime.update_output_rate_sample(None, "x", started_at);
    runtime.update_output_rate_sample(
        None,
        &"x".repeat(1_499),
        started_at + Duration::from_millis(500),
    );

    assert_eq!(runtime.state().active_output_token_rate(), Some(120));
}

#[test]
fn output_token_rate_limits_sudden_increases() {
    let mut runtime = runtime();
    let started_at = Instant::now();

    runtime.update_output_rate_sample(None, &"a".repeat(90), started_at);
    runtime.update_output_rate_sample(None, "", started_at + Duration::from_secs(1));
    assert_eq!(runtime.state().active_output_token_rate(), Some(30));

    runtime.update_output_rate_sample(
        None,
        &"b".repeat(3_000),
        started_at + Duration::from_millis(1_300),
    );

    assert_eq!(runtime.state().active_output_token_rate(), Some(60));
}

#[test]
fn output_token_rate_includes_reasoning_and_tool_call_model_output() {
    let mut runtime = runtime();
    let started_at = Instant::now();

    runtime.observe_output_rate_transport_event(
        &SessionTransportEvent::ReasoningDelta(crate::session::ReasoningDeltaEvent::at(
            "reasoning",
            "a".repeat(90),
            started_at,
        )),
        started_at,
    );
    runtime.observe_output_rate_transport_event(
        &SessionTransportEvent::ToolPending(crate::session::ToolPendingEvent::new(
            "call-1",
            "shell__exec",
        )),
        started_at + Duration::from_secs(1),
    );
    runtime.observe_output_rate_transport_event(
        &SessionTransportEvent::ToolStarted(crate::session::ToolStartedEvent {
            call_id: "call-1".into(),
            name: "shell__exec".into(),
            summary: "run command".into(),
            arguments: Some("b".repeat(78)),
        }),
        started_at + Duration::from_secs(2),
    );

    assert_eq!(runtime.state().active_output_token_rate(), Some(33));
}

#[test]
fn child_user_message_keeps_previous_output_token_rate() {
    let mut runtime = runtime();
    runtime
        .state_mut()
        .set_child_output_token_rate("child", Some(60));
    runtime.output_rate_samples.push(super::OutputRateSample {
        child_session_id: Some("child".into()),
        started_at: Instant::now(),
        streamed_bytes: 180,
        displayed_rate: Some(60.0),
        last_display_at: None,
    });

    let event = SessionTransportEvent::ChildSessionEvent {
        child_session_id: "child".into(),
        agent_name: Some("explorer".into()),
        parent_tool_call_id: None,
        event: SessionEvent::UserMessage(UserMessageEvent::new("next turn")),
    };
    runtime.observe_output_rate_transport_event(&event, Instant::now());
    runtime.apply_session_transport_event(event);

    runtime.state_mut().replace_child_timeline_from_records(
        &[],
        "parent",
        "child",
        "explorer",
        0,
        1,
        1,
    );
    assert_eq!(runtime.state().active_output_token_rate(), Some(60));
    assert!(runtime.output_rate_samples.is_empty());
}

#[test]
fn assistant_typewriter_reveals_text_across_frames() {
    let mut runtime = runtime();
    runtime.consume_session_transport_event(SessionTransportEvent::AssistantDelta(
        AssistantDeltaEvent::new("abcdefghijklmnopqrst"),
    ));

    assert!(runtime.state().timeline.items().is_empty());
    runtime.advance_assistant_typewriter_by(TUI_FRAME_POLL_INTERVAL);
    let first = match runtime.state().timeline.items().last() {
        Some(TimelineItem::Assistant(message)) => message.text.clone(),
        other => panic!("expected assistant message, got {other:?}"),
    };
    assert!(!first.is_empty());
    assert!(first.len() < 20, "first frame revealed {first:?}");

    runtime.advance_assistant_typewriter_by(TUI_FRAME_POLL_INTERVAL);
    let second = match runtime.state().timeline.items().last() {
        Some(TimelineItem::Assistant(message)) => message.text.clone(),
        other => panic!("expected assistant message, got {other:?}"),
    };
    assert!(second.len() > first.len());
    assert!(second.len() < 20, "second frame revealed {second:?}");
}

#[test]
fn assistant_typewriter_preserves_grapheme_clusters_split_across_deltas() {
    for (first, second, expected) in [
        ("e", "\u{301}x", "e\u{301}"),
        ("👩", "‍💻x", "👩‍💻"),
        ("\r", "\nx", "\r\n"),
    ] {
        let now = Instant::now();
        let stream = AssistantDeltaStream {
            child_session_id: None,
            parent_tool_call_id: None,
            message_id: None,
        };
        let mut typewriter = AssistantTypewriter::new(stream, None, now);
        typewriter.push(first, now);
        typewriter.push(second, now + Duration::from_millis(5));
        assert_eq!(typewriter.pending_graphemes(), 2, "{first:?} + {second:?}");

        assert_eq!(
            typewriter.take_frame(now + Duration::from_millis(10)),
            expected,
            "{first:?} + {second:?}"
        );
        assert_eq!(typewriter.pending_text(), "x");
        assert_eq!(typewriter.pending_graphemes(), 1, "{first:?} + {second:?}");

        assert_eq!(typewriter.take_frame(now + Duration::from_millis(20)), "x");
        assert!(typewriter.pending_text().is_empty());
        assert_eq!(typewriter.pending_graphemes(), 0, "{first:?} + {second:?}");

        assert_eq!(typewriter.take_frame(now + Duration::from_millis(600)), "");
        typewriter.push("cd", now + Duration::from_millis(600));
        assert_eq!(typewriter.take_frame(now + Duration::from_millis(605)), "");
        assert_eq!(typewriter.pending_text(), "cd");
    }
}

#[test]
fn assistant_typewriter_preserves_grapheme_clusters() {
    let mut runtime = runtime();
    runtime.consume_session_transport_event(SessionTransportEvent::AssistantDelta(
        AssistantDeltaEvent::new("👨‍👩‍👧‍👦e\u{301}x"),
    ));

    runtime.advance_assistant_typewriter_by(Duration::from_millis(17));
    assert!(matches!(
        runtime.state().timeline.items().last(),
        Some(TimelineItem::Assistant(message)) if message.text == "👨‍👩‍👧‍👦"
    ));

    runtime.advance_assistant_typewriter_by(Duration::from_millis(17));
    assert!(matches!(
        runtime.state().timeline.items().last(),
        Some(TimelineItem::Assistant(message)) if message.text == "👨‍👩‍👧‍👦e\u{301}"
    ));
}

#[test]
fn assistant_typewriter_does_not_bank_budget_between_deltas() {
    let now = Instant::now();
    let stream = AssistantDeltaStream {
        child_session_id: None,
        parent_tool_call_id: None,
        message_id: None,
    };
    let mut typewriter = AssistantTypewriter::new(stream, None, now);
    typewriter.push("ab", now);
    assert_eq!(
        typewriter.take_frame(now + Duration::from_millis(100)),
        "ab"
    );
    assert!(typewriter.pending_text().is_empty());

    assert_eq!(typewriter.take_frame(now + Duration::from_millis(600)), "");
    typewriter.push("cd", now + Duration::from_millis(600));
    assert_eq!(typewriter.take_frame(now + Duration::from_millis(610)), "");
    assert_eq!(typewriter.pending_text(), "cd");
}

#[test]
fn a_tool_event_is_not_blocked_behind_streamed_text() {
    let mut runtime = runtime();
    for _ in 0..40 {
        runtime.consume_session_transport_event(SessionTransportEvent::AssistantDelta(
            AssistantDeltaEvent::new("streamed text "),
        ));
    }
    runtime.consume_session_transport_event(SessionTransportEvent::ToolStarted(
        ToolStartedEvent::new("call-1", "shell__exec", "run a command"),
    ));

    runtime.advance_assistant_typewriter_by(TUI_FRAME_POLL_INTERVAL);

    assert!(
        runtime
            .state()
            .timeline
            .items()
            .iter()
            .any(|item| matches!(item, TimelineItem::Tool(_))),
        "a tool card must not wait for the streamed text to finish"
    );
}

#[test]
fn assistant_typewriter_keeps_live_stream_state_between_deltas() {
    let mut runtime = runtime();
    runtime.consume_session_transport_event(SessionTransportEvent::AssistantDelta(
        AssistantDeltaEvent::new("ab"),
    ));
    runtime.advance_assistant_typewriter_by(Duration::from_millis(100));

    assert!(!runtime.assistant_typewriters.is_empty());
    runtime.advance_assistant_typewriter_by(Duration::from_millis(500));
    let before = match runtime.state().timeline.items().last() {
        Some(TimelineItem::Assistant(message)) => message.text.clone(),
        other => panic!("expected assistant message, got {other:?}"),
    };
    runtime.consume_session_transport_event(SessionTransportEvent::AssistantDelta(
        AssistantDeltaEvent::new("cd"),
    ));
    runtime.advance_assistant_typewriter_by(Duration::from_millis(10));

    let after = match runtime.state().timeline.items().last() {
        Some(TimelineItem::Assistant(message)) => message.text.as_str(),
        other => panic!("expected assistant message, got {other:?}"),
    };
    let pending = runtime
        .assistant_typewriters
        .first()
        .as_ref()
        .map(|typewriter| typewriter.pending_text())
        .expect("typewriter remains active");
    assert_eq!(format!("{after}{pending}"), "abcd");
    assert!(
        after.len() <= before.len() + 1,
        "released {after:?} after {before:?}"
    );
}

#[test]
fn assistant_done_waits_for_typewriter_to_drain() {
    let mut runtime = runtime();
    runtime.consume_session_transport_event(SessionTransportEvent::AssistantDelta(
        AssistantDeltaEvent::new("smooth output"),
    ));
    runtime
        .consume_session_transport_event(SessionTransportEvent::AssistantDone { message_id: None });

    assert!(runtime.state().timeline.items().is_empty());
    assert_eq!(runtime.deferred_session_events.len(), 1);

    for _ in 0..8 {
        runtime.advance_assistant_typewriter_by(TUI_FRAME_POLL_INTERVAL);
    }

    assert!(runtime.assistant_typewriters.is_empty());
    assert!(runtime.deferred_session_events.is_empty());
    assert!(matches!(
        runtime.state().timeline.items().last(),
        Some(TimelineItem::Assistant(message))
            if message.text == "smooth output" && !message.streaming
    ));
}

#[test]
fn deferred_events_keep_later_deltas_behind_the_barrier() {
    let mut runtime = runtime();
    runtime.consume_session_transport_event(SessionTransportEvent::AssistantDelta(
        AssistantDeltaEvent::new("before"),
    ));
    runtime
        .consume_session_transport_event(SessionTransportEvent::AssistantDone { message_id: None });
    runtime.consume_session_transport_event(SessionTransportEvent::AssistantDelta(
        AssistantDeltaEvent::new("after"),
    ));

    runtime.flush_session_events();

    assert_eq!(runtime.state().timeline.items().len(), 2);
    assert!(matches!(
        &runtime.state().timeline.items()[0],
        TimelineItem::Assistant(message) if message.text == "before" && !message.streaming
    ));
    assert!(matches!(
        &runtime.state().timeline.items()[1],
        TimelineItem::Assistant(message) if message.text == "after" && message.streaming
    ));
}

#[test]
fn child_view_navigation_preserves_complete_structured_result() {
    let mut runtime = runtime();
    runtime.apply_session_transport_event(SessionTransportEvent::ChildSessionViewed {
        parent_session_id: "parent-session".into(),
        child_session_id: "child-session".into(),
        agent_name: "explorer".into(),
        index: 0,
        total: 1,
        pool_ordinal: 1,
        in_progress_assistant_text: None,
        records: vec![],
        runtime_context: event_context("child-session", 1),
    });

    let result = "<subagent_report><status>completed</status><summary>Structured result survives parent and child view navigation</summary><finding>The already streamed result remains visible</finding><finding>Later delta content is appended to the same result</finding><file_read>src/tui/runtime.rs</file_read><validation>view navigation completed immediately</validation></subagent_report>".to_string();
    let split_at = result.find("<validation>").expect("validation tag");
    let (initial, later) = result.split_at(split_at);

    runtime.consume_session_transport_event(SessionTransportEvent::ChildSessionEvent {
        child_session_id: "child-session".into(),
        agent_name: Some("explorer".into()),
        parent_tool_call_id: Some("parent-tool".into()),
        event: SessionEvent::AssistantDelta(AssistantDeltaEvent::new(initial)),
    });
    runtime.advance_assistant_typewriter_by(Duration::from_secs(2));
    runtime
        .handle_input_action(InputAction::ChildParent)
        .expect("parent navigation is accepted")
        .expect("parent navigation command");
    assert!(!runtime.state().transcript_view.is_child());

    runtime.consume_session_transport_event(SessionTransportEvent::ChildSessionEvent {
        child_session_id: "child-session".into(),
        agent_name: Some("explorer".into()),
        parent_tool_call_id: Some("parent-tool".into()),
        event: SessionEvent::AssistantDelta(AssistantDeltaEvent::new(later)),
    });
    runtime.consume_session_transport_event(SessionTransportEvent::ChildSessionViewed {
        parent_session_id: "parent-session".into(),
        child_session_id: "child-session".into(),
        agent_name: "explorer".into(),
        index: 0,
        total: 1,
        pool_ordinal: 1,
        in_progress_assistant_text: Some(result.clone()),
        records: vec![],
        runtime_context: event_context("child-session", 1),
    });

    assert!(runtime.state().transcript_view.is_child());
    assert!(runtime.assistant_typewriters.is_empty());
    assert!(runtime.deferred_session_events.is_empty());
    assert!(matches!(
        runtime.state().active_timeline().items().last(),
        Some(TimelineItem::Assistant(message))
            if message.text == result
                && crate::subagent::try_parse_structured_subagent_result(&message.text).is_some()
    ));
    let rendered =
        crate::tui::components::transcript::transcript_lines(runtime.state(), Theme::dark(), 80)
            .into_iter()
            .map(|line| line.to_string())
            .collect::<Vec<_>>()
            .join("\n");
    assert!(
        rendered.contains("Structured result survives parent and child view navigation"),
        "{rendered}"
    );
    assert!(!rendered.contains('…'), "{rendered}");
}

#[test]
fn deferred_child_view_navigation_completes_with_ordered_structured_result() {
    let mut runtime = runtime();
    runtime.apply_session_transport_event(SessionTransportEvent::ChildSessionViewed {
        parent_session_id: "parent-session".into(),
        child_session_id: "child-session".into(),
        agent_name: "explorer".into(),
        index: 0,
        total: 1,
        pool_ordinal: 1,
        in_progress_assistant_text: None,
        records: vec![],
        runtime_context: event_context("child-session", 1),
    });
    runtime
        .handle_input_action(InputAction::ChildParent)
        .expect("parent navigation is accepted")
        .expect("parent navigation command");

    let result = serde_json::json!({
        "status": "completed",
        "summary": "Deferred view projection keeps the complete result",
        "findings": ["AssistantDone remains ordered before the child snapshot"],
        "files_read": [],
        "files_changed": [],
        "commands_run": [],
        "validation": [],
        "blockers": [],
        "next_steps": []
    })
    .to_string();
    runtime.consume_session_transport_event(SessionTransportEvent::ChildSessionEvent {
        child_session_id: "child-session".into(),
        agent_name: Some("explorer".into()),
        parent_tool_call_id: Some("parent-tool".into()),
        event: SessionEvent::AssistantDelta(AssistantDeltaEvent::new(result.clone())),
    });
    runtime.consume_session_transport_event(SessionTransportEvent::ChildSessionEvent {
        child_session_id: "child-session".into(),
        agent_name: Some("explorer".into()),
        parent_tool_call_id: Some("parent-tool".into()),
        event: SessionEvent::AssistantDone { message_id: None },
    });
    runtime.consume_session_transport_event(SessionTransportEvent::ChildSessionViewed {
        parent_session_id: "parent-session".into(),
        child_session_id: "child-session".into(),
        agent_name: "explorer".into(),
        index: 0,
        total: 1,
        pool_ordinal: 1,
        in_progress_assistant_text: None,
        records: vec![TranscriptRecord {
            session_id: "child-session".into(),
            sequence: 1,
            timestamp_ms: 0,
            context_branch_id: None,
            event: TranscriptEvent::AssistantMessage {
                content: result.clone(),
            },
        }],
        runtime_context: event_context("child-session", 1),
    });

    assert!(!runtime.state().transcript_view.is_child());
    assert_eq!(runtime.deferred_session_events.len(), 2);
    runtime.advance_assistant_typewriter_by(TUI_FRAME_POLL_INTERVAL);

    assert!(runtime.state().transcript_view.is_child());
    assert!(runtime.assistant_typewriters.is_empty());
    assert!(runtime.deferred_session_events.is_empty());
    assert!(matches!(
        runtime.state().active_timeline().items().last(),
        Some(TimelineItem::Assistant(message))
            if message.text == result && !message.streaming
    ));
}

#[test]
fn child_delta_flush_before_parent_view_preserves_child_projection() {
    let (tx, rx) = mpsc::unbounded_channel();
    let mut runtime = TuiRuntime::new(
        crate::session::SessionManager::default(),
        TuiState::default(),
        rx,
        Vec::new(),
        Vec::new(),
        std::env::temp_dir(),
        std::env::temp_dir(),
    );

    tx.send(SessionTransportEvent::ChildSessionViewed {
        parent_session_id: "parent-session".into(),
        child_session_id: "child-session".into(),
        agent_name: "explorer".into(),
        index: 0,
        total: 1,
        pool_ordinal: 1,
        in_progress_assistant_text: None,
        records: vec![],
        runtime_context: event_context("child-session", 1),
    })
    .expect("queue initial child view");
    runtime.try_drain_session_events();

    tx.send(SessionTransportEvent::ChildSessionEvent {
        child_session_id: "child-session".into(),
        agent_name: Some("explorer".into()),
        parent_tool_call_id: Some("parent-tool".into()),
        event: SessionEvent::AssistantDelta(AssistantDeltaEvent::new("child live delta")),
    })
    .expect("queue child delta");
    tx.send(SessionTransportEvent::ParentSessionViewed {
        session_id: "parent-session".into(),
        branch_id: ROOT_CONTEXT_BRANCH_ID.into(),
        records: vec![],
        model_id: None,
        token_usage: None,
        runtime_context: event_context("parent-session", 1),
    })
    .expect("queue parent view");
    runtime.try_drain_session_events();
    assert!(!runtime.state().transcript_view.is_child());

    tx.send(SessionTransportEvent::ChildSessionViewed {
        parent_session_id: "parent-session".into(),
        child_session_id: "child-session".into(),
        agent_name: "explorer".into(),
        index: 0,
        total: 1,
        pool_ordinal: 1,
        in_progress_assistant_text: Some("child live delta".into()),
        records: vec![],
        runtime_context: event_context("child-session", 1),
    })
    .expect("queue child view after parent view");
    runtime.try_drain_session_events();
    render_runtime_transcript(&mut runtime);

    assert!(matches!(
        runtime.state().active_timeline().items().last(),
        Some(TimelineItem::Assistant(message)) if message.text == "child live delta"
    ));
}

#[test]
fn child_interrupt_does_not_drop_parent_tool_terminal_state_after_parent_view() {
    let (tx, rx) = mpsc::unbounded_channel();
    let mut runtime = TuiRuntime::new(
        crate::session::SessionManager::default(),
        TuiState::default(),
        rx,
        Vec::new(),
        Vec::new(),
        std::env::temp_dir(),
        std::env::temp_dir(),
    );

    runtime.apply_session_transport_event(SessionTransportEvent::ToolStarted(
        ToolStartedEvent::new("parent-tool", "shell__exec", "run command"),
    ));
    tx.send(SessionTransportEvent::ChildSessionViewed {
        parent_session_id: "parent-session".into(),
        child_session_id: "child-session".into(),
        agent_name: "explorer".into(),
        index: 0,
        total: 1,
        pool_ordinal: 1,
        in_progress_assistant_text: None,
        records: vec![],
        runtime_context: event_context("child-session", 1),
    })
    .expect("queue child view");
    tx.send(SessionTransportEvent::ChildSessionEvent {
        child_session_id: "child-session".into(),
        agent_name: Some("explorer".into()),
        parent_tool_call_id: Some("parent-tool".into()),
        event: SessionEvent::Interrupted,
    })
    .expect("queue child interrupt");
    tx.send(SessionTransportEvent::ToolFinished(ToolFinishedEvent::new(
        "parent-tool",
        "shell__exec",
        "command completed",
        ToolOutcome::Success,
    )))
    .expect("queue parent tool finish while child view is active");
    runtime.try_drain_session_events();
    render_runtime_transcript(&mut runtime);

    tx.send(SessionTransportEvent::ParentSessionViewed {
        session_id: "parent-session".into(),
        branch_id: ROOT_CONTEXT_BRANCH_ID.into(),
        records: vec![TranscriptRecord {
            session_id: "parent-session".into(),
            sequence: 1,
            timestamp_ms: 0,
            context_branch_id: None,
            event: TranscriptEvent::ToolCallStarted {
                call_id: "parent-tool".into(),
                name: "shell__exec".into(),
                args: serde_json::json!({ "command": "run command" }),
            },
        }],
        model_id: None,
        token_usage: None,
        runtime_context: event_context("parent-session", 1),
    })
    .expect("queue parent view after child interruption and parent finish");
    runtime.try_drain_session_events();
    render_runtime_transcript(&mut runtime);

    assert!(matches!(
        runtime.state().active_timeline().items().iter().find_map(|item| {
            match item {
                TimelineItem::Tool(tool) if tool.call_id == "parent-tool" => Some(tool),
                _ => None,
            }
        }),
        Some(tool) if tool.status == crate::tui::timeline::ToolExecutionStatus::Succeeded
    ));
}

#[test]
fn parent_view_navigation_with_live_parent_restores_parent_view() {
    let mut runtime = runtime();
    runtime.session_turn_active = true;
    runtime.state_mut().phase = AppPhase::Running;
    runtime.apply_session_transport_event(SessionTransportEvent::ChildSessionViewed {
        parent_session_id: "parent-session".into(),
        child_session_id: "child-session".into(),
        agent_name: "explorer".into(),
        index: 0,
        total: 1,
        pool_ordinal: 1,
        in_progress_assistant_text: None,
        records: vec![],
        runtime_context: event_context("child-session", 1),
    });

    runtime.apply_session_transport_event(SessionTransportEvent::ParentSessionViewed {
        session_id: "parent-session".into(),
        branch_id: ROOT_CONTEXT_BRANCH_ID.into(),
        records: vec![],
        model_id: None,
        token_usage: None,
        runtime_context: event_context("parent-session", 1),
    });
    render_runtime_transcript(&mut runtime);

    assert!(!runtime.state().transcript_view.is_child());
    assert!(
        runtime
            .state()
            .child_timeline_cache_contains("child-session")
    );
}

#[test]
fn background_child_event_updates_cached_child_lifecycle() {
    let mut runtime = runtime();
    runtime.apply_session_transport_event(SessionTransportEvent::ChildSessionEvent {
        child_session_id: "background-child".into(),
        agent_name: Some("fixer".into()),
        parent_tool_call_id: None,
        event: SessionEvent::Error(crate::tui::events::ErrorEvent::new("failed")),
    });

    assert_eq!(runtime.state().phase, AppPhase::Idle);
    assert_eq!(
        runtime.state().cached_child_phase("background-child"),
        Some(AppPhase::Error)
    );
}

#[test]
fn background_child_cache_is_bounded_and_evicted_children_keep_summary_state() {
    let mut runtime = runtime();
    for index in 0..(MAX_CACHED_CHILD_TIMELINES + 4) {
        let child_session_id = format!("background-child-{index}");
        runtime.apply_session_transport_event(SessionTransportEvent::ChildSessionEvent {
            child_session_id: child_session_id.clone(),
            agent_name: Some("fixer".into()),
            parent_tool_call_id: None,
            event: SessionEvent::AssistantDelta(AssistantDeltaEvent::new(format!(
                "output-{index}"
            ))),
        });
        runtime.apply_session_transport_event(SessionTransportEvent::ChildSessionEvent {
            child_session_id,
            agent_name: Some("fixer".into()),
            parent_tool_call_id: None,
            event: SessionEvent::Done,
        });
    }

    assert_eq!(runtime.state().child_timeline_cache_len(), 0);
    assert!(
        !runtime
            .state()
            .child_timeline_cache_contains("background-child-0")
    );
    assert_eq!(
        runtime.state().cached_child_phase("background-child-0"),
        Some(AppPhase::Completed)
    );
}

#[test]
fn evicted_child_summary_absorbs_later_terminal_events_without_rehydrating_timeline() {
    let mut runtime = runtime();
    for index in 0..(MAX_CACHED_CHILD_TIMELINES + 1) {
        runtime.apply_session_transport_event(SessionTransportEvent::ChildSessionEvent {
            child_session_id: format!("background-child-{index}"),
            agent_name: Some("fixer".into()),
            parent_tool_call_id: None,
            event: SessionEvent::AssistantDelta(AssistantDeltaEvent::new("output")),
        });
    }
    let cache_len_before = runtime.state().child_timeline_cache_len();
    runtime.apply_session_transport_event(SessionTransportEvent::ChildSessionEvent {
        child_session_id: "background-child-0".into(),
        agent_name: Some("fixer".into()),
        parent_tool_call_id: None,
        event: SessionEvent::Error(crate::tui::events::ErrorEvent::new("failed")),
    });

    assert!(
        !runtime
            .state()
            .child_timeline_cache_contains("background-child-0")
    );
    assert!(runtime.state().child_timeline_cache_len() <= cache_len_before);
    assert_eq!(
        runtime.state().cached_child_phase("background-child-0"),
        Some(AppPhase::Error)
    );
}

#[test]
fn background_child_terminal_preserves_parent_interrupt_confirmation() {
    let mut runtime = runtime();
    runtime.session_turn_active = true;
    runtime.state_mut().phase = AppPhase::Running;
    assert_eq!(
        runtime
            .handle_input_action(InputAction::Interrupt)
            .expect("first interrupt hint succeeds"),
        None
    );

    runtime.apply_session_transport_event(SessionTransportEvent::ChildSessionEvent {
        child_session_id: "background-child".into(),
        agent_name: Some("fixer".into()),
        parent_tool_call_id: None,
        event: SessionEvent::Done,
    });

    assert_eq!(
        runtime
            .handle_input_action(InputAction::Interrupt)
            .expect("child terminal does not reset parent confirmation"),
        Some(RuntimeCommand::Interrupt)
    );
}

#[test]
fn unseen_child_terminal_then_first_view_loads_snapshot_history() {
    let mut runtime = runtime();
    runtime.apply_session_transport_event(SessionTransportEvent::ChildSessionEvent {
        child_session_id: "background-child".into(),
        agent_name: Some("fixer".into()),
        parent_tool_call_id: None,
        event: SessionEvent::Done,
    });

    runtime.apply_session_transport_event(SessionTransportEvent::ChildSessionViewed {
        parent_session_id: "parent-session".into(),
        child_session_id: "background-child".into(),
        agent_name: "fixer".into(),
        index: 0,
        total: 1,
        pool_ordinal: 1,
        in_progress_assistant_text: None,
        records: vec![TranscriptRecord {
            session_id: "background-child".into(),
            sequence: 1,
            timestamp_ms: 0,
            context_branch_id: None,
            event: TranscriptEvent::AssistantMessage {
                content: "persisted child history".into(),
            },
        }],
        runtime_context: event_context("background-child", 1),
    });
    render_runtime_transcript(&mut runtime);

    assert!(matches!(
        runtime.state().active_timeline().items().last(),
        Some(TimelineItem::Assistant(message)) if message.text == "persisted child history"
    ));
    assert_eq!(
        runtime
            .state()
            .child_view_metadata()
            .map(|metadata| metadata.record_count),
        Some(1)
    );
}

#[test]
fn unloaded_child_partial_timeline_is_replaced_by_complete_first_view_snapshot() {
    let mut runtime = runtime();
    runtime.apply_session_transport_event(SessionTransportEvent::ChildSessionEvent {
        child_session_id: "background-child".into(),
        agent_name: Some("fixer".into()),
        parent_tool_call_id: None,
        event: SessionEvent::AssistantDelta(AssistantDeltaEvent::new("partial live history")),
    });
    let records = (1..=50)
        .map(|sequence| TranscriptRecord {
            session_id: "background-child".into(),
            sequence,
            timestamp_ms: sequence as u128,
            context_branch_id: None,
            event: TranscriptEvent::AssistantMessage {
                content: format!("persisted child history {sequence}"),
            },
        })
        .collect::<Vec<_>>();

    runtime.apply_session_transport_event(SessionTransportEvent::ChildSessionViewed {
        parent_session_id: "parent-session".into(),
        child_session_id: "background-child".into(),
        agent_name: "fixer".into(),
        index: 0,
        total: 1,
        pool_ordinal: 1,
        in_progress_assistant_text: None,
        records,
        runtime_context: event_context("background-child", 50),
    });

    assert_eq!(runtime.state().active_timeline().items().len(), 50);
    assert!(matches!(
        runtime.state().active_timeline().items().first(),
        Some(TimelineItem::Assistant(message)) if message.text == "persisted child history 1"
    ));
    render_runtime_transcript(&mut runtime);
    runtime.state_mut().scroll_transcript_up(usize::MAX);
    render_runtime_transcript(&mut runtime);
    assert_eq!(runtime.state().last_transcript_scroll_top, 0);
}

#[test]
fn child_context_update_does_not_block_later_snapshot_growth() {
    let mut runtime = runtime();
    runtime.apply_session_transport_event(SessionTransportEvent::ChildSessionViewed {
        parent_session_id: "parent-session".into(),
        child_session_id: "child-session".into(),
        agent_name: "explorer".into(),
        index: 0,
        total: 1,
        pool_ordinal: 1,
        in_progress_assistant_text: None,
        records: vec![],
        runtime_context: event_context("child-session", 1),
    });
    runtime.apply_session_transport_event(SessionTransportEvent::ChildSessionEvent {
        child_session_id: "child-session".into(),
        agent_name: Some("explorer".into()),
        parent_tool_call_id: None,
        event: SessionEvent::RuntimeContextUpdated(
            crate::tui::events::RuntimeContextUpdatedEvent {
                context: event_context("child-session", 2),
                disposition: crate::tui::events::RuntimeContextDisposition::Advance,
            },
        ),
    });

    runtime.apply_session_transport_event(SessionTransportEvent::ChildSessionViewed {
        parent_session_id: "parent-session".into(),
        child_session_id: "child-session".into(),
        agent_name: "explorer".into(),
        index: 0,
        total: 1,
        pool_ordinal: 1,
        in_progress_assistant_text: None,
        records: vec![TranscriptRecord {
            session_id: "child-session".into(),
            sequence: 1,
            timestamp_ms: 0,
            context_branch_id: None,
            event: TranscriptEvent::AssistantMessage {
                content: "snapshot after context update".into(),
            },
        }],
        runtime_context: event_context("child-session", 2),
    });
    render_runtime_transcript(&mut runtime);

    assert!(matches!(
        runtime.state().active_timeline().items().last(),
        Some(TimelineItem::Assistant(message)) if message.text == "snapshot after context update"
    ));
}

#[test]
fn child_terminal_snapshot_refresh_preserves_canonical_projection() {
    let mut runtime = runtime();
    runtime.apply_session_transport_event(SessionTransportEvent::ChildSessionViewed {
        parent_session_id: "parent-session".into(),
        child_session_id: "child-session".into(),
        agent_name: "explorer".into(),
        index: 0,
        total: 1,
        pool_ordinal: 1,
        in_progress_assistant_text: None,
        records: vec![],
        runtime_context: event_context("child-session", 1),
    });
    runtime.apply_session_transport_event(SessionTransportEvent::ChildSessionEvent {
        child_session_id: "child-session".into(),
        agent_name: Some("explorer".into()),
        parent_tool_call_id: None,
        event: SessionEvent::AssistantDelta(AssistantDeltaEvent::new("final live output")),
    });
    runtime.apply_session_transport_event(SessionTransportEvent::ChildSessionEvent {
        child_session_id: "child-session".into(),
        agent_name: Some("explorer".into()),
        parent_tool_call_id: None,
        event: SessionEvent::Done,
    });
    runtime.apply_session_transport_event(SessionTransportEvent::ChildSessionViewed {
        parent_session_id: "parent-session".into(),
        child_session_id: "child-session".into(),
        agent_name: "explorer".into(),
        index: 0,
        total: 1,
        pool_ordinal: 1,
        in_progress_assistant_text: None,
        records: vec![
            TranscriptRecord {
                session_id: "child-session".into(),
                sequence: 1,
                timestamp_ms: 0,
                context_branch_id: None,
                event: TranscriptEvent::SessionStarted {
                    model: "gpt-child".into(),
                },
            },
            TranscriptRecord {
                session_id: "child-session".into(),
                sequence: 2,
                timestamp_ms: 1,
                context_branch_id: None,
                event: TranscriptEvent::AssistantMessage {
                    content: "final live output".into(),
                },
            },
        ],
        runtime_context: event_context("child-session", 1),
    });
    render_runtime_transcript(&mut runtime);

    assert!(matches!(
        runtime.state().active_timeline().items().last(),
        Some(TimelineItem::Assistant(message)) if message.text == "final live output"
    ));
}

#[test]
fn child_view_snapshot_growth_preserves_unpersisted_live_delta() {
    let (tx, rx) = mpsc::unbounded_channel();
    let mut runtime = TuiRuntime::new(
        crate::session::SessionManager::default(),
        TuiState::default(),
        rx,
        Vec::new(),
        Vec::new(),
        std::env::temp_dir(),
        std::env::temp_dir(),
    );

    tx.send(SessionTransportEvent::ChildSessionViewed {
        parent_session_id: "parent-session".into(),
        child_session_id: "child-session".into(),
        agent_name: "explorer".into(),
        index: 0,
        total: 1,
        pool_ordinal: 1,
        in_progress_assistant_text: None,
        records: vec![],
        runtime_context: event_context("child-session", 1),
    })
    .expect("queue initial child view");
    tx.send(SessionTransportEvent::ChildSessionEvent {
        child_session_id: "child-session".into(),
        agent_name: Some("explorer".into()),
        parent_tool_call_id: None,
        event: SessionEvent::AssistantDelta(AssistantDeltaEvent::new("unpersisted live delta")),
    })
    .expect("queue child delta");
    tx.send(SessionTransportEvent::ChildSessionViewed {
        parent_session_id: "parent-session".into(),
        child_session_id: "child-session".into(),
        agent_name: "explorer".into(),
        index: 0,
        total: 1,
        pool_ordinal: 1,
        in_progress_assistant_text: Some("unpersisted live delta".into()),
        records: vec![TranscriptRecord {
            session_id: "child-session".into(),
            sequence: 1,
            timestamp_ms: 0,
            context_branch_id: None,
            event: TranscriptEvent::SessionStarted {
                model: "gpt-child".into(),
            },
        }],
        runtime_context: event_context("child-session", 1),
    })
    .expect("queue growing child snapshot");
    runtime.try_drain_session_events();
    runtime.flush_session_events();
    render_runtime_transcript(&mut runtime);

    // The projection carries the child's in-flight answer, so replacing the
    // timeline with it keeps the unpersisted delta exactly once.
    let live_deltas = runtime
        .state()
        .active_timeline()
        .items()
        .iter()
        .filter(|item| {
            matches!(item, TimelineItem::Assistant(message) if message.text == "unpersisted live delta")
        })
        .count();
    assert_eq!(live_deltas, 1);
    assert!(matches!(
        runtime.state().active_timeline().items().last(),
        Some(TimelineItem::Assistant(message)) if message.text == "unpersisted live delta"
    ));
}

#[test]
fn live_child_view_tracks_reactivation_and_restores_the_parent_draft() {
    let (_engine, ingress, _) = SessionEngine::new_published("parent");
    let parent = ingress.handle();
    let mut runtime = runtime();
    runtime.manager = ingress.manager().clone();
    runtime.session_transport_rx = parent.subscribe().unwrap().events;
    runtime.state_mut().set_input("draft");
    assert!(runtime.state_mut().add_composer_skill("rust-audit".into()));
    let draft = runtime.state().composer_content();
    let cursor = runtime.state().input_cursor;
    let first = crate::session::register_test_child(&parent, "child", "run-one");
    first
        .events()
        .send(SessionTransportEvent::AssistantDelta(
            AssistantDeltaEvent::new("start"),
        ))
        .unwrap();
    runtime.apply_session_transport_event(SessionTransportEvent::ChildSessionViewed {
        parent_session_id: "parent".into(),
        child_session_id: "child".into(),
        agent_name: "explorer".into(),
        index: 0,
        total: 1,
        pool_ordinal: 1,
        in_progress_assistant_text: None,
        records: vec![],
        runtime_context: event_context("child", 0),
    });
    first
        .events()
        .send(SessionTransportEvent::AssistantDelta(
            AssistantDeltaEvent::new(" end"),
        ))
        .unwrap();
    runtime.try_drain_session_events();
    assert!(
        matches!(runtime.state().active_timeline().items(), [TimelineItem::Assistant(message)] if message.text == "start end")
    );
    first.finish(crate::subagent::SubagentStatus::Completed);
    let second = crate::session::register_test_child(&parent, "child", "run-two");
    second
        .events()
        .send(SessionTransportEvent::AssistantDelta(
            AssistantDeltaEvent::new("new"),
        ))
        .unwrap();
    runtime.try_drain_session_events();
    assert!(
        matches!(runtime.state().active_timeline().items(), [TimelineItem::Assistant(message)] if message.text == "new")
    );
    runtime.apply_session_transport_event(SessionTransportEvent::ParentSessionViewed {
        session_id: "parent".into(),
        branch_id: ROOT_CONTEXT_BRANCH_ID.into(),
        records: vec![],
        model_id: None,
        token_usage: None,
        runtime_context: event_context("parent", 0),
    });
    assert_eq!(runtime.state().composer_content(), draft);
    assert_eq!(runtime.state().input_cursor, cursor);
    assert!(runtime.child_subscription.is_none());
}

#[test]
fn child_view_projection_includes_records_and_in_progress_assistant_text() {
    let mut runtime = runtime();
    runtime.apply_session_transport_event(SessionTransportEvent::ChildSessionViewed {
        parent_session_id: "parent-session".into(),
        child_session_id: "child-session".into(),
        agent_name: "explorer".into(),
        index: 0,
        total: 1,
        pool_ordinal: 1,
        in_progress_assistant_text: Some("streaming tail".into()),
        records: vec![TranscriptRecord {
            session_id: "child-session".into(),
            sequence: 1,
            timestamp_ms: 0,
            context_branch_id: None,
            event: TranscriptEvent::AssistantMessage {
                content: "persisted child answer".into(),
            },
        }],
        runtime_context: event_context("child-session", 1),
    });

    let texts: Vec<&str> = runtime
        .state()
        .active_timeline()
        .items()
        .iter()
        .filter_map(|item| match item {
            TimelineItem::Assistant(message) => Some(message.text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(texts, vec!["persisted child answer", "streaming tail"]);
}

#[test]
fn child_view_projection_does_not_duplicate_a_preceding_live_delta() {
    let mut runtime = runtime();
    runtime.apply_session_transport_event(SessionTransportEvent::ChildSessionViewed {
        parent_session_id: "parent-session".into(),
        child_session_id: "child-session".into(),
        agent_name: "explorer".into(),
        index: 0,
        total: 1,
        pool_ordinal: 1,
        in_progress_assistant_text: None,
        records: vec![],
        runtime_context: event_context("child-session", 1),
    });
    runtime.state_mut().apply_child_session_event(
        "child-session",
        SessionEvent::AssistantDelta(AssistantDeltaEvent::new("live child output")),
    );
    runtime.apply_session_transport_event(SessionTransportEvent::ChildSessionViewed {
        parent_session_id: "parent-session".into(),
        child_session_id: "child-session".into(),
        agent_name: "explorer".into(),
        index: 0,
        total: 1,
        pool_ordinal: 1,
        in_progress_assistant_text: Some("live child output".into()),
        records: vec![],
        runtime_context: event_context("child-session", 1),
    });

    let live_outputs = runtime
        .state()
        .active_timeline()
        .items()
        .iter()
        .filter(|item| {
            matches!(item, TimelineItem::Assistant(message) if message.text == "live child output")
        })
        .count();
    assert_eq!(live_outputs, 1);
}

#[test]
fn child_view_projection_after_historian_completion_drops_the_raw_payload() {
    let mut runtime = runtime();
    runtime.apply_session_transport_event(SessionTransportEvent::ChildSessionViewed {
        parent_session_id: "parent-session".into(),
        child_session_id: "child-session".into(),
        agent_name: "historian".into(),
        index: 0,
        total: 1,
        pool_ordinal: 1,
        in_progress_assistant_text: Some("{\"compartments\":[{\"end\":3}".into()),
        records: vec![],
        runtime_context: event_context("child-session", 1),
    });
    runtime.apply_session_transport_event(SessionTransportEvent::ChildSessionViewed {
        parent_session_id: "parent-session".into(),
        child_session_id: "child-session".into(),
        agent_name: "historian".into(),
        index: 0,
        total: 1,
        pool_ordinal: 1,
        in_progress_assistant_text: None,
        records: vec![TranscriptRecord {
            session_id: "child-session".into(),
            sequence: 1,
            timestamp_ms: 0,
            context_branch_id: None,
            event: TranscriptEvent::AssistantMessage {
                content: "recorded historian report".into(),
            },
        }],
        runtime_context: event_context("child-session", 1),
    });

    let texts: Vec<&str> = runtime
        .state()
        .active_timeline()
        .items()
        .iter()
        .filter_map(|item| match item {
            TimelineItem::Assistant(message) => Some(message.text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(texts, vec!["recorded historian report"]);
}

#[test]
fn closed_session_transport_event_stream_terminalizes_running_state() {
    let (event_tx, event_rx) = mpsc::unbounded_channel();
    let mut runtime = TuiRuntime::new(
        crate::session::SessionManager::default(),
        TuiState::default(),
        event_rx,
        vec![AvailableModel::new("m1", "M1")],
        Vec::new(),
        std::env::temp_dir(),
        std::env::temp_dir(),
    );
    runtime.session_turn_active = true;
    runtime.state_mut().phase = AppPhase::Running;
    drop(event_tx);

    runtime.try_drain_session_events();

    assert!(!runtime.session_turn_active);
    assert_eq!(runtime.state().phase, AppPhase::Error);
    assert!(runtime.state().timeline.items().iter().any(|item| matches!(
            item,
            TimelineItem::Error(error) if error.message == runtime.state().t("runtime.session_stream_closed")
        )));
}

#[test]
fn closed_session_transport_event_stream_reports_idle_engine_failure() {
    let (event_tx, event_rx) = mpsc::unbounded_channel();
    let mut runtime = TuiRuntime::new(
        crate::session::SessionManager::default(),
        TuiState::default(),
        event_rx,
        vec![AvailableModel::new("m1", "M1")],
        Vec::new(),
        std::env::temp_dir(),
        std::env::temp_dir(),
    );
    runtime.apply_session_transport_event(SessionTransportEvent::ChildSessionEvent {
        child_session_id: "child-session".into(),
        agent_name: Some("explorer".into()),
        parent_tool_call_id: None,
        event: SessionEvent::AssistantDelta(AssistantDeltaEvent::new("child output")),
    });
    assert!(runtime.state().has_running_child_session());
    drop(event_tx);

    runtime.try_drain_session_events();
    runtime.try_drain_session_events();

    assert!(!runtime.state().has_running_child_session());
    assert_eq!(runtime.state().phase, AppPhase::Error);
    assert_eq!(
        runtime
            .state()
            .timeline
            .items()
            .iter()
            .filter(|item| matches!(
                item,
                TimelineItem::Error(error)
                    if error.message == runtime.state().t("runtime.session_stream_closed")
            ))
            .count(),
        1
    );
}

#[test]
fn closed_session_transport_event_stream_reports_pending_idle_resume() {
    let (event_tx, event_rx) = mpsc::unbounded_channel();
    let mut runtime = TuiRuntime::new(
        crate::session::SessionManager::default(),
        TuiState::default(),
        event_rx,
        vec![AvailableModel::new("m1", "M1")],
        Vec::new(),
        std::env::temp_dir(),
        std::env::temp_dir(),
    );
    runtime.session_resume_pending = true;
    drop(event_tx);

    runtime.try_drain_session_events();

    assert!(!runtime.session_resume_pending);
    assert_eq!(runtime.state().phase, AppPhase::Error);
    assert!(runtime.state().timeline.items().iter().any(|item| matches!(
            item,
            TimelineItem::Error(error) if error.message == runtime.state().t("runtime.session_stream_closed")
        )));
}

#[test]
fn compaction_without_summary_uses_status_and_preserves_notices() {
    let mut runtime = runtime_with_experts(Vec::new());
    runtime
        .state
        .timeline
        .push_restored_compaction("Existing summary");
    runtime.apply_session_transport_event(SessionTransportEvent::CompactionStarted);
    assert!(
        runtime
            .state
            .active_compaction_animation_start_frame()
            .is_some()
    );
    assert_eq!(runtime.state.timeline.items().len(), 1);
    runtime.apply_session_transport_event(SessionTransportEvent::CompactionCommitted {
        summary: None,
    });
    assert!(
        runtime
            .state
            .active_compaction_animation_start_frame()
            .is_none()
    );
    assert_eq!(runtime.state.timeline.items().len(), 1);
    assert_eq!(
        runtime.state.toast().unwrap().message,
        runtime.state.t("runtime.context_organized")
    );

    runtime.apply_session_transport_event(SessionTransportEvent::CompactionStarted);
    assert!(runtime.state.toast().is_none());
    runtime.show_toast("Unrelated notice", ToastKind::Info);
    runtime.apply_session_transport_event(SessionTransportEvent::CompactionCommitted {
        summary: None,
    });
    assert_eq!(runtime.state.toast().unwrap().message, "Unrelated notice");
    assert!(
        matches!(runtime.state.timeline.items(), [TimelineItem::Compaction(view)]
        if !view.streaming && view.summary == "Existing summary")
    );
}

#[test]
fn historian_child_report_keys_refresh_layout_without_changing_history() {
    use crate::tui::components::historian_report::{ReportView, tests::sample_report};
    let report = sample_report();
    let content = serde_json::to_string(&report).unwrap();
    let records = vec![TranscriptRecord {
        session_id: "historian-child".into(),
        sequence: 1,
        timestamp_ms: 1,
        context_branch_id: None,
        event: TranscriptEvent::AssistantMessage {
            content: content.clone(),
        },
    }];
    let mut runtime = runtime_with_experts(Vec::new());
    runtime
        .state
        .set_language(Some(crate::tui::i18n::Language::En));
    runtime.state.replace_child_timeline_from_records(
        &records,
        "parent",
        "historian-child",
        "historian",
        1,
        1,
        1,
    );
    let mut terminal = Terminal::new(TestBackend::new(100, 40)).unwrap();
    terminal
        .draw(|frame| crate::tui::render::render(frame, &mut runtime.state))
        .unwrap();
    assert!(!runtime.state.transcript_render_cache.is_empty());
    let compact_rows = crate::tui::components::transcript::transcript_row_count(
        &runtime.state,
        runtime.state.theme(),
        100,
    );
    for (key, view) in [
        ('1', ReportView::Compact),
        ('2', ReportView::Detailed),
        ('3', ReportView::Anchor),
        ('0', ReportView::Raw),
    ] {
        let action = crate::tui::input::map_key_event(
            &runtime.state,
            KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE),
        );
        assert_eq!(action, InputAction::HistorianView(view));
        runtime.handle_input_action(action).unwrap();
        terminal
            .draw(|frame| crate::tui::render::render(frame, &mut runtime.state))
            .unwrap();
        let lines = crate::tui::components::transcript::transcript_lines(
            &runtime.state,
            runtime.state.theme(),
            100,
        );
        let output = lines
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        let expected = match view {
            ReportView::Compact => "Compact-only",
            ReportView::Detailed => "Detailed-only",
            ReportView::Anchor => "Anchor-only",
            ReportView::Raw => "historian_report_v1",
        };
        assert!(output.contains(expected), "{output}");
        assert!(
            runtime
                .state
                .transcript_render_cache
                .entries()
                .iter()
                .all(|entry| entry.document.validate())
        );
    }
    assert!(
        crate::tui::components::transcript::transcript_row_count(
            &runtime.state,
            runtime.state.theme(),
            100
        ) > compact_rows
    );
    runtime
        .handle_input_action(InputAction::HistorianView(ReportView::Compact))
        .unwrap();
    runtime
        .handle_input_action(InputAction::HistorianSources)
        .unwrap();
    assert!(runtime.state.transcript_render_cache.is_empty());
    terminal
        .draw(|frame| crate::tui::render::render(frame, &mut runtime.state))
        .unwrap();
    assert!(
        matches!(runtime.state.active_timeline().items(),[TimelineItem::Assistant(message)] if message.text==content)
    );
    runtime.state.set_input("/model ");
    assert_eq!(
        crate::tui::input::map_key_event(
            &runtime.state,
            KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE)
        ),
        InputAction::Insert('2')
    );
    runtime.state.clear_input();
    runtime.state.child_navigation_prefix = true;
    assert_eq!(
        crate::tui::input::map_key_event(
            &runtime.state,
            KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE)
        ),
        InputAction::ShowSkills
    );
    runtime.state.child_navigation_prefix = false;
    runtime.state.restore_parent_timeline_view();
    assert_eq!(
        crate::tui::input::map_key_event(
            &runtime.state,
            KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE)
        ),
        InputAction::Insert('2')
    );
}

#[test]
fn child_command_toggles_between_child_and_parent_views() {
    let mut runtime = runtime();
    runtime.state_mut().set_input("/child");
    let cmd = runtime
        .handle_input_action(InputAction::Submit)
        .expect("submit /child in parent view");
    assert_eq!(
        cmd,
        Some(RuntimeCommand::ViewChild {
            navigation: crate::command::ChildNavigation::First,
            anchor_child_session_id: None,
        })
    );

    // Switch to child view
    runtime.state_mut().replace_child_timeline_from_records(
        &[],
        "parent-session",
        "child-session",
        "explorer",
        0,
        1,
        1,
    );
    assert!(runtime.state().transcript_view.is_child());

    // Submitting /child while in child view toggles back to parent view
    runtime.state_mut().set_input("/child");
    let cmd = runtime
        .handle_input_action(InputAction::Submit)
        .expect("submit /child in child view");
    assert_eq!(cmd, Some(RuntimeCommand::ViewParent));
    assert!(!runtime.state().transcript_view.is_child());

    // Switch back to child view and test /child next
    runtime.state_mut().replace_child_timeline_from_records(
        &[],
        "parent-session",
        "child-session",
        "explorer",
        0,
        1,
        1,
    );
    assert!(runtime.state().transcript_view.is_child());
    runtime.state_mut().set_input("/child next");
    let cmd = runtime
        .handle_input_action(InputAction::Submit)
        .expect("submit /child next");
    assert_eq!(
        cmd,
        Some(RuntimeCommand::ViewChild {
            navigation: crate::command::ChildNavigation::Next,
            anchor_child_session_id: None,
        })
    );

    // Test /child toggles back to parent view again
    runtime.state_mut().set_input("/child");
    let cmd = runtime
        .handle_input_action(InputAction::Submit)
        .expect("submit /child toggle to parent");
    assert_eq!(cmd, Some(RuntimeCommand::ViewParent));
    assert!(!runtime.state().transcript_view.is_child());
}

#[test]
fn session_scope_switch_regroups_the_resume_listing() {
    fn summary(id: &str, last_timestamp_ms: u128, workspace: Option<&str>) -> SessionSummary {
        SessionSummary {
            session_id: id.into(),
            record_count: 1,
            first_timestamp_ms: Some(last_timestamp_ms),
            last_timestamp_ms: Some(last_timestamp_ms),
            model: Some("test/model".into()),
            title: Some(format!("title {id}")),
            last_user_summary: None,
            last_assistant_summary: None,
            workspace: workspace.map(str::to_string),
        }
    }

    fn listed(runtime: &TuiRuntime) -> Vec<&str> {
        runtime
            .state()
            .dialog()
            .expect("resume dialog is open")
            .items
            .iter()
            .map(|item| item.id.as_str())
            .collect()
    }

    let mut runtime = runtime();
    runtime.workspace_key = Some("/work/letcode".into());
    runtime.session_summaries = vec![
        summary("current", 300, Some("/work/letcode")),
        summary("other", 200, Some("/oss/letcode")),
    ];
    let items = runtime.session_rows(&runtime.session_summaries, SessionPickerScope::Workspace);
    runtime.state_mut().open_dialog(DialogState::new(
        DialogKind::SessionPicker,
        "Sessions",
        None,
        items,
    ));

    assert_eq!(listed(&runtime), ["current"]);

    runtime
        .handle_input_action(InputAction::DialogToggleSessionScope)
        .expect("switch to every workspace");
    assert_eq!(
        runtime.state().dialog().expect("dialog").session_scope,
        SessionPickerScope::All
    );
    assert_eq!(listed(&runtime), ["current", "other"]);

    runtime
        .handle_input_action(InputAction::DialogToggleSessionScope)
        .expect("switch back to this workspace");
    assert_eq!(
        runtime.state().dialog().expect("dialog").session_scope,
        SessionPickerScope::Workspace
    );
    assert_eq!(listed(&runtime), ["current"]);
}

#[test]
fn config_command_opens_the_config_editor() {
    let mut runtime = runtime();
    runtime.state_mut().set_input("/config");

    let command = runtime
        .handle_input_action(InputAction::Submit)
        .expect("config command is accepted");
    assert!(command.is_none());
    assert_eq!(
        runtime.state().dialog().map(|dialog| dialog.kind.clone()),
        Some(crate::tui::state::DialogKind::ConfigEditor)
    );
}

#[test]
fn rename_command_opens_prefilled_dialog_and_submits_title() {
    let mut runtime = runtime();
    runtime.session_title = Some("Old title".into());
    runtime.state_mut().set_input("/rename");

    assert_eq!(
        runtime
            .handle_input_action(InputAction::Submit)
            .expect("rename command opens the dialog"),
        None
    );
    let dialog = runtime.state().dialog().expect("rename dialog");
    assert_eq!(dialog.kind, DialogKind::SessionRename);
    assert_eq!(dialog.query, "Old title");

    let len = runtime
        .state()
        .dialog()
        .expect("rename dialog")
        .query
        .chars()
        .count();
    for _ in 0..len {
        runtime
            .handle_input_action(InputAction::DialogBackspace)
            .expect("clear the prefill");
    }
    for ch in "New title".chars() {
        runtime
            .handle_input_action(InputAction::DialogInsert(ch))
            .expect("type the new title");
    }

    assert_eq!(
        runtime
            .handle_input_action(InputAction::DialogAccept)
            .expect("submit the title"),
        Some(RuntimeCommand::RenameSession("New title".into()))
    );
    assert!(!runtime.state().dialog_is_open());
}

#[test]
fn rename_dialog_rejects_an_empty_title() {
    let mut runtime = runtime();
    runtime.state_mut().set_input("/rename");
    runtime
        .handle_input_action(InputAction::Submit)
        .expect("rename command opens the dialog");

    assert_eq!(
        runtime
            .handle_input_action(InputAction::DialogAccept)
            .expect("empty title is refused"),
        None
    );
    assert!(runtime.state().dialog_is_open());
    assert_eq!(
        runtime.state().toast().map(|toast| toast.message.as_str()),
        Some(runtime.state().t("dialog.rename_empty").as_str())
    );
}

#[test]
fn config_editor_entity_lists_show_connection_and_backend_summaries() {
    let config = "config_version = 1\nactive_provider = \"alpha\"\n\n[providers.alpha]\nprotocol = \"responses\"\nmodel = \"m\"\nreviewer = \"jev\"\n\n[providers.alpha.auth]\ntype = \"bearer\"\ncredential = \"k\"\n\n[providers.alpha.endpoints]\nbase_url = \"https://a.invalid/v1\"\n\n[providers.alpha.models.m]\n\n[agents.reviewer]\nprovider = \"alpha\"\nmodel = \"m\"\n";
    let mut runtime = runtime_with_config(config);
    runtime.state_mut().set_input("/config");
    runtime
        .handle_input_action(InputAction::Submit)
        .expect("config command is accepted");
    enter_config_table(&mut runtime, "providers");
    let detail = runtime
        .state()
        .dialog()
        .expect("config dialog")
        .items
        .iter()
        .find(|item| item.label == "alpha")
        .and_then(|item| item.detail.clone())
        .expect("provider summary");
    assert!(detail.contains("bearer"), "{detail}");

    let mut runtime = runtime_with_config(config);
    runtime.state_mut().set_input("/config");
    runtime
        .handle_input_action(InputAction::Submit)
        .expect("config command is accepted");
    enter_config_table(&mut runtime, "agents");
    let detail = runtime
        .state()
        .dialog()
        .expect("config dialog")
        .items
        .iter()
        .find(|item| item.label == "reviewer")
        .and_then(|item| item.detail.clone())
        .expect("reviewer summary");
    assert_eq!(detail, "alpha/m · jev");
}

#[test]
fn config_editor_overview_summarizes_the_active_configuration() {
    let mut runtime = runtime_with_config(
        "config_version = 1\nactive_provider = \"alpha\"\n\n[providers.alpha]\nprotocol = \"responses\"\nmodel = \"m\"\n\n[providers.alpha.auth]\ntype = \"bearer\"\ncredential = \"k\"\n\n[providers.alpha.endpoints]\nbase_url = \"https://a.invalid/v1\"\n\n[providers.alpha.models.m]\n\n[permissions]\nmode = \"yolo\"\n\n[subagents]\nmode = \"swarm\"\n\n[mcp.one]\ntype = \"local\"\ncommand = [\"echo\"]\nenabled = true\n\n[mcp.two]\ntype = \"remote\"\nurl = \"https://example.invalid/mcp\"\nenabled = false\n",
    );
    runtime
        .state_mut()
        .set_language(Some(crate::tui::i18n::Language::En));
    runtime.state_mut().set_input("/config");
    runtime
        .handle_input_action(InputAction::Submit)
        .expect("config command is accepted");

    let dialog = runtime.state().dialog().expect("config dialog");
    let item = |label: &str| {
        dialog
            .items
            .iter()
            .find(|item| item.label == label)
            .unwrap_or_else(|| panic!("{label} row"))
    };
    assert_eq!(item("active_provider").detail.as_deref(), Some("alpha · m"));
    assert_eq!(item("permissions").detail.as_deref(), Some("yolo"));
    assert_eq!(item("subagents").detail.as_deref(), Some("swarm"));
    assert_eq!(item("mcp").detail.as_deref(), Some("2 total · 1 enabled"));
    assert_eq!(item("active_provider").section.as_deref(), Some("Common"));
    assert_eq!(item("providers").section.as_deref(), Some("Manage"));
}

#[test]
fn config_editor_groups_provider_fields_by_purpose() {
    let mut runtime = runtime_with_config(
        "config_version = 1\n[providers.alpha]\nprotocol = \"responses\"\nmodel = \"m\"\n\n[providers.alpha.auth]\ntype = \"bearer\"\ncredential = \"k\"\n\n[providers.alpha.endpoints]\nbase_url = \"https://a.invalid/v1\"\n\n[providers.alpha.models.m]\n\n[providers.alpha.retry]\nenabled = true\n",
    );
    runtime
        .state_mut()
        .set_language(Some(crate::tui::i18n::Language::En));
    runtime.state_mut().set_input("/config");
    runtime
        .handle_input_action(InputAction::Submit)
        .expect("config command is accepted");
    enter_config_table(&mut runtime, "providers");
    enter_config_table(&mut runtime, "alpha");

    let dialog = runtime.state().dialog().expect("config dialog");
    let section = |label: &str| {
        dialog
            .items
            .iter()
            .find(|item| item.label == label)
            .and_then(|item| item.section.as_deref())
    };
    assert_eq!(section("protocol"), Some("Basics"));
    assert_eq!(section("auth"), Some("Authentication"));
    assert_eq!(section("endpoints"), Some("Connection"));
    assert_eq!(section("models"), Some("Models"));
    assert_eq!(section("retry"), Some("Retry"));
}

#[test]
fn config_editor_uses_the_mcp_local_subtable() {
    let mut runtime = runtime_with_config(
        "[mcp.tool]\nenabled = true\n\n[mcp.tool.local]\ncommand = [\"echo\"]\n",
    );
    runtime.state_mut().set_input("/config");
    runtime
        .handle_input_action(InputAction::Submit)
        .expect("config command is accepted");
    enter_config_table(&mut runtime, "mcp");
    enter_config_table(&mut runtime, "tool");

    let labels = runtime
        .state()
        .dialog()
        .expect("config dialog")
        .items
        .iter()
        .map(|item| item.label.as_str())
        .collect::<Vec<_>>();
    assert!(labels.contains(&"local"), "{labels:?}");
    assert!(!labels.contains(&"remote"), "{labels:?}");
    assert!(!labels.contains(&"type"), "{labels:?}");
    assert!(!labels.contains(&"command"), "{labels:?}");

    enter_config_table(&mut runtime, "local");
    let labels = runtime
        .state()
        .dialog()
        .expect("config dialog")
        .items
        .iter()
        .map(|item| item.label.as_str())
        .collect::<Vec<_>>();
    assert!(labels.contains(&"command"), "{labels:?}");
    assert!(labels.contains(&"environment"), "{labels:?}");
}

#[test]
fn config_editor_keeps_legacy_mcp_flat_fields_visible() {
    let mut runtime = runtime_with_config(
        "[mcp.docs]\ntype = \"remote\"\nurl = \"https://example.invalid/mcp\"\n",
    );
    runtime.state_mut().set_input("/config");
    runtime
        .handle_input_action(InputAction::Submit)
        .expect("config command is accepted");
    enter_config_table(&mut runtime, "mcp");
    enter_config_table(&mut runtime, "docs");

    let labels = runtime
        .state()
        .dialog()
        .expect("config dialog")
        .items
        .iter()
        .map(|item| item.label.as_str())
        .collect::<Vec<_>>();
    assert!(labels.contains(&"type"), "{labels:?}");
    assert!(labels.contains(&"url"), "{labels:?}");
    assert!(!labels.contains(&"local"), "{labels:?}");
    assert!(!labels.contains(&"remote"), "{labels:?}");
}

#[test]
fn config_editor_lists_grouped_fields() {
    let mut runtime = runtime_with_config(
        "config_version = 1\nactive_provider = \"openai\"\n\n[providers.openai]\nmodel = \"gpt-5.5\"\n\n[permissions]\nmode = \"default\"\n",
    );
    runtime.state_mut().set_input("/config");

    runtime
        .handle_input_action(InputAction::Submit)
        .expect("config command is accepted");

    let dialog = runtime.state().dialog().expect("config dialog");
    assert_eq!(dialog.kind, crate::tui::state::DialogKind::ConfigEditor);
    let labels = dialog
        .items
        .iter()
        .map(|item| item.label.as_str())
        .collect::<Vec<_>>();
    assert!(labels.contains(&"active_provider"), "{labels:?}");
    assert!(labels.contains(&"providers"), "{labels:?}");
    assert!(labels.contains(&"permissions"), "{labels:?}");
    assert!(
        dialog
            .items
            .iter()
            .find(|item| item.label == "providers")
            .and_then(|item| item.description.as_deref())
            .is_some_and(|text| !text.is_empty()),
        "table rows carry their schema description"
    );

    enter_config_table(&mut runtime, "permissions");
    let dialog = runtime.state().dialog().expect("config dialog");
    let labels = dialog
        .items
        .iter()
        .map(|item| item.label.as_str())
        .collect::<Vec<_>>();
    assert!(labels.contains(&"mode"), "{labels:?}");
    assert!(
        !dialog.items.iter().any(|item| item.id.starts_with("new/")),
        "permissions has a fixed field set"
    );
}

#[test]
fn config_editor_enters_and_cancels_text_edit() {
    let mut runtime = runtime_with_config("active_provider = \"openai\"\n");
    runtime.state_mut().set_input("/config");
    runtime
        .handle_input_action(InputAction::Submit)
        .expect("config command is accepted");

    let index = runtime
        .state()
        .dialog()
        .expect("config dialog")
        .items
        .iter()
        .position(|item| item.label == "active_provider")
        .expect("active_provider field");
    runtime
        .state_mut()
        .dialog_mut()
        .expect("config dialog")
        .selected = index;

    runtime
        .handle_input_action(InputAction::DialogAccept)
        .expect("enter edit mode");
    let edit = runtime.state().config_edit.as_ref().expect("edit mode");
    assert!(matches!(edit.field, ConfigFieldRef::Field(_)));

    runtime
        .handle_input_action(InputAction::ConfigEditInsert('x'))
        .expect("insert into edit buffer");
    assert!(
        runtime
            .state()
            .config_edit
            .as_ref()
            .expect("edit mode")
            .buffer
            .ends_with('x')
    );

    runtime
        .handle_input_action(InputAction::ConfigEditCancel)
        .expect("cancel edit");
    assert!(runtime.state().config_edit.is_none());
}

#[test]
fn config_editor_lists_every_provider_and_masks_credentials() {
    let mut runtime = runtime_with_config(
        "[providers.alpha]\nbase_url = \"https://a.invalid\"\n\n[providers.alpha.auth]\ncredential = \"secret-key\"\n\n[providers.beta]\nbase_url = \"https://b.invalid\"\n",
    );
    runtime.state_mut().set_input("/config");
    runtime
        .handle_input_action(InputAction::Submit)
        .expect("config command is accepted");

    enter_config_table(&mut runtime, "providers");
    let labels = runtime
        .state()
        .dialog()
        .expect("config dialog")
        .items
        .iter()
        .map(|item| item.label.as_str())
        .collect::<Vec<_>>();
    assert!(labels.contains(&"alpha"), "{labels:?}");
    assert!(labels.contains(&"beta"), "{labels:?}");

    enter_config_table(&mut runtime, "alpha");
    enter_config_table(&mut runtime, "auth");
    let dialog = runtime.state().dialog().expect("config dialog");
    let credential = dialog
        .items
        .iter()
        .find(|item| item.label == "credential")
        .expect("credential field");
    let display = credential.detail.as_deref().unwrap_or_default();
    assert!(!display.contains("secret-key"), "{display}");
}

#[test]
fn config_editor_tabs_keep_each_tab_position() {
    let mut runtime = runtime_with_config(
        "config_version = 1\nactive_provider = \"alpha\"\n\n[providers.alpha]\nprotocol = \"responses\"\nmodel = \"m\"\n\n[providers.alpha.auth]\ntype = \"bearer\"\ncredential = \"k\"\n\n[providers.alpha.endpoints]\nbase_url = \"https://a.invalid/v1\"\n\n[providers.alpha.models.m]\n",
    );
    runtime.state_mut().set_input("/config");
    runtime
        .handle_input_action(InputAction::Submit)
        .expect("config command is accepted");

    runtime
        .handle_input_action(InputAction::ConfigNextTab)
        .expect("switch to providers");
    enter_config_table(&mut runtime, "alpha");
    assert_eq!(
        runtime.state().dialog().expect("dialog").config_path,
        ["providers", "alpha"]
    );

    runtime
        .handle_input_action(InputAction::ConfigNextTab)
        .expect("switch to agents");
    runtime
        .handle_input_action(InputAction::ConfigPrevTab)
        .expect("switch back to providers");

    let dialog = runtime.state().dialog().expect("dialog");
    assert_eq!(dialog.config_tab, ConfigTab::Providers);
    assert_eq!(dialog.config_path, ["providers", "alpha"]);
}

#[test]
fn config_editor_tabs_cycle_and_reset_uses_the_schema_default() {
    let mut runtime =
        runtime_with_config("active_provider = \"openai\"\n\n[global]\ntool_timeout_secs = 30\n");
    runtime.state_mut().set_input("/config");
    runtime
        .handle_input_action(InputAction::Submit)
        .expect("config command is accepted");

    let dialog = runtime.state().dialog().expect("config dialog");
    assert_eq!(dialog.config_tab, ConfigTab::Overview);

    search_config(&mut runtime, "tool_timeout_secs");
    let index = runtime
        .state()
        .dialog()
        .expect("config dialog")
        .items
        .iter()
        .position(|item| item.label == "tool_timeout_secs")
        .expect("tool_timeout_secs field");
    runtime
        .state_mut()
        .dialog_mut()
        .expect("config dialog")
        .selected = index;
    runtime
        .handle_input_action(InputAction::ConfigReset)
        .expect("reset the field");

    let document = runtime.config_draft.as_ref().expect("draft");
    assert!(
        document["global"]
            .as_table()
            .is_none_or(|table| !table.contains_key("tool_timeout_secs")),
        "reset removes the explicit value"
    );
    assert!(runtime.state().dialog().expect("dialog").config_dirty);

    runtime
        .handle_input_action(InputAction::ConfigNextTab)
        .expect("switch to the next tab");
    assert_eq!(
        runtime.state().dialog().expect("dialog").config_tab,
        ConfigTab::Providers
    );
}

#[test]
fn config_editor_filters_fields_by_query() {
    let mut runtime =
        runtime_with_config("active_provider = \"openai\"\n\n[global]\nmax_iterations = 5\n");
    runtime
        .state_mut()
        .set_language(Some(crate::tui::i18n::Language::En));
    runtime.state_mut().set_input("/config");
    runtime
        .handle_input_action(InputAction::Submit)
        .expect("config command is accepted");

    for ch in "max".chars() {
        runtime
            .handle_input_action(InputAction::DialogInsert(ch))
            .expect("type into the search query");
    }

    let dialog = runtime.state().dialog().expect("config dialog");
    assert_eq!(dialog.query, "max");
    let visible = dialog
        .visible_items()
        .map(|(_, item)| item.label.as_str())
        .collect::<Vec<_>>();
    assert_eq!(visible, ["max_iterations"]);
}

#[test]
fn config_editor_attaches_schema_descriptions() {
    let mut runtime =
        runtime_with_config("active_provider = \"openai\"\n\n[global]\nmax_iterations = 5\n");
    runtime
        .state_mut()
        .set_language(Some(crate::tui::i18n::Language::En));
    runtime.state_mut().set_input("/config");
    runtime
        .handle_input_action(InputAction::Submit)
        .expect("config command is accepted");

    search_config(&mut runtime, "max_iterations");
    let dialog = runtime.state().dialog().expect("config dialog");
    let item = dialog
        .items
        .iter()
        .find(|item| item.label == "max_iterations")
        .expect("max_iterations field");
    let description = item.description.as_deref().expect("schema description");
    assert!(description.contains("Maximum iterations"), "{description}");
}

#[test]
fn config_editor_expands_and_applies_a_choice() {
    let mut runtime = runtime_with_config(
        "config_version = 1\nactive_provider = \"alpha\"\n\n[providers.alpha]\nprotocol = \"responses\"\nmodel = \"m\"\n\n[providers.alpha.auth]\ntype = \"bearer\"\ncredential = \"k\"\n\n[providers.alpha.endpoints]\nbase_url = \"https://a.invalid/v1\"\n\n[providers.alpha.models.m]\n",
    );
    runtime.state_mut().set_input("/config");
    runtime
        .handle_input_action(InputAction::Submit)
        .expect("config command is accepted");

    search_config(&mut runtime, "protocol");
    let index = runtime
        .state()
        .dialog()
        .expect("config dialog")
        .items
        .iter()
        .position(|item| item.label == "protocol")
        .expect("protocol field");
    runtime
        .state_mut()
        .dialog_mut()
        .expect("config dialog")
        .selected = index;

    runtime
        .handle_input_action(InputAction::DialogAccept)
        .expect("expand the field");
    let dialog = runtime.state().dialog().expect("config dialog");
    assert!(matches!(
        dialog.config_fields.get(dialog.config_expanded.expect("expanded field")),
        Some(ConfigFieldRef::Choice(path)) if path == &["providers", "alpha", "protocol"]
    ));
    assert_eq!(dialog.config_detail_items.len(), 4);

    runtime
        .handle_input_action(InputAction::DialogNext)
        .expect("select the next value");
    runtime
        .handle_input_action(InputAction::DialogAccept)
        .expect("apply the choice");
    assert!(
        runtime
            .state()
            .dialog()
            .expect("config dialog")
            .config_expanded
            .is_none()
    );
}

#[test]
fn config_editor_enters_inline_tables_and_sets_schema_choices() {
    let (mut runtime, path) = runtime_with_config_path(
        "config_version = 1\nactive_provider = \"alpha\"\n\n[providers.alpha]\nprotocol = \"anthropic\"\nmodel = \"m\"\n\n[providers.alpha.auth]\ntype = \"bearer\"\ncredential = \"k\"\n\n[providers.alpha.endpoints]\nbase_url = \"https://a.invalid/v1\"\n\n[providers.alpha.models.m.capabilities]\nreasoning = true\n\n[providers.alpha.models.m.protocol_settings.anthropic]\nanthropic_thinking = { mode = \"adaptive\" }\n",
    );
    runtime.state_mut().set_input("/config");
    runtime
        .handle_input_action(InputAction::Submit)
        .expect("config command is accepted");
    for table in [
        "providers",
        "alpha",
        "models",
        "m",
        "protocol_settings",
        "anthropic",
        "anthropic_thinking",
    ] {
        enter_config_table(&mut runtime, table);
    }
    enter_config_table(&mut runtime, "display");
    let dialog = runtime.state().dialog().expect("config dialog");
    assert!(matches!(
        dialog.config_fields.get(dialog.config_expanded.expect("expanded field")),
        Some(ConfigFieldRef::Choice(path)) if path.last().map(String::as_str) == Some("display")
    ));
    let index = dialog
        .config_detail_items
        .iter()
        .position(|item| item.label == "updates")
        .expect("updates choice");
    for _ in 0..index {
        runtime
            .handle_input_action(InputAction::DialogNext)
            .expect("select the next value");
    }
    runtime
        .handle_input_action(InputAction::DialogAccept)
        .expect("apply the choice");
    runtime
        .handle_input_action(InputAction::ConfigSave)
        .expect("save the draft");

    let written = std::fs::read_to_string(&path).expect("read config");
    assert!(
        written.contains("anthropic_thinking = { mode = \"adaptive\", display = \"updates\" }"),
        "{written}"
    );
}

#[test]
fn config_editor_descriptions_follow_the_active_language() {
    for (language, expected) in [
        (
            crate::tui::i18n::Language::En,
            "Provider used by the current session",
        ),
        (crate::tui::i18n::Language::ZhCn, "当前会话默认的模型服务商"),
    ] {
        let mut runtime = runtime_with_config("active_provider = \"openai\"\n");
        runtime.state_mut().set_language(Some(language));
        runtime.state_mut().set_input("/config");
        runtime
            .handle_input_action(InputAction::Submit)
            .expect("config command is accepted");

        let index = runtime
            .state()
            .dialog()
            .expect("config dialog")
            .items
            .iter()
            .position(|item| item.label == "active_provider")
            .expect("active_provider field");
        runtime
            .state_mut()
            .dialog_mut()
            .expect("config dialog")
            .selected = index;
        runtime
            .handle_input_action(InputAction::DialogNext)
            .expect("move away");
        runtime
            .handle_input_action(InputAction::DialogPrev)
            .expect("move back and sync the description");

        let dialog = runtime.state().dialog().expect("config dialog");
        let description = dialog.description.as_deref().expect("field description");
        assert!(
            description.contains(expected),
            "{language:?}: {description}"
        );
    }
}

#[test]
fn config_editor_hides_fields_that_do_not_apply() {
    let mut runtime = runtime_with_config(
        "config_version = 1\nactive_provider = \"alpha\"\n\n[providers.alpha]\nprotocol = \"responses\"\nmodel = \"m\"\n\n[providers.alpha.auth]\ntype = \"bearer\"\ncredential = \"k\"\n\n[providers.alpha.endpoints]\nbase_url = \"https://a.invalid/v1\"\n\n[providers.alpha.models.m]\n\n[mcp.demo]\ntype = \"remote\"\nurl = \"https://m.invalid\"\n",
    );
    runtime.state_mut().set_input("/config");
    runtime
        .handle_input_action(InputAction::Submit)
        .expect("config command is accepted");

    enter_config_table(&mut runtime, "mcp");
    enter_config_table(&mut runtime, "demo");
    let labels = runtime
        .state()
        .dialog()
        .expect("config dialog")
        .items
        .iter()
        .map(|item| item.label.as_str())
        .collect::<Vec<_>>();
    assert!(labels.contains(&"url"), "{labels:?}");
    assert!(!labels.contains(&"command"), "{labels:?}");
    assert!(!labels.contains(&"environment"), "{labels:?}");
}

#[test]
fn config_editor_opens_choices_for_unset_enum_fields() {
    let mut runtime = runtime_with_config("[permissions]\n");
    runtime.state_mut().set_input("/config");
    runtime
        .handle_input_action(InputAction::Submit)
        .expect("config command is accepted");

    enter_config_table(&mut runtime, "permissions");
    let dialog = runtime.state().dialog().expect("config dialog");
    let index = dialog
        .items
        .iter()
        .position(|item| item.label == "mode")
        .expect("mode field");
    assert_eq!(dialog.items[index].right_detail.as_deref(), Some("▸"));
    assert!(
        matches!(
            dialog.config_fields.get(index),
            Some(ConfigFieldRef::Choice(path)) if path == &["permissions", "mode"]
        ),
        "unset enum fields open a choice list"
    );
}

#[test]
fn config_editor_hides_swarm_fields_in_expert_mode() {
    for (mode, visible) in [("expert", false), ("swarm", true)] {
        let mut runtime = runtime_with_config(&format!("[subagents]\nmode = \"{mode}\"\n"));
        runtime.state_mut().set_input("/config");
        runtime
            .handle_input_action(InputAction::Submit)
            .expect("config command is accepted");
        for _ in 0..4 {
            runtime
                .handle_input_action(InputAction::ConfigNextTab)
                .expect("switch to advanced settings");
        }
        enter_config_table(&mut runtime, "subagents");
        let labels = runtime
            .state()
            .dialog()
            .expect("config dialog")
            .items
            .iter()
            .map(|item| item.label.as_str())
            .collect::<Vec<_>>();
        assert!(labels.contains(&"mode"), "{labels:?}");
        assert_eq!(labels.contains(&"max_depth"), visible, "{labels:?}");
    }
}

#[test]
fn config_editor_hides_auth_fields_for_none() {
    let mut runtime = runtime_with_config(
        "[providers.alpha]\nprotocol = \"responses\"\n\n[providers.alpha.auth]\ntype = \"none\"\n",
    );
    runtime.state_mut().set_input("/config");
    runtime
        .handle_input_action(InputAction::Submit)
        .expect("config command is accepted");

    enter_config_table(&mut runtime, "providers");
    enter_config_table(&mut runtime, "alpha");
    enter_config_table(&mut runtime, "auth");
    let labels = runtime
        .state()
        .dialog()
        .expect("config dialog")
        .items
        .iter()
        .map(|item| item.label.as_str())
        .collect::<Vec<_>>();
    assert!(labels.contains(&"type"), "{labels:?}");
    assert!(!labels.contains(&"name"), "{labels:?}");
    assert!(!labels.contains(&"credential"), "{labels:?}");
    assert!(!labels.contains(&"credential_env"), "{labels:?}");
}

#[test]
fn config_editor_hides_the_legacy_provider_reviewer_marker() {
    let mut runtime = runtime_with_config(
        "[providers.alpha]\nprotocol = \"responses\"\nreviewer = \"jev\"\n\n[providers.alpha.auth]\ntype = \"bearer\"\ncredential = \"k\"\n\n[providers.alpha.endpoints]\nbase_url = \"https://a.invalid/v1\"\n\n[providers.alpha.models.m]\n",
    );
    runtime.state_mut().set_input("/config");
    runtime
        .handle_input_action(InputAction::Submit)
        .expect("config command is accepted");

    enter_config_table(&mut runtime, "providers");
    enter_config_table(&mut runtime, "alpha");
    let labels = runtime
        .state()
        .dialog()
        .expect("config dialog")
        .items
        .iter()
        .map(|item| item.label.as_str())
        .collect::<Vec<_>>();
    assert!(!labels.contains(&"reviewer"), "{labels:?}");
}

#[test]
fn config_editor_shows_the_legacy_reviewer_backend_as_the_effective_value() {
    let mut runtime = runtime_with_config(
        "[providers.alpha]\nprotocol = \"responses\"\nreviewer = \"jev\"\n\n[providers.alpha.auth]\ntype = \"bearer\"\ncredential = \"k\"\n\n[providers.alpha.endpoints]\nbase_url = \"https://a.invalid/v1\"\n\n[providers.alpha.models.m]\n\n[agents.reviewer]\nprovider = \"alpha\"\nmodel = \"m\"\n",
    );
    runtime.state_mut().set_input("/config");
    runtime
        .handle_input_action(InputAction::Submit)
        .expect("config command is accepted");

    enter_config_table(&mut runtime, "agents");
    enter_config_table(&mut runtime, "reviewer");
    let dialog = runtime.state().dialog().expect("config dialog");
    let index = dialog
        .items
        .iter()
        .position(|item| item.label == "backend")
        .expect("backend field");
    assert_eq!(dialog.items[index].detail.as_deref(), Some("jev"));
    assert!(matches!(
        dialog.config_fields.get(index),
        Some(ConfigFieldRef::Choice(path)) if path == &["agents", "reviewer", "backend"]
    ));
}

#[test]
fn config_editor_shows_the_reviewer_backend_only_on_the_reviewer_route() {
    for (expert, visible) in [("reviewer", true), ("explorer", false)] {
        let mut runtime = runtime_with_config(&format!(
            "[providers.alpha]\nprotocol = \"responses\"\n\n[providers.alpha.auth]\ntype = \"bearer\"\ncredential = \"k\"\n\n[providers.alpha.endpoints]\nbase_url = \"https://a.invalid/v1\"\n\n[providers.alpha.models.m]\n\n[agents.{expert}]\nprovider = \"alpha\"\nmodel = \"m\"\n"
        ));
        runtime.state_mut().set_input("/config");
        runtime
            .handle_input_action(InputAction::Submit)
            .expect("config command is accepted");

        enter_config_table(&mut runtime, "agents");
        enter_config_table(&mut runtime, expert);
        let labels = runtime
            .state()
            .dialog()
            .expect("config dialog")
            .items
            .iter()
            .map(|item| item.label.as_str())
            .collect::<Vec<_>>();
        assert_eq!(labels.contains(&"backend"), visible, "{labels:?}");
    }
}

#[test]
fn config_editor_shows_reasoning_and_generation_defaults() {
    let mut runtime = runtime_with_config(
        "[providers.alpha]\nprotocol = \"responses\"\n\n[providers.alpha.models.m]\n\n[providers.alpha.models.m.capabilities]\nreasoning = true\n\n[providers.alpha.models.m.generation]\nreasoning_effort = \"medium\"\n",
    );
    runtime.state_mut().set_input("/config");
    runtime
        .handle_input_action(InputAction::Submit)
        .expect("config command is accepted");

    enter_config_table(&mut runtime, "providers");
    enter_config_table(&mut runtime, "alpha");
    enter_config_table(&mut runtime, "models");
    enter_config_table(&mut runtime, "m");
    enter_config_table(&mut runtime, "generation");
    let labels = runtime
        .state()
        .dialog()
        .expect("config dialog")
        .items
        .iter()
        .map(|item| item.label.as_str())
        .collect::<Vec<_>>();
    assert!(labels.contains(&"reasoning_effort"), "{labels:?}");
    assert!(labels.contains(&"temperature"), "{labels:?}");
    assert!(labels.contains(&"parallel_tool_calls"), "{labels:?}");
}

#[test]
fn config_editor_only_offers_entries_where_the_schema_allows_them() {
    let mut runtime = runtime_with_config(
        "config_version = 1\nactive_provider = \"alpha\"\n\n[providers.alpha]\nprotocol = \"responses\"\nmodel = \"m\"\n\n[providers.alpha.auth]\ntype = \"bearer\"\ncredential = \"k\"\n\n[providers.alpha.endpoints]\nbase_url = \"https://a.invalid/v1\"\n\n[providers.alpha.models.m]\n",
    );
    runtime.state_mut().set_input("/config");
    runtime
        .handle_input_action(InputAction::Submit)
        .expect("config command is accepted");

    let offers_new_entry = |runtime: &TuiRuntime| {
        runtime
            .state()
            .dialog()
            .expect("config dialog")
            .items
            .iter()
            .any(|item| item.id.starts_with("new/"))
    };

    enter_config_table(&mut runtime, "providers");
    assert!(
        offers_new_entry(&runtime),
        "providers is keyed by provider name"
    );

    enter_config_table(&mut runtime, "alpha");
    assert!(
        !offers_new_entry(&runtime),
        "a provider has a fixed field set"
    );

    enter_config_table(&mut runtime, "models");
    assert!(offers_new_entry(&runtime), "models is keyed by model id");
}

#[test]
fn config_editor_new_entries_start_from_the_schema() {
    let mut runtime = runtime_with_config(
        "config_version = 1\nactive_provider = \"alpha\"\n\n[providers.alpha]\nmodel = \"m\"\n\n[providers.alpha.auth]\ntype = \"bearer\"\ncredential = \"k\"\n\n[providers.alpha.endpoints]\nbase_url = \"https://a.invalid/v1\"\n\n[providers.alpha.models.m]\n",
    );
    runtime.state_mut().set_input("/config");
    runtime
        .handle_input_action(InputAction::Submit)
        .expect("config command is accepted");

    enter_config_table(&mut runtime, "providers");
    let index = runtime
        .state()
        .dialog()
        .expect("config dialog")
        .items
        .iter()
        .position(|item| item.id == "new/providers")
        .expect("new provider entry");
    runtime
        .state_mut()
        .dialog_mut()
        .expect("config dialog")
        .selected = index;
    runtime
        .handle_input_action(InputAction::DialogAccept)
        .expect("start naming the provider");
    for ch in "beta".chars() {
        runtime
            .handle_input_action(InputAction::ConfigEditInsert(ch))
            .expect("type the name");
    }
    runtime
        .handle_input_action(InputAction::ConfigEditConfirm)
        .expect("commit the name");

    let config_labels = |runtime: &TuiRuntime| {
        runtime
            .state()
            .dialog()
            .expect("config dialog")
            .items
            .iter()
            .map(|item| item.label.clone())
            .collect::<Vec<_>>()
    };
    assert!(config_labels(&runtime).contains(&"beta".to_string()));

    enter_config_table(&mut runtime, "beta");
    let labels = config_labels(&runtime);
    assert!(labels.contains(&"model".to_string()), "{labels:?}");
    assert!(labels.contains(&"auth".to_string()), "{labels:?}");
    assert!(labels.contains(&"endpoints".to_string()), "{labels:?}");

    enter_config_table(&mut runtime, "auth"); // add the optional table
    enter_config_table(&mut runtime, "auth");
    let labels = config_labels(&runtime);
    assert!(labels.contains(&"type".to_string()), "{labels:?}");
    assert!(
        labels.contains(&"credential".to_string()),
        "optional fields are offered for filling in: {labels:?}"
    );

    let index = runtime
        .state()
        .dialog()
        .expect("config dialog")
        .items
        .iter()
        .position(|item| item.label == "credential")
        .expect("credential entry");
    runtime
        .state_mut()
        .dialog_mut()
        .expect("config dialog")
        .selected = index;
    runtime
        .handle_input_action(InputAction::DialogAccept)
        .expect("fill the optional field");
    let dialog = runtime.state().dialog().expect("config dialog");
    let index = dialog
        .items
        .iter()
        .position(|item| item.label == "credential")
        .expect("credential entry");
    assert!(
        matches!(
            dialog.config_fields.get(index),
            Some(ConfigFieldRef::Field(path))
                if path == &["providers", "beta", "auth", "credential"]
        ),
        "the optional field became a real one"
    );
}

#[test]
fn config_editor_offers_choices_for_agent_model_and_reasoning() {
    let mut runtime = runtime_with_config(
        "config_version = 1\nactive_provider = \"alpha\"\n\n[providers.alpha]\nprotocol = \"responses\"\nmodel = \"m\"\n\n[providers.alpha.auth]\ntype = \"bearer\"\ncredential = \"k\"\n\n[providers.alpha.endpoints]\nbase_url = \"https://a.invalid/v1\"\n\n[providers.alpha.models.m]\n\n[agents.explorer]\nprovider = \"alpha\"\nmodel = \"m\"\nreasoning_effort = \"medium\"\n",
    );
    runtime.state_mut().set_input("/config");
    runtime
        .handle_input_action(InputAction::Submit)
        .expect("config command is accepted");

    enter_config_table(&mut runtime, "agents");
    enter_config_table(&mut runtime, "explorer");

    let dialog = runtime.state().dialog().expect("config dialog");
    for label in ["model", "reasoning_effort"] {
        let index = dialog
            .items
            .iter()
            .position(|item| item.label == label)
            .unwrap_or_else(|| panic!("{label} field"));
        assert!(
            matches!(
                dialog.config_fields.get(index),
                Some(ConfigFieldRef::Choice(_))
            ),
            "{label} should open a choice list"
        );
    }
}

#[test]
fn config_editor_offers_a_custom_value_for_open_choices() {
    let mut runtime = runtime_with_config(
        "config_version = 1\nactive_provider = \"alpha\"\n\n[providers.alpha]\nprotocol = \"responses\"\nmodel = \"m\"\n\n[providers.alpha.auth]\ntype = \"bearer\"\ncredential = \"k\"\n\n[providers.alpha.endpoints]\nbase_url = \"https://a.invalid/v1\"\n\n[providers.alpha.models.m]\n\n[agents.explorer]\nreasoning_effort = \"medium\"\n",
    );
    runtime.state_mut().set_input("/config");
    runtime
        .handle_input_action(InputAction::Submit)
        .expect("config command is accepted");

    enter_config_table(&mut runtime, "agents");
    enter_config_table(&mut runtime, "explorer");
    let index = runtime
        .state()
        .dialog()
        .expect("config dialog")
        .items
        .iter()
        .position(|item| item.label == "reasoning_effort")
        .expect("reasoning_effort field");
    runtime
        .state_mut()
        .dialog_mut()
        .expect("config dialog")
        .selected = index;
    runtime
        .handle_input_action(InputAction::DialogAccept)
        .expect("expand the field");

    let custom = runtime
        .state()
        .dialog()
        .expect("config dialog")
        .config_detail_items
        .iter()
        .position(|item| item.id == "custom")
        .expect("custom entry");
    assert_eq!(
        runtime
            .state()
            .dialog()
            .expect("config dialog")
            .config_detail_items
            .len(),
        crate::configuration::REASONING_EFFORTS.len() + 1
    );
    runtime
        .state_mut()
        .dialog_mut()
        .expect("config dialog")
        .config_detail_selected = custom;
    runtime
        .handle_input_action(InputAction::DialogAccept)
        .expect("choose the custom entry");

    assert!(
        runtime
            .state()
            .dialog()
            .expect("config dialog")
            .config_expanded
            .is_none(),
        "the list collapses before editing"
    );
    assert!(
        matches!(
            runtime.state().config_edit.as_ref().map(|edit| &edit.field),
            Some(ConfigFieldRef::Field(path)) if path == &["agents", "explorer", "reasoning_effort"]
        ),
        "the custom entry opens a text editor"
    );
}

const EDITABLE_CONFIG: &str = r#"config_version = 1
active_provider = "alpha"
[global]
max_iterations = 5
[global.retry]
enabled = false
backoff_multiplier = 2.0
[providers.alpha]
protocol = "responses"
model = "m"
[providers.alpha.auth]
type = "bearer"
credential = "key"
[providers.alpha.endpoints]
base_url = "https://a.invalid/v1"
[providers.alpha.models.m]
[mcp.demo]
type = "local"
command = ["echo", "hello"]
"#;

fn open_editable_config() -> (TuiRuntime, std::path::PathBuf) {
    let (mut runtime, path) = runtime_with_config_path(EDITABLE_CONFIG);
    crate::configuration::AppConfig::load_from_path(&path).expect("valid editable configuration");
    runtime
        .state_mut()
        .set_language(Some(crate::tui::i18n::Language::En));
    runtime.state_mut().set_input("/config");
    runtime
        .handle_input_action(InputAction::Submit)
        .expect("open configuration");
    (runtime, path)
}

#[test]
fn redact_toggles_the_saved_setting_and_displays_the_session_setting() {
    let (mut runtime, path) = runtime_with_config_path(EDITABLE_CONFIG);
    runtime.state_mut().redact_enabled = true;
    for (saved, key) in [
        (false, "runtime.redact_saved_off"),
        (true, "runtime.redact_saved_on"),
    ] {
        runtime.state_mut().set_input("/redact");
        runtime.handle_input_action(InputAction::Submit).unwrap();
        assert_eq!(
            crate::configuration::AppConfig::load_from_path(&path)
                .unwrap()
                .global
                .redact,
            saved
        );
        assert!(runtime.state().redact_enabled);
        assert_eq!(
            runtime.state().toast().unwrap().message,
            runtime.state().t(key)
        );
    }
    for enabled in [false, true] {
        runtime.apply_session_transport_event(SessionTransportEvent::RedactionChanged { enabled });
        assert_eq!(runtime.state().redact_enabled, enabled);
    }
}

fn toggle_config_retry(runtime: &mut TuiRuntime) {
    search_config(runtime, "enabled");
    runtime
        .handle_input_action(InputAction::DialogAccept)
        .expect("toggle retry");
}

#[test]
fn config_editor_pastes_into_the_edit_buffer_at_the_cursor() {
    let (mut runtime, _) = open_editable_config();
    search_config(&mut runtime, "base_url");
    runtime
        .handle_input_action(InputAction::DialogAccept)
        .expect("edit URL");
    let query = runtime.state().dialog().expect("dialog").query.clone();
    runtime
        .state_mut()
        .config_edit
        .as_mut()
        .expect("editing")
        .cursor = 8;
    let text = "server.example/路径";
    let action = crate::tui::input::map_paste_event(runtime.state(), text.into());
    runtime
        .handle_input_action(action)
        .expect("paste into field");
    let edit = runtime.state().config_edit.as_ref().expect("editing");
    assert_eq!(edit.buffer, "https://server.example/路径a.invalid/v1");
    assert_eq!(edit.cursor, 8 + text.len());
    assert_eq!(runtime.state().dialog().expect("dialog").query, query);
}

#[test]
fn config_editor_pasted_search_matches_typed_search() {
    let (mut runtime, _) = open_editable_config();
    let action = crate::tui::input::map_paste_event(runtime.state(), "max_iterations".into());
    runtime.handle_input_action(action).expect("paste query");
    let dialog = runtime.state().dialog().expect("dialog");
    assert_eq!(
        dialog
            .visible_items()
            .map(|(_, item)| item.label.as_str())
            .collect::<Vec<_>>(),
        ["max_iterations"]
    );
}

#[test]
fn config_editor_invalid_numbers_keep_the_edit_buffer_and_focus() {
    for (query, input, message) in [
        ("max_iterations", "five", "Enter a whole number"),
        ("backoff_multiplier", "two", "Enter a number"),
    ] {
        let (mut runtime, _) = open_editable_config();
        search_config(&mut runtime, query);
        runtime
            .handle_input_action(InputAction::DialogAccept)
            .expect("edit number");
        let edit = runtime.state_mut().config_edit.as_mut().expect("editing");
        edit.buffer = input.into();
        edit.cursor = input.len();
        runtime
            .handle_input_action(InputAction::ConfigEditConfirm)
            .expect("reject invalid number");
        let edit = runtime.state().config_edit.as_ref().expect("keep editing");
        assert_eq!(edit.buffer, input);
        assert_eq!(edit.cursor, input.len());
        assert_eq!(
            runtime
                .state()
                .dialog()
                .expect("dialog")
                .config_error
                .as_deref(),
            Some(message)
        );
        assert!(!runtime.state().dialog().expect("dialog").config_dirty);
        runtime
            .handle_input_action(InputAction::ConfigEditCancel)
            .expect("cancel edit");
        assert!(
            runtime
                .state()
                .dialog()
                .expect("dialog")
                .config_error
                .is_none()
        );
    }
}

#[test]
fn config_editor_invalid_draft_keeps_choices_and_arrays_editable() {
    let (mut runtime, _) = open_editable_config();
    runtime.config_draft.as_mut().expect("draft")["global"]["max_iterations"] = toml_edit::value(0);
    search_config(&mut runtime, "protocol");
    runtime
        .handle_input_action(InputAction::DialogAccept)
        .expect("expand protocol");
    assert!(
        runtime
            .state()
            .dialog()
            .expect("dialog")
            .config_expanded
            .is_some()
    );
    assert_eq!(
        runtime
            .state()
            .dialog()
            .expect("dialog")
            .config_detail_items
            .len(),
        4
    );
    runtime
        .handle_input_action(InputAction::ConfigCollapse)
        .expect("collapse");
    runtime
        .state_mut()
        .dialog_mut()
        .expect("dialog")
        .query
        .clear();
    search_config(&mut runtime, "command");
    runtime
        .handle_input_action(InputAction::DialogAccept)
        .expect("expand array");
    assert!(
        runtime
            .state()
            .dialog()
            .expect("dialog")
            .config_expanded
            .is_some()
    );
    assert_eq!(
        runtime
            .state()
            .dialog()
            .expect("dialog")
            .config_detail_items
            .len(),
        2
    );
    runtime
        .handle_input_action(InputAction::ConfigCollapse)
        .expect("collapse");
    runtime
        .state_mut()
        .dialog_mut()
        .expect("dialog")
        .query
        .clear();
    search_config(&mut runtime, "providers.alpha.model");
    runtime
        .handle_input_action(InputAction::DialogAccept)
        .expect("expand model choices");
    assert!(
        runtime
            .state()
            .dialog()
            .expect("dialog")
            .config_detail_items
            .iter()
            .any(|item| item.label == "m")
    );
}

#[test]
fn config_editor_search_matches_dotted_field_paths() {
    let (mut runtime, _) = open_editable_config();
    search_config(&mut runtime, "global.max_iterations");
    assert_eq!(
        runtime
            .state()
            .dialog()
            .expect("dialog")
            .visible_items()
            .map(|(_, item)| item.label.as_str())
            .collect::<Vec<_>>(),
        ["max_iterations"]
    );
}

#[test]
fn config_editor_cancelling_a_new_array_item_restores_the_list() {
    let (mut runtime, _) = open_editable_config();
    search_config(&mut runtime, "command");
    runtime
        .handle_input_action(InputAction::DialogAccept)
        .expect("expand array");
    runtime
        .handle_input_action(InputAction::ConfigListAppend)
        .expect("append item");
    runtime
        .handle_input_action(InputAction::ConfigEditCancel)
        .expect("cancel item");
    assert_eq!(
        runtime
            .state()
            .dialog()
            .expect("dialog")
            .config_detail_items
            .len(),
        2
    );
    assert!(!runtime.state().dialog().expect("dialog").config_dirty);
}

#[test]
fn config_editor_custom_choice_displays_the_edit_buffer_and_cursor() {
    let (mut runtime, _) = open_editable_config();
    search_config(&mut runtime, "providers.alpha.model");
    runtime
        .handle_input_action(InputAction::DialogAccept)
        .expect("expand model choices");
    let custom = runtime
        .state()
        .dialog()
        .expect("dialog")
        .config_detail_items
        .iter()
        .position(|item| item.id == "custom")
        .expect("custom choice");
    runtime
        .state_mut()
        .dialog_mut()
        .expect("dialog")
        .config_detail_selected = custom;
    runtime
        .handle_input_action(InputAction::DialogAccept)
        .expect("edit custom value");
    let action = crate::tui::input::map_paste_event(runtime.state(), "CUSTOM-EDIT".into());
    runtime
        .handle_input_action(action)
        .expect("paste custom value");
    let mut terminal =
        ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 24)).expect("terminal");
    terminal
        .draw(|frame| crate::tui::render::render(frame, runtime.state_mut()))
        .expect("draw");
    let text: String = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect();
    assert!(text.contains("mCUSTOM-EDIT▏"), "{text}");
}

#[test]
fn deferred_settings_keep_each_assignment_in_submission_order() {
    let mut commands = VecDeque::new();
    enqueue_deferred_command(
        &mut commands,
        SessionEngineCommand::SetModel("first".into()),
    );
    enqueue_deferred_command(
        &mut commands,
        SessionEngineCommand::SetPermissionMode(crate::permission::PermissionMode::Safe),
    );
    enqueue_deferred_command(&mut commands, SessionEngineCommand::SetModel("last".into()));
    enqueue_deferred_command(
        &mut commands,
        SessionEngineCommand::SetExpertAllowedModels {
            fallback_to_main: None,
            agent_name: "explorer".into(),
            model_ids: vec!["allowed-first".into()],
        },
    );
    enqueue_deferred_command(
        &mut commands,
        SessionEngineCommand::SetExpertAllowedModels {
            fallback_to_main: None,
            agent_name: "explorer".into(),
            model_ids: vec!["allowed-last".into()],
        },
    );

    assert!(matches!(
        commands.pop_front(),
        Some(SessionEngineCommand::SetModel(model)) if model == "first"
    ));
    assert!(matches!(
        commands.pop_front(),
        Some(SessionEngineCommand::SetPermissionMode(
            crate::permission::PermissionMode::Safe
        ))
    ));
    assert!(matches!(
        commands.pop_front(),
        Some(SessionEngineCommand::SetModel(model)) if model == "last"
    ));
    assert!(matches!(
        commands.pop_front(),
        Some(SessionEngineCommand::SetExpertAllowedModels { agent_name, model_ids, .. })
            if agent_name == "explorer" && model_ids == vec!["allowed-first"]
    ));
    assert!(matches!(
        commands.pop_front(),
        Some(SessionEngineCommand::SetExpertAllowedModels { agent_name, model_ids, .. })
            if agent_name == "explorer" && model_ids == vec!["allowed-last"]
    ));
    assert!(commands.is_empty());
}

#[test]
fn fast_mode_toggle_keeps_its_position_between_model_changes() {
    let mut commands = VecDeque::new();
    enqueue_deferred_command(
        &mut commands,
        SessionEngineCommand::SetModel("first".into()),
    );
    enqueue_deferred_command(&mut commands, SessionEngineCommand::ToggleFastMode);
    enqueue_deferred_command(&mut commands, SessionEngineCommand::SetModel("last".into()));

    assert!(matches!(
        commands.pop_front(),
        Some(SessionEngineCommand::SetModel(model)) if model == "first"
    ));
    assert!(matches!(
        commands.pop_front(),
        Some(SessionEngineCommand::ToggleFastMode)
    ));
    assert!(matches!(
        commands.pop_front(),
        Some(SessionEngineCommand::SetModel(model)) if model == "last"
    ));
    assert!(commands.is_empty());
}

#[test]
fn queued_prompt_keeps_its_position_between_model_changes() {
    let mut commands = VecDeque::new();
    enqueue_deferred_command(
        &mut commands,
        SessionEngineCommand::SetModel("first".into()),
    );
    enqueue_deferred_command(
        &mut commands,
        SessionEngineCommand::Prompt(UserMessageSubmission::new(
            "prompt",
            crate::user_content::UserMessageContent::from("prompt"),
        )),
    );
    enqueue_deferred_command(&mut commands, SessionEngineCommand::SetModel("last".into()));

    assert!(matches!(
        commands.pop_front(),
        Some(SessionEngineCommand::SetModel(model)) if model == "first"
    ));
    assert!(matches!(
        commands.pop_front(),
        Some(SessionEngineCommand::Prompt(prompt)) if prompt.id == "prompt"
    ));
    assert!(matches!(
        commands.pop_front(),
        Some(SessionEngineCommand::SetModel(model)) if model == "last"
    ));
    assert!(commands.is_empty());
}

#[test]
fn reasoning_changes_keep_their_order_around_a_fast_mode_toggle() {
    let mut commands = VecDeque::new();
    enqueue_deferred_command(
        &mut commands,
        SessionEngineCommand::SetReasoningEffort(crate::request_builder::ModelReasoningEffort::Low),
    );
    enqueue_deferred_command(&mut commands, SessionEngineCommand::ToggleFastMode);
    enqueue_deferred_command(
        &mut commands,
        SessionEngineCommand::SetReasoningEffort(
            crate::request_builder::ModelReasoningEffort::High,
        ),
    );

    assert!(matches!(
        commands.pop_front(),
        Some(SessionEngineCommand::SetReasoningEffort(
            crate::request_builder::ModelReasoningEffort::Low
        ))
    ));
    assert!(matches!(
        commands.pop_front(),
        Some(SessionEngineCommand::ToggleFastMode)
    ));
    assert!(matches!(
        commands.pop_front(),
        Some(SessionEngineCommand::SetReasoningEffort(
            crate::request_builder::ModelReasoningEffort::High
        ))
    ));
    assert!(commands.is_empty());
}

#[test]
fn deferred_toggles_retain_each_operation() {
    let mut commands = VecDeque::new();
    enqueue_deferred_command(&mut commands, SessionEngineCommand::ToggleFastMode);
    enqueue_deferred_command(&mut commands, SessionEngineCommand::ToggleFastMode);
    enqueue_deferred_command(
        &mut commands,
        SessionEngineCommand::ToggleMcpServer("docs".into()),
    );
    enqueue_deferred_command(
        &mut commands,
        SessionEngineCommand::ToggleMcpServer("docs".into()),
    );

    assert_eq!(commands.len(), 4);
    assert!(matches!(
        commands.pop_front(),
        Some(SessionEngineCommand::ToggleFastMode)
    ));
    assert!(matches!(
        commands.pop_front(),
        Some(SessionEngineCommand::ToggleFastMode)
    ));
    assert!(matches!(
        commands.pop_front(),
        Some(SessionEngineCommand::ToggleMcpServer(server)) if server == "docs"
    ));
    assert!(matches!(
        commands.pop_front(),
        Some(SessionEngineCommand::ToggleMcpServer(server)) if server == "docs"
    ));
}

#[test]
fn parked_commands_stay_before_later_deferred_commands() {
    let (session_tx, mut session_rx) =
        crate::session::runner::SessionTransportEventSender::channel();
    let mut parked_commands = VecDeque::new();
    let mut change_notice_sent = false;
    let mut deferred_commands = VecDeque::from([SessionEngineCommand::SetPermissionMode(
        crate::permission::PermissionMode::Auto,
    )]);

    park_active_turn_command(
        &mut parked_commands,
        SessionEngineCommand::SetModel("earlier".into()),
        &session_tx,
        &mut change_notice_sent,
    );
    flush_parked_commands(&mut deferred_commands, &mut parked_commands);

    assert!(matches!(
        deferred_commands.pop_front(),
        Some(SessionEngineCommand::SetModel(model)) if model == "earlier"
    ));
    assert!(matches!(
        deferred_commands.pop_front(),
        Some(SessionEngineCommand::SetPermissionMode(
            crate::permission::PermissionMode::Auto
        ))
    ));
    assert!(matches!(
        session_rx.try_recv(),
        Ok(SessionTransportEvent::Notice(notice))
            if notice.message == "Change queued for after the current turn"
    ));
}

mod integration_tests {
    use super::*;

    fn test_transcript(
        name: &str,
        history: Vec<(String, String)>,
    ) -> (PathBuf, Arc<StdMutex<TranscriptRecorder>>) {
        let sessions_dir = std::env::temp_dir().join(format!(
            "letcode-tui-runner-interrupt-{name}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        let mut recorder = TranscriptRecorder::create(&sessions_dir).expect("create transcript");
        recorder
            .record_session_started("m1")
            .expect("record session start");
        // Avoid a title-generation side request in tests that exercise a prompt.
        recorder
            .record_session_title("runner interrupt test")
            .expect("record title");
        for (user, assistant) in history {
            recorder
                .record_user_message(user)
                .expect("record user message");
            recorder
                .record_assistant_message(assistant)
                .expect("record assistant message");
        }
        (sessions_dir, Arc::new(StdMutex::new(recorder)))
    }

    fn records(transcript: &Arc<StdMutex<TranscriptRecorder>>) -> Vec<TranscriptRecord> {
        let recorder = transcript.lock().expect("lock transcript");
        read_records(recorder.path()).expect("read transcript")
    }

    fn planned_interrupt(
        transcript: &Arc<StdMutex<TranscriptRecorder>>,
        parent_tool_calls: Vec<(String, String)>,
    ) -> InterruptRequest {
        let recorder = transcript.lock().expect("lock transcript");
        let (transcript_revision, branch_id, turn_id, _) =
            recorder.interrupt_transcript_plan().unwrap_or_else(|_| {
                (
                    0,
                    recorder.current_context_branch_id().map(str::to_string),
                    None,
                    Vec::new(),
                )
            });
        InterruptRequest {
            parent_tool_calls,
            active_runs: Vec::new(),
            turn_id,
            transcript_revision,
            branch_id,
        }
    }

    fn turn_started(turn_id: u64) -> TurnStartedEvent {
        TurnStartedEvent { turn_id }
    }

    #[tokio::test]
    async fn active_operation_forwards_runner_events_but_suppresses_done() {
        let (control_tx, mut control_rx) = mpsc::unbounded_channel();
        let (runner_tx, mut runner_rx) = mpsc::unbounded_channel();
        let mut deferred_commands = VecDeque::new();
        let pending_operation = std::future::pending::<()>();
        tokio::pin!(pending_operation);

        runner_tx
            .send(SessionTransportEvent::Done)
            .expect("runner event sender remains open");
        assert!(matches!(
            crate::session::engine::select_active_session_operation_with_events(
                &mut control_rx,
                &mut deferred_commands,
                pending_operation.as_mut(),
                Some(&mut runner_rx),
            )
            .await,
            ActiveSessionOperation::RunnerEvent(SessionTransportEvent::Done)
        ));

        control_tx
            .send(SessionEngineControl::Interrupt)
            .expect("queue interrupt");
        runner_tx
            .send(SessionTransportEvent::AssistantDone { message_id: None })
            .expect("runner event sender remains open");
        assert!(matches!(
            crate::session::engine::select_active_session_operation_with_events(
                &mut control_rx,
                &mut deferred_commands,
                pending_operation.as_mut(),
                Some(&mut runner_rx),
            )
            .await,
            ActiveSessionOperation::Interrupted
        ));
        assert!(matches!(
            runner_rx.try_recv(),
            Ok(SessionTransportEvent::AssistantDone { .. })
        ));
    }

    #[tokio::test]
    async fn completed_operation_forwards_queued_events_before_done() {
        let (_control_tx, mut control_rx) = mpsc::unbounded_channel();
        let (runner_tx, mut runner_rx) = mpsc::unbounded_channel();
        let (session_tx, mut session_rx) =
            crate::session::runner::SessionTransportEventSender::channel();
        let mut deferred_commands = VecDeque::new();
        let operation = async {
            runner_tx
                .send(SessionTransportEvent::AssistantDone { message_id: None })
                .expect("runner event receiver remains open");
            runner_tx
                .send(SessionTransportEvent::Error(ErrorEvent::new(
                    "request failed",
                )))
                .expect("runner event receiver remains open");
            runner_tx
                .send(SessionTransportEvent::Done)
                .expect("runner event receiver remains open");
        };
        tokio::pin!(operation);

        assert!(matches!(
            crate::session::engine::select_active_session_operation_with_events(
                &mut control_rx,
                &mut deferred_commands,
                operation.as_mut(),
                Some(&mut runner_rx),
            )
            .await,
            ActiveSessionOperation::Completed(())
        ));
        crate::session::engine::forward_queued_runner_events(&mut runner_rx, &session_tx);
        session_tx
            .send(SessionTransportEvent::Done)
            .expect("session event receiver remains open");

        assert!(matches!(
            session_rx.try_recv(),
            Ok(SessionTransportEvent::AssistantDone { .. })
        ));
        assert!(matches!(
            session_rx.try_recv(),
            Ok(SessionTransportEvent::Error(_))
        ));
        assert!(matches!(
            session_rx.try_recv(),
            Ok(SessionTransportEvent::Done)
        ));
        assert!(session_rx.try_recv().is_err());
    }

    #[test]
    fn a_background_completion_does_not_suppress_the_queued_change_notice() {
        let (session_tx, mut session_rx) =
            crate::session::runner::SessionTransportEventSender::channel();
        let mut parked_commands = VecDeque::new();
        let mut change_notice_sent = false;
        enqueue_deferred_command(
            &mut parked_commands,
            SessionEngineCommand::BackgroundSubagentCompleted {
                generation: None,
                launch_revision: 0,
                parent_session_id: "parent".into(),
                parent_tool_call_id: None,
                result: Err("failed".into()),
            },
        );

        park_active_turn_command(
            &mut parked_commands,
            SessionEngineCommand::ToggleFastMode,
            &session_tx,
            &mut change_notice_sent,
        );

        assert!(matches!(
            session_rx.try_recv(),
            Ok(SessionTransportEvent::Notice(notice))
                if notice.message == "Change queued for after the current turn"
        ));
    }

    #[test]
    fn active_turn_reject_is_not_parked_by_engine() {
        let (session_tx, mut session_rx) =
            crate::session::runner::SessionTransportEventSender::channel();
        let mut parked_commands = VecDeque::new();
        let mut change_notice_sent = false;
        let (_dir, transcript) = test_transcript("active-turn-reject", Vec::new());
        let subagent_runtime = crate::subagent::SubagentPool::new();
        let mut background_deliveries = std::collections::HashMap::new();

        for command in [
            SessionEngineCommand::NewSession,
            SessionEngineCommand::DeleteCurrentSession,
        ] {
            crate::session::engine::handle_active_turn_command(
                command,
                &mut parked_commands,
                &session_tx,
                &transcript,
                &subagent_runtime,
                &mut background_deliveries,
                &mut change_notice_sent,
            );

            assert!(parked_commands.is_empty());
            assert!(matches!(
                session_rx.try_recv(),
                Ok(SessionTransportEvent::Notice(notice)) if notice.message == "Turn still running"
            ));
        }
    }

    #[test]
    fn active_turn_reports_a_background_completion_before_parking_it() {
        let (session_tx, mut session_rx) =
            crate::session::runner::SessionTransportEventSender::channel();
        let mut parked_commands = VecDeque::new();
        let mut change_notice_sent = false;
        let (_dir, transcript) = test_transcript("active-turn-completion", Vec::new());
        let session_id = transcript
            .lock()
            .expect("transcript")
            .session_id()
            .to_string();
        let subagent_runtime = crate::subagent::SubagentPool::new();
        let mut background_deliveries = std::collections::HashMap::new();

        crate::session::engine::handle_active_turn_command(
            SessionEngineCommand::BackgroundSubagentCompleted {
                generation: None,
                launch_revision: 0,
                parent_session_id: session_id,
                parent_tool_call_id: Some("call-1".into()),
                result: Ok(completed_run_summary()),
            },
            &mut parked_commands,
            &session_tx,
            &transcript,
            &subagent_runtime,
            &mut background_deliveries,
            &mut change_notice_sent,
        );

        assert!(matches!(
            session_rx.try_recv(),
            Ok(SessionTransportEvent::BackgroundSubagentCompleted { .. })
        ));
        assert!(matches!(
            parked_commands.pop_front(),
            Some(SessionEngineCommand::BackgroundSubagentCompleted { .. })
        ));
    }

    #[test]
    fn busy_phases_refuse_history_navigation_with_one_policy() {
        let (session_tx, mut session_rx) =
            crate::session::runner::SessionTransportEventSender::channel();
        let mut parked_commands = VecDeque::new();
        let mut change_notice_sent = false;
        let (_dir, transcript) = test_transcript("busy-history-navigation", Vec::new());
        let subagent_runtime = crate::subagent::SubagentPool::new();
        let mut background_deliveries = std::collections::HashMap::new();

        for command in [
            SessionEngineCommand::Undo,
            SessionEngineCommand::ShowHistoryTree,
        ] {
            crate::session::engine::handle_active_turn_command(
                command,
                &mut parked_commands,
                &session_tx,
                &transcript,
                &subagent_runtime,
                &mut background_deliveries,
                &mut change_notice_sent,
            );
        }

        assert!(matches!(
            session_rx.try_recv(),
            Ok(SessionTransportEvent::Notice(notice))
                if notice.message == "history navigation is unavailable while a turn is active"
        ));
        assert!(matches!(
            session_rx.try_recv(),
            Ok(SessionTransportEvent::Error(_))
        ));
        assert!(parked_commands.is_empty());
    }

    fn completed_run_summary() -> crate::subagent::SubagentRunSummary {
        crate::subagent::SubagentRunSummary {
            plain_result: false,
            run_id: "run-1".into(),
            child_session_id: "child-1".into(),
            agent_name: "explorer".into(),
            status: crate::subagent::SubagentStatus::Completed,
            failure_kind: None,
            summary: "the child finished".into(),
            structured_result: crate::subagent::StructuredSubagentResult {
                status: "completed".into(),
                summary: "the child finished".into(),
                malformed: false,
                findings: Vec::new(),
                files_read: Vec::new(),
                files_changed: Vec::new(),
                commands_run: Vec::new(),
                validation: Vec::new(),
                blockers: Vec::new(),
                next_steps: Vec::new(),
                run_id: "run-1".into(),
                child_session_id: "child-1".into(),
                raw_excerpt: None,
            },
        }
    }

    #[tokio::test]
    async fn queued_shutdown_interrupts_active_session_operation() {
        let (control_tx, mut control_rx) = mpsc::unbounded_channel();
        let mut deferred_commands = VecDeque::new();
        control_tx
            .send(SessionEngineControl::Shutdown)
            .expect("queue shutdown");
        let pending_operation = std::future::pending::<()>();
        tokio::pin!(pending_operation);

        assert!(matches!(
            select_active_session_operation(
                &mut control_rx,
                &mut deferred_commands,
                pending_operation.as_mut(),
            )
            .await,
            ActiveSessionOperation::Shutdown
        ));
    }

    #[tokio::test]
    async fn queued_interrupt_then_shutdown_returns_shutdown() {
        let (control_tx, mut control_rx) = mpsc::unbounded_channel();
        let mut deferred_commands = VecDeque::new();
        control_tx
            .send(SessionEngineControl::Interrupt)
            .expect("queue interrupt");
        control_tx
            .send(SessionEngineControl::Shutdown)
            .expect("queue shutdown");
        let pending_operation = std::future::pending::<()>();
        tokio::pin!(pending_operation);

        assert!(matches!(
            select_active_session_operation(
                &mut control_rx,
                &mut deferred_commands,
                pending_operation.as_mut(),
            )
            .await,
            ActiveSessionOperation::Shutdown
        ));
    }

    #[tokio::test]
    async fn queued_interrupt_then_shutdown_stops_manual_compaction() {
        let (control_tx, mut control_rx) = mpsc::unbounded_channel();
        let mut deferred_commands = VecDeque::new();
        control_tx
            .send(SessionEngineControl::Interrupt)
            .expect("queue interrupt");
        control_tx
            .send(SessionEngineControl::Shutdown)
            .expect("queue shutdown");
        let pending_operation = std::future::pending::<()>();
        tokio::pin!(pending_operation);

        assert!(matches!(
            select_manual_compaction_operation(
                &mut control_rx,
                &mut deferred_commands,
                pending_operation.as_mut(),
            )
            .await,
            ManualCompactionOperation::Shutdown
        ));
    }

    #[tokio::test]
    async fn manual_compaction_services_queued_child_navigation() {
        let (control_tx, mut control_rx) = mpsc::unbounded_channel();
        let mut deferred_commands = VecDeque::new();
        control_tx
            .send(SessionEngineControl::Command(
                SessionEngineCommand::ViewChild {
                    navigation: crate::command::ChildNavigation::Next,
                    anchor_child_session_id: Some("child-1".into()),
                },
            ))
            .expect("queue view child");
        let pending_operation = std::future::pending::<()>();
        tokio::pin!(pending_operation);

        let operation = select_manual_compaction_operation(
            &mut control_rx,
            &mut deferred_commands,
            pending_operation.as_mut(),
        )
        .await;

        assert!(matches!(
            operation,
            ManualCompactionOperation::Navigation(ManualCompactionNavigation::ViewChild {
                navigation: crate::command::ChildNavigation::Next,
                anchor_child_session_id: Some(anchor),
            }) if anchor == "child-1"
        ));
        assert!(deferred_commands.is_empty());
    }

    #[tokio::test]
    async fn manual_compaction_services_child_navigation_while_waiting() {
        let (control_tx, mut control_rx) = mpsc::unbounded_channel();
        let mut deferred_commands = VecDeque::new();
        let pending_operation = std::future::pending::<()>();
        tokio::pin!(pending_operation);

        tokio::spawn(async move {
            tokio::task::yield_now().await;
            let _ = control_tx.send(SessionEngineControl::Command(
                SessionEngineCommand::ViewParent,
            ));
            // Keep the channel open for the duration of the select.
            std::future::pending::<()>().await;
        });

        let operation = select_manual_compaction_operation(
            &mut control_rx,
            &mut deferred_commands,
            pending_operation.as_mut(),
        )
        .await;

        assert!(matches!(
            operation,
            ManualCompactionOperation::Navigation(ManualCompactionNavigation::ViewParent)
        ));
    }

    #[tokio::test]
    async fn manual_compaction_still_defers_command_changes() {
        let (control_tx, mut control_rx) = mpsc::unbounded_channel();
        let mut deferred_commands = VecDeque::new();
        control_tx
            .send(SessionEngineControl::Command(
                SessionEngineCommand::SetModel("model-b".into()),
            ))
            .expect("queue set model");
        control_tx
            .send(SessionEngineControl::Shutdown)
            .expect("queue shutdown");
        let pending_operation = std::future::pending::<()>();
        tokio::pin!(pending_operation);

        let operation = select_manual_compaction_operation(
            &mut control_rx,
            &mut deferred_commands,
            pending_operation.as_mut(),
        )
        .await;

        assert!(matches!(operation, ManualCompactionOperation::Shutdown));
        assert!(matches!(
            deferred_commands.pop_front(),
            Some(SessionEngineCommand::SetModel(model)) if model == "model-b"
        ));
    }

    #[tokio::test]
    async fn queued_interrupt_then_disconnect_returns_shutdown() {
        let (control_tx, mut control_rx) = mpsc::unbounded_channel();
        let mut deferred_commands = VecDeque::new();
        control_tx
            .send(SessionEngineControl::Interrupt)
            .expect("queue interrupt");
        drop(control_tx);
        let pending_operation = std::future::pending::<()>();
        tokio::pin!(pending_operation);

        assert!(matches!(
            select_active_session_operation(
                &mut control_rx,
                &mut deferred_commands,
                pending_operation.as_mut(),
            )
            .await,
            ActiveSessionOperation::Shutdown
        ));
    }

    #[tokio::test]
    async fn idle_interrupt_is_not_dropped_before_engine_dispatch() {
        let (control_tx, mut control_rx) = mpsc::unbounded_channel();
        let mut deferred_commands = VecDeque::new();
        control_tx
            .send(SessionEngineControl::Interrupt)
            .expect("queue interrupt");

        assert!(matches!(
            next_idle_session_operation(&mut control_rx, &mut deferred_commands).await,
            Some(crate::session::engine::IdleSessionOperation::Interrupt)
        ));
    }

    #[tokio::test]
    async fn idle_shutdown_and_disconnect_prevent_deferred_command_dispatch() {
        for shutdown in [true, false] {
            let (control_tx, mut control_rx) = mpsc::unbounded_channel();
            let mut deferred_commands =
                VecDeque::from([SessionEngineCommand::Prompt(UserMessageSubmission::new(
                    "deferred",
                    crate::user_content::UserMessageContent::from("deferred"),
                ))]);
            if shutdown {
                control_tx
                    .send(SessionEngineControl::Shutdown)
                    .expect("queue shutdown");
            } else {
                drop(control_tx);
            }

            assert!(
                next_idle_session_operation(&mut control_rx, &mut deferred_commands)
                    .await
                    .is_none()
            );
            assert_eq!(deferred_commands.len(), 1);
        }
    }

    #[tokio::test]
    async fn disconnected_control_ingress_interrupts_active_session_operation() {
        let (control_tx, mut control_rx) = mpsc::unbounded_channel::<SessionEngineControl>();
        let mut deferred_commands = VecDeque::new();
        drop(control_tx);
        let pending_operation = std::future::pending::<()>();
        tokio::pin!(pending_operation);

        assert!(matches!(
            select_active_session_operation(
                &mut control_rx,
                &mut deferred_commands,
                pending_operation.as_mut(),
            )
            .await,
            ActiveSessionOperation::Shutdown
        ));
    }

    #[test]
    fn session_title_base_sequence_remains_resolvable_for_interrupt_branch_scope() {
        let (_, transcript) = test_transcript("title-base-sequence-interrupt", Vec::new());
        let mut recorder = transcript.lock().expect("lock transcript");
        let title_sequence = read_records(recorder.path())
            .expect("read transcript records")
            .into_iter()
            .find(|record| matches!(record.event, TranscriptEvent::SessionTitle { .. }))
            .expect("session title exists")
            .sequence;

        recorder
            .record_context_branch_created("branch-a", ROOT_CONTEXT_BRANCH_ID, title_sequence, None)
            .expect("title sequence resolves on root branch");
    }

    #[test]
    fn record_interrupt_transcript_scopes_active_turn_to_recorder_branch() {
        let (_, transcript) = test_transcript("branch-scoped-interrupt", Vec::new());
        {
            let mut recorder = transcript.lock().expect("lock transcript");
            let root_leaf_sequence = read_records(recorder.path())
                .expect("read root records")
                .last()
                .expect("session metadata exists")
                .sequence;
            recorder
                .record_context_branch_created(
                    "branch-a",
                    ROOT_CONTEXT_BRANCH_ID,
                    root_leaf_sequence,
                    None,
                )
                .expect("create branch A");
            recorder
                .record_context_checkout("branch-a", root_leaf_sequence)
                .expect("checkout branch A");
            recorder.set_current_context_branch_id(Some("branch-a".into()));
            recorder
                .record_turn_started(turn_started(41))
                .expect("start branch A turn");

            recorder
                .record_context_branch_created(
                    "branch-b",
                    ROOT_CONTEXT_BRANCH_ID,
                    root_leaf_sequence,
                    None,
                )
                .expect("create branch B");
            recorder
                .record_context_checkout("branch-b", root_leaf_sequence)
                .expect("checkout branch B");
            recorder.set_current_context_branch_id(Some("branch-b".into()));
            recorder
                .record_turn_started(turn_started(42))
                .expect("start branch B turn");

            recorder.set_current_context_branch_id(Some("branch-a".into()));
        }

        record_interrupt_transcript(
            &transcript,
            &planned_interrupt(&transcript, vec![("call-a".into(), "shell__exec".into())]),
        )
        .expect("interrupt transcript should persist");

        let after = records(&transcript);
        let interruptions = after
            .iter()
            .filter(|record| matches!(record.event, TranscriptEvent::TurnInterrupted { .. }))
            .collect::<Vec<_>>();
        assert_eq!(interruptions.len(), 1);
        assert!(matches!(
            &interruptions[0].event,
            TranscriptEvent::TurnInterrupted { turn_id: Some(41) }
        ));
        assert_eq!(
            interruptions[0].context_branch_id.as_deref(),
            Some("branch-a")
        );
        assert!(after.iter().any(|record| {
            matches!(
                &record.event,
                TranscriptEvent::ToolCallCancelled { call_id, name }
                    if call_id == "call-a" && name == "shell__exec"
            ) && record.context_branch_id.as_deref() == Some("branch-a")
        }));
    }

    #[test]
    fn record_interrupt_transcript_pre_start_cancellation_does_not_interrupt_sibling_turn() {
        let (_, transcript) = test_transcript("branch-pre-start-cancel", Vec::new());
        {
            let mut recorder = transcript.lock().expect("lock transcript");
            let root_leaf_sequence = read_records(recorder.path())
                .expect("read root records")
                .last()
                .expect("session metadata exists")
                .sequence;
            recorder
                .record_context_branch_created(
                    "branch-a",
                    ROOT_CONTEXT_BRANCH_ID,
                    root_leaf_sequence,
                    None,
                )
                .expect("create branch A");
            recorder
                .record_context_checkout("branch-a", root_leaf_sequence)
                .expect("checkout branch A");

            recorder
                .record_context_branch_created(
                    "branch-b",
                    ROOT_CONTEXT_BRANCH_ID,
                    root_leaf_sequence,
                    None,
                )
                .expect("create branch B");
            recorder
                .record_context_checkout("branch-b", root_leaf_sequence)
                .expect("checkout branch B");
            recorder.set_current_context_branch_id(Some("branch-b".into()));
            recorder
                .record_turn_started(turn_started(52))
                .expect("start branch B turn");

            recorder.set_current_context_branch_id(Some("branch-a".into()));
        }

        record_interrupt_transcript(
            &transcript,
            &planned_interrupt(&transcript, vec![("call-a".into(), "shell__exec".into())]),
        )
        .expect("interrupt transcript should persist");

        let after = records(&transcript);
        assert!(
            !after
                .iter()
                .any(|record| matches!(record.event, TranscriptEvent::TurnInterrupted { .. }))
        );
        assert!(after.iter().any(|record| {
            matches!(
                &record.event,
                TranscriptEvent::ToolCallCancelled { call_id, name }
                    if call_id == "call-a" && name == "shell__exec"
            ) && record.context_branch_id.as_deref() == Some("branch-a")
        }));
    }

    #[test]
    fn record_interrupt_transcript_normalizes_root_branch() {
        let (_, transcript) = test_transcript("root-active-turn-interrupt", Vec::new());
        {
            let mut recorder = transcript.lock().expect("lock transcript");
            assert_eq!(recorder.current_context_branch_id(), None);
            recorder
                .record_turn_started(turn_started(61))
                .expect("start root turn");
        }

        record_interrupt_transcript(&transcript, &planned_interrupt(&transcript, Vec::new()))
            .expect("interrupt transcript should persist");

        let interruptions = records(&transcript)
            .into_iter()
            .filter(|record| matches!(record.event, TranscriptEvent::TurnInterrupted { .. }))
            .collect::<Vec<_>>();
        assert_eq!(interruptions.len(), 1);
        assert!(matches!(
            &interruptions[0].event,
            TranscriptEvent::TurnInterrupted { turn_id: Some(61) }
        ));
        assert_eq!(interruptions[0].context_branch_id, None);
    }

    #[test]
    fn same_turn_stale_interrupt_plan_refreshes_parent_tool_calls() {
        let (_, transcript) = test_transcript("same-turn-stale-interrupt-refresh", Vec::new());
        {
            let mut recorder = transcript.lock().expect("lock transcript");
            recorder
                .record_turn_started(turn_started(81))
                .expect("start turn");
            recorder
                .record_tool_call_started("call-1", "shell__exec", serde_json::json!({}))
                .expect("start first tool");
        }
        let plan = planned_interrupt(&transcript, vec![("call-1".into(), "shell__exec".into())]);
        transcript
            .lock()
            .expect("lock transcript")
            .record_tool_call_started("call-2", "fs__read", serde_json::json!({}))
            .expect("start second tool in same turn");
        assert_ne!(
            transcript.lock().expect("lock transcript").sequence(),
            plan.transcript_revision
        );
        record_interrupt_transcript(&transcript, &plan).expect("persist refreshed interrupt plan");
        let after = records(&transcript);
        let cancelled_calls = after
            .iter()
            .filter_map(|record| match &record.event {
                TranscriptEvent::ToolCallCancelled { call_id, name } => {
                    Some((call_id.as_str(), name.as_str()))
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            cancelled_calls,
            [("call-1", "shell__exec"), ("call-2", "fs__read")]
        );
        assert!(matches!(
            after.last().map(|record| &record.event),
            Some(TranscriptEvent::TurnInterrupted { turn_id: Some(81) })
        ));
    }

    fn stale_interrupt_plan_with_different_identity_is_rejected(
        name: &str,
        turn_id: Option<u64>,
        branch_id: Option<&str>,
    ) {
        let (_, transcript) = test_transcript(name, Vec::new());
        {
            let mut recorder = transcript.lock().expect("lock transcript");
            recorder
                .record_turn_started(turn_started(82))
                .expect("start turn");
        }
        let mut plan = planned_interrupt(&transcript, Vec::new());
        transcript
            .lock()
            .expect("lock transcript")
            .record_user_message("advance transcript")
            .expect("advance transcript");
        plan.turn_id = turn_id;
        plan.branch_id = branch_id.map(str::to_string);
        assert!(record_interrupt_transcript(&transcript, &plan).is_err());
    }

    #[test]
    fn stale_interrupt_plan_with_different_turn_or_branch_is_rejected() {
        for (label, turn_id, branch_id) in [
            ("cross-turn-stale-interrupt", Some(999), None),
            (
                "cross-branch-stale-interrupt",
                Some(82),
                Some("different-branch"),
            ),
        ] {
            stale_interrupt_plan_with_different_identity_is_rejected(label, turn_id, branch_id);
        }
    }

    #[test]
    fn record_interrupt_transcript_fails_closed_when_branch_projection_cannot_resolve() {
        let (_, transcript) = test_transcript("unresolvable-branch-interrupt", Vec::new());
        {
            let mut recorder = transcript.lock().expect("lock transcript");
            recorder
                .record_turn_started(turn_started(71))
                .expect("start root turn");
            recorder.set_current_context_branch_id(Some("missing-branch".into()));
        }

        let before = serde_json::to_value(records(&transcript)).expect("serialize transcript");
        let stale_plan = InterruptRequest {
            parent_tool_calls: vec![("call-missing".into(), "shell__exec".into())],
            active_runs: Vec::new(),
            turn_id: Some(71),
            transcript_revision: 0,
            branch_id: Some("missing-branch".into()),
        };
        transcript
            .lock()
            .expect("lock transcript")
            .record_user_message("changed after planning")
            .expect("change transcript after planning");

        assert!(record_interrupt_transcript(&transcript, &stale_plan).is_err());

        let after = serde_json::to_value(records(&transcript)).expect("serialize transcript");
        assert_ne!(after, before);
        assert!(matches!(
            records(&transcript).last().map(|record| &record.event),
            Some(TranscriptEvent::UserMessage { .. })
        ));
    }

    #[test]
    fn history_details_scroll_without_moving_the_session_cursor() {
        let mut runtime = runtime();
        let records = [TranscriptRecord {
            session_id: "session".into(),
            sequence: 1,
            timestamp_ms: 0,
            context_branch_id: None,
            event: TranscriptEvent::ReasoningMessage {
                content: "reasoning detail\n".repeat(40),
                duration_ms: Some(120),
            },
        }];
        runtime.apply_session_transport_event(SessionTransportEvent::SessionHistoryLoaded {
            entries: crate::projection::project_session_history_tree(&records),
        });
        let press = |runtime: &mut TuiRuntime, code| {
            let action = map_key_event(runtime.state(), KeyEvent::new(code, KeyModifiers::NONE));
            assert_eq!(runtime.handle_input_action(action).unwrap(), None);
        };
        press(&mut runtime, KeyCode::Enter);
        let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
        terminal
            .draw(|frame| crate::tui::render::render(frame, runtime.state_mut()))
            .unwrap();
        let text = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(text.contains("120 ms"));
        assert!(text.contains("reasoning detail"));
        press(&mut runtime, KeyCode::Down);
        assert_eq!(runtime.state().dialog().unwrap().detail_scroll, 1);
        press(&mut runtime, KeyCode::Esc);
        assert!(!runtime.state().dialog().unwrap().detail_focused);
        press(&mut runtime, KeyCode::Right);
        assert!(runtime.state().dialog().unwrap().detail_focused);
    }

    #[test]
    fn history_tree_selection_restores_user_content_and_targets_the_parent() {
        let sessions = tempfile::tempdir().unwrap();
        let mut recorder = TranscriptRecorder::create(sessions.path()).unwrap();
        recorder.record_user_message("first").unwrap();
        recorder.record_assistant_message("first answer").unwrap();
        let mut original = TuiState::default();
        original.set_input("second");
        original.add_composer_attachment(UserAttachment::from_bytes(
            "a.png",
            "image/png",
            b"image",
        ));
        original.add_composer_skill("review".into());
        let mut content = original.composer_content();
        content
            .skill_material
            .push(crate::user_content::UserSkillMaterial {
                name: "review".into(),
                content: Some("recorded instructions".into()),
            });
        recorder
            .record_user_message_content(content.clone())
            .unwrap();
        let transcript = Arc::new(StdMutex::new(recorder));
        let mut runtime = runtime();
        runtime.state_mut().session_id = Some(initial_session_metadata(&transcript).unwrap().0);
        runtime.state_mut().set_input("unsent");
        runtime
            .state_mut()
            .add_composer_attachment(UserAttachment::from_bytes(
                "b.md",
                "text/markdown",
                b"notes",
            ));
        runtime.state_mut().add_composer_skill("inspect".into());
        let draft = runtime.state().composer_content();
        let mut agent = test_agent();
        let (tx, mut rx) = crate::session::runner::SessionTransportEventSender::channel();
        let mut dispatch = |command| {
            crate::session::SessionCoordinator::dispatch_idle_command(
                command,
                &mut agent,
                &transcript,
                &tx,
                None,
                &crate::session::child_view::ChildLiveText::default(),
            )
            .unwrap();
            rx.try_recv().unwrap()
        };

        runtime.apply_session_transport_event(dispatch(RuntimeCommand::ShowHistoryTree));
        let dialog = runtime.state().dialog().unwrap();
        assert_eq!(dialog.kind, DialogKind::HistoryTree);
        assert_eq!(dialog.selected_item().unwrap().id, "entry-3");
        let command = runtime.handle_dialog_accept().unwrap().unwrap();
        assert_eq!(
            command,
            RuntimeCommand::SelectHistoryEntry {
                entry_id: "entry-3".into()
            }
        );
        assert_eq!(runtime.state().composer_content(), draft);
        runtime.apply_session_transport_event(SessionTransportEvent::Error(ErrorEvent::new(
            "navigation failed",
        )));
        assert_eq!(runtime.state().composer_content(), draft);

        runtime.apply_session_transport_event(dispatch(RuntimeCommand::ShowHistoryTree));
        let command = runtime.handle_dialog_accept().unwrap().unwrap();
        let resumed = dispatch(command);
        assert!(
            matches!(&resumed, SessionTransportEvent::SessionResumed { runtime_context, .. } if runtime_context.leaf_sequence == 2)
        );
        runtime.apply_session_transport_event(resumed);
        assert_eq!(runtime.state().composer_content(), content);
        runtime.handle_input_action(InputAction::Undo).unwrap();
        assert_eq!(runtime.state().composer_content(), draft);

        runtime.apply_session_transport_event(dispatch(RuntimeCommand::ShowHistoryTree));
        assert_eq!(
            runtime
                .state()
                .dialog()
                .unwrap()
                .selected_item()
                .unwrap()
                .id,
            "entry-2"
        );
        let command = runtime.handle_dialog_accept().unwrap().unwrap();
        assert_eq!(
            command,
            RuntimeCommand::SelectHistoryEntry {
                entry_id: "entry-2".into()
            }
        );
        runtime.apply_session_transport_event(dispatch(command));
        assert_eq!(runtime.state().composer_content(), draft);
    }

    #[test]
    fn display_command_opens_picker_and_persists_selected_mode() {
        let mut runtime = runtime();
        runtime.state_mut().set_input("/display");

        assert_eq!(
            runtime
                .handle_input_action(InputAction::Submit)
                .expect("display picker opens"),
            None
        );
        assert!(matches!(
            runtime.state().dialog(),
            Some(dialog)
                if dialog.kind == DialogKind::DisplayPicker
                    && dialog.selected_item().map(|item| item.id.as_str()) == Some("full")
        ));

        runtime
            .handle_input_action(InputAction::DialogPrev)
            .expect("select standard");
        runtime
            .handle_input_action(InputAction::DialogAccept)
            .expect("accept display");

        assert_eq!(runtime.state().display_mode, DisplayMode::Standard);
        assert_eq!(
            runtime.state().thoughts_display,
            ThoughtsDisplayMode::Scroll
        );
        assert_eq!(runtime.state().tools_display, ToolsDisplayMode::Detailed);
        assert!(!runtime.state().dialog_is_open());
        assert_eq!(
            TuiPreferences::load_from_dir(&runtime.preferences_dir).display,
            DisplayMode::Standard
        );
    }

    #[test]
    fn fast_picker_off_disables_fast_mode() {
        let mut runtime = runtime();
        runtime.state_mut().set_fast_mode_tier(Some("fast".into()));
        runtime.state_mut().set_input("/fast");
        runtime
            .handle_input_action(InputAction::Submit)
            .expect("fast picker opens");
        runtime
            .handle_input_action(InputAction::DialogPrev)
            .expect("select off");
        assert_eq!(
            runtime
                .handle_input_action(InputAction::DialogAccept)
                .expect("accept off"),
            Some(crate::session::SessionCommand::SetFastMode(None))
        );
    }

    #[test]
    fn fast_command_opens_picker_and_dispatches_selected_tier() {
        let mut runtime = runtime_with_config(
            r#"config_version = 1
[providers.primary]
auth.type = "none"
base_url = "https://primary.example/v1"
model = "gpt-5.5"
protocol = "responses"
[providers.primary.capabilities]
service_tier = true
"#,
        );
        runtime.state_mut().set_input("/fast");

        assert_eq!(
            runtime
                .handle_input_action(InputAction::Submit)
                .expect("fast picker opens"),
            None
        );
        assert!(matches!(
            runtime.state().dialog(),
            Some(dialog)
                if dialog.kind == DialogKind::FastPicker
                    && dialog
                        .items
                        .iter()
                        .map(|item| item.id.as_str())
                        .eq(["off", "fast"])
                    && dialog.selected_item().map(|item| item.id.as_str()) == Some("off")
        ));

        runtime
            .handle_input_action(InputAction::DialogNext)
            .expect("select fast");
        assert!(matches!(
            runtime
                .handle_input_action(InputAction::DialogAccept)
                .expect("accept fast tier"),
            Some(crate::session::SessionCommand::SetFastMode(Some(
                crate::fast_mode::FastModeTier::Fast
            )))
        ));
        assert!(!runtime.state().dialog_is_open());
    }

    #[test]
    fn display_numeric_alias_persists_and_loads_for_a_new_runtime() {
        let mut runtime = runtime();
        runtime.state_mut().set_input("/display 1");
        runtime
            .handle_input_action(InputAction::Submit)
            .expect("numeric thoughts command succeeds");
        assert_eq!(runtime.state().display_mode, DisplayMode::Compact);

        let loaded = TuiPreferences::load_from_dir(&runtime.preferences_dir);
        let (_tx, rx) = mpsc::unbounded_channel();
        let mut state = TuiState::new("gpt-5.5", "GPT-5.5", "default");
        state.set_display_mode(loaded.display);
        let restarted = TuiRuntime::new(
            crate::session::SessionManager::default(),
            state,
            rx,
            Vec::new(),
            Vec::new(),
            std::env::temp_dir(),
            runtime.preferences_dir.clone(),
        );

        assert_eq!(restarted.state().display_mode, DisplayMode::Compact);
    }

    fn test_agent() -> Agent {
        Agent::new("gpt-test", 4, 4)
    }

    #[test]
    fn interrupt_rehydrates_agent_from_transcript() {
        let base_dir = std::env::temp_dir().join(format!(
            "letcode-tui-runtime-interrupt-rehydrate-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("time ok")
                .as_nanos()
        ));
        let recorder = TranscriptRecorder::create(&base_dir).expect("create recorder");
        let transcript = Arc::new(StdMutex::new(recorder));

        {
            let mut recorder = transcript.lock().expect("lock recorder");
            recorder
                .record_user_message("unfinished")
                .expect("record user message");
            recorder
                .record_turn_interrupted(Some(1))
                .expect("record turn interrupted");
        }

        let mut agent = test_agent();
        agent
            .restore_session_history(vec![HistoryItem::user("stale dangling")], 0)
            .expect("seed stale history");

        rehydrate_agent_from_transcript(&mut agent, &transcript).expect("rehydrate agent");

        assert!(matches!(
            &agent.history_for_test()[..],
            [HistoryItem::UserMessage { content }, HistoryItem::AssistantTurn { parts, .. }]
                if content.text == "unfinished"
                    && crate::protocol_frames::assistant_parts_text(parts).as_deref() == Some("")
        ));
    }

    #[test]
    fn resumed_session_usage_uses_target_agent_and_drops_response_accounting() {
        let mut old_agent = test_agent();
        old_agent
            .restore_session_history(vec![HistoryItem::user("old session ".repeat(2_000))], 99)
            .expect("restore old session");
        let old_usage = old_agent.session_token_usage().expect("old usage");

        let mut target_agent = test_agent();
        target_agent.set_model("target-model");
        target_agent
            .restore_session_history(vec![HistoryItem::user("target session")], 2)
            .expect("restore target session");
        let target_snapshot = target_agent.runtime_snapshot_for_test().clone();
        let prepared_usage =
            restored_session_token_usage(&old_agent, target_agent.model(), &target_snapshot)
                .expect("prepare target usage");

        old_agent
            .restore_new_session_runtime_snapshot(target_snapshot.clone(), 2)
            .expect("install target session");
        old_agent.set_model("target-model");
        let resumed_usage =
            restored_session_token_usage(&old_agent, old_agent.model(), &target_snapshot)
                .expect("resumed usage");

        assert_eq!(
            old_agent.runtime_snapshot_for_test().current_turn_id,
            Some(2)
        );
        assert!(prepared_usage.used_tokens < old_usage.used_tokens);
        assert_eq!(resumed_usage, prepared_usage);
        assert_eq!(resumed_usage.output_tokens, 0);
        assert_eq!(resumed_usage.cached_tokens, 0);
        assert_eq!(resumed_usage.cache_report, None);
        assert!(
            resumed_usage
                .prompt_composition
                .iter()
                .any(|entry| entry.category == "system" && entry.estimated_tokens > 0)
        );
        assert!(
            resumed_usage
                .prompt_composition
                .iter()
                .any(|entry| entry.category == "messages" && entry.estimated_tokens > 0)
        );
    }

    #[test]
    fn failed_candidate_usage_preserves_agent() {
        let mut agent = test_agent();
        agent
            .restore_session_history(vec![HistoryItem::user("old session")], 7)
            .expect("restore old session");
        let model = agent.model().to_string();
        let history = agent.history_for_test().to_vec();
        let runtime_snapshot = agent.runtime_snapshot_for_test().clone();
        let invalid_metadata = crate::request_builder::ModelRequestMetadata {
            effective_input_limit_tokens: Some(0),
            ..Default::default()
        };
        agent.set_model_catalog(std::collections::HashMap::from([(
            String::from("invalid-model"),
            invalid_metadata,
        )]));
        let target_snapshot = test_agent().runtime_snapshot_for_test().clone();

        assert!(restored_session_token_usage(&agent, "invalid-model", &target_snapshot).is_err());

        assert_eq!(agent.model(), model);
        assert_eq!(agent.history_for_test(), history.as_slice());
        assert_eq!(agent.runtime_snapshot_for_test(), &runtime_snapshot);
    }

    #[test]
    fn slash_subagent_interrupt_terminalizes_parent_runtime_from_parent_view() {
        let (tx, rx) = mpsc::unbounded_channel();
        let mut runtime = TuiRuntime::new(
            crate::session::SessionManager::default(),
            TuiState::default(),
            rx,
            vec![AvailableModel::new("gpt-5.5", "GPT-5.5")],
            Vec::new(),
            std::env::temp_dir(),
            std::env::temp_dir(),
        );
        runtime.session_turn_active = true;
        runtime.state_mut().phase = AppPhase::Running;

        tx.send(SessionTransportEvent::TurnFinished {
            outcome: TurnOutcome::Interrupted,
        })
        .expect("send turn boundary");
        runtime.try_drain_session_events();

        assert!(!runtime.session_turn_active);
        assert_eq!(runtime.state().phase, AppPhase::Completed);
    }

    #[test]
    fn slash_subagent_interrupt_terminalizes_parent_runtime_from_child_view() {
        let (tx, rx) = mpsc::unbounded_channel();
        let mut runtime = TuiRuntime::new(
            crate::session::SessionManager::default(),
            TuiState::default(),
            rx,
            vec![AvailableModel::new("gpt-5.5", "GPT-5.5")],
            Vec::new(),
            std::env::temp_dir(),
            std::env::temp_dir(),
        );
        runtime.session_turn_active = true;
        runtime.state_mut().phase = AppPhase::Running;
        runtime.state_mut().replace_child_timeline_from_records(
            &[],
            "parent-session",
            "child-session",
            "explorer",
            0,
            1,
            1,
        );

        tx.send(SessionTransportEvent::TurnFinished {
            outcome: TurnOutcome::Interrupted,
        })
        .expect("send turn boundary");
        runtime.try_drain_session_events();

        assert!(!runtime.session_turn_active);
        assert_eq!(runtime.state().phase, AppPhase::Completed);
        assert!(runtime.state().toast().is_none());
    }

    #[test]
    fn parent_interrupt_while_viewing_child_closes_child_active_tools() {
        let (tx, rx) = mpsc::unbounded_channel();
        let mut runtime = TuiRuntime::new(
            crate::session::SessionManager::default(),
            TuiState::default(),
            rx,
            vec![AvailableModel::new("gpt-5.5", "GPT-5.5")],
            Vec::new(),
            std::env::temp_dir(),
            std::env::temp_dir(),
        );
        runtime.session_turn_active = true;
        runtime.state_mut().phase = AppPhase::Running;
        runtime.state_mut().replace_child_timeline_from_records(
            &[],
            "parent-session",
            "child-session",
            "explorer",
            0,
            1,
            1,
        );
        runtime.state_mut().apply_child_session_event(
            "child-session",
            SessionEvent::ToolPending(crate::tui::events::ToolPendingEvent::new(
                "child-call",
                "fs__write",
            )),
        );

        tx.send(SessionTransportEvent::TurnFinished {
            outcome: TurnOutcome::Interrupted,
        })
        .expect("send turn boundary");
        tx.send(SessionTransportEvent::ChildSessionEvent {
            child_session_id: "child-session".into(),
            agent_name: Some("explorer".into()),
            parent_tool_call_id: None,
            event: SessionEvent::Interrupted,
        })
        .expect("send the child terminal event");
        runtime.try_drain_session_events();

        assert!(!runtime.session_turn_active);
        assert!(matches!(
            runtime.state().active_timeline().items().iter().find_map(|item| match item {
                crate::tui::TimelineItem::Tool(tool) => Some(tool),
                _ => None,
            }),
            Some(tool) if tool.status == crate::tui::timeline::ToolExecutionStatus::Cancelled
        ));
    }

    #[test]
    fn recorder_current_branch_updates_on_resume_checkout_and_new_session() {
        let sessions_dir = std::env::temp_dir().join(format!(
            "letcode-branch-sync-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("time ok")
                .as_nanos()
        ));
        std::fs::create_dir_all(&sessions_dir).expect("create sessions dir");
        let mut recorder = TranscriptRecorder::create(&sessions_dir).expect("create recorder");
        recorder
            .record_session_started("gpt-test")
            .expect("session started");
        recorder.record_user_message("root").expect("root message");
        recorder
            .record_context_branch_created(
                "feature",
                crate::event_store::ROOT_CONTEXT_BRANCH_ID,
                2,
                None,
            )
            .expect("branch created");
        recorder.set_current_context_branch_id(Some("feature".into()));
        recorder
            .record_assistant_message("branch reply")
            .expect("branch message");
        recorder
            .record_context_checkout("feature", 4)
            .expect("checkout metadata");
        let session_id = recorder.session_id().to_string();
        let path = recorder.path().to_path_buf();

        let records = read_records(&path).expect("read records");
        drop(recorder);
        let snapshot =
            crate::projection::project_session_restore_snapshot(session_id.clone(), records)
                .expect("snapshot");
        let mut reopened =
            TranscriptRecorder::open_existing(&sessions_dir, &session_id).expect("reopen recorder");
        sync_recorder_branch(&mut reopened, &snapshot.branch_id);
        assert_eq!(reopened.current_context_branch_id(), Some("feature"));

        sync_recorder_branch(&mut reopened, crate::event_store::ROOT_CONTEXT_BRANCH_ID);
        assert_eq!(reopened.current_context_branch_id(), None);

        let mut fresh = TranscriptRecorder::create(&sessions_dir).expect("fresh recorder");
        fresh.set_current_context_branch_id(Some("temp".into()));
        fresh.set_current_context_branch_id(None);
        assert_eq!(fresh.current_context_branch_id(), None);
    }

    #[test]
    fn tick_does_not_clobber_live_child_stream_with_disk_records() {
        let sessions_dir = std::env::temp_dir().join(format!(
            "letcode-tui-child-live-refresh-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("time ok")
                .as_nanos()
        ));
        let mut parent = TranscriptRecorder::create(&sessions_dir).expect("create parent");
        let child_dir = crate::event_store::child_sessions_dir(&sessions_dir);
        let mut child = TranscriptRecorder::create(&child_dir).expect("create child");
        let parent_session_id = parent.session_id().to_string();
        let child_session_id = child.session_id().to_string();

        child
            .record_session_started("gpt-child")
            .expect("record child start");
        parent
            .record_subagent_result(
                "run-1",
                &parent_session_id,
                "turn-1",
                &child_session_id,
                "explorer",
                "running",
                "inspecting",
            )
            .expect("record child result");

        let (_tx, rx) = mpsc::unbounded_channel();
        let mut runtime = TuiRuntime::new(
            crate::session::SessionManager::default(),
            TuiState::default(),
            rx,
            vec![AvailableModel::new("gpt-5.5", "GPT-5.5")],
            Vec::new(),
            sessions_dir.clone(),
            std::env::temp_dir(),
        );
        runtime.state_mut().replace_child_timeline_from_records(
            &[TranscriptRecord {
                session_id: child_session_id.clone(),
                sequence: 1,
                timestamp_ms: 0,
                context_branch_id: None,
                event: TranscriptEvent::SessionStarted {
                    model: "gpt-child".into(),
                },
            }],
            parent_session_id,
            child_session_id.clone(),
            "explorer",
            0,
            1,
            1,
        );
        runtime.apply_session_transport_event(SessionTransportEvent::ChildSessionEvent {
            child_session_id: child_session_id.clone(),
            agent_name: None,
            parent_tool_call_id: None,
            event: SessionEvent::AssistantDelta(crate::tui::events::AssistantDeltaEvent::new(
                "partial stream",
            )),
        });

        child
            .record_tool_call_started("call-1", "shell__exec", serde_json::json!({}))
            .expect("record child tool start");

        runtime
            .handle_input_action(InputAction::Tick)
            .expect("tick succeeds");

        let metadata = runtime
            .state()
            .child_view_metadata()
            .expect("child metadata");
        assert_eq!(metadata.record_count, 1);
        assert!(matches!(
            runtime.state().active_timeline().items().last(),
            Some(crate::tui::TimelineItem::Assistant(message)) if message.text == "partial stream"
        ));
    }

    #[test]
    fn remove_current_empty_session_deletes_session_started_only_transcript() {
        let sessions_dir = std::env::temp_dir().join(format!(
            "letcode-tui-remove-current-empty-session-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system clock before unix epoch")
                .as_nanos()
        ));
        let mut recorder = TranscriptRecorder::create(&sessions_dir).expect("create recorder");
        recorder
            .record_session_started("gpt-test")
            .expect("record session started");
        let path = recorder.path().to_path_buf();
        let recorder = Arc::new(StdMutex::new(recorder));

        assert!(remove_current_empty_session(&recorder).expect("remove empty session"));
        assert!(!path.exists());
    }

    #[test]
    fn config_editor_edits_array_items() {
        let (mut runtime, path) = runtime_with_config_path(
            "config_version = 1\nactive_provider = \"alpha\"\n\n[providers.alpha]\nprotocol = \"responses\"\nmodel = \"m\"\n\n[providers.alpha.auth]\ntype = \"bearer\"\ncredential = \"k\"\n\n[providers.alpha.endpoints]\nbase_url = \"https://a.invalid/v1\"\n\n[providers.alpha.models.m]\n\n[mcp.demo]\ntype = \"local\"\ncommand = [\"echo\", \"hi\"]\n",
        );
        runtime.state_mut().set_input("/config");
        runtime
            .handle_input_action(InputAction::Submit)
            .expect("config command is accepted");
        search_config(&mut runtime, "command");

        let index = runtime
            .state()
            .dialog()
            .expect("config dialog")
            .items
            .iter()
            .position(|item| item.label == "command")
            .expect("command field");
        runtime
            .state_mut()
            .dialog_mut()
            .expect("config dialog")
            .selected = index;

        runtime
            .handle_input_action(InputAction::DialogAccept)
            .expect("expand the array");
        let dialog = runtime.state().dialog().expect("config dialog");
        assert!(matches!(
            dialog.config_fields.get(dialog.config_expanded.expect("expanded field")),
            Some(ConfigFieldRef::List(path)) if path == &["mcp", "demo", "command"]
        ));
        assert_eq!(dialog.config_detail_items.len(), 2);

        runtime
            .handle_input_action(InputAction::ConfigListAppend)
            .expect("append a new element");
        for ch in "bye".chars() {
            runtime
                .handle_input_action(InputAction::ConfigEditInsert(ch))
                .expect("type the element value");
        }
        runtime
            .handle_input_action(InputAction::ConfigEditConfirm)
            .expect("commit the element");

        let written = std::fs::read_to_string(&path).expect("read config");
        assert!(!written.contains("bye"), "unsaved edits stay off disk");

        runtime
            .handle_input_action(InputAction::ConfigSave)
            .expect("save the draft");
        let written = std::fs::read_to_string(&path).expect("read config");
        assert!(written.contains("bye"), "{written}");
        assert_eq!(
            runtime
                .state()
                .dialog()
                .expect("config dialog")
                .config_detail_items
                .len(),
            3
        );

        runtime
            .handle_input_action(InputAction::DialogPrev)
            .expect("select the previous element");
        runtime
            .handle_input_action(InputAction::DialogPrev)
            .expect("select the first element");
        runtime
            .handle_input_action(InputAction::ConfigListRemove)
            .expect("remove the element");
        runtime
            .handle_input_action(InputAction::ConfigSave)
            .expect("save the draft");
        let written = std::fs::read_to_string(&path).expect("read config");
        assert!(!written.contains("echo"), "{written}");
    }

    #[test]
    fn config_editor_adds_a_new_mcp_server() {
        let (mut runtime, path) = runtime_with_config_path(
            "config_version = 1\nactive_provider = \"alpha\"\n\n[providers.alpha]\nprotocol = \"responses\"\nmodel = \"m\"\n\n[providers.alpha.auth]\ntype = \"bearer\"\ncredential = \"k\"\n\n[providers.alpha.endpoints]\nbase_url = \"https://a.invalid/v1\"\n\n[providers.alpha.models.m]\n",
        );
        runtime.state_mut().set_input("/config");
        runtime
            .handle_input_action(InputAction::Submit)
            .expect("config command is accepted");

        let index = runtime
            .state()
            .dialog()
            .expect("config dialog")
            .items
            .iter()
            .position(|item| item.id == "new/mcp")
            .expect("new mcp entry");
        runtime
            .state_mut()
            .dialog_mut()
            .expect("config dialog")
            .selected = index;

        runtime
            .handle_input_action(InputAction::DialogAccept)
            .expect("start naming the server");
        for ch in "demo".chars() {
            runtime
                .handle_input_action(InputAction::ConfigEditInsert(ch))
                .expect("type the name");
        }
        runtime
            .handle_input_action(InputAction::ConfigEditConfirm)
            .expect("commit the name");

        let written = std::fs::read_to_string(&path).expect("read config");
        assert!(
            !written.contains("[mcp.demo]"),
            "unsaved entries stay off disk"
        );

        runtime
            .handle_input_action(InputAction::ConfigSave)
            .expect("save the draft");
        let dialog = runtime.state().dialog().expect("config dialog");
        assert!(
            dialog.config_error.is_some(),
            "a server without a command cannot be saved"
        );
        assert!(
            dialog.config_dirty,
            "the draft stays dirty after a failed save"
        );
        let written = std::fs::read_to_string(&path).expect("read config");
        assert!(!written.contains("[mcp.demo]"), "{written}");
    }

    #[test]
    fn config_editor_picks_an_allowed_model_from_a_choice() {
        let (mut runtime, path) = runtime_with_config_path(
            "config_version = 1\nactive_provider = \"alpha\"\n\n[providers.alpha]\nprotocol = \"responses\"\nmodel = \"m\"\n\n[providers.alpha.auth]\ntype = \"bearer\"\ncredential = \"k\"\n\n[providers.alpha.endpoints]\nbase_url = \"https://a.invalid/v1\"\n\n[providers.alpha.models.m]\n\n[agents.explorer]\nallowed_models = [\"alpha/m\"]\n",
        );
        runtime.state_mut().set_input("/config");
        runtime
            .handle_input_action(InputAction::Submit)
            .expect("config command is accepted");

        enter_config_table(&mut runtime, "agents");
        enter_config_table(&mut runtime, "explorer");
        let index = runtime
            .state()
            .dialog()
            .expect("config dialog")
            .items
            .iter()
            .position(|item| item.label == "allowed_models")
            .expect("allowed_models field");
        runtime
            .state_mut()
            .dialog_mut()
            .expect("config dialog")
            .selected = index;
        runtime
            .handle_input_action(InputAction::DialogAccept)
            .expect("expand the list");
        assert_eq!(
            runtime
                .state()
                .dialog()
                .expect("config dialog")
                .config_detail_items
                .len(),
            1
        );

        runtime
            .handle_input_action(InputAction::ConfigListAppend)
            .expect("append an element");
        let dialog = runtime.state().dialog().expect("config dialog");
        assert_eq!(dialog.config_detail_target, Some(1));
        assert!(
            dialog
                .config_detail_items
                .iter()
                .any(|item| item.label == "alpha/m"),
            "the element editor offers configured routes"
        );

        runtime
            .handle_input_action(InputAction::DialogAccept)
            .expect("pick the model");
        runtime
            .handle_input_action(InputAction::ConfigSave)
            .expect("save the draft");
        let written = std::fs::read_to_string(&path).expect("read config");
        assert!(written.contains("\"alpha/m\""), "{written}");
    }

    #[test]
    fn config_editor_only_reports_saved_after_writing_the_file() {
        let (mut runtime, path) = open_editable_config();
        toggle_config_retry(&mut runtime);
        assert!(runtime.state().dialog().expect("dialog").config_dirty);
        assert_eq!(
            std::fs::read_to_string(&path).expect("read configuration"),
            EDITABLE_CONFIG
        );
        assert!(
            runtime
                .state()
                .toast
                .as_ref()
                .is_none_or(|toast| toast.message != "Configuration saved")
        );
        runtime
            .handle_input_action(InputAction::ConfigSave)
            .expect("save configuration");
        assert!(!runtime.state().dialog().expect("dialog").config_dirty);
        assert!(
            std::fs::read_to_string(&path)
                .expect("read configuration")
                .contains("enabled = true")
        );
        assert_eq!(
            runtime.state().toast.as_ref().expect("saved toast").message,
            "Configuration saved"
        );
        runtime
            .handle_input_action(InputAction::DialogAccept)
            .unwrap();
        assert!(runtime.save_config_draft());
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains("enabled = false")
        );
    }

    #[test]
    fn config_editor_preserves_a_conflicting_draft_until_reopened() {
        let (mut first, path) = open_editable_config();
        let mut second = runtime();
        second.set_config_path(path.clone());
        second.show_config_dialog().unwrap();
        let edit_limit = |document: &mut toml_edit::DocumentMut| {
            document["global"]["max_iterations"] = toml_edit::value(7);
            Ok(())
        };
        second.edit_config_document(edit_limit).unwrap();
        toggle_config_retry(&mut first);
        assert!(first.save_config_draft());
        let written = std::fs::read_to_string(&path).unwrap();

        second.handle_input_action(InputAction::ConfigSave).unwrap();
        assert_eq!(
            second.state().dialog().unwrap().config_error,
            Some(second.state().t("config.save_conflict"))
        );
        second
            .handle_input_action(InputAction::DialogCancel)
            .unwrap();
        second
            .handle_input_action(InputAction::DialogAccept)
            .unwrap();
        let dialog = second.state().dialog().unwrap();
        assert!(dialog.config_dirty);
        assert_eq!(dialog.config_close_selected, None);
        assert_eq!(
            second.config_draft.as_ref().unwrap()["global"]["max_iterations"].as_integer(),
            Some(7)
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), written);

        second
            .handle_input_action(InputAction::DialogCancel)
            .unwrap();
        second.handle_input_action(InputAction::DialogNext).unwrap();
        second
            .handle_input_action(InputAction::DialogAccept)
            .unwrap();
        second.show_config_dialog().unwrap();
        second.edit_config_document(edit_limit).unwrap();
        assert!(second.save_config_draft());
        let saved = crate::configuration::AppConfig::load_from_path(&path).unwrap();
        assert!(saved.global.retry.enabled);
        assert_eq!(saved.global.max_iterations, Some(7));
    }

    #[test]
    fn config_editor_closing_dirty_draft_requires_a_choice() {
        let (mut runtime, path) = open_editable_config();
        toggle_config_retry(&mut runtime);
        runtime
            .handle_input_action(InputAction::DialogCancel)
            .expect("request close");
        assert_eq!(
            runtime
                .state()
                .dialog()
                .expect("close confirmation")
                .config_close_selected,
            Some(0)
        );
        assert_eq!(
            std::fs::read_to_string(&path).expect("read configuration"),
            EDITABLE_CONFIG
        );
        runtime
            .handle_input_action(InputAction::DialogCancel)
            .expect("cancel close");
        assert_eq!(
            runtime
                .state()
                .dialog()
                .expect("dialog")
                .config_close_selected,
            None
        );
        assert!(runtime.state().dialog().expect("dialog").config_dirty);
        runtime
            .handle_input_action(InputAction::DialogCancel)
            .expect("request close");
        runtime
            .handle_input_action(InputAction::DialogNext)
            .expect("choose discard");
        runtime
            .handle_input_action(InputAction::DialogAccept)
            .expect("discard and close");
        assert!(runtime.state().dialog().is_none());
        assert_eq!(
            std::fs::read_to_string(&path).expect("read configuration"),
            EDITABLE_CONFIG
        );
    }

    #[test]
    fn config_editor_can_save_or_continue_from_close_confirmation() {
        let (mut runtime, path) = open_editable_config();
        toggle_config_retry(&mut runtime);
        runtime
            .handle_input_action(InputAction::DialogCancel)
            .expect("request close");
        runtime
            .handle_input_action(InputAction::DialogNext)
            .expect("choose discard");
        runtime
            .handle_input_action(InputAction::DialogNext)
            .expect("choose continue");
        runtime
            .handle_input_action(InputAction::DialogAccept)
            .expect("continue editing");
        assert!(runtime.state().dialog().expect("dialog").config_dirty);
        assert_eq!(
            runtime
                .state()
                .dialog()
                .expect("dialog")
                .config_close_selected,
            None
        );
        runtime
            .handle_input_action(InputAction::DialogCancel)
            .expect("request close");
        runtime
            .handle_input_action(InputAction::DialogAccept)
            .expect("save and close");
        assert!(runtime.state().dialog().is_none());
        assert!(
            std::fs::read_to_string(&path)
                .expect("read configuration")
                .contains("enabled = true")
        );
    }

    #[test]
    fn config_editor_failed_save_retains_the_draft_and_detailed_error() {
        let (mut runtime, path) = open_editable_config();
        runtime
            .edit_config_document(|document| {
                document["global"]["max_iterations"] = toml_edit::value(0);
                Ok(())
            })
            .expect("edit draft");
        runtime
            .handle_input_action(InputAction::ConfigSave)
            .expect("attempt save");
        let dialog = runtime.state().dialog().expect("dialog");
        assert!(dialog.config_dirty);
        assert!(
            dialog
                .config_error
                .as_deref()
                .expect("validation error")
                .contains("max_iterations")
        );
        assert_eq!(
            std::fs::read_to_string(&path).expect("read configuration"),
            EDITABLE_CONFIG
        );
        runtime
            .handle_input_action(InputAction::DialogCancel)
            .expect("request close");
        runtime
            .handle_input_action(InputAction::DialogAccept)
            .expect("attempt save and close");
        assert!(
            runtime
                .state()
                .dialog()
                .expect("keep dialog on failure")
                .config_dirty
        );
    }

    #[test]
    fn navigation_commands_respect_pending_work() {
        for state in ["running", "pending", "queued"] {
            let mut runtime = runtime();
            match state {
                "running" => runtime.session_turn_active = true,
                "pending" => {
                    let (reply_tx, _reply_rx) = oneshot::channel();
                    runtime.apply_session_transport_event(
                        SessionTransportEvent::PermissionRequested {
                            event: PermissionRequestEvent::new(
                                "call-1",
                                "shell__exec",
                                "Run command",
                            ),
                            id: runtime.manager.test_permission(reply_tx, false),
                        },
                    );
                }
                "queued" => runtime
                    .queued_prompts
                    .push_back(UserMessageSubmission::from("queued")),
                _ => unreachable!(),
            }
            for input in ["/undo", "/redo", "/tree"] {
                runtime.state_mut().set_input(input);
                assert_eq!(
                    runtime
                        .handle_input_action(InputAction::Submit)
                        .expect("submit"),
                    None,
                    "{state} must block {input}"
                );
                assert_eq!(runtime.state().input_buffer, input);
            }
            let (mut engine, ingress, _egress) = SessionEngine::new();
            for command in [
                RuntimeCommand::Undo,
                RuntimeCommand::Redo,
                RuntimeCommand::ShowHistoryTree,
                RuntimeCommand::SelectHistoryEntry {
                    entry_id: "entry-1".into(),
                },
                RuntimeCommand::NavigateHistory {
                    target_entry_id: "entry-1".into(),
                },
            ] {
                command_dispatch::dispatch_command(&mut runtime, command, &ingress, true);
                assert!(matches!(
                    engine.try_recv_control(),
                    Err(mpsc::error::TryRecvError::Empty)
                ));
            }
        }
    }

    #[test]
    fn expert_allowlist_change_during_a_turn_shows_in_the_panel() {
        let mut runtime = runtime_with_experts(vec![AvailableExpert {
            agent_name: "explorer".into(),
            route_id: "gpt-5.5".into(),
            allowed_models: vec!["gpt-5.5".into()],
        }]);
        runtime
            .available_models
            .push(AvailableModel::new("p/other", "Other"));
        runtime.session_turn_active = true;
        runtime.state_mut().set_input("/agents");
        runtime
            .handle_input_action(InputAction::Submit)
            .expect("agents picker opens");
        runtime
            .handle_input_action(InputAction::DialogAccept)
            .expect("expert picker opens");
        runtime
            .handle_input_action(InputAction::DialogNext)
            .expect("moves to the second model");
        runtime
            .handle_input_action(InputAction::DialogToggle)
            .expect("toggles the second model");
        let command = runtime
            .handle_input_action(InputAction::DialogAccept)
            .expect("confirming produces a command")
            .expect("command");
        let (mut engine, ingress, published) = SessionEngine::new_published("parent");
        published.send(SessionTransportEvent::TurnStarted).unwrap();
        let mut events = ingress.handle().subscribe().unwrap().events;
        command_dispatch::dispatch_command(&mut runtime, command, &ingress, true);
        runtime.apply_session_transport_event(events.try_recv().unwrap());
        assert!(matches!(
            engine.try_recv_control(),
            Ok(SessionEngineControl::Command(
                SessionEngineCommand::SetExpertAllowedModels { .. }
            ))
        ));
        assert_eq!(
            runtime
                .state()
                .dialog()
                .and_then(|dialog| dialog.items[0].right_detail.clone()),
            Some("gpt-5.5 · p/other".into())
        );

        runtime
            .handle_input_action(InputAction::DialogAccept)
            .expect("expert picker reopens");
        assert!(matches!(
            runtime.state().dialog(),
            Some(dialog)
                if matches!(dialog.kind, DialogKind::ExpertModelPicker(_))
                    && dialog.items.iter().filter(|item| item.checked).count() == 2
        ));
        runtime
            .handle_input_action(InputAction::DialogCancel)
            .expect("returns to the agents picker");
    }

    #[tokio::test]
    async fn running_turn_projects_session_setting_until_backend_confirmation() {
        let mut runtime = runtime();
        runtime.session_turn_active = true;
        runtime.state_mut().phase = AppPhase::Running;
        runtime.state_mut().set_input("/permission safe");

        let command = runtime
            .handle_input_action(InputAction::Submit)
            .expect("permission setting is accepted")
            .expect("permission setting is dispatched");
        assert_eq!(
            command,
            RuntimeCommand::SetPermissionMode(crate::permission::PermissionMode::Safe)
        );

        let (mut engine, ingress, published) = SessionEngine::new_published("parent");
        published.send(SessionTransportEvent::TurnStarted).unwrap();
        let mut events = ingress.handle().subscribe().unwrap().events;
        command_dispatch::dispatch_command(&mut runtime, command, &ingress, true);
        runtime.apply_session_transport_event(events.try_recv().unwrap());
        assert!(matches!(
            engine.recv_control().await,
            Some(SessionEngineControl::Command(
                SessionEngineCommand::SetPermissionMode(crate::permission::PermissionMode::Safe)
            ))
        ));
        assert_eq!(runtime.state().permission_mode_label, "default");
        assert!(runtime.state().pending_queue.ends_with("/permission safe"));

        runtime.apply_session_transport_event(SessionTransportEvent::PermissionModeChanged {
            mode: "safe".into(),
        });
        runtime.apply_session_transport_event(SessionTransportEvent::QueueChanged(
            SessionQueue::default(),
        ));
        assert_eq!(runtime.state().permission_mode_label, "safe");
        assert!(runtime.state().pending_queue.is_empty());
    }

    #[test]
    fn bounded_session_transport_event_drain_keeps_double_escape_cancel_dispatch_fair() {
        let (session_transport_tx, session_transport_rx) = mpsc::unbounded_channel();
        let mut runtime = TuiRuntime::new(
            crate::session::SessionManager::default(),
            TuiState::default(),
            session_transport_rx,
            vec![AvailableModel::new("m1", "M1")],
            Vec::new(),
            std::env::temp_dir(),
            std::env::temp_dir(),
        );
        runtime.session_turn_active = true;
        runtime.state_mut().phase = AppPhase::Error;
        for index in 0..512 {
            session_transport_tx
                .send(SessionTransportEvent::AssistantDelta(
                    AssistantDeltaEvent::new(format!("flood-{index}")),
                ))
                .expect("queue session transport flood event");
        }

        runtime.try_drain_session_events();
        assert!(
            runtime.session_transport_rx.try_recv().is_ok(),
            "drain stays bounded"
        );

        let (mut engine, ingress, _egress) = SessionEngine::new();
        let escape = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
        assert_eq!(
            runtime
                .handle_input_action(map_key_event(runtime.state(), escape))
                .expect("first escape is accepted"),
            None
        );
        let command = runtime
            .handle_input_action(map_key_event(runtime.state(), escape))
            .expect("second escape is accepted")
            .expect("second escape requests interruption");
        command_dispatch::dispatch_command(&mut runtime, command, &ingress, true);
        assert!(
            matches!(
                engine.try_recv_control(),
                Ok(SessionEngineControl::Interrupt)
            ),
            "interrupt dispatch makes progress after flood"
        );
    }
}

#[test]
fn queued_prompts_are_submitted_once_and_confirmed_in_order() {
    let mut runtime = runtime();
    runtime.apply_session_transport_event(SessionTransportEvent::TurnStarted);
    let mut submitted = Vec::new();
    for text in ["first", "second", "third"] {
        runtime.state_mut().set_input(text);
        let Some(RuntimeCommand::SubmitPrompt(prompt)) = runtime
            .handle_input_action(InputAction::Submit)
            .expect("submit succeeds")
        else {
            panic!("expected immediate submit");
        };
        submitted.push(prompt);
    }
    assert_eq!(runtime.queued_prompts.len(), 3);
    runtime.apply_session_transport_event(SessionTransportEvent::Done);
    assert_eq!(runtime.queued_prompts.len(), 3);
    assert_eq!(
        runtime
            .handle_input_action(InputAction::RemoveLastQueuedPrompt)
            .expect("cancel succeeds"),
        Some(RuntimeCommand::CancelQueuedPrompt(submitted[2].id.clone())),
    );
    runtime.apply_session_transport_event(SessionTransportEvent::PromptCancelled {
        submission_id: submitted[2].id.clone(),
    });
    for prompt in &submitted[..2] {
        runtime.apply_session_transport_event(SessionTransportEvent::QueuedPromptAccepted {
            prompt: prompt.clone(),
        });
        if prompt.id == submitted[1].id {
            assert_eq!(
                runtime
                    .handle_input_action(InputAction::RemoveLastQueuedPrompt)
                    .expect("accepted prompt stays"),
                None
            );
        }
        runtime.apply_session_transport_event(SessionTransportEvent::UserMessage(
            UserMessageEvent::from_submission(prompt.clone()),
        ));
        runtime.apply_session_transport_event(SessionTransportEvent::Done);
    }
    assert!(runtime.queued_prompts.is_empty());
    let messages = runtime
        .state()
        .timeline
        .items()
        .iter()
        .filter_map(|item| match item {
            TimelineItem::User(message) => Some(message.text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(messages, vec!["first", "second"]);
}

#[test]
fn interrupted_turn_preserves_unconsumed_local_prompts() {
    let mut runtime = runtime();
    runtime.apply_session_transport_event(SessionTransportEvent::TurnStarted);
    runtime.state_mut().set_input("next");
    let Some(RuntimeCommand::SubmitPrompt(prompt)) = runtime
        .handle_input_action(InputAction::Submit)
        .expect("queue succeeds")
    else {
        panic!("expected immediate submit");
    };
    runtime.apply_session_transport_event(SessionTransportEvent::TurnFinished {
        outcome: TurnOutcome::Interrupted,
    });
    assert_eq!(runtime.queued_prompts.front(), Some(&prompt));
    assert!(
        runtime
            .state()
            .timeline
            .items()
            .iter()
            .any(|item| matches!(item, TimelineItem::User(message) if message.queued))
    );
    runtime.apply_session_transport_event(SessionTransportEvent::QueuedPromptAccepted {
        prompt: prompt.clone(),
    });
    runtime.apply_session_transport_event(SessionTransportEvent::UserMessage(
        UserMessageEvent::from_submission(prompt),
    ));
    assert!(runtime.queued_prompts.is_empty());
}

#[test]
fn shell_prefix_submits_shell_command_and_history_restores_shell_mode() {
    let mut runtime = runtime();
    for ch in "!echo hi".chars() {
        runtime
            .handle_input_action(InputAction::Insert(ch))
            .expect("type shell command");
    }
    assert!(runtime.state().shell_mode);

    let command = runtime
        .handle_input_action(InputAction::Submit)
        .expect("submit succeeds")
        .expect("shell command");
    assert!(matches!(
        command,
        RuntimeCommand::RunShell { ref command, .. } if command == "echo hi"
    ));
    assert!(!runtime.state().shell_mode);
    assert_eq!(runtime.state().input_buffer, "");

    runtime
        .handle_input_action(InputAction::HistoryPrev)
        .expect("history navigation succeeds");
    assert!(runtime.state().shell_mode);
    assert_eq!(runtime.state().input_buffer, "!echo hi");
}

#[test]
fn empty_shell_submission_exits_shell_mode_without_command() {
    let mut runtime = runtime();
    runtime
        .handle_input_action(InputAction::Insert('!'))
        .expect("enter shell mode");
    assert!(runtime.state().shell_mode);

    assert!(
        runtime
            .handle_input_action(InputAction::Submit)
            .expect("submit succeeds")
            .is_none()
    );
    assert!(!runtime.state().shell_mode);
    assert_eq!(runtime.state().input_buffer, "");
}

#[test]
fn cancel_user_shell_targets_latest_shell_without_interrupting_the_model() {
    let mut runtime = runtime();
    for id in ["shell-1", "shell-2"] {
        runtime.apply_session_transport_event(SessionTransportEvent::UserShellStarted {
            sequence: 1,
            id: id.into(),
            session_id: "s".into(),
            command: "sleep 1".into(),
        });
    }

    let command = runtime
        .handle_input_action(InputAction::CancelUserShell)
        .expect("cancel succeeds")
        .expect("cancel command");
    assert!(matches!(command, RuntimeCommand::CancelShell { ref id } if id == "shell-2"));
    assert!(
        runtime
            .handle_input_action(InputAction::Interrupt)
            .expect("interrupt succeeds")
            .is_none()
    );
}

#[test]
fn user_shell_transport_events_drive_timeline_lifecycle() {
    let mut runtime = runtime();
    runtime.apply_session_transport_event(SessionTransportEvent::UserShellStarted {
        sequence: 1,
        id: "shell-1".into(),
        session_id: "s".into(),
        command: "cargo test".into(),
    });
    runtime.apply_session_transport_event(SessionTransportEvent::UserShellOutput {
        id: "shell-1".into(),
        session_id: "s".into(),
        stream: crate::tool::ToolOutputStream::Stdout,
        chunk: "ok\n".into(),
    });
    assert!(matches!(
        runtime.state().timeline.items().last(),
        Some(TimelineItem::UserShell(shell)) if shell.running() && shell.stdout == "ok\n"
    ));

    runtime.apply_session_transport_event(SessionTransportEvent::SessionResumed {
        session_id: "s".into(),
        source: SessionResumeSource::Current { draft: None },
        branch_id: ROOT_CONTEXT_BRANCH_ID.into(),
        messages: Vec::new(),
        records: vec![TranscriptRecord {
            session_id: "s".into(),
            sequence: 1,
            timestamp_ms: 0,
            context_branch_id: None,
            event: TranscriptEvent::UserShellStarted {
                id: "shell-1".into(),
                command: "cargo test".into(),
            },
        }],
        model_id: None,
        token_usage: None,
        runtime_context: event_context("s", 1),
        expert_models: indexmap::IndexMap::new(),
    });
    assert!(matches!(
        runtime.state().timeline.items(),
        [TimelineItem::UserShell(shell)] if shell.running() && shell.stdout == "ok\n"
    ));
    assert_eq!(
        runtime
            .handle_input_action(InputAction::CancelUserShell)
            .unwrap(),
        Some(RuntimeCommand::CancelShell {
            id: "shell-1".into()
        })
    );

    runtime.apply_session_transport_event(SessionTransportEvent::UserShellFinished {
        id: "shell-1".into(),
        session_id: "s".into(),
        result: Err("cancelled".into()),
    });
    assert!(matches!(
        runtime.state().timeline.items().last(),
        Some(TimelineItem::UserShell(shell)) if !shell.running()
    ));
}

#[test]
fn config_editor_preserves_the_selected_output_limit_and_inherits_cache() {
    let text = r#"config_version = 1
[providers.edge]
base_url = "https://example.invalid/v1"
auth.type = "none"
protocol = "responses"
cache.enabled = true
[providers.edge.models.m]
generation.max_output_tokens = "omit"
[providers.edge.models.m.cache]
"#;
    let (mut runtime, path) = runtime_with_config_path(text);
    runtime.state_mut().set_input("/config");
    runtime.handle_input_action(InputAction::Submit).unwrap();
    for level in ["providers", "edge", "models", "m", "cache"] {
        enter_config_table(&mut runtime, level);
    }
    let dialog = runtime.state().dialog().unwrap();
    assert!(dialog.items.iter().any(|item| item.label == "retention"));
    assert!(dialog.items.iter().any(|item| item.label == "namespace"));
    search_config(
        &mut runtime,
        "providers.edge.models.m.generation.max_output_tokens",
    );
    let selected = runtime.state().dialog().unwrap().selected_item().unwrap();
    assert_eq!(selected.detail.as_deref(), Some("omit"));
    runtime
        .handle_input_action(InputAction::DialogAccept)
        .unwrap();
    let dialog = runtime.state().dialog().unwrap();
    assert_eq!(
        dialog.config_detail_items[dialog.config_detail_selected].id,
        "omit"
    );
    runtime
        .handle_input_action(InputAction::DialogAccept)
        .unwrap();
    assert!(runtime.save_config_draft());
    let saved: toml::Value = toml::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert_eq!(
        saved["providers"]["edge"]["models"]["m"]["generation"]["max_output_tokens"].as_str(),
        Some("omit")
    );
}

#[test]
fn config_editor_extends_the_model_list_without_replacing_existing_settings() {
    let (mut runtime, path) = runtime_with_config_path(
        "config_version = 1\n[providers.edge]\nbase_url = \"https://example.invalid/v1\"\nauth.type = \"none\"\nmodel = \"one\"\n",
    );
    runtime.state_mut().set_input("/config");
    runtime.handle_input_action(InputAction::Submit).unwrap();
    runtime.commit_config_new_entry("providers/edge/models", "two");
    runtime
        .edit_config_document(|doc| {
            crate::configuration::set_config_scalar(
                doc,
                &["providers", "edge", "models", "two", "display"],
                crate::configuration::ConfigScalar::String("Two".into()),
            )
        })
        .unwrap();
    runtime.commit_config_new_entry("providers/edge/models", "two");
    assert!(runtime.state().dialog().unwrap().config_error.is_some());
    assert!(runtime.save_config_draft());
    let config = crate::configuration::AppConfig::load_from_path(&path).unwrap();
    assert_eq!(config.providers["edge"].default_model, "one");
    assert_eq!(config.providers["edge"].model_label("two"), "Two");
}

#[test]
fn model_changed_preserves_context_usage_without_zeroing_and_session_transitions_still_reset() {
    let (_tx, rx) = mpsc::unbounded_channel();
    let mut runtime = TuiRuntime::new(
        crate::session::SessionManager::default(),
        TuiState::new("primary/gpt-6", "GPT-6", "default"),
        rx,
        vec![
            AvailableModel::with_context_window("primary/gpt-6", "GPT-6", Some(200_000)),
            AvailableModel::with_context_window("secondary/gpt-6", "GPT-6", Some(128_000)),
            AvailableModel::with_context_window("custom/unconfigured", "Unconfigured", None),
        ],
        Vec::new(),
        std::env::temp_dir(),
        std::env::temp_dir(),
    );

    let initial_composition = vec![
        crate::agent::PromptCompositionEntry {
            category: "system".into(),
            estimated_tokens: 4_000,
            segments: 1,
        },
        crate::agent::PromptCompositionEntry {
            category: "messages".into(),
            estimated_tokens: 38_000,
            segments: 4,
        },
    ];
    runtime.apply_session_transport_event(SessionTransportEvent::TokenUsage(
        TokenUsageEvent::with_breakdown(45_000, 200_000, 42_000, 3_000, 30_000)
            .with_cache_report(Some(cache_report(Some(30_000))))
            .with_prompt_composition(initial_composition.clone()),
    ));

    // Switching provider/model must not zero footer or sidebar context usage even
    // before the follow-up SessionTokenUsage arrives, while clearing stale cache/output.
    runtime.apply_session_transport_event(SessionTransportEvent::ModelChanged {
        reasoning_effort: None,
        model_id: "secondary/gpt-6".into(),
    });
    for usage in [
        runtime
            .state()
            .model_token_usage
            .as_ref()
            .expect("footer usage"),
        runtime
            .state()
            .sidebar_model_token_usage
            .as_ref()
            .expect("sidebar usage"),
    ] {
        assert_eq!(usage.context_window_tokens, 128_000);
        assert_eq!(usage.input_tokens, 42_000);
        assert_eq!(usage.used_tokens, 42_000);
        assert_eq!(usage.output_tokens, 0);
        assert_eq!(usage.cached_tokens, 0);
        assert!(usage.cache_report.is_none());
        assert_eq!(usage.prompt_composition, initial_composition);
    }

    // Backend SessionTokenUsage replaces both footer and sidebar with the fresh estimate.
    let refreshed_composition = vec![
        crate::agent::PromptCompositionEntry {
            category: "system".into(),
            estimated_tokens: 3_500,
            segments: 1,
        },
        crate::agent::PromptCompositionEntry {
            category: "messages".into(),
            estimated_tokens: 37_700,
            segments: 4,
        },
    ];
    runtime.apply_session_transport_event(SessionTransportEvent::SessionTokenUsage(
        TokenUsageEvent::with_breakdown(41_200, 128_000, 41_200, 0, 0)
            .with_prompt_composition(refreshed_composition.clone()),
    ));
    for usage in [
        runtime
            .state()
            .model_token_usage
            .as_ref()
            .expect("footer usage"),
        runtime
            .state()
            .sidebar_model_token_usage
            .as_ref()
            .expect("sidebar usage"),
    ] {
        assert_eq!(usage.context_window_tokens, 128_000);
        assert_eq!(usage.used_tokens, 41_200);
        assert_eq!(usage.input_tokens, 41_200);
        assert_eq!(usage.output_tokens, 0);
        assert_eq!(usage.cached_tokens, 0);
        assert!(usage.cache_report.is_none());
        assert_eq!(usage.prompt_composition, refreshed_composition);
    }

    // Switching an active session to a model without an explicit context_window
    // retains usage under the request builder's fallback window instead of dropping it.
    runtime.apply_session_transport_event(SessionTransportEvent::ModelChanged {
        reasoning_effort: None,
        model_id: "custom/unconfigured".into(),
    });
    for usage in [
        runtime
            .state()
            .model_token_usage
            .as_ref()
            .expect("footer usage"),
        runtime
            .state()
            .sidebar_model_token_usage
            .as_ref()
            .expect("sidebar usage"),
    ] {
        assert_eq!(
            usage.context_window_tokens,
            crate::request_builder::DEFAULT_FALLBACK_CONTEXT_WINDOW_TOKENS
        );
        assert_eq!(usage.used_tokens, 41_200);
        assert_eq!(usage.input_tokens, 41_200);
        assert_eq!(usage.output_tokens, 0);
        assert_eq!(usage.cached_tokens, 0);
        assert!(usage.cache_report.is_none());
        assert_eq!(usage.prompt_composition, refreshed_composition);
    }

    // `/new` emits SessionStarted followed by ModelChanged and must still reset to 0.
    runtime.apply_session_transport_event(SessionTransportEvent::SessionStarted {
        session_id: "new-session".into(),
        records: Vec::new(),
        runtime_context: event_context("new-session", 0),
        expert_models: indexmap::IndexMap::new(),
    });
    runtime.apply_session_transport_event(SessionTransportEvent::ModelChanged {
        reasoning_effort: None,
        model_id: "secondary/gpt-6".into(),
    });
    for usage in [
        runtime
            .state()
            .model_token_usage
            .as_ref()
            .expect("footer usage"),
        runtime
            .state()
            .sidebar_model_token_usage
            .as_ref()
            .expect("sidebar usage"),
    ] {
        assert_eq!(usage.context_window_tokens, 128_000);
        assert_eq!(usage.used_tokens, 0);
        assert_eq!(usage.input_tokens, 0);
        assert!(usage.prompt_composition.is_empty());
    }

    // Empty session switching to a model with `context_window: None` stays cleared.
    runtime.apply_session_transport_event(SessionTransportEvent::ModelChanged {
        reasoning_effort: None,
        model_id: "custom/unconfigured".into(),
    });
    assert!(runtime.state().model_token_usage.is_none());
    assert!(runtime.state().sidebar_model_token_usage.is_none());

    // Resuming a session with `token_usage: None` must also not leak prior session usage.
    runtime.apply_session_transport_event(SessionTransportEvent::TokenUsage(
        TokenUsageEvent::with_breakdown(12_000, 128_000, 10_000, 2_000, 5_000),
    ));
    runtime.apply_session_transport_event(SessionTransportEvent::SessionResumed {
        session_id: "resumed-session".into(),
        source: SessionResumeSource::Loaded,
        branch_id: ROOT_CONTEXT_BRANCH_ID.into(),
        messages: Vec::new(),
        records: Vec::new(),
        model_id: Some("primary/gpt-6".into()),
        token_usage: None,
        runtime_context: event_context("resumed-session", 0),
        expert_models: indexmap::IndexMap::new(),
    });
    for usage in [
        runtime
            .state()
            .model_token_usage
            .as_ref()
            .expect("footer usage"),
        runtime
            .state()
            .sidebar_model_token_usage
            .as_ref()
            .expect("sidebar usage"),
    ] {
        assert_eq!(usage.context_window_tokens, 200_000);
        assert_eq!(usage.used_tokens, 0);
        assert_eq!(usage.input_tokens, 0);
        assert!(usage.prompt_composition.is_empty());
    }
}

#[test]
fn terminal_status_follows_turn_outcomes_blocking_precedence_and_session_resets() {
    let mut runtime = runtime();

    assert_eq!(runtime.terminal_status(), TerminalStatus::Idle);

    runtime.apply_session_transport_event(SessionTransportEvent::Error(ErrorEvent::new(
        "transient notice",
    )));
    assert_eq!(runtime.terminal_status(), TerminalStatus::Idle);

    runtime.apply_session_transport_event(SessionTransportEvent::TurnStarted);
    assert_eq!(runtime.terminal_status(), TerminalStatus::Working);
    runtime.state_mut().phase = AppPhase::Quitting;
    runtime.state_mut().quit_requested = true;
    assert_eq!(runtime.terminal_status(), TerminalStatus::Working);
    runtime.state_mut().phase = AppPhase::Running;
    runtime.state_mut().quit_requested = false;

    let (perm_tx, _perm_rx) = oneshot::channel();
    runtime.apply_session_transport_event(SessionTransportEvent::PermissionRequested {
        event: PermissionRequestEvent::new("call-1", "shell__exec", "Run command"),
        id: runtime.manager.test_permission(perm_tx, false),
    });
    assert_eq!(runtime.terminal_status(), TerminalStatus::BlockedPermission);
    runtime
        .handle_input_action(InputAction::ApprovePermission)
        .unwrap();
    runtime.apply_session_transport_event(SessionTransportEvent::PermissionResolved(
        PermissionResolutionEvent::approved("call-1"),
    ));
    assert_eq!(runtime.terminal_status(), TerminalStatus::Working);

    let (q_tx, _q_rx) = oneshot::channel();
    runtime.apply_session_transport_event(question_event(&runtime.manager, q_tx, None));
    assert_eq!(runtime.terminal_status(), TerminalStatus::BlockedQuestion);
    let (perm_tx, _perm_rx) = oneshot::channel();
    runtime.apply_session_transport_event(SessionTransportEvent::PermissionRequested {
        event: PermissionRequestEvent::new("call-2", "shell__exec", "Run command"),
        id: runtime.manager.test_permission(perm_tx, false),
    });
    assert_eq!(runtime.terminal_status(), TerminalStatus::BlockedQuestion);
    runtime
        .handle_input_action(InputAction::QuestionCancel)
        .unwrap();
    assert_eq!(runtime.terminal_status(), TerminalStatus::BlockedPermission);
    runtime
        .handle_input_action(InputAction::DenyPermission)
        .unwrap();
    assert_eq!(runtime.terminal_status(), TerminalStatus::Working);

    runtime.apply_session_transport_event(SessionTransportEvent::TurnFinished {
        outcome: TurnOutcome::Interrupted,
    });
    assert_eq!(runtime.state().phase, AppPhase::Completed);
    assert_eq!(runtime.terminal_status(), TerminalStatus::Idle);

    runtime.apply_session_transport_event(SessionTransportEvent::TurnStarted);
    runtime.apply_session_transport_event(SessionTransportEvent::TurnFinished {
        outcome: TurnOutcome::Completed,
    });
    assert_eq!(runtime.terminal_status(), TerminalStatus::Done);
    runtime.state_mut().phase = AppPhase::Quitting;
    runtime.state_mut().quit_requested = true;
    assert_eq!(runtime.terminal_status(), TerminalStatus::Done);

    for outcome in [TurnOutcome::Failed, TurnOutcome::Aborted] {
        runtime.apply_session_transport_event(SessionTransportEvent::TurnStarted);
        runtime.apply_session_transport_event(SessionTransportEvent::TurnFinished { outcome });
        assert_eq!(runtime.terminal_status(), TerminalStatus::Error);
    }

    runtime.apply_session_transport_event(SessionTransportEvent::SessionStarted {
        session_id: "fresh-session".into(),
        records: Vec::new(),
        runtime_context: event_context("fresh-session", 0),
        expert_models: indexmap::IndexMap::new(),
    });
    assert_eq!(runtime.terminal_status(), TerminalStatus::Idle);

    runtime.apply_session_transport_event(SessionTransportEvent::TurnStarted);
    runtime.apply_session_transport_event(SessionTransportEvent::TurnFinished {
        outcome: TurnOutcome::Completed,
    });
    assert_eq!(runtime.terminal_status(), TerminalStatus::Done);

    runtime.apply_session_transport_event(SessionTransportEvent::SessionResumed {
        session_id: "resumed-session".into(),
        source: SessionResumeSource::Loaded,
        branch_id: ROOT_CONTEXT_BRANCH_ID.into(),
        messages: Vec::new(),
        records: Vec::new(),
        model_id: None,
        token_usage: None,
        runtime_context: event_context("resumed-session", 0),
        expert_models: indexmap::IndexMap::new(),
    });
    assert_eq!(runtime.terminal_status(), TerminalStatus::Idle);
}
