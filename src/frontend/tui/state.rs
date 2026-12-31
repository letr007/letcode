use super::components::layout::SIDEBAR_MIN_TERMINAL_WIDTH;
use super::components::transcript::{TranscriptRenderCache, TranscriptView};
use super::help::HelpState;
use super::measure;
use super::skin::SkinState;
use super::slash;
use super::terminal_bg::Rgb;
use super::theme::{Theme, ThemeName};
use super::timeline::{ContextOpenDetailView, PermissionView, Timeline, TimelineItem, TodoView};
use super::transcript_render::Interaction;
use crate::agent::CacheUsageReport;
#[cfg(test)]
use crate::agent::ConversationMessage;
use crate::frontend::command::{DisplayMode, ThoughtsDisplayMode, ToolsDisplayMode};
use crate::guidance::skills::SkillCard;
use crate::projection::context_tree::state::{ContextNodeStatus, ContextTreeState};
use crate::projection::context_view::{
    ContextBlock, ContextBlockSource, ContextViewProjection, ContextViewStatus,
};
use crate::projection::runtime_context::RuntimeActiveContext;
use crate::session::{
    PermissionDecision, PermissionRequestEvent, PermissionResolutionEvent, SessionEvent,
    TokenUsageEvent, ToolOutcome, UserMessageEvent,
};
use crate::tool::{QuestionOption, QuestionRequest, QuestionResponse, QuestionSpec};

use crate::event_store::{TranscriptEvent, TranscriptRecord};
use crate::projection::restore_latest_todo_snapshot;
use crate::projection::user_content::{
    UserAttachment, UserMessageContent, UserMessagePart, UserMessageSubmission, UserSkillMaterial,
};

pub const COMPOSER_ATTACHMENT_MARKER: char = '\u{fffc}';
pub const COMPOSER_ATTACHMENT_MARKER_STR: &str = "\u{fffc}";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComposerHistoryKind {
    Prompt,
    Shell,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComposerToken {
    Attachment(UserAttachment),
    Skill {
        name: String,
        material: Arc<OnceLock<UserSkillMaterial>>,
    },
    PastedText(String),
}

impl ComposerToken {
    fn skill(name: String) -> Self {
        Self::Skill {
            name,
            material: Arc::default(),
        }
    }

    pub(super) fn for_submission(&self) -> Self {
        match self {
            Self::Skill { name, material } if material.get().is_none() => Self::skill(name.clone()),
            _ => self.clone(),
        }
    }

    pub(super) fn record_skill_material(&self, entries: &[UserSkillMaterial]) {
        if let Self::Skill { name, material } = self
            && let Some(entry) = entries.iter().find(|entry| &entry.name == name)
        {
            material.get_or_init(|| entry.clone());
        }
    }

    #[cfg(test)]
    pub fn attachment(&self) -> Option<&UserAttachment> {
        match self {
            Self::Attachment(attachment) => Some(attachment),
            Self::Skill { .. } | Self::PastedText(_) => None,
        }
    }

    pub fn skill_name(&self) -> Option<&str> {
        match self {
            Self::Attachment(_) | Self::PastedText(_) => None,
            Self::Skill { name, .. } => Some(name),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachmentOrdinal {
    Image(usize),
    File(usize),
}

/// Composer chips, the submitted reference text and transcript entries share this numbering.
#[derive(Debug, Default)]
pub struct AttachmentNumbering {
    images: usize,
    files: usize,
}

impl AttachmentNumbering {
    pub fn next(&mut self, attachment: &UserAttachment) -> AttachmentOrdinal {
        let ordinal = self.peek(attachment);
        match ordinal {
            AttachmentOrdinal::Image(number) => self.images = number,
            AttachmentOrdinal::File(number) => self.files = number,
        }
        ordinal
    }

    fn peek(&self, attachment: &UserAttachment) -> AttachmentOrdinal {
        if attachment.is_image() {
            AttachmentOrdinal::Image(self.images + 1)
        } else {
            AttachmentOrdinal::File(self.files + 1)
        }
    }
}

#[derive(Debug, Default)]
pub struct ComposerTokenLabeler {
    attachments: AttachmentNumbering,
}

impl ComposerTokenLabeler {
    pub fn label(&mut self, token: &ComposerToken) -> String {
        match token {
            ComposerToken::Attachment(attachment) => self.attachment_label(attachment),
            ComposerToken::Skill { name, .. } => format!("[Skill: {name}]"),
            ComposerToken::PastedText(text) => {
                format!("[Pasted ~{} lines]", pasted_text_line_count(text))
            }
        }
    }

    pub fn attachment_label(&mut self, attachment: &UserAttachment) -> String {
        attachment_chip(self.attachments.next(attachment))
    }

    fn next_attachment_label(&self, attachment: &UserAttachment) -> String {
        attachment_chip(self.attachments.peek(attachment))
    }
}

fn attachment_chip(ordinal: AttachmentOrdinal) -> String {
    match ordinal {
        AttachmentOrdinal::Image(number) => format!("[Image {number}]"),
        AttachmentOrdinal::File(number) => format!("[File {number}]"),
    }
}

fn pasted_text_line_count(text: &str) -> usize {
    text.split('\n').count().max(1)
}

use anyhow::Result;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, OnceLock};

/// 文本选择范围
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextSelection {
    pub start: SelectionAnchor,
    pub end: SelectionAnchor,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TranscriptClickTarget {
    OpenUrl(String),
    ToolGroup(String),
    TurnProcess(usize),
    ToolCard(String),
    ReasoningCard(u64),
}

impl TextSelection {
    /// 规范化选择方向（确保 start 在 end 之前）
    pub fn normalize(&self) -> (SelectionAnchor, SelectionAnchor) {
        if self.start <= self.end {
            (self.start.clone(), self.end.clone())
        } else {
            (self.end.clone(), self.start.clone())
        }
    }
}

/// 选择锚点：定位到 transcript 中的具体字符位置
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectionAnchor {
    /// Timeline 中的 item 索引
    pub item_index: usize,
    /// Item 内的渲染行偏移
    pub rendered_line_offset: usize,
    /// 行内字符偏移（Unicode 字符计数）
    pub char_offset: usize,
}

impl PartialOrd for SelectionAnchor {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for SelectionAnchor {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.item_index
            .cmp(&other.item_index)
            .then(self.rendered_line_offset.cmp(&other.rendered_line_offset))
            .then(self.char_offset.cmp(&other.char_offset))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AppPhase {
    #[default]
    Idle,
    Editing,
    Running,
    WaitingForPermission,
    Completed,
    Error,
    Quitting,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Success,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToastState {
    pub message: String,
    pub kind: ToastKind,
    ticks_remaining: u8,
}

impl ToastState {
    pub const DEFAULT_TICKS: u8 = 152;

    pub fn new(message: impl Into<String>, kind: ToastKind, ticks_remaining: u8) -> Self {
        Self {
            message: message.into(),
            kind,
            ticks_remaining,
        }
    }

    #[cfg(test)]
    pub fn ticks_remaining(&self) -> u8 {
        self.ticks_remaining
    }

    fn tick(&mut self) -> bool {
        if self.ticks_remaining > 0 {
            self.ticks_remaining -= 1;
        }

        self.ticks_remaining == 0
    }
}

/// Sticky retry notice shown in the top-right toast while waiting to reissue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetryNoticeState {
    pub attempt: usize,
    pub max_attempts: usize,
    pub delay_secs: u64,
    pub failure: crate::model::ModelFailure,
    started_at: std::time::Instant,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum RetryToastScope {
    Parent,
    Child {
        session_id: String,
        agent_name: Option<String>,
    },
}

impl RetryNoticeState {
    pub fn from_lifecycle(event: crate::session::RetryLifecycleEvent) -> Self {
        Self::from_lifecycle_at(event, std::time::Instant::now())
    }

    fn from_lifecycle_at(
        event: crate::session::RetryLifecycleEvent,
        started_at: std::time::Instant,
    ) -> Self {
        Self {
            attempt: event.attempt,
            max_attempts: event.max_attempts,
            delay_secs: event.delay_secs,
            failure: event.failure,
            started_at,
        }
    }

    fn secs_remaining_at(&self, now: std::time::Instant) -> u64 {
        self.delay_secs
            .saturating_sub(now.saturating_duration_since(self.started_at).as_secs())
    }

    fn toast_message_at(
        &self,
        now: std::time::Instant,
        translator: &crate::frontend::tui::i18n::Translator,
    ) -> String {
        translator.t_fmt(
            "runtime.retry_scheduled",
            &[
                ("seconds", &self.secs_remaining_at(now).to_string()),
                ("attempt", &self.attempt.to_string()),
                ("max_attempts", &self.max_attempts.to_string()),
                (
                    "reason",
                    &translator.model_failure_summary(self.failure.summary()),
                ),
            ],
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelTokenUsage {
    pub used_tokens: u64,
    pub context_window_tokens: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cached_tokens: u64,
    pub cache_report: Option<CacheUsageReport>,
    pub prompt_composition: Vec<crate::agent::PromptCompositionEntry>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CacheSample {
    pub input_tokens: u64,
    pub cached_tokens: u64,
}

impl ModelTokenUsage {
    pub(crate) fn cache_sample(&self) -> Option<CacheSample> {
        let cached_tokens = match &self.cache_report {
            Some(report) => report.actual_cached_tokens?,
            None => (self.cached_tokens > 0).then_some(self.cached_tokens)?,
        };
        Some(CacheSample {
            input_tokens: self.input_tokens,
            cached_tokens,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DialogItem {
    pub id: String,
    pub label: String,
    pub detail: Option<String>,
    pub description: Option<String>,
    pub section: Option<String>,
    pub right_detail: Option<String>,
    pub(crate) config_source: Option<String>,
    pub(crate) config_present: bool,
    pub(crate) history_detail: Option<std::sync::Arc<str>>,
    pub(crate) detail_only: bool,
    pub checked: bool,
    pub modified: bool,
}

impl DialogItem {
    pub fn new(id: impl Into<String>, label: impl Into<String>, detail: Option<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            detail,
            description: None,
            section: None,
            right_detail: None,
            history_detail: None,
            config_source: None,
            config_present: false,
            detail_only: false,
            checked: false,
            modified: false,
        }
    }

    pub fn with_modified(mut self, modified: bool) -> Self {
        self.modified = modified;
        self
    }

    pub fn with_description(mut self, description: Option<String>) -> Self {
        self.description = description;
        self
    }

    pub fn with_section(mut self, section: impl Into<String>) -> Self {
        self.section = Some(section.into());
        self
    }

    pub fn with_right_detail(mut self, right_detail: impl Into<String>) -> Self {
        self.right_detail = Some(right_detail.into());
        self
    }

    pub fn with_checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigAction {
    ChatGpt,
    Model,
    Reasoning,
    Fast,
    Permission,
    Theme,
    Language,
    Display,
    Sidebar,
    Scrollbar,
    Import,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigPanel {
    Changes,
    Remove(Vec<String>),
    Import(String),
}

/// How a configuration row maps back to the document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigFieldRef {
    Action(ConfigAction),
    /// A scalar addressed by its table path.
    Field(Vec<String>),
    /// A scalar whose value comes from a fixed or derived set.
    Choice(Vec<String>),
    List(Vec<String>),
    /// One array element, addressed by its index.
    ListItem(Vec<String>, usize),
    /// A table that does not exist yet, named by the user.
    NewEntry(String),
    /// A documented field that is not in the file yet.
    NewField(Vec<String>),
    /// A sub-table the panel can enter and delete.
    Table(Vec<String>),
}

impl ConfigFieldRef {
    pub fn sensitive(&self) -> bool {
        self.path()
            .is_some_and(crate::configuration::sensitive_field)
    }

    pub fn default_target(path: &[String]) -> Option<Vec<String>> {
        match path {
            [root, _] if root == "providers" => Some(vec!["active_provider".into()]),
            [root, provider, models, _] if root == "providers" && models == "models" => {
                Some(vec![root.clone(), provider.clone(), "model".into()])
            }
            _ => None,
        }
    }

    pub fn is_named_entry(path: &[String]) -> bool {
        matches!(path, [root, _] if root == "providers" || root == "mcp")
            || matches!(path, [root, _, models, _] if root == "providers" && models == "models")
    }

    pub fn label(&self, state: &TuiState, item: &DialogItem) -> String {
        if let Self::NewEntry(table) = self {
            if table == "providers" {
                return format!("＋ {}", state.t("config.add_provider"));
            }
            let key = table.rsplit('/').next().unwrap_or(table);
            let name = state
                .t_opt(&format!("config.field.{key}"))
                .unwrap_or_else(|| key.into());
            return state.t_fmt("config.new_entry", &[("table", &name)]);
        }
        let Some(path) = self.path() else {
            return item.label.clone();
        };
        if let [root, provider] = path
            && root == "providers"
        {
            return super::presentation::provider_display_name(provider).into_owned();
        }
        if let [root, _, section, key] = path
            && root == "providers"
            && section == "auth"
            && key == "type"
        {
            return state.t("config.auth_type");
        }
        if let [root, _, key] = path
            && root == "providers"
            && key == "models"
        {
            return state.t("config.manage_models");
        }
        if Self::is_named_entry(path)
            || matches!(path, [root, _] if root == "agents")
            || matches!(
                path.iter().rev().nth(1).map(String::as_str),
                Some("headers" | "query" | "environment")
            )
        {
            return item.label.clone();
        }
        state
            .t_opt(&format!("config.field.{}", item.label))
            .unwrap_or_else(|| item.label.replace('_', " "))
    }

    pub fn path(&self) -> Option<&[String]> {
        match self {
            Self::Field(path)
            | Self::Choice(path)
            | Self::List(path)
            | Self::ListItem(path, _)
            | Self::NewField(path)
            | Self::Table(path) => Some(path),
            Self::NewEntry(_) | Self::Action(_) => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ConfigTab {
    #[default]
    Overview,
    Providers,
    Agents,
    Safety,
    Mcp,
    General,
    Advanced,
}

impl ConfigTab {
    pub const ALL: [Self; 7] = [
        Self::Overview,
        Self::Providers,
        Self::Agents,
        Self::Safety,
        Self::Mcp,
        Self::General,
        Self::Advanced,
    ];

    pub fn label_key(self) -> &'static str {
        match self {
            Self::Overview => "config.tab_overview",
            Self::Providers => "config.tab_providers",
            Self::Agents => "config.tab_agents",
            Self::Mcp => "config.tab_mcp",
            Self::General => "config.tab_general",
            Self::Safety => "config.tab_safety",
            Self::Advanced => "config.tab_advanced",
        }
    }

    pub fn index(self) -> usize {
        self as usize
    }

    pub fn root_path(self) -> &'static [&'static str] {
        match self {
            Self::Overview | Self::Advanced | Self::Safety | Self::General => &[],
            Self::Providers => &["providers"],
            Self::Agents => &["agents"],
            Self::Mcp => &["mcp"],
        }
    }

    pub fn next(self) -> Self {
        let index = self.index();
        Self::ALL[(index + 1) % Self::ALL.len()]
    }

    pub fn previous(self) -> Self {
        let index = self.index();
        Self::ALL[(index + Self::ALL.len() - 1) % Self::ALL.len()]
    }

    pub fn for_path(path: &[String]) -> Option<Self> {
        match path.first().map(String::as_str)? {
            "providers" => Some(Self::Providers),
            "agents" => Some(Self::Agents),
            "mcp" | "tools" => Some(Self::Mcp),
            "permissions" | "fake" => Some(Self::Safety),
            "subagents" => Some(Self::Agents),
            "global" | "memory" | "server" => Some(Self::Advanced),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigEditState {
    pub field: ConfigFieldRef,
    pub buffer: String,
    pub cursor: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SessionPickerScope {
    #[default]
    Workspace,
    All,
}

impl SessionPickerScope {
    pub fn toggled(self) -> Self {
        match self {
            Self::Workspace => Self::All,
            Self::All => Self::Workspace,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DialogKind {
    Help,
    ModelPicker,
    AgentPicker,
    ExpertModelPicker(String),
    PermissionPicker,
    ReasoningPicker,
    DisplayPicker,
    ThemePicker,
    FakePicker,
    FastPicker,
    LanguagePicker,
    SessionPicker,
    SessionRename,
    ChildPicker,
    SessionDeleteConfirm,
    HistoryTree,
    ContextPicker,
    McpPicker,
    McpToolsPicker,
    SkillPicker,
    ConfigEditor,
    UsageStats,
}

impl DialogKind {
    pub fn is_searchable(&self) -> bool {
        matches!(
            self,
            Self::ModelPicker
                | Self::ExpertModelPicker(_)
                | Self::SessionPicker
                | Self::SessionRename
                | Self::ChildPicker
                | Self::HistoryTree
                | Self::ContextPicker
                | Self::McpPicker
                | Self::McpToolsPicker
                | Self::SkillPicker
                | Self::ConfigEditor
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum McpDiscoveryState {
    #[default]
    Loading,
    Ready,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContextDetailTarget {
    Node(String),
    Block(String),
    Summary(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextPaneState {
    pub tree: ContextTreeState,
    pub view: ContextViewProjection,
    pub runtime_context: Option<RuntimeActiveContext>,
    pub open_detail: Option<ContextDetailTarget>,
}

impl Default for ContextPaneState {
    fn default() -> Self {
        Self {
            tree: ContextTreeState::with_default_root(),
            view: ContextViewProjection::default(),
            runtime_context: None,
            open_detail: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TranscriptViewState {
    Parent,
    Child {
        parent_session_id: String,
        child_session_id: String,
        agent_name: String,
        index: usize,
        total: usize,
        pool_ordinal: u32,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChildViewMetadata {
    pub parent_session_id: String,
    pub child_session_id: String,
    pub agent_name: String,
    pub index: usize,
    pub total: usize,
    pub pool_ordinal: u32,
    pub model: Option<String>,
    pub record_count: usize,
}

impl TranscriptViewState {
    pub fn is_child(&self) -> bool {
        matches!(self, Self::Child { .. })
    }
}

pub(crate) const MAX_CACHED_CHILD_TIMELINES: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
struct ChildSessionCacheSummary {
    phase: AppPhase,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ChildTranscriptState {
    session_id: String,
    timeline: Timeline,
    model: Option<String>,
    record_count: usize,
    context: ContextPaneState,
    active_session: bool,
    latest_todo: Option<TodoView>,
    retry: Option<RetryNoticeState>,
    phase: AppPhase,
    active_tool_call_id: Option<String>,
    pending_permission: Option<PermissionView>,
    model_token_usage: Option<ModelTokenUsage>,
    last_cache: Option<CacheSample>,
    output_token_rate: Option<u64>,
    compaction_active: bool,
    compaction_animation_start_frame: usize,
    ignore_late_tool_events: bool,
}

impl ChildTranscriptState {
    fn empty(session_id: impl Into<String>) -> Self {
        Self {
            session_id: session_id.into(),
            timeline: Timeline::default(),
            model: None,
            record_count: 0,
            context: ContextPaneState::default(),
            active_session: true,
            latest_todo: None,
            retry: None,
            phase: AppPhase::Completed,
            active_tool_call_id: None,
            pending_permission: None,
            model_token_usage: None,
            last_cache: None,
            output_token_rate: None,
            compaction_active: false,
            compaction_animation_start_frame: 0,
            ignore_late_tool_events: false,
        }
    }

    fn replace_clean_snapshot(
        &mut self,
        records: &[TranscriptRecord],
        context: ContextPaneState,
        in_progress_assistant_text: Option<&str>,
    ) {
        let turn_timing = self.timeline.turn_timing;
        self.timeline = Timeline::from_transcript_records(records);
        self.timeline.turn_timing = turn_timing;
        if let Some(text) = in_progress_assistant_text
            && !text.is_empty()
        {
            self.timeline
                .push_restored_assistant_text(crate::session::AssistantDeltaEvent::new(text));
        }
        self.model = child_transcript_model(records);
        self.record_count = records.len();
        self.context = context;
    }

    fn from_snapshot(
        session_id: impl Into<String>,
        records: &[TranscriptRecord],
        context: ContextPaneState,
        in_progress_assistant_text: Option<&str>,
    ) -> Self {
        let mut state = Self::empty(session_id);
        state.replace_clean_snapshot(records, context, in_progress_assistant_text);
        state
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DialogState {
    pub kind: DialogKind,
    pub help: Option<HelpState>,
    pub usage_stats: Option<Box<crate::observability::usage::UsageReport>>,
    pub title: String,
    pub description: Option<String>,
    pub items: Vec<DialogItem>,
    pub selected: usize,
    pub query: String,
    pub mcp_server_name: Option<String>,
    pub mcp_primary_query: Option<String>,
    pub mcp_primary_selected_server: Option<String>,
    pub historian_fallback_initial: Option<bool>,
    pub expert_follow_main_initial: bool,
    pub expert_primary_query: Option<String>,
    pub expert_primary_selected_agent: Option<String>,
    pub config_fields: Vec<ConfigFieldRef>,
    pub config_tab: ConfigTab,
    pub config_tab_paths: [Vec<String>; ConfigTab::ALL.len()],
    pub config_tab_selected: [usize; ConfigTab::ALL.len()],
    pub config_nav: bool,
    pub config_changes: Vec<DialogItem>,
    pub config_panel: Option<ConfigPanel>,
    pub config_search_return: Option<usize>,
    pub config_searching: bool,
    pub config_path: Vec<String>,
    pub config_selected: [Vec<(Vec<String>, usize)>; ConfigTab::ALL.len()],
    pub config_expanded: Option<usize>,
    pub config_detail_items: Vec<DialogItem>,
    pub config_detail_selected: usize,
    pub config_detail_target: Option<usize>,
    pub config_dirty: bool,
    pub config_close_selected: Option<usize>,
    pub config_error: Option<String>,
    pub session_scope: SessionPickerScope,
    pub detail_focused: bool,
    pub detail_scroll: u16,
    pub detail_scroll_max: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingQuestionItem {
    pub question: String,
    pub header: String,
    pub options: Vec<QuestionOption>,
    pub multiple: bool,
    pub selected_labels: Vec<String>,
    pub custom_text: String,
    pub custom_cursor: usize,
    pub custom_edit_text: String,
    pub custom_edit_cursor: usize,
}

impl PendingQuestionItem {
    /// Insert `text` at the custom-edit cursor (grapheme boundary is caller's
    /// responsibility; the insert is byte-based at the clamped cursor).
    pub(super) fn insert_custom_edit(&mut self, text: &str) {
        self.custom_edit_cursor = self.custom_edit_cursor.min(self.custom_edit_text.len());
        self.custom_edit_text
            .insert_str(self.custom_edit_cursor, text);
        self.custom_edit_cursor += text.len();
    }

    /// Delete the character just before the cursor.
    pub(super) fn backspace_custom_edit(&mut self) {
        if self.custom_edit_cursor == 0 {
            return;
        }
        let previous = self.custom_edit_text[..self.custom_edit_cursor]
            .char_indices()
            .last()
            .map(|(index, _)| index)
            .unwrap_or(0);
        self.custom_edit_text
            .drain(previous..self.custom_edit_cursor);
        self.custom_edit_cursor = previous;
    }

    /// Delete the character after the cursor.
    pub(super) fn delete_custom_edit(&mut self) {
        if self.custom_edit_cursor >= self.custom_edit_text.len() {
            return;
        }
        let next = self.custom_edit_text[self.custom_edit_cursor..]
            .char_indices()
            .nth(1)
            .map(|(index, _)| self.custom_edit_cursor + index)
            .unwrap_or(self.custom_edit_text.len());
        self.custom_edit_text.drain(self.custom_edit_cursor..next);
    }

    /// Move the cursor one character left.
    pub(super) fn move_custom_cursor_left(&mut self) {
        if self.custom_edit_cursor == 0 {
            return;
        }
        self.custom_edit_cursor = self.custom_edit_text[..self.custom_edit_cursor]
            .char_indices()
            .last()
            .map(|(index, _)| index)
            .unwrap_or(0);
    }

    /// Move the cursor one character right.
    pub(super) fn move_custom_cursor_right(&mut self) {
        if self.custom_edit_cursor >= self.custom_edit_text.len() {
            return;
        }
        self.custom_edit_cursor = self.custom_edit_text[self.custom_edit_cursor..]
            .char_indices()
            .nth(1)
            .map(|(index, _)| self.custom_edit_cursor + index)
            .unwrap_or(self.custom_edit_text.len());
    }

    /// Move the cursor to the start.
    pub(super) fn move_custom_cursor_home(&mut self) {
        self.custom_edit_cursor = 0;
    }

    /// Move the cursor to the end.
    pub(super) fn move_custom_cursor_end(&mut self) {
        self.custom_edit_cursor = self.custom_edit_text.len();
    }
}

/// 单列选项的高亮行：question prompt 与审批 prompt 共用同一套移动语义。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ChoiceRow {
    index: usize,
}

impl ChoiceRow {
    pub fn index(self) -> usize {
        self.index
    }

    pub fn focus(&mut self, index: usize) {
        self.index = index;
    }

    pub fn reset(&mut self) {
        self.focus(0);
    }

    /// 在 `[0, len)` 内循环移动；没有可选项时保持当前行。
    pub fn move_next(&mut self, len: usize) {
        if len == 0 {
            return;
        }
        self.index = (self.index + 1) % len;
    }

    pub fn move_prev(&mut self, len: usize) {
        if len == 0 {
            return;
        }
        self.index = if self.index == 0 {
            len - 1
        } else {
            self.index - 1
        };
    }

    pub fn clamp(&mut self, len: usize) {
        self.index = if len == 0 { 0 } else { self.index.min(len - 1) };
    }
}

/// 审批 prompt 的可选项；枚举顺序即高亮移动与渲染顺序。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionChoice {
    AllowOnce,
    AllowAlways,
    Reject,
}

impl PermissionChoice {
    /// 请求未授予会话级授权（`can_allow_always` 为 false）时不提供“总是允许”。
    pub fn options(can_allow_always: bool) -> &'static [PermissionChoice] {
        const WITH_ALWAYS: [PermissionChoice; 3] = [
            PermissionChoice::AllowOnce,
            PermissionChoice::AllowAlways,
            PermissionChoice::Reject,
        ];
        const WITHOUT_ALWAYS: [PermissionChoice; 2] =
            [PermissionChoice::AllowOnce, PermissionChoice::Reject];
        if can_allow_always {
            &WITH_ALWAYS
        } else {
            &WITHOUT_ALWAYS
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingQuestionState {
    pub questions: Vec<PendingQuestionItem>,
    pub active_tab: usize,
    pub active_row: ChoiceRow,
    pub editing_custom: bool,
    pub origin_label: Option<String>,
    pub confirm_scroll: usize,
    confirm_scroll_max: usize,
}

impl PendingQuestionState {
    pub fn new(request: QuestionRequest, origin_label: Option<String>) -> Self {
        Self {
            questions: request
                .questions
                .into_iter()
                .map(PendingQuestionItem::from_spec)
                .collect(),
            active_tab: 0,
            active_row: ChoiceRow::default(),
            editing_custom: false,
            origin_label,
            confirm_scroll: 0,
            confirm_scroll_max: 0,
        }
    }

    pub fn total_tabs(&self) -> usize {
        self.questions.len() + usize::from(self.show_confirm_tab())
    }

    pub fn show_confirm_tab(&self) -> bool {
        !self.single_select_fast_path()
    }

    pub fn single_select_fast_path(&self) -> bool {
        self.questions.len() == 1
            && self
                .questions
                .first()
                .is_some_and(|question| !question.multiple)
    }

    pub fn is_confirm_tab(&self) -> bool {
        self.show_confirm_tab() && self.active_tab == self.questions.len()
    }

    pub fn active_tab_label<'a>(&'a self, index: usize, confirm_label: &'a str) -> Option<&'a str> {
        if self.show_confirm_tab() && index == self.questions.len() {
            Some(confirm_label)
        } else {
            self.questions
                .get(index)
                .map(|question| question.header.as_str())
        }
    }

    pub fn current_question(&self) -> Option<&PendingQuestionItem> {
        self.questions.get(self.active_tab)
    }

    pub fn current_question_mut(&mut self) -> Option<&mut PendingQuestionItem> {
        self.questions.get_mut(self.active_tab)
    }

    pub fn current_row_count(&self) -> usize {
        self.current_question()
            .map(|question| question.options.len() + 1)
            .unwrap_or(0)
    }

    pub fn custom_row_index(&self) -> Option<usize> {
        self.current_question()
            .map(|question| question.options.len())
    }

    pub fn active_custom_row(&self) -> bool {
        self.custom_row_index()
            .is_some_and(|custom_row| custom_row == self.active_row.index())
    }

    pub fn move_next_row(&mut self) {
        if self.is_confirm_tab() {
            self.scroll_confirm_down(1);
            return;
        }
        self.active_row.move_next(self.current_row_count());
    }

    pub fn move_prev_row(&mut self) {
        if self.is_confirm_tab() {
            self.scroll_confirm_up(1);
            return;
        }
        self.active_row.move_prev(self.current_row_count());
    }

    pub fn scroll_confirm_up(&mut self, amount: usize) {
        self.confirm_scroll = self.confirm_scroll.saturating_sub(amount);
    }

    pub fn scroll_confirm_down(&mut self, amount: usize) {
        self.confirm_scroll = self
            .confirm_scroll
            .saturating_add(amount)
            .min(self.confirm_scroll_max);
    }

    pub fn set_confirm_scroll_max(&mut self, max_scroll: usize) {
        self.confirm_scroll_max = max_scroll;
        self.confirm_scroll = self.confirm_scroll.min(max_scroll);
    }

    #[cfg(test)]
    pub fn confirm_scroll_max(&self) -> usize {
        self.confirm_scroll_max
    }

    fn reset_confirm_scroll(&mut self) {
        self.confirm_scroll = 0;
        self.confirm_scroll_max = 0;
    }

    pub fn move_next_tab(&mut self) {
        let total_tabs = self.total_tabs();
        if total_tabs == 0 {
            return;
        }
        self.editing_custom = false;
        self.active_tab = (self.active_tab + 1) % total_tabs;
        self.reset_confirm_scroll();
        self.clamp_active_row();
    }

    pub fn move_prev_tab(&mut self) {
        let total_tabs = self.total_tabs();
        if total_tabs == 0 {
            return;
        }
        self.editing_custom = false;
        self.active_tab = if self.active_tab == 0 {
            total_tabs - 1
        } else {
            self.active_tab - 1
        };
        self.reset_confirm_scroll();
        self.clamp_active_row();
    }

    pub fn pick_option(&mut self, option_index: usize) -> QuestionAdvance {
        let active_tab = self.active_tab;
        let questions_len = self.questions.len();
        let show_confirm = self.show_confirm_tab();
        self.reset_confirm_scroll();
        let Some(question) = self.questions.get_mut(active_tab) else {
            return QuestionAdvance::None;
        };
        if option_index >= question.options.len() {
            return QuestionAdvance::None;
        }

        let label = question.options[option_index].label.clone();
        if question.multiple {
            if let Some(existing) = question
                .selected_labels
                .iter()
                .position(|item| item == &label)
            {
                question.selected_labels.remove(existing);
            } else {
                question.selected_labels.push(label);
            }
            return QuestionAdvance::None;
        }

        question.selected_labels.clear();
        question.selected_labels.push(label);
        question.custom_text.clear();
        question.custom_cursor = 0;
        self.editing_custom = false;

        self.advance_after_answer(active_tab, questions_len, show_confirm)
    }

    pub fn pick_row(&mut self, row_index: usize) -> QuestionAdvance {
        if self
            .current_question()
            .is_some_and(|question| row_index == question.options.len())
        {
            return self.activate_custom_row();
        }

        self.pick_option(row_index)
    }

    pub fn activate_custom_row(&mut self) -> QuestionAdvance {
        if !self.active_custom_row() {
            return QuestionAdvance::None;
        }
        self.begin_custom_edit();
        QuestionAdvance::Editing
    }

    pub fn begin_custom_edit(&mut self) {
        if self.active_custom_row() {
            self.editing_custom = true;
            if let Some(question) = self.current_question_mut() {
                question.custom_edit_text = question.custom_text.clone();
                question.custom_edit_cursor = question.custom_edit_text.len();
            }
        }
    }

    pub fn stop_custom_edit(&mut self) {
        self.editing_custom = false;
    }

    pub fn commit_custom_answer(&mut self) -> QuestionAdvance {
        let active_tab = self.active_tab;
        let questions_len = self.questions.len();
        let show_confirm = self.show_confirm_tab();
        self.reset_confirm_scroll();
        let Some(question) = self.questions.get_mut(active_tab) else {
            return QuestionAdvance::None;
        };
        let custom = question.custom_edit_text.trim().to_string();
        if !question.multiple && !custom.is_empty() {
            question.selected_labels.clear();
        }
        if custom.is_empty() {
            question.custom_text.clear();
            question.custom_cursor = 0;
        } else {
            question.custom_text = custom.clone();
            question.custom_cursor = custom.len();
        }
        question.custom_edit_text = question.custom_text.clone();
        question.custom_edit_cursor = question.custom_cursor;
        self.editing_custom = false;

        if custom.is_empty() {
            return QuestionAdvance::None;
        }

        if question.multiple && questions_len == 1 {
            return QuestionAdvance::None;
        }

        self.advance_after_answer(active_tab, questions_len, show_confirm)
    }

    pub fn build_response(&self) -> QuestionResponse {
        QuestionResponse {
            answers: self
                .questions
                .iter()
                .map(PendingQuestionItem::answers)
                .collect(),
        }
    }

    pub fn all_answered(&self) -> bool {
        self.questions.iter().all(PendingQuestionItem::is_answered)
    }

    pub fn first_unanswered_tab(&self) -> Option<usize> {
        self.questions
            .iter()
            .position(|question| !question.is_answered())
    }

    pub fn has_invalid_single_response(&self) -> bool {
        self.questions
            .iter()
            .any(|question| !question.multiple && question.answers().len() > 1)
    }

    pub fn focus_tab(&mut self, tab_index: usize) {
        if tab_index >= self.total_tabs() {
            return;
        }

        self.editing_custom = false;
        self.active_tab = tab_index;
        self.reset_confirm_scroll();
        self.clamp_active_row();
    }

    fn advance_after_answer(
        &mut self,
        active_tab: usize,
        questions_len: usize,
        show_confirm: bool,
    ) -> QuestionAdvance {
        if questions_len == 1 && !show_confirm {
            QuestionAdvance::Submit
        } else if active_tab + 1 < questions_len {
            self.active_tab += 1;
            self.active_row.reset();
            self.reset_confirm_scroll();
            QuestionAdvance::Advanced
        } else if show_confirm {
            self.active_tab = questions_len;
            self.active_row.reset();
            self.reset_confirm_scroll();
            QuestionAdvance::Advanced
        } else {
            QuestionAdvance::None
        }
    }

    fn clamp_active_row(&mut self) {
        if self.is_confirm_tab() {
            self.active_row.reset();
            return;
        }
        self.active_row.clamp(self.current_row_count());
    }
}

impl PendingQuestionItem {
    fn from_spec(question: QuestionSpec) -> Self {
        Self {
            question: question.question,
            header: question.header,
            options: question.options,
            multiple: question.multiple,
            selected_labels: Vec::new(),
            custom_text: String::new(),
            custom_cursor: 0,
            custom_edit_text: String::new(),
            custom_edit_cursor: 0,
        }
    }

    pub fn answers(&self) -> Vec<String> {
        let custom = self.custom_text.trim();
        if self.multiple {
            let mut answers = self.selected_labels.clone();
            if !custom.is_empty() {
                answers.push(custom.to_string());
            }
            return answers;
        }

        if !custom.is_empty() {
            vec![custom.to_string()]
        } else {
            self.selected_labels.iter().take(1).cloned().collect()
        }
    }

    pub fn option_selected(&self, label: &str) -> bool {
        self.selected_labels.iter().any(|item| item == label)
    }

    pub fn custom_selected(&self) -> bool {
        !self.custom_text.trim().is_empty()
    }

    pub fn is_answered(&self) -> bool {
        !self.answers().is_empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuestionAdvance {
    None,
    Editing,
    Advanced,
    Submit,
}

impl DialogState {
    pub fn config_entry(&self) -> Option<&[String]> {
        let field = self.config_fields.get(self.selected)?;
        let path = field.path()?;
        if !self.items.get(self.selected)?.config_present {
            return None;
        }
        match field {
            ConfigFieldRef::Table(_) if path.len() == 1 && path[0] == "providers" => None,
            _ => Some(path),
        }
    }

    pub fn new(
        kind: DialogKind,
        title: impl Into<String>,
        description: Option<String>,
        items: Vec<DialogItem>,
    ) -> Self {
        Self {
            kind,
            help: None,
            usage_stats: None,
            title: title.into(),
            description,
            items,
            selected: 0,
            query: String::new(),
            mcp_server_name: None,
            mcp_primary_query: None,
            mcp_primary_selected_server: None,
            historian_fallback_initial: None,
            expert_follow_main_initial: false,
            expert_primary_query: None,
            expert_primary_selected_agent: None,
            config_fields: Vec::new(),
            config_tab: ConfigTab::default(),
            config_tab_paths: std::array::from_fn(|_| Vec::new()),
            config_tab_selected: [0; ConfigTab::ALL.len()],
            config_nav: false,
            config_changes: Vec::new(),
            config_panel: None,
            config_search_return: None,
            config_searching: false,
            config_path: Vec::new(),
            config_selected: std::array::from_fn(|_| Vec::new()),
            config_expanded: None,
            config_detail_items: Vec::new(),
            config_detail_selected: 0,
            config_detail_target: None,
            config_dirty: false,
            config_close_selected: None,
            config_error: None,
            session_scope: SessionPickerScope::default(),
            detail_focused: false,
            detail_scroll: 0,
            detail_scroll_max: u16::MAX,
        }
    }

    pub fn select_next(&mut self) {
        let target = {
            let selected = self.selected;
            let mut first = None;
            let mut second = None;
            let mut selected_found = false;
            let mut next = None;

            for (index, _) in self.visible_items() {
                if first.is_none() {
                    first = Some(index);
                } else if second.is_none() {
                    second = Some(index);
                }
                if selected_found {
                    next = Some(index);
                    break;
                }
                if index == selected {
                    selected_found = true;
                }
            }

            first.map(|first| {
                if selected_found {
                    next.unwrap_or(first)
                } else {
                    second.unwrap_or(first)
                }
            })
        };

        self.selected = target.unwrap_or(0);
        self.reset_detail_focus();
    }

    pub fn select_previous(&mut self) {
        let target = {
            let selected = self.selected;
            let mut first = None;
            let mut previous = None;
            let mut last = None;

            for (index, _) in self.visible_items() {
                if first.is_none() {
                    first = Some(index);
                }
                if index == selected {
                    previous = last;
                }
                last = Some(index);
            }

            first.map(|first| previous.or(last).unwrap_or(first))
        };

        self.selected = target.unwrap_or(0);
        self.reset_detail_focus();
    }

    pub fn replace_items(&mut self, items: Vec<DialogItem>) {
        self.items = items;
        self.selected = 0;
        self.clamp_selection_to_visible();
        self.reset_detail_focus();
    }

    pub fn insert_query_char(&mut self, ch: char) {
        self.query.push(ch);
        self.clamp_selection_to_visible();
        self.reset_detail_focus();
    }

    pub fn pop_query_char(&mut self) -> bool {
        let changed = self.query.pop().is_some();
        if changed {
            self.clamp_selection_to_visible();
            self.reset_detail_focus();
        }
        changed
    }

    pub fn reset_detail_focus(&mut self) {
        self.detail_focused = false;
        self.detail_scroll = 0;
    }

    pub fn scroll_detail_next(&mut self) {
        self.detail_scroll = self
            .detail_scroll
            .saturating_add(1)
            .min(self.detail_scroll_max);
    }

    pub fn scroll_detail_previous(&mut self) {
        self.detail_scroll = self.detail_scroll.saturating_sub(1);
    }

    pub fn visible_items(&self) -> impl Iterator<Item = (usize, &DialogItem)> {
        self.items
            .iter()
            .enumerate()
            .filter(|(_, item)| self.item_matches_query(item))
    }

    fn clamp_selection_to_visible(&mut self) {
        if self.item_matches_query_at(self.selected) {
            return;
        }

        let first_visible = self.visible_items().next().map(|(index, _)| index);
        self.selected = first_visible.unwrap_or(0);
    }

    fn item_matches_query_at(&self, index: usize) -> bool {
        self.items
            .get(index)
            .map(|item| self.item_matches_query(item))
            .unwrap_or(false)
    }

    fn item_matches_query(&self, item: &DialogItem) -> bool {
        if self.kind == DialogKind::ConfigEditor {
            return true;
        }
        let query = self.query.trim();
        if query.is_empty() {
            return true;
        }

        let query = query.to_lowercase();
        item.id.to_lowercase().contains(&query)
            || item.label.to_lowercase().contains(&query)
            || item
                .detail
                .as_deref()
                .map(|detail| detail.to_lowercase().contains(&query))
                .unwrap_or(false)
    }

    pub fn selected_item(&self) -> Option<&DialogItem> {
        if self.item_matches_query_at(self.selected) {
            self.items.get(self.selected)
        } else {
            self.visible_items().next().map(|(_, item)| item)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackgroundShellTask {
    pub task_id: String,
    pub command: String,
    pub title: Option<String>,
    pub started: std::time::Instant,
}

const MAX_COMPOSER_UNDO_ENTRIES: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ComposerSnapshot {
    pub(crate) input_buffer: String,
    pub(crate) input_cursor: usize,
    pub(crate) shell_mode: bool,
    pub(crate) composer_tokens: Vec<ComposerToken>,
    pub(super) restored_command: Option<Arc<UserMessageContent>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ComposerUndoGroup {
    InsertWord,
    InsertWhitespace,
    Backspace,
    Delete,
    Discrete,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct ComposerUndoState {
    undo_stack: VecDeque<ComposerSnapshot>,
    redo_stack: Vec<ComposerSnapshot>,
    last_group: Option<ComposerUndoGroup>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SavedComposer {
    snapshot: ComposerSnapshot,
    undo: ComposerUndoState,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct ChatGptLoginLink {
    pub url: String,
    pub copy_targets: Vec<ratatui::layout::Rect>,
    pub copy_result: Option<Result<(), &'static str>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ChatGptView {
    pub title: String,
    pub login_link: Option<ChatGptLoginLink>,
    pub hint: String,
    pub items: Vec<String>,
    pub selected: usize,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TuiState {
    pub(crate) chatgpt: Option<ChatGptView>,
    pub input_buffer: String,
    pub input_cursor: usize,
    pub shell_mode: bool,
    pub composer_tokens: Vec<ComposerToken>,
    pub(super) restored_command: Option<Arc<UserMessageContent>>,
    composer_undo: ComposerUndoState,
    parent_composer: Option<SavedComposer>,
    pub timeline: Timeline,
    context: ContextPaneState,
    child_timeline: Option<ChildTranscriptState>,
    child_timeline_cache: HashMap<String, ChildTranscriptState>,
    child_timeline_cache_order: VecDeque<String>,
    child_session_summaries: HashMap<String, ChildSessionCacheSummary>,
    pub active_session: bool,
    pub(super) is_side: bool,
    pub pending_permission: Option<PermissionView>,
    /// 审批 prompt 的高亮选项；与 question prompt 共用 `ChoiceRow` 的移动语义。
    pub pending_permission_choice: ChoiceRow,
    pub pending_question: Option<PendingQuestionState>,
    pub slash_panel_selected: usize,
    pub slash_panel_dismissed: bool,
    pub slash_panel_query: String,
    pub phase: AppPhase,
    pub dialog: Option<DialogState>,
    pub mcp_servers: Vec<crate::tool::mcp::McpServerCatalogEntry>,
    pub mcp_updating: HashSet<String>,
    pub mcp_discovery: McpDiscoveryState,
    pub skill_cards: Vec<SkillCard>,
    pub provider_label: String,
    pub model_id: String,
    pub model_label: String,
    pub fast_mode_enabled: bool,
    pub fast_mode_tier: Option<String>,
    pub language: Option<crate::frontend::tui::i18n::Language>,
    pub model_token_usage: Option<ModelTokenUsage>,
    pub sidebar_model_token_usage: Option<ModelTokenUsage>,
    pub(super) last_cache: Option<CacheSample>,
    pub output_token_rate: Option<u64>,
    output_rate_graph: OutputRateGraph,
    /// 上下文压缩进行中：footer 指示条改用开火车式往返扫描，隐藏过期的 token 数字。
    pub compaction_active: bool,
    /// 压缩动画相对于全局 spinner 的起始帧，确保每次都从左→右填充开始。
    pub compaction_animation_start_frame: usize,
    pub reasoning_effort_label: Option<String>,
    pub display_mode: DisplayMode,
    pub thoughts_display: ThoughtsDisplayMode,
    pub tools_display: ToolsDisplayMode,
    pub permission_mode_label: String,
    pub(crate) pending_queue: String,
    pub session_id: Option<String>,
    pub background_shells: Vec<BackgroundShellTask>,
    pub historian_status: Option<(String, bool, bool)>,
    pub historian_report_options: super::components::historian_report::ReportOptions,
    pub git_branch: Option<String>,
    pub current_context_branch: String,
    pub active_tool_call_id: Option<String>,
    pub latest_todo: Option<TodoView>,
    pub retry: Option<RetryNoticeState>,
    retry_toast_scope: Option<RetryToastScope>,
    pub transcript_view: TranscriptViewState,
    pub transcript_scroll: usize,
    pub auto_scroll: bool,
    pub transcript_scrollbar_visible: bool,
    pub sidebar_hidden: bool,
    pub sidebar_forced_open: bool,
    pub skin: SkinState,
    pub config_edit: Option<ConfigEditState>,
    pub last_terminal_width: u16,
    pub child_navigation_prefix: bool,
    pub child_navigation_prefix_ticks_remaining: u8,
    pub tool_output_expanded: bool,
    pub tool_output_overrides: HashMap<String, bool>,
    pub(super) expanded_tool_groups: HashSet<String>,
    pub reasoning_display_overrides: HashSet<u64>,
    pub theme_id: String,
    pub custom_theme: Option<Theme>,
    terminal_bg: Option<Rgb>,
    pub redact_enabled: bool,
    pub fake_client: Option<crate::model::fake::FakeClient>,
    pub fake_installation_id: Option<String>,
    pub transcript_render_cache: TranscriptRenderCache,
    pub graphics_enabled: bool,
    last_transcript_total_rows: Option<usize>,
    pending_scroll_anchor_top: Option<usize>,
    pub status_spinner_frame: usize,
    pub toast: Option<ToastState>,
    pub quit_requested: bool,
    ignore_late_tool_events: bool,
    /// 当前文本选择范围（如果有）
    pub text_selection: Option<TextSelection>,
    /// 是否正在进行鼠标拖拽选择
    pub selection_in_progress: bool,
    /// The current press has emitted a drag event and must not trigger a click action.
    pub selection_dragged: bool,
    /// 最后渲染的 transcript 文本区域（content_area，不含 scrollbar 列，用于鼠标坐标映射）
    pub last_transcript_area: ratatui::layout::Rect,
    /// 最后渲染时已解析为 top-relative 的滚动顶部偏移（0 = 全文第一行可见）
    /// `transcript_scroll` 是 bottom-relative，选择锚点/高亮必须用 top-relative，否则
    /// 底部 auto-scroll 时会把点击映射到全文顶部不可见区域。
    pub last_transcript_scroll_top: usize,
    pub last_scrollbar_area: ratatui::layout::Rect,
    /// 最近一次软光标的屏幕坐标；draw 末尾把终端光标钉在这里，稳定 IME 预编辑位置。
    pub composer_cursor_position: Option<(u16, u16)>,
    pub transcript_scrollbar_drag: Option<usize>,
    /// 拖拽选择期间最后一次鼠标位置，用于边缘自动滚动
    pub selection_last_mouse: Option<(u16, u16)>,
}

impl Default for TuiState {
    fn default() -> Self {
        Self {
            input_buffer: String::new(),
            input_cursor: 0,
            shell_mode: false,
            composer_tokens: Vec::new(),
            restored_command: None,
            composer_undo: ComposerUndoState::default(),
            parent_composer: None,
            background_shells: Vec::new(),
            timeline: Timeline::default(),
            context: ContextPaneState::default(),
            child_timeline: None,
            child_timeline_cache: HashMap::new(),
            child_timeline_cache_order: VecDeque::new(),
            child_session_summaries: HashMap::new(),
            active_session: false,
            is_side: false,
            pending_permission: None,
            pending_permission_choice: ChoiceRow::default(),
            pending_question: None,
            slash_panel_selected: 0,
            slash_panel_dismissed: false,
            slash_panel_query: String::new(),
            phase: AppPhase::Idle,
            dialog: None,
            mcp_servers: Vec::new(),
            mcp_updating: HashSet::new(),
            mcp_discovery: McpDiscoveryState::Loading,
            skill_cards: Vec::new(),
            provider_label: "provider".into(),
            model_id: "pending-runtime-model".into(),
            model_label: "pending runtime model".into(),
            fast_mode_enabled: false,
            fast_mode_tier: None,
            language: None,
            model_token_usage: None,
            last_cache: None,
            sidebar_model_token_usage: None,
            output_token_rate: None,
            output_rate_graph: OutputRateGraph::default(),
            compaction_active: false,
            compaction_animation_start_frame: 0,
            reasoning_effort_label: None,
            display_mode: DisplayMode::default(),
            thoughts_display: ThoughtsDisplayMode::default(),
            tools_display: ToolsDisplayMode::default(),
            permission_mode_label: "default".into(),
            pending_queue: String::new(),
            session_id: None,
            historian_status: None,
            historian_report_options: Default::default(),
            git_branch: None,
            current_context_branch: crate::event_store::ROOT_CONTEXT_BRANCH_ID.into(),
            active_tool_call_id: None,
            latest_todo: None,
            retry: None,
            retry_toast_scope: None,
            transcript_view: TranscriptViewState::Parent,
            transcript_scroll: 0,
            auto_scroll: true,
            transcript_scrollbar_visible: true,
            sidebar_hidden: false,
            sidebar_forced_open: false,
            skin: SkinState::default(),
            config_edit: None,
            chatgpt: None,
            last_terminal_width: 0,
            child_navigation_prefix: false,
            child_navigation_prefix_ticks_remaining: 0,
            tool_output_expanded: false,
            tool_output_overrides: HashMap::new(),
            expanded_tool_groups: HashSet::new(),
            reasoning_display_overrides: HashSet::new(),
            theme_id: ThemeName::default().as_str().to_string(),
            custom_theme: None,
            terminal_bg: None,
            redact_enabled: false,
            fake_client: None,
            fake_installation_id: None,
            transcript_render_cache: TranscriptRenderCache::default(),
            graphics_enabled: false,
            last_transcript_total_rows: None,
            pending_scroll_anchor_top: None,
            status_spinner_frame: 0,
            toast: None,
            quit_requested: false,
            ignore_late_tool_events: false,
            text_selection: None,
            selection_in_progress: false,
            selection_dragged: false,
            last_transcript_area: ratatui::layout::Rect::default(),
            last_transcript_scroll_top: 0,
            last_scrollbar_area: ratatui::layout::Rect::default(),
            composer_cursor_position: None,
            transcript_scrollbar_drag: None,
            selection_last_mouse: None,
        }
    }
}

impl TuiState {
    pub fn is_read_only_child_view(&self) -> bool {
        self.transcript_view.is_child()
    }

    pub fn new(
        model_id: impl Into<String>,
        model_label: impl Into<String>,
        permission_mode_label: impl Into<String>,
    ) -> Self {
        Self {
            model_id: model_id.into(),
            model_label: model_label.into(),
            permission_mode_label: permission_mode_label.into(),
            ..Self::default()
        }
    }

    pub fn set_language(&mut self, language: Option<crate::frontend::tui::i18n::Language>) {
        let previous = self.language();
        self.language = language;
        if self.language() != previous {
            self.invalidate_transcript_cache();
        }
    }

    #[cfg(test)]
    pub fn effective_language(&self) -> crate::frontend::tui::i18n::Language {
        self.language()
    }

    pub fn language(&self) -> crate::frontend::tui::i18n::Language {
        self.language
            .unwrap_or_else(crate::frontend::tui::i18n::system_language)
    }

    pub fn translator(&self) -> crate::frontend::tui::i18n::Translator {
        crate::frontend::tui::i18n::Translator::new(self.language())
    }

    pub fn t_opt(&self, key: &str) -> Option<String> {
        self.translator().lookup(key)
    }

    pub fn t(&self, key: &str) -> String {
        self.translator().t(key)
    }

    pub fn t_fmt(&self, key: &str, args: &[(&str, &str)]) -> String {
        self.translator().t_fmt(key, args)
    }

    pub fn t_opt_fmt(&self, key: &str, args: &[(String, String)]) -> Option<String> {
        self.translator().lookup_fmt(key, args)
    }

    pub fn localized_notice(
        &self,
        mut notice: crate::session::NoticeEvent,
    ) -> crate::session::NoticeEvent {
        if let Some(message_id) = notice.message_id
            && let Some(message) = self.t_opt_fmt(message_id.key(), &notice.args)
        {
            notice.message = message;
        }
        notice
    }

    pub fn localized_error(
        &self,
        mut error: crate::session::ErrorEvent,
    ) -> crate::session::ErrorEvent {
        if let Some(failure) = error.model_failure {
            let diagnostic = error.message.clone();
            error.message = self.translator().model_failure_message(failure);
            error.details = Some(match error.details {
                Some(details) => format!("{diagnostic}\n{details}"),
                None => diagnostic,
            });
        } else if let Some(message_id) = error.message_id
            && let Some(message) = self.t_opt_fmt(message_id.key(), &error.args)
        {
            error.message = message;
        }
        error
    }

    pub fn localized_process_issue(
        &self,
        mut issue: crate::session::ProcessIssueEvent,
    ) -> crate::session::ProcessIssueEvent {
        if let Some(message_id) = issue.message_id
            && let Some(message) = self.t_opt(message_id.key())
        {
            issue.message = message;
        }
        issue
    }

    pub fn set_model(&mut self, model_id: impl Into<String>, model_label: impl Into<String>) {
        self.model_id = model_id.into();
        self.model_label = model_label.into();
    }

    pub fn set_fast_mode_enabled(&mut self, enabled: bool) {
        self.fast_mode_enabled = enabled;
        if !enabled {
            self.fast_mode_tier = None;
        }
    }

    pub fn set_fast_mode_tier(&mut self, tier: Option<String>) {
        self.fast_mode_enabled = tier.is_some();
        self.fast_mode_tier = tier;
    }

    pub fn set_model_context_window(&mut self, context_window_tokens: Option<u64>) {
        let existing = self.model_token_usage.take();
        let has_existing_usage = existing
            .as_ref()
            .is_some_and(|usage| usage.input_tokens > 0 || !usage.prompt_composition.is_empty());
        let resolved_window = context_window_tokens.or_else(|| {
            has_existing_usage
                .then_some(crate::agent::request_builder::DEFAULT_FALLBACK_CONTEXT_WINDOW_TOKENS)
        });
        self.model_token_usage = resolved_window.map(|context_window_tokens| {
            let (input_tokens, prompt_composition) = existing
                .map(|usage| (usage.input_tokens, usage.prompt_composition))
                .unwrap_or_default();
            ModelTokenUsage {
                used_tokens: input_tokens,
                context_window_tokens,
                input_tokens,
                output_tokens: 0,
                cached_tokens: 0,
                cache_report: None,
                prompt_composition,
            }
        });
        self.sidebar_model_token_usage = self.model_token_usage.clone();
        self.last_cache = None;
    }

    pub fn set_reasoning_effort_label(&mut self, label: Option<String>) {
        self.reasoning_effort_label = label;
    }

    #[cfg(test)]
    pub fn set_thoughts_display(&mut self, mode: ThoughtsDisplayMode) {
        if self.thoughts_display != mode {
            self.thoughts_display = mode;
            self.reasoning_display_overrides.clear();
            self.pending_scroll_anchor_top = None;
            self.invalidate_transcript_cache();
            self.last_transcript_total_rows = None;
        }
    }

    pub fn set_display_mode(&mut self, mode: DisplayMode) {
        let thoughts = mode.thoughts();
        let tools = mode.tools();
        if self.display_mode == mode
            && self.thoughts_display == thoughts
            && self.tools_display == tools
        {
            return;
        }
        self.display_mode = mode;
        self.thoughts_display = thoughts;
        self.tools_display = tools;
        self.invalidate_transcript_cache();
        self.last_transcript_total_rows = None;
    }

    #[cfg(test)]
    pub fn set_tools_display(&mut self, mode: ToolsDisplayMode) {
        if self.tools_display != mode {
            self.tools_display = mode;
            self.invalidate_transcript_cache();
            self.last_transcript_total_rows = None;
        }
    }

    pub fn theme(&self) -> Theme {
        if let Some(builtin) = ThemeName::parse(&self.theme_id) {
            Theme::for_name(builtin, self.status_spinner_frame, self.terminal_bg)
        } else {
            self.custom_theme
                .unwrap_or_else(Theme::dark)
                .resolve(self.status_spinner_frame, self.terminal_bg)
        }
    }

    pub fn transcript_theme(&self) -> Theme {
        if let Some(builtin) = ThemeName::parse(&self.theme_id) {
            Theme::for_name(builtin, 0, self.terminal_bg)
        } else {
            self.custom_theme
                .unwrap_or_else(Theme::dark)
                .resolve(0, self.terminal_bg)
        }
    }

    pub fn set_theme_name(&mut self, theme_name: ThemeName) {
        self.set_active_theme(theme_name.as_str().to_string(), None);
    }

    pub fn set_fake_client(&mut self, client: Option<crate::model::fake::FakeClient>) {
        self.fake_client = client;
    }

    pub fn set_terminal_bg(&mut self, terminal_bg: Option<Rgb>) {
        if self.terminal_bg != terminal_bg {
            self.terminal_bg = terminal_bg;
            self.invalidate_transcript_cache();
            self.last_transcript_total_rows = None;
        }
    }

    pub(crate) fn terminal_background(&self) -> Option<Rgb> {
        self.terminal_bg
    }

    pub fn set_active_theme(&mut self, theme_id: String, custom_theme: Option<Theme>) {
        if self.theme_id != theme_id || self.custom_theme != custom_theme {
            self.theme_id = theme_id;
            self.custom_theme = custom_theme;
            self.invalidate_transcript_cache();
            self.last_transcript_total_rows = None;
        }
    }

    pub fn is_historian_child_view(&self) -> bool {
        self.child_presentation()
            .is_some_and(|(agent, _)| agent == "historian")
    }

    pub(super) fn child_presentation(&self) -> Option<(&str, Option<&str>)> {
        let TranscriptViewState::Child { agent_name, .. } = &self.transcript_view else {
            return None;
        };
        Some((agent_name, self.child_timeline.as_ref()?.model.as_deref()))
    }

    pub fn set_historian_report_options(
        &mut self,
        options: super::components::historian_report::ReportOptions,
    ) {
        if self.historian_report_options != options {
            self.historian_report_options = options;
            self.invalidate_transcript_cache();
            self.last_transcript_total_rows = None;
        }
    }

    pub fn set_tool_output_expanded(&mut self, expanded: bool) {
        if self.tool_output_expanded != expanded {
            self.tool_output_expanded = expanded;
            self.invalidate_transcript_cache();
            self.last_transcript_total_rows = None;
        }
    }

    pub(super) fn tool_output_is_expanded(&self, call_id: &str) -> bool {
        TranscriptView::new(self).tool_output_is_expanded(call_id)
    }

    pub(super) fn toggle_turn_process(&mut self, index: usize, now: std::time::Instant) {
        let timeline = self.active_timeline_mut();
        let Some(opening) = timeline.toggle_turn_process(index) else {
            return;
        };
        let revision = timeline.item_revisions()[index];
        self.transcript_render_cache
            .start_fold(index, revision, opening, now);
        self.on_timeline_changed();
        self.last_transcript_total_rows = None;
    }

    pub(super) fn toggle_tool_group(&mut self, first_call_id: &str, row: u16) {
        let expanding = !self.expanded_tool_groups.remove(first_call_id);
        if expanding {
            self.expanded_tool_groups.insert(first_call_id.to_owned());
        }
        self.anchor_tool_click(row, expanding);
        self.transcript_render_cache.invalidate_row_metadata();
        self.on_timeline_changed();
        self.last_transcript_total_rows = None;
    }

    pub(super) fn toggle_tool_output_at(&mut self, call_id: &str, row: u16) {
        let absolute_row =
            self.last_transcript_scroll_top + usize::from(row - self.last_transcript_area.y);
        let cache = &self.transcript_render_cache;
        if let Some(index) = cache.item_at_row(cache.source_row(absolute_row))
            && TranscriptView::new(self).is_grouped_tool(index)
        {
            self.anchor_tool_click(row, !self.tool_output_is_expanded(call_id));
        }
        self.toggle_tool_output(call_id);
    }

    fn anchor_tool_click(&mut self, row: u16, expanding: bool) {
        let area = self.last_transcript_area;
        let shift = if expanding {
            row.saturating_sub(area.y + area.height / 2)
        } else {
            0
        };
        self.pending_scroll_anchor_top = Some(self.last_transcript_scroll_top + usize::from(shift));
    }

    pub fn toggle_tool_output(&mut self, call_id: &str) {
        let expanded = !self.tool_output_is_expanded(call_id);
        self.tool_output_overrides
            .insert(call_id.to_string(), expanded);
        self.invalidate_transcript_cache();
        self.last_transcript_total_rows = None;
    }

    pub fn toggle_reasoning_display(&mut self, uid: u64) {
        if !matches!(
            self.thoughts_display,
            ThoughtsDisplayMode::Full | ThoughtsDisplayMode::Scroll | ThoughtsDisplayMode::Titles
        ) {
            return;
        }
        if !self.reasoning_display_overrides.remove(&uid) {
            self.reasoning_display_overrides.insert(uid);
        }
        if self.last_transcript_total_rows.is_some() {
            self.pending_scroll_anchor_top = Some(self.last_transcript_scroll_top);
        }
        self.invalidate_transcript_cache();
        self.last_transcript_total_rows = None;
    }

    pub fn set_sidebar_preference(&mut self, hidden: bool, forced_open: bool) {
        self.skin.panel.cancel_drag();
        self.sidebar_hidden = hidden;
        self.sidebar_forced_open = !hidden && forced_open;
        if !self.sidebar_visible(self.last_terminal_width) {
            self.skin.reset_geometry();
        }
    }

    pub fn toggle_sidebar(&mut self) {
        let visible = self.sidebar_visible(self.last_terminal_width);
        self.set_sidebar_preference(visible, !visible);
    }

    pub fn sidebar_visible(&self, terminal_width: u16) -> bool {
        terminal_width >= SIDEBAR_MIN_TERMINAL_WIDTH
            && !self.is_read_only_child_view()
            && !self.sidebar_hidden
            && (self.sidebar_forced_open || terminal_width > 120)
    }

    pub(super) fn sidebar_allowed(&self, terminal_width: u16) -> bool {
        terminal_width >= SIDEBAR_MIN_TERMINAL_WIDTH
            && !self.is_read_only_child_view()
            && self.chatgpt.is_none()
            && self.pending_permission.is_none()
            && self.pending_question.is_none()
            && !self.dialog_is_open()
    }

    pub(super) fn sidebar_available(&self, terminal_width: u16) -> bool {
        self.sidebar_allowed(terminal_width) && self.sidebar_visible(terminal_width)
    }

    pub fn set_transcript_scrollbar_visible(&mut self, visible: bool) {
        if self.transcript_scrollbar_visible != visible {
            self.transcript_scrollbar_visible = visible;
            self.invalidate_transcript_cache();
            self.last_transcript_total_rows = None;
        }
    }

    pub fn set_token_usage(&mut self, usage: ModelTokenUsage) {
        self.last_cache = usage.cache_sample();
        self.sidebar_model_token_usage = Some(usage.clone());
        self.model_token_usage = Some(usage);
    }

    pub fn apply_live_token_usage(&mut self, usage: ModelTokenUsage) {
        self.model_token_usage = Some(usage);
    }

    pub fn commit_sidebar_token_usage(&mut self) {
        self.sidebar_model_token_usage = self.model_token_usage.clone();
    }

    pub fn dialog(&self) -> Option<&DialogState> {
        self.dialog.as_ref()
    }

    pub fn show_dashboard(&self) -> bool {
        !self.active_session
            && self.active_timeline().items().is_empty()
            && self.pending_permission.is_none()
            && self.pending_question.is_none()
    }

    pub fn active_phase(&self) -> AppPhase {
        if self.is_read_only_child_view() {
            self.child_timeline
                .as_ref()
                .map(|state| state.phase)
                .unwrap_or(self.phase)
        } else {
            self.phase
        }
    }

    pub fn active_timeline(&self) -> &Timeline {
        if self.is_read_only_child_view() {
            self.child_timeline
                .as_ref()
                .map(|state| &state.timeline)
                .unwrap_or(&self.timeline)
        } else {
            &self.timeline
        }
    }

    pub(super) fn active_timeline_mut(&mut self) -> &mut Timeline {
        if self.is_read_only_child_view()
            && let Some(child) = self.child_timeline.as_mut()
        {
            return &mut child.timeline;
        }
        &mut self.timeline
    }

    pub(super) fn set_interaction_waiting(&mut self, child_id: Option<&str>, waiting: bool) {
        if let Some(id) = child_id {
            if let Some(child) = self
                .child_timeline
                .as_mut()
                .filter(|child| child.session_id == id)
                .or_else(|| self.child_timeline_cache.get_mut(id))
            {
                child.timeline.set_turn_waiting(waiting);
            }
        } else {
            self.timeline.set_turn_waiting(waiting);
        }
    }

    pub fn seal_active_reasoning(&mut self, observed_at: std::time::Instant) {
        if self.is_read_only_child_view()
            && let Some(child) = self.child_timeline.as_mut()
        {
            child.timeline.seal_active_reasoning(observed_at);
            return;
        }
        self.timeline.seal_active_reasoning(observed_at);
    }

    pub(crate) fn active_cache_sample(&self) -> Option<CacheSample> {
        if self.is_read_only_child_view() {
            self.child_timeline.as_ref()?.last_cache
        } else {
            self.last_cache
        }
    }

    pub fn active_sidebar_model_token_usage(&self) -> Option<&ModelTokenUsage> {
        if self.is_read_only_child_view() {
            self.child_timeline
                .as_ref()
                .and_then(|state| state.model_token_usage.as_ref())
        } else {
            self.sidebar_model_token_usage.as_ref()
        }
    }

    pub fn active_model_token_usage(&self) -> Option<&ModelTokenUsage> {
        if self.is_read_only_child_view() {
            self.child_timeline
                .as_ref()
                .and_then(|state| state.model_token_usage.as_ref())
        } else {
            self.model_token_usage.as_ref()
        }
    }

    pub fn active_output_token_rate(&self) -> Option<u64> {
        if self.is_read_only_child_view() {
            self.child_timeline
                .as_ref()
                .and_then(|state| state.output_token_rate)
        } else {
            self.output_token_rate
        }
    }

    pub fn set_output_token_rate(&mut self, rate: Option<u64>) {
        self.output_token_rate = rate;
    }

    pub fn child_output_token_rate(&self, child_session_id: &str) -> Option<u64> {
        self.child_timeline
            .as_ref()
            .filter(|child| child.session_id == child_session_id)
            .and_then(|child| child.output_token_rate)
            .or_else(|| {
                self.child_timeline_cache
                    .get(child_session_id)
                    .and_then(|child| child.output_token_rate)
            })
    }

    pub fn clear_all_output_token_rates(&mut self) {
        self.output_token_rate = None;
        self.output_rate_graph.clear();
        if let Some(child) = self.child_timeline.as_mut() {
            child.output_token_rate = None;
        }
        for child in self.child_timeline_cache.values_mut() {
            child.output_token_rate = None;
        }
    }

    pub fn output_rate_graph(&self) -> &OutputRateGraph {
        &self.output_rate_graph
    }

    pub fn push_output_rate_graph_sample(&mut self, rate: Option<u64>) {
        let view_id = if self.is_read_only_child_view() {
            self.child_timeline
                .as_ref()
                .map(|child| child.session_id.clone())
        } else {
            None
        };
        self.output_rate_graph.push(view_id.as_deref(), rate);
    }

    pub fn set_child_output_token_rate(&mut self, child_session_id: &str, rate: Option<u64>) {
        if self
            .child_timeline
            .as_ref()
            .is_some_and(|child| child.session_id == child_session_id)
        {
            if let Some(child) = self.child_timeline.as_mut() {
                child.output_token_rate = rate;
            }
            return;
        }
        if !self.child_timeline_cache.contains_key(child_session_id) {
            self.cache_child_timeline(ChildTranscriptState::empty(child_session_id));
        }
        if let Some(child) = self.child_timeline_cache.get_mut(child_session_id) {
            child.output_token_rate = rate;
        }
    }

    pub fn merge_parent_prompt_composition(&self, usage: &mut TokenUsageEvent) {
        merge_prompt_composition(self.model_token_usage.as_ref(), usage);
    }

    pub fn merge_child_prompt_composition(&self, child_session_id: &str, event: &mut SessionEvent) {
        let SessionEvent::TokenUsage(usage) = event else {
            return;
        };
        let previous = self
            .child_timeline
            .as_ref()
            .filter(|child| child.session_id == child_session_id)
            .and_then(|child| child.model_token_usage.as_ref())
            .or_else(|| {
                self.child_timeline_cache
                    .get(child_session_id)
                    .and_then(|child| child.model_token_usage.as_ref())
            });
        merge_prompt_composition(previous, usage);
    }

    pub fn active_compaction_animation_start_frame(&self) -> Option<usize> {
        let (active, start_frame) = if self.is_read_only_child_view() {
            self.child_timeline
                .as_ref()
                .map(|state| {
                    (
                        state.compaction_active,
                        state.compaction_animation_start_frame,
                    )
                })
                .unwrap_or((false, 0))
        } else {
            (
                self.compaction_active,
                self.compaction_animation_start_frame,
            )
        };
        active.then_some(start_frame)
    }

    pub fn active_context(&self) -> &ContextPaneState {
        if self.is_read_only_child_view() {
            self.child_timeline
                .as_ref()
                .map(|state| &state.context)
                .unwrap_or(&self.context)
        } else {
            &self.context
        }
    }

    pub fn active_context_open_detail(&self) -> Option<ContextOpenDetailView> {
        let context = self.active_context();
        context
            .open_detail
            .as_ref()
            .and_then(|target| project_context_open_detail(context, target))
    }

    #[cfg(test)]
    pub fn set_parent_context_for_test(&mut self, context: ContextPaneState) {
        self.context = context;
    }

    #[cfg(test)]
    pub fn set_child_context_for_test(&mut self, context: ContextPaneState) {
        if let Some(child) = self.child_timeline.as_mut() {
            child.context = context;
        }
    }

    pub fn sync_context_picker_preview(&mut self) {
        let read_only_child_view = self.is_read_only_child_view();
        let Some(dialog) = self
            .dialog
            .as_mut()
            .filter(|dialog| dialog.kind == DialogKind::ContextPicker)
        else {
            return;
        };

        if read_only_child_view {
            if let Some(child) = self.child_timeline.as_mut() {
                sync_context_picker_preview_for(dialog, &mut child.context);
            }
            return;
        }

        sync_context_picker_preview_for(dialog, &mut self.context);
    }

    pub fn update_context_picker_detail_viewport(&mut self, width: u16, height: u16) {
        let max_scroll = self.context_picker_detail_max_scroll(width, height);
        let Some(dialog) = self
            .dialog
            .as_mut()
            .filter(|dialog| dialog.kind == DialogKind::ContextPicker)
        else {
            return;
        };
        dialog.detail_scroll_max = max_scroll;
        dialog.detail_scroll = dialog.detail_scroll.min(max_scroll);
    }

    fn context_picker_detail_max_scroll(&self, width: u16, height: u16) -> u16 {
        let Some(detail) = self.active_context_open_detail() else {
            return 0;
        };
        let width = width as usize;
        if width == 0 || height == 0 {
            return 0;
        }

        let mut rows = measure::wrapped_row_count(&detail.title, width);
        if !detail.badges.is_empty() {
            rows = rows.saturating_add(measure::wrapped_row_count(
                &detail.badges.join(" · "),
                width,
            ));
        }
        if !detail.lines.is_empty() {
            rows = rows.saturating_add(1);
            rows = rows.saturating_add(
                detail
                    .lines
                    .iter()
                    .map(|line| measure::wrapped_row_count(line, width))
                    .sum::<usize>(),
            );
        }

        u16::try_from(measure::max_scroll(rows, height)).unwrap_or(u16::MAX)
    }

    pub fn open_context_detail(&mut self, target: Option<ContextDetailTarget>) {
        if self.is_read_only_child_view()
            && let Some(child) = self.child_timeline.as_mut()
        {
            child.context.open_detail = target;
            return;
        }

        self.context.open_detail = target;
    }

    pub fn mark_session_active(&mut self) {
        self.active_session = true;
    }

    pub fn push_queued_user_message_preview(&mut self, submission: UserMessageSubmission) {
        if self.timeline.items().iter().any(|item| {
            matches!(
                item,
                TimelineItem::User(message)
                    if message.submission_id.as_deref() == Some(submission.id.as_str())
                        && message.queued
            )
        }) {
            return;
        }
        self.active_session = true;
        self.timeline
            .push_user_message(UserMessageEvent::queued_submission(submission));
        self.reset_slash_panel();
    }

    pub fn activate_queued_user_message(&mut self, submission_id: &str) -> bool {
        if !self.timeline.activate_queued_user_message(submission_id) {
            return false;
        }

        self.active_session = true;
        self.begin_user_turn_state();
        true
    }

    fn begin_user_turn_state(&mut self) {
        self.phase = AppPhase::Running;
        self.active_tool_call_id = None;
        self.ignore_late_tool_events = false;
        self.reset_slash_panel();
    }

    pub fn dialog_mut(&mut self) -> Option<&mut DialogState> {
        self.dialog.as_mut()
    }

    pub fn dialog_is_open(&self) -> bool {
        self.dialog.is_some()
    }

    pub fn open_dialog(&mut self, dialog: DialogState) {
        self.skin.reset_geometry();
        self.dialog = Some(dialog);
    }

    pub fn close_dialog(&mut self) {
        self.dialog = None;
    }

    pub fn set_skill_cards(&mut self, cards: Vec<SkillCard>) {
        self.skill_cards = cards;
    }

    pub fn set_mcp_servers(&mut self, servers: Vec<crate::tool::mcp::McpServerCatalogEntry>) {
        self.mcp_servers = servers;
        self.mcp_discovery = McpDiscoveryState::Ready;
    }

    pub fn update_mcp_server(&mut self, server: crate::tool::mcp::McpServerCatalogEntry) {
        if let Some(existing) = self
            .mcp_servers
            .iter_mut()
            .find(|item| item.name == server.name)
        {
            *existing = server;
        } else {
            self.mcp_servers.push(server);
        }
    }

    pub fn set_mcp_server_updating(&mut self, name: String, updating: bool) {
        if updating {
            self.mcp_updating.insert(name);
        } else {
            self.mcp_updating.remove(&name);
        }
    }

    pub(super) fn mcp_tools(&self, name: &str) -> &[crate::tool::mcp::McpToolCatalogEntry] {
        self.mcp_servers
            .iter()
            .find(|server| server.name == name)
            .map(|server| server.status.tools())
            .unwrap_or_default()
    }

    pub fn set_input(&mut self, input: impl Into<String>) {
        self.input_buffer = input.into().replace(COMPOSER_ATTACHMENT_MARKER, "");
        self.input_cursor = self.input_buffer.len();
        self.composer_tokens.clear();
        self.restored_command = None;
        self.clear_composer_undo();
        self.sync_input_phase();
        self.sync_slash_panel();
    }

    pub(crate) fn replace_input_preserving_undo(&mut self, input: impl Into<String>) {
        let next = input.into().replace(COMPOSER_ATTACHMENT_MARKER, "");
        if next == self.input_buffer && self.composer_tokens.is_empty() {
            self.input_cursor = self.input_buffer.len();
            self.sync_input_phase();
            self.sync_slash_panel();
            return;
        }
        self.record_composer_undo(ComposerUndoGroup::Discrete);
        self.input_buffer = next;
        self.input_cursor = self.input_buffer.len();
        self.composer_tokens.clear();
        self.sync_input_phase();
        self.sync_slash_panel();
    }

    pub fn set_composer_content(&mut self, content: UserMessageContent) {
        self.record_composer_undo(ComposerUndoGroup::Discrete);
        self.shell_mode = false;
        let mut parts = content.parts().into_iter().peekable();
        self.input_buffer.clear();
        self.composer_tokens.clear();
        for name in &content.selected_skills {
            self.input_buffer.push(COMPOSER_ATTACHMENT_MARKER);
            let token = ComposerToken::skill(name.clone());
            token.record_skill_material(&content.skill_material);
            self.composer_tokens.push(token);
        }

        let mut labeler = ComposerTokenLabeler::default();
        while let Some(part) = parts.next() {
            match part {
                UserMessagePart::Text { text }
                    if matches!(
                        parts.peek(),
                        Some(UserMessagePart::Attachment { attachment })
                            if text == labeler.next_attachment_label(attachment)
                    ) => {}
                UserMessagePart::Text { text } => self.input_buffer.push_str(&text),
                UserMessagePart::Command { invocation, .. } => {
                    self.input_buffer.push_str(&invocation)
                }
                UserMessagePart::Attachment { attachment } => {
                    labeler.attachment_label(&attachment);
                    self.input_buffer.push(COMPOSER_ATTACHMENT_MARKER);
                    self.composer_tokens
                        .push(ComposerToken::Attachment(attachment));
                }
            }
        }
        self.restored_command =
            matches!(content.parts.as_slice(), [UserMessagePart::Command { .. }])
                .then(|| Arc::new(content));
        self.input_cursor = self.input_buffer.len();
        self.assert_composer_token_invariant();
        self.sync_input_phase();
        self.sync_slash_panel();
    }

    pub fn clear_input(&mut self) {
        self.input_buffer.clear();
        self.input_cursor = 0;
        self.composer_tokens.clear();
        self.restored_command = None;
        self.clear_composer_undo();
        self.sync_input_phase();
        self.sync_slash_panel();
    }

    fn enter_child_composer(&mut self) {
        if !self.transcript_view.is_child() {
            self.parent_composer = Some(self.take_composer());
        }
        self.shell_mode = false;
        self.clear_input();
    }

    fn leave_child_composer(&mut self) {
        if let Some(composer) = self.parent_composer.take() {
            self.restore_composer(composer);
        }
    }

    pub(super) fn take_composer(&mut self) -> SavedComposer {
        self.break_composer_undo_group();
        SavedComposer {
            snapshot: ComposerSnapshot {
                input_buffer: std::mem::take(&mut self.input_buffer),
                input_cursor: std::mem::take(&mut self.input_cursor),
                shell_mode: std::mem::take(&mut self.shell_mode),
                composer_tokens: std::mem::take(&mut self.composer_tokens),
                restored_command: self.restored_command.take(),
            },
            undo: std::mem::take(&mut self.composer_undo),
        }
    }

    pub(super) fn restore_composer(&mut self, composer: SavedComposer) {
        self.restore_composer_snapshot(composer.snapshot);
        self.composer_undo = composer.undo;
    }

    pub(super) fn composer_snapshot(&self) -> ComposerSnapshot {
        ComposerSnapshot {
            input_buffer: self.input_buffer.clone(),
            input_cursor: self.input_cursor,
            shell_mode: self.shell_mode,
            composer_tokens: self.composer_tokens.clone(),
            restored_command: self.restored_command.clone(),
        }
    }

    pub(super) fn restore_composer_snapshot(&mut self, snapshot: ComposerSnapshot) {
        let mut cursor = snapshot.input_cursor.min(snapshot.input_buffer.len());
        while cursor > 0 && !snapshot.input_buffer.is_char_boundary(cursor) {
            cursor -= 1;
        }
        self.input_buffer = snapshot.input_buffer;
        self.input_cursor = cursor;
        self.shell_mode = snapshot.shell_mode;
        self.composer_tokens = snapshot.composer_tokens;
        self.restored_command = snapshot.restored_command;
        self.assert_composer_token_invariant();
        self.sync_input_phase();
        self.sync_slash_panel();
    }

    pub(crate) fn record_composer_undo(&mut self, group: ComposerUndoGroup) {
        let coalesce = matches!(
            (self.composer_undo.last_group, group),
            (
                Some(ComposerUndoGroup::InsertWord),
                ComposerUndoGroup::InsertWord | ComposerUndoGroup::InsertWhitespace
            ) | (
                Some(ComposerUndoGroup::InsertWhitespace),
                ComposerUndoGroup::InsertWhitespace
            ) | (
                Some(ComposerUndoGroup::Backspace),
                ComposerUndoGroup::Backspace
            ) | (Some(ComposerUndoGroup::Delete), ComposerUndoGroup::Delete)
        );
        if !coalesce {
            if self.composer_undo.undo_stack.len() >= MAX_COMPOSER_UNDO_ENTRIES {
                self.composer_undo.undo_stack.pop_front();
            }
            let snapshot = self.composer_snapshot();
            self.composer_undo.undo_stack.push_back(snapshot);
        }
        self.restored_command = None;
        self.composer_undo.redo_stack.clear();
        self.composer_undo.last_group = Some(group);
    }

    pub(crate) fn break_composer_undo_group(&mut self) {
        self.composer_undo.last_group = None;
    }

    pub(crate) fn clear_composer_undo(&mut self) {
        self.composer_undo.undo_stack.clear();
        self.composer_undo.redo_stack.clear();
        self.composer_undo.last_group = None;
    }

    pub(crate) fn undo_composer_edit(&mut self) -> bool {
        let Some(previous) = self.composer_undo.undo_stack.pop_back() else {
            return false;
        };
        let current = self.composer_snapshot();
        self.composer_undo.redo_stack.push(current);
        self.composer_undo.last_group = None;
        self.restore_composer_snapshot(previous);
        true
    }

    pub(crate) fn redo_composer_edit(&mut self) -> bool {
        let Some(next) = self.composer_undo.redo_stack.pop() else {
            return false;
        };
        if self.composer_undo.undo_stack.len() >= MAX_COMPOSER_UNDO_ENTRIES {
            self.composer_undo.undo_stack.pop_front();
        }
        let current = self.composer_snapshot();
        self.composer_undo.undo_stack.push_back(current);
        self.composer_undo.last_group = None;
        self.restore_composer_snapshot(next);
        true
    }

    pub fn enter_shell_mode(&mut self) {
        self.shell_mode = true;
        self.sync_slash_panel();
    }

    pub fn exit_shell_mode(&mut self) {
        self.shell_mode = false;
        self.sync_input_phase();
        self.sync_slash_panel();
    }

    pub fn composer_content(&self) -> UserMessageContent {
        self.assert_composer_token_invariant();
        if let Some(content) = &self.restored_command {
            return content.as_ref().clone();
        }
        let mut tokens = self.composer_tokens.iter();
        let mut parts = Vec::new();
        let mut content = UserMessageContent::default();
        let mut text = String::new();
        let mut labeler = ComposerTokenLabeler::default();

        let flush_text = |parts: &mut Vec<UserMessagePart>, text: &mut String| {
            if !text.is_empty() {
                parts.push(UserMessagePart::Text {
                    text: std::mem::take(text),
                });
            }
        };

        for ch in self.input_buffer.chars() {
            if ch == COMPOSER_ATTACHMENT_MARKER {
                flush_text(&mut parts, &mut text);
                match tokens.next() {
                    Some(ComposerToken::Attachment(attachment)) => {
                        parts.push(UserMessagePart::Text {
                            text: labeler.attachment_label(attachment),
                        });
                        parts.push(UserMessagePart::Attachment {
                            attachment: attachment.clone(),
                        });
                    }
                    Some(ComposerToken::Skill { name, material }) => {
                        content.selected_skills.push(name.clone());
                        content.skill_material.extend(material.get().cloned());
                    }
                    Some(ComposerToken::PastedText(pasted)) => {
                        parts.push(UserMessagePart::Text {
                            text: pasted.clone(),
                        });
                    }
                    None => unreachable!("composer token invariant violated"),
                }
            } else {
                text.push(ch);
            }
        }
        flush_text(&mut parts, &mut text);
        content.replace_parts(parts);
        content
    }

    pub fn clear_composer_tokens(&mut self) {
        self.composer_tokens.clear();
        self.input_buffer
            .retain(|ch| ch != COMPOSER_ATTACHMENT_MARKER);
        self.input_cursor = self.input_cursor.min(self.input_buffer.len());
        self.sync_input_phase();
        self.sync_slash_panel();
    }

    pub fn add_composer_attachment(&mut self, attachment: UserAttachment) {
        self.insert_composer_token(ComposerToken::Attachment(attachment));
    }

    pub fn add_composer_pasted_text(&mut self, text: String) {
        self.insert_composer_token(ComposerToken::PastedText(text));
    }

    pub fn add_composer_skill(&mut self, name: String) -> bool {
        if self
            .composer_tokens
            .iter()
            .any(|token| token.skill_name() == Some(name.as_str()))
        {
            return false;
        }
        self.insert_composer_token(ComposerToken::skill(name));
        true
    }

    fn insert_composer_token(&mut self, token: ComposerToken) {
        self.assert_composer_token_invariant();
        self.record_composer_undo(ComposerUndoGroup::Discrete);
        self.input_cursor = self.input_cursor.min(self.input_buffer.len());
        while self.input_cursor > 0 && !self.input_buffer.is_char_boundary(self.input_cursor) {
            self.input_cursor -= 1;
        }
        let token_index = self
            .input_buffer
            .get(..self.input_cursor)
            .map(|prefix| {
                prefix
                    .chars()
                    .filter(|ch| *ch == COMPOSER_ATTACHMENT_MARKER)
                    .count()
            })
            .unwrap_or(0);
        self.composer_tokens.insert(token_index, token);
        self.input_buffer
            .insert(self.input_cursor, COMPOSER_ATTACHMENT_MARKER);
        self.input_cursor += COMPOSER_ATTACHMENT_MARKER.len_utf8();
        self.sync_input_phase();
        self.sync_slash_panel();
    }

    pub fn remove_composer_token_at_marker(&mut self, marker_start: usize) -> bool {
        self.assert_composer_token_invariant();
        let marker_start = marker_start.min(self.input_buffer.len());
        let marker_index = self
            .input_buffer
            .get(..marker_start)
            .map(|prefix| {
                prefix
                    .chars()
                    .filter(|ch| *ch == COMPOSER_ATTACHMENT_MARKER)
                    .count()
            })
            .unwrap_or(0);
        let marker_end = marker_start.saturating_add(COMPOSER_ATTACHMENT_MARKER.len_utf8());
        if self.input_buffer.get(marker_start..marker_end) != Some(COMPOSER_ATTACHMENT_MARKER_STR) {
            return false;
        }

        self.record_composer_undo(ComposerUndoGroup::Discrete);
        self.input_buffer.drain(marker_start..marker_end);
        self.composer_tokens.get(marker_index).unwrap_or_else(|| {
            panic!("composer token marker {marker_index} has no matching token")
        });
        self.composer_tokens.remove(marker_index);
        self.input_cursor = marker_start.min(self.input_buffer.len());
        self.sync_input_phase();
        self.sync_slash_panel();
        true
    }

    pub(crate) fn assert_composer_token_invariant(&self) {
        let markers = self
            .input_buffer
            .chars()
            .filter(|ch| *ch == COMPOSER_ATTACHMENT_MARKER)
            .count();
        assert_eq!(
            markers,
            self.composer_tokens.len(),
            "composer token markers must match tokens"
        );
    }

    pub fn sync_input_phase(&mut self) {
        if self.pending_permission.is_some()
            || self.pending_question.is_some()
            || matches!(
                self.phase,
                AppPhase::Running | AppPhase::WaitingForPermission | AppPhase::Quitting
            )
        {
            return;
        }

        self.phase = if self.input_buffer.is_empty() && self.composer_tokens.is_empty() {
            AppPhase::Idle
        } else {
            AppPhase::Editing
        };
    }

    #[cfg(test)]
    pub fn transcript_scroll_offset(&self) -> usize {
        self.transcript_scroll
    }

    pub fn slash_panel_is_open(&self) -> bool {
        !self.shell_mode
            && !self.is_read_only_child_view()
            && self.dialog.is_none()
            && self.pending_permission.is_none()
            && self.pending_question.is_none()
            && !self.slash_panel_dismissed
            && slash::completion_query(&self.input_buffer).is_some()
    }

    pub fn dismiss_slash_panel(&mut self) {
        self.slash_panel_dismissed = true;
    }

    pub fn reset_slash_panel(&mut self) {
        self.slash_panel_selected = 0;
        self.slash_panel_dismissed = false;
        self.slash_panel_query.clear();
    }

    pub fn sync_slash_panel(&mut self) {
        if self.shell_mode {
            self.reset_slash_panel();
            return;
        }
        if self.pending_permission.is_some() || self.pending_question.is_some() {
            return;
        }

        let Some(query) = slash::completion_query(&self.input_buffer) else {
            self.reset_slash_panel();
            return;
        };

        if self.slash_panel_query != query {
            query.clone_into(&mut self.slash_panel_query);
            self.slash_panel_selected = 0;
            self.slash_panel_dismissed = false;
        }
    }

    #[cfg(test)]
    pub fn transcript_is_at_bottom(&self, total_rows: usize, viewport_rows: u16) -> bool {
        measure::is_at_bottom(total_rows, viewport_rows, self.transcript_scroll)
    }

    pub fn scroll_transcript_up(&mut self, rows: usize) {
        self.transcript_scroll = self.transcript_scroll.saturating_add(rows);
        if let Some(total_rows) = self.last_transcript_total_rows {
            self.transcript_scroll = self.transcript_scroll.min(measure::max_scroll(
                total_rows,
                self.last_transcript_area.height,
            ));
        }
        self.auto_scroll = self.transcript_scroll == 0;
    }

    pub fn scroll_transcript_down(&mut self, rows: usize) {
        self.transcript_scroll = self.transcript_scroll.saturating_sub(rows);
        self.auto_scroll = self.transcript_scroll == 0;
    }

    pub fn scroll_transcript_to_bottom(&mut self) {
        self.transcript_scroll = 0;
        self.auto_scroll = true;
        self.pending_scroll_anchor_top = None;
    }

    pub(crate) fn scroll_transcript_to_top_row(&mut self, top_row: usize) {
        let max_scroll = self
            .last_transcript_total_rows
            .map(|total_rows| measure::max_scroll(total_rows, self.last_transcript_area.height))
            .unwrap_or(0);
        self.transcript_scroll = max_scroll.saturating_sub(top_row.min(max_scroll));
        self.auto_scroll = self.transcript_scroll == 0;
    }

    pub(crate) fn transcript_scrollbar(&self) -> Option<super::scrollbar::ScrollbarGeometry> {
        super::scrollbar::ScrollbarGeometry::new(
            usize::from(self.last_scrollbar_area.height),
            self.last_transcript_total_rows?,
            usize::from(self.last_transcript_area.height),
            self.last_transcript_scroll_top,
        )
    }

    #[cfg(test)]
    pub(crate) fn set_transcript_scrollbar_for_test(
        &mut self,
        scrollbar_area: ratatui::layout::Rect,
        transcript_area: ratatui::layout::Rect,
        total_rows: usize,
        top_row: usize,
    ) {
        self.last_scrollbar_area = scrollbar_area;
        self.last_transcript_area = transcript_area;
        self.last_transcript_total_rows = Some(total_rows);
        self.last_transcript_scroll_top = top_row;
    }

    pub fn sync_transcript_viewport_rows_with_reflow(
        &mut self,
        total_rows: usize,
        width_reflowed: bool,
    ) {
        if let Some(anchor_top) = self.pending_scroll_anchor_top.take()
            && !width_reflowed
        {
            let max_scroll = measure::max_scroll(total_rows, self.last_transcript_area.height);
            self.transcript_scroll = max_scroll.saturating_sub(anchor_top.min(max_scroll));
            self.auto_scroll = self.transcript_scroll == 0;
            self.last_transcript_total_rows = Some(total_rows);
            return;
        }

        if !width_reflowed
            && !self.auto_scroll
            && let Some(previous_total_rows) = self.last_transcript_total_rows
            && total_rows > previous_total_rows
        {
            let delta = total_rows.saturating_sub(previous_total_rows);
            self.transcript_scroll = self.transcript_scroll.saturating_add(delta);
        }

        let max_scroll = measure::max_scroll(total_rows, self.last_transcript_area.height);
        self.transcript_scroll = self.transcript_scroll.min(max_scroll);
        self.auto_scroll = self.transcript_scroll == 0;
        self.last_transcript_total_rows = Some(total_rows);
    }

    pub fn set_permission_mode_label(&mut self, label: impl Into<String>) {
        self.permission_mode_label = label.into();
    }

    pub fn set_git_branch(&mut self, branch: Option<String>) {
        self.git_branch = branch;
    }

    pub fn set_current_context_branch(&mut self, branch_id: impl Into<String>) {
        self.current_context_branch = branch_id.into();
    }

    pub fn set_provider_label(&mut self, label: impl Into<String>) {
        self.provider_label = label.into();
    }

    pub fn set_provider_label_from_model_route(&mut self, model_id: &str) {
        if let Some((provider, _)) = model_id.split_once('/') {
            self.set_provider_label(provider);
        }
    }

    pub fn show_toast(&mut self, message: impl Into<String>, kind: ToastKind) {
        self.toast = Some(ToastState::new(message, kind, ToastState::DEFAULT_TICKS));
    }

    pub fn toast(&self) -> Option<&ToastState> {
        self.toast.as_ref()
    }

    #[cfg(test)]
    pub fn replace_session_timeline(&mut self, messages: Vec<ConversationMessage>) {
        self.timeline = Timeline::from_conversation(messages);
        self.context = ContextPaneState::default();
        self.child_timeline = None;
        self.latest_todo = None;
        self.retry = None;
        self.transcript_view = TranscriptViewState::Parent;
        self.reset_after_session_timeline_replace(false);
    }

    #[cfg(test)]
    pub fn replace_session_timeline_from_records(&mut self, records: &[TranscriptRecord]) {
        self.try_replace_session_timeline_from_records(records)
            .expect("context projection should be valid when replacing session timeline");
    }

    #[cfg(test)]
    pub fn try_replace_session_timeline_from_records(
        &mut self,
        records: &[TranscriptRecord],
    ) -> Result<()> {
        let context = project_context_pane(records)?;
        self.active_session = true;
        self.timeline = Timeline::from_transcript_records(records);
        self.context = context;
        self.child_timeline = None;
        self.latest_todo = restore_latest_todo_snapshot(records).map(|items| TodoView { items });
        self.retry = None;
        self.transcript_view = TranscriptViewState::Parent;
        self.reset_after_session_timeline_replace(false);
        Ok(())
    }

    /// Installs a restored session only after its canonical runtime context has
    /// been projected and validated by the caller. Raw transcript projections
    /// remain available for legacy compatibility paths, but are not context
    /// authority for lifecycle transitions.
    pub fn try_replace_session_timeline_from_records_with_runtime_context(
        &mut self,
        records: &[TranscriptRecord],
        runtime_context: RuntimeActiveContext,
        same_instance: bool,
    ) -> Result<Timeline> {
        validate_lifecycle_records(records, &runtime_context)?;
        let timeline = Timeline::from_transcript_records(records);
        let mut context = ContextPaneState::default();
        apply_runtime_context(
            &mut context,
            runtime_context,
            crate::session::RuntimeContextDisposition::ReplaceScope,
        );
        let latest_todo = restore_latest_todo_snapshot(records).map(|items| TodoView { items });

        self.cache_active_child_timeline();
        self.active_session = true;
        let previous = std::mem::replace(&mut self.timeline, timeline);
        self.context = context;
        self.latest_todo = latest_todo;
        self.retry = None;
        self.transcript_view = TranscriptViewState::Parent;
        self.reset_after_session_timeline_replace(same_instance);
        self.leave_child_composer();
        Ok(previous)
    }

    #[cfg(test)]
    pub fn replace_child_timeline_from_records(
        &mut self,
        records: &[TranscriptRecord],
        parent_session_id: impl Into<String>,
        child_session_id: impl Into<String>,
        agent_name: impl Into<String>,
        index: usize,
        total: usize,
        pool_ordinal: u32,
    ) {
        self.try_replace_child_timeline_from_records(
            records,
            parent_session_id,
            child_session_id,
            agent_name,
            index,
            total,
            pool_ordinal,
        )
        .expect("context projection should be valid when replacing child timeline");
    }

    #[cfg(test)]
    pub fn try_replace_child_timeline_from_records(
        &mut self,
        records: &[TranscriptRecord],
        parent_session_id: impl Into<String>,
        child_session_id: impl Into<String>,
        agent_name: impl Into<String>,
        index: usize,
        total: usize,
        pool_ordinal: u32,
    ) -> Result<()> {
        let mut child_state = project_child_timeline_state(records)?;
        let child_session_id = child_session_id.into();
        child_state.session_id = child_session_id.clone();
        if let Some(cached) = self.child_timeline_cache.remove(&child_session_id) {
            child_state.output_token_rate = cached.output_token_rate;
        }
        self.active_session = true;
        self.enter_child_composer();
        self.close_dialog();
        self.reset_slash_panel();
        self.child_timeline = Some(child_state);
        self.transcript_view = TranscriptViewState::Child {
            parent_session_id: parent_session_id.into(),
            child_session_id,
            agent_name: agent_name.into(),
            index,
            total,
            pool_ordinal,
        };
        self.refresh_retry_toast();
        self.scroll_transcript_to_bottom();
        self.invalidate_transcript_cache();
        self.last_transcript_total_rows = None;
        Ok(())
    }

    pub fn try_replace_child_timeline_from_records_with_runtime_context(
        &mut self,
        records: &[TranscriptRecord],
        parent_session_id: impl Into<String>,
        child_session_id: impl Into<String>,
        agent_name: impl Into<String>,
        index: usize,
        total: usize,
        pool_ordinal: u32,
        runtime_context: RuntimeActiveContext,
        in_progress_assistant_text: Option<String>,
    ) -> Result<()> {
        validate_lifecycle_records(records, &runtime_context)?;
        let parent_session_id = parent_session_id.into();
        let child_session_id = child_session_id.into();
        let agent_name = agent_name.into();
        let mut context = ContextPaneState::default();
        apply_runtime_context(
            &mut context,
            runtime_context,
            crate::session::RuntimeContextDisposition::ReplaceScope,
        );

        if let Some(active) = self.child_timeline.as_mut()
            && active.session_id == child_session_id
        {
            active.replace_clean_snapshot(records, context, in_progress_assistant_text.as_deref());
            self.active_session = true;
            self.transcript_view = TranscriptViewState::Child {
                parent_session_id,
                child_session_id,
                agent_name,
                index,
                total,
                pool_ordinal,
            };
            self.refresh_retry_toast();
            self.scroll_transcript_to_bottom();
            self.invalidate_transcript_cache();
            self.last_transcript_total_rows = None;
            return Ok(());
        }

        self.child_timeline_cache_order
            .retain(|cached_id| cached_id != &child_session_id);
        self.child_session_summaries.remove(&child_session_id);
        let child_state = match self.child_timeline_cache.remove(&child_session_id) {
            Some(mut cached) => {
                cached.replace_clean_snapshot(
                    records,
                    context,
                    in_progress_assistant_text.as_deref(),
                );
                cached
            }
            None => ChildTranscriptState::from_snapshot(
                child_session_id.clone(),
                records,
                context,
                in_progress_assistant_text.as_deref(),
            ),
        };

        if let Some(active_child) = self.child_timeline.take() {
            self.cache_child_timeline(active_child);
        }
        self.child_timeline = Some(child_state);
        self.active_session = true;
        self.enter_child_composer();
        self.close_dialog();
        self.reset_slash_panel();
        self.transcript_view = TranscriptViewState::Child {
            parent_session_id,
            child_session_id,
            agent_name,
            index,
            total,
            pool_ordinal,
        };
        self.refresh_retry_toast();
        self.scroll_transcript_to_bottom();
        self.invalidate_transcript_cache();
        self.last_transcript_total_rows = None;
        Ok(())
    }

    #[cfg(test)]
    pub fn refresh_child_timeline_from_records(&mut self, records: &[TranscriptRecord]) {
        self.try_refresh_child_timeline_from_records(records)
            .expect("context projection should be valid when refreshing child timeline");
    }

    #[cfg(test)]
    pub fn try_refresh_child_timeline_from_records(
        &mut self,
        records: &[TranscriptRecord],
    ) -> Result<()> {
        if !self.transcript_view.is_child() {
            return Ok(());
        }

        self.child_timeline = Some(project_child_timeline_state(records)?);
        self.ignore_late_tool_events = false;
        self.invalidate_transcript_cache();
        self.last_transcript_total_rows = None;
        self.reproject_interaction_phase();
        Ok(())
    }

    #[cfg(test)]
    pub fn try_refresh_child_timeline_from_records_with_runtime_context(
        &mut self,
        records: &[TranscriptRecord],
        runtime_context: RuntimeActiveContext,
    ) -> Result<()> {
        if !self.transcript_view.is_child() {
            return Ok(());
        }

        let mut context = ContextPaneState::default();
        apply_runtime_context(
            &mut context,
            runtime_context,
            crate::session::RuntimeContextDisposition::ReplaceScope,
        );
        let child_state = ChildTranscriptState {
            session_id: records
                .first()
                .map(|record| record.session_id.clone())
                .unwrap_or_default(),
            timeline: Timeline::from_transcript_records(records),
            model: child_transcript_model(records),
            record_count: records.len(),
            context,
            active_session: true,
            latest_todo: None,
            retry: None,
            phase: AppPhase::Completed,
            active_tool_call_id: None,
            pending_permission: None,
            model_token_usage: None,
            last_cache: None,
            output_token_rate: None,
            compaction_active: false,
            compaction_animation_start_frame: 0,
            ignore_late_tool_events: false,
        };
        self.child_timeline = Some(child_state);
        self.ignore_late_tool_events = false;
        self.invalidate_transcript_cache();
        self.last_transcript_total_rows = None;
        self.reproject_interaction_phase();
        rebuild_active_context_picker(
            self,
            crate::session::RuntimeContextDisposition::ReplaceScope,
        );
        Ok(())
    }

    #[cfg(test)]
    pub fn child_view_phase(&self) -> Option<AppPhase> {
        self.child_timeline.as_ref().map(|child| child.phase)
    }

    #[cfg(test)]
    pub fn set_child_view_phase_for_test(&mut self, phase: AppPhase) {
        if let Some(child) = self.child_timeline.as_mut() {
            child.phase = phase;
        }
    }

    pub fn has_running_child_session(&self) -> bool {
        let is_running =
            |phase| matches!(phase, AppPhase::Running | AppPhase::WaitingForPermission);
        self.child_timeline
            .as_ref()
            .is_some_and(|child| is_running(child.phase))
            || self
                .child_timeline_cache
                .values()
                .any(|child| is_running(child.phase))
            || self
                .child_session_summaries
                .values()
                .any(|summary| is_running(summary.phase))
    }

    pub fn mark_child_sessions_disconnected(&mut self) {
        let mark_phase = |phase: &mut AppPhase| {
            if matches!(*phase, AppPhase::Running | AppPhase::WaitingForPermission) {
                *phase = AppPhase::Error;
            }
        };
        if let Some(child) = self.child_timeline.as_mut() {
            mark_phase(&mut child.phase);
            child.pending_permission = None;
            child.active_tool_call_id = None;
            child.compaction_active = false;
            child.retry = None;
        }
        for child in self.child_timeline_cache.values_mut() {
            mark_phase(&mut child.phase);
            child.pending_permission = None;
            child.active_tool_call_id = None;
            child.compaction_active = false;
            child.retry = None;
        }
        for summary in self.child_session_summaries.values_mut() {
            mark_phase(&mut summary.phase);
        }
        if matches!(self.retry_toast_scope, Some(RetryToastScope::Child { .. })) {
            self.retry_toast_scope = None;
            self.toast = None;
        }
        self.invalidate_transcript_cache();
        self.last_transcript_total_rows = None;
    }

    #[cfg(test)]
    pub fn cached_child_phase(&self, child_session_id: &str) -> Option<AppPhase> {
        self.child_timeline_cache
            .get(child_session_id)
            .map(|child| child.phase)
            .or_else(|| {
                self.child_session_summaries
                    .get(child_session_id)
                    .map(|summary| summary.phase)
            })
    }

    #[cfg(test)]
    pub fn child_timeline_cache_contains(&self, child_session_id: &str) -> bool {
        self.child_timeline_cache.contains_key(child_session_id)
    }

    #[cfg(test)]
    pub fn child_timeline_cache_len(&self) -> usize {
        self.child_timeline_cache.len()
    }

    pub fn child_view_metadata(&self) -> Option<ChildViewMetadata> {
        let TranscriptViewState::Child {
            parent_session_id,
            child_session_id,
            agent_name,
            index,
            total,
            pool_ordinal,
        } = &self.transcript_view
        else {
            return None;
        };

        let child = self.child_timeline.as_ref()?;
        Some(ChildViewMetadata {
            parent_session_id: parent_session_id.clone(),
            child_session_id: child_session_id.clone(),
            agent_name: agent_name.clone(),
            index: *index,
            total: *total,
            pool_ordinal: *pool_ordinal,
            model: child.model.clone(),
            record_count: child.record_count,
        })
    }

    fn touch_cached_child_timeline(&mut self, child_session_id: &str) {
        if self.child_timeline_cache.contains_key(child_session_id) {
            self.child_timeline_cache_order
                .retain(|cached_id| cached_id != child_session_id);
            self.child_timeline_cache_order
                .push_back(child_session_id.to_string());
        }
    }

    fn cache_child_timeline(&mut self, child: ChildTranscriptState) {
        let child_session_id = child.session_id.clone();
        self.child_session_summaries.remove(&child_session_id);
        self.child_timeline_cache_order
            .retain(|cached_id| cached_id != &child_session_id);
        self.child_timeline_cache_order
            .push_back(child_session_id.clone());
        self.child_timeline_cache.insert(child_session_id, child);
        while self.child_timeline_cache_order.len() > MAX_CACHED_CHILD_TIMELINES {
            let Some(candidate_index) = self.child_timeline_cache_order.iter().position(|id| {
                self.child_timeline_cache.get(id).is_some_and(|child| {
                    matches!(child.phase, AppPhase::Completed | AppPhase::Error)
                })
            }) else {
                break;
            };
            let evicted = self
                .child_timeline_cache_order
                .remove(candidate_index)
                .expect("eviction candidate index came from cache order");
            if let Some(child) = self.child_timeline_cache.remove(&evicted) {
                self.child_session_summaries
                    .insert(evicted, ChildSessionCacheSummary { phase: child.phase });
            }
        }
    }

    pub fn cache_active_child_timeline(&mut self) {
        if let Some(active_child) = self.child_timeline.take() {
            self.cache_child_timeline(active_child);
        }
    }

    pub fn clear_child_timeline_cache(&mut self) {
        self.child_timeline_cache.clear();
        self.child_timeline_cache_order.clear();
        self.child_session_summaries.clear();
        if matches!(self.retry_toast_scope, Some(RetryToastScope::Child { .. })) {
            self.retry_toast_scope = None;
        }
    }

    pub fn try_restore_parent_timeline_view_with_runtime_context(
        &mut self,
        records: &[TranscriptRecord],
        runtime_context: RuntimeActiveContext,
    ) -> Result<()> {
        validate_lifecycle_records(records, &runtime_context)?;
        apply_runtime_context(
            &mut self.context,
            runtime_context,
            crate::session::RuntimeContextDisposition::ReplaceScope,
        );
        self.restore_parent_timeline_view();
        Ok(())
    }

    pub fn restore_parent_timeline_view(&mut self) {
        self.cache_active_child_timeline();
        self.transcript_view = TranscriptViewState::Parent;
        self.leave_child_composer();
        self.refresh_retry_toast();
        self.close_dialog();
        self.reset_slash_panel();
        self.scroll_transcript_to_bottom();
        self.invalidate_transcript_cache();
        self.last_transcript_total_rows = None;
        self.reproject_interaction_phase();
    }

    fn reset_after_session_timeline_replace(&mut self, same_instance: bool) {
        self.retry = None;
        self.retry_toast_scope = None;
        if !same_instance {
            self.pending_permission = None;
            self.pending_question = None;
        }
        self.active_tool_call_id = None;
        self.ignore_late_tool_events = false;
        self.phase = if self.pending_question.is_some() || self.pending_permission.is_some() {
            AppPhase::WaitingForPermission
        } else {
            AppPhase::Completed
        };
        self.model_token_usage = None;
        self.sidebar_model_token_usage = None;
        self.last_cache = None;
        self.output_token_rate = None;
        self.output_rate_graph.clear();
        self.reasoning_display_overrides.clear();
        self.expanded_tool_groups.clear();
        self.pending_scroll_anchor_top = None;
        self.close_dialog();
        self.reset_slash_panel();
        self.scroll_transcript_to_bottom();
        self.invalidate_transcript_cache();
        self.last_transcript_total_rows = None;
    }

    fn accepts_tool_events(&self) -> bool {
        !self.ignore_late_tool_events
    }

    pub fn set_pending_permission_projection(&mut self, permission: Option<PermissionView>) {
        self.pending_permission_choice.reset();
        self.pending_permission = permission;
        self.reproject_interaction_phase();
    }

    /// 审批 prompt 当前展示的可选项。
    pub fn permission_choices(&self) -> &'static [PermissionChoice] {
        match self.pending_permission.as_ref() {
            Some(permission) => PermissionChoice::options(permission.can_allow_always),
            None => &[],
        }
    }

    /// 审批 prompt 当前高亮的选项。
    pub fn highlighted_permission_choice(&self) -> Option<PermissionChoice> {
        self.permission_choices()
            .get(self.pending_permission_choice.index())
            .copied()
    }

    pub fn move_permission_choice_next(&mut self) {
        let len = self.permission_choices().len();
        self.pending_permission_choice.move_next(len);
        self.pending_permission_choice.clamp(len);
    }

    pub fn move_permission_choice_prev(&mut self) {
        let len = self.permission_choices().len();
        self.pending_permission_choice.move_prev(len);
        self.pending_permission_choice.clamp(len);
    }

    fn reproject_interaction_phase(&mut self) {
        if self.pending_permission.is_some() || self.pending_question.is_some() {
            self.phase = AppPhase::WaitingForPermission;
        }
    }

    #[cfg(test)]
    pub fn apply_child_session_event(&mut self, child_session_id: &str, event: SessionEvent) {
        self.apply_child_session_event_with_agent(child_session_id, None, None, event);
    }

    pub fn apply_child_session_event_with_agent(
        &mut self,
        child_session_id: &str,
        agent_name: Option<&str>,
        parent_tool_call_id: Option<&str>,
        event: SessionEvent,
    ) {
        let viewing_child = matches!(
            &self.transcript_view,
            TranscriptViewState::Child {
                child_session_id: active_child_session_id,
                ..
            } if active_child_session_id == child_session_id
        );
        let retry_scheduled = matches!(&event, SessionEvent::RetryScheduled(_));
        let retry_started = matches!(&event, SessionEvent::RetryStarted(_));
        let terminal_event = matches!(
            event,
            SessionEvent::Error(_)
                | SessionEvent::Done
                | SessionEvent::Interrupted
                | SessionEvent::TurnFinished { .. }
        );
        let retry_finished = retry_started || terminal_event;
        if retry_scheduled {
            self.retry_toast_scope = Some(RetryToastScope::Child {
                session_id: child_session_id.to_string(),
                agent_name: agent_name.map(str::to_string),
            });
        }

        match event {
            SessionEvent::Notice(notice) => {
                match notice.kind {
                    crate::session::NoticeKind::Info if viewing_child => {
                        self.show_toast(notice.message, ToastKind::Info);
                    }
                    crate::session::NoticeKind::RecoverableError => {
                        self.show_toast(
                            child_feedback_message(agent_name, child_session_id, &notice.message),
                            ToastKind::Error,
                        );
                    }
                    crate::session::NoticeKind::Info => {}
                }
                return;
            }
            SessionEvent::RetryScheduled(_) => {}
            SessionEvent::ProcessIssue(issue) => {
                if let Some(child) = self
                    .child_timeline
                    .as_mut()
                    .filter(|child| child.session_id == child_session_id)
                    .or_else(|| self.child_timeline_cache.get_mut(child_session_id))
                {
                    child
                        .timeline
                        .seal_active_reasoning(std::time::Instant::now());
                }
                self.show_toast(
                    child_feedback_message(agent_name, child_session_id, &issue.message),
                    ToastKind::Error,
                );
                return;
            }
            _ => {}
        }

        self.project_child_event_to_parent_subagent_tool(
            child_session_id,
            agent_name,
            parent_tool_call_id,
            &event,
        );

        if !self.child_event_targets_loaded_child(child_session_id) {
            if let Some(summary) = self.child_session_summaries.get_mut(child_session_id) {
                update_child_session_summary(summary, &event);
                if retry_finished
                    && matches!(
                        &self.retry_toast_scope,
                        Some(RetryToastScope::Child { session_id, .. })
                            if session_id == child_session_id
                    )
                {
                    self.retry_toast_scope = None;
                    self.toast = None;
                }
                return;
            }
            if terminal_event {
                self.child_session_summaries.insert(
                    child_session_id.to_string(),
                    ChildSessionCacheSummary {
                        phase: child_phase_for_event(&event),
                    },
                );
                if retry_finished
                    && matches!(
                        &self.retry_toast_scope,
                        Some(RetryToastScope::Child { session_id, .. })
                            if session_id == child_session_id
                    )
                {
                    self.retry_toast_scope = None;
                    self.toast = None;
                }
                return;
            }
            self.cache_child_timeline(ChildTranscriptState::empty(child_session_id));
        } else if !viewing_child {
            self.touch_cached_child_timeline(child_session_id);
        }
        if !self.child_event_targets_loaded_child(child_session_id) {
            if let Some(summary) = self.child_session_summaries.get_mut(child_session_id) {
                update_child_session_summary(summary, &event);
            }
            if retry_finished
                && matches!(
                    &self.retry_toast_scope,
                    Some(RetryToastScope::Child { session_id, .. })
                        if session_id == child_session_id
                )
            {
                self.retry_toast_scope = None;
                self.toast = None;
            }
            return;
        }

        if self.apply_child_context_event(child_session_id, &event, viewing_child) {
            return;
        }

        let child_toast = {
            let TuiState {
                child_timeline,
                child_timeline_cache,
                status_spinner_frame,
                ..
            } = self;
            let child = if child_timeline
                .as_ref()
                .is_some_and(|child| child.session_id == child_session_id)
            {
                child_timeline
                    .as_mut()
                    .expect("matching active child timeline exists")
            } else {
                child_timeline_cache
                    .get_mut(child_session_id)
                    .expect("child timeline cache entry exists")
            };
            let mut child_toast = None;
            apply_event_to_child_transcript(
                child,
                event,
                status_spinner_frame,
                &mut child_toast,
                self.language,
            );
            child_toast
        };

        if retry_scheduled || retry_finished {
            self.refresh_retry_toast();
        }
        if viewing_child {
            if !retry_scheduled && !retry_started && child_toast.is_some() {
                self.toast = child_toast;
            }
            self.on_timeline_changed();
        } else if terminal_event
            && let Some(child) = self.child_timeline_cache.remove(child_session_id)
        {
            self.child_timeline_cache_order
                .retain(|cached_id| cached_id != child_session_id);
            self.child_session_summaries.insert(
                child_session_id.to_string(),
                ChildSessionCacheSummary { phase: child.phase },
            );
        }
    }

    pub fn apply_event(&mut self, event: SessionEvent) {
        if matches!(&event, SessionEvent::Tick) {
            self.tick_frame();
            return;
        }

        if self.apply_context_event(&event) {
            return;
        }

        if let SessionEvent::PermissionRequested(request) = event.clone() {
            self.on_permission_requested(request);
            return;
        }

        if let SessionEvent::PermissionResolved(resolution) = event.clone() {
            self.apply_permission_resolved_projection(&resolution);
        }

        let accepts_tool_events = self.accepts_tool_events();
        let retry_scheduled = matches!(&event, SessionEvent::RetryScheduled(_));
        let retry_started = matches!(&event, SessionEvent::RetryStarted(_));
        let retry_finished = retry_started
            || matches!(
                &event,
                SessionEvent::Error(_) | SessionEvent::Done | SessionEvent::Interrupted
            );
        apply_projected_session_event(
            EventProjection {
                language: self.language,
                active_session: &mut self.active_session,
                latest_todo: &mut self.latest_todo,
                retry: &mut self.retry,
                phase: &mut self.phase,
                active_tool_call_id: &mut self.active_tool_call_id,
                model_token_usage: &mut self.model_token_usage,
                last_cache: &mut self.last_cache,
                compaction_active: &mut self.compaction_active,
                compaction_animation_start_frame: &mut self.compaction_animation_start_frame,
                ignore_late_tool_events: &mut self.ignore_late_tool_events,
                quit_requested: &mut self.quit_requested,
                status_spinner_frame: &mut self.status_spinner_frame,
                toast: &mut self.toast,
                timeline: &mut self.timeline,
                accepts_tool_events: true,
            }
            .with_tool_event_acceptance(accepts_tool_events),
            event,
        );
        if retry_scheduled {
            self.retry_toast_scope = Some(RetryToastScope::Parent);
            self.refresh_retry_toast();
        } else if retry_finished && matches!(self.retry_toast_scope, Some(RetryToastScope::Parent))
        {
            self.retry_toast_scope = None;
            self.toast = None;
        }
    }

    fn tick_frame(&mut self) {
        self.status_spinner_frame = self.status_spinner_frame.wrapping_add(1);
        let retry_visible = self.refresh_live_presentations(std::time::Instant::now());
        if !retry_visible && self.toast.as_mut().is_some_and(ToastState::tick) {
            self.toast = None;
        }
    }

    pub(super) fn animating_turn_process(&self) -> bool {
        self.transcript_render_cache.folding()
            && self.selection_last_mouse.is_none()
            && self.text_selection.is_none()
            && self.transcript_scrollbar_drag.is_none()
    }

    pub(crate) fn begin_live_presentations(&mut self, now: std::time::Instant) {
        if self.animating_turn_process() {
            let revealed = self.transcript_render_cache.advance_fold(now);
            if let Some(rows) = &mut self.last_transcript_total_rows {
                *rows += revealed;
            }
        }
        if self.is_read_only_child_view() {
            if let Some(child) = self.child_timeline.as_mut() {
                child.timeline.begin_reasoning_transitions(now);
            }
        } else {
            self.timeline.begin_reasoning_transitions(now);
        }
    }

    pub(crate) fn refresh_live_presentations(&mut self, now: std::time::Instant) -> bool {
        self.timeline.tick_reasoning_elapsed(now);
        self.timeline.finish_reasoning_transitions(now);
        if let Some(child) = self.child_timeline.as_mut() {
            child.timeline.tick_reasoning_elapsed(now);
            child.timeline.finish_reasoning_transitions(now);
        }
        if self.redact_enabled
            && let Some(preparing) = crate::session::redact::preparing()
        {
            let message = match preparing {
                crate::session::redact::Preparing::Downloading { done, total } => {
                    let percent = done.saturating_mul(100).checked_div(total).unwrap_or(0);
                    self.t_fmt(
                        "runtime.redact_preparing",
                        &[("percent", &percent.to_string())],
                    )
                }
                crate::session::redact::Preparing::Loading => self.t("runtime.redact_loading"),
            };
            self.toast = Some(ToastState::new(
                message,
                ToastKind::Info,
                ToastState::DEFAULT_TICKS,
            ));
            return true;
        }
        self.refresh_retry_toast_at(now)
    }

    fn refresh_retry_toast(&mut self) -> bool {
        self.refresh_retry_toast_at(std::time::Instant::now())
    }

    fn refresh_retry_toast_at(&mut self, now: std::time::Instant) -> bool {
        let previous_scope = self.retry_toast_scope.clone();
        let preferred_scope = self.preferred_retry_toast_scope();
        let Some(scope) = preferred_scope else {
            if previous_scope.is_some() {
                self.retry_toast_scope = None;
                self.toast = None;
            }
            return false;
        };
        let Some(retry) = self.retry_notice_for_scope(&scope).cloned() else {
            self.retry_toast_scope = None;
            if previous_scope.is_some() {
                self.toast = None;
            }
            return false;
        };
        let message = retry.toast_message_at(now, &self.translator());
        let message = match &scope {
            RetryToastScope::Parent => message,
            RetryToastScope::Child {
                session_id,
                agent_name,
            } => child_feedback_message(agent_name.as_deref(), session_id, &message),
        };
        self.toast = Some(ToastState::new(
            message,
            ToastKind::Info,
            ToastState::DEFAULT_TICKS,
        ));
        self.retry_toast_scope = Some(scope);
        true
    }

    fn preferred_retry_toast_scope(&self) -> Option<RetryToastScope> {
        match &self.transcript_view {
            TranscriptViewState::Parent if self.retry.is_some() => {
                return Some(RetryToastScope::Parent);
            }
            TranscriptViewState::Child {
                child_session_id,
                agent_name,
                ..
            } if self.child_retry_notice(child_session_id).is_some() => {
                return Some(RetryToastScope::Child {
                    session_id: child_session_id.clone(),
                    agent_name: Some(agent_name.clone()),
                });
            }
            _ => {}
        }
        if let Some(scope) = self.retry_toast_scope.as_ref()
            && self.retry_notice_for_scope(scope).is_some()
        {
            return Some(scope.clone());
        }
        if self.retry.is_some() {
            return Some(RetryToastScope::Parent);
        }
        if let Some(child) = self
            .child_timeline
            .as_ref()
            .filter(|child| child.retry.is_some())
        {
            return Some(RetryToastScope::Child {
                session_id: child.session_id.clone(),
                agent_name: None,
            });
        }
        self.child_timeline_cache
            .iter()
            .find(|(_, child)| child.retry.is_some())
            .map(|(session_id, _)| RetryToastScope::Child {
                session_id: session_id.clone(),
                agent_name: None,
            })
    }

    fn retry_notice_for_scope(&self, scope: &RetryToastScope) -> Option<&RetryNoticeState> {
        match scope {
            RetryToastScope::Parent => self.retry.as_ref(),
            RetryToastScope::Child { session_id, .. } => self.child_retry_notice(session_id),
        }
    }

    fn child_retry_notice(&self, child_session_id: &str) -> Option<&RetryNoticeState> {
        if let Some(child) = self
            .child_timeline
            .as_ref()
            .filter(|child| child.session_id == child_session_id)
        {
            return child.retry.as_ref();
        }
        self.child_timeline_cache
            .get(child_session_id)
            .and_then(|child| child.retry.as_ref())
    }

    fn on_permission_requested(&mut self, request: PermissionRequestEvent) {
        self.apply_permission_requested_projection(&request);
        self.timeline.set_turn_waiting(true);
        self.timeline.push_permission_request(request);
    }

    fn apply_permission_requested_projection(&mut self, request: &PermissionRequestEvent) {
        self.phase = AppPhase::WaitingForPermission;
        self.active_tool_call_id = Some(request.call_id.clone());
        self.pending_permission = Some(PermissionView::from_request(request.clone()));
        self.slash_panel_dismissed = false;
    }

    fn apply_context_event(&mut self, event: &SessionEvent) -> bool {
        match event {
            SessionEvent::RuntimeContextUpdated(update) => {
                if !context_update_is_accepted(&self.context, update) {
                    return true;
                }
                apply_runtime_context(
                    &mut self.context,
                    update.context.clone(),
                    update.disposition,
                );
                if !self.is_read_only_child_view() {
                    rebuild_active_context_picker(self, update.disposition);
                }
                true
            }
            _ => false,
        }
    }

    fn apply_child_context_event(
        &mut self,
        child_session_id: &str,
        event: &SessionEvent,
        viewing_child: bool,
    ) -> bool {
        let TuiState {
            child_timeline,
            child_timeline_cache,
            ..
        } = self;
        let Some(child) = (if child_timeline
            .as_ref()
            .is_some_and(|child| child.session_id == child_session_id)
        {
            child_timeline.as_mut()
        } else {
            child_timeline_cache.get_mut(child_session_id)
        }) else {
            return false;
        };

        let handled = match event {
            SessionEvent::RuntimeContextUpdated(update)
                if update.context.session_id == child_session_id =>
            {
                if context_update_is_accepted(&child.context, update) {
                    apply_runtime_context(
                        &mut child.context,
                        update.context.clone(),
                        update.disposition,
                    );
                }
                true
            }
            SessionEvent::RuntimeContextUpdated(_) => true,
            _ => false,
        };

        if handled && viewing_child {
            rebuild_active_context_picker(
                self,
                match event {
                    SessionEvent::RuntimeContextUpdated(update) => update.disposition,
                    _ => crate::session::RuntimeContextDisposition::Advance,
                },
            );
        }
        handled
    }

    fn child_event_targets_loaded_child(&self, child_session_id: &str) -> bool {
        self.child_timeline
            .as_ref()
            .is_some_and(|child| child.session_id == child_session_id)
            || self.child_timeline_cache.contains_key(child_session_id)
    }

    fn apply_permission_resolved_projection(&mut self, resolution: &PermissionResolutionEvent) {
        if self
            .pending_permission
            .as_ref()
            .is_some_and(|permission| permission.call_id == resolution.call_id)
        {
            self.timeline.set_turn_waiting(false);
        }
        if self.active_tool_call_id.as_deref() == Some(resolution.call_id.as_str()) {
            self.active_tool_call_id = None;
        }
        if self.phase == AppPhase::WaitingForPermission
            && self.pending_permission.is_none()
            && self.pending_question.is_none()
        {
            self.phase = AppPhase::Running;
        }
    }

    pub fn add_background_shell(
        &mut self,
        task_id: String,
        command: String,
        title: Option<String>,
    ) {
        if self
            .background_shells
            .iter()
            .any(|task| task.task_id == task_id)
        {
            return;
        }
        self.background_shells.push(BackgroundShellTask {
            task_id,
            command,
            title,
            started: std::time::Instant::now(),
        });
    }

    pub fn remove_background_shell(&mut self, task_id: &str) {
        self.background_shells
            .retain(|task| task.task_id != task_id);
    }

    pub fn update_background_subagent_result(
        &mut self,
        parent_tool_call_id: Option<&str>,
        result: &crate::session::subagent::SubagentRunSummary,
    ) {
        if result.agent_name != "historian"
            && self
                .timeline
                .finish_background_subagent_tool(parent_tool_call_id, result)
            && !self.is_read_only_child_view()
        {
            self.transcript_render_cache.invalidate_row_metadata();
            self.last_transcript_total_rows = None;
        }
    }

    pub(crate) fn project_child_event_to_parent_subagent_tool(
        &mut self,
        child_session_id: &str,
        agent_name: Option<&str>,
        parent_tool_call_id: Option<&str>,
        event: &SessionEvent,
    ) {
        if agent_name == Some("historian") {
            return;
        }
        if matches!(
            &self.transcript_view,
            TranscriptViewState::Child {
                child_session_id: active_child_session_id,
                ..
            } if active_child_session_id != child_session_id
        ) {
            return;
        }

        let pending = self
            .child_timeline
            .as_ref()
            .filter(|child| child.session_id == child_session_id)
            .or_else(|| self.child_timeline_cache.get(child_session_id))
            .and_then(|child| child.pending_permission.as_ref());
        let Some((status, summary)) = child_event_projection_payload(pending, event) else {
            return;
        };

        if self.timeline.update_active_subagent_tool_live_summary(
            child_session_id,
            agent_name,
            parent_tool_call_id,
            &status,
            &summary,
        ) && !self.is_read_only_child_view()
        {
            self.transcript_render_cache.invalidate_row_metadata();
            self.last_transcript_total_rows = None;
        }
    }

    /// 将终端坐标映射到选择锚点
    ///
    /// 使用渲染时存的 `last_transcript_area`（content_area，不含 scrollbar 列）
    /// 与 `last_transcript_scroll_top`（已解析为 top-relative 偏移）。这两者都来自
    /// 渲染阶段，保证点击坐标和高亮坐标系完全一致。
    ///
    /// 覆盖布局下面板绘在 workspace 上，其区域内的单元格不属于 transcript，先排除。
    pub fn transcript_click_target(
        &self,
        terminal_col: u16,
        terminal_row: u16,
    ) -> Option<TranscriptClickTarget> {
        if self.sidebar_covers_cell(terminal_col, terminal_row) {
            return None;
        }

        let area = self.last_transcript_area;
        if terminal_col < area.left()
            || terminal_col >= area.right()
            || terminal_row < area.top()
            || terminal_row >= area.bottom()
            || area.width == 0
            || area.height == 0
        {
            return None;
        }

        let absolute_row = (terminal_row - area.y) as usize + self.last_transcript_scroll_top;
        let cache = &self.transcript_render_cache;
        let absolute_row = cache.source_row(absolute_row);
        let item_index = cache.item_at_row(absolute_row)?;
        let entry = cache.entries().get(item_index)?;
        let rendered_line_offset =
            absolute_row.saturating_sub(*cache.row_starts().get(item_index)?);
        let line = entry.document.lines.get(rendered_line_offset)?;
        let local_col = terminal_col - area.x;
        let mut visual_col = 0u16;
        for span in &line.spans {
            let span_width = crate::frontend::tui::measure::display_width(&span.text) as u16;
            if local_col >= visual_col && local_col < visual_col.saturating_add(span_width) {
                if let Some(Interaction::OpenUrl(url)) = &span.interaction {
                    // Mouse capture owns the click; return the URL so the runtime
                    // can open it. Unsafe targets stay inert and still block tool-card toggles.
                    return crate::frontend::tui::transcript_ratatui::safe_hyperlink_url(url)
                        .then(|| TranscriptClickTarget::OpenUrl(url.clone()));
                }
                break;
            }
            visual_col = visual_col.saturating_add(span_width);
        }

        let items = self.active_timeline().items();
        if let Some(first) = cache.tool_group_click(item_index, rendered_line_offset)
            && let Some(TimelineItem::Tool(tool)) = items.get(first)
        {
            return Some(TranscriptClickTarget::ToolGroup(tool.call_id.clone()));
        }
        match items.get(item_index) {
            Some(TimelineItem::TurnSummary(summary))
                if self.thoughts_display == ThoughtsDisplayMode::Result && summary.has_process =>
            {
                Some(TranscriptClickTarget::TurnProcess(item_index))
            }
            Some(TimelineItem::Tool(tool)) => {
                Some(TranscriptClickTarget::ToolCard(tool.call_id.clone()))
            }
            Some(TimelineItem::AutoReview(decision)) => Some(TranscriptClickTarget::ToolCard(
                format!("auto-review:{}", decision.call_id),
            )),
            Some(TimelineItem::Reasoning(reasoning))
                if rendered_line_offset == 0 && cache.is_reasoning_toggleable(item_index) =>
            {
                Some(TranscriptClickTarget::ReasoningCard(reasoning.uid))
            }
            _ => None,
        }
    }

    fn sidebar_covers_cell(&self, terminal_col: u16, terminal_row: u16) -> bool {
        self.sidebar_available(self.last_terminal_width)
            && self.skin.sidebar.covers_cell(terminal_col, terminal_row)
    }

    pub fn map_mouse_to_anchor(
        &self,
        terminal_col: u16,
        terminal_row: u16,
    ) -> Option<SelectionAnchor> {
        if self.sidebar_covers_cell(terminal_col, terminal_row) {
            return None;
        }

        let area = self.last_transcript_area;

        // 1. 命中检测：必须在 content_area 内，否则不映射
        if terminal_col < area.left()
            || terminal_col >= area.right()
            || terminal_row < area.top()
            || terminal_row >= area.bottom()
            || area.width == 0
            || area.height == 0
        {
            return None;
        }

        // 2. Terminal row → Viewport row → Absolute row（top-relative）
        let viewport_row = terminal_row - area.y;
        let absolute_row = viewport_row as usize + self.last_transcript_scroll_top;

        // 3. 找到对应的 TimelineItem（二分查找）
        let cache = &self.transcript_render_cache;
        let absolute_row = cache.source_row(absolute_row);
        let item_index = cache.item_at_row(absolute_row)?;

        if item_index >= cache.entries().len() {
            return None;
        }

        // 4. 计算 Item 内的行偏移；超出该 item 范围（落在 separator/spacer）则放弃
        let item_start_row = cache.row_starts()[item_index];
        let entry = &cache.entries()[item_index];
        let rendered_line_offset = absolute_row.saturating_sub(item_start_row);
        let line = entry.document.lines.get(rendered_line_offset)?;

        // Anchors retain visual line/character semantics. Hit testing walks the
        // document's display-cell spans, ignoring chrome until a source-backed span
        // is hit; this handles CJK/wide characters without treating border/padding
        // as selectable text. Anchors are the leading boundary of a grapheme so a
        // forward or reverse release can expand to include both endpoint graphemes.
        let local_col = terminal_col - area.x;
        let mut visual_col = 0u16;
        let mut visual_char = 0usize;
        for span in &line.spans {
            let span_width = crate::frontend::tui::measure::display_width(&span.text) as u16;
            let span_chars = span.text.chars().count();
            if local_col >= visual_col && local_col < visual_col.saturating_add(span_width) {
                let range = span.source?;
                let within =
                    column_to_char_offset(&span.text, local_col - visual_col).min(span_chars);
                let _source = entry.document.source_blocks.get(range.block_index)?;
                return Some(SelectionAnchor {
                    item_index,
                    rendered_line_offset,
                    char_offset: visual_char + within,
                });
            }
            visual_col = visual_col.saturating_add(span_width);
            visual_char += span_chars;
        }
        None
    }

    /// Timeline 更新时调用，清除选择状态
    pub fn on_timeline_changed(&mut self) {
        self.text_selection = None;
        self.selection_in_progress = false;
        self.selection_last_mouse = None;
    }

    /// 使 transcript 渲染缓存失效，并同步清除基于该缓存的选择锚点
    ///
    /// 缓存的 `row_starts` / `entries` 一旦被清空，`TextSelection` 中的
    /// `item_index` / `rendered_line_offset` 即指向不存在的位置，必须一并清除，
    /// 否则会高亮或复制到错位的内容。
    pub fn invalidate_transcript_cache(&mut self) {
        self.transcript_render_cache.clear();
        self.on_timeline_changed();
    }
}

/// Lifecycle events carry canonical context separately from presentation records.
/// Validate their shared session identity before replacing visible state so malformed
/// timeline input cannot partially install a new lifecycle scope.
fn validate_lifecycle_records(
    records: &[TranscriptRecord],
    runtime_context: &RuntimeActiveContext,
) -> Result<()> {
    if let Some(record) = records
        .iter()
        .find(|record| record.session_id != runtime_context.session_id)
    {
        anyhow::bail!(
            "lifecycle record session '{}' does not match runtime context session '{}'",
            record.session_id,
            runtime_context.session_id
        );
    }
    Ok(())
}

/// Convert a display-cell coordinate into the leading Unicode-scalar offset of
/// the hit extended grapheme cluster. Selection extraction expands endpoint
/// boundaries, so both forward and reverse gestures include the hit graphemes.
fn column_to_char_offset(text: &str, target_col: u16) -> usize {
    use unicode_segmentation::UnicodeSegmentation;

    let mut width = 0usize;
    let mut offset = 0usize;
    for grapheme in text.graphemes(true) {
        let grapheme_width = crate::frontend::tui::measure::display_width(grapheme);
        if width + grapheme_width > target_col as usize {
            return offset;
        }
        width += grapheme_width;
        offset += grapheme.chars().count();
    }
    offset
}

mod event_projection;
mod output_rate_graph;
use event_projection::*;
pub(crate) use event_projection::{context_detail_target_exists, context_dialog_items};
pub use output_rate_graph::{OUTPUT_RATE_GRAPH_COLUMNS, OutputRateGraph};

fn child_phase_for_event(event: &SessionEvent) -> AppPhase {
    match event {
        SessionEvent::Error(_) => AppPhase::Error,
        SessionEvent::Done | SessionEvent::Interrupted => AppPhase::Completed,
        SessionEvent::TurnFinished { outcome } => match outcome {
            crate::session::TurnOutcome::Failed | crate::session::TurnOutcome::Aborted => {
                AppPhase::Error
            }
            crate::session::TurnOutcome::Completed | crate::session::TurnOutcome::Interrupted => {
                AppPhase::Completed
            }
        },
        SessionEvent::PermissionRequested(_) => AppPhase::WaitingForPermission,
        _ => AppPhase::Running,
    }
}

fn update_child_session_summary(summary: &mut ChildSessionCacheSummary, event: &SessionEvent) {
    if matches!(summary.phase, AppPhase::Completed | AppPhase::Error)
        && !matches!(
            event,
            SessionEvent::UserMessage(_) | SessionEvent::TurnStarted
        )
    {
        return;
    }
    summary.phase = child_phase_for_event(event);
}

fn child_feedback_message(
    agent_name: Option<&str>,
    child_session_id: &str,
    message: &str,
) -> String {
    let child =
        crate::frontend::tui::components::tool_card::truncate_display_width(child_session_id, 16);
    match agent_name.filter(|name| !name.is_empty()) {
        Some(agent_name) => format!("{agent_name} · {child}: {message}"),
        None => format!("{child}: {message}"),
    }
}

fn apply_event_to_child_transcript(
    child: &mut ChildTranscriptState,
    event: SessionEvent,
    status_spinner_frame: &mut usize,
    toast: &mut Option<ToastState>,
    language: Option<super::i18n::Language>,
) {
    match event {
        SessionEvent::PermissionRequested(request) => {
            child.phase = AppPhase::WaitingForPermission;
            child.active_tool_call_id = Some(request.call_id.clone());
            child.pending_permission = Some(PermissionView::from_request(request.clone()));
            child.timeline.set_turn_waiting(true);
            child.timeline.push_permission_request(request);
        }
        SessionEvent::PermissionResolved(resolution) => {
            child.phase = AppPhase::Running;
            child.active_tool_call_id = None;
            child.pending_permission = None;
            child.timeline.set_turn_waiting(false);
            child.timeline.resolve_permission(resolution);
        }
        event => {
            if matches!(event, SessionEvent::Error(_)) {
                child.phase = AppPhase::Error;
            }
            if matches!(
                event,
                SessionEvent::Done
                    | SessionEvent::Interrupted
                    | SessionEvent::TurnFinished { .. }
                    | SessionEvent::UserMessage(_)
            ) {
                child.pending_permission = None;
            }
            let accepts_tool_events = !child.ignore_late_tool_events;
            let mut child_quit_requested = false;
            apply_projected_session_event(
                EventProjection {
                    language,
                    active_session: &mut child.active_session,
                    latest_todo: &mut child.latest_todo,
                    retry: &mut child.retry,
                    phase: &mut child.phase,
                    active_tool_call_id: &mut child.active_tool_call_id,
                    model_token_usage: &mut child.model_token_usage,
                    last_cache: &mut child.last_cache,
                    compaction_active: &mut child.compaction_active,
                    compaction_animation_start_frame: &mut child.compaction_animation_start_frame,
                    ignore_late_tool_events: &mut child.ignore_late_tool_events,
                    quit_requested: &mut child_quit_requested,
                    status_spinner_frame,
                    toast,
                    timeline: &mut child.timeline,
                    accepts_tool_events: true,
                }
                .with_tool_event_acceptance(accepts_tool_events),
                event,
            );
        }
    }
}

fn merge_prompt_composition(previous: Option<&ModelTokenUsage>, usage: &mut TokenUsageEvent) {
    let preserve_monotonic_context = !usage.prompt_composition.is_empty();
    let Some(previous) = previous else {
        return;
    };
    let previous = TokenUsageEvent::with_breakdown(
        previous.used_tokens,
        previous.context_window_tokens,
        previous.input_tokens,
        previous.output_tokens,
        previous.cached_tokens,
    )
    .with_cache_report(previous.cache_report.clone())
    .with_prompt_composition(previous.prompt_composition.clone());
    usage.merge_prompt_composition_from(&previous);
    if preserve_monotonic_context {
        usage.preserve_context_floor_from(&previous);
    }
}

impl From<TokenUsageEvent> for ModelTokenUsage {
    fn from(event: TokenUsageEvent) -> Self {
        Self {
            used_tokens: event.used_tokens,
            context_window_tokens: event.context_window_tokens,
            input_tokens: event.input_tokens,
            output_tokens: event.output_tokens,
            cached_tokens: event.cached_tokens,
            cache_report: event.cache_report,
            prompt_composition: event.prompt_composition,
        }
    }
}

#[cfg(test)]
#[path = "../../../tests/internal/frontend/tui/state/state_tests.rs"]
mod tests;
