use crate::model::sha256_hex;
pub use crate::model::{
    AnthropicThinkingConfig, AnthropicThinkingMode, ModelReasoningEffort, ModelReasoningSummary,
    ModelTextVerbosity, PromptCacheConfig, PromptCacheRetention,
};
use crate::observability::CacheUsageReport;
use anyhow::Result;
mod history_budget;
pub(crate) mod prompt_plan;
mod runtime_projection;
use crate::agent::request_builder::prompt_plan::{
    PlannedPrompt, PromptPlan, PromptPlanner, PromptPlannerInput, PromptSegmentContent,
    PromptSegmentRole,
};
#[cfg(test)]
use crate::projection::protocol_frames::ProtocolFrameItem;
pub(crate) use crate::projection::protocol_frames::history_items_from_frames;
use crate::projection::protocol_frames::{ProtocolFrame, validate_history_items_complete};
pub use crate::projection::protocol_frames::{
    ProtocolItem as HistoryItem, ProtocolToolCall as HistoryToolCall,
};
#[cfg(test)]
use crate::projection::runtime_context::RuntimeFrameKind;
#[cfg(test)]
use crate::projection::runtime_context::{
    FrameVisibility, RuntimeFrame, RuntimeFrameProvenance, RuntimeSource,
};
use crate::projection::runtime_context::{PromptContributorKind, RuntimeSnapshot};

#[cfg(test)]
use crate::projection::user_content::{UserAttachment, UserMessageContent};
use crate::tool::{ToolOrigin, ToolSpec};
#[cfg(test)]
use crate::{
    projection::protocol_frames::history_items_to_frames,
    projection::runtime_context::RuntimeFrameIdSeed,
};

#[cfg(test)]
use crate::agent::request_builder::prompt_plan::{PromptPlanBuildInput, build_prompt_plan};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ModelRequestMetadata {
    pub context_window: Option<u64>,
    pub input_limit: Option<u64>,
    pub output_limit: Option<u64>,
    pub effective_input_limit_tokens: Option<u64>,
    pub max_output_tokens: Option<u64>,
    pub output_auto: bool,
    pub supports_tools: bool,
    pub supports_input_images: bool,
    pub supports_input_pdf: bool,
    pub supports_reasoning: bool,
    pub reasoning_effort: Option<ModelReasoningEffort>,
    pub reasoning_efforts: Vec<ModelReasoningEffort>,
    pub reasoning_summary: Option<ModelReasoningSummary>,
    pub text_verbosity: Option<ModelTextVerbosity>,
    pub temperature: Option<f32>,
    pub top_p: Option<f32>,
    pub prompt_cache: PromptCacheConfig,
    pub parallel_tool_calls: bool,
    pub service_tier: Option<crate::model::service_tier::ServiceTier>,
    pub anthropic_thinking: AnthropicThinkingConfig,
    pub anthropic_betas: Vec<String>,
}

pub const DEFAULT_REASONING_EFFORTS: [ModelReasoningEffort; 6] = [
    ModelReasoningEffort::None,
    ModelReasoningEffort::Minimal,
    ModelReasoningEffort::Low,
    ModelReasoningEffort::Medium,
    ModelReasoningEffort::High,
    ModelReasoningEffort::Xhigh,
];

impl ModelRequestMetadata {
    pub fn context_window_tokens(&self) -> u64 {
        self.context_window
            .filter(|v| *v > 0)
            .unwrap_or(DEFAULT_FALLBACK_CONTEXT_WINDOW_TOKENS)
            .max(MIN_CONTEXT_WINDOW_TOKENS)
    }

    pub fn history_output_reserve_tokens(&self) -> u64 {
        let context_window = self.context_window_tokens();
        let reserve = if self.output_auto {
            self.max_output_tokens
                .or(self.output_limit)
                .filter(|v| *v > 0)
                .unwrap_or(context_window)
                .min(context_window / 4)
                .min(MAX_AUTO_OUTPUT_RESERVE_TOKENS)
        } else if let Some(explicit) = self.max_output_tokens.filter(|v| *v > 0) {
            explicit.max(MIN_OUTPUT_RESERVE_TOKENS)
        } else if let Some(limit) = self.output_limit.filter(|v| *v > 0) {
            limit.min(context_window / 4).max(MIN_OUTPUT_RESERVE_TOKENS)
        } else {
            DEFAULT_FALLBACK_OUTPUT_RESERVE_TOKENS.max(MIN_OUTPUT_RESERVE_TOKENS)
        };
        reserve.max(1)
    }

    pub fn input_limit_tokens(&self) -> Option<u64> {
        self.input_limit.filter(|v| *v > 0)
    }

    pub fn effective_input_limit_tokens(&self) -> Option<u64> {
        self.effective_input_limit_tokens.filter(|v| *v > 0)
    }

    pub fn output_tokens_for_input(&self, estimated_input: u64) -> Result<Option<u64>> {
        if !self.output_auto {
            return Ok(self.max_output_tokens.filter(|v| *v > 0));
        }

        let available = self
            .context_window_tokens()
            .saturating_sub(estimated_input)
            .saturating_sub(SAFETY_OVERHEAD_TOKENS);
        if available == 0 {
            anyhow::bail!(
                "estimated input tokens ({estimated_input}) leave no output budget in context window ({})",
                self.context_window_tokens()
            );
        }
        let ceiling = self
            .max_output_tokens
            .filter(|v| *v > 0)
            .or_else(|| self.output_limit.filter(|v| *v > 0))
            .unwrap_or(available);
        Ok(Some(available.min(ceiling)))
    }

    pub fn selectable_reasoning_efforts(&self) -> Vec<ModelReasoningEffort> {
        if !self.supports_reasoning {
            return Vec::new();
        }

        if self.reasoning_efforts.is_empty() {
            let mut efforts = DEFAULT_REASONING_EFFORTS.to_vec();
            if let Some(effort) = &self.reasoning_effort
                && !efforts.contains(effort)
            {
                efforts.push(effort.clone());
            }
            return efforts;
        }

        self.reasoning_efforts.clone()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptRole {
    System,
    Developer,
}

/// The producer-defined stability classification; never infer it from prompt text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptMessageOrigin {
    StaticPrelude,
    SkillCatalog,
    RuntimeClock,
    RuntimeContextView,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptMessage {
    pub role: PromptRole,
    pub text: String,
    #[serde(default = "default_prompt_message_origin")]
    pub origin: PromptMessageOrigin,
}

fn default_prompt_message_origin() -> PromptMessageOrigin {
    PromptMessageOrigin::StaticPrelude
}

impl PromptMessage {
    #[cfg(test)]
    pub fn developer(text: impl Into<String>) -> Self {
        Self {
            role: PromptRole::Developer,
            text: text.into(),
            origin: PromptMessageOrigin::StaticPrelude,
        }
    }

    pub fn system(text: impl Into<String>) -> Self {
        Self {
            role: PromptRole::System,
            text: text.into(),
            origin: PromptMessageOrigin::StaticPrelude,
        }
    }

    pub fn developer_with_origin(text: impl Into<String>, origin: PromptMessageOrigin) -> Self {
        Self {
            role: PromptRole::Developer,
            text: text.into(),
            origin,
        }
    }
}

#[derive(Debug, Clone)]
pub struct RequestBuilderInput<'a> {
    pub model_id: &'a str,
    pub model: ModelRequestMetadata,
    pub prelude: &'a [PromptMessage],
    pub snapshot: &'a RuntimeSnapshot,
    pub history_prefix: &'a [ProtocolFrame],
    pub tools: &'a [ToolSpec],
}

/// Configuration-normalized policy for provider-only current-turn pressure relief.
/// The dynamic default reserves 20% of the input budget, bounded to 256..65,536
/// tokens; zero explicitly selects reactive-only pressure handling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ProtectedContextPolicy {
    pub reserve_tokens: u64,
}

impl ProtectedContextPolicy {
    pub(crate) fn from_configured_reserve(configured: Option<u64>, input_budget: u64) -> Self {
        Self {
            reserve_tokens: configured
                .map(|reserve| reserve.min(input_budget))
                .unwrap_or_else(|| {
                    input_budget
                        .saturating_div(5)
                        .clamp(256, 65_536)
                        .min(input_budget)
                }),
        }
    }
}

/// Test-only fixture input that is converted to a runtime snapshot.
#[cfg(test)]
#[derive(Debug, Clone)]
pub(crate) struct TestRequestBuilderInput<'a> {
    pub model_id: &'a str,
    pub model: ModelRequestMetadata,
    pub prelude: &'a [PromptMessage],
    pub history: &'a [HistoryItem],
    pub protected_start_index: usize,
    pub tools: &'a [ToolSpec],
}

#[derive(Debug, Clone)]
pub(crate) struct SelectedPromptRequestInput {
    pub prompt_plan: PromptPlan,
    pub budget: BudgetReport,
}

/// Fixed reserve for the response budget when admitting a request.
pub const EMERGENCY_RESERVE_TOKENS: u64 = 2_048;

/// Final request admission derived from the assembled prompt budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RequestBudgetClassification {
    pub prompt_limit: u64,
    pub reserve: u64,
    pub hard_request_limit: u64,
    pub high_watermark: u64,
    pub safe: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ToolTokenBreakdown {
    pub builtin: u64,
    pub mcp: u64,
}

impl ToolTokenBreakdown {
    pub const fn total(self) -> u64 {
        self.builtin.saturating_add(self.mcp)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BudgetReport {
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
    pub estimated_tool_breakdown: ToolTokenBreakdown,
    pub estimated_required_fallback_tokens: u64,
    pub original_history_items: usize,
    pub retained_history_items: usize,
    pub dropped_history_items: usize,
    pub truncated: bool,
    pub plan_total_prompt_tokens: u64,
    pub plan_stable_prompt_tokens: u64,
    pub plan_volatile_prompt_tokens: u64,
    pub plan_cacheable_prefix_tokens: u64,
    pub plan_stable_after_boundary_tokens: u64,
}

impl BudgetReport {
    /// Classifies the final assembled request.
    ///
    /// - `safe`: hard admission gate (request tokens <= hard_request_limit)
    /// - `high_watermark`: soft advisory used only to *trigger* pressure compact
    pub fn request_classification(self) -> RequestBudgetClassification {
        let prompt_limit = self.input_budget_tokens;
        let reserve = EMERGENCY_RESERVE_TOKENS.min(prompt_limit);
        let hard_request_limit = prompt_limit.saturating_add(self.estimated_tools_tokens);
        // high_watermark remains as a soft advisory for telemetry/auto-checkpoint
        // hints. Admission itself is single-threshold: under the hard limit.
        let high_watermark = prompt_limit
            .saturating_sub(reserve)
            .saturating_add(self.estimated_tools_tokens);
        RequestBudgetClassification {
            prompt_limit,
            reserve,
            hard_request_limit,
            high_watermark,
            safe: self.estimated_request_tokens <= hard_request_limit,
        }
    }
}

#[derive(Debug, Clone)]
pub struct BuildResult {
    pub budget: BudgetReport,
    pub prompt_plan: PromptPlan,
}

impl BuildResult {
    pub(crate) fn cache_usage_report(&self) -> CacheUsageReport {
        CacheUsageReport {
            configured: false,
            hint_serialized: false,
            retention_sent: None,
            stable_prefix_segments: self
                .prompt_plan
                .stable_prefix_end
                .map_or(0, |index| index + 1),
            stable_prompt_tokens: self.budget.plan_stable_prompt_tokens,
            volatile_prompt_tokens: self.budget.plan_volatile_prompt_tokens,
            cacheable_prefix_tokens: self.budget.plan_cacheable_prefix_tokens,
            stable_after_boundary_tokens: self.budget.plan_stable_after_boundary_tokens,
            local_prefix_fingerprint: None,
            routing_key: None,
            actual_cached_tokens: None,
        }
    }
}

/// Process-local, complete logical units used only to compare adjacent final
/// requests. They are deliberately never serialized or attached to telemetry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LogicalRequestObservation {
    pub cohort: LogicalRequestCohort,
    pub units: Vec<LogicalRequestUnit>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LogicalRequestCohort {
    /// Digest of the serialized request after its provider input/messages are
    /// removed. This is process-local; no provider route identity is available
    /// here beyond non-sensitive fields serialized into the request itself.
    pub request_shape_digest: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LogicalRequestUnit {
    pub category: LogicalRequestUnitCategory,
    pub estimated_tokens: u64,
    pub byte_count: u64,
    pub digest: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LogicalRequestUnitCategory {
    StableKernel,
    RuntimeContext,
    History,
    User,
    Assistant,
    ToolCall,
    ToolOutput,
    Composite,
}

/// The first non-shared boundary between two comparable provider requests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LogicalRequestBreaker {
    CurrentUnit(LogicalRequestUnitCategory),
    RemovedSuffix,
}

impl LogicalRequestBreaker {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::CurrentUnit(category) => category.as_str(),
            Self::RemovedSuffix => "removed_suffix",
        }
    }
}

impl LogicalRequestUnitCategory {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::StableKernel => "stable_kernel",
            Self::RuntimeContext => "runtime_context",
            Self::History => "history",
            Self::User => "user",
            Self::Assistant => "assistant",
            Self::ToolCall => "tool_call",
            Self::ToolOutput => "tool_output",
            Self::Composite => "composite",
        }
    }
}

/// Converts protocol-owned prepared-wire inspection into semantic adjacent-request units.
/// The request builder never parses protocol fields from the wire body.
pub(crate) fn observe_logical_request(build: &BuildResult) -> LogicalRequestObservation {
    observe_prompt_segments(&build.prompt_plan.segments)
}

pub(crate) fn observe_prompt_segments(
    segments: &[prompt_plan::PromptSegment],
) -> LogicalRequestObservation {
    let units = segments
        .iter()
        .map(|segment| {
            let serialized = serde_json::to_vec(&serde_json::json!({
                "role": segment.role,
                "content": segment.content,
                "source": segment.source.contributor_kind,
            }))
            .expect("prompt segment serializes");
            LogicalRequestUnit {
                category: crate::agent::request_builder::prompt_segment_category(segment),
                estimated_tokens: segment.tokens.budget_input_tokens.unwrap_or(0),
                byte_count: serialized.len() as u64,
                digest: sha256_hex(&serialized),
            }
        })
        .collect();
    let shape = segments
        .iter()
        .map(|segment| {
            serde_json::json!({
                "role": segment.role,
                "content_kind": match &segment.content {
                    PromptSegmentContent::Text { .. } => "text",
                    PromptSegmentContent::UserContent { .. } => "user_content",
                    PromptSegmentContent::AssistantToolCalls { .. } => "assistant_tool_calls",
                    PromptSegmentContent::ToolOutput { .. } => "tool_output",
                },
            })
        })
        .collect::<Vec<_>>();
    LogicalRequestObservation {
        cohort: LogicalRequestCohort {
            request_shape_digest: sha256_hex(
                &serde_json::to_vec(&shape).expect("prompt shape serializes"),
            ),
        },
        units,
    }
}

pub(crate) fn prompt_segment_category(
    segment: &prompt_plan::PromptSegment,
) -> LogicalRequestUnitCategory {
    match segment.source.contributor_kind {
        PromptContributorKind::SystemPrelude
        | PromptContributorKind::DeveloperPrelude
        | PromptContributorKind::SkillMaterial => LogicalRequestUnitCategory::StableKernel,
        PromptContributorKind::RuntimeContext
        | PromptContributorKind::ContextMaterial
        | PromptContributorKind::ContextIndex => LogicalRequestUnitCategory::RuntimeContext,
        PromptContributorKind::TranscriptFrame
        | PromptContributorKind::CurrentTurn
        | PromptContributorKind::Other => match &segment.content {
            PromptSegmentContent::AssistantToolCalls { parts }
                if crate::projection::protocol_frames::assistant_parts_calls(parts)
                    .next()
                    .is_some() =>
            {
                LogicalRequestUnitCategory::ToolCall
            }
            PromptSegmentContent::ToolOutput { .. } => LogicalRequestUnitCategory::ToolOutput,
            _ => match segment.role {
                PromptSegmentRole::User => LogicalRequestUnitCategory::User,
                PromptSegmentRole::Assistant => LogicalRequestUnitCategory::Assistant,
                PromptSegmentRole::System | PromptSegmentRole::Developer => {
                    LogicalRequestUnitCategory::History
                }
                PromptSegmentRole::Tool => LogicalRequestUnitCategory::ToolOutput,
            },
        },
    }
}

const MIN_CONTEXT_WINDOW_TOKENS: u64 = 1024;
pub(crate) const DEFAULT_FALLBACK_CONTEXT_WINDOW_TOKENS: u64 = 256 * 1024;
const MIN_OUTPUT_RESERVE_TOKENS: u64 = 128;
const DEFAULT_FALLBACK_OUTPUT_RESERVE_TOKENS: u64 = 1024;
const MAX_AUTO_OUTPUT_RESERVE_TOKENS: u64 = 32_768;
const SAFETY_OVERHEAD_TOKENS: u64 = 256;

pub fn effective_input_budget_tokens(model: &ModelRequestMetadata, tools: &[ToolSpec]) -> u64 {
    let tools_tokens = if model.supports_tools {
        estimate_tools_tokens(tools)
    } else {
        0
    };
    effective_input_budget_tokens_for_tool_tokens(model, tools_tokens)
}

fn effective_input_budget_tokens_for_tool_tokens(
    model: &ModelRequestMetadata,
    tools_tokens: u64,
) -> u64 {
    let mut capped_input_budget = model
        .context_window_tokens()
        .saturating_sub(model.history_output_reserve_tokens())
        .saturating_sub(SAFETY_OVERHEAD_TOKENS)
        .max(1);
    if let Some(limit) = model.input_limit_tokens() {
        capped_input_budget = capped_input_budget.min(limit);
    }
    if let Some(cap) = model.effective_input_limit_tokens() {
        capped_input_budget = capped_input_budget.min(cap);
    }
    capped_input_budget.saturating_sub(tools_tokens).max(1)
}

#[cfg(test)]
pub fn build_request(input: RequestBuilderInput<'_>) -> Result<BuildResult> {
    build_request_with_policy(input, None)
}

pub(crate) fn build_request_with_policy(
    input: RequestBuilderInput<'_>,
    policy: Option<ProtectedContextPolicy>,
) -> Result<BuildResult> {
    build_request_with_budget_enforcement(input, policy, true)
}

pub(crate) fn build_request_for_usage_estimate(
    input: RequestBuilderInput<'_>,
    policy: Option<ProtectedContextPolicy>,
) -> Result<BuildResult> {
    build_request_with_budget_enforcement(input, policy, false)
}

fn build_request_with_budget_enforcement(
    input: RequestBuilderInput<'_>,
    policy: Option<ProtectedContextPolicy>,
    enforce_budget: bool,
) -> Result<BuildResult> {
    let protected_context_policy = policy.unwrap_or_else(|| {
        ProtectedContextPolicy::from_configured_reserve(
            None,
            effective_input_budget_tokens(&input.model, input.tools),
        )
    });
    let planner_input = PromptPlannerInput {
        model: &input.model,
        model_id: input.model_id,
        prelude: input.prelude,
        snapshot: input.snapshot,
        history_prefix: input.history_prefix,
        tools: input.tools,
        protected_context_policy,
    };
    let PlannedPrompt {
        prompt_plan,
        budget,
    } = if enforce_budget {
        PromptPlanner::plan(planner_input)?
    } else {
        PromptPlanner::plan_for_usage_estimate(planner_input)?
    };
    let prompt_plan = prompt_plan::canonicalize_prompt_plan(prompt_plan);
    finalize_selected_prompt(
        SelectedPromptRequestInput {
            prompt_plan,
            budget,
        },
        enforce_budget,
    )
}

/// Test-only fixture adapter. It always delegates to the canonical runtime path.
#[cfg(test)]
pub(crate) fn build_test_request(input: TestRequestBuilderInput<'_>) -> Result<BuildResult> {
    let prelude = input.prelude.to_vec();
    let frames = history_items_to_frames(input.history);
    let protected_start_index = input.protected_start_index;

    let mut snapshot = RuntimeSnapshot::new("test-request-builder");
    for (ordinal, frame) in frames.iter().enumerate() {
        let stable_key = frame.stable_prompt_key();
        let runtime_frame = RuntimeFrame::new(
            runtime_frame_kind(&frame.item),
            FrameVisibility::Active,
            crate::projection::runtime_context::RuntimeFrameProvenance::new(RuntimeSource::Derived),
            RuntimeFrameIdSeed {
                frame_kind: runtime_frame_kind(&frame.item),
                source: RuntimeSource::Derived,
                ordinal: ordinal as u32,
                stable_key: &stable_key,
                source_span: None,
            },
        )
        .with_protocol(frame.item.clone());
        if ordinal >= protected_start_index {
            snapshot
                .compaction
                .protected_frame_ids
                .push(runtime_frame.id);
        }
        snapshot.push_frame(runtime_frame);
    }
    build_request(RequestBuilderInput {
        model_id: input.model_id,
        model: input.model,
        prelude: &prelude,
        snapshot: &snapshot,
        history_prefix: &[],
        tools: input.tools,
    })
}

#[cfg(test)]
fn runtime_frame_kind(item: &ProtocolFrameItem) -> RuntimeFrameKind {
    match item {
        ProtocolFrameItem::ContextSummary { .. } => RuntimeFrameKind::Summary,
        ProtocolFrameItem::UserMessage { .. } | ProtocolFrameItem::UserShell { .. } => {
            RuntimeFrameKind::User
        }
        ProtocolFrameItem::InternalContinuation { .. } => RuntimeFrameKind::Reasoning,
        ProtocolFrameItem::AssistantTurn { .. } if !item.assistant_has_calls() => {
            RuntimeFrameKind::Assistant
        }
        ProtocolFrameItem::AssistantTurn { .. } => RuntimeFrameKind::ToolCall,
        ProtocolFrameItem::ToolOutput { .. } => RuntimeFrameKind::ToolOutput,
    }
}

pub(crate) fn build_request_from_selected_prompt(
    input: SelectedPromptRequestInput,
) -> Result<BuildResult> {
    finalize_selected_prompt(input, true)
}

fn finalize_selected_prompt(
    mut input: SelectedPromptRequestInput,
    enforce_budget: bool,
) -> Result<BuildResult> {
    let plan_tokens = input.prompt_plan.token_report();
    input.budget.plan_total_prompt_tokens = plan_tokens.total_prompt_tokens;
    input.budget.plan_stable_prompt_tokens = plan_tokens.stable_prompt_tokens;
    input.budget.plan_volatile_prompt_tokens = plan_tokens.volatile_prompt_tokens;
    input.budget.plan_cacheable_prefix_tokens = plan_tokens.cacheable_prefix_tokens;
    input.budget.plan_stable_after_boundary_tokens = plan_tokens.stable_after_boundary_tokens;
    input.budget.estimated_request_tokens = plan_tokens
        .total_prompt_tokens
        .saturating_add(input.budget.estimated_tools_tokens);
    if enforce_budget
        && input.budget.estimated_request_tokens
            > input
                .budget
                .input_budget_tokens
                .saturating_add(input.budget.estimated_tools_tokens)
    {
        anyhow::bail!("final prompt and tools exceed selected input budget");
    }
    Ok(BuildResult {
        budget: input.budget,
        prompt_plan: input.prompt_plan,
    })
}

pub(crate) fn provider_visible_protocol_frames(snapshot: &RuntimeSnapshot) -> Vec<ProtocolFrame> {
    runtime_projection::provider_visible_protocol_frames(snapshot)
}

pub(crate) fn project_model_images(frames: &mut [ProtocolFrame], model: &ModelRequestMetadata) {
    runtime_projection::project_model_images(frames, model);
}

fn protected_start_index_for_snapshot(
    snapshot: &RuntimeSnapshot,
    frames: &[ProtocolFrame],
) -> usize {
    runtime_projection::protected_start_index_for_snapshot(snapshot, frames)
}

fn ensure_protected_context_within_budget(
    input_budget: u64,
    prelude_tokens: u64,
    protected_tokens: u64,
) -> Result<()> {
    history_budget::ensure_protected_context_within_budget(
        input_budget,
        prelude_tokens,
        protected_tokens,
    )
}

fn validate_model_metadata(model: &ModelRequestMetadata) -> Result<()> {
    history_budget::validate_model_metadata(model)
}

pub(crate) fn fact_budget_tokens(context_window_tokens: u64) -> u64 {
    history_budget::fact_budget_tokens(context_window_tokens)
}

pub(crate) fn estimate_history_item_tokens(item: &HistoryItem) -> u64 {
    match item {
        HistoryItem::ContextSummary { text }
        | HistoryItem::InternalContinuation { text }
        | HistoryItem::UserShell { text } => (text.len() as u64).div_ceil(4).saturating_add(8),
        HistoryItem::UserMessage { content } => {
            let text_bytes = content.prompt_plan_text().len() as u64;
            let visual_tokens = content
                .attachments
                .iter()
                .map(crate::projection::user_content::UserAttachment::visual_token_charge)
                .sum::<u64>();
            text_bytes
                .div_ceil(4)
                .saturating_add(8)
                .saturating_add(visual_tokens)
        }
        HistoryItem::AssistantTurn { parts } => {
            let text_bytes = parts
                .iter()
                .map(|part| match part {
                    crate::projection::protocol_frames::AssistantPart::MessageBoundary {
                        ..
                    } => 0,
                    crate::projection::protocol_frames::AssistantPart::Text { text } => {
                        text.len() as u64
                    }
                    crate::projection::protocol_frames::AssistantPart::Reasoning {
                        text, ..
                    } => text.len() as u64,
                    crate::projection::protocol_frames::AssistantPart::HostedTool(call) => {
                        (call.call_id.len()
                            + call.name.len()
                            + call.arguments.to_string().len()
                            + call.status.len()) as u64
                    }
                    crate::projection::protocol_frames::AssistantPart::ToolCall(call) => {
                        (call.call_id.len() + call.name.len() + call.arguments_json.len()) as u64
                    }
                })
                .sum::<u64>();
            text_bytes.div_ceil(4).saturating_add(8)
        }
        HistoryItem::ToolOutput {
            call_id,
            output_json,
            attachments,
        } => {
            let placeholder_bytes = attachments
                .iter()
                .map(|attachment| attachment.prompt_plan_placeholder().len() as u64 + 1)
                .sum::<u64>();
            let text_bytes = (call_id.len() + output_json.len()) as u64 + placeholder_bytes;
            let visual_tokens = attachments
                .iter()
                .map(crate::projection::user_content::UserAttachment::visual_token_charge)
                .sum::<u64>();
            text_bytes
                .div_ceil(4)
                .saturating_add(8)
                .saturating_add(visual_tokens)
        }
    }
}

pub(crate) fn estimate_history_tokens(items: &[HistoryItem]) -> u64 {
    items.iter().map(estimate_history_item_tokens).sum()
}

pub(crate) fn estimate_prompt_message_tokens(message: &PromptMessage) -> u64 {
    (message.text.len() as u64).div_ceil(4).saturating_add(8)
}

pub(crate) fn estimate_prelude_tokens(items: &[PromptMessage]) -> u64 {
    items.iter().map(estimate_prompt_message_tokens).sum()
}

pub(crate) fn estimate_tools_tokens(tools: &[ToolSpec]) -> u64 {
    if tools.is_empty() {
        return 0;
    }
    let json_len = serde_json::to_string(tools).map(|s| s.len()).unwrap_or(0);
    (json_len as u64).div_ceil(4).saturating_add(16)
}

pub(crate) fn estimate_tool_token_breakdown(tools: &[ToolSpec]) -> ToolTokenBreakdown {
    let total = estimate_tools_tokens(tools);
    if total == 0 {
        return ToolTokenBreakdown::default();
    }

    let mut builtin_weight = 0_u64;
    let mut mcp_weight = 0_u64;
    for tool in tools {
        let len = serde_json::to_string(tool)
            .map(|s| s.len() as u64)
            .unwrap_or(0)
            .max(1);
        match tool.origin {
            ToolOrigin::Builtin => builtin_weight += len,
            ToolOrigin::Mcp => mcp_weight += len,
        }
    }

    match (builtin_weight, mcp_weight) {
        (_, 0) => ToolTokenBreakdown {
            builtin: total,
            mcp: 0,
        },
        (0, _) => ToolTokenBreakdown {
            builtin: 0,
            mcp: total,
        },
        (builtin_w, mcp_w) => {
            let sum = u128::from(builtin_w) + u128::from(mcp_w);
            let mcp = ((u128::from(mcp_w) * u128::from(total) + sum / 2) / sum) as u64;
            let mcp = mcp.clamp(1, total - 1);
            ToolTokenBreakdown {
                builtin: total - mcp,
                mcp,
            }
        }
    }
}

#[cfg(test)]
#[path = "../../tests/internal/agent/request_builder/request_builder_tests.rs"]
mod tests;
