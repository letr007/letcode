use crate::agent::events::{
    LlmRequestErrorClass, LlmRequestTelemetry, LlmRequestTelemetryPhase, PromptCompositionEntry,
    ProviderUsageCompleteness, TokenUsageEstimate,
};
use crate::agent::prelude::{
    fake_codex_context, prepend_fake_claude_client_blocks, runtime_context_message,
};
use crate::agent::request_builder::{
    HistoryItem, ModelRequestMetadata, PromptMessage, ProtectedContextPolicy, RequestBuilderInput,
    build_request_for_usage_estimate, build_request_with_policy, effective_input_budget_tokens,
};
use crate::agent::runtime::Agent;
use crate::configuration::ApiProtocol;
use crate::model::ResolvedModelRoute;
use crate::observability::CacheUsageReport;
use crate::projection::runtime_context::{FrameVisibility, RuntimeSnapshot};
use anyhow::Result;
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Debug, Clone, Default)]
pub(super) struct LogicalRequestObservationTracker {
    previous: Option<crate::agent::request_builder::LogicalRequestObservation>,
}

/// Process-local provider-usage baseline for projecting context growth between
/// provider responses. This deliberately remains outside durable projections.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ProviderUsageAnchor {
    usage: TokenUsageEstimate,
    protocol_frontier_count: usize,
    protocol_prefix_digest: String,
}

pub(super) fn protocol_prefix_digest(
    frames: &[crate::projection::protocol_frames::ProtocolFrame],
) -> String {
    // 逐帧折叠成有界指纹串再统一哈希：不再对每帧 item 做大 JSON 全量序列化，也不把
    // 所有帧的序列化累积成一个大 Vec（1M 上下文下这是同步内存/CPU 洪水）。digest 仅供
    // 进程内前后一致性比较（压力 frontier / usage anchor），不落盘；有界指纹保留
    // 字段集合与有序边界，压缩后必变、未变 reload 必稳定。
    let mut fingerprints = Vec::with_capacity(frames.len().saturating_mul(64));
    for frame in frames {
        let identity = frame.bounded_identity_bytes();
        fingerprints.extend_from_slice(&(identity.len() as u64).to_le_bytes());
        fingerprints.extend_from_slice(crate::model::sha256_hex(&identity).as_bytes());
    }
    crate::model::sha256_hex(&fingerprints)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AdjacentRequestObservation {
    lcp_units: usize,
    lcp_bytes: u64,
    lcp_estimated_tokens: u64,
    current_unit_count: usize,
    first_breaker: Option<crate::agent::request_builder::LogicalRequestBreaker>,
    cohort_comparable: bool,
    cohort_changed: bool,
}

impl LogicalRequestObservationTracker {
    fn preview(
        &self,
        current: &crate::agent::request_builder::LogicalRequestObservation,
    ) -> AdjacentRequestObservation {
        let current_unit_count = current.units.len();
        let Some(previous) = &self.previous else {
            return AdjacentRequestObservation {
                lcp_units: 0,
                lcp_bytes: 0,
                lcp_estimated_tokens: 0,
                current_unit_count,
                first_breaker: None,
                cohort_comparable: false,
                cohort_changed: false,
            };
        };
        if previous.cohort != current.cohort {
            return AdjacentRequestObservation {
                lcp_units: 0,
                lcp_bytes: 0,
                lcp_estimated_tokens: 0,
                current_unit_count,
                first_breaker: None,
                cohort_comparable: false,
                cohort_changed: true,
            };
        }
        let mut lcp_units = 0;
        let mut lcp_bytes = 0;
        let mut lcp_estimated_tokens = 0;
        for (previous_unit, current_unit) in previous.units.iter().zip(&current.units) {
            if previous_unit.digest != current_unit.digest {
                break;
            }
            lcp_units += 1;
            lcp_bytes += current_unit.byte_count;
            lcp_estimated_tokens += current_unit.estimated_tokens;
        }
        AdjacentRequestObservation {
            lcp_units,
            lcp_bytes,
            lcp_estimated_tokens,
            current_unit_count,
            first_breaker: if lcp_units == previous.units.len() {
                None
            } else if lcp_units == current.units.len() {
                Some(crate::agent::request_builder::LogicalRequestBreaker::RemovedSuffix)
            } else {
                current.units.get(lcp_units).map(|unit| {
                    crate::agent::request_builder::LogicalRequestBreaker::CurrentUnit(unit.category)
                })
            },
            cohort_comparable: true,
            cohort_changed: false,
        }
    }
}

impl LogicalRequestObservationTracker {
    fn commit(&mut self, current: crate::agent::request_builder::LogicalRequestObservation) {
        self.previous = Some(current);
    }
}

pub(super) fn estimate_trailing_history_item_tokens(item: &HistoryItem) -> u64 {
    crate::agent::request_builder::estimate_history_item_tokens(item)
}

impl Agent {
    pub(super) fn preview_logical_observation(
        &self,
        observation: &crate::agent::request_builder::LogicalRequestObservation,
    ) -> AdjacentRequestObservation {
        self.logical_request_observations.preview(observation)
    }

    pub(super) fn commit_logical_observation(
        &mut self,
        observation: crate::agent::request_builder::LogicalRequestObservation,
    ) {
        self.logical_request_observations.commit(observation);
    }

    pub(super) fn clear_provider_usage_anchor(&mut self) {
        self.provider_usage_anchor = None;
    }

    /// Proc-local state (process identities, baselines, cache-prefix adjacency)
    /// must not bleed into a resumed read-model. Resume clears it wholesale.
    pub(super) fn clear_resume_proc_local(&mut self) {
        self.invalidate_request_projection();
        self.clear_provider_usage_anchor();
        self.logical_request_observations = LogicalRequestObservationTracker::default();
    }

    pub(super) fn install_provider_usage_anchor(&mut self, usage: TokenUsageEstimate) {
        let frames = self.active_protocol_frames();
        self.provider_usage_anchor = Some(ProviderUsageAnchor {
            usage,
            protocol_frontier_count: frames.len(),
            protocol_prefix_digest: protocol_prefix_digest(&frames),
        });
    }

    /// Returns provider usage plus the local estimate for frames appended since
    /// that provider response. A stale frontier deliberately fails open.
    pub(super) fn projected_token_usage(&self) -> Option<TokenUsageEstimate> {
        let anchor = self.provider_usage_anchor.as_ref()?;
        let mut frames = self.active_protocol_frames();
        if frames.len() < anchor.protocol_frontier_count
            || protocol_prefix_digest(&frames[..anchor.protocol_frontier_count])
                != anchor.protocol_prefix_digest
        {
            return None;
        }

        crate::agent::request_builder::project_model_images(
            &mut frames[anchor.protocol_frontier_count..],
            &self.active_model_metadata(),
        );
        let trailing_tokens = frames[anchor.protocol_frontier_count..]
            .iter()
            .map(|frame| estimate_trailing_history_item_tokens(&frame.to_history_item()))
            .sum::<u64>();
        Some(TokenUsageEstimate {
            used_tokens: anchor.usage.used_tokens.saturating_add(trailing_tokens),
            context_window_tokens: anchor.usage.context_window_tokens,
            input_tokens: anchor.usage.input_tokens.saturating_add(trailing_tokens),
            output_tokens: anchor.usage.output_tokens,
            cached_tokens: anchor.usage.cached_tokens,
        })
    }

    pub fn session_token_usage(&self) -> Result<TokenUsageEstimate> {
        self.active_session_usage(true).map(|(usage, _)| usage)
    }

    /// Estimate the live session's context usage and prompt composition for UI display
    /// without rejecting over-budget target models (e.g. switching from a larger window
    /// to a smaller one before compacting). Returns `Ok(None)` for empty sessions.
    pub(crate) fn active_session_token_usage_with_composition(
        &self,
    ) -> Result<Option<(TokenUsageEstimate, Vec<PromptCompositionEntry>)>> {
        if !self
            .runtime_snapshot
            .frames
            .iter()
            .any(|frame| frame.visibility == FrameVisibility::Active && frame.protocol.is_some())
        {
            return Ok(None);
        }
        self.active_session_usage(false).map(Some)
    }

    fn active_session_usage(
        &self,
        enforce_budget: bool,
    ) -> Result<(TokenUsageEstimate, Vec<PromptCompositionEntry>)> {
        self.estimate_session_usage(
            self.model(),
            self.model_catalog(),
            self.resolved_model_route()
                .map(Arc::as_ref)
                .filter(|route| route.model == self.model()),
            &self.runtime_snapshot,
            self.usage_prelude(
                &self.instructions,
                self.memory_snapshot(),
                self.session_id(),
            ),
            self.tool_definitions(),
            enforce_budget,
        )
    }

    /// Estimate selected content without decoding attachments or validating a
    /// wire request. Those checks belong to actual request preparation.
    pub(crate) fn candidate_session_usage_with_composition(
        &self,
        model_id: &str,
        runtime_snapshot: &RuntimeSnapshot,
        memory_snapshot: Option<&crate::guidance::memory::MemorySnapshot>,
    ) -> Result<(TokenUsageEstimate, Vec<PromptCompositionEntry>)> {
        self.candidate_session_usage_with_route(
            model_id,
            self.model_catalog(),
            self.resolved_model_route()
                .map(Arc::as_ref)
                .filter(|route| route.model == model_id),
            runtime_snapshot,
            memory_snapshot,
        )
    }

    pub(super) fn candidate_session_usage_with_route(
        &self,
        model_id: &str,
        model_catalog: &HashMap<String, ModelRequestMetadata>,
        runtime_route: Option<&ResolvedModelRoute>,
        runtime_snapshot: &RuntimeSnapshot,
        memory_snapshot: Option<&crate::guidance::memory::MemorySnapshot>,
    ) -> Result<(TokenUsageEstimate, Vec<PromptCompositionEntry>)> {
        let mut tools = self.tool_definitions();
        tools.retain(|tool| tool.origin != crate::agent::request_builder::ToolOrigin::Mcp);
        self.estimate_session_usage(
            model_id,
            model_catalog,
            runtime_route,
            runtime_snapshot,
            self.usage_prelude(&[], memory_snapshot, runtime_snapshot.session_id.as_deref()),
            tools,
            true,
        )
    }

    fn usage_prelude(
        &self,
        instructions: &[PromptMessage],
        memory_snapshot: Option<&crate::guidance::memory::MemorySnapshot>,
        session_id: Option<&str>,
    ) -> Vec<PromptMessage> {
        self.messages_with_instructions(instructions)
            .cloned()
            .chain(memory_snapshot.and_then(|memory| memory.prompt_message(session_id)))
            .collect()
    }

    fn estimate_session_usage(
        &self,
        model_id: &str,
        model_catalog: &HashMap<String, ModelRequestMetadata>,
        runtime_route: Option<&ResolvedModelRoute>,
        runtime_snapshot: &RuntimeSnapshot,
        mut prelude: Vec<PromptMessage>,
        tools: Vec<crate::agent::request_builder::ToolSpec>,
        enforce_budget: bool,
    ) -> Result<(TokenUsageEstimate, Vec<PromptCompositionEntry>)> {
        let mut model = model_catalog
            .get(model_id)
            .cloned()
            .unwrap_or(ModelRequestMetadata {
                context_window: None,
                max_output_tokens: None,
                supports_tools: true,
                supports_reasoning: false,
                parallel_tool_calls: true,
                ..Default::default()
            });
        if let Some(route) = runtime_route {
            model.supports_input_images = route.capabilities.input_images;
            model.supports_input_pdf = route.capabilities.input_pdf;
        }
        let policy = ProtectedContextPolicy::from_configured_reserve(
            None,
            effective_input_budget_tokens(&model, &tools),
        );
        let fake_protocol = runtime_route.map(|route| &route.protocol_id);
        let runtime_message = runtime_context_message(
            fake_protocol
                .and_then(|p| fake_codex_context(self, p))
                .as_ref(),
        );
        if let Some(protocol) = fake_protocol {
            prepend_fake_claude_client_blocks(self, protocol, &mut prelude);
        }
        prelude.extend(self.delegation_prelude_message());
        prelude.push(runtime_message);
        if let Some(message) = self.skill_prelude_message() {
            prelude.push(message);
        }
        let input = RequestBuilderInput {
            model_id,
            model,
            prelude: &prelude,
            snapshot: runtime_snapshot,
            tools: &tools,
        };
        let build = if enforce_budget {
            build_request_with_policy(input, Some(policy))?
        } else {
            build_request_for_usage_estimate(input, Some(policy))?
        };
        let usage = TokenUsageEstimate {
            used_tokens: build.budget.estimated_request_tokens,
            context_window_tokens: build.budget.context_window_tokens,
            input_tokens: build.budget.estimated_request_tokens,
            output_tokens: 0,
            cached_tokens: 0,
        };
        let composition = build
            .prompt_plan
            .composition(build.budget.estimated_tool_breakdown);
        Ok((usage, composition))
    }

    #[cfg(test)]
    pub(crate) fn install_provider_usage_anchor_for_test(&mut self, usage: TokenUsageEstimate) {
        self.install_provider_usage_anchor(usage);
    }

    #[cfg(test)]
    pub(crate) fn provider_usage_anchor_for_test(&self) -> Option<TokenUsageEstimate> {
        self.provider_usage_anchor
            .as_ref()
            .map(|anchor| anchor.usage)
    }

    #[cfg(test)]
    pub(crate) fn has_set_logical_request_observation_for_test(&self) -> bool {
        self.logical_request_observations.previous.is_some()
    }
}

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
        build: &crate::agent::request_builder::BuildResult,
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
            prompt_composition: build
                .prompt_plan
                .composition(budget.estimated_tool_breakdown),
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
