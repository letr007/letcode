use crate::projection::workflow_state::TodoItem;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::projection::protocol_frames::AssistantPart;
use crate::tool::{ToolOutputStream, ToolResult};

pub use crate::event_store::{
    ContextCompactionEvent, LlmRequestErrorClass, LlmRequestTelemetry, LlmRequestTelemetryPhase,
    ProviderUsageCompleteness, TokenUsageEstimate, ToolExecutionSummaryEvent, TurnFinalizedEvent,
    TurnStartedEvent, ValidationAdvisory,
};

/// Why an ephemeral compaction attempt was started. This is intentionally not
/// part of the durable compaction record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompactionTrigger {
    Manual,
    RequestPressure,
}

/// Sanitized reasons that no safe historical prefix can be selected.
///
/// These labels are safe to render directly: they never carry transcript,
/// runtime identity, provider, filesystem, or tool data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompactionBlocker {
    IncompleteToolGroup,
    MissingSourceProvenance,
    NoHistoricalItems,
    NoSafeBoundary,
    ProtectedContext,
}

impl CompactionBlocker {
    pub const fn label(self) -> &'static str {
        match self {
            Self::IncompleteToolGroup => "incomplete_tool_group",
            Self::MissingSourceProvenance => "missing_source_provenance",
            Self::NoHistoricalItems => "no_historical_items",
            Self::NoSafeBoundary => "no_safe_boundary",
            Self::ProtectedContext => "protected_context",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompactionNoProgress {
    pub trigger: CompactionTrigger,
    /// Always sorted and deduplicated by the selector.
    pub blockers: Vec<CompactionBlocker>,
}

/// The non-error terminal outcome of a compaction attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompactionAttemptOutcome {
    Compacted { retained_items: usize },
    NoProgress(CompactionNoProgress),
}

/// Backwards-compatible name for the manual attempt outcome.
pub type ManualCompactionOutcome = CompactionAttemptOutcome;

pub use crate::observability::CacheUsageReport;

pub type PromptCompositionEntry =
    crate::agent::request_builder::prompt_plan::PromptCompositionEntry;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LlmRetryLifecycle {
    pub attempt: usize,
    pub max_attempts: usize,
    pub delay_secs: u64,
    pub failure: crate::model::ModelFailure,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelStreamIssueKind {
    Recovering,
    LengthLimit,
}

#[derive(Debug, Clone)]
pub enum AgentEvent {
    ContextCompactionStarted {
        #[cfg_attr(not(test), allow(dead_code))]
        trigger: CompactionTrigger,
    },
    ContextCompactionNoProgress(CompactionNoProgress),
    /// A technical failure occurred after `ContextCompactionStarted`. Details
    /// remain in the returned `Result`, never in this diagnostic event.
    ContextCompactionFailed {
        #[cfg_attr(not(test), allow(dead_code))]
        trigger: CompactionTrigger,
    },
    #[cfg_attr(not(test), allow(dead_code))]
    ContextCompactionDelta {
        delta: String,
    },
    TokenUsageUpdated {
        used_tokens: u64,
        context_window_tokens: u64,
        input_tokens: u64,
        output_tokens: u64,
        output_duration_ms: Option<u64>,
        cached_tokens: u64,
        cache_report: Option<CacheUsageReport>,
    },
    LlmRequestTelemetry(LlmRequestTelemetry),
    LlmRetryScheduled(LlmRetryLifecycle),
    LlmRetryStarted(LlmRetryLifecycle),
    ReasoningDelta {
        item_id: String,
        delta: String,
    },
    ReasoningDone {
        item_id: String,
        text: String,
    },
    ModelStreamIssue {
        kind: ModelStreamIssueKind,
        message: String,
        detail: Option<String>,
        action: String,
    },
    AssistantMessage {
        parts: Vec<AssistantPart>,
    },
    AssistantToolCallBatch {
        parts: Vec<AssistantPart>,
    },
    InternalContinuation {
        text: String,
        source: crate::event_store::InternalContinuationSource,
    },
    ToolCallPending {
        call_id: String,
        name: String,
    },
    ToolCallStarted {
        call_id: String,
        name: String,
        args: Value,
    },
    ToolCallCancelled {
        call_id: String,
        name: String,
    },
    ToolCallFinished {
        call_id: String,
        name: String,
        ok: bool,
        output: ToolResult,
    },
    ToolOutputDelta {
        call_id: String,
        stream: ToolOutputStream,
        chunk: String,
    },
    ToolCallBatchFinished,
    TodoSnapshotUpdated {
        items: Vec<TodoItem>,
    },
    /// Global Fast Mode was persistently changed while preparing a request.
    /// This is a runtime projection only and is intentionally not journaled.
    FastModeChanged {
        enabled: bool,
    },
    ValidationAdvisory(ValidationAdvisory),
    ToolExecutionSummary(ToolExecutionSummaryEvent),
    #[cfg_attr(not(test), allow(dead_code))]
    ContextCompacted(ContextCompactionEvent),
    HistoryPublished {
        publication: crate::projection::context_history::HistoryPublication,
        revision: u64,
    },
    HistoryApplied {
        application: crate::projection::context_history::HistoryApplication,
        revision: u64,
        blocking: bool,
    },
    TurnFinalized(TurnFinalizedEvent),
}
