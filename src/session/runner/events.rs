use std::sync::{Arc, Mutex};

use anyhow::{Result, anyhow};
use serde_json::Value;

use crate::agent::request_builder::ModelReasoningEffort;
use crate::agent::{ConversationMessage, LlmRetryLifecycle};
use crate::event_store::TranscriptRecord;
use crate::projection::runtime_context::RuntimeActiveContext;
use crate::projection::user_content::UserMessageSubmission;
use crate::session::TranscriptRecorder;
use crate::session::permission::PermissionRequest;
use crate::tool::format::format_tool_call;
use crate::tool::{QuestionRequest, ToolResult};

use crate::session::{
    AssistantDeltaEvent, ErrorEvent, NoticeEvent, PermissionRequestEvent,
    PermissionResolutionEvent, ProcessIssueEvent, ReasoningDeltaEvent, ReasoningDoneEvent,
    RetryLifecycleEvent, RuntimeContextDisposition, RuntimeContextUpdatedEvent, SessionEvent,
    TodoSnapshotEvent, TokenUsageEvent, ToolCancelledEvent, ToolFinishedEvent, ToolOutcome,
    ToolOutputDeltaEvent, ToolPendingEvent, ToolStartedEvent, TurnOutcome, UserMessageEvent,
};

use super::formatting::{output_json, output_summary};

pub(crate) use crate::session::subscription::SessionTransportEventSender;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SessionTransportEventMode {
    Emit,
    SilentDenyPermissions,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PermissionResponse {
    AllowOnce,
    AllowAlways,
    Deny,
}

impl PermissionResponse {
    pub fn allowed(self) -> bool {
        !matches!(self, Self::Deny)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ModelCatalogReasoning {
    pub effort: Option<String>,
    pub efforts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ModelCatalogEntry {
    pub id: String,
    pub label: String,
    pub provider: String,
    pub context_window_tokens: Option<u64>,
    pub supports_input_images: bool,
    pub supports_input_pdf: bool,
    pub reasoning: ModelCatalogReasoning,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ModelCatalogUpdatedEvent {
    pub models: Vec<ModelCatalogEntry>,
}

#[derive(Debug, Clone)]
pub(crate) enum SessionResumeSource {
    Loaded,
    Current {
        draft: Option<crate::projection::user_content::UserMessageContent>,
    },
}

#[derive(Debug, Clone)]
pub(crate) enum SessionTransportEvent {
    TurnStarted,
    UserMessage(UserMessageEvent),
    ReasoningDelta(ReasoningDeltaEvent),
    ReasoningDone(ReasoningDoneEvent),
    AssistantDelta(AssistantDeltaEvent),
    AssistantPersisted {
        sequence: u64,
        last_message: Option<String>,
    },
    AssistantDone {
        message_id: Option<String>,
    },
    TokenUsage(TokenUsageEvent),
    /// Request-plan estimate used by live footer telemetry, not the sidebar snapshot.
    PreparedTokenUsage(TokenUsageEvent),
    /// A complete local estimate of the committed session, rather than
    /// provider telemetry for the current turn.
    SessionTokenUsage(TokenUsageEvent),
    ToolPending(ToolPendingEvent),
    ToolCancelled(ToolCancelledEvent),
    ToolStarted(ToolStartedEvent),
    ToolFinished(ToolFinishedEvent),
    ToolOutputDelta(ToolOutputDeltaEvent),
    ToolBatchFinished,
    RetryScheduled(RetryLifecycleEvent),
    RetryStarted(RetryLifecycleEvent),
    QueueChanged(crate::session::SessionQueue),
    QueuedPromptAccepted {
        prompt: UserMessageSubmission,
    },
    PromptCancelled {
        submission_id: String,
    },
    ManualCompactionStarted,
    TodoSnapshot(TodoSnapshotEvent),
    FastModeChanged {
        enabled: bool,
    },
    FastModeTierChanged {
        tier: Option<crate::model::service_tier::FastModeTier>,
    },
    ModelChanged {
        model_id: String,
        fast_mode_tier: Option<crate::model::service_tier::FastModeTier>,
        reasoning_effort: Option<ModelReasoningEffort>,
    },
    ExpertAllowedModelsChanged {
        agent_name: String,
        model_ids: Vec<String>,
        follow_main: bool,
    },
    RedactionChanged {
        enabled: bool,
    },
    PermissionModeChanged {
        mode: String,
    },
    ReasoningEffortChanged {
        effort: ModelReasoningEffort,
    },
    FakeClientChanged {
        client: Option<crate::model::fake::FakeClient>,
    },
    BackgroundSubagentCompleted {
        parent_session_id: String,
        parent_tool_call_id: Option<String>,
        result: crate::session::subagent::SubagentRunSummary,
    },
    UserShellRejected {
        id: String,
        session_id: String,
        error: String,
    },
    UserShellStarted {
        id: String,
        session_id: String,
        command: String,
        sequence: u64,
    },
    UserShellOutput {
        id: String,
        session_id: String,
        stream: crate::tool::ToolOutputStream,
        chunk: String,
    },
    UserShellFinished {
        id: String,
        session_id: String,
        result: std::result::Result<crate::tool::command::ShellResult, String>,
    },
    BackgroundShellStarted {
        task_id: String,
        session_id: Option<String>,
        command: String,
        title: Option<String>,
    },
    BackgroundShellCompleted {
        task_id: String,
        session_id: Option<String>,
    },
    TaskStopChanged {
        session_id: String,
        kind: crate::session::tasks::SessionTaskKind,
        id: String,
        outcome: crate::session::tasks::SessionTaskStopOutcome,
    },
    SubagentRunReady {
        background: bool,
        parent_session_id: String,
        call_id: String,
        run_id: String,
        child_session_id: String,
    },
    ModelCatalogUpdated(ModelCatalogUpdatedEvent),
    SettingChangeFailed {
        command: crate::session::SessionCommand,
    },
    InteractionEnded {
        id: crate::session::InteractionId,
        outcome: crate::session::InteractionOutcome,
    },
    PermissionRequested {
        event: PermissionRequestEvent,
        id: crate::session::InteractionId,
    },
    QuestionRequested {
        request: QuestionRequest,
        id: crate::session::InteractionId,
    },
    ChildPermissionRequested {
        child_session_id: String,
        agent_name: Option<String>,
        parent_tool_call_id: Option<String>,
        event: PermissionRequestEvent,
        id: crate::session::InteractionId,
    },
    ChildQuestionRequested {
        child_session_id: String,
        request: QuestionRequest,
        id: crate::session::InteractionId,
    },
    ChildSessionEvent {
        child_session_id: String,
        agent_name: Option<String>,
        parent_tool_call_id: Option<String>,
        event: SessionEvent,
    },
    PermissionResolved(PermissionResolutionEvent),
    ProcessIssue(ProcessIssueEvent),
    Notice(NoticeEvent),
    HistorianStatus {
        session_id: String,
        running: bool,
        failed: bool,
    },
    CompactionStarted,
    CompactionPreviewDelta {
        delta: String,
    },
    CompactionCommitted {
        summary: Option<String>,
    },
    CompactionNoProgress {
        blockers: Vec<String>,
    },
    CompactionFailed,
    CompactionCancelled,
    RuntimeContextUpdated(RuntimeContextUpdatedEvent),
    McpToolsDiscovered(Vec<crate::tool::mcp::McpServerCatalogEntry>),
    McpServerUpdated(crate::tool::mcp::McpServerCatalogEntry),
    McpServerUpdating {
        name: String,
        updating: bool,
    },
    McpDiagnostic(NoticeEvent),
    SessionTitleUpdated {
        session_id: String,
        title: String,
    },
    /// Authoritative turn boundary. Every turn emits exactly one of these.
    TurnFinished {
        outcome: TurnOutcome,
    },
    SessionResumed {
        source: SessionResumeSource,
        session_id: String,
        branch_id: String,
        messages: Vec<ConversationMessage>,
        records: Vec<TranscriptRecord>,
        model_id: Option<String>,
        token_usage: Option<TokenUsageEvent>,
        runtime_context: RuntimeActiveContext,
        expert_models: indexmap::IndexMap<String, String>,
    },
    SessionHistoryLoaded {
        entries: Vec<crate::projection::SessionHistoryEntry>,
    },
    ChildSessionViewed {
        parent_session_id: String,
        child_session_id: String,
        agent_name: String,
        index: usize,
        total: usize,
        pool_ordinal: u32,
        records: Vec<TranscriptRecord>,
        runtime_context: RuntimeActiveContext,
        in_progress_assistant_text: Option<String>,
    },
    /// Parent transcript view navigation, symmetrical to [`Self::ChildSessionViewed`].
    /// Unlike [`Self::SessionResumed`] this is not a session restore: frontends must
    /// preserve in-flight runtime state (queued prompts, active turn, permissions).
    ParentSessionViewed {
        session_id: String,
        branch_id: String,
        records: Vec<TranscriptRecord>,
        model_id: Option<String>,
        token_usage: Option<TokenUsageEvent>,
        runtime_context: RuntimeActiveContext,
    },
    SessionDeletionFinished {
        session_id: String,
        result: Result<(), String>,
    },
    SessionStarted {
        session_id: String,
        records: Vec<TranscriptRecord>,
        runtime_context: RuntimeActiveContext,
        expert_models: indexmap::IndexMap<String, String>,
    },
    Error(ErrorEvent),
    Done,
}

impl SessionTransportEvent {
    pub(crate) fn update_usage(&self, latest: &mut Option<TokenUsageEvent>) {
        match self {
            Self::PreparedTokenUsage(estimate) => {
                if let Some(usage) = latest {
                    usage
                        .prompt_composition
                        .clone_from(&estimate.prompt_composition);
                } else {
                    *latest = Some(estimate.clone());
                }
            }
            Self::TokenUsage(usage) | Self::SessionTokenUsage(usage) => {
                let mut usage = usage.clone();
                if let Some(previous) = latest {
                    usage.merge_prompt_composition_from(previous);
                }
                *latest = Some(usage);
            }
            _ => {}
        }
    }

    pub fn into_session_event(self) -> Option<SessionEvent> {
        match self {
            Self::ReasoningDelta(event) => Some(SessionEvent::ReasoningDelta(event)),
            Self::AssistantDelta(event) => Some(SessionEvent::AssistantDelta(event)),
            Self::ToolOutputDelta(event) => Some(SessionEvent::ToolOutputDelta(event)),
            event => event.session_event(),
        }
    }

    pub fn session_event(&self) -> Option<SessionEvent> {
        match self {
            Self::TurnStarted => Some(SessionEvent::TurnStarted),
            Self::UserMessage(event) => Some(SessionEvent::UserMessage(event.clone())),
            Self::ReasoningDelta(event) => Some(SessionEvent::ReasoningDelta(event.clone())),
            Self::ReasoningDone(event) => Some(SessionEvent::ReasoningDone(event.clone())),
            Self::AssistantDelta(event) => Some(SessionEvent::AssistantDelta(event.clone())),
            Self::AssistantDone { message_id } => Some(SessionEvent::AssistantDone {
                message_id: message_id.clone(),
            }),
            Self::TokenUsage(event) => Some(SessionEvent::TokenUsage(event.clone())),
            Self::PreparedTokenUsage(event) => Some(SessionEvent::TokenUsage(event.clone())),
            Self::SessionTokenUsage(event) => Some(SessionEvent::SessionTokenUsage(event.clone())),
            Self::ToolPending(event) => Some(SessionEvent::ToolPending(event.clone())),
            Self::ToolCancelled(event) => Some(SessionEvent::ToolCancelled(event.clone())),
            Self::ToolStarted(event) => Some(SessionEvent::ToolStarted(event.clone())),
            Self::ToolFinished(event) => Some(SessionEvent::ToolFinished(event.clone())),
            Self::ToolOutputDelta(event) => Some(SessionEvent::ToolOutputDelta(event.clone())),
            Self::ToolBatchFinished => Some(SessionEvent::ToolBatchFinished),
            Self::RetryScheduled(event) => Some(SessionEvent::RetryScheduled(event.clone())),
            Self::RetryStarted(event) => Some(SessionEvent::RetryStarted(event.clone())),
            Self::AssistantPersisted { last_message, .. } => {
                Some(SessionEvent::AssistantPersisted {
                    last_message: last_message.clone(),
                })
            }
            Self::SessionDeletionFinished { .. }
            | Self::HistorianStatus { .. }
            | Self::FastModeChanged { .. }
            | Self::FastModeTierChanged { .. }
            | Self::ModelChanged { .. }
            | Self::ExpertAllowedModelsChanged { .. }
            | Self::RedactionChanged { .. }
            | Self::PermissionModeChanged { .. }
            | Self::ReasoningEffortChanged { .. }
            | Self::FakeClientChanged { .. }
            | Self::BackgroundSubagentCompleted { .. }
            | Self::UserShellRejected { .. }
            | Self::UserShellStarted { .. }
            | Self::UserShellOutput { .. }
            | Self::UserShellFinished { .. }
            | Self::BackgroundShellStarted { .. }
            | Self::BackgroundShellCompleted { .. }
            | Self::TaskStopChanged { .. }
            | Self::SubagentRunReady { .. }
            | Self::ModelCatalogUpdated(_)
            | Self::SettingChangeFailed { .. }
            | Self::QueueChanged(_)
            | Self::QueuedPromptAccepted { .. }
            | Self::PromptCancelled { .. }
            | Self::ManualCompactionStarted => None,
            Self::TodoSnapshot(event) => Some(SessionEvent::TodoSnapshot(event.clone())),
            Self::PermissionRequested { event, .. } => {
                Some(SessionEvent::PermissionRequested(event.clone()))
            }
            Self::InteractionEnded { .. }
            | Self::QuestionRequested { .. }
            | Self::ChildPermissionRequested { .. }
            | Self::ChildQuestionRequested { .. }
            | Self::ChildSessionEvent { .. } => None,
            Self::PermissionResolved(event) => {
                Some(SessionEvent::PermissionResolved(event.clone()))
            }
            Self::ProcessIssue(event) => Some(SessionEvent::ProcessIssue(event.clone())),
            Self::Notice(event) => Some(SessionEvent::Notice(event.clone())),
            Self::RuntimeContextUpdated(event) => {
                Some(SessionEvent::RuntimeContextUpdated(event.clone()))
            }
            Self::CompactionStarted => Some(SessionEvent::CompactionStarted),
            Self::CompactionPreviewDelta { delta } => Some(SessionEvent::CompactionPreviewDelta {
                delta: delta.clone(),
            }),
            Self::CompactionCommitted { summary } => Some(SessionEvent::CompactionCommitted {
                summary: summary.clone(),
            }),
            Self::CompactionNoProgress { blockers } => Some(SessionEvent::CompactionNoProgress {
                blockers: blockers.clone(),
            }),
            Self::CompactionFailed => Some(SessionEvent::CompactionFailed),
            Self::CompactionCancelled => Some(SessionEvent::CompactionCancelled),
            Self::McpToolsDiscovered(_)
            | Self::McpServerUpdated(_)
            | Self::McpServerUpdating { .. }
            | Self::McpDiagnostic(_)
            | Self::SessionTitleUpdated { .. } => None,
            Self::TurnFinished { outcome } => {
                Some(SessionEvent::TurnFinished { outcome: *outcome })
            }
            Self::SessionStarted {
                session_id,
                runtime_context,
                ..
            } => Some(SessionEvent::SessionStarted {
                session_id: session_id.clone(),
                runtime_context: runtime_context.clone(),
            }),
            Self::SessionResumed {
                session_id,
                branch_id,
                messages,
                model_id,
                token_usage,
                runtime_context,
                ..
            } => Some(SessionEvent::SessionResumed {
                session_id: session_id.clone(),
                branch_id: branch_id.clone(),
                messages: messages.clone(),
                model_id: model_id.clone(),
                token_usage: token_usage.clone(),
                runtime_context: runtime_context.clone(),
            }),
            Self::SessionHistoryLoaded { .. } => None,
            Self::ChildSessionViewed { .. } | Self::ParentSessionViewed { .. } => None,
            Self::Error(event) => Some(SessionEvent::Error(event.clone())),
            Self::Done => Some(SessionEvent::Done),
        }
    }
}

pub(super) fn wrap_child_session_transport_event(
    child_session_id: String,
    agent_name: Option<String>,
    parent_tool_call_id: Option<String>,
    event: SessionTransportEvent,
) -> SessionTransportEvent {
    match event {
        SessionTransportEvent::TurnStarted => SessionTransportEvent::ChildSessionEvent {
            child_session_id,
            agent_name: agent_name.clone(),
            parent_tool_call_id: parent_tool_call_id.clone(),
            event: SessionEvent::TurnStarted,
        },
        SessionTransportEvent::UserMessage(event) => SessionTransportEvent::ChildSessionEvent {
            child_session_id,
            agent_name: agent_name.clone(),
            parent_tool_call_id: parent_tool_call_id.clone(),
            event: SessionEvent::UserMessage(event),
        },
        SessionTransportEvent::ReasoningDelta(event) => SessionTransportEvent::ChildSessionEvent {
            child_session_id,
            agent_name: agent_name.clone(),
            parent_tool_call_id: parent_tool_call_id.clone(),
            event: SessionEvent::ReasoningDelta(event),
        },
        SessionTransportEvent::ReasoningDone(event) => SessionTransportEvent::ChildSessionEvent {
            child_session_id,
            agent_name: agent_name.clone(),
            parent_tool_call_id: parent_tool_call_id.clone(),
            event: SessionEvent::ReasoningDone(event),
        },
        SessionTransportEvent::AssistantDelta(event) => SessionTransportEvent::ChildSessionEvent {
            child_session_id,
            agent_name: agent_name.clone(),
            parent_tool_call_id: parent_tool_call_id.clone(),
            event: SessionEvent::AssistantDelta(event),
        },
        SessionTransportEvent::AssistantDone { message_id } => {
            SessionTransportEvent::ChildSessionEvent {
                child_session_id,
                agent_name: agent_name.clone(),
                parent_tool_call_id: parent_tool_call_id.clone(),
                event: SessionEvent::AssistantDone { message_id },
            }
        }
        SessionTransportEvent::TokenUsage(event) => SessionTransportEvent::ChildSessionEvent {
            child_session_id,
            agent_name: agent_name.clone(),
            parent_tool_call_id: parent_tool_call_id.clone(),
            event: SessionEvent::TokenUsage(event),
        },
        SessionTransportEvent::PreparedTokenUsage(event) => {
            SessionTransportEvent::ChildSessionEvent {
                child_session_id,
                agent_name: agent_name.clone(),
                parent_tool_call_id: parent_tool_call_id.clone(),
                event: SessionEvent::TokenUsage(event),
            }
        }
        SessionTransportEvent::ToolPending(event) => SessionTransportEvent::ChildSessionEvent {
            child_session_id,
            agent_name: agent_name.clone(),
            parent_tool_call_id: parent_tool_call_id.clone(),
            event: SessionEvent::ToolPending(event),
        },
        SessionTransportEvent::ToolCancelled(event) => SessionTransportEvent::ChildSessionEvent {
            child_session_id,
            agent_name: agent_name.clone(),
            parent_tool_call_id: parent_tool_call_id.clone(),
            event: SessionEvent::ToolCancelled(event),
        },
        SessionTransportEvent::ToolStarted(event) => SessionTransportEvent::ChildSessionEvent {
            child_session_id,
            agent_name: agent_name.clone(),
            parent_tool_call_id: parent_tool_call_id.clone(),
            event: SessionEvent::ToolStarted(event),
        },
        SessionTransportEvent::ToolFinished(event) => SessionTransportEvent::ChildSessionEvent {
            child_session_id,
            agent_name: agent_name.clone(),
            parent_tool_call_id: parent_tool_call_id.clone(),
            event: SessionEvent::ToolFinished(event),
        },
        SessionTransportEvent::ToolOutputDelta(event) => SessionTransportEvent::ChildSessionEvent {
            child_session_id,
            agent_name: agent_name.clone(),
            parent_tool_call_id: parent_tool_call_id.clone(),
            event: SessionEvent::ToolOutputDelta(event),
        },
        SessionTransportEvent::TodoSnapshot(event) => SessionTransportEvent::ChildSessionEvent {
            child_session_id,
            agent_name: agent_name.clone(),
            parent_tool_call_id: parent_tool_call_id.clone(),
            event: SessionEvent::TodoSnapshot(event),
        },
        SessionTransportEvent::HistorianStatus { .. }
        | SessionTransportEvent::FastModeChanged { .. }
        | SessionTransportEvent::FastModeTierChanged { .. }
        | SessionTransportEvent::ModelChanged { .. }
        | SessionTransportEvent::ExpertAllowedModelsChanged { .. }
        | SessionTransportEvent::RedactionChanged { .. }
        | SessionTransportEvent::PermissionModeChanged { .. }
        | SessionTransportEvent::ReasoningEffortChanged { .. }
        | SessionTransportEvent::BackgroundSubagentCompleted { .. }
        | SessionTransportEvent::BackgroundShellStarted { .. }
        | SessionTransportEvent::BackgroundShellCompleted { .. }
        | SessionTransportEvent::TaskStopChanged { .. }
        | SessionTransportEvent::SubagentRunReady { .. }
        | SessionTransportEvent::QueueChanged(_)
        | SessionTransportEvent::SettingChangeFailed { .. } => event,
        SessionTransportEvent::PermissionResolved(event) => {
            SessionTransportEvent::ChildSessionEvent {
                child_session_id,
                agent_name: agent_name.clone(),
                parent_tool_call_id: parent_tool_call_id.clone(),
                event: SessionEvent::PermissionResolved(event),
            }
        }
        SessionTransportEvent::ProcessIssue(event) => SessionTransportEvent::ChildSessionEvent {
            child_session_id,
            agent_name: agent_name.clone(),
            parent_tool_call_id: parent_tool_call_id.clone(),
            event: SessionEvent::ProcessIssue(event),
        },
        SessionTransportEvent::Notice(event) => SessionTransportEvent::ChildSessionEvent {
            child_session_id,
            agent_name: agent_name.clone(),
            parent_tool_call_id: parent_tool_call_id.clone(),
            event: SessionEvent::Notice(event),
        },
        SessionTransportEvent::CompactionStarted => SessionTransportEvent::ChildSessionEvent {
            child_session_id,
            agent_name: agent_name.clone(),
            parent_tool_call_id: parent_tool_call_id.clone(),
            event: SessionEvent::CompactionStarted,
        },
        SessionTransportEvent::CompactionPreviewDelta { delta } => {
            SessionTransportEvent::ChildSessionEvent {
                child_session_id,
                agent_name: agent_name.clone(),
                parent_tool_call_id: parent_tool_call_id.clone(),
                event: SessionEvent::CompactionPreviewDelta { delta },
            }
        }
        SessionTransportEvent::CompactionCommitted { summary } => {
            SessionTransportEvent::ChildSessionEvent {
                child_session_id,
                agent_name: agent_name.clone(),
                parent_tool_call_id: parent_tool_call_id.clone(),
                event: SessionEvent::CompactionCommitted { summary },
            }
        }
        SessionTransportEvent::CompactionNoProgress { blockers } => {
            SessionTransportEvent::ChildSessionEvent {
                child_session_id,
                agent_name: agent_name.clone(),
                parent_tool_call_id: parent_tool_call_id.clone(),
                event: SessionEvent::CompactionNoProgress { blockers },
            }
        }
        SessionTransportEvent::CompactionFailed => SessionTransportEvent::ChildSessionEvent {
            child_session_id,
            agent_name: agent_name.clone(),
            parent_tool_call_id: parent_tool_call_id.clone(),
            event: SessionEvent::CompactionFailed,
        },
        SessionTransportEvent::CompactionCancelled => SessionTransportEvent::ChildSessionEvent {
            child_session_id,
            agent_name: agent_name.clone(),
            parent_tool_call_id: parent_tool_call_id.clone(),
            event: SessionEvent::CompactionCancelled,
        },
        SessionTransportEvent::RuntimeContextUpdated(event) => {
            SessionTransportEvent::ChildSessionEvent {
                child_session_id,
                agent_name: agent_name.clone(),
                parent_tool_call_id: parent_tool_call_id.clone(),
                event: SessionEvent::RuntimeContextUpdated(event),
            }
        }
        SessionTransportEvent::RetryScheduled(event) => SessionTransportEvent::ChildSessionEvent {
            child_session_id,
            agent_name: agent_name.clone(),
            parent_tool_call_id: parent_tool_call_id.clone(),
            event: SessionEvent::RetryScheduled(event),
        },
        SessionTransportEvent::RetryStarted(event) => SessionTransportEvent::ChildSessionEvent {
            child_session_id,
            agent_name: agent_name.clone(),
            parent_tool_call_id: parent_tool_call_id.clone(),
            event: SessionEvent::RetryStarted(event),
        },
        SessionTransportEvent::SessionTitleUpdated { .. } => event,
        SessionTransportEvent::TurnFinished { outcome } => {
            SessionTransportEvent::ChildSessionEvent {
                child_session_id,
                agent_name: agent_name.clone(),
                parent_tool_call_id: parent_tool_call_id.clone(),
                event: SessionEvent::TurnFinished { outcome },
            }
        }
        SessionTransportEvent::Error(event) => SessionTransportEvent::ChildSessionEvent {
            child_session_id,
            agent_name: agent_name.clone(),
            parent_tool_call_id: parent_tool_call_id.clone(),
            event: SessionEvent::Error(event),
        },
        SessionTransportEvent::Done => SessionTransportEvent::ChildSessionEvent {
            child_session_id,
            agent_name: agent_name.clone(),
            parent_tool_call_id: parent_tool_call_id.clone(),
            event: SessionEvent::Done,
        },
        event => event,
    }
}

pub(super) fn send_scoped_event(
    sender: &Option<SessionTransportEventSender>,
    child_session_id: Option<&str>,
    agent_name: Option<&str>,
    parent_tool_call_id: Option<&str>,
    event: SessionTransportEvent,
) -> Result<()> {
    let event = match child_session_id {
        Some(_)
            if sender
                .as_ref()
                .is_some_and(SessionTransportEventSender::is_child) =>
        {
            event
        }
        Some(child_session_id) => wrap_child_session_transport_event(
            child_session_id.to_string(),
            agent_name.map(ToOwned::to_owned),
            parent_tool_call_id.map(ToOwned::to_owned),
            event,
        ),
        None => event,
    };
    send_optional_event(sender, event)
}

pub(super) fn emit_context_projection_updates(
    sender: &Option<SessionTransportEventSender>,
    transcript: &Option<Arc<Mutex<TranscriptRecorder>>>,
    child_session_id: Option<&str>,
    agent_name: Option<&str>,
    parent_tool_call_id: Option<&str>,
) -> Result<()> {
    emit_context_projection_update(
        sender,
        transcript,
        child_session_id,
        agent_name,
        parent_tool_call_id,
        RuntimeContextDisposition::Advance,
    )
}

pub(super) fn emit_context_projection_update(
    sender: &Option<SessionTransportEventSender>,
    transcript: &Option<Arc<Mutex<TranscriptRecorder>>>,
    child_session_id: Option<&str>,
    agent_name: Option<&str>,
    parent_tool_call_id: Option<&str>,
    disposition: RuntimeContextDisposition,
) -> Result<()> {
    let Some(transcript) = transcript else {
        return Ok(());
    };
    let recorder = transcript
        .lock()
        .map_err(|_| anyhow!("transcript recorder poisoned"))?;
    let session_id = recorder.session_id().to_string();
    let branch_id = recorder.current_context_branch_id().map(str::to_string);
    let records = recorder.records().to_vec();
    drop(recorder);
    let context = crate::projection::project_runtime_active_context(
        &session_id,
        &records,
        crate::projection::SessionContextCursor {
            branch_id,
            leaf_sequence: None,
        },
    )?;
    send_scoped_event(
        sender,
        child_session_id,
        agent_name,
        parent_tool_call_id,
        SessionTransportEvent::RuntimeContextUpdated(RuntimeContextUpdatedEvent {
            context,
            disposition,
        }),
    )?;
    Ok(())
}

pub(super) fn send_optional_event(
    sender: &Option<SessionTransportEventSender>,
    event: SessionTransportEvent,
) -> Result<()> {
    if let Some(sender) = sender {
        let _ = sender.send(event);
    }
    Ok(())
}

pub(super) fn record_transcript<F>(
    transcript: &Option<Arc<Mutex<TranscriptRecorder>>>,
    f: F,
) -> Result<()>
where
    F: FnOnce(&mut TranscriptRecorder) -> Result<()>,
{
    let Some(transcript) = transcript else {
        return Ok(());
    };

    let mut recorder = transcript
        .lock()
        .map_err(|_| anyhow!("transcript recorder poisoned"))?;
    f(&mut recorder)
}

pub(super) fn retry_lifecycle_event(retry: LlmRetryLifecycle) -> RetryLifecycleEvent {
    RetryLifecycleEvent {
        attempt: retry.attempt,
        max_attempts: retry.max_attempts,
        delay_secs: retry.delay_secs,
        failure: retry.failure,
    }
}

pub(super) fn tool_started_event(call_id: String, name: String, args: Value) -> ToolStartedEvent {
    let summary = format_tool_call(&name, &args);
    ToolStartedEvent {
        call_id,
        name,
        summary,
        arguments: Some(args.to_string()),
    }
}

pub(super) fn tool_finished_event(
    call_id: String,
    name: String,
    ok: bool,
    duration_ms: Option<u64>,
    output: ToolResult,
) -> ToolFinishedEvent {
    let summary = output_summary(&output).unwrap_or_else(|| name.clone());
    ToolFinishedEvent {
        call_id,
        name,
        summary,
        outcome: if ok {
            ToolOutcome::Success
        } else {
            ToolOutcome::Failure
        },
        duration_ms,
        output: Some(output_json(&output).to_string()),
    }
}

pub(super) fn permission_request_event(
    request: &PermissionRequest,
    permission_origin: Option<&str>,
) -> PermissionRequestEvent {
    let mut event = PermissionRequestEvent::new(
        request
            .call_id
            .clone()
            .unwrap_or_else(|| request.tool.clone()),
        request.tool.clone(),
        request.summary.clone(),
    );
    event.arguments = Some(request.args.to_string());
    event.rationale = Some(format!("{} permission requires approval", request.class));
    event.origin_label = permission_origin.map(ToOwned::to_owned);
    event.can_allow_always = request.can_allow_always;
    event.grant_summary = request.grant_summary.clone();
    event
}

pub(super) fn permission_resolution_event(
    request: &PermissionRequest,
    response: PermissionResponse,
) -> PermissionResolutionEvent {
    let call_id = request
        .call_id
        .clone()
        .unwrap_or_else(|| request.tool.clone());
    match response {
        PermissionResponse::AllowOnce => PermissionResolutionEvent {
            call_id,
            decision: crate::session::PermissionDecision::Approved,
            reason: Some("Allow once".into()),
            tool_name: None,
            summary: None,
            origin_label: None,
            approval: None,
            risk: None,
            reviewer_child_session_id: None,
        },
        PermissionResponse::AllowAlways => PermissionResolutionEvent {
            call_id,
            decision: crate::session::PermissionDecision::Approved,
            reason: Some("Allowed for this session".into()),
            tool_name: None,
            summary: None,
            origin_label: None,
            approval: None,
            risk: None,
            reviewer_child_session_id: None,
        },
        PermissionResponse::Deny => {
            PermissionResolutionEvent::denied(call_id, Some("Denied".into()))
        }
    }
}
