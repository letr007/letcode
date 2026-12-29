use crate::configuration::ApiProtocol;
use crate::projection::workflow_state::TodoItem;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::projection::protocol_frames::AssistantPart;
use crate::tool::{ToolOutputStream, ToolResult};

pub use crate::event_store::{
    ContextCompactionEvent, PromptCompositionEntry, ToolExecutionSummaryEvent, TurnFinalizedEvent,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TokenUsageEstimate {
    pub used_tokens: u64,
    pub context_window_tokens: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cached_tokens: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderUsageCompleteness {
    Complete,
    UsageMissing,
    Partial,
    CacheDetailsMissing,
}

impl ProviderUsageCompleteness {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Complete => "complete",
            Self::UsageMissing => "usage_missing",
            Self::Partial => "partial",
            Self::CacheDetailsMissing => "cache_details_missing",
        }
    }
}

#[derive(Debug, Clone)]
pub struct LlmRequestTelemetry {
    pub logical_request_id: String,
    pub turn_id: u64,
    pub iteration: usize,
    pub attempt: usize,
    pub phase: LlmRequestTelemetryPhase,
    pub duration_ms: Option<u64>,
    pub model: String,
    pub protocol: ApiProtocol,
    pub context_window_tokens: u64,
    pub input_budget_tokens: u64,
    pub estimated_request_tokens: u64,
    pub estimated_prelude_tokens: u64,
    pub estimated_protected_tokens: u64,
    pub protected_safe_ceiling_tokens: u64,
    pub protected_reserve_tokens: u64,
    pub estimated_unaddressable_protected_tokens: u64,
    pub estimated_retained_history_tokens: u64,
    pub estimated_tools_tokens: u64,
    pub estimated_required_fallback_tokens: u64,
    pub original_history_items: usize,
    pub retained_history_items: usize,
    pub dropped_history_items: usize,
    pub truncated: bool,
    pub prompt_segment_count: usize,
    pub prompt_contributor_count: usize,
    pub prompt_composition: Vec<PromptCompositionEntry>,
    pub prompt_stable_prefix_hash: Option<String>,
    pub cache_first_volatile_index: Option<usize>,
    pub cache_configured: bool,
    pub cache_hint_serialized: bool,
    pub cache_retention_sent: Option<crate::configuration::PromptCacheRetention>,
    pub cache_stable_prefix_segments: usize,
    pub cache_stable_prompt_tokens: u64,
    pub cache_volatile_prompt_tokens: u64,
    pub cacheable_prefix_tokens: u64,
    pub cache_stable_after_boundary_tokens: u64,
    pub local_prefix_fingerprint: Option<String>,
    pub routing_key: Option<String>,
    pub tool_call_count_before: usize,
    pub tool_definitions_count: usize,
    pub adjacent_lcp_units: Option<usize>,
    pub adjacent_lcp_bytes: Option<u64>,
    pub adjacent_lcp_estimated_tokens: Option<u64>,
    pub current_unit_count: usize,
    pub first_breaker: Option<crate::agent::request_builder::LogicalRequestBreaker>,
    pub cohort_comparable: bool,
    pub cohort_changed: bool,
    pub usage: Option<crate::model::ModelTokenUsage>,
    pub cache_write_tokens: Option<u64>,
    pub provider_response_id: Option<String>,
    pub error_class: Option<LlmRequestErrorClass>,
}

impl LlmRequestTelemetry {
    pub(crate) fn usage_completeness(&self) -> ProviderUsageCompleteness {
        match self.usage {
            None => ProviderUsageCompleteness::UsageMissing,
            Some(usage) if usage.input_tokens.is_none() || usage.output_tokens.is_none() => {
                ProviderUsageCompleteness::Partial
            }
            Some(usage) if usage.cached_input_tokens.is_none() => {
                ProviderUsageCompleteness::CacheDetailsMissing
            }
            Some(_) => ProviderUsageCompleteness::Complete,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LlmRequestTelemetryPhase {
    Prepared,
    Completed,
    Failed,
    Interrupted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LlmRequestErrorClass {
    RequestCreation,
    StreamRead,
    ProtocolValidation,
    ProviderTerminal,
}

impl LlmRequestErrorClass {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::RequestCreation => "request_creation",
            Self::StreamRead => "stream_read",
            Self::ProtocolValidation => "protocol_validation",
            Self::ProviderTerminal => "provider_terminal",
        }
    }
}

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
    HostedToolDone(Box<crate::model::HostedToolCall>),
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
        duration_ms: Option<u64>,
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
