use anyhow::{Result, anyhow};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::agent::{
    ContextCompactionEvent, ToolExecutionSummaryEvent, TurnFinalizedEvent, TurnStartedEvent,
    ValidationAdvisory,
};
use crate::context_tree::{ContextBlockRef, ContextNodeStatus, ContextSourceRef};
use crate::model_runtime::OpaqueReplayState;
use crate::request_builder::{HistoryToolCall, ModelReasoningEffort};
use crate::tool::ToolResult;
use crate::user_content::UserMessageContent;
use crate::workflow_state::{AutoContinueState, TodoItem};

use super::{InternalContinuationSource, LogicalCheckpointEventV1};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConversationRole {
    User,
    Assistant,
    Summary,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversationMessage {
    pub role: ConversationRole,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwarmMember {
    pub root_session_id: String,
    pub parent_session_id: String,
    pub child_session_id: String,
    pub depth: u32,
    pub agent_name: String,
    pub pool_ordinal: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StructuredSubagentResult {
    pub status: String,
    pub summary: String,
    pub malformed: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub findings: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files_read: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files_changed: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub commands_run: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub validation: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blockers: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub next_steps: Vec<String>,
    pub run_id: String,
    pub child_session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_excerpt: Option<String>,
}

fn default_usage_completeness() -> String {
    // Records written before completeness existed cannot distinguish an absent
    // provider usage object from an older schema.
    "legacy_unknown".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranscriptAssistantTurn {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_content: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replay: Option<OpaqueReplayState>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub calls: Vec<HistoryToolCall>,
}

pub(crate) fn normalize_transcript_event_for_v2(event: TranscriptEvent) -> Result<TranscriptEvent> {
    match event {
        TranscriptEvent::AssistantMessage { content } => {
            Ok(TranscriptEvent::AssistantTurn(TranscriptAssistantTurn {
                text: Some(content),
                reasoning_content: None,
                replay: None,
                calls: Vec::new(),
            }))
        }
        TranscriptEvent::AssistantToolCallBatch {
            text,
            reasoning_content,
            reasoning_wire,
            calls,
        } => {
            let replay = reasoning_wire
                .as_deref()
                .map(|wire| {
                    OpaqueReplayState::from_anthropic_thinking_blocks_json(wire)
                        .ok_or_else(|| anyhow!("invalid assistant replay state"))
                })
                .transpose()?;
            Ok(TranscriptEvent::AssistantTurn(TranscriptAssistantTurn {
                text,
                reasoning_content,
                replay,
                calls,
            }))
        }
        event => Ok(event),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranscriptRecord {
    pub session_id: String,
    pub sequence: u64,
    pub timestamp_ms: u128,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_branch_id: Option<String>,
    #[serde(flatten)]
    pub event: TranscriptEvent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum HistoryNavigationOperation {
    #[default]
    Navigate,
    Undo,
    Redo,
}

/// The request is derived from the parent session, so only its size is recorded
/// here.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistorianExchangeEvent {
    pub run_id: String,
    pub source_count: usize,
    /// Serialized size of the history payload handed to the provider. The fixed
    /// template prelude is not part of this number.
    pub payload_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<u64>,
    /// Characters in the complete response, before any excerpting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_chars: Option<u64>,
    /// `prepared`, `rejected` or `failed`.
    pub outcome: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Response text; oversized responses keep their head and tail.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TranscriptEvent {
    SessionStarted {
        model: String,
    },
    SessionWorkspace {
        root: String,
    },
    SessionRedaction {
        enabled: bool,
    },
    SessionSubagentsPolicy {
        policy: crate::config::SubagentsConfig,
    },
    SessionTitle {
        title: String,
    },
    SubagentStarted {
        run_id: String,
        parent_session_id: String,
        parent_run_id: String,
        child_session_id: String,
        agent_name: String,
        summary: String,
        #[serde(default)]
        pool_ordinal: u32,
    },
    SubagentActivated {
        run_id: String,
        member: SwarmMember,
    },
    SubagentDelegation {
        run_id: String,
        input: crate::tool::NormalizedSubagentInput,
    },
    SubagentLifecycle {
        run_id: String,
        parent_session_id: String,
        parent_run_id: String,
        agent_name: String,
        status: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    SubagentResult {
        run_id: String,
        parent_session_id: String,
        parent_run_id: String,
        child_session_id: String,
        agent_name: String,
        status: String,
        summary: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        structured_result: Option<StructuredSubagentResult>,
    },
    HistorianExchange(HistorianExchangeEvent),
    ModelChanged {
        previous_model: String,
        new_model: String,
    },
    ReasoningEffortChanged {
        model_id: String,
        effort: ModelReasoningEffort,
    },
    ContextBranchCreated {
        branch_id: String,
        parent_branch_id: String,
        base_sequence: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    ContextBranchSummary {
        branch_id: String,
        leaf_sequence: u64,
        summary: String,
    },
    ContextCheckout {
        branch_id: String,
        leaf_sequence: u64,
    },
    /// Durable session-history cursor. Content remains append-only; the
    /// selected frontier and complete redo stack are explicit transcript data.
    HistoryNavigation {
        #[serde(default)]
        operation: HistoryNavigationOperation,
        target_sequence: u64,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        redo_stack: Vec<u64>,
        /// Decode-only compatibility with the first single-redo implementation.
        #[serde(default, skip_serializing)]
        redo_target_sequence: Option<u64>,
    },
    ContextExperimentStarted {
        branch_id: String,
        parent_branch_id: String,
        base_sequence: u64,
    },
    ContextNodeCreated {
        node_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_node_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        purpose: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        block_ref: Option<ContextBlockRef>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source_ref: Option<ContextSourceRef>,
    },
    ContextNodeLifecycle {
        node_id: String,
        status: ContextNodeStatus,
    },
    ContextViewOperationMetadata {
        operation: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        node_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        block_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    HistoryPublished(crate::context_history::HistoryPublication),
    HistoryApplied(crate::context_history::HistoryApplication),
    ContextSummaryArtifactMetadata {
        node_id: String,
        artifact_id: String,
        artifact_kind: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        version: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        summary: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source_node_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source_block_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source_start_sequence: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source_end_sequence: Option<u64>,
    },
    /// Legacy no-op metadata accepted so older JSONL transcripts remain readable.
    FoldedOutputMetadata {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        node_id: Option<String>,
        output_id: String,
        output_kind: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        call_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stream: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        content: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        byte_count: Option<usize>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        line_count: Option<usize>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        truncated: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shell_command: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source_start_sequence: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source_end_sequence: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool_ok: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exit_status: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        provider_metadata: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        provider_fold_eligible: Option<bool>,
    },
    UserMessage {
        content: UserMessageContent,
    },
    TurnStarted(TurnStartedEvent),
    LlmRequestTelemetry {
        version: u32,
        logical_request_id: String,
        turn_id: u64,
        iteration: usize,
        attempt: usize,
        phase: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        error_class: Option<String>,
        model: String,
        protocol: String,
        context_window_tokens: u64,
        input_budget_tokens: u64,
        estimated_request_tokens: u64,
        estimated_prelude_tokens: u64,
        estimated_protected_tokens: u64,
        #[serde(default)]
        protected_safe_ceiling_tokens: u64,
        #[serde(default)]
        protected_reserve_tokens: u64,
        #[serde(default)]
        estimated_unaddressable_protected_tokens: u64,
        estimated_retained_history_tokens: u64,
        estimated_tools_tokens: u64,
        estimated_required_fallback_tokens: u64,
        original_history_items: usize,
        retained_history_items: usize,
        dropped_history_items: usize,
        truncated: bool,
        prompt_segment_count: usize,
        prompt_contributor_count: usize,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        prompt_composition: Vec<crate::request_builder::prompt_plan::PromptCompositionEntry>,
        #[serde(skip_serializing_if = "Option::is_none")]
        prompt_stable_prefix_hash: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        cache_first_volatile_index: Option<usize>,
        plan_total_prompt_tokens: u64,
        plan_stable_prompt_tokens: u64,
        plan_volatile_prompt_tokens: u64,
        plan_cacheable_prefix_tokens: u64,
        plan_stable_after_boundary_tokens: u64,
        cache_configured: bool,
        cache_hint_serialized: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        cache_retention_sent: Option<String>,
        cache_stable_prefix_segments: usize,
        cache_stable_prompt_tokens: u64,
        cache_volatile_prompt_tokens: u64,
        cacheable_prefix_tokens: u64,
        cache_stable_after_boundary_tokens: u64,
        tool_call_count_before: usize,
        tool_definitions_count: usize,
        #[serde(skip_serializing_if = "Option::is_none")]
        local_prefix_fingerprint: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        routing_key: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        provider_cached_tokens: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        provider_input_tokens: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        provider_output_tokens: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        provider_total_tokens: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        provider_response_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        adjacent_lcp_units: Option<usize>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        adjacent_lcp_bytes: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        adjacent_lcp_estimated_tokens: Option<u64>,
        #[serde(default)]
        current_unit_count: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        first_breaker: Option<String>,
        #[serde(default)]
        cohort_comparable: bool,
        #[serde(default)]
        cohort_changed: bool,
        #[serde(default = "default_usage_completeness")]
        usage_completeness: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cache_write_tokens: Option<u64>,
    },
    AssistantTurn(TranscriptAssistantTurn),
    /// Decode-only compatibility for legacy/v1 transcripts.
    AssistantMessage {
        content: String,
    },
    ReasoningMessage {
        content: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_ms: Option<u64>,
    },
    /// Decode-only compatibility for legacy/v1 transcripts.
    AssistantToolCallBatch {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reasoning_content: Option<String>,
        /// Provider-native reasoning state needed for exact replay after restore.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reasoning_wire: Option<String>,
        calls: Vec<HistoryToolCall>,
    },
    ToolCallStarted {
        call_id: String,
        name: String,
        args: Value,
    },
    ToolCallFinished {
        call_id: String,
        name: String,
        ok: bool,
        output: ToolResult,
    },
    ToolCallCancelled {
        call_id: String,
        name: String,
    },
    PermissionDecision {
        #[serde(skip_serializing_if = "Option::is_none")]
        call_id: Option<String>,
        tool: String,
        args: Value,
        allowed: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        /// "user" | "auto"; omitted means user for legacy records.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reviewer: Option<String>,
        /// "once" | "always" | "deny"
        #[serde(default, skip_serializing_if = "Option::is_none")]
        approval: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        risk: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reviewer_child_session_id: Option<String>,
    },
    PermissionModeChanged {
        previous_mode: String,
        new_mode: String,
    },
    FakeClientChanged {
        previous_client: Option<crate::fake::FakeClient>,
        new_client: Option<crate::fake::FakeClient>,
    },
    TodoSnapshot {
        items: Vec<TodoItem>,
    },
    AutoContinueChanged {
        state: AutoContinueState,
    },
    AutoContinuationScheduled {
        continuation_count: usize,
        remaining_unfinished: usize,
    },
    InternalContinuation {
        text: String,
        #[serde(default)]
        source: InternalContinuationSource,
    },
    ValidationAdvisory(ValidationAdvisory),
    ToolExecutionSummary(ToolExecutionSummaryEvent),
    ContextCompaction(ContextCompactionEvent),
    LogicalCheckpoint(LogicalCheckpointEventV1),
    TurnFinalized(TurnFinalizedEvent),
    TurnInterrupted {
        #[serde(skip_serializing_if = "Option::is_none")]
        turn_id: Option<u64>,
    },
    ContextExperimentReturned {
        branch_id: String,
        parent_branch_id: String,
        base_sequence: u64,
        outcome: String,
        summary: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        next_action: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        had_writes: bool,
    },
    Error {
        message: String,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TranscriptFileFingerprint {
    pub(crate) content_len: usize,
    pub(crate) content_digest: String,
}
