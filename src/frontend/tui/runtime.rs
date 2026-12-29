use std::collections::{HashMap, VecDeque};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::Result;
use tokio::sync::mpsc;

use crate::agent::request_builder::ModelReasoningEffort;
use crate::event_store::SessionSummary;
use crate::event_store::archive::ArchiveRunReport;
use crate::frontend::command::{
    CommandIntent, DisplayMode, FakeCommand, PanelMode, ThemeCommand, TranscriptScrollbarMode,
    parse_command,
};
use crate::guidance::skills::SkillCard;
use crate::projection::user_content::{UserAttachment, UserMessageSubmission};
use crate::session::permission::PermissionMode;
use crate::tool::mcp;

#[cfg(test)]
use crate::frontend::command::{ThoughtsDisplayMode, ToolsDisplayMode};

use super::catalog::{mcp_dialog_items, mcp_tool_dialog_items, skill_dialog_items};
use super::help::HelpState;
use super::i18n::Language;
use super::input::{
    InputAction, apply_edit_action, map_key_event, map_mouse_event, map_paste_event,
};
use super::preferences::TuiPreferences;
use super::presentation::provider_display_name;
use super::render;
use super::slash::{SlashCommandEntry, matching_completion_commands};
use super::state::{
    ConfigAction, ConfigFieldRef, ConfigPanel, ConfigTab, ContextDetailTarget, DialogItem,
    DialogKind, DialogState, PendingQuestionState, PermissionChoice, QuestionAdvance,
    SavedComposer, SessionPickerScope, ToastKind, TranscriptClickTarget, TuiState,
};
use super::terminal::{OwnedTerminal, TerminalSession, TerminalStatus};
use super::theme::{Theme, ThemeName};
use super::theme_file::{
    discover_custom_themes, ensure_bundled_themes, load_custom_theme, normalize_theme_id,
};
use crate::session::restore::session_title_from_records;
use crate::session::runner::ModelCatalogUpdatedEvent;
use crate::session::{
    ChildNavigation as SharedChildNavigation, PermissionResponse, SessionEngine,
    SessionEngineIngress, SessionInstanceId, SessionManager, SessionQueue, SessionQueueItem,
    SessionResumeSource, SessionSetting, SessionTransportEvent,
};
use crate::session::{ErrorEvent, SessionCommand, SessionEvent};
use assistant::{
    AssistantDeltaStream, AssistantTypewriter, assistant_delta_event, assistant_delta_parts,
    assistant_stream_end,
};
mod assistant;
use branch_poller::BranchPoller;
mod branch_poller;
mod child;
mod model_catalog;
pub(crate) use model_catalog::{AvailableExpert, AvailableModel};
mod support;
use support::{
    ClipboardPasteChoice, ClipboardPasteContext, TERMINAL_TITLE_TICKS_PER_FRAME,
    choose_clipboard_paste, dropped_file_paths, file_attachment, file_label, format_terminal_title,
    mcp_discovery_description, next_submission_id,
};
mod command_dispatch;
mod config;
mod history_tree_dialog;
mod interaction;
mod model_dialog;
mod output_rate;
mod question;
mod queue;
mod queued_prompt;
#[cfg(test)]
#[path = "../../../tests/internal/frontend/tui/runtime/session_cleanup.rs"]
mod session_cleanup;
mod session_dialog;
mod session_picker;
mod side;
use side::process_terminal_event;
mod usage_stats;
use history_tree_dialog::history_tree_dialog_items;
use interaction::{Interactions, Prompt};
use queued_prompt::QueuedPromptLifecycle;
use session_dialog::session_dialog_items;
#[cfg(test)]
use std::sync::Mutex as StdMutex;

const PAGE_SCROLL_ROWS: usize = 10;
const CONFIG_CUSTOM_CHOICE: &str = "custom";
const SESSION_ENGINE_UNAVAILABLE_MESSAGE: &str = "Session engine is no longer available";
// ~3 seconds at the 33ms TUI frame interval, long enough for deliberate chords.
const CHILD_NAVIGATION_PREFIX_TIMEOUT_TICKS: u8 = 90;
const TUI_FRAME_POLL_INTERVAL: Duration = Duration::from_millis(33);
const MAX_SESSION_EVENTS_PER_FRAME: usize = 256;
const MAX_SESSION_EVENT_TIME_PER_FRAME: Duration = Duration::from_millis(4);
const MAX_INPUT_EVENTS_PER_FRAME: usize = 64;

struct SessionEventBudget {
    started_at: Instant,
    consumed: usize,
    received: usize,
}

impl SessionEventBudget {
    fn new() -> Self {
        Self {
            started_at: Instant::now(),
            consumed: 0,
            received: 0,
        }
    }

    fn can_receive(&self) -> bool {
        self.received < MAX_SESSION_EVENTS_PER_FRAME
            && self.started_at.elapsed() < MAX_SESSION_EVENT_TIME_PER_FRAME
    }

    fn receive(&mut self) {
        self.received = self.received.saturating_add(1);
    }

    fn can_process(&self) -> bool {
        self.consumed < MAX_SESSION_EVENTS_PER_FRAME
            && self.started_at.elapsed() < MAX_SESSION_EVENT_TIME_PER_FRAME
    }

    fn consume(&mut self) {
        self.consumed = self.consumed.saturating_add(1);
    }
}

fn child_navigation_anchor(state: &TuiState) -> Option<String> {
    state
        .child_view_metadata()
        .map(|metadata| metadata.child_session_id)
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum SubmittedCommand {
    LocalOnly,
    Runtime(SessionCommand),
}

enum SessionDeleteOutcome {
    Deleted {
        session_id: String,
        sessions: Result<Vec<SessionSummary>, String>,
    },
    Failed(String),
}

/// Session ids come from transcript file names, so `cancel` is never a real target.
const SESSION_DELETE_CANCEL_ID: &str = "cancel";

#[derive(Debug, Clone)]
struct ComposerDraft {
    submission_id: Option<String>,
    input_buffer: String,
    input_cursor: usize,
    shell_mode: bool,
    tokens: Vec<crate::frontend::tui::state::ComposerToken>,
}

#[derive(Default)]
struct InputHistory {
    prompts: Vec<String>,
    kinds: Vec<crate::frontend::tui::state::ComposerHistoryKind>,
    drafts: Vec<ComposerDraft>,
    selection: Option<usize>,
    draft: Option<ComposerDraft>,
}

impl InputHistory {
    fn record_message(&self, message: &crate::session::UserMessageEvent) -> bool {
        let Some(draft) =
            self.drafts.iter().rev().find(|draft| {
                draft.submission_id.as_deref() == Some(message.submission_id.as_str())
            })
        else {
            return false;
        };
        for token in &draft.tokens {
            token.record_skill_material(&message.content.skill_material);
        }
        true
    }
}

struct PendingSubmission {
    id: String,
    instance: Option<SessionInstanceId>,
    composer: SavedComposer,
}

pub trait RuntimeDrawer {
    fn draw(&mut self, state: &mut TuiState) -> io::Result<()>;
}

#[derive(Debug, Clone)]
struct OutputRateSample {
    child_session_id: Option<String>,
    started_at: Instant,
    streamed_bytes: u64,
    displayed_rate: Option<f64>,
    last_display_at: Option<Instant>,
}

pub struct TuiRuntime {
    state: TuiState,
    side: side::Side,
    session_transport_rx: mpsc::UnboundedReceiver<SessionTransportEvent>,
    manager: SessionManager,
    child_subscription: Option<crate::session::ChildSubscription>,
    interactions: Interactions,
    interrupt_confirmation_pending: bool,
    input_history: InputHistory,
    session_drafts: HashMap<String, (SavedComposer, InputHistory)>,
    displayed_instance: Option<SessionInstanceId>,
    pending_submission: Option<PendingSubmission>,
    active_user_shells: Vec<String>,
    queue: SessionQueue,
    queued_prompts: VecDeque<UserMessageSubmission>,
    queued_prompt_lifecycle: QueuedPromptLifecycle,
    session_turn_active: bool,
    last_turn_outcome: Option<crate::session::TurnOutcome>,
    last_output_rate_graph_sample_at: Option<Instant>,
    session_resume_pending: bool,
    /// Background `/resume` directory scan; polled each frame so the UI never blocks.
    session_list_rx: Option<mpsc::UnboundedReceiver<anyhow::Result<Vec<SessionSummary>>>>,
    /// Background session delete; polled each frame so the UI never blocks.
    session_delete_rx: Option<mpsc::UnboundedReceiver<SessionDeleteOutcome>>,
    /// One-shot background release check. Failures are logged and never interrupt the TUI.
    update_check_rx: Option<mpsc::UnboundedReceiver<anyhow::Result<Option<String>>>>,
    /// One-shot background archive pass started at TUI startup. Its report only
    /// reaches the UI for sessions that exhausted their archive attempts.
    archive_pass_rx: Option<mpsc::UnboundedReceiver<anyhow::Result<ArchiveRunReport>>>,
    usage_stats_rx:
        Option<mpsc::UnboundedReceiver<anyhow::Result<crate::observability::usage::UsageReport>>>,
    current_turn_output_tokens: u64,
    output_rate_samples: Vec<OutputRateSample>,
    available_models: Vec<AvailableModel>,
    effort_before_persistent: HashMap<String, ModelReasoningEffort>,
    available_experts: Vec<AvailableExpert>,
    branch_poller: BranchPoller,
    workspace_key: Option<String>,
    session_summaries: Vec<SessionSummary>,
    preferences_dir: PathBuf,
    assistant_typewriters: Vec<AssistantTypewriter>,
    deferred_session_events: VecDeque<SessionTransportEvent>,
    session_transport_stream_closed: bool,
    session_transport_stream_close_reported: bool,
    session_title: Option<String>,
    spinner_frame: usize,
    theme_preview_original: Option<(String, Option<Theme>)>,
    config_path: Option<PathBuf>,
    config_draft: Option<toml_edit::DocumentMut>,
    config_draft_baseline: Option<crate::configuration::ConfigDocument>,
    chatgpt: super::chatgpt::Flow,
    config_import:
        Option<tokio::task::JoinHandle<Result<Vec<crate::model::provider_models::RemoteModel>>>>,
}

impl TuiRuntime {
    pub fn new(
        manager: SessionManager,
        state: TuiState,
        session_transport_rx: mpsc::UnboundedReceiver<SessionTransportEvent>,
        available_models: Vec<AvailableModel>,
        available_experts: Vec<AvailableExpert>,
        preferences_dir: PathBuf,
    ) -> Self {
        let displayed_instance = state
            .session_id
            .as_deref()
            .and_then(|id| manager.get(id))
            .map(|handle| handle.instance_id());
        Self {
            state,
            side: side::Side::default(),
            session_transport_rx,
            manager,
            child_subscription: None,
            interactions: Interactions::default(),
            interrupt_confirmation_pending: false,
            input_history: InputHistory::default(),
            session_drafts: HashMap::new(),
            displayed_instance,
            pending_submission: None,
            active_user_shells: Vec::new(),
            queue: SessionQueue::default(),
            queued_prompts: VecDeque::new(),
            queued_prompt_lifecycle: QueuedPromptLifecycle::default(),
            session_turn_active: false,
            last_turn_outcome: None,
            last_output_rate_graph_sample_at: None,
            session_resume_pending: false,
            session_list_rx: None,
            session_delete_rx: None,
            update_check_rx: None,
            archive_pass_rx: None,
            usage_stats_rx: None,
            current_turn_output_tokens: 0,
            output_rate_samples: Vec::new(),
            available_models,
            effort_before_persistent: HashMap::new(),
            available_experts,
            branch_poller: BranchPoller::new(),
            workspace_key: None,
            session_summaries: Vec::new(),
            preferences_dir,
            assistant_typewriters: Vec::new(),
            deferred_session_events: VecDeque::new(),
            session_transport_stream_closed: false,
            session_transport_stream_close_reported: false,
            session_title: None,
            spinner_frame: 0,
            theme_preview_original: None,
            config_path: None,
            config_draft: None,
            config_draft_baseline: None,
            config_import: None,
            chatgpt: Default::default(),
        }
    }

    pub fn set_workspace_dir(&mut self, workspace_dir: PathBuf) {
        self.workspace_key = Some(crate::event_store::workspace_root(&workspace_dir));
        self.branch_poller.set_workspace_dir(workspace_dir);
        self.poll_git_branch();
    }

    pub fn set_config_path(&mut self, config_path: PathBuf) {
        self.config_path = Some(config_path);
    }

    fn start_update_check(&mut self) {
        let (tx, rx) = mpsc::unbounded_channel();
        self.update_check_rx = Some(rx);
        std::thread::spawn(move || {
            let result = crate::frontend::updater::available_update()
                .map(|update| update.map(|update| update.latest_version));
            let _ = tx.send(result);
        });
    }

    fn start_session_archive_pass(&mut self, config: crate::configuration::SessionArchiveConfig) {
        let (tx, rx) = mpsc::unbounded_channel();
        self.archive_pass_rx = Some(rx);
        let manager = self.manager.clone();
        std::thread::spawn(move || {
            let _ = tx.send(manager.archive_idle(config));
        });
    }

    pub fn state(&self) -> &TuiState {
        &self.state
    }

    #[cfg(test)]
    pub fn state_mut(&mut self) -> &mut TuiState {
        &mut self.state
    }

    #[cfg(test)]
    pub fn available_models(&self) -> &[AvailableModel] {
        &self.available_models
    }

    fn terminal_title(&self) -> String {
        // 等待用户回答的提示占住 spinner 位并用标记字符替代：提问是 `?`，审批是 `!`。
        let pending_marker = if self.state.pending_question.is_some() {
            Some('?')
        } else if self.state.pending_permission.is_some() {
            Some('!')
        } else {
            None
        };
        let title = format_terminal_title(
            self.session_title.as_deref(),
            (pending_marker.is_none() && self.engine_turn_is_active())
                .then_some(self.spinner_frame / TERMINAL_TITLE_TICKS_PER_FRAME),
        );
        match pending_marker {
            Some(marker) => format!("{marker} {title}"),
            None => title,
        }
    }

    fn update_terminal_title(&self, terminal: &mut OwnedTerminal) -> io::Result<()> {
        terminal.set_title(&self.terminal_title())
    }

    fn terminal_status(&self) -> TerminalStatus {
        if self.state.pending_question.is_some() {
            TerminalStatus::BlockedQuestion
        } else if self.state.pending_permission.is_some() {
            TerminalStatus::BlockedPermission
        } else if self.engine_turn_is_active() {
            TerminalStatus::Working
        } else {
            match self.last_turn_outcome {
                Some(crate::session::TurnOutcome::Completed) => TerminalStatus::Done,
                Some(
                    crate::session::TurnOutcome::Failed | crate::session::TurnOutcome::Aborted,
                ) => TerminalStatus::Error,
                Some(crate::session::TurnOutcome::Interrupted) | None => TerminalStatus::Idle,
            }
        }
    }

    fn show_toast(&mut self, message: impl Into<String>, kind: ToastKind) {
        self.state.show_toast(message, kind);
    }

    #[cfg(test)]
    pub fn submitted_prompts(&self) -> &[String] {
        &self.input_history.prompts
    }
}

// ── 会话事件归约与后台轮询 ─────────────────────
fn enqueue_merged_event(queue: &mut VecDeque<SessionTransportEvent>, event: SessionTransportEvent) {
    if let Some(previous) = queue.back_mut()
        && try_merge_adjacent_transport_events(previous, &event)
    {
        return;
    }
    queue.push_back(event);
}

fn is_transcript_view_projection(event: &SessionTransportEvent) -> bool {
    matches!(
        event,
        SessionTransportEvent::ChildSessionViewed { .. }
            | SessionTransportEvent::ParentSessionViewed { .. }
    )
}

fn try_merge_adjacent_transport_events(
    previous: &mut SessionTransportEvent,
    next: &SessionTransportEvent,
) -> bool {
    if let (
        SessionTransportEvent::AssistantDelta(previous),
        SessionTransportEvent::AssistantDelta(next),
    ) = (&mut *previous, next)
        && previous.message_id == next.message_id
    {
        previous.delta.push_str(&next.delta);
        return true;
    }
    if let (
        SessionTransportEvent::ReasoningDelta(previous),
        SessionTransportEvent::ReasoningDelta(next),
    ) = (&mut *previous, next)
        && previous.item_id == next.item_id
    {
        previous.delta.push_str(&next.delta);
        return true;
    }
    if let (
        SessionTransportEvent::ToolOutputDelta(previous),
        SessionTransportEvent::ToolOutputDelta(next),
    ) = (&mut *previous, next)
        && previous.call_id == next.call_id
        && previous.stream == next.stream
    {
        previous.chunk.push_str(&next.chunk);
        return true;
    }
    if let (
        SessionTransportEvent::ChildSessionEvent {
            child_session_id: previous_child,
            agent_name: previous_agent,
            parent_tool_call_id: previous_parent,
            event: previous_event,
        },
        SessionTransportEvent::ChildSessionEvent {
            child_session_id: next_child,
            agent_name: next_agent,
            parent_tool_call_id: next_parent,
            event: next_event,
        },
    ) = (&mut *previous, next)
        && previous_child == next_child
        && previous_agent == next_agent
        && previous_parent == next_parent
        && try_merge_adjacent_session_events(previous_event, next_event)
    {
        return true;
    }
    false
}

fn try_merge_adjacent_session_events(previous: &mut SessionEvent, next: &SessionEvent) -> bool {
    if let (SessionEvent::AssistantDelta(previous), SessionEvent::AssistantDelta(next)) =
        (&mut *previous, next)
        && previous.message_id == next.message_id
    {
        previous.delta.push_str(&next.delta);
        return true;
    }
    if let (SessionEvent::ReasoningDelta(previous), SessionEvent::ReasoningDelta(next)) =
        (&mut *previous, next)
        && previous.item_id == next.item_id
    {
        previous.delta.push_str(&next.delta);
        return true;
    }
    if let (SessionEvent::ToolOutputDelta(previous), SessionEvent::ToolOutputDelta(next)) =
        (&mut *previous, next)
        && previous.call_id == next.call_id
        && previous.stream == next.stream
    {
        previous.chunk.push_str(&next.chunk);
        return true;
    }
    false
}

impl TuiRuntime {
    pub fn try_drain_session_events(&mut self) {
        // Leave both time and event slots in every frame for terminal input.
        // An unbounded model stream must not delay a confirmed Esc indefinitely.
        let mut budget = SessionEventBudget::new();
        self.advance_assistant_typewriters_with_budget(Instant::now(), &mut budget);
        self.poll_session_list();
        self.poll_session_delete();
        self.poll_usage_stats();
        self.poll_config_import();
        self.chatgpt.poll(&mut self.state);
        self.poll_update_check();
        self.poll_session_archive_pass();
        self.poll_git_branch();

        let mut batch = VecDeque::new();
        let mut stream_closed = false;
        while budget.can_receive() {
            match self.session_transport_rx.try_recv() {
                Ok(event) => {
                    budget.receive();
                    self.observe_output_rate_transport_event(&event, Instant::now());
                    enqueue_merged_event(&mut batch, event);
                }
                Err(mpsc::error::TryRecvError::Empty) => break,
                Err(mpsc::error::TryRecvError::Disconnected) => {
                    stream_closed = true;
                    break;
                }
            }
        }
        while budget.can_process() {
            let Some(event) = batch.pop_front() else {
                break;
            };
            budget.consume();
            self.consume_observed_session_transport_event(event);
        }
        // Preserve events that were received but could not be applied within this
        // frame. They remain ordered after already-deferred work and are handled by
        // the same budget on the next frame.
        while let Some(event) = batch.pop_front() {
            self.enqueue_deferred_session_event(event);
        }
        self.drain_child_events(&mut budget);
        if stream_closed {
            self.child_subscription = None;
            self.session_transport_stream_closed = true;
            self.flush_session_events();
        }
        if self.session_transport_stream_closed
            && !self.session_transport_stream_close_reported
            && self.assistant_typewriters.is_empty()
            && self.deferred_session_events.is_empty()
        {
            self.handle_session_event_stream_closed();
        }
    }

    fn poll_git_branch(&mut self) {
        self.branch_poller.poll(&mut self.state);
    }

    fn poll_update_check(&mut self) {
        let Some(rx) = self.update_check_rx.as_mut() else {
            return;
        };
        match rx.try_recv() {
            Ok(Ok(Some(version))) => {
                self.update_check_rx = None;
                let message = self
                    .state
                    .t_fmt("runtime.update_available", &[("version", version.as_str())]);
                self.state.show_toast(message, ToastKind::Info);
            }
            Ok(Ok(None)) => self.update_check_rx = None,
            Ok(Err(error)) => {
                self.update_check_rx = None;
                tracing::debug!(%error, "background update check failed");
            }
            Err(mpsc::error::TryRecvError::Empty) => {}
            Err(mpsc::error::TryRecvError::Disconnected) => self.update_check_rx = None,
        }
    }

    fn poll_session_archive_pass(&mut self) {
        let Some(rx) = self.archive_pass_rx.as_mut() else {
            return;
        };
        match rx.try_recv() {
            Ok(Ok(report)) => {
                self.archive_pass_rx = None;
                if let Some((first, rest)) = report.anomalies.split_first() {
                    let message = if rest.is_empty() {
                        self.state
                            .t_fmt("runtime.session_archive_anomaly", &[("session", first)])
                    } else {
                        let count = rest.len().to_string();
                        self.state.t_fmt(
                            "runtime.session_archive_anomaly_more",
                            &[("session", first), ("count", &count)],
                        )
                    };
                    self.state.show_toast(message, ToastKind::Error);
                }
            }
            Ok(Err(error)) => {
                self.archive_pass_rx = None;
                tracing::warn!(%error, "session archive pass failed");
            }
            Err(mpsc::error::TryRecvError::Empty) => {}
            Err(mpsc::error::TryRecvError::Disconnected) => self.archive_pass_rx = None,
        }
    }

    fn poll_session_list(&mut self) {
        let Some(rx) = self.session_list_rx.as_mut() else {
            return;
        };
        match rx.try_recv() {
            Ok(Ok(sessions)) => {
                self.session_list_rx = None;
                if sessions.is_empty() {
                    self.push_command_notice(self.state.t("runtime.no_sessions_found"));
                    return;
                }
                let mut dialog = DialogState::new(
                    DialogKind::SessionPicker,
                    self.state.t("ui.sessions_section"),
                    None,
                    Vec::new(),
                );
                let items = self.session_rows(&sessions, dialog.session_scope);
                dialog.replace_items(items);
                self.session_summaries = sessions;
                self.state.open_dialog(dialog);
            }
            Ok(Err(error)) => {
                self.session_list_rx = None;
                self.state.show_toast(
                    self.state.t_fmt(
                        "runtime.failed_list_sessions",
                        &[("error", &error.to_string())],
                    ),
                    ToastKind::Error,
                );
            }
            Err(mpsc::error::TryRecvError::Empty) => {}
            Err(mpsc::error::TryRecvError::Disconnected) => {
                self.session_list_rx = None;
                self.state.show_toast(
                    self.state.t("runtime.session_list_worker_stopped"),
                    ToastKind::Error,
                );
            }
        }
    }

    fn handle_session_event_stream_closed(&mut self) {
        self.session_transport_stream_close_reported = true;
        let terminalize = self.has_cancellable_work() || self.session_resume_pending;
        if !self.state.quit_requested {
            self.clear_interactions();
            self.state.mark_child_sessions_disconnected();
            self.apply_session_transport_event(SessionTransportEvent::Error(ErrorEvent::new(
                self.state.t("runtime.session_stream_closed"),
            )));
            if terminalize {
                self.apply_session_transport_event(SessionTransportEvent::TurnFinished {
                    outcome: crate::session::TurnOutcome::Aborted,
                });
            }
            self.clear_unaccepted_queued_prompt();
        }
    }

    #[cfg(test)]
    fn consume_session_transport_event(&mut self, event: SessionTransportEvent) {
        self.observe_output_rate_transport_event(&event, Instant::now());
        self.consume_observed_session_transport_event(event);
    }

    fn consume_observed_session_transport_event(&mut self, event: SessionTransportEvent) {
        // Paced text bypasses the queue unless a queued event precedes it.
        if let Some((stream, agent_name, delta)) = assistant_delta_parts(&event) {
            if self.deferred_session_events.is_empty() {
                self.push_stream_delta(stream, agent_name, delta);
            } else {
                self.enqueue_deferred_session_event(event);
            }
            return;
        }

        // View projections change which timeline owns subsequent paint work, so
        // commit any paced text before applying the navigation snapshot.
        if is_transcript_view_projection(&event) {
            if self.deferred_session_events.is_empty() {
                self.end_pacing();
                self.apply_session_transport_event(event);
            } else {
                self.enqueue_deferred_session_event(event);
            }
            return;
        }

        if self.has_pending_text() || !self.deferred_session_events.is_empty() {
            self.enqueue_deferred_session_event(event);
        } else {
            self.apply_session_transport_event(event);
        }
    }

    fn enqueue_deferred_session_event(&mut self, event: SessionTransportEvent) {
        enqueue_merged_event(&mut self.deferred_session_events, event);
    }

    #[cfg(test)]
    fn advance_assistant_typewriter_by(&mut self, elapsed: Duration) {
        let now = self
            .assistant_typewriters
            .first()
            .map(|typewriter| typewriter.last_frame_at + elapsed)
            .unwrap_or_else(Instant::now);
        let mut budget = SessionEventBudget {
            started_at: Instant::now(),
            consumed: 0,
            received: 0,
        };
        self.advance_assistant_typewriters_with_budget(now, &mut budget);
    }

    fn advance_assistant_typewriters_with_budget(
        &mut self,
        now: Instant,
        budget: &mut SessionEventBudget,
    ) {
        let view_projection_pending = self
            .deferred_session_events
            .iter()
            .any(is_transcript_view_projection);
        let mut index = 0;
        while index < self.assistant_typewriters.len() {
            if !budget.can_process() {
                break;
            }
            let (stream, agent_name, released) = {
                let typewriter = &mut self.assistant_typewriters[index];
                let released = if view_projection_pending {
                    typewriter.take_pending()
                } else {
                    typewriter.take_frame(now)
                };
                (
                    typewriter.stream.clone(),
                    typewriter.agent_name.clone(),
                    released,
                )
            };
            if !released.is_empty() {
                budget.consume();
                self.apply_session_transport_event(assistant_delta_event(
                    &stream,
                    &agent_name,
                    released,
                ));
            }
            index += 1;
        }
        self.apply_deferred_session_events_with_budget(budget);
    }

    fn typewriter_index(&self, stream: &AssistantDeltaStream) -> Option<usize> {
        self.assistant_typewriters
            .iter()
            .position(|typewriter| &typewriter.stream == stream)
    }

    fn push_stream_delta(
        &mut self,
        stream: AssistantDeltaStream,
        agent_name: Option<String>,
        delta: &str,
    ) {
        let now = Instant::now();
        let index = self.typewriter_index(&stream).unwrap_or_else(|| {
            self.assistant_typewriters
                .push(AssistantTypewriter::new(stream, agent_name, now));
            self.assistant_typewriters.len() - 1
        });
        self.assistant_typewriters[index].push(delta, now);
    }

    fn has_pending_text(&self) -> bool {
        self.assistant_typewriters
            .iter()
            .any(|typewriter| !typewriter.pending_text().is_empty())
    }

    /// Commit what every stream has already produced, without ending its pacing.
    fn commit_pending_text(&mut self) {
        for (stream, agent_name, text) in self.take_pending_text() {
            self.apply_session_transport_event(assistant_delta_event(&stream, &agent_name, text));
        }
    }

    /// Commit the paced text of every stream and stop pacing them.
    fn end_pacing(&mut self) {
        let pending = self.take_pending_text();
        self.assistant_typewriters.clear();
        for (stream, agent_name, text) in pending {
            self.apply_session_transport_event(assistant_delta_event(&stream, &agent_name, text));
        }
    }

    /// Finish everything a closed transport still holds, so the drain is bounded.
    fn flush_session_events(&mut self) {
        self.end_pacing();
        while let Some(event) = self.deferred_session_events.pop_front() {
            self.apply_session_transport_event(event);
        }
    }

    fn take_pending_text(&mut self) -> Vec<(AssistantDeltaStream, Option<String>, String)> {
        self.assistant_typewriters
            .iter_mut()
            .filter_map(|typewriter| {
                let text = typewriter.take_pending();
                (!text.is_empty()).then(|| {
                    (
                        typewriter.stream.clone(),
                        typewriter.agent_name.clone(),
                        text,
                    )
                })
            })
            .collect()
    }

    /// Queued events keep their arrival order and never wait for paced text.
    fn apply_deferred_session_events_with_budget(&mut self, budget: &mut SessionEventBudget) {
        while !self.deferred_session_events.is_empty() && budget.can_process() {
            let event = self
                .deferred_session_events
                .pop_front()
                .expect("deferred queue checked above");
            budget.consume();
            if let Some((stream, agent_name, delta)) = assistant_delta_parts(&event) {
                self.push_stream_delta(stream, agent_name, delta);
                continue;
            }
            self.commit_pending_text();
            self.apply_session_transport_event(event.clone());
            if let Some(stream) = assistant_stream_end(&event) {
                self.end_stream_pacing(&stream);
            }
        }
    }

    fn end_stream_pacing(&mut self, stream: &AssistantDeltaStream) {
        let Some(index) = self.typewriter_index(stream) else {
            return;
        };
        let typewriter = &mut self.assistant_typewriters[index];
        let text = typewriter.take_pending();
        let (stream, agent_name) = (typewriter.stream.clone(), typewriter.agent_name.clone());
        self.assistant_typewriters.remove(index);
        if !text.is_empty() {
            self.apply_session_transport_event(assistant_delta_event(&stream, &agent_name, text));
        }
    }

    fn localized_notice(&self, event: SessionTransportEvent) -> SessionTransportEvent {
        match event {
            SessionTransportEvent::ProcessIssue(issue) => {
                SessionTransportEvent::ProcessIssue(self.state.localized_process_issue(issue))
            }
            SessionTransportEvent::Error(error) => {
                SessionTransportEvent::Error(self.state.localized_error(error))
            }
            SessionTransportEvent::Notice(notice) => {
                SessionTransportEvent::Notice(self.state.localized_notice(notice))
            }
            SessionTransportEvent::McpDiagnostic(notice) => {
                SessionTransportEvent::McpDiagnostic(self.state.localized_notice(notice))
            }
            SessionTransportEvent::ChildSessionEvent {
                child_session_id,
                agent_name,
                parent_tool_call_id,
                event,
            } => SessionTransportEvent::ChildSessionEvent {
                child_session_id,
                agent_name,
                parent_tool_call_id,
                event: match event {
                    SessionEvent::Notice(notice) => {
                        SessionEvent::Notice(self.state.localized_notice(notice))
                    }
                    SessionEvent::ProcessIssue(issue) => {
                        SessionEvent::ProcessIssue(self.state.localized_process_issue(issue))
                    }
                    SessionEvent::Error(error) => {
                        SessionEvent::Error(self.state.localized_error(error))
                    }
                    event => event,
                },
            },
            event => event,
        }
    }

    pub fn apply_session_transport_event(&mut self, event: SessionTransportEvent) {
        let refresh_settings = matches!(
            &event,
            SessionTransportEvent::ModelChanged { .. }
                | SessionTransportEvent::PermissionModeChanged { .. }
                | SessionTransportEvent::ReasoningEffortChanged { .. }
                | SessionTransportEvent::FastModeTierChanged { .. }
                | SessionTransportEvent::ModelCatalogUpdated(_)
                | SessionTransportEvent::QueueChanged(_)
        );
        let event = self.localized_notice(event);
        let mut suppress_session_event = false;

        match &event {
            SessionTransportEvent::TurnStarted => {
                self.session_turn_active = true;
                self.last_turn_outcome = None;
                self.current_turn_output_tokens = 0;
            }
            SessionTransportEvent::QuestionRequested { request, id } => {
                self.enqueue_interaction(
                    *id,
                    None,
                    Prompt::Question(PendingQuestionState::new(request.clone(), None)),
                );
            }
            SessionTransportEvent::ChildQuestionRequested {
                child_session_id,
                request,
                id,
                ..
            } => {
                let label = self.state.t("runtime.child_question");
                self.enqueue_interaction(
                    *id,
                    Some(child_session_id),
                    Prompt::Question(PendingQuestionState::new(request.clone(), Some(label))),
                );
            }
            SessionTransportEvent::PermissionRequested { event, id } => {
                self.state.timeline.push_permission_request(event.clone());
                self.enqueue_interaction(
                    *id,
                    None,
                    Prompt::Permission(crate::frontend::tui::PermissionView::from_request(
                        event.clone(),
                    )),
                );
                suppress_session_event = true;
            }
            SessionTransportEvent::ChildPermissionRequested {
                child_session_id,
                agent_name,
                parent_tool_call_id,
                event,
                id,
            } => {
                self.state.apply_child_session_event_with_agent(
                    child_session_id,
                    agent_name.as_deref(),
                    parent_tool_call_id.as_deref(),
                    SessionEvent::PermissionRequested(event.clone()),
                );
                self.enqueue_interaction(
                    *id,
                    Some(child_session_id),
                    Prompt::Permission(crate::frontend::tui::PermissionView::from_request(
                        event.clone(),
                    )),
                );
            }
            SessionTransportEvent::InteractionEnded { id, .. } => self.end_interaction(*id),
            SessionTransportEvent::HistorianStatus {
                session_id,
                running,
                failed,
            } if self.state.session_id.as_deref() == Some(session_id.as_str()) => {
                self.state.historian_status = Some((session_id.clone(), *running, *failed));
            }
            SessionTransportEvent::Done => {}
            SessionTransportEvent::TurnFinished { outcome } => {
                let interrupting_message = self.state.t("runtime.interrupting");
                if self
                    .state
                    .toast()
                    .is_some_and(|toast| toast.message == interrupting_message)
                {
                    self.state.toast = None;
                }
                self.interrupt_confirmation_pending = false;
                if let Some(prompt) = self.queued_prompt_lifecycle.take() {
                    self.queued_prompts.retain(|queued| queued.id != prompt.id);
                    self.state
                        .timeline
                        .remove_first_queued_user_message_preview(&prompt.id);
                }
                self.session_turn_active = false;
                self.last_turn_outcome = Some(*outcome);
            }
            SessionTransportEvent::Error(_) => {
                self.interrupt_confirmation_pending = false;
                self.session_resume_pending = false;
            }
            SessionTransportEvent::FastModeChanged { enabled } => {
                self.state.set_fast_mode_enabled(*enabled);
            }
            SessionTransportEvent::FastModeTierChanged { tier } => {
                self.state
                    .set_fast_mode_tier(tier.map(|value| value.as_str().to_string()));
            }
            SessionTransportEvent::ModelChanged {
                model_id,
                reasoning_effort,
                fast_mode_tier,
            } => {
                self.state
                    .set_fast_mode_tier(fast_mode_tier.map(|tier| tier.as_str().to_owned()));
                self.current_turn_output_tokens = 0;
                self.apply_restored_model(model_id.clone());
                self.state
                    .set_reasoning_effort_label(Some(reasoning_effort_status_label(
                        reasoning_effort.clone(),
                    )));
                self.state.set_provider_label_from_model_route(model_id);
            }
            SessionTransportEvent::ExpertAllowedModelsChanged {
                agent_name,
                model_ids,
                follow_main,
            } => {
                if let Some(expert) = self
                    .available_experts
                    .iter_mut()
                    .find(|expert| expert.agent_name == *agent_name)
                {
                    expert.allowed_models = model_ids.clone();
                    expert.follow_main = *follow_main;
                }
                self.sync_open_expert_model_picker(agent_name);
                self.refresh_open_agent_picker();
            }
            SessionTransportEvent::PermissionModeChanged { mode } => {
                self.state.set_permission_mode_label(mode.clone());
            }
            SessionTransportEvent::ReasoningEffortChanged { effort } => {
                let label = reasoning_effort_status_label(Some(effort.clone()));
                self.state.set_reasoning_effort_label(Some(label));
            }
            SessionTransportEvent::FakeClientChanged { client } => {
                self.state.set_fake_client(*client);
            }
            SessionTransportEvent::RedactionChanged { enabled } => {
                self.state.redact_enabled = *enabled;
                let message = self.state.t(if *enabled {
                    "runtime.redact_enabled"
                } else {
                    "runtime.redact_disabled"
                });
                self.state.show_toast(message, ToastKind::Info);
            }
            SessionTransportEvent::BackgroundSubagentCompleted {
                parent_session_id,
                parent_tool_call_id,
                result,
            } if self
                .state
                .session_id
                .as_ref()
                .is_none_or(|current| current == parent_session_id) =>
            {
                self.state
                    .update_background_subagent_result(parent_tool_call_id.as_deref(), result);
            }
            SessionTransportEvent::UserShellRejected {
                session_id, error, ..
            } => {
                if self
                    .state
                    .session_id
                    .as_deref()
                    .is_none_or(|current| current == session_id)
                {
                    self.state.show_toast(error.clone(), ToastKind::Error);
                }
                suppress_session_event = true;
            }
            SessionTransportEvent::UserShellStarted {
                id,
                session_id,
                command,
                ..
            } => {
                if self
                    .state
                    .session_id
                    .as_deref()
                    .is_none_or(|current| current == session_id)
                {
                    self.state
                        .timeline
                        .push_user_shell_started(id.clone(), command.clone());
                    self.active_user_shells.push(id.clone());
                }
                suppress_session_event = true;
            }
            SessionTransportEvent::UserShellOutput {
                id,
                session_id,
                stream,
                chunk,
            } => {
                if self
                    .state
                    .session_id
                    .as_deref()
                    .is_none_or(|current| current == session_id)
                {
                    self.state
                        .timeline
                        .append_user_shell_output(id, *stream, chunk);
                }
                suppress_session_event = true;
            }
            SessionTransportEvent::UserShellFinished {
                id,
                session_id,
                result,
            } => {
                if self
                    .state
                    .session_id
                    .as_deref()
                    .is_none_or(|current| current == session_id)
                {
                    self.active_user_shells.retain(|shell| shell != id);
                    self.state.timeline.finish_user_shell(id, result.clone());
                }
                suppress_session_event = true;
            }
            SessionTransportEvent::BackgroundShellStarted {
                task_id,
                session_id,
                command,
                title,
            } => {
                if session_id.is_none() || session_id.as_deref() == self.state.session_id.as_deref()
                {
                    self.state.add_background_shell(
                        task_id.clone(),
                        command.clone(),
                        title.clone(),
                    );
                }
                suppress_session_event = true;
            }
            SessionTransportEvent::BackgroundShellCompleted {
                task_id,
                session_id,
            } => {
                if session_id.is_none() || session_id.as_deref() == self.state.session_id.as_deref()
                {
                    self.state.remove_background_shell(task_id);
                }
                suppress_session_event = true;
            }
            SessionTransportEvent::QueueChanged(queue) => self.apply_queue(queue.clone()),
            SessionTransportEvent::ModelCatalogUpdated(catalog) => {
                self.apply_model_catalog_update(catalog);
                suppress_session_event = true;
            }
            SessionTransportEvent::PromptCancelled { submission_id } => {
                self.queued_prompts
                    .retain(|queued| &queued.id != submission_id);
                self.state
                    .timeline
                    .remove_first_queued_user_message_preview(submission_id);
                suppress_session_event = true;
            }
            SessionTransportEvent::QueuedPromptAccepted { prompt }
                if self
                    .queued_prompts
                    .iter()
                    .any(|queued| queued.id == prompt.id) =>
            {
                self.queued_prompt_lifecycle.accept(prompt.clone());
            }
            SessionTransportEvent::SessionTitleUpdated { session_id, title }
                if self.state.session_id.as_deref() == Some(session_id) =>
            {
                self.session_title = Some(crate::session::redact::restore_session_text(
                    session_id, title,
                ));
            }
            SessionTransportEvent::UserMessage(user_message) => {
                self.pending_submission
                    .take_if(|entry| entry.id == user_message.submission_id);
                if !self.input_history.record_message(user_message)
                    && self
                        .session_drafts
                        .values()
                        .any(|(_, history)| history.record_message(user_message))
                {
                    return;
                }
                self.session_turn_active = true;
                self.current_turn_output_tokens = 0;

                if self
                    .queued_prompts
                    .iter()
                    .any(|queued| queued.id == user_message.submission_id)
                {
                    self.queued_prompt_lifecycle
                        .resolve_user_message(&user_message.submission_id);
                    self.queued_prompts
                        .retain(|queued| queued.id != user_message.submission_id);
                    suppress_session_event = self
                        .state
                        .activate_queued_user_message(&user_message.submission_id);
                } else if self.state.timeline.items().iter().any(|item| {
                    matches!(
                        item,
                        crate::frontend::tui::TimelineItem::User(message)
                            if !message.queued
                                && message.submission_id.as_deref()
                                    == Some(user_message.submission_id.as_str())
                    )
                }) {
                    suppress_session_event = true;
                }
            }
            SessionTransportEvent::TokenUsage(token_usage) => {
                let mut token_usage = token_usage.clone();
                self.state.merge_parent_prompt_composition(&mut token_usage);
                let request_output_tokens = token_usage.output_tokens;
                if request_output_tokens > 0 {
                    self.current_turn_output_tokens = self
                        .current_turn_output_tokens
                        .saturating_add(request_output_tokens);
                }
                token_usage.output_tokens = self.current_turn_output_tokens;
                self.state
                    .apply_event(SessionEvent::TokenUsage(token_usage));
                self.state.commit_sidebar_token_usage();
                suppress_session_event = true;
            }
            SessionTransportEvent::PreparedTokenUsage(token_usage) => {
                let mut token_usage = token_usage.clone();
                self.state.merge_parent_prompt_composition(&mut token_usage);
                self.state.apply_live_token_usage(token_usage.into());
                suppress_session_event = true;
            }
            SessionTransportEvent::CompactionStarted
                if self.state.toast().is_some_and(|toast| {
                    toast.message == self.state.t("runtime.context_organized")
                }) =>
            {
                self.state.toast = None;
            }
            SessionTransportEvent::CompactionCommitted { summary } => {
                let compacting_message = self.state.t("runtime.compacting_context");
                if self
                    .state
                    .toast()
                    .is_some_and(|toast| toast.message == compacting_message)
                {
                    self.state.toast = None;
                }
                if summary.is_none() && self.state.toast().is_none() {
                    self.show_toast(
                        self.state.t("runtime.context_organized"),
                        ToastKind::Success,
                    );
                }
            }
            SessionTransportEvent::SessionTokenUsage(token_usage) => {
                // A committed manual compaction or model switch replaces the request
                // snapshot. Its local estimate has no provider response/cache accounting.
                self.current_turn_output_tokens = 0;
                self.state.last_cache = None;
                self.state
                    .apply_event(SessionEvent::TokenUsage(token_usage.clone()));
                self.state.commit_sidebar_token_usage();
                suppress_session_event = true;
            }
            SessionTransportEvent::SessionResumed {
                session_id,
                branch_id,
                source,
                records,
                model_id,
                token_usage,
                runtime_context,
                expert_models,
                ..
            } => {
                let current = matches!(source, SessionResumeSource::Current { .. });
                let previous = match self
                    .state
                    .try_replace_session_timeline_from_records_with_runtime_context(
                        records,
                        runtime_context.clone(),
                        current,
                    ) {
                    Ok(previous) => previous,
                    Err(error) => {
                        self.session_resume_pending = false;
                        self.state.show_toast(
                            self.state.t_fmt(
                                "runtime.context_projection_failed",
                                &[("error", &error.to_string())],
                            ),
                            ToastKind::Error,
                        );
                        return;
                    }
                };
                self.session_resume_pending = false;
                if current {
                    self.state.session_id = Some(session_id.clone());
                } else {
                    self.select_session_draft(session_id);
                }
                self.session_title = session_title_from_records(records);
                self.state.set_current_context_branch(branch_id.clone());
                match source {
                    SessionResumeSource::Loaded => {
                        self.clear_replaced_session_state();
                        if let Some(model_id) = model_id {
                            self.apply_restored_model(model_id.clone());
                            self.state.set_provider_label_from_model_route(model_id);
                        }
                        for expert in &mut self.available_experts {
                            expert.route_id = expert_models
                                .get(&expert.agent_name)
                                .cloned()
                                .unwrap_or_else(|| self.state.model_id.clone());
                        }
                    }
                    SessionResumeSource::Current { draft } => {
                        self.state
                            .timeline
                            .inherit_live_tasks(previous, &self.active_user_shells);
                        if let Some(content) = draft {
                            self.reset_history_navigation();
                            self.state.set_composer_content(content.clone());
                        }
                    }
                }
                let resuming_message = self.state.t("runtime.resuming_session");
                if self
                    .state
                    .toast()
                    .is_some_and(|toast| toast.message == resuming_message)
                {
                    self.state.toast = None;
                }
                if let Some(token_usage) = token_usage {
                    self.state.set_token_usage(token_usage.clone().into());
                }
            }
            SessionTransportEvent::ParentSessionViewed {
                session_id,
                branch_id,
                records,
                model_id,
                token_usage,
                runtime_context,
            } => {
                let parent_token_usage = self.state.model_token_usage.clone();
                let parent_output_token_rate = self.state.output_token_rate;
                let preserve_live_parent = self.session_turn_active
                    || self.state.phase == super::state::AppPhase::Running
                    || self.state.active_tool_call_id.is_some()
                    || !self.active_user_shells.is_empty();
                let result = if preserve_live_parent {
                    self.state
                        .try_restore_parent_timeline_view_with_runtime_context(
                            records,
                            runtime_context.clone(),
                        )
                } else {
                    self.state
                        .try_replace_session_timeline_from_records_with_runtime_context(
                            records,
                            runtime_context.clone(),
                            true,
                        )
                        .map(|previous| {
                            self.state
                                .timeline
                                .inherit_live_tasks(previous, &self.active_user_shells)
                        })
                };
                if let Err(error) = result {
                    self.state.show_toast(
                        self.state.t_fmt(
                            "runtime.context_projection_failed",
                            &[("error", &error.to_string())],
                        ),
                        ToastKind::Error,
                    );
                    return;
                }
                self.child_subscription = None;
                self.state.session_id = Some(session_id.clone());
                self.session_title = session_title_from_records(records);
                // Transcript records do not contain queued submissions; republish
                // their previews so they remain visible and dispatchable.
                for prompt in &self.queued_prompts {
                    self.state.push_queued_user_message_preview(prompt.clone());
                }
                if let Some(model_id) = model_id {
                    let reasoning_effort_label = self.state.reasoning_effort_label.clone();
                    self.apply_restored_model(model_id.clone());
                    self.state
                        .set_reasoning_effort_label(reasoning_effort_label);
                    self.state.set_provider_label_from_model_route(model_id);
                }
                self.state.set_current_context_branch(branch_id.clone());
                if let Some(token_usage) = token_usage {
                    self.state.set_token_usage(token_usage.clone().into());
                } else if let Some(parent_token_usage) = parent_token_usage {
                    self.state.set_token_usage(parent_token_usage);
                }
                self.state.set_output_token_rate(parent_output_token_rate);
            }
            SessionTransportEvent::ChildSessionViewed {
                parent_session_id,
                child_session_id,
                agent_name,
                index,
                total,
                pool_ordinal,
                records,
                runtime_context,
                in_progress_assistant_text,
            } => {
                if self.side.is_open() {
                    return;
                }
                let result = self
                    .bind_child(
                        parent_session_id,
                        child_session_id,
                        *index,
                        *total,
                        *pool_ordinal,
                    )
                    .and_then(|live| {
                        if live {
                            return Ok(());
                        }
                        self.state
                            .try_replace_child_timeline_from_records_with_runtime_context(
                                records,
                                parent_session_id.clone(),
                                child_session_id.clone(),
                                agent_name.clone(),
                                *index,
                                *total,
                                *pool_ordinal,
                                runtime_context.clone(),
                                in_progress_assistant_text.clone(),
                            )?;
                        self.child_subscription = None;
                        Ok(())
                    });
                if let Err(error) = result {
                    self.state.show_toast(
                        self.state.t_fmt(
                            "runtime.context_projection_failed",
                            &[("error", &error.to_string())],
                        ),
                        ToastKind::Error,
                    );
                    return;
                }
            }
            SessionTransportEvent::SessionHistoryLoaded { entries } => {
                self.open_history_tree_dialog(entries);
            }
            SessionTransportEvent::SessionDeletionFinished { session_id, result } => match result {
                Ok(()) => self.session_deleted(session_id),
                Err(error) => self.show_delete_error(error),
            },
            SessionTransportEvent::SessionStarted {
                session_id,
                records,
                runtime_context,
                expert_models,
            } => {
                if let Err(error) = self
                    .state
                    .try_replace_session_timeline_from_records_with_runtime_context(
                        records,
                        runtime_context.clone(),
                        false,
                    )
                {
                    self.state.show_toast(
                        self.state.t_fmt(
                            "runtime.context_projection_failed",
                            &[("error", &error.to_string())],
                        ),
                        ToastKind::Error,
                    );
                    return;
                }
                self.clear_replaced_session_state();
                self.select_session_draft(session_id);
                self.session_title = session_title_from_records(records);
                for expert in &mut self.available_experts {
                    expert.route_id = expert_models
                        .get(&expert.agent_name)
                        .cloned()
                        .unwrap_or_else(|| self.state.model_id.clone());
                }
                // A newly created, still-empty session remains on the dashboard.
                self.state.active_session = false;
                self.state
                    .set_current_context_branch(crate::event_store::ROOT_CONTEXT_BRANCH_ID);
            }
            SessionTransportEvent::McpToolsDiscovered(servers) => {
                self.state.set_mcp_servers(servers.clone());
                self.refresh_open_mcp_dialog();
                if let Some(name) = self
                    .state
                    .dialog()
                    .and_then(|dialog| dialog.mcp_server_name.clone())
                {
                    self.refresh_open_mcp_tools_dialog(&name);
                }
            }
            SessionTransportEvent::McpServerUpdated(server) => {
                self.state.update_mcp_server(server.clone());
                self.state
                    .set_mcp_server_updating(server.name.clone(), false);
                self.refresh_open_mcp_dialog();
                self.refresh_open_mcp_tools_dialog(&server.name);
            }
            SessionTransportEvent::McpServerUpdating { name, updating } => {
                self.state.set_mcp_server_updating(name.clone(), *updating);
                self.refresh_open_mcp_dialog();
            }
            SessionTransportEvent::McpDiagnostic(notice) => {
                self.show_toast(notice.message.clone(), ToastKind::Error);
            }
            SessionTransportEvent::ChildSessionEvent {
                child_session_id,
                agent_name,
                parent_tool_call_id,
                event,
            } => {
                if matches!(event, SessionEvent::TurnStarted)
                    && let Some(view) = self.state.child_view_metadata()
                    && view.child_session_id == *child_session_id
                    && let Err(error) = self.bind_child(
                        &view.parent_session_id,
                        child_session_id,
                        view.index,
                        view.total,
                        view.pool_ordinal,
                    )
                {
                    self.state.show_toast(
                        self.state.t_fmt(
                            "runtime.context_projection_failed",
                            &[("error", &error.to_string())],
                        ),
                        ToastKind::Error,
                    );
                }
                if self
                    .child_subscription
                    .as_ref()
                    .is_some_and(|child| child.child_session_id == *child_session_id)
                    && child::is_detail(event)
                {
                    self.state.project_child_event_to_parent_subagent_tool(
                        child_session_id,
                        agent_name.as_deref(),
                        parent_tool_call_id.as_deref(),
                        event,
                    );
                    return;
                }
                let mut event = event.clone();
                self.state
                    .merge_child_prompt_composition(child_session_id, &mut event);
                self.state.apply_child_session_event_with_agent(
                    child_session_id,
                    agent_name.as_deref(),
                    parent_tool_call_id.as_deref(),
                    event,
                );
            }
            _ => {}
        }

        if refresh_settings
            && self.state.dialog().is_some_and(|dialog| {
                dialog.kind == DialogKind::ConfigEditor
                    && dialog.config_expanded.is_none()
                    && dialog.config_path.is_empty()
                    && dialog.query.is_empty()
            })
            && self.state.config_edit.is_none()
        {
            self.refresh_config_dialog();
        }
        if !suppress_session_event && let Some(session_event) = event.into_session_event() {
            self.state.apply_event(session_event);
        }
        self.update_interaction_phase();

        if (self.state.pending_question.is_some() || self.state.pending_permission.is_some())
            && self
                .state
                .dialog()
                .is_some_and(|dialog| dialog.kind == DialogKind::Help)
        {
            self.state.close_dialog();
        }
    }
}

// ── 输入、命令分派与主题 ────────────────────────
impl TuiRuntime {
    fn clear_replaced_session_state(&mut self) {
        self.side.close();
        self.state.mcp_servers.clear();
        self.state.mcp_updating.clear();
        self.state.mcp_discovery = crate::frontend::tui::state::McpDiscoveryState::Loading;
        self.refresh_open_mcp_dialog();
        self.child_subscription = None;
        self.state.background_shells.clear();
        self.output_rate_samples.clear();
        self.state.clear_all_output_token_rates();
        self.state.clear_child_timeline_cache();
        self.apply_queue(SessionQueue::default());
        self.active_user_shells.clear();
        self.interactions = Interactions::default();
        self.queued_prompts.clear();
        self.queued_prompt_lifecycle.reset();
        self.session_turn_active = false;
        self.last_turn_outcome = None;
        self.current_turn_output_tokens = 0;
        self.state.timeline.remove_queued_user_message_previews();
    }

    pub fn handle_input_action(&mut self, action: InputAction) -> Result<Option<SessionCommand>> {
        if self.state.chatgpt.is_some() && !matches!(action, InputAction::Tick) {
            let cancel = matches!(action, InputAction::DialogCancel);
            if let Some((id, model)) = self.chatgpt.handle(&mut self.state, action) {
                let mut provider = String::new();
                let result = self.edit_config_document(|doc| {
                    provider = crate::configuration::add_chatgpt_provider(doc, &id, &model)?;
                    Ok(())
                });
                match result {
                    Ok(()) => self.enter_config_table(vec!["providers".into(), provider]),
                    Err(error) => self.report_config_save_failure(error),
                }
            } else if cancel
                && self
                    .state
                    .dialog()
                    .is_some_and(|d| d.kind == DialogKind::ConfigEditor)
            {
                self.refresh_config_dialog();
            }
            return Ok(None);
        }

        if !matches!(
            action,
            InputAction::Interrupt
                | InputAction::Quit
                | InputAction::Tick
                | InputAction::ChildPrefix
                | InputAction::ToggleSidebar
        ) {
            // Ctrl+C shares the interrupt confirmation while work is in flight, so the
            // pending confirmation must survive the second press.
            self.interrupt_confirmation_pending = false;
        }

        if !matches!(
            action,
            InputAction::NoOp
                | InputAction::Tick
                | InputAction::ChildPrefix
                | InputAction::ToggleSidebar
        ) {
            self.state.child_navigation_prefix = false;
        }

        if apply_edit_action(&mut self.state, &action) {
            if matches!(
                action,
                InputAction::Insert(_)
                    | InputAction::Paste(_)
                    | InputAction::PasteLongText(_)
                    | InputAction::InsertNewline
                    | InputAction::Backspace
                    | InputAction::Delete
                    | InputAction::DeleteToStart
                    | InputAction::DeleteToEnd
                    | InputAction::DeleteWordBackward
                    | InputAction::Undo
                    | InputAction::Redo
            ) {
                self.reset_history_navigation();
            }
            return Ok(None);
        }

        match action {
            InputAction::Help(action) => {
                if let Some(help) = self
                    .state
                    .dialog_mut()
                    .filter(|dialog| dialog.kind == DialogKind::Help)
                    .and_then(|dialog| dialog.help.as_mut())
                {
                    help.apply(action);
                }
                Ok(None)
            }
            InputAction::SlashPanelNext => {
                self.select_next_slash_command();
                Ok(None)
            }
            InputAction::SlashPanelPrev => {
                self.select_previous_slash_command();
                Ok(None)
            }
            InputAction::SlashPanelAccept => {
                self.accept_selected_slash_command();
                Ok(None)
            }
            InputAction::SlashPanelDismiss => {
                self.state.dismiss_slash_panel();
                Ok(None)
            }
            InputAction::ScrollUp => {
                self.state.scroll_transcript_up(1);
                Ok(None)
            }
            InputAction::ScrollDown => {
                self.state.scroll_transcript_down(1);
                Ok(None)
            }
            InputAction::ScrollPageUp => {
                self.state.scroll_transcript_up(PAGE_SCROLL_ROWS);
                Ok(None)
            }
            InputAction::ScrollPageDown => {
                self.state.scroll_transcript_down(PAGE_SCROLL_ROWS);
                Ok(None)
            }
            InputAction::ScrollToBottom => {
                self.state.scroll_transcript_to_bottom();
                Ok(None)
            }
            InputAction::MouseScrollUp => {
                self.state.scroll_transcript_up(1);
                Ok(None)
            }
            InputAction::MouseScrollDown => {
                self.state.scroll_transcript_down(1);
                Ok(None)
            }
            InputAction::Skin(action) => {
                if let Some((text, copied_key)) = self
                    .state
                    .skin
                    .apply(action, self.state.session_id.as_deref())
                {
                    self.copy_to_clipboard(text, copied_key);
                }
                Ok(None)
            }
            InputAction::ResizePanel(action) => {
                if let Some(open) = self.state.skin.panel.apply(action, Instant::now()) {
                    if self.side.is_open() {
                        if !open {
                            self.side.show_stats(PanelMode::Hidden);
                        }
                    } else {
                        self.state.set_sidebar_preference(!open, open);
                    }
                    self.persist_sidebar_preference();
                }
                Ok(None)
            }
            InputAction::ToggleSide => {
                self.toggle_side();
                Ok(None)
            }
            InputAction::ToggleSidebar => {
                if self.state.is_read_only_child_view() {
                    self.state.child_navigation_prefix = false;
                    return Ok(None);
                }
                self.state.child_navigation_prefix = false;
                self.handle_panel_command(PanelMode::Toggle);
                Ok(None)
            }
            InputAction::ShowModel => self.handle_shortcut_command(CommandIntent::ModelShow),
            InputAction::ShowPermission => {
                self.handle_shortcut_command(CommandIntent::PermissionShow)
            }
            InputAction::ShowReasoning => {
                self.handle_shortcut_command(CommandIntent::ReasoningShow)
            }
            InputAction::ShowThoughts => self.handle_shortcut_command(CommandIntent::DisplayShow),
            InputAction::ShowAgents => self.handle_shortcut_command(CommandIntent::AgentsShow),
            InputAction::ShowContext => self.handle_shortcut_command(CommandIntent::ContextBrowse),
            InputAction::ShowMcp => self.handle_shortcut_command(CommandIntent::McpBrowse),
            InputAction::ShowSkills => self.handle_shortcut_command(CommandIntent::SkillBrowse),
            InputAction::ShowHelp => self.handle_shortcut_command(CommandIntent::Help),
            InputAction::CycleReasoningEffort => {
                if self.state.is_read_only_child_view() {
                    Ok(None)
                } else {
                    Ok(self.cycle_reasoning_effort_command())
                }
            }
            InputAction::ChildPrefix => {
                self.state.child_navigation_prefix = true;
                self.state.child_navigation_prefix_ticks_remaining =
                    CHILD_NAVIGATION_PREFIX_TIMEOUT_TICKS;
                Ok(None)
            }
            InputAction::ChildFirst => Ok(Some(SessionCommand::ViewChild {
                navigation: SharedChildNavigation::First,
                anchor_child_session_id: None,
            })),
            InputAction::ChildNext => Ok(Some(SessionCommand::ViewChild {
                navigation: SharedChildNavigation::Next,
                anchor_child_session_id: None,
            })),
            InputAction::ChildPrev => Ok(Some(SessionCommand::ViewChild {
                navigation: SharedChildNavigation::Prev,
                anchor_child_session_id: None,
            })),
            InputAction::HistorianView(view) => {
                if self.state.is_historian_child_view() {
                    let mut options = self.state.historian_report_options;
                    options.view = view;
                    self.state.set_historian_report_options(options);
                }
                Ok(None)
            }
            InputAction::HistorianSources => {
                if self.state.is_historian_child_view() {
                    let mut options = self.state.historian_report_options;
                    options.sources = !options.sources;
                    self.state.set_historian_report_options(options);
                }
                Ok(None)
            }
            InputAction::ChildParent => {
                if self.state.is_read_only_child_view() {
                    self.state.restore_parent_timeline_view();
                }
                Ok(Some(SessionCommand::ViewParent))
            }
            InputAction::QuestionPrevTab => {
                if let Some(question) = self.state.pending_question.as_mut() {
                    question.move_prev_tab();
                }
                Ok(None)
            }
            InputAction::QuestionNextTab => {
                if let Some(question) = self.state.pending_question.as_mut() {
                    question.move_next_tab();
                }
                Ok(None)
            }
            InputAction::QuestionPrevOption => {
                if let Some(question) = self.state.pending_question.as_mut() {
                    question.move_prev_row();
                }
                Ok(None)
            }
            InputAction::QuestionNextOption => {
                if let Some(question) = self.state.pending_question.as_mut() {
                    question.move_next_row();
                }
                Ok(None)
            }
            InputAction::QuestionPickOption(index) => {
                if let Some(question) = self.state.pending_question.as_mut() {
                    match question.pick_row(index.saturating_sub(1) as usize) {
                        QuestionAdvance::Submit => self.submit_pending_question(),
                        QuestionAdvance::Editing
                        | QuestionAdvance::Advanced
                        | QuestionAdvance::None => {}
                    }
                }
                Ok(None)
            }
            InputAction::QuestionActivate => {
                enum Action {
                    BeginEdit,
                    Submit,
                    Advanced,
                    None,
                }

                let action = if let Some(question) = self.state.pending_question.as_mut() {
                    if question.editing_custom {
                        match question.commit_custom_answer() {
                            QuestionAdvance::Submit => Action::Submit,
                            QuestionAdvance::Advanced => Action::Advanced,
                            QuestionAdvance::Editing => Action::BeginEdit,
                            QuestionAdvance::None => Action::None,
                        }
                    } else {
                        match question.pick_row(question.active_row.index()) {
                            QuestionAdvance::Submit => Action::Submit,
                            QuestionAdvance::Advanced => Action::Advanced,
                            QuestionAdvance::Editing => Action::BeginEdit,
                            QuestionAdvance::None => Action::None,
                        }
                    }
                } else {
                    Action::None
                };

                match action {
                    Action::Submit => {
                        self.submit_pending_question();
                    }
                    Action::Advanced => {}
                    Action::BeginEdit | Action::None => {}
                }
                Ok(None)
            }
            InputAction::QuestionSubmit => {
                self.submit_pending_question();
                Ok(None)
            }
            InputAction::QuestionCancel => {
                let editing = self
                    .state
                    .pending_question
                    .as_ref()
                    .is_some_and(|question| question.editing_custom);
                if editing {
                    if let Some(question) = self.state.pending_question.as_mut() {
                        question.stop_custom_edit();
                    }
                } else {
                    self.state.toast = None;
                    self.respond_to_interaction(|manager, id| {
                        manager.cancel_question(id, "question dismissed by user")
                    });
                }
                Ok(None)
            }
            InputAction::QuestionInsert(ch) => {
                self.insert_pending_question_text(&ch.to_string());
                Ok(None)
            }
            InputAction::QuestionPaste(text) => {
                self.insert_pending_question_text(&text);
                Ok(None)
            }
            InputAction::QuestionBackspace => {
                self.backspace_pending_question_text();
                Ok(None)
            }
            InputAction::QuestionDelete => {
                self.delete_pending_question_text();
                Ok(None)
            }
            InputAction::QuestionMoveCursorLeft => {
                self.move_pending_question_cursor_left();
                Ok(None)
            }
            InputAction::QuestionMoveCursorRight => {
                self.move_pending_question_cursor_right();
                Ok(None)
            }
            InputAction::QuestionMoveCursorHome => {
                self.move_pending_question_cursor_home();
                Ok(None)
            }
            InputAction::QuestionMoveCursorEnd => {
                self.move_pending_question_cursor_end();
                Ok(None)
            }
            InputAction::DialogNext => {
                if let Some(dialog) = self.state.dialog_mut() {
                    if let Some(selected) = dialog.config_close_selected.as_mut() {
                        *selected = selected.saturating_add(1).min(2);
                    } else if dialog.kind == DialogKind::ConfigEditor
                        && dialog.config_expanded.is_some()
                    {
                        let last = dialog.config_detail_items.len().saturating_sub(1);
                        dialog.config_detail_selected =
                            dialog.config_detail_selected.saturating_add(1).min(last);
                    } else if dialog.detail_focused {
                        dialog.scroll_detail_next();
                    } else {
                        dialog.select_next();
                    }
                }
                self.sync_context_inspector_preview();
                self.preview_selected_theme();
                self.sync_config_dialog_description();
                Ok(None)
            }
            InputAction::DialogPrev => {
                if let Some(dialog) = self.state.dialog_mut() {
                    if let Some(selected) = dialog.config_close_selected.as_mut() {
                        *selected = selected.saturating_sub(1);
                    } else if dialog.kind == DialogKind::ConfigEditor
                        && dialog.config_expanded.is_some()
                    {
                        dialog.config_detail_selected =
                            dialog.config_detail_selected.saturating_sub(1);
                    } else if dialog.detail_focused {
                        dialog.scroll_detail_previous();
                    } else {
                        dialog.select_previous();
                    }
                }
                self.sync_context_inspector_preview();
                self.preview_selected_theme();
                self.sync_config_dialog_description();
                Ok(None)
            }
            InputAction::DialogToggleSessionScope => {
                self.toggle_session_scope();
                self.toggle_usage_stats_scope();
                Ok(None)
            }
            InputAction::DialogAccept => self.handle_dialog_accept(),
            InputAction::DialogDelete => self.show_session_delete_confirm(),
            InputAction::DialogToggle => {
                if self.state.dialog().is_some_and(|dialog| {
                    matches!(dialog.config_panel, Some(ConfigPanel::Import(_)))
                }) {
                    self.toggle_import_model();
                    return Ok(None);
                }
                if let Some(dialog) = self
                    .state
                    .dialog_mut()
                    .filter(|dialog| dialog.kind == DialogKind::HistoryTree)
                {
                    dialog.detail_focused = true;
                    return Ok(None);
                }
                if self
                    .state
                    .dialog()
                    .is_some_and(|dialog| matches!(dialog.kind, DialogKind::ExpertModelPicker(_)))
                {
                    if let Some(dialog) = self.state.dialog_mut()
                        && let Some(item) = dialog.items.get_mut(dialog.selected)
                    {
                        item.checked = !item.checked;
                    }
                    Ok(None)
                } else {
                    self.handle_mcp_toggle()
                }
            }
            InputAction::ConfigEditInsert(ch) => {
                if let Some(edit) = self.state.config_edit.as_mut() {
                    let cursor = edit.cursor.min(edit.buffer.len());
                    edit.buffer.insert(cursor, ch);
                    edit.cursor = cursor + ch.len_utf8();
                }
                Ok(None)
            }
            InputAction::ConfigEditPaste(text) => {
                if let Some(edit) = self.state.config_edit.as_mut() {
                    let cursor = edit.cursor.min(edit.buffer.len());
                    edit.buffer.insert_str(cursor, &text);
                    edit.cursor = cursor + text.len();
                }
                Ok(None)
            }
            InputAction::ConfigEditBackspace => {
                if let Some(edit) = self.state.config_edit.as_mut() {
                    let cursor = edit.cursor.min(edit.buffer.len());
                    if let Some((index, _)) = edit.buffer[..cursor].char_indices().next_back() {
                        edit.buffer.drain(index..cursor);
                        edit.cursor = index;
                    }
                }
                Ok(None)
            }
            InputAction::ConfigEditDelete => {
                if let Some(edit) = self.state.config_edit.as_mut() {
                    let cursor = edit.cursor.min(edit.buffer.len());
                    if let Some((_, ch)) = edit.buffer[cursor..].char_indices().next() {
                        edit.buffer.drain(cursor..cursor + ch.len_utf8());
                    }
                }
                Ok(None)
            }
            InputAction::ConfigEditLeft => {
                if let Some(edit) = self.state.config_edit.as_mut() {
                    let cursor = edit.cursor.min(edit.buffer.len());
                    edit.cursor = edit.buffer[..cursor]
                        .char_indices()
                        .next_back()
                        .map_or(0, |(index, _)| index);
                }
                Ok(None)
            }
            InputAction::ConfigEditRight => {
                if let Some(edit) = self.state.config_edit.as_mut() {
                    let cursor = edit.cursor.min(edit.buffer.len());
                    edit.cursor = edit.buffer[cursor..]
                        .char_indices()
                        .nth(1)
                        .map_or(edit.buffer.len(), |(index, _)| cursor + index);
                }
                Ok(None)
            }
            InputAction::ConfigEditHome => {
                if let Some(edit) = self.state.config_edit.as_mut() {
                    edit.cursor = 0;
                }
                Ok(None)
            }
            InputAction::ConfigEditEnd => {
                if let Some(edit) = self.state.config_edit.as_mut() {
                    edit.cursor = edit.buffer.len();
                }
                Ok(None)
            }
            InputAction::ConfigEditConfirm => {
                self.commit_config_edit();
                Ok(None)
            }
            InputAction::ConfigEditCancel => {
                self.state.config_edit = None;
                if let Some(dialog) = self.state.dialog_mut() {
                    dialog.config_error = None;
                }
                if let Some(index) = self.expanded_index() {
                    let selected = self
                        .state
                        .dialog()
                        .map(|dialog| dialog.config_detail_selected)
                        .unwrap_or(0);
                    self.reopen_config_detail(index, selected);
                }
                Ok(None)
            }
            InputAction::ConfigCollapse => {
                self.collapse_config_field();
                Ok(None)
            }
            InputAction::ConfigSave => {
                if self.state.dialog().is_some_and(|d| d.config_dirty) {
                    self.save_config_draft();
                }
                Ok(None)
            }
            InputAction::ConfigFocus => {
                if let Some(dialog) = self.state.dialog_mut() {
                    dialog.config_nav = !dialog.config_nav;
                }
                Ok(None)
            }
            InputAction::ConfigSetDefault => {
                if let Some(ConfigFieldRef::Table(path)) = self.selected_config_field()
                    && let Some(target) = ConfigFieldRef::default_target(&path)
                {
                    self.apply_config_choice(&target, path.last().expect("provider or model"));
                }
                Ok(None)
            }
            InputAction::ConfigReview => {
                self.review_config_changes();
                Ok(None)
            }
            InputAction::ConfigNextTab => {
                self.cycle_config_tab(true);
                Ok(None)
            }
            InputAction::ConfigPrevTab => {
                self.cycle_config_tab(false);
                Ok(None)
            }
            InputAction::ConfigStartSearch => {
                self.start_config_search();
                Ok(None)
            }
            InputAction::ConfigCancelSearch => {
                self.cancel_config_search();
                Ok(None)
            }
            InputAction::ConfigReset => {
                self.reset_config_field();
                Ok(None)
            }
            InputAction::ConfigListAppend => {
                self.append_config_list_item();
                Ok(None)
            }
            InputAction::ConfigListRemove => {
                if self.expanded_index().is_some() {
                    self.remove_config_list_item();
                } else if let Some(path) = self.state.dialog().and_then(DialogState::config_entry) {
                    self.confirm_remove_config_entry(path.to_vec());
                }
                Ok(None)
            }
            InputAction::DialogCancel => {
                if self
                    .state
                    .dialog()
                    .is_some_and(|d| d.config_panel.is_some())
                {
                    self.collapse_config_field();
                    return Ok(None);
                }
                if let Some(dialog) = self.state.dialog_mut()
                    && dialog.config_close_selected.take().is_some()
                {
                    return Ok(None);
                }
                if self
                    .state
                    .dialog()
                    .is_some_and(|dialog| dialog.kind == DialogKind::ConfigEditor)
                    && self.leave_config_table()
                {
                    return Ok(None);
                }
                if self.state.dialog().is_some_and(|dialog| {
                    dialog.kind == DialogKind::ConfigEditor && dialog.config_dirty
                }) {
                    if let Some(dialog) = self.state.dialog_mut() {
                        dialog.config_close_selected = Some(0);
                    }
                    return Ok(None);
                }
                if self
                    .state
                    .dialog()
                    .is_some_and(|d| d.kind == DialogKind::ConfigEditor)
                {
                    self.set_config_draft(None);
                }
                if self.cancel_theme_preview() {
                    return Ok(None);
                }
                if let Some((query, selected_server)) = self
                    .state
                    .dialog()
                    .filter(|dialog| dialog.kind == DialogKind::McpToolsPicker)
                    .map(|dialog| {
                        (
                            dialog.mcp_primary_query.clone().unwrap_or_default(),
                            dialog.mcp_primary_selected_server.clone(),
                        )
                    })
                {
                    self.show_mcp_dialog_with_state(query, selected_server);
                    return Ok(None);
                }
                if let Some((query, selected_agent)) = self
                    .state
                    .dialog()
                    .filter(|dialog| matches!(dialog.kind, DialogKind::ExpertModelPicker(_)))
                    .map(|dialog| {
                        (
                            dialog.expert_primary_query.clone().unwrap_or_default(),
                            dialog.expert_primary_selected_agent.clone(),
                        )
                    })
                {
                    self.show_agents_dialog_with_state(query, selected_agent);
                    return Ok(None);
                }
                if let Some(dialog) = self
                    .state
                    .dialog_mut()
                    .filter(|dialog| dialog.detail_focused)
                {
                    dialog.reset_detail_focus();
                } else {
                    self.state.close_dialog();
                }
                Ok(None)
            }
            InputAction::DialogInsert(ch) => {
                if let Some(dialog) = self.state.dialog_mut() {
                    dialog.insert_query_char(ch);
                }
                self.refresh_config_search();
                self.state.sync_context_picker_preview();
                Ok(None)
            }
            InputAction::DialogPaste(text) => {
                if let Some(dialog) = self.state.dialog_mut() {
                    for ch in text.chars() {
                        dialog.insert_query_char(ch);
                    }
                }
                self.refresh_config_search();
                self.state.sync_context_picker_preview();
                Ok(None)
            }
            InputAction::DialogBackspace => {
                if let Some(dialog) = self.state.dialog_mut() {
                    dialog.pop_query_char();
                }
                self.refresh_config_search();
                self.state.sync_context_picker_preview();
                Ok(None)
            }
            InputAction::Submit => self.handle_submit(),
            InputAction::RemoveLastQueuedPrompt => Ok(self.remove_last_queued_prompt()),
            InputAction::HistoryPrev => {
                self.navigate_history_previous();
                Ok(None)
            }
            InputAction::HistoryNext => {
                self.navigate_history_next();
                Ok(None)
            }
            InputAction::PermissionPrevOption => {
                self.state.move_permission_choice_prev();
                Ok(None)
            }
            InputAction::PermissionNextOption => {
                self.state.move_permission_choice_next();
                Ok(None)
            }
            InputAction::PermissionActivate => {
                match self.state.highlighted_permission_choice() {
                    Some(PermissionChoice::AllowOnce) => {
                        self.respond_permission(PermissionResponse::AllowOnce)
                    }
                    Some(PermissionChoice::AllowAlways) => {
                        self.respond_permission(PermissionResponse::AllowAlways)
                    }
                    Some(PermissionChoice::Reject) => {
                        self.respond_permission(PermissionResponse::Deny)
                    }
                    None => {}
                }
                Ok(None)
            }
            InputAction::ApprovePermission => {
                self.respond_permission(PermissionResponse::AllowOnce);
                Ok(None)
            }
            InputAction::ApprovePermissionAlways => {
                self.respond_permission(PermissionResponse::AllowAlways);
                Ok(None)
            }
            InputAction::DenyPermission => {
                self.respond_permission(PermissionResponse::Deny);
                Ok(None)
            }
            InputAction::Interrupt => self.handle_interrupt(),
            InputAction::CancelUserShell => self.handle_cancel_user_shell(),
            InputAction::ExitShellMode => {
                self.state.clear_input();
                self.state.exit_shell_mode();
                Ok(None)
            }
            InputAction::MouseSelectionStart(col, row) => {
                self.handle_selection_start(col, row);
                Ok(None)
            }
            InputAction::MouseSelectionDrag(col, row) => {
                self.handle_selection_drag(col, row);
                Ok(None)
            }
            InputAction::MouseSelectionEnd(col, row, activate_link) => {
                self.handle_selection_end(col, row, activate_link);
                Ok(None)
            }
            InputAction::ScrollbarDragStart(col, row) => {
                self.handle_scrollbar_drag_start(col, row);
                Ok(None)
            }
            InputAction::ScrollbarDragMove(_, row) => {
                self.handle_scrollbar_drag_move(row);
                Ok(None)
            }
            InputAction::ScrollbarDragEnd => {
                self.state.transcript_scrollbar_drag = None;
                Ok(None)
            }
            InputAction::CopySelection => {
                self.handle_copy_selection()?;
                Ok(None)
            }
            InputAction::PasteFromClipboard => {
                self.handle_paste_from_clipboard()?;
                Ok(None)
            }
            InputAction::ClearSelection => {
                self.state.text_selection = None;
                self.state.selection_in_progress = false;
                self.state.selection_last_mouse = None;
                Ok(None)
            }
            InputAction::Quit => {
                // A running turn keeps control: Ctrl+C stops work in flight (same
                // confirmation as Esc) instead of ending the session and cancelling
                // its subagents. A child-session phase alone cannot block quitting.
                if self.engine_turn_is_active() {
                    return self.handle_interrupt();
                }
                self.clear_interactions();
                self.state.apply_event(SessionEvent::Quit);
                Ok(None)
            }
            InputAction::Tick => {
                if self.state.child_navigation_prefix {
                    if self.state.child_navigation_prefix_ticks_remaining > 0 {
                        self.state.child_navigation_prefix_ticks_remaining -= 1;
                    }
                    if self.state.child_navigation_prefix_ticks_remaining == 0 {
                        self.state.child_navigation_prefix = false;
                    }
                }
                self.poll_session_list();
                self.state.apply_event(SessionEvent::Tick);
                self.spinner_frame = self.spinner_frame.wrapping_add(1);
                self.tick_selection_autoscroll();
                Ok(None)
            }
            InputAction::Insert(_)
            | InputAction::Paste(_)
            | InputAction::PasteLongText(_)
            | InputAction::InsertNewline
            | InputAction::Backspace
            | InputAction::Delete
            | InputAction::DeleteToStart
            | InputAction::DeleteToEnd
            | InputAction::DeleteWordBackward
            | InputAction::Undo
            | InputAction::Redo
            | InputAction::MoveCursorLeft
            | InputAction::MoveCursorRight
            | InputAction::MoveCursorHome
            | InputAction::MoveCursorEnd
            | InputAction::NoOp => Ok(None),
        }
    }

    fn prepare_draw(&mut self, now: Instant) {
        self.sample_output_rate_graph(now);
        self.state.begin_live_presentations(now);
        self.state.refresh_live_presentations(now);
    }

    pub fn draw<D: RuntimeDrawer>(&mut self, drawer: &mut D) -> io::Result<()> {
        self.prepare_draw(Instant::now());
        drawer.draw(&mut self.state)
    }

    pub(super) fn clear_unaccepted_queued_prompt(&mut self) {
        self.apply_queue(SessionQueue::default());
        self.queued_prompt_lifecycle.reset();
        for prompt in self.queued_prompts.drain(..) {
            self.state
                .timeline
                .remove_first_queued_user_message_preview(&prompt.id);
        }
    }

    fn engine_turn_is_active(&self) -> bool {
        self.session_turn_active
            || !self.queued_prompts.is_empty()
            || self
                .queued_prompt_lifecycle
                .accepted_submission_id()
                .is_some()
    }

    fn has_cancellable_work(&self) -> bool {
        self.engine_turn_is_active() || self.state.has_running_child_session()
    }

    fn history_command_is_unavailable(&self, command: &SessionCommand) -> bool {
        matches!(
            command,
            SessionCommand::ShowHistoryTree
                | SessionCommand::Undo
                | SessionCommand::Redo
                | SessionCommand::NavigateHistory { .. }
                | SessionCommand::SelectHistoryEntry { .. }
                | SessionCommand::SubmitPromptFromHistory { .. }
        ) && self.history_navigation_is_unavailable()
    }

    fn history_navigation_is_unavailable(&self) -> bool {
        self.engine_turn_is_active()
            || self.state.pending_permission.is_some()
            || self.state.pending_question.is_some()
            || !self.queued_prompts.is_empty()
    }

    fn handle_submit(&mut self) -> Result<Option<SessionCommand>> {
        if self.state.pending_permission.is_some() || self.state.pending_question.is_some() {
            return Ok(None);
        }

        if self.state.shell_mode {
            return self.handle_shell_submit();
        }

        if self.state.slash_panel_is_open()
            && let Some(selected) = self.selected_slash_command()
        {
            let current = self.state.input_buffer.trim();
            if current != selected.command {
                if !self.state.composer_tokens.is_empty() {
                    self.state
                        .show_toast(self.state.t("runtime.remove_attachments"), ToastKind::Info);
                    return Ok(None);
                }
                self.state
                    .replace_input_preserving_undo(selected.insert_text);
                return Ok(None);
            }
        }

        let mut content = self.state.composer_content();
        content.trim_outer_text();
        if content.is_empty() {
            return Ok(None);
        }

        let command_input = self
            .state
            .input_buffer
            .replace(crate::frontend::tui::state::COMPOSER_ATTACHMENT_MARKER, "");

        let pasted_side = !self.state.composer_tokens.is_empty()
            && matches!(
                content.text.split_whitespace().next(),
                Some("/btw" | "/side")
            );
        let parsed_command = parse_command(if pasted_side {
            &content.text
        } else {
            &command_input
        });
        if !self.state.composer_tokens.is_empty()
            && !(pasted_side
                && content.attachments.is_empty()
                && content.selected_skills.is_empty())
            && !matches!(&parsed_command, Ok(CommandIntent::Prompt(_)))
        {
            self.state
                .show_toast(self.state.t("runtime.remove_attachments"), ToastKind::Info);
            return Ok(None);
        }
        if redaction_blocks_prompt(
            self.state.redact_enabled && crate::session::redact::preparing().is_some(),
            &parsed_command,
        ) {
            let message = self.state.t("runtime.redact_not_ready");
            self.state.show_toast(message, ToastKind::Info);
            return Ok(None);
        }
        if let Ok(intent) = &parsed_command
            && !self.accepts_side_command(intent)
        {
            return Ok(None);
        }
        if let Ok(CommandIntent::Side(question)) = parsed_command {
            if self.open_side(question) {
                self.reset_history_navigation();
                self.state.clear_input();
            }
            return Ok(None);
        }
        self.reset_history_navigation();
        let active_session_turn = self.engine_turn_is_active();
        let session_command = parsed_command
            .as_ref()
            .ok()
            .cloned()
            .and_then(CommandIntent::into_session_command);
        if session_command
            .as_ref()
            .is_some_and(|command| self.history_command_is_unavailable(command))
        {
            self.state
                .show_toast(self.state.t("runtime.turn_running"), ToastKind::Info);
            return Ok(None);
        }
        let active_turn_disposition = session_command
            .as_ref()
            .map(SessionCommand::active_turn_disposition);
        let active_turn_local_rejected = matches!(
            &parsed_command,
            Ok(CommandIntent::Exit | CommandIntent::ResumeShow)
        );
        let active_turn_local_command_allowed = matches!(
            &parsed_command,
            Ok(CommandIntent::Help
                | CommandIntent::PermissionShow
                | CommandIntent::ModelShow
                | CommandIntent::FastShow
                | CommandIntent::AgentsShow
                | CommandIntent::ReasoningShow
                | CommandIntent::TogglePersistent
                | CommandIntent::DisplayShow
                | CommandIntent::DisplaySet(_)
                | CommandIntent::ToolsShow
                | CommandIntent::ToolsSet(_)
                | CommandIntent::ContextBrowse
                | CommandIntent::McpBrowse
                | CommandIntent::SkillBrowse
                | CommandIntent::UsageStats
                | CommandIntent::TranscriptScrollbarSet(_)
                | CommandIntent::PanelSet(_)
                | CommandIntent::Theme(_)
                | CommandIntent::Rename(_)
                | CommandIntent::Fake(_)
                | CommandIntent::ToggleRedact)
        );
        if active_session_turn {
            match active_turn_disposition {
                Some(crate::session::ActiveTurnCommandDisposition::QueuePrompt)
                    if !self.state.is_read_only_child_view() =>
                {
                    let submission = UserMessageSubmission::new(next_submission_id(), content);
                    self.record_prompt_submission(submission.clone(), true);
                    return Ok(Some(SessionCommand::SubmitPrompt(submission)));
                }
                Some(crate::session::ActiveTurnCommandDisposition::Reject)
                | Some(crate::session::ActiveTurnCommandDisposition::Interrupt)
                | None
                    if active_turn_local_rejected || !active_turn_local_command_allowed =>
                {
                    self.state
                        .show_toast(self.state.t("runtime.turn_running"), ToastKind::Info);
                    return Ok(None);
                }
                Some(crate::session::ActiveTurnCommandDisposition::QueuePrompt)
                | Some(crate::session::ActiveTurnCommandDisposition::Immediate)
                | Some(crate::session::ActiveTurnCommandDisposition::Defer)
                | Some(crate::session::ActiveTurnCommandDisposition::Reject)
                | Some(crate::session::ActiveTurnCommandDisposition::Interrupt)
                | None => {}
            }
        }

        if self.state.is_read_only_child_view() && !child_view_allows_prompt(&command_input) {
            return Ok(None);
        }

        if let Some(command) = self.handle_parsed_command(parsed_command)? {
            self.state.clear_input();
            return Ok(match command {
                SubmittedCommand::LocalOnly => None,
                SubmittedCommand::Runtime(command) => Some(command),
            });
        }

        let submission = UserMessageSubmission::new(next_submission_id(), content);
        self.record_prompt_submission(submission.clone(), false);

        Ok(Some(SessionCommand::SubmitPrompt(submission)))
    }

    fn select_session_draft(&mut self, id: &str) {
        self.displayed_instance = self.manager.get(id).map(|handle| handle.instance_id());
        if self.state.session_id.as_deref() == Some(id) {
            return;
        }
        self.effort_before_persistent.clear();
        let input = self.state.take_composer();
        let history = std::mem::take(&mut self.input_history);
        if let Some(previous) = self.state.session_id.replace(id.to_owned()) {
            self.session_drafts.insert(previous, (input, history));
        }
        if let Some((composer, history)) = self.session_drafts.remove(id) {
            self.state.restore_composer(composer);
            self.input_history = history;
        } else {
            self.state.clear_input();
        }
    }

    fn forget_session_draft(&mut self, id: &str) {
        if let Some((_, history)) = self.session_drafts.remove(id) {
            self.pending_submission.take_if(|entry| {
                history
                    .drafts
                    .iter()
                    .any(|draft| draft.submission_id.as_ref() == Some(&entry.id))
            });
        }
    }

    fn navigate_history_previous(&mut self) {
        if self.state.is_read_only_child_view() || self.input_history.prompts.is_empty() {
            return;
        }

        let next_index = match self.input_history.selection {
            Some(0) => 0,
            Some(index) => index.saturating_sub(1),
            None => {
                self.input_history.draft = Some(ComposerDraft {
                    submission_id: None,
                    input_buffer: self.state.input_buffer.clone(),
                    input_cursor: self.state.input_cursor,
                    shell_mode: self.state.shell_mode,
                    tokens: self.state.composer_tokens.clone(),
                });
                self.input_history.prompts.len().saturating_sub(1)
            }
        };

        self.input_history.selection = Some(next_index);
        self.restore_submitted_prompt_draft(next_index);
    }

    fn navigate_history_next(&mut self) {
        if self.state.is_read_only_child_view() {
            return;
        }
        let Some(index) = self.input_history.selection else {
            return;
        };

        if index + 1 < self.input_history.prompts.len() {
            let next_index = index + 1;
            self.input_history.selection = Some(next_index);
            self.restore_submitted_prompt_draft(next_index);
            return;
        }

        let draft = self.input_history.draft.take().unwrap_or(ComposerDraft {
            submission_id: None,
            input_buffer: String::new(),
            input_cursor: 0,
            shell_mode: false,
            tokens: Vec::new(),
        });
        self.input_history.selection = None;
        self.state.input_buffer = draft.input_buffer;
        self.state.input_cursor = draft.input_cursor.min(self.state.input_buffer.len());
        self.state.shell_mode = draft.shell_mode;
        self.state.composer_tokens = draft.tokens;
        self.state.clear_composer_undo();
        self.state.assert_composer_token_invariant();
        self.state.sync_input_phase();
        self.state.sync_slash_panel();
    }

    fn restore_submitted_prompt_draft(&mut self, index: usize) {
        if self.input_history.kinds.get(index)
            == Some(&crate::frontend::tui::state::ComposerHistoryKind::Shell)
        {
            self.state.enter_shell_mode();
            self.state
                .set_input(self.input_history.prompts[index].clone());
            return;
        }
        self.state.exit_shell_mode();
        let Some(draft) = self.input_history.drafts.get(index).cloned() else {
            self.state
                .set_input(self.input_history.prompts[index].clone());
            return;
        };
        self.state.input_buffer = draft.input_buffer;
        self.state.input_cursor = draft.input_cursor.min(self.state.input_buffer.len());
        self.state.composer_tokens = draft.tokens;
        self.state.clear_composer_undo();
        self.state.assert_composer_token_invariant();
        self.state.sync_input_phase();
        self.state.sync_slash_panel();
    }

    fn reset_history_navigation(&mut self) {
        if self.state.is_read_only_child_view() {
            return;
        }
        self.input_history.selection = None;
        self.input_history.draft = None;
    }

    fn handle_shell_submit(&mut self) -> Result<Option<SessionCommand>> {
        let command = self
            .state
            .input_buffer
            .strip_prefix('!')
            .unwrap_or(&self.state.input_buffer)
            .trim()
            .to_string();
        if command.is_empty() {
            self.state.clear_input();
            self.state.exit_shell_mode();
            return Ok(None);
        }
        if !self.state.composer_tokens.is_empty() {
            self.state
                .show_toast(self.state.t("runtime.remove_attachments"), ToastKind::Info);
            return Ok(None);
        }
        if self.state.is_read_only_child_view() {
            return Ok(None);
        }
        self.reset_history_navigation();
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let id = format!(
            "shell-{timestamp}-{}-{}",
            std::process::id(),
            next_submission_id()
        );
        self.record_shell_submission(&command);
        Ok(Some(SessionCommand::RunShell { id, command }))
    }

    fn record_shell_submission(&mut self, command: &str) {
        let submitted_draft = composer_draft_for_submission(&self.state, None);
        self.state.clear_input();
        self.state.clear_composer_tokens();
        self.state.exit_shell_mode();
        self.state.mark_session_active();
        self.input_history.prompts.push(format!("!{command}"));
        self.input_history
            .kinds
            .push(crate::frontend::tui::state::ComposerHistoryKind::Shell);
        self.input_history.drafts.push(submitted_draft);
        self.state.toast = None;
    }

    fn record_prompt_submission(&mut self, prompt: UserMessageSubmission, queued: bool) {
        let submitted_draft = composer_draft_for_submission(&self.state, Some(prompt.id.clone()));
        self.pending_submission = Some(PendingSubmission {
            id: prompt.id.clone(),
            instance: self.displayed_instance,
            composer: self.state.take_composer(),
        });
        self.state.clear_input();
        self.state.clear_composer_tokens();
        self.state.mark_session_active();
        self.input_history.prompts.push(prompt.content.text.clone());
        self.input_history
            .kinds
            .push(crate::frontend::tui::state::ComposerHistoryKind::Prompt);
        self.input_history.drafts.push(submitted_draft);
        if queued {
            self.preview_queued_prompt(prompt);
        }
        self.state.toast = None;
    }

    fn remove_last_queued_prompt(&mut self) -> Option<SessionCommand> {
        if self.state.is_read_only_child_view() {
            return None;
        }
        let prompt = self.queued_prompts.back()?;
        if self.queued_prompt_lifecycle.accepted_submission_id() == Some(prompt.id.as_str()) {
            return None;
        }

        Some(SessionCommand::CancelQueuedPrompt(prompt.id.clone()))
    }

    fn handle_cancel_user_shell(&mut self) -> Result<Option<SessionCommand>> {
        let Some(id) = self.active_user_shells.last().cloned() else {
            return Ok(None);
        };
        self.state
            .show_toast(self.state.t("runtime.cancelling_shell"), ToastKind::Info);
        Ok(Some(SessionCommand::CancelShell { id }))
    }

    fn handle_interrupt(&mut self) -> Result<Option<SessionCommand>> {
        if !self.has_cancellable_work() {
            self.interrupt_confirmation_pending = false;
            return Ok(None);
        }

        if !self.interrupt_confirmation_pending {
            self.interrupt_confirmation_pending = true;
            self.state.show_toast(
                self.state.t("runtime.press_again_to_interrupt"),
                ToastKind::Info,
            );
            return Ok(None);
        }

        Ok(Some(self.interrupt_now()))
    }

    fn interrupt_now(&mut self) -> SessionCommand {
        self.interrupt_confirmation_pending = false;
        // Stop the visible stream now; the engine's Interrupted re-seals it idempotently.
        self.end_pacing();
        self.state.seal_active_reasoning(std::time::Instant::now());
        self.state
            .show_toast(self.state.t("runtime.interrupting"), ToastKind::Info);
        SessionCommand::Interrupt
    }

    fn handle_shortcut_command(&mut self, intent: CommandIntent) -> Result<Option<SessionCommand>> {
        self.handle_parsed_command(Ok(intent))?;
        Ok(None)
    }

    fn handle_parsed_command(
        &mut self,
        parsed: Result<CommandIntent, crate::frontend::command::CommandParseError>,
    ) -> Result<Option<SubmittedCommand>> {
        let intent = match parsed {
            Ok(intent) => intent,
            Err(error) => {
                let translator = self.state.translator();
                self.push_command_notice(
                    error.render_with(|key, args| translator.t_fmt(key, args)),
                );
                return Ok(Some(SubmittedCommand::LocalOnly));
            }
        };

        if let Some(session_command) = intent.clone().into_session_command() {
            return self.handle_backend_session_command(session_command);
        }

        match intent {
            CommandIntent::Language(value) => Ok(Some(self.handle_language_command(value))),
            CommandIntent::Prompt(_) => Ok(None),
            CommandIntent::Exit => {
                self.state.apply_event(SessionEvent::Quit);
                Ok(Some(SubmittedCommand::LocalOnly))
            }
            CommandIntent::Help => {
                let mut dialog = DialogState::new(
                    DialogKind::Help,
                    self.state.t("help.title"),
                    None,
                    Vec::new(),
                );
                dialog.help = Some(HelpState::new(self.state.language()));
                self.state.open_dialog(dialog);
                Ok(Some(SubmittedCommand::LocalOnly))
            }
            CommandIntent::ModelShow => self.show_model_dialog(),
            CommandIntent::FastShow => {
                self.show_fast_dialog();
                Ok(Some(SubmittedCommand::LocalOnly))
            }
            CommandIntent::AgentsShow => self.show_agents_dialog(),
            CommandIntent::ReasoningShow => self.show_reasoning_dialog(),
            CommandIntent::TogglePersistent => Ok(Some(self.toggle_persistent_command())),
            CommandIntent::DisplayShow => self.show_display_dialog(),
            CommandIntent::DisplaySet(mode) => self.handle_display_command(mode),
            CommandIntent::ToolsShow | CommandIntent::ToolsSet(_) => {
                self.push_command_notice(self.state.t("runtime.display_use_command"));
                Ok(Some(SubmittedCommand::LocalOnly))
            }
            CommandIntent::PermissionShow => self.show_permission_dialog(),
            CommandIntent::Theme(command) => Ok(Some(self.handle_theme_command(command))),
            CommandIntent::Fake(command) => Ok(Some(self.handle_fake_command(command))),
            CommandIntent::ToggleRedact => Ok(Some(self.handle_redact_command())),
            CommandIntent::TranscriptScrollbarSet(mode) => {
                Ok(Some(self.handle_transcript_scrollbar_command(mode)))
            }
            CommandIntent::PanelSet(mode) => Ok(Some(self.handle_panel_command(mode))),
            CommandIntent::ResumeShow => self.show_resume_dialog(),
            CommandIntent::Rename(None) => self.show_rename_dialog(),
            CommandIntent::ContextBrowse => self.show_context_dialog(),
            CommandIntent::McpBrowse => self.show_mcp_dialog(),
            CommandIntent::SkillBrowse => self.show_skill_dialog(),
            CommandIntent::ConfigShow => self.show_config_dialog(),
            CommandIntent::UsageStats => self.show_usage_stats_dialog(),
            CommandIntent::Side(_) => unreachable!("side conversation handled by the composer"),
            CommandIntent::PermissionSet(_)
            | CommandIntent::ModelSet(_)
            | CommandIntent::FastSet(_)
            | CommandIntent::ReasoningSet(_)
            | CommandIntent::Compact
            | CommandIntent::Tree
            | CommandIntent::Undo
            | CommandIntent::Redo
            | CommandIntent::Resume(_)
            | CommandIntent::Rename(Some(_))
            | CommandIntent::NewSession
            | CommandIntent::Child(_) => unreachable!("unmapped session command"),
        }
    }

    fn handle_backend_session_command(
        &mut self,
        command: SessionCommand,
    ) -> Result<Option<SubmittedCommand>> {
        use SessionCommand;

        match command {
            SessionCommand::SubmitPrompt(_) | SessionCommand::SubmitPromptFromHistory { .. } => {
                Ok(None)
            }
            command @ (SessionCommand::RunShell { .. } | SessionCommand::CancelShell { .. }) => {
                Ok(Some(SubmittedCommand::Runtime(command)))
            }
            SessionCommand::SetModel(model_id) => self.handle_model_selection(model_id),
            command @ SessionCommand::SetExpertAllowedModels { .. } => {
                Ok(Some(SubmittedCommand::Runtime(command)))
            }
            SessionCommand::ToggleFastMode => Ok(Some(SubmittedCommand::Runtime(
                SessionCommand::ToggleFastMode,
            ))),
            SessionCommand::SetFastMode(tier) => Ok(Some(SubmittedCommand::Runtime(
                SessionCommand::SetFastMode(tier),
            ))),
            SessionCommand::SetReasoningEffort(effort) => {
                Ok(Some(self.set_reasoning_effort_command(effort)))
            }
            SessionCommand::SetPermissionMode(mode) => {
                Ok(Some(self.set_permission_mode_command(mode)))
            }
            SessionCommand::SetFakeClient(client) => Ok(Some(SubmittedCommand::Runtime(
                SessionCommand::SetFakeClient(client),
            ))),
            SessionCommand::Compact => Ok(Some(SubmittedCommand::Runtime(SessionCommand::Compact))),
            SessionCommand::ShowHistoryTree => Ok(Some(SubmittedCommand::Runtime(
                SessionCommand::ShowHistoryTree,
            ))),
            SessionCommand::Undo => Ok(Some(SubmittedCommand::Runtime(SessionCommand::Undo))),
            SessionCommand::Redo => Ok(Some(SubmittedCommand::Runtime(SessionCommand::Redo))),
            command @ (SessionCommand::NavigateHistory { .. }
            | SessionCommand::SelectHistoryEntry { .. }) => {
                Ok(Some(SubmittedCommand::Runtime(command)))
            }
            SessionCommand::ResumeSession(session_id) => {
                self.session_resume_pending = true;
                self.state
                    .show_toast(self.state.t("runtime.resuming_session"), ToastKind::Info);
                Ok(Some(SubmittedCommand::Runtime(
                    SessionCommand::ResumeSession(session_id),
                )))
            }
            SessionCommand::RenameSession(title) => Ok(Some(SubmittedCommand::Runtime(
                SessionCommand::RenameSession(title),
            ))),
            SessionCommand::NewSession => {
                Ok(Some(SubmittedCommand::Runtime(SessionCommand::NewSession)))
            }
            SessionCommand::ViewChild {
                navigation,
                anchor_child_session_id,
            } => {
                if navigation == SharedChildNavigation::List {
                    self.show_child_members_dialog()?;
                    Ok(Some(SubmittedCommand::LocalOnly))
                } else if navigation == SharedChildNavigation::Toggle
                    && self.state.transcript_view.is_child()
                {
                    self.state.restore_parent_timeline_view();
                    Ok(Some(SubmittedCommand::Runtime(SessionCommand::ViewParent)))
                } else {
                    let navigation = if navigation == SharedChildNavigation::Toggle {
                        SharedChildNavigation::First
                    } else {
                        navigation
                    };
                    Ok(Some(SubmittedCommand::Runtime(SessionCommand::ViewChild {
                        navigation,
                        anchor_child_session_id,
                    })))
                }
            }
            SessionCommand::ViewParent => {
                if self.state.transcript_view.is_child() {
                    self.state.restore_parent_timeline_view();
                }
                Ok(Some(SubmittedCommand::Runtime(SessionCommand::ViewParent)))
            }
            SessionCommand::ToggleMcpServer(server_name) => Ok(Some(SubmittedCommand::Runtime(
                SessionCommand::ToggleMcpServer(server_name),
            ))),
            SessionCommand::CancelQueuedPrompt(submission_id) => Ok(Some(
                SubmittedCommand::Runtime(SessionCommand::CancelQueuedPrompt(submission_id)),
            )),
            SessionCommand::Interrupt => {
                Ok(Some(SubmittedCommand::Runtime(SessionCommand::Interrupt)))
            }
        }
    }

    fn handle_language_command(&mut self, value: Option<String>) -> SubmittedCommand {
        if let Some(value) = value {
            if let Some(language) = Language::parse(&value) {
                self.apply_language_selection(language);
            } else {
                self.push_command_notice(self.state.t("parse.unsupported_language"));
            }
        } else {
            let items = [
                DialogItem::new("en", "English", None),
                DialogItem::new("zh-CN", "简体中文", None),
            ];
            let mut dialog = DialogState::new(
                DialogKind::LanguagePicker,
                self.state.t("language.select"),
                None,
                items.into_iter().collect(),
            );
            dialog.selected = match self.state.language() {
                Language::En => 0,
                Language::ZhCn => 1,
            };
            self.state.open_dialog(dialog);
        }
        SubmittedCommand::LocalOnly
    }

    fn apply_language_selection(&mut self, language: Language) {
        self.state.set_language(Some(language));
        if let Err(error) = TuiPreferences::update_in_dir(&self.preferences_dir, |prefs| {
            prefs.language = Some(language.id().to_string());
        }) {
            tracing::warn!(%error, "failed to save language preference");
            self.state
                .show_toast(self.state.t("runtime.language_not_saved"), ToastKind::Error);
        }
    }

    fn handle_display_command(&mut self, mode: DisplayMode) -> Result<Option<SubmittedCommand>> {
        self.apply_display_mode(mode);
        Ok(Some(SubmittedCommand::LocalOnly))
    }

    fn apply_display_mode(&mut self, mode: DisplayMode) {
        self.state.set_display_mode(mode);
        if let Err(error) = TuiPreferences::update_in_dir(&self.preferences_dir, |prefs| {
            prefs.display = mode;
            prefs.thoughts_display = mode.thoughts();
            prefs.tools_display = mode.tools();
        }) {
            tracing::warn!(%error, "failed to save display preference");
            self.state.show_toast(
                self.state.t("runtime.preference_not_saved"),
                ToastKind::Info,
            );
        }
    }

    fn handle_panel_command(&mut self, mode: PanelMode) -> SubmittedCommand {
        if self.state.is_side {
            self.side.panel_request = Some(mode);
            return SubmittedCommand::LocalOnly;
        }
        if self.side.show_stats(mode) {
            return SubmittedCommand::LocalOnly;
        }
        match mode {
            PanelMode::Toggle => self.state.toggle_sidebar(),
            PanelMode::Visible => self.state.set_sidebar_preference(false, true),
            PanelMode::Hidden => self.state.set_sidebar_preference(true, false),
        }
        self.persist_sidebar_preference();
        SubmittedCommand::LocalOnly
    }

    fn persist_sidebar_preference(&mut self) {
        if let Err(error) = TuiPreferences::update_in_dir(&self.preferences_dir, |prefs| {
            prefs.sidebar_hidden = self.state.sidebar_hidden;
            prefs.sidebar_forced_open = self.state.sidebar_forced_open;
            prefs.sidebar_size = self.state.skin.panel.preferred;
        }) {
            tracing::warn!(%error, "failed to save TUI preferences");
            self.state.show_toast(
                self.state.t("runtime.preference_not_saved"),
                ToastKind::Info,
            );
        }
    }

    fn handle_transcript_scrollbar_command(
        &mut self,
        mode: TranscriptScrollbarMode,
    ) -> SubmittedCommand {
        let visible = match mode {
            TranscriptScrollbarMode::Toggle => !self.state.transcript_scrollbar_visible,
            TranscriptScrollbarMode::Visible => true,
            TranscriptScrollbarMode::Hidden => false,
        };
        self.state.set_transcript_scrollbar_visible(visible);
        if let Err(error) = TuiPreferences::update_in_dir(&self.preferences_dir, |prefs| {
            prefs.transcript_scrollbar_visible = visible;
        }) {
            tracing::warn!(%error, "failed to save transcript scrollbar preference");
            self.state.show_toast(
                self.state.t("runtime.preference_not_saved"),
                ToastKind::Info,
            );
        }
        SubmittedCommand::LocalOnly
    }

    fn handle_theme_command(&mut self, command: ThemeCommand) -> SubmittedCommand {
        match command {
            ThemeCommand::Show => self.show_theme_dialog(),
            ThemeCommand::Set(theme) => self.apply_theme_selection(&theme),
        }
        SubmittedCommand::LocalOnly
    }

    fn handle_redact_command(&mut self) -> SubmittedCommand {
        match self.toggle_redact_switch() {
            Ok(enabled) => {
                let key = if enabled {
                    "runtime.redact_saved_on"
                } else {
                    "runtime.redact_saved_off"
                };
                self.state.show_toast(self.state.t(key), ToastKind::Info);
            }
            Err(error) => {
                tracing::warn!(%error, "failed to persist redaction switch");
                let message = self.state.t_fmt(
                    "runtime.redact_switch_failed",
                    &[("error", &format!("{error:#}"))],
                );
                self.state.show_toast(message, ToastKind::Error);
            }
        }
        SubmittedCommand::LocalOnly
    }

    fn handle_fake_command(&mut self, command: FakeCommand) -> SubmittedCommand {
        match command {
            FakeCommand::Show => {
                self.show_fake_dialog();
                SubmittedCommand::LocalOnly
            }
            FakeCommand::Set(client) => self.apply_fake_selection(client),
        }
    }

    fn current_route_fast_modes(&self) -> Vec<crate::model::service_tier::FastModeTier> {
        let Some(config_path) = self.config_path.as_deref() else {
            return Vec::new();
        };
        let Ok(config) = crate::configuration::AppConfig::load_from_path(config_path) else {
            return Vec::new();
        };
        let active = config.active_route();
        let selected = self.selected_model_id();
        let (provider, model) = selected
            .split_once('/')
            .unwrap_or((active.provider.as_str(), selected));
        config
            .runtime_catalog
            .route(provider, model)
            .map(crate::model::service_tier::available_fast_modes)
            .unwrap_or_default()
    }

    pub(super) fn fast_picker(&self) -> DialogState {
        let current = self
            .queued_settings()
            .find_map(|command| match command {
                SessionSetting::SetFastMode(tier) => {
                    Some(tier.map(|tier| tier.as_str()).unwrap_or("off"))
                }
                _ => None,
            })
            .or(self.state.fast_mode_tier.as_deref())
            .unwrap_or("off");
        let tiers = self.current_route_fast_modes();
        let mut items = vec![DialogItem::new(
            "off",
            self.state.t("runtime.fast_mode_off"),
            Some(self.state.t("runtime.fast_mode_off_desc")),
        )];
        if tiers.contains(&crate::model::service_tier::FastModeTier::Fast) {
            items.push(DialogItem::new(
                "fast",
                self.state.t("runtime.fast_mode_fast"),
                Some(self.state.t("runtime.fast_mode_fast_desc")),
            ));
        }
        if tiers.contains(&crate::model::service_tier::FastModeTier::Ultrafast) {
            items.push(DialogItem::new(
                "ultrafast",
                self.state.t("runtime.fast_mode_ultrafast"),
                Some(self.state.t("runtime.fast_mode_ultrafast_desc")),
            ));
        }
        let mut dialog = DialogState::new(
            DialogKind::FastPicker,
            self.state.t("runtime.select_fast_mode"),
            Some(self.state.t("runtime.choose_fast_mode")),
            items,
        );
        dialog.selected = dialog
            .items
            .iter()
            .position(|item| item.id == current)
            .unwrap_or_default();
        dialog
    }

    fn show_fast_dialog(&mut self) {
        let dialog = self.fast_picker();
        self.state.open_dialog(dialog);
    }

    fn show_fake_dialog(&mut self) {
        let current = self
            .queued_settings()
            .find_map(|command| match command {
                SessionSetting::SetFakeClient(client) => Some(*client),
                _ => None,
            })
            .unwrap_or(self.state.fake_client)
            .map(|client| client.as_str())
            .unwrap_or("off");
        let items = vec![
            DialogItem::new(
                "off",
                self.state.t("runtime.fake_mode_off"),
                Some(self.state.t("runtime.fake_mode_off_desc")),
            ),
            DialogItem::new(
                "auto",
                self.state.t("runtime.fake_mode_auto"),
                Some(self.state.t("runtime.fake_mode_auto_desc")),
            ),
            DialogItem::new(
                "codex",
                "Codex",
                Some(self.state.t("runtime.fake_mode_codex_desc")),
            ),
            DialogItem::new(
                "anthropic",
                "Anthropic",
                Some(self.state.t("runtime.fake_mode_anthropic_desc")),
            ),
        ];
        let mut dialog = DialogState::new(
            DialogKind::FakePicker,
            self.state.t("runtime.select_fake"),
            Some(self.state.t("runtime.choose_fake")),
            items,
        );
        dialog.selected = dialog
            .items
            .iter()
            .position(|item| item.id == current)
            .unwrap_or_default();
        self.state.open_dialog(dialog);
    }

    fn apply_fake_selection(
        &mut self,
        client: Option<crate::model::fake::FakeClient>,
    ) -> SubmittedCommand {
        SubmittedCommand::Runtime(SessionCommand::SetFakeClient(client))
    }

    fn theme_items(&self) -> Vec<DialogItem> {
        ensure_bundled_themes(&self.preferences_dir);
        let mut items = vec![
            DialogItem::new("dark", "Letcode Dark", None),
            DialogItem::new("plain", "Plain", None),
            DialogItem::new("glass", "Glass", None),
            DialogItem::new("wireframe", "Wireframe", None),
            DialogItem::new("rainbow", "Rainbow", None),
            DialogItem::new("light", "Letcode Light", None),
        ];
        for custom in discover_custom_themes(&self.preferences_dir) {
            items.push(DialogItem::new(custom.id, custom.label, None));
        }
        items
    }

    fn show_theme_dialog(&mut self) {
        self.theme_preview_original = Some((self.state.theme_id.clone(), self.state.custom_theme));
        let items = self.theme_items();
        let mut dialog = DialogState::new(
            DialogKind::ThemePicker,
            self.state.t("runtime.select_theme"),
            Some(self.state.t("runtime.choose_palette")),
            items,
        );
        dialog.selected = dialog
            .items
            .iter()
            .position(|item| item.id == self.state.theme_id)
            .unwrap_or_default();
        self.state.open_dialog(dialog);
    }

    fn apply_theme_selection(&mut self, theme_id: &str) {
        self.theme_preview_original = None;
        if !self.activate_theme(theme_id) {
            return;
        }
        if let Err(error) = TuiPreferences::update_in_dir(&self.preferences_dir, |prefs| {
            prefs.theme = self.state.theme_id.clone();
        }) {
            tracing::warn!(%error, "failed to save TUI preferences");
            self.state
                .show_toast(self.state.t("runtime.theme_not_saved"), ToastKind::Info);
        }
    }

    fn activate_theme(&mut self, theme_id: &str) -> bool {
        let Some(id) = normalize_theme_id(theme_id) else {
            self.state.show_toast(
                self.state
                    .t_fmt("runtime.invalid_theme", &[("theme", theme_id)]),
                ToastKind::Error,
            );
            return false;
        };
        if let Some(builtin) = ThemeName::parse(&id) {
            self.state.set_theme_name(builtin);
            return true;
        }
        ensure_bundled_themes(&self.preferences_dir);
        match load_custom_theme(&self.preferences_dir, &id) {
            Ok(palette) => {
                self.state.set_active_theme(id, Some(palette));
                true
            }
            Err(error) => {
                tracing::warn!(%error, theme = %id, "failed to load custom theme");
                self.state.show_toast(
                    self.state
                        .t_fmt("runtime.load_theme_failed", &[("theme", &id)]),
                    ToastKind::Error,
                );
                false
            }
        }
    }

    fn preview_selected_theme(&mut self) {
        let theme_id = self.state.dialog().and_then(|dialog| {
            (dialog.kind == DialogKind::ThemePicker)
                .then(|| dialog.selected_item())
                .flatten()
                .map(|item| item.id.clone())
        });
        if let Some(theme_id) = theme_id {
            let _ = self.activate_theme(&theme_id);
        }
    }

    fn cancel_theme_preview(&mut self) -> bool {
        if !self
            .state
            .dialog()
            .is_some_and(|dialog| dialog.kind == DialogKind::ThemePicker)
        {
            return false;
        }
        if let Some((theme_id, custom_theme)) = self.theme_preview_original.take() {
            self.state.set_active_theme(theme_id, custom_theme);
        }
        self.state.close_dialog();
        true
    }
}

// ── 对话框分派、模型与选择 ─────────────────────
impl TuiRuntime {
    pub(super) fn permission_picker(&self) -> DialogState {
        let items = vec![
            DialogItem::new(
                "safe",
                self.state.t("permission.mode_safe"),
                Some(self.state.t("permission.desc_safe")),
            ),
            DialogItem::new(
                "default",
                self.state.t("permission.mode_default"),
                Some(self.state.t("permission.desc_default")),
            ),
            DialogItem::new(
                "auto",
                self.state.t("permission.mode_auto"),
                Some(self.state.t("permission.desc_auto")),
            ),
            DialogItem::new(
                "yolo",
                self.state.t("permission.mode_yolo"),
                Some(self.state.t("permission.desc_yolo")),
            ),
        ];
        let mut dialog = DialogState::new(
            DialogKind::PermissionPicker,
            self.state.t("permission.title"),
            Some(self.state.t("permission.subtitle")),
            items,
        );
        let pending = self.queued_settings().find_map(|command| match command {
            SessionSetting::SetPermissionMode(mode) => Some(mode.as_str()),
            _ => None,
        });
        dialog.selected = match pending.unwrap_or(&self.state.permission_mode_label) {
            "safe" => 0,
            "auto" => 2,
            "yolo" => 3,
            _ => 1,
        };
        dialog
    }

    fn show_permission_dialog(&mut self) -> Result<Option<SubmittedCommand>> {
        let dialog = self.permission_picker();
        self.state.open_dialog(dialog);
        Ok(Some(SubmittedCommand::LocalOnly))
    }

    fn start_session_delete(&mut self, session_id: String) {
        if self.session_delete_rx.is_some() {
            return;
        }
        self.state
            .show_toast(self.state.t("runtime.deleting_session"), ToastKind::Info);
        if self.state.session_id.as_deref() == Some(&session_id) {
            if let Some(handle) = self.manager.get(&session_id)
                && Some(handle.instance_id()) == self.displayed_instance
            {
                if let Err(error) = handle.delete_and_replace() {
                    self.show_delete_error(&error.to_string());
                }
            } else {
                self.show_delete_error(&self.state.t("runtime.session_engine_unavailable"));
            }
            return;
        }
        let (tx, rx) = mpsc::unbounded_channel();
        self.session_delete_rx = Some(rx);
        let manager = self.manager.clone();
        std::thread::spawn(move || {
            let outcome = match manager.delete_history(&session_id) {
                Ok(_) => SessionDeleteOutcome::Deleted {
                    session_id,
                    sessions: session_picker::list_sessions(&manager)
                        .map_err(|error| format!("{error:#}")),
                },
                Err(error) => SessionDeleteOutcome::Failed(format!("{error:#}")),
            };
            let _ = tx.send(outcome);
        });
    }

    fn session_deleted(&mut self, id: &str) {
        self.forget_session_draft(id);
        self.session_summaries
            .retain(|session| session.session_id != id);
        if let Some(scope) = self
            .state
            .dialog()
            .filter(|dialog| dialog.kind == DialogKind::SessionPicker)
            .map(|dialog| dialog.session_scope)
        {
            let items = self.session_rows(&self.session_summaries, scope);
            if let Some(dialog) = self.state.dialog_mut() {
                dialog.replace_items(items);
            }
        }
        self.state
            .show_toast(self.state.t("runtime.session_deleted"), ToastKind::Info);
    }

    fn show_delete_error(&mut self, error: &str) {
        let message = self
            .state
            .t_fmt("runtime.session_delete_failed", &[("error", error)]);
        self.state.show_toast(message, ToastKind::Error);
    }

    fn poll_session_delete(&mut self) {
        let Some(rx) = self.session_delete_rx.as_mut() else {
            return;
        };
        match rx.try_recv() {
            Ok(SessionDeleteOutcome::Deleted {
                session_id,
                sessions,
            }) => {
                self.session_delete_rx = None;
                let refresh = sessions.map(|sessions| self.session_summaries = sessions);
                self.session_deleted(&session_id);
                if let Err(error) = refresh {
                    let message = self
                        .state
                        .t_fmt("runtime.failed_list_sessions", &[("error", &error)]);
                    self.state.show_toast(
                        format!("{} · {message}", self.state.t("runtime.session_deleted")),
                        ToastKind::Error,
                    );
                }
            }
            Ok(SessionDeleteOutcome::Failed(error)) => {
                self.session_delete_rx = None;
                self.show_delete_error(&error);
            }
            Err(mpsc::error::TryRecvError::Empty) => {}
            Err(mpsc::error::TryRecvError::Disconnected) => {
                self.session_delete_rx = None;
                self.state.show_toast(
                    self.state.t("runtime.session_delete_worker_stopped"),
                    ToastKind::Error,
                );
            }
        }
    }

    fn handle_dialog_accept(&mut self) -> Result<Option<SessionCommand>> {
        if self
            .state
            .dialog()
            .is_some_and(|dialog| dialog.kind == DialogKind::ConfigEditor)
        {
            return self.accept_config_selection();
        }
        if let Some(dialog) = self.state.dialog()
            && dialog.kind == DialogKind::SessionRename
        {
            let title = dialog
                .query
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            if title.is_empty() {
                self.state
                    .show_toast(self.state.t("dialog.rename_empty"), ToastKind::Info);
                return Ok(None);
            }
            self.state.close_dialog();
            return Ok(Some(SessionCommand::RenameSession(title)));
        }

        let Some((kind, selected)) = self.state.dialog().and_then(|dialog| {
            dialog
                .selected_item()
                .cloned()
                .map(|item| (dialog.kind.clone(), item))
        }) else {
            self.state.close_dialog();
            return Ok(None);
        };

        match kind {
            DialogKind::ModelPicker => {
                self.state.close_dialog();
                self.handle_backend_session_command(SessionCommand::SetModel(selected.id))
                    .map(|command| match command {
                        Some(SubmittedCommand::Runtime(command)) => Some(command),
                        Some(SubmittedCommand::LocalOnly) | None => None,
                    })
            }
            DialogKind::AgentPicker => {
                self.show_expert_model_dialog(selected.id)?;
                Ok(None)
            }
            DialogKind::ExpertModelPicker(agent_name) => {
                let dialog = self.state.dialog().expect("open expert picker");
                let changed_toggle = |id, initial| {
                    dialog
                        .items
                        .iter()
                        .find(|item| item.id == id)
                        .and_then(|item| (item.checked != initial).then_some(item.checked))
                };
                let fallback_to_main = dialog
                    .historian_fallback_initial
                    .and_then(|initial| changed_toggle(model_dialog::HISTORIAN_FALLBACK, initial));
                let follow_main = changed_toggle(
                    model_dialog::EXPERT_FOLLOW_MAIN,
                    dialog.expert_follow_main_initial,
                );
                let previous = self
                    .available_experts
                    .iter()
                    .find(|expert| expert.agent_name == agent_name)
                    .map(|expert| self.expert_allowed_models(expert))
                    .unwrap_or_default();
                let model_ids = previous
                    .iter()
                    .filter(|id| {
                        !dialog
                            .items
                            .iter()
                            .any(|item| &item.id == *id && !item.checked)
                    })
                    .cloned()
                    .chain(
                        dialog
                            .items
                            .iter()
                            .filter(|item| {
                                item.checked
                                    && model_dialog::is_expert_model_item(item)
                                    && !previous.contains(&item.id)
                            })
                            .map(|item| item.id.clone()),
                    )
                    .collect();
                let query = dialog.expert_primary_query.clone().unwrap_or_default();
                let selected_agent = dialog.expert_primary_selected_agent.clone();
                self.show_agents_dialog_with_state(query, selected_agent);
                Ok(Some(SessionCommand::SetExpertAllowedModels {
                    agent_name,
                    model_ids,
                    fallback_to_main,
                    follow_main,
                }))
            }
            DialogKind::ConfigEditor => unreachable!(),
            DialogKind::PermissionPicker => {
                self.state.close_dialog();
                let mode = match selected.id.as_str() {
                    "safe" => PermissionMode::Safe,
                    "auto" => PermissionMode::Auto,
                    "yolo" => PermissionMode::Yolo,
                    _ => PermissionMode::Default,
                };
                Ok(Some(SessionCommand::SetPermissionMode(mode)))
            }
            DialogKind::ReasoningPicker => {
                self.state.close_dialog();
                let effort = model_catalog::parse_catalog_reasoning_effort(&selected.id);
                match self.set_reasoning_effort_command(effort) {
                    SubmittedCommand::LocalOnly => Ok(None),
                    SubmittedCommand::Runtime(command) => Ok(Some(command)),
                }
            }
            DialogKind::DisplayPicker => {
                self.state.close_dialog();
                let mode = DisplayMode::parse(&selected.id)
                    .expect("display picker items should use valid ids");
                self.apply_display_mode(mode);
                Ok(None)
            }
            DialogKind::ThemePicker => {
                self.state.close_dialog();
                self.apply_theme_selection(&selected.id);
                Ok(None)
            }
            DialogKind::FastPicker => {
                self.state.close_dialog();
                let tier = if selected.id == "off" {
                    Some(None)
                } else {
                    crate::model::service_tier::FastModeTier::parse(&selected.id).map(Some)
                };
                let Some(tier) = tier else {
                    return Ok(None);
                };
                Ok(Some(SessionCommand::SetFastMode(tier)))
            }
            DialogKind::FakePicker => {
                self.state.close_dialog();
                let client = crate::model::fake::FakeClient::parse(&selected.id);
                match self.apply_fake_selection(client) {
                    SubmittedCommand::LocalOnly => Ok(None),
                    SubmittedCommand::Runtime(command) => Ok(Some(command)),
                }
            }
            DialogKind::ChildPicker => {
                self.state.close_dialog();
                if self.state.session_id.as_deref() == Some(selected.id.as_str()) {
                    self.state.restore_parent_timeline_view();
                    Ok(Some(SessionCommand::ViewParent))
                } else {
                    Ok(Some(SessionCommand::ViewChild {
                        navigation: SharedChildNavigation::Session(selected.id),
                        anchor_child_session_id: None,
                    }))
                }
            }
            DialogKind::SessionPicker => {
                self.state.close_dialog();
                Ok(Some(SessionCommand::ResumeSession(selected.id)))
            }
            DialogKind::SessionRename => {
                unreachable!("session rename is handled before selection")
            }
            DialogKind::SessionDeleteConfirm => {
                self.state.close_dialog();
                if selected.id == SESSION_DELETE_CANCEL_ID {
                    return Ok(None);
                }
                self.start_session_delete(selected.id);
                Ok(None)
            }
            DialogKind::HistoryTree => {
                if selected.detail_only {
                    if let Some(dialog) = self.state.dialog_mut() {
                        dialog.detail_focused = selected.history_detail.is_some();
                    }
                    return Ok(None);
                }
                if self.history_navigation_is_unavailable() {
                    self.state.close_dialog();
                    self.state.show_toast(
                        "History navigation is unavailable while work is pending",
                        ToastKind::Info,
                    );
                    return Ok(None);
                }
                self.state.close_dialog();
                Ok(Some(SessionCommand::SelectHistoryEntry {
                    entry_id: selected.id,
                }))
            }
            DialogKind::ContextPicker => {
                let detail_focused = self
                    .state
                    .dialog()
                    .is_some_and(|dialog| dialog.detail_focused);
                if !detail_focused
                    && self.state.active_context_open_detail().is_some()
                    && let Some(dialog) = self.state.dialog_mut()
                {
                    dialog.detail_focused = true;
                    dialog.detail_scroll = 0;
                }
                Ok(None)
            }
            DialogKind::LanguagePicker => {
                let language = match selected.id.as_str() {
                    "zh-CN" => Language::ZhCn,
                    _ => Language::En,
                };
                self.apply_language_selection(language);
                self.state.close_dialog();
                Ok(None)
            }
            DialogKind::SkillPicker => {
                let attached = self.state.add_composer_skill(selected.id);
                self.state.close_dialog();
                if !attached {
                    self.show_toast(
                        self.state.t("runtime.skill_already_attached"),
                        ToastKind::Info,
                    );
                }
                Ok(None)
            }
            DialogKind::McpPicker => {
                self.show_mcp_tools_dialog(selected.id);
                Ok(None)
            }
            DialogKind::Help | DialogKind::McpToolsPicker | DialogKind::UsageStats => Ok(None),
        }
    }

    fn notify_context_dialog_issue(&mut self, summary: &str, detail: &str) {
        self.show_toast(summary, ToastKind::Error);
        tracing::warn!(%summary, %detail, "context dialog issue");
    }

    fn sync_context_inspector_preview(&mut self) {
        let Some(dialog) = self.state.dialog() else {
            return;
        };
        if dialog.kind != DialogKind::ContextPicker {
            return;
        }

        let selected_id = dialog.selected_item().map(|item| item.id.clone());
        let Some(selected_id) = selected_id else {
            self.state.open_context_detail(None);
            return;
        };

        let Some(target) = parse_context_dialog_target(&selected_id) else {
            self.state.open_context_detail(None);
            self.notify_context_dialog_issue(
                &self.state.t("runtime.context_item_unavailable"),
                "Refresh context and try again",
            );
            return;
        };

        if !context_detail_available(self.state.active_context(), &target) {
            self.state.open_context_detail(None);
            self.notify_context_dialog_issue(
                &self.state.t("runtime.context_item_unavailable"),
                "Refresh context and try again",
            );
            return;
        }

        self.state.open_context_detail(Some(target));
    }

    fn set_permission_mode_command(&mut self, mode: PermissionMode) -> SubmittedCommand {
        SubmittedCommand::Runtime(SessionCommand::SetPermissionMode(mode))
    }

    fn toggle_persistent_command(&mut self) -> SubmittedCommand {
        let efforts = self.active_reasoning_efforts();
        let persistent = ModelReasoningEffort::Custom("persistent".into());
        let enabled = self
            .current_reasoning_effort()
            .is_some_and(|effort| effort.as_str() == persistent.as_str());
        if !enabled || !efforts.iter().any(|e| e.as_str() == persistent.as_str()) {
            return self.set_reasoning_effort_command(persistent);
        }
        let previous = self.effort_before_persistent.get(self.selected_model_id());
        let Some(effort) = previous
            .filter(|old| efforts.iter().any(|effort| effort.as_str() == old.as_str()))
            .or_else(|| {
                efforts
                    .iter()
                    .find(|effort| effort.as_str() != "persistent")
            })
        else {
            self.push_command_notice(self.state.t("runtime.no_configurable_reasoning"));
            return SubmittedCommand::LocalOnly;
        };
        SubmittedCommand::Runtime(SessionCommand::SetReasoningEffort(effort.clone()))
    }

    fn set_reasoning_effort_command(&mut self, effort: ModelReasoningEffort) -> SubmittedCommand {
        let efforts = self.active_reasoning_efforts();
        if efforts.is_empty() {
            self.push_command_notice(self.state.t("runtime.no_configurable_reasoning"));
            return SubmittedCommand::LocalOnly;
        }
        if !efforts
            .iter()
            .any(|supported| supported.as_str() == effort.as_str())
        {
            self.push_command_notice(self.state.t_fmt(
                "runtime.reasoning_unsupported",
                &[
                    ("model", self.selected_model_id()),
                    ("effort", reasoning_effort_config_label(&effort)),
                ],
            ));
            return SubmittedCommand::LocalOnly;
        }
        SubmittedCommand::Runtime(self.reasoning_effort_command(effort))
    }

    fn reasoning_effort_command(&mut self, effort: ModelReasoningEffort) -> SessionCommand {
        if effort.as_str() == "persistent" {
            let current = self
                .current_reasoning_effort()
                .unwrap_or(ModelReasoningEffort::None);
            if current.as_str() != "persistent" {
                self.effort_before_persistent
                    .insert(self.selected_model_id().to_owned(), current);
            }
        }
        SessionCommand::SetReasoningEffort(effort)
    }

    fn cycle_reasoning_effort_command(&mut self) -> Option<SessionCommand> {
        let efforts = self.active_reasoning_efforts();
        let Some(next) = next_reasoning_effort(&efforts, self.current_reasoning_effort()) else {
            self.push_command_notice(self.state.t("runtime.no_configurable_reasoning"));
            return None;
        };
        Some(self.reasoning_effort_command(next))
    }

    fn active_reasoning_efforts(&self) -> Vec<ModelReasoningEffort> {
        let selected = self.selected_model_id();
        self.available_models
            .iter()
            .find(|model| model.id == selected)
            .map(|model| model.reasoning_efforts.clone())
            .unwrap_or_default()
    }

    fn current_reasoning_effort(&self) -> Option<ModelReasoningEffort> {
        let pending = self.queued_settings().find_map(|command| match command {
            SessionSetting::SetReasoningEffort(effort) => Some(effort.clone()),
            _ => None,
        });
        match pending.or_else(|| {
            self.state
                .reasoning_effort_label
                .as_deref()
                .filter(|label| *label != "off")
                .map(model_catalog::parse_catalog_reasoning_effort)
        }) {
            Some(ModelReasoningEffort::None) | None => None,
            Some(effort) => Some(effort),
        }
    }

    fn push_command_notice(&mut self, message: impl Into<String>) {
        self.state.show_toast(message.into(), ToastKind::Info);
    }

    fn selected_slash_command(&self) -> Option<SlashCommandEntry> {
        let matches = matching_completion_commands(&self.state);
        matches
            .get(
                self.state
                    .slash_panel_selected
                    .min(matches.len().saturating_sub(1)),
            )
            .copied()
    }

    fn select_next_slash_command(&mut self) {
        let matches = matching_completion_commands(&self.state);
        if matches.is_empty() {
            self.state.slash_panel_selected = 0;
            return;
        }

        self.state.slash_panel_selected = (self.state.slash_panel_selected + 1) % matches.len();
    }

    fn select_previous_slash_command(&mut self) {
        let matches = matching_completion_commands(&self.state);
        if matches.is_empty() {
            self.state.slash_panel_selected = 0;
            return;
        }

        self.state.slash_panel_selected = if self.state.slash_panel_selected == 0 {
            matches.len().saturating_sub(1)
        } else {
            self.state.slash_panel_selected.saturating_sub(1)
        };
    }

    fn accept_selected_slash_command(&mut self) {
        if let Some(selected) = self.selected_slash_command() {
            self.state
                .replace_input_preserving_undo(selected.insert_text);
        }
    }

    fn handle_transcript_click(&mut self, col: u16, row: u16, activate_link: bool) {
        match self.state.transcript_click_target(col, row) {
            Some(TranscriptClickTarget::OpenUrl(url)) if activate_link => {
                if let Err(error) = super::transcript_ratatui::open_hyperlink_url(&url) {
                    self.show_toast(
                        self.state
                            .t_fmt("runtime.failed_open_link", &[("error", &error.to_string())]),
                        ToastKind::Error,
                    );
                }
            }
            Some(TranscriptClickTarget::OpenUrl(_)) => {}
            Some(TranscriptClickTarget::TurnProcess(index)) if !activate_link => {
                self.state.toggle_turn_process(index, Instant::now());
            }
            Some(TranscriptClickTarget::ToolGroup(first)) if !activate_link => {
                self.state.toggle_tool_group(&first, row);
            }
            Some(TranscriptClickTarget::ToolCard(call_id)) if !activate_link => {
                self.state.toggle_tool_output_at(&call_id, row);
            }
            Some(TranscriptClickTarget::ReasoningCard(uid)) if !activate_link => {
                self.state.toggle_reasoning_display(uid);
            }
            Some(
                TranscriptClickTarget::ToolGroup(_)
                | TranscriptClickTarget::TurnProcess(_)
                | TranscriptClickTarget::ToolCard(_)
                | TranscriptClickTarget::ReasoningCard(_),
            )
            | None => {}
        }
    }

    fn handle_scrollbar_drag_start(&mut self, column: u16, row: u16) {
        let area = self.state.last_scrollbar_area;
        if column < area.x || column >= area.right() || row < area.y || row >= area.bottom() {
            return;
        }
        let track_row = usize::from(row - area.y);
        let Some(geometry) = self.state.transcript_scrollbar() else {
            return;
        };
        if !geometry.contains_row(track_row) {
            return;
        }
        self.state.transcript_scrollbar_drag = Some(geometry.grab_offset(track_row));
    }

    fn handle_scrollbar_drag_move(&mut self, row: u16) {
        let Some(grab) = self.state.transcript_scrollbar_drag else {
            return;
        };
        let area = self.state.last_scrollbar_area;
        let Some(geometry) = self.state.transcript_scrollbar() else {
            return;
        };
        let track_row = usize::from(row.saturating_sub(area.y));
        let position = geometry.position_for_grab(track_row, grab);
        self.state.scroll_transcript_to_top_row(position);
    }

    fn handle_selection_start(&mut self, col: u16, row: u16) {
        // 落在 transcript 内容区外不开始选择；点击空白/spacer 也返回 None
        if let Some(anchor) = self.state.map_mouse_to_anchor(col, row) {
            self.state.text_selection = Some(super::state::TextSelection {
                start: anchor.clone(),
                end: anchor,
            });
            self.state.selection_in_progress = true;
            self.state.selection_dragged = false;
            self.state.selection_last_mouse = Some((col, row));
        } else {
            // 在 transcript 外点击：清除现有选择，避免残留高亮
            self.state.text_selection = None;
            self.state.selection_in_progress = false;
            self.state.selection_dragged = false;
            self.state.selection_last_mouse = self
                .state
                .transcript_render_cache
                .folding()
                .then_some((col, row));
        }
    }

    fn handle_selection_drag(&mut self, col: u16, row: u16) {
        if !self.state.selection_in_progress {
            return;
        }
        self.state.selection_last_mouse = Some((col, row));
        if let Some(anchor) = self.state.map_mouse_to_anchor(col, row) {
            let anchor_changed = self
                .state
                .text_selection
                .as_ref()
                .is_some_and(|selection| selection.end != anchor);
            if anchor_changed {
                self.state.selection_dragged = true;
                if let Some(selection) = &mut self.state.text_selection {
                    selection.end = anchor;
                }
            }
        }
    }

    fn handle_selection_end(&mut self, col: u16, row: u16, activate_link: bool) {
        let dragged = self.state.selection_dragged;
        if dragged {
            self.handle_selection_drag(col, row);
        }
        self.state.selection_in_progress = false;
        self.state.selection_dragged = false;
        self.state.selection_last_mouse = None;
        // 抛弃零宽选择（单击未拖动），避免接管 Ctrl+C 复制语义且无视觉反馈
        if let Some(selection) = &self.state.text_selection
            && selection.start == selection.end
        {
            self.state.text_selection = None;
        }
        if !dragged {
            self.handle_transcript_click(col, row, activate_link);
        }
    }

    /// 拖拽选择期间，鼠标停留在 transcript 顶/底边缘时自动滚动并扩展选择终点。
    /// 在每帧 Tick 调用一次，约 30fps。
    fn tick_selection_autoscroll(&mut self) {
        if !self.state.selection_in_progress {
            return;
        }
        let Some((col, row)) = self.state.selection_last_mouse else {
            return;
        };
        let area = self.state.last_transcript_area;
        if area.height == 0 {
            return;
        }
        // 边缘触发带：顶部/底部 2 行内。鼠标被拖到 area 之外（row < top 或 >= bottom）
        // 也视为边缘，以便继续选择刚被滚动露出的内容。
        const EDGE_BAND: u16 = 2;
        let band = EDGE_BAND.min(area.height);

        let scrolled_up = row < area.top() + band;
        let scrolled_down = row >= area.bottom().saturating_sub(band);
        if scrolled_up {
            self.state.scroll_transcript_up(1);
        } else if scrolled_down {
            self.state.scroll_transcript_down(1);
        } else {
            return;
        }

        // 鼠标可能已位于 area 之外（命中检测会失败），为让选择继续扩展到刚滚出的行，
        // 用 clamp 到 area 边界的列/行来映射 selection.end。
        let clamped_col = col.clamp(area.left(), area.right().saturating_sub(1));
        let clamped_row = if scrolled_up {
            area.top()
        } else {
            area.bottom().saturating_sub(1)
        };
        if let Some(anchor) = self.state.map_mouse_to_anchor(clamped_col, clamped_row)
            && let Some(selection) = &mut self.state.text_selection
        {
            selection.end = anchor;
        }
    }

    fn handle_copy_selection(&mut self) -> Result<()> {
        let text = crate::frontend::tui::selection::extract_selected_text(&self.state);
        if !text.is_empty() {
            self.copy_to_clipboard(text, "runtime.copied_clipboard");
        }
        Ok(())
    }

    fn copy_to_clipboard(&mut self, text: String, copied_key: &str) {
        use arboard::Clipboard;

        match Clipboard::new() {
            Ok(mut clipboard) => {
                if clipboard.set_text(text).is_err() {
                    self.show_toast(self.state.t("runtime.copy_failed"), ToastKind::Error);
                } else {
                    self.show_toast(self.state.t(copied_key), ToastKind::Success);
                }
            }
            Err(_) => {
                self.show_toast(
                    self.state.t("runtime.clipboard_unavailable"),
                    ToastKind::Error,
                );
            }
        }
    }

    fn clipboard_paste_context(&self) -> ClipboardPasteContext {
        if self.state.dialog_is_open() {
            ClipboardPasteContext::Dialog
        } else if self.state.pending_question.is_some() {
            ClipboardPasteContext::Question
        } else if self.state.pending_permission.is_some() {
            ClipboardPasteContext::Permission
        } else {
            ClipboardPasteContext::Composer
        }
    }

    fn accepts_file_attachments(&self) -> bool {
        matches!(
            self.clipboard_paste_context(),
            ClipboardPasteContext::Composer
        ) && !self.state.shell_mode
            && !self.state.is_read_only_child_view()
    }

    fn attach_files(&mut self, paths: &[PathBuf]) -> bool {
        let mut attached = false;
        let translator = self.state.translator();
        for path in paths {
            match file_attachment(path, &translator) {
                Ok(attachment) => {
                    self.state.add_composer_attachment(attachment);
                    attached = true;
                }
                Err(reason) => {
                    let message = translator.t_fmt(
                        "runtime.attachment_rejected",
                        &[("label", &file_label(path)), ("reason", &reason)],
                    );
                    self.show_toast(message, ToastKind::Error);
                }
            }
        }
        if attached {
            self.reset_history_navigation();
        }
        attached
    }

    pub(crate) fn paste_text(&mut self, text: String) -> Result<Option<SessionCommand>> {
        if self.accepts_file_attachments()
            && let Some(paths) = dropped_file_paths(&text)
            && self.attach_files(&paths)
        {
            return Ok(None);
        }
        let action = map_paste_event(&self.state, text);
        self.handle_input_action(action)
    }

    fn handle_paste_from_clipboard(&mut self) -> Result<()> {
        match arboard::Clipboard::new() {
            Ok(mut clipboard) => {
                let text = clipboard.get_text().ok().filter(|text| !text.is_empty());
                let composer = matches!(
                    self.clipboard_paste_context(),
                    ClipboardPasteContext::Composer
                );
                let image = if composer {
                    clipboard.get_image().ok()
                } else {
                    None
                };
                let files = if composer && image.is_none() {
                    clipboard.get().file_list().unwrap_or_default()
                } else {
                    Vec::new()
                };
                if let Err(error) = self.apply_clipboard_content(text, image, &files) {
                    tracing::warn!(%error, "failed to paste clipboard content");
                    self.show_toast(self.state.t("runtime.paste_failed"), ToastKind::Error);
                }
            }
            Err(error) => {
                tracing::warn!(%error, "failed to open clipboard");
                self.show_toast(
                    self.state.t("runtime.clipboard_unavailable"),
                    ToastKind::Error,
                );
            }
        }
        Ok(())
    }

    fn apply_clipboard_content(
        &mut self,
        text: Option<String>,
        image: Option<arboard::ImageData<'_>>,
        files: &[PathBuf],
    ) -> Result<()> {
        use image::{ColorType, ImageEncoder, codecs::png::PngEncoder};

        if image.is_none()
            && !files.is_empty()
            && self.accepts_file_attachments()
            && (self.attach_files(files) || text.is_none())
        {
            return Ok(());
        }

        match choose_clipboard_paste(
            self.clipboard_paste_context(),
            text.is_some(),
            image.is_some(),
        ) {
            ClipboardPasteChoice::Image => {
                if self.state.is_read_only_child_view() {
                    return Ok(());
                }
                let image = image.expect("clipboard image choice requires an image");
                let width = u32::try_from(image.width)?;
                let height = u32::try_from(image.height)?;
                anyhow::ensure!(
                    width > 0
                        && height > 0
                        && image
                            .width
                            .checked_mul(image.height)
                            .and_then(|pixels| pixels.checked_mul(4))
                            == Some(image.bytes.len()),
                    "invalid clipboard RGBA image dimensions"
                );
                let mut png_bytes = Vec::new();
                PngEncoder::new(&mut png_bytes).write_image(
                    image.bytes.as_ref(),
                    width,
                    height,
                    ColorType::Rgba8.into(),
                )?;
                self.state
                    .add_composer_attachment(UserAttachment::from_bytes(
                        "clipboard",
                        "image/png",
                        &png_bytes,
                    ));
                self.reset_history_navigation();
            }
            ClipboardPasteChoice::Text => {
                let _ = self.paste_text(text.expect("clipboard text choice requires text"))?;
            }
            ClipboardPasteChoice::None => {
                self.show_toast(self.state.t("runtime.paste_failed"), ToastKind::Error);
            }
        }
        Ok(())
    }
}

fn composer_draft_for_submission(state: &TuiState, submission_id: Option<String>) -> ComposerDraft {
    let mut input_buffer = state.input_buffer.trim().to_string();
    let mut tokens = state
        .composer_tokens
        .iter()
        .map(crate::frontend::tui::state::ComposerToken::for_submission)
        .collect::<Vec<_>>();
    if input_buffer.starts_with(crate::frontend::tui::state::COMPOSER_ATTACHMENT_MARKER)
        && let Some(crate::frontend::tui::state::ComposerToken::PastedText(text)) =
            tokens.first_mut()
    {
        *text = text.trim_start().to_string();
    }
    if input_buffer.ends_with(crate::frontend::tui::state::COMPOSER_ATTACHMENT_MARKER)
        && let Some(crate::frontend::tui::state::ComposerToken::PastedText(text)) =
            tokens.last_mut()
    {
        *text = text.trim_end().to_string();
    }
    if input_buffer.is_empty() {
        tokens.clear();
    }
    let input_cursor = input_buffer.len();
    ComposerDraft {
        submission_id,
        input_buffer: std::mem::take(&mut input_buffer),
        input_cursor,
        shell_mode: state.shell_mode,
        tokens,
    }
}

fn reasoning_effort_config_label(effort: &ModelReasoningEffort) -> &str {
    effort.as_str()
}

fn reasoning_effort_status_label(effort: Option<ModelReasoningEffort>) -> String {
    match effort {
        Some(ModelReasoningEffort::None) | None => "off".into(),
        Some(effort) => reasoning_effort_config_label(&effort).into(),
    }
}

fn next_reasoning_effort(
    efforts: &[ModelReasoningEffort],
    current: Option<ModelReasoningEffort>,
) -> Option<ModelReasoningEffort> {
    if efforts.is_empty() {
        return None;
    }

    let current = current.unwrap_or(ModelReasoningEffort::None);
    let index = efforts
        .iter()
        .position(|effort| *effort == current)
        .map(|index| (index + 1) % efforts.len())
        .unwrap_or(0);
    efforts.get(index).cloned()
}

fn reasoning_dialog_items(efforts: &[ModelReasoningEffort]) -> Vec<DialogItem> {
    efforts
        .iter()
        .map(|effort| {
            let (label, detail) = match effort {
                ModelReasoningEffort::None => ("Off", "Do not request extra reasoning"),
                ModelReasoningEffort::Minimal => ("Minimal", "Smallest reasoning budget"),
                ModelReasoningEffort::Low => ("Low", "Light reasoning budget"),
                ModelReasoningEffort::Medium => ("Medium", "Balanced reasoning budget"),
                ModelReasoningEffort::High => ("High", "Deeper reasoning budget"),
                ModelReasoningEffort::Xhigh => ("XHigh", "Very deep reasoning budget"),
                ModelReasoningEffort::Max => ("Max", "Provider-specific maximum reasoning budget"),
                _ if effort.as_str() == "persistent" => {
                    ("Persistent", "Keep working on long-running tasks")
                }
                ModelReasoningEffort::Custom(_) => {
                    (effort.as_str(), "Provider-specific reasoning budget")
                }
            };
            DialogItem::new(
                reasoning_effort_config_label(effort),
                label,
                Some(detail.into()),
            )
        })
        .collect()
}

fn reasoning_dialog_selected_index(
    efforts: &[ModelReasoningEffort],
    current: Option<ModelReasoningEffort>,
) -> usize {
    let current = current.unwrap_or(ModelReasoningEffort::None);
    efforts
        .iter()
        .position(|effort| *effort == current)
        .unwrap_or(0)
}

fn redaction_blocks_prompt(
    preparing: bool,
    parsed: &Result<CommandIntent, crate::frontend::command::CommandParseError>,
) -> bool {
    preparing
        && (matches!(parsed, Ok(CommandIntent::Prompt(_)))
            || matches!(parsed, Ok(CommandIntent::Side(text)) if !text.is_empty()))
}

fn child_view_allows_prompt(prompt: &str) -> bool {
    let prompt = prompt.trim();
    if prompt.eq_ignore_ascii_case("exit") || prompt.eq_ignore_ascii_case("quit") {
        return true;
    }

    if !prompt.starts_with('/') {
        return false;
    }

    let Some(name) = prompt.split_whitespace().next() else {
        return false;
    };

    matches!(
        name,
        "/help"
            | "/?"
            | "/exit"
            | "/quit"
            | "/child"
            | "/display"
            | "/tools"
            | "/tool-output"
            | "/scrollbar"
            | "/theme"
            | "/context"
    )
}

fn parse_context_dialog_target(id: &str) -> Option<ContextDetailTarget> {
    let (kind, value) = id.split_once(':')?;
    match kind {
        "node" => Some(ContextDetailTarget::Node(value.to_string())),
        "block" => Some(ContextDetailTarget::Block(value.to_string())),
        "summary" => Some(ContextDetailTarget::Summary(value.to_string())),
        _ => None,
    }
}

fn context_dialog_target_id(target: &ContextDetailTarget) -> String {
    match target {
        ContextDetailTarget::Node(node_id) => format!("node:{node_id}"),
        ContextDetailTarget::Block(block_id) => format!("block:{block_id}"),
        ContextDetailTarget::Summary(artifact_id) => format!("summary:{artifact_id}"),
    }
}

fn select_active_context_item(dialog: &mut DialogState, target: Option<&ContextDetailTarget>) {
    let Some(target) = target else {
        return;
    };
    let target_id = context_dialog_target_id(target);
    if let Some(index) = dialog.items.iter().position(|item| item.id == target_id) {
        dialog.selected = index;
    }
}

fn context_detail_available(
    context: &super::state::ContextPaneState,
    target: &ContextDetailTarget,
) -> bool {
    super::state::context_detail_target_exists(context, target)
}

fn apply_preferences_theme(state: &mut TuiState, preferences_dir: &Path, theme_id: &str) {
    let Some(id) = normalize_theme_id(theme_id) else {
        state.set_theme_name(ThemeName::Dark);
        return;
    };
    if let Some(builtin) = ThemeName::parse(&id) {
        state.set_theme_name(builtin);
        return;
    }
    ensure_bundled_themes(preferences_dir);
    match load_custom_theme(preferences_dir, &id) {
        Ok(palette) => state.set_active_theme(id, Some(palette)),
        Err(error) => {
            tracing::warn!(%error, theme = %id, "failed to load preferred custom theme");
            state.set_theme_name(ThemeName::Dark);
            let message = state.t_fmt("runtime.theme_unavailable", &[("theme", &id)]);
            state.show_toast(message, ToastKind::Info);
        }
    }
}

/// A panic inside the alternate screen is wiped when the terminal restores.
fn install_panic_log(dir: &Path) {
    let path = dir.join("panic.log");
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        use std::io::Write;
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
        {
            let location = info
                .location()
                .map(|location| format!("{}:{}", location.file(), location.line()))
                .unwrap_or_else(|| "unknown location".to_string());
            let payload = info
                .payload()
                .downcast_ref::<&str>()
                .map(|payload| (*payload).to_string())
                .or_else(|| info.payload().downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "non-string panic".to_string());
            let _ = writeln!(file, "{location}: {payload}");
        }
        previous(info);
    }));
}

pub async fn run_tui(
    mut engine: SessionEngine,
    projection: crate::session::SessionEngineProjection,
    config: &crate::configuration::AppConfig,
    available_models: Vec<AvailableModel>,
    available_experts: Vec<AvailableExpert>,
    skill_cards: Vec<SkillCard>,
    resume_session_id: Option<String>,
) -> Result<()> {
    let preferences_dir = config.config_dir.clone();
    install_panic_log(&preferences_dir);
    let mut state = TuiState::new(
        projection.model_id,
        projection.model_label,
        projection.permission_mode_label,
    );
    state.session_id = Some(projection.session_id);
    state.redact_enabled = projection.redact_enabled;
    state.set_skill_cards(skill_cards);
    let preferences = TuiPreferences::load_from_dir(&preferences_dir);
    state.set_language(preferences.explicit_language());
    state.set_tool_output_expanded(preferences.tool_output_expanded);
    state.set_transcript_scrollbar_visible(preferences.transcript_scrollbar_visible);
    state.set_sidebar_preference(preferences.sidebar_hidden, preferences.sidebar_forced_open);
    state.skin.panel.preferred = preferences.sidebar_size;
    state.set_display_mode(preferences.display);
    apply_preferences_theme(&mut state, &preferences_dir, &preferences.theme);
    state.set_fake_client(projection.fake_client);
    state.fake_installation_id = preferences.fake_installation_id;
    state.set_provider_label(config.active_provider.clone());
    state.set_fast_mode_tier(
        projection
            .fast_mode_tier
            .map(|tier| tier.as_str().to_string()),
    );

    if let Some(active_model) = available_models
        .iter()
        .find(|model| model.id == state.model_id)
    {
        state.set_model(active_model.id.clone(), active_model.label.clone());
        state.set_model_context_window(active_model.context_window_tokens);
        state.set_reasoning_effort_label(Some(reasoning_effort_status_label(
            active_model.reasoning_effort.clone(),
        )));
    }
    if !projection.api_key_configured {
        let message = state.t("runtime.missing_api_key");
        state.show_toast(message, ToastKind::Info);
    }
    let ingress = engine.take_ingress();
    let session_transport_rx = engine.take_event_egress().into_receiver();
    let mut exit_epilogue = None;
    let mut runtime = TuiRuntime::new(
        ingress.manager().clone(),
        state,
        session_transport_rx,
        available_models,
        available_experts,
        preferences_dir,
    );
    let tui_result = async {
        runtime.set_config_path(config.config_path.clone());
        runtime.set_workspace_dir(ingress.manager().workspace().root().to_owned());
        runtime.start_update_check();
        runtime.start_session_archive_pass(config.global.session_archive);
        runtime.session_title = projection.session_title;
        let mut session = TerminalSession::enter()?;
        let mode = super::graphics::GraphicsMode::from_env();
        let capabilities = session.probe(mode.probe_request());
        runtime.state.set_terminal_bg(capabilities.background);
        let graphics = super::graphics::Graphics::new(
            ingress.manager().workspace().root(),
            mode.select_protocol(&capabilities),
            capabilities.cell_size,
        );
        let (terminal, input) = session.split();
        runtime.update_terminal_title(terminal)?;
        terminal.set_status(runtime.terminal_status())?;
        let mut drawer = TerminalDrawer::new(terminal, graphics);

        if let Some(session_id) = resume_session_id {
            runtime.session_resume_pending = true;
            let message = runtime.state.t("runtime.resuming_session");
            runtime.state.show_toast(message, ToastKind::Info);
            command_dispatch::dispatch_command(
                &mut runtime,
                SessionCommand::ResumeSession(session_id),
                &ingress,
                true,
            );
        }

        let mut next_tick = Instant::now() + TUI_FRAME_POLL_INTERVAL;
        loop {
            let frame_start = Instant::now();
            for _ in 0..MAX_INPUT_EVENTS_PER_FRAME {
                let Some(event) = input.read(Duration::ZERO)? else {
                    break;
                };
                process_terminal_event(&mut runtime, event, &ingress)?;
            }
            if frame_start >= next_tick {
                let _ = runtime.handle_input_action(InputAction::Tick)?;
                runtime.tick_side()?;
                next_tick = frame_start + TUI_FRAME_POLL_INTERVAL;
            }
            runtime.try_drain_session_events();
            runtime.poll_side();
            drawer.set_title(&runtime.terminal_title())?;
            drawer.set_status(runtime.terminal_status())?;
            runtime.draw_workspace(&mut drawer)?;

            if runtime.state().quit_requested {
                if let Some(session_id) = runtime.state().session_id.as_deref() {
                    exit_epilogue = Some(super::render::format_exit_epilogue(
                        session_id,
                        runtime.session_title.as_deref(),
                    ));
                }
                break;
            }
            let deadline = if runtime.state.skin.panel.animating()
                || runtime.state.animating_turn_process()
                || runtime.side.animating()
            {
                next_tick.min(frame_start + Duration::from_secs_f64(1.0 / 120.0))
            } else {
                next_tick
            };
            if let Some(event) = input.read(deadline.saturating_duration_since(Instant::now()))? {
                process_terminal_event(&mut runtime, event, &ingress)?;
            }
        }
        Ok(())
    }
    .await;

    // Terminal has left the alternate screen; print into normal scrollback.
    if let Some(epilogue) = exit_epilogue {
        println!("{epilogue}");
    }

    let shutdown_result = ingress.shutdown().map_err(Into::into);
    runtime.side.shutdown().await;
    drop(runtime);
    drop(ingress);
    let join_result = engine.join().await;
    tui_result.and(shutdown_result).and(join_result)
}

struct TerminalDrawer<'a> {
    terminal: &'a mut OwnedTerminal,
    applied_hyperlink_cells: Vec<super::transcript_ratatui::HyperlinkCell>,
    graphics: super::graphics::Graphics,
}

impl<'a> TerminalDrawer<'a> {
    fn new(terminal: &'a mut OwnedTerminal, graphics: super::graphics::Graphics) -> Self {
        Self {
            terminal,
            graphics,
            applied_hyperlink_cells: Vec::new(),
        }
    }

    fn set_title(&mut self, title: &str) -> io::Result<()> {
        self.terminal.set_title(title)
    }

    fn set_status(&mut self, status: TerminalStatus) -> io::Result<()> {
        self.terminal.set_status(status)
    }
}

impl Drop for TerminalDrawer<'_> {
    fn drop(&mut self) {
        let _ = self
            .graphics
            .release(self.terminal.terminal_mut().backend_mut());
    }
}

impl RuntimeDrawer for TerminalDrawer<'_> {
    fn draw(&mut self, state: &mut TuiState) -> io::Result<()> {
        self.draw_frame(|paint, graphics| {
            state.graphics_enabled = graphics;
            render::paint(paint, state);
            state.composer_cursor_position
        })
    }
}

impl TerminalDrawer<'_> {
    fn draw_frame(
        &mut self,
        paint_frame: impl FnOnce(&mut super::Paint<'_>, bool) -> Option<(u16, u16)>,
    ) -> io::Result<()> {
        // IMEs place preedit on the VT cursor, which Ratatui leaves on the last diffed cell.
        // One synchronized update keeps the intermediate diff positions invisible.
        let terminal = self.terminal.terminal_mut();
        crossterm::execute!(
            terminal.backend_mut(),
            crossterm::terminal::BeginSynchronizedUpdate
        )?;
        let result = (|| -> io::Result<()> {
            let mut composition = super::FrameComposition::default();
            let mut cursor = None;
            let completed = terminal.draw(|frame| {
                let graphics = self.graphics.begin_frame(frame.area());
                let mut paint =
                    super::Paint::new(frame, &mut composition).with_cache(&mut self.graphics.cache);
                cursor = paint_frame(&mut paint, graphics);
            })?;
            let graphics = self.graphics.plan(&composition, completed.buffer);
            let overlay = super::transcript_ratatui::plan_hyperlink_overlay(
                completed.buffer,
                &self.applied_hyperlink_cells,
                &composition.links,
            );
            super::graphics::Graphics::restore(terminal.backend_mut(), &graphics)?;
            super::transcript_ratatui::write_hyperlink_overlay(terminal.backend_mut(), &overlay)?;
            self.graphics.commit(terminal.backend_mut(), graphics)?;
            self.applied_hyperlink_cells = overlay.applied;
            if let Some((x, y)) = cursor {
                terminal.set_cursor_position(ratatui::layout::Position::new(x, y))?;
            }
            Ok(())
        })();
        let ended = crossterm::execute!(
            terminal.backend_mut(),
            crossterm::terminal::EndSynchronizedUpdate
        );
        result.and(ended)
    }
}

#[cfg(test)]
#[path = "../../../tests/internal/frontend/tui/runtime/git_branch_tests.rs"]
mod git_branch_tests;

#[cfg(test)]
#[path = "../../../tests/internal/frontend/tui/runtime/session_archive_tests.rs"]
mod session_archive_tests;

#[cfg(test)]
#[path = "../../../tests/internal/frontend/tui/runtime/runtime_tests.rs"]
mod tests;
