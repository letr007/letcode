use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{AdjacentRequestObservation, AutoContinueState, TodoItem};
use crate::config::ApiProtocol;
use crate::request_builder::HistoryToolCall;
use crate::tool::{ToolOutputStream, ToolResult};

pub use crate::transcript::{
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

/// Cache telemetry for the exact request represented by a token-usage event.
/// Configuration and serialized hints describe request intent; only
/// `actual_cached_tokens` describes a provider-reported cache hit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheUsageReport {
    pub configured: bool,
    pub hint_serialized: bool,
    pub retention_sent: Option<crate::config::PromptCacheRetention>,
    pub stable_prefix_segments: usize,
    pub stable_prompt_tokens: u64,
    pub volatile_prompt_tokens: u64,
    pub cacheable_prefix_tokens: u64,
    pub stable_after_boundary_tokens: u64,
    pub local_prefix_fingerprint: Option<String>,
    pub routing_key: Option<String>,
    pub actual_cached_tokens: Option<u64>,
}

pub type PromptCompositionEntry = crate::request_builder::prompt_plan::PromptCompositionEntry;

/// Safe, scalar-only provenance for one attempt of a logical model request.
/// Prompt, tool, and provider payloads deliberately do not cross this boundary.
impl LlmRequestTelemetry {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn prepared_from_build(
        logical_request_id: String,
        turn_id: u64,
        iteration: usize,
        attempt: usize,
        model: String,
        protocol: ApiProtocol,
        build: &crate::request_builder::BuildResult,
        tool_call_count_before: usize,
        tool_definitions_count: usize,
        observation: AdjacentRequestObservation,
    ) -> Self {
        let budget = build.budget;
        let cache = CacheUsageReport::from_build(build);
        let plan = build.prompt_plan.token_report();
        Self {
            logical_request_id,
            turn_id,
            iteration,
            attempt,
            phase: LlmRequestTelemetryPhase::Prepared,
            model,
            protocol,
            context_window_tokens: budget.context_window_tokens,
            input_budget_tokens: budget.input_budget_tokens,
            estimated_request_tokens: budget.estimated_request_tokens,
            estimated_prelude_tokens: budget.estimated_prelude_tokens,
            estimated_protected_tokens: budget.estimated_protected_tokens,
            protected_safe_ceiling_tokens: budget.protected_safe_ceiling_tokens,
            protected_reserve_tokens: budget.protected_reserve_tokens,
            estimated_unaddressable_protected_tokens: budget
                .estimated_unaddressable_protected_tokens,
            estimated_retained_history_tokens: budget.estimated_retained_history_tokens,
            estimated_tools_tokens: budget.estimated_tools_tokens,
            estimated_required_fallback_tokens: budget.estimated_required_fallback_tokens,
            original_history_items: budget.original_history_items,
            retained_history_items: budget.retained_history_items,
            dropped_history_items: budget.dropped_history_items,
            truncated: budget.truncated,
            prompt_segment_count: build.prompt_plan.segments.len(),
            prompt_contributor_count: build.prompt_plan.contributors.len(),
            prompt_composition: build.prompt_plan.composition(budget.estimated_tools_tokens),
            prompt_stable_prefix_hash: build.prompt_plan.stable_prefix_hash().map(str::to_owned),
            cache_first_volatile_index: plan.first_volatile_index,
            cache_configured: false,
            cache_hint_serialized: false,
            cache_retention_sent: None,
            cache_stable_prefix_segments: cache.stable_prefix_segments,
            cache_stable_prompt_tokens: cache.stable_prompt_tokens,
            cache_volatile_prompt_tokens: cache.volatile_prompt_tokens,
            cacheable_prefix_tokens: cache.cacheable_prefix_tokens,
            cache_stable_after_boundary_tokens: cache.stable_after_boundary_tokens,
            local_prefix_fingerprint: None,
            routing_key: None,
            tool_call_count_before,
            tool_definitions_count,
            adjacent_lcp_units: observation
                .cohort_comparable
                .then_some(observation.lcp_units),
            adjacent_lcp_bytes: observation
                .cohort_comparable
                .then_some(observation.lcp_bytes),
            adjacent_lcp_estimated_tokens: observation
                .cohort_comparable
                .then_some(observation.lcp_estimated_tokens),
            current_unit_count: observation.current_unit_count,
            first_breaker: observation.first_breaker,
            cohort_comparable: observation.cohort_comparable,
            cohort_changed: observation.cohort_changed,
            usage: None,
            usage_completeness: ProviderUsageCompleteness::UsageMissing,
            cache_write_tokens: None,
            provider_response_id: None,
            error_class: None,
        }
    }

    pub(crate) fn completed(
        &self,
        usage: Option<TokenUsageEstimate>,
        provider_response_id: Option<String>,
        usage_completeness: ProviderUsageCompleteness,
    ) -> Self {
        let mut telemetry = self.clone();
        telemetry.phase = LlmRequestTelemetryPhase::Completed;
        telemetry.usage = usage;
        telemetry.provider_response_id = provider_response_id;
        telemetry.usage_completeness = usage_completeness;
        telemetry
    }

    pub(crate) fn failed(&self, error_class: LlmRequestErrorClass) -> Self {
        let mut telemetry = self.clone();
        telemetry.phase = LlmRequestTelemetryPhase::Failed;
        telemetry.error_class = Some(error_class);
        telemetry
    }

    pub(crate) fn interrupted(&self, error_class: LlmRequestErrorClass) -> Self {
        let mut telemetry = self.clone();
        telemetry.phase = LlmRequestTelemetryPhase::Interrupted;
        telemetry.error_class = Some(error_class);
        telemetry
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LlmRetryLifecycle {
    pub attempt: usize,
    pub max_attempts: usize,
    pub delay_secs: u64,
    pub failure: crate::model_runtime::ModelFailure,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelStreamIssueKind {
    Recovering,
    LengthLimit,
}

impl CacheUsageReport {
    pub(crate) fn from_build(build: &crate::request_builder::BuildResult) -> Self {
        Self {
            configured: false,
            hint_serialized: false,
            retention_sent: None,
            stable_prefix_segments: build
                .prompt_plan
                .stable_prefix_end
                .map_or(0, |index| index + 1),
            stable_prompt_tokens: build.budget.plan_stable_prompt_tokens,
            volatile_prompt_tokens: build.budget.plan_volatile_prompt_tokens,
            cacheable_prefix_tokens: build.budget.plan_cacheable_prefix_tokens,
            stable_after_boundary_tokens: build.budget.plan_stable_after_boundary_tokens,
            local_prefix_fingerprint: None,
            routing_key: None,
            actual_cached_tokens: None,
        }
    }

    pub(crate) fn with_actual_cached_tokens(&self, actual_cached_tokens: u64) -> Self {
        let mut report = self.clone();
        report.actual_cached_tokens = Some(actual_cached_tokens);
        report
    }
}

#[derive(Debug, Clone)]
pub enum AgentEvent {
    TurnStarted(TurnStartedEvent),
    ContextCompactionStarted {
        #[allow(dead_code)]
        // Event payload retained for consumers that distinguish compaction triggers.
        trigger: CompactionTrigger,
    },
    ContextCompactionNoProgress(CompactionNoProgress),
    /// A technical failure occurred after `ContextCompactionStarted`. Details
    /// remain in the returned `Result`, never in this diagnostic event.
    ContextCompactionFailed {
        #[allow(dead_code)]
        // Event payload retained for consumers that distinguish compaction triggers.
        trigger: CompactionTrigger,
    },
    // Kept for transaction fixtures; production history publishes complete artifacts.
    #[cfg_attr(not(test), allow(dead_code))]
    ContextCompactionDelta {
        delta: String,
    },
    TokenUsageUpdated {
        used_tokens: u64,
        context_window_tokens: u64,
        input_tokens: u64,
        output_tokens: u64,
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
        content: String,
    },
    AssistantToolCallBatch {
        text: Option<String>,
        reasoning_content: Option<String>,
        reasoning_wire: Option<String>,
        calls: Vec<HistoryToolCall>,
    },
    InternalContinuation {
        text: String,
        source: crate::transcript::InternalContinuationSource,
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
    AutoContinueChanged {
        state: AutoContinueState,
    },
    /// Global Fast Mode was persistently changed while preparing a request.
    /// This is a runtime projection only and is intentionally not journaled.
    FastModeChanged {
        enabled: bool,
    },
    TurnContinuationBoundary,
    AutoContinuationScheduled {
        continuation_count: usize,
        remaining_unfinished: usize,
    },
    ValidationAdvisory(ValidationAdvisory),
    ToolExecutionSummary(ToolExecutionSummaryEvent),
    // Compatibility event exercised by old-journal transaction fixtures only.
    #[cfg_attr(not(test), allow(dead_code))]
    ContextCompacted(ContextCompactionEvent),
    HistoryPublished {
        publication: crate::context_history::HistoryPublication,
        revision: u64,
    },
    HistoryApplied {
        application: crate::context_history::HistoryApplication,
        revision: u64,
        blocking: bool,
    },
    TurnFinalized(TurnFinalizedEvent),
}
