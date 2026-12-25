use anyhow::{Result, anyhow};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::agent::request_builder::{HistoryToolCall, ModelReasoningEffort};
use crate::configuration::ApiProtocol;
use crate::projection::context_tree::state::{
    ContextBlockRef, ContextNodeStatus, ContextSourceRef,
};
use crate::projection::protocol_frames::{AssistantPart, OpaqueReplayState};
use crate::projection::runtime_context::{HistoryApplication, HistoryPublication};
use crate::projection::user_content::UserMessageContent;
use crate::projection::workflow_state::TodoItem;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct AutoContinueState {
    pub enabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum InternalContinuationSource {
    #[default]
    Legacy,
    AutoContinue,
    StreamRecovery,
    LogicalCheckpoint,
    SubagentCompletion,
    ShellCompletion,
    /// Workflow state restated to the model after a compaction retired the
    /// conversation that introduced it.
    CompactionReminder,
}

/// Durable, provider-facing facts retained when a logical segment is closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogicalCheckpointRetainedKindV1 {
    UserRequirement,
    UnresolvedError,
    FileWriteFact,
    TestResult,
    Permission,
    Commit,
    WorkflowState,
}

impl LogicalCheckpointRetainedKindV1 {
    pub(crate) fn rank(self) -> u8 {
        match self {
            Self::UserRequirement => 0,
            Self::UnresolvedError => 1,
            Self::FileWriteFact => 2,
            Self::TestResult => 3,
            Self::Permission => 4,
            Self::Commit => 5,
            Self::WorkflowState => 6,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum LogicalCheckpointAuditSourceV1 {
    TranscriptSpan {
        start_sequence: u64,
        end_sequence: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogicalCheckpointRetainedItemV1 {
    pub kind: LogicalCheckpointRetainedKindV1,
    pub title: String,
    pub detail: String,
    pub audit_source: LogicalCheckpointAuditSourceV1,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogicalCheckpointSourceSpanV1 {
    pub start_sequence: u64,
    pub end_sequence: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogicalCheckpointEventV1 {
    pub schema_version: u32,
    pub checkpoint_id: String,
    pub turn_id: u64,
    pub previous_segment_id: u64,
    pub segment_id: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_checkpoint_id: Option<String>,
    pub boundary_sequence: u64,
    pub context_scope_revision: u64,
    pub covered_source_spans: Vec<LogicalCheckpointSourceSpanV1>,
    pub retained_items: Vec<LogicalCheckpointRetainedItemV1>,
}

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValidationAdvisory {
    pub write_effects: usize,
    pub validation_effects: usize,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub failed_validation_effects: usize,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnStartedEvent {
    pub turn_id: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnFinalizedEvent {
    pub turn_id: u64,
    pub outcome: String,
    pub tool_call_count: usize,
    pub continuation_count: usize,
    pub write_effects: usize,
    pub validation_effects: usize,
    pub failed_validation_effects: usize,
    pub validation_advisory_emitted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolExecutionSummaryEvent {
    pub turn_id: u64,
    pub call_id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args_json_bytes: Option<u64>,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rejection: Option<String>,
    pub effect_kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub primary_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompactionFileOperations {
    pub read_files: Vec<String>,
    pub modified_files: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompactionCheckpoint {
    #[serde(default)]
    pub next_action: String,
    pub continuation: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub split_turn_handoff: Option<String>,
    #[serde(default)]
    pub file_operations: CompactionFileOperations,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextCompactionEvent {
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_kept_entry_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tail_start_index: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkpoint: Option<CompactionCheckpoint>,
}

impl ContextCompactionEvent {
    #[cfg(test)]
    pub fn succeeded(summary: impl Into<String>, tail_start_index: usize) -> Self {
        Self {
            summary: summary.into(),
            first_kept_entry_id: None,
            tail_start_index: Some(tail_start_index),
            checkpoint: None,
        }
    }

    #[cfg(test)]
    pub fn checkpointed(
        summary: impl Into<String>,
        tail_start_index: usize,
        checkpoint: CompactionCheckpoint,
    ) -> Self {
        Self {
            summary: summary.into(),
            first_kept_entry_id: None,
            tail_start_index: Some(tail_start_index),
            checkpoint: Some(checkpoint),
        }
    }

    #[cfg(test)]
    pub fn succeeded_at(summary: impl Into<String>, first_kept_entry_id: Option<String>) -> Self {
        assert!(
            first_kept_entry_id
                .as_deref()
                .is_none_or(|entry_id| !entry_id.trim().is_empty()),
            "modern context compaction first_kept_entry_id must not be empty"
        );
        Self {
            summary: summary.into(),
            first_kept_entry_id,
            tail_start_index: None,
            checkpoint: None,
        }
    }
}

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
    CacheDetailsMissing,
}

impl ProviderUsageCompleteness {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Complete => "complete",
            Self::UsageMissing => "usage_missing",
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
    pub prompt_composition: Vec<crate::agent::request_builder::prompt_plan::PromptCompositionEntry>,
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
    pub usage: Option<TokenUsageEstimate>,
    pub usage_completeness: ProviderUsageCompleteness,
    pub cache_write_tokens: Option<u64>,
    pub provider_response_id: Option<String>,
    pub error_class: Option<LlmRequestErrorClass>,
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolResult {
    pub ok: bool,
    pub tool: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
    #[serde(default, alias = "images", skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<crate::projection::user_content::UserAttachment>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<ToolError>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_text: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolError {
    pub message: String,
    pub recoverable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NormalizedSubagentInput {
    pub objective: String,
    pub owned_paths: Vec<String>,
    pub timeout_secs: Option<u64>,
    pub max_tool_calls: Option<usize>,
    pub model: Option<String>,
    pub target_child_session_id: Option<String>,
    #[serde(default)]
    pub background: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubagentStatus {
    Running,
    Completed,
    Failed,
    BudgetExhausted,
    Cancelled,
    TimedOut,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubagentFailureKind {
    Hard,
    Logical,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentRunSummary {
    pub run_id: String,
    pub child_session_id: String,
    pub agent_name: String,
    pub status: SubagentStatus,
    pub failure_kind: Option<SubagentFailureKind>,
    pub summary: String,
    pub structured_result: StructuredSubagentResult,
    pub plain_result: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SubagentJob {
    pub active: bool,
    pub run_id: String,
    pub child_session_id: String,
    pub agent_name: String,
    pub status: String,
    pub summary: String,
    pub pool_ordinal: u32,
}

fn is_zero(value: &usize) -> bool {
    *value == 0
}

fn default_usage_completeness() -> String {
    // Records written before completeness existed cannot distinguish an absent
    // provider usage object from an older schema.
    "legacy_unknown".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(from = "TranscriptAssistantTurnRepr")]
pub struct TranscriptAssistantTurn {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<AssistantPart>,
}

impl TranscriptAssistantTurn {
    pub(crate) fn text(&self) -> Option<String> {
        crate::projection::protocol_frames::assistant_parts_text(&self.parts)
    }

    /// Text parts and progress updates, in order.
    pub(crate) fn display_text(&self) -> Option<String> {
        let mut text = String::new();
        let mut found = false;
        for part in &self.parts {
            if let AssistantPart::Text { text: value }
            | AssistantPart::Reasoning {
                text: value,
                progress_update: true,
                ..
            } = part
            {
                text.push_str(value);
                found = true;
            }
        }
        found.then_some(text)
    }

    pub(crate) fn display_reasoning(&self) -> String {
        let mut reasoning = String::new();
        for part in &self.parts {
            if let AssistantPart::Reasoning {
                text,
                progress_update: false,
                ..
            } = part
            {
                reasoning.push_str(text);
            }
        }
        reasoning
    }

    pub(crate) fn calls(&self) -> impl Iterator<Item = &HistoryToolCall> {
        crate::projection::protocol_frames::assistant_parts_calls(&self.parts)
    }
}

#[derive(Deserialize)]
struct TranscriptAssistantTurnRepr {
    #[serde(default)]
    parts: Vec<AssistantPart>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    reasoning_content: Option<String>,
    #[serde(default)]
    replay: Option<OpaqueReplayState>,
    #[serde(default)]
    calls: Vec<HistoryToolCall>,
}

impl From<TranscriptAssistantTurnRepr> for TranscriptAssistantTurn {
    fn from(repr: TranscriptAssistantTurnRepr) -> Self {
        if !repr.parts.is_empty() {
            return Self { parts: repr.parts };
        }
        Self {
            parts: crate::projection::protocol_frames::assistant_parts_from_legacy(
                repr.text,
                repr.reasoning_content,
                repr.replay,
                repr.calls,
            ),
        }
    }
}

pub(crate) fn normalize_transcript_event_for_v2(event: TranscriptEvent) -> Result<TranscriptEvent> {
    match event {
        TranscriptEvent::AssistantMessage { content } => {
            Ok(TranscriptEvent::AssistantTurn(TranscriptAssistantTurn {
                parts: vec![AssistantPart::Text { text: content }],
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
            let mut parts = Vec::new();
            if let Some(text) = text {
                parts.push(AssistantPart::Text { text });
            }
            if reasoning_content.is_some() || replay.is_some() {
                parts.push(AssistantPart::Reasoning {
                    item_id: None,
                    text: reasoning_content.unwrap_or_default(),
                    replay,
                    progress_update: false,
                });
            }
            parts.extend(calls.into_iter().map(AssistantPart::ToolCall));
            Ok(TranscriptEvent::AssistantTurn(TranscriptAssistantTurn {
                parts,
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum BackgroundShellResult {
    Exited {
        code: Option<i32>,
        duration_ms: u64,
        output_bytes: u64,
        preview: String,
    },
    Killed {
        reason: String,
        duration_ms: u64,
        output_bytes: u64,
        preview: String,
    },
    Failed {
        reason: String,
    },
    Interrupted,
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
        policy: crate::configuration::SubagentsConfig,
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
        input: NormalizedSubagentInput,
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
        #[serde(default)]
        background: bool,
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
    HistoryPublished(HistoryPublication),
    HistoryApplied(HistoryApplication),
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
        prompt_composition: Vec<crate::agent::request_builder::prompt_plan::PromptCompositionEntry>,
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
    BackgroundShellStarted {
        task_id: String,
        command: String,
    },
    BackgroundShellFinished {
        task_id: String,
        result: BackgroundShellResult,
    },
    UserShellStarted {
        id: String,
        command: String,
    },
    UserShellFinished {
        id: String,
        command: String,
        result: std::result::Result<crate::tool::command::ShellResult, String>,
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
        previous_client: Option<crate::model::fake::FakeClient>,
        new_client: Option<crate::model::fake::FakeClient>,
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

pub(crate) fn record_is_session_content(record: &TranscriptRecord) -> bool {
    record.event.is_session_content()
}

pub(crate) fn record_is_user_message(record: &TranscriptRecord) -> bool {
    matches!(record.event, TranscriptEvent::UserMessage { .. })
}

pub(crate) fn record_is_session_title(record: &TranscriptRecord) -> bool {
    matches!(record.event, TranscriptEvent::SessionTitle { .. })
}

impl TranscriptEvent {
    pub(crate) fn is_context_branch_metadata(&self) -> bool {
        matches!(
            self,
            Self::ContextBranchCreated { .. }
                | Self::ContextBranchSummary { .. }
                | Self::ContextCheckout { .. }
                | Self::HistoryNavigation { .. }
                | Self::ContextExperimentStarted { .. }
                | Self::ContextNodeCreated { .. }
                | Self::ContextNodeLifecycle { .. }
                | Self::ContextViewOperationMetadata { .. }
                | Self::ContextSummaryArtifactMetadata { .. }
                | Self::FoldedOutputMetadata { .. }
        )
    }

    /// Events represented as selectable transcript history entries. Metadata
    /// remains journal-visible but is deliberately absent from the user tree.
    pub(crate) fn is_session_history_entry(&self) -> bool {
        matches!(
            self,
            Self::UserMessage { .. }
                | Self::AssistantTurn(_)
                | Self::AssistantMessage { .. }
                | Self::ReasoningMessage { .. }
                | Self::AssistantToolCallBatch { .. }
                | Self::ToolCallStarted { .. }
                | Self::ToolCallFinished { .. }
                | Self::ToolCallCancelled { .. }
                | Self::UserShellFinished { .. }
                | Self::InternalContinuation { .. }
                | Self::ContextCompaction(_)
                | Self::HistoryApplied(_)
                | Self::LogicalCheckpoint(_)
                | Self::Error { .. }
        )
    }

    pub(crate) fn is_session_content(&self) -> bool {
        matches!(
            self,
            Self::UserMessage { .. }
                | Self::AssistantTurn(_)
                | Self::AssistantMessage { .. }
                | Self::ReasoningMessage { .. }
                | Self::ToolCallStarted { .. }
                | Self::ToolCallFinished { .. }
                | Self::ToolCallCancelled { .. }
                | Self::BackgroundShellStarted { .. }
                | Self::BackgroundShellFinished { .. }
                | Self::UserShellStarted { .. }
                | Self::UserShellFinished { .. }
                | Self::PermissionDecision { .. }
                | Self::TodoSnapshot { .. }
                | Self::AutoContinueChanged { .. }
                | Self::Error { .. }
                | Self::ContextCompaction(..)
                | Self::ContextExperimentReturned { .. }
        )
    }
}
