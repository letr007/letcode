use crate::agent::{CacheUsageReport, ConversationMessage, PromptCompositionEntry, TodoItem};
use crate::projection::runtime_context::RuntimeActiveContext;
use crate::projection::user_content::{UserMessageContent, UserMessageSubmission};
use std::time::Instant;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionEvent {
    Tick,
    TurnStarted,
    UserMessage(UserMessageEvent),
    ReasoningDelta(ReasoningDeltaEvent),
    ReasoningDone(ReasoningDoneEvent),
    AssistantDelta(AssistantDeltaEvent),
    AssistantPersisted {
        last_message: Option<String>,
    },
    AssistantDone {
        message_id: Option<String>,
    },
    TokenUsage(TokenUsageEvent),
    ToolPending(ToolPendingEvent),
    ToolCancelled(ToolCancelledEvent),
    ToolStarted(ToolStartedEvent),
    ToolFinished(ToolFinishedEvent),
    ToolOutputDelta(ToolOutputDeltaEvent),
    TodoSnapshot(TodoSnapshotEvent),
    PermissionRequested(PermissionRequestEvent),
    PermissionResolved(PermissionResolutionEvent),
    ProcessIssue(ProcessIssueEvent),
    Notice(NoticeEvent),
    CompactionStarted,
    CompactionPreviewDelta {
        delta: String,
    },
    /// Durable commit. `summary` is the authoritative text when known (journal).
    CompactionCommitted {
        summary: Option<String>,
    },
    CompactionNoProgress {
        blockers: Vec<String>,
    },
    CompactionFailed,
    CompactionCancelled,
    RuntimeContextUpdated(RuntimeContextUpdatedEvent),
    /// Session identity became active (new or switched).
    ///
    /// Full transcript records remain on [`crate::session::SessionTransportEvent`] for the
    /// TUI restore path until SessionEngine owns journal loading end-to-end.
    SessionStarted {
        session_id: String,
        runtime_context: RuntimeActiveContext,
    },
    /// Session restored from transcript with history and scope projection.
    SessionResumed {
        session_id: String,
        branch_id: String,
        messages: Vec<ConversationMessage>,
        model_id: Option<String>,
        token_usage: Option<TokenUsageEvent>,
        runtime_context: RuntimeActiveContext,
    },
    /// Aggregate session token usage (distinct from per-turn [`TokenUsage`]).
    SessionTokenUsage(TokenUsageEvent),
    /// Tool batch boundary for a turn (pure signal, no payload).
    ToolBatchFinished,
    RetryScheduled(RetryLifecycleEvent),
    RetryStarted(RetryLifecycleEvent),
    Interrupted,
    /// Authoritative turn boundary. Every turn ends with exactly one of these.
    TurnFinished {
        outcome: TurnOutcome,
    },
    Error(ErrorEvent),
    Done,
    Quit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnOutcome {
    Completed,
    Failed,
    Interrupted,
    Aborted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetryLifecycleEvent {
    pub attempt: usize,
    pub max_attempts: usize,
    pub delay_secs: u64,
    pub failure: crate::model::ModelFailure,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeContextDisposition {
    Advance,
    ReplaceScope,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeContextUpdatedEvent {
    pub context: RuntimeActiveContext,
    pub disposition: RuntimeContextDisposition,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolPendingEvent {
    pub call_id: String,
    pub name: String,
}

impl ToolPendingEvent {
    pub fn new(call_id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            call_id: call_id.into(),
            name: name.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolCancelledEvent {
    pub call_id: String,
    pub name: String,
}

impl ToolCancelledEvent {
    pub fn new(call_id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            call_id: call_id.into(),
            name: name.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenUsageEvent {
    pub used_tokens: u64,
    pub context_window_tokens: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub output_duration_ms: Option<u64>,
    pub prepared: bool,
    pub cached_tokens: u64,
    pub cache_report: Option<CacheUsageReport>,
    pub prompt_composition: Vec<PromptCompositionEntry>,
}

impl TokenUsageEvent {
    #[cfg(test)]
    pub fn new(used_tokens: u64, context_window_tokens: u64) -> Self {
        Self::with_breakdown(used_tokens, context_window_tokens, used_tokens, 0, 0)
    }

    pub fn with_breakdown(
        used_tokens: u64,
        context_window_tokens: u64,
        input_tokens: u64,
        output_tokens: u64,
        cached_tokens: u64,
    ) -> Self {
        Self {
            used_tokens,
            context_window_tokens,
            input_tokens,
            output_tokens,
            output_duration_ms: None,
            prepared: false,
            cached_tokens,
            cache_report: None,
            prompt_composition: Vec::new(),
        }
    }

    pub fn with_output_duration_ms(mut self, output_duration_ms: Option<u64>) -> Self {
        self.output_duration_ms = output_duration_ms;
        self
    }

    pub fn with_prepared(mut self, prepared: bool) -> Self {
        self.prepared = prepared;
        self
    }

    pub fn with_cache_report(mut self, cache_report: Option<CacheUsageReport>) -> Self {
        self.cache_report = cache_report;
        self
    }

    pub fn with_prompt_composition(
        mut self,
        prompt_composition: Vec<PromptCompositionEntry>,
    ) -> Self {
        self.prompt_composition = prompt_composition;
        self
    }

    pub fn merge_prompt_composition_from(&mut self, previous: &Self) {
        if self.prompt_composition.is_empty() {
            self.prompt_composition = previous.prompt_composition.clone();
        }
    }

    pub fn preserve_context_floor_from(&mut self, previous: &Self) {
        if self.prompt_composition.is_empty() || self.used_tokens >= previous.used_tokens {
            return;
        }
        let delta = previous.used_tokens.saturating_sub(self.used_tokens);
        self.used_tokens = previous.used_tokens;
        self.input_tokens = self.input_tokens.saturating_add(delta);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TurnHandoff {
    pub finished_at_ms: u64,
    pub started_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserMessageEvent {
    pub(crate) handoff: Option<TurnHandoff>,
    pub message_id: Option<String>,
    pub submission_id: String,
    pub content: UserMessageContent,
    pub queued: bool,
}

impl UserMessageEvent {
    #[cfg(test)]
    pub fn new(content: impl Into<String>) -> Self {
        Self::from_submission(UserMessageSubmission::new(
            "live-user-message",
            UserMessageContent::new(content, Vec::new()),
        ))
    }

    #[cfg(test)]
    pub fn queued(content: impl Into<String>) -> Self {
        Self::queued_submission(UserMessageSubmission::new(
            "queued-user-message",
            UserMessageContent::new(content, Vec::new()),
        ))
    }

    pub fn from_submission(submission: UserMessageSubmission) -> Self {
        Self {
            handoff: None,
            message_id: None,
            submission_id: submission.id,
            content: submission.content,
            queued: false,
        }
    }

    pub fn queued_submission(submission: UserMessageSubmission) -> Self {
        Self {
            handoff: None,
            message_id: None,
            submission_id: submission.id,
            content: submission.content,
            queued: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReasoningDeltaEvent {
    pub item_id: String,
    pub delta: String,
    pub observed_at: Instant,
}

impl ReasoningDeltaEvent {
    pub fn new(item_id: impl Into<String>, delta: impl Into<String>) -> Self {
        Self {
            item_id: item_id.into(),
            delta: delta.into(),
            observed_at: Instant::now(),
        }
    }

    #[cfg(test)]
    pub fn at(item_id: impl Into<String>, delta: impl Into<String>, observed_at: Instant) -> Self {
        Self {
            item_id: item_id.into(),
            delta: delta.into(),
            observed_at,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReasoningDoneEvent {
    pub item_id: String,
    pub text: String,
    pub observed_at: Instant,
}

impl ReasoningDoneEvent {
    pub fn new(item_id: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            item_id: item_id.into(),
            text: text.into(),
            observed_at: Instant::now(),
        }
    }

    #[cfg(test)]
    pub fn at(item_id: impl Into<String>, text: impl Into<String>, observed_at: Instant) -> Self {
        Self {
            item_id: item_id.into(),
            text: text.into(),
            observed_at,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssistantDeltaEvent {
    pub message_id: Option<String>,
    pub delta: String,
}

impl AssistantDeltaEvent {
    pub fn new(delta: impl Into<String>) -> Self {
        Self {
            message_id: None,
            delta: delta.into(),
        }
    }

    pub fn with_message_id(message_id: impl Into<String>, delta: impl Into<String>) -> Self {
        Self {
            message_id: Some(message_id.into()),
            delta: delta.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoticeEvent {
    pub message: String,
    pub kind: NoticeKind,
    /// Translation key for frontends with a catalog; `message` stays the fallback.
    pub message_id: Option<NoticeId>,
    pub args: Vec<(String, String)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeId {
    ChangeQueued,
    SavedReasoningEffortUnavailable,
    ReasoningChangeFailed,
    SavedFastModeUnavailable,
    FastModeAutoDisabled,
    FastModeUnavailable,
    FastModeUnavailableForModel,
    CompactionRunning,
    HistoryDuringCompaction,
    HistoryNavigationFailed,
    HistoryNavigationUnavailable,
    HistoryNothingToUndo,
    HistoryAtStart,
    HistoryTargetUnavailable,
    HistoryNothingToRedo,
    StreamRecovering,
    OutputLengthLimit,
    ModelMissingFromCatalog,
    McpToolsUnavailable,
    McpServerNotConfigured,
    McpSettingsSaveFailed,
    McpToolRegistrationFailed,
    NoChildTranscripts,
    TurnRunning,
    WaitForSubagentBeforeCompaction,
}

impl NoticeId {
    #[cfg(test)]
    pub const ALL: &'static [Self] = &[
        Self::ChangeQueued,
        Self::SavedReasoningEffortUnavailable,
        Self::ReasoningChangeFailed,
        Self::SavedFastModeUnavailable,
        Self::FastModeAutoDisabled,
        Self::FastModeUnavailable,
        Self::FastModeUnavailableForModel,
        Self::CompactionRunning,
        Self::HistoryDuringCompaction,
        Self::HistoryNavigationFailed,
        Self::HistoryNavigationUnavailable,
        Self::HistoryNothingToUndo,
        Self::HistoryAtStart,
        Self::HistoryTargetUnavailable,
        Self::HistoryNothingToRedo,
        Self::StreamRecovering,
        Self::OutputLengthLimit,
        Self::ModelMissingFromCatalog,
        Self::McpToolsUnavailable,
        Self::McpServerNotConfigured,
        Self::McpSettingsSaveFailed,
        Self::McpToolRegistrationFailed,
        Self::NoChildTranscripts,
        Self::TurnRunning,
        Self::WaitForSubagentBeforeCompaction,
    ];

    pub const fn key(self) -> &'static str {
        match self {
            Self::ChangeQueued => "notice.change_queued",
            Self::SavedReasoningEffortUnavailable => "notice.saved_reasoning_effort_unavailable",
            Self::ReasoningChangeFailed => "notice.reasoning_change_failed",
            Self::SavedFastModeUnavailable => "notice.saved_fast_mode_unavailable",
            Self::FastModeAutoDisabled => "notice.fast_mode_auto_disabled",
            Self::FastModeUnavailable => "notice.fast_mode_unavailable",
            Self::FastModeUnavailableForModel => "notice.fast_mode_unavailable_for_model",
            Self::CompactionRunning => "notice.compaction_running",
            Self::HistoryDuringCompaction => "notice.history_during_compaction",
            Self::HistoryNavigationFailed => "notice.history_navigation_failed",
            Self::HistoryNavigationUnavailable => "notice.history_navigation_unavailable",
            Self::HistoryNothingToUndo => "notice.history_nothing_to_undo",
            Self::HistoryAtStart => "notice.history_at_start",
            Self::HistoryTargetUnavailable => "notice.history_target_unavailable",
            Self::HistoryNothingToRedo => "notice.history_nothing_to_redo",
            Self::StreamRecovering => "notice.stream_recovering",
            Self::OutputLengthLimit => "notice.output_length_limit",
            Self::ModelMissingFromCatalog => "notice.model_missing_from_catalog",
            Self::McpToolsUnavailable => "notice.mcp_tools_unavailable",
            Self::McpServerNotConfigured => "notice.mcp_server_not_configured",
            Self::McpSettingsSaveFailed => "notice.mcp_settings_save_failed",
            Self::McpToolRegistrationFailed => "notice.mcp_tool_registration_failed",
            Self::NoChildTranscripts => "notice.no_child_transcripts",
            Self::TurnRunning => "notice.turn_running",
            Self::WaitForSubagentBeforeCompaction => "notice.wait_for_subagent_before_compaction",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeKind {
    Info,
    RecoverableError,
}

impl NoticeEvent {
    pub fn new(message: impl Into<String>, kind: NoticeKind) -> Self {
        Self {
            message: message.into(),
            kind,
            message_id: None,
            args: Vec::new(),
        }
    }

    pub fn info(message: impl Into<String>) -> Self {
        Self::new(message, NoticeKind::Info)
    }

    pub fn with_message_id(mut self, message_id: NoticeId) -> Self {
        self.message_id = Some(message_id);
        self
    }

    pub fn with_args<I, K, V>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        self.args = args
            .into_iter()
            .map(|(name, value)| (name.into(), value.into()))
            .collect();
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessIssueEvent {
    pub message: String,
    pub message_id: Option<NoticeId>,
}

impl ProcessIssueEvent {
    #[cfg(test)]
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            message_id: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolStartedEvent {
    pub call_id: String,
    pub name: String,
    pub summary: String,
    pub arguments: Option<String>,
}

impl ToolStartedEvent {
    #[cfg(test)]
    pub fn new(
        call_id: impl Into<String>,
        name: impl Into<String>,
        summary: impl Into<String>,
    ) -> Self {
        Self {
            call_id: call_id.into(),
            name: name.into(),
            summary: summary.into(),
            arguments: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolFinishedEvent {
    pub call_id: String,
    pub name: String,
    pub summary: String,
    pub outcome: ToolOutcome,
    pub duration_ms: Option<u64>,
    pub output: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolOutputDeltaEvent {
    pub call_id: String,
    pub stream: crate::tool::ToolOutputStream,
    pub chunk: String,
}

impl ToolOutputDeltaEvent {
    pub fn new(
        call_id: impl Into<String>,
        stream: crate::tool::ToolOutputStream,
        chunk: impl Into<String>,
    ) -> Self {
        Self {
            call_id: call_id.into(),
            stream,
            chunk: chunk.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TodoSnapshotEvent {
    pub items: Vec<TodoItem>,
}

impl TodoSnapshotEvent {
    pub fn new(items: Vec<TodoItem>) -> Self {
        Self { items }
    }
}

impl ToolFinishedEvent {
    #[cfg(test)]
    pub fn new(
        call_id: impl Into<String>,
        name: impl Into<String>,
        summary: impl Into<String>,
        outcome: ToolOutcome,
    ) -> Self {
        Self {
            call_id: call_id.into(),
            name: name.into(),
            summary: summary.into(),
            outcome,
            duration_ms: None,
            output: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolOutcome {
    Success,
    Failure,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionRequestEvent {
    pub call_id: String,
    pub tool_name: String,
    pub summary: String,
    pub arguments: Option<String>,
    pub rationale: Option<String>,
    pub origin_label: Option<String>,
    pub can_allow_always: bool,
    pub grant_summary: Option<String>,
}

impl PermissionRequestEvent {
    pub fn new(
        call_id: impl Into<String>,
        tool_name: impl Into<String>,
        summary: impl Into<String>,
    ) -> Self {
        Self {
            call_id: call_id.into(),
            tool_name: tool_name.into(),
            summary: summary.into(),
            arguments: None,
            rationale: None,
            origin_label: None,
            can_allow_always: false,
            grant_summary: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionResolutionEvent {
    pub call_id: String,
    pub decision: PermissionDecision,
    pub reason: Option<String>,
    /// Present when resolution was not preceded by a PermissionRequested UI prompt
    /// (e.g. Auto-mode reviewer). Used to build a timeline card.
    pub tool_name: Option<String>,
    pub summary: Option<String>,
    /// Fixed identity label for auto-review cards (`"reviewer"`).
    pub origin_label: Option<String>,
    pub approval: Option<String>,
    pub risk: Option<String>,
    pub reviewer_child_session_id: Option<String>,
}

impl PermissionResolutionEvent {
    #[cfg(test)]
    pub fn approved(call_id: impl Into<String>) -> Self {
        Self {
            call_id: call_id.into(),
            decision: PermissionDecision::Approved,
            reason: None,
            tool_name: None,
            summary: None,
            origin_label: None,
            approval: None,
            risk: None,
            reviewer_child_session_id: None,
        }
    }

    pub fn denied(call_id: impl Into<String>, reason: Option<String>) -> Self {
        Self {
            call_id: call_id.into(),
            decision: PermissionDecision::Denied,
            reason,
            tool_name: None,
            summary: None,
            origin_label: None,
            approval: None,
            risk: None,
            reviewer_child_session_id: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionDecision {
    Approved,
    Denied,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErrorEvent {
    pub message: String,
    pub details: Option<String>,
    pub message_id: Option<ErrorId>,
    pub args: Vec<(String, String)>,
    pub model_failure: Option<crate::model::ModelFailureSummary>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorId {
    MissingApiKey,
    ManualCompactionFailed,
    ConfigReloadFailed,
    UnknownModel,
    UnknownExpert,
    DuplicateModel,
    ModelSwitchFailed,
    ExpertModelsInvalid,
    ExpertModelsSaveFailed,
}

impl ErrorId {
    pub const fn key(self) -> &'static str {
        match self {
            Self::MissingApiKey => "error.missing_api_key",
            Self::ManualCompactionFailed => "error.manual_compaction_failed",
            Self::ConfigReloadFailed => "error.config_reload_failed",
            Self::UnknownModel => "error.unknown_model",
            Self::UnknownExpert => "error.unknown_expert",
            Self::DuplicateModel => "error.duplicate_model",
            Self::ModelSwitchFailed => "error.model_switch_failed",
            Self::ExpertModelsInvalid => "error.expert_models_invalid",
            Self::ExpertModelsSaveFailed => "error.expert_models_save_failed",
        }
    }
}

impl ErrorEvent {
    pub(super) fn from_error(error: &anyhow::Error) -> Self {
        let mut event = ErrorEvent::new(format!("{error:#}"));
        if let Some(failure) = error.downcast_ref::<crate::model::ModelFailure>() {
            event.model_failure = Some(failure.summary());
            if !failure.detail().is_empty() {
                event = event.with_details(failure.detail());
            }
        }
        event
    }

    pub(super) fn recorded_message(&self) -> String {
        match self.details.as_deref() {
            Some(details) if !details.is_empty() => {
                format!("{}\n\nProvider response:\n{}", self.message, details)
            }
            _ => self.message.clone(),
        }
    }

    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            details: None,
            message_id: None,
            args: Vec::new(),
            model_failure: None,
        }
    }

    pub fn with_message_id(mut self, message_id: ErrorId) -> Self {
        self.message_id = Some(message_id);
        self
    }

    pub fn with_args<I, K, V>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        self.args = args
            .into_iter()
            .map(|(name, value)| (name.into(), value.into()))
            .collect();
        self
    }

    pub fn with_details(mut self, details: impl Into<String>) -> Self {
        self.details = Some(details.into());
        self
    }
}
