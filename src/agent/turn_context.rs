use crate::agent::request_builder::LogicalRequestObservation;
use crate::agent::request_builder::{
    HistoryItem, PromptMessage, ProtectedContextPolicy, RequestBuilderInput,
    SelectedPromptRequestInput, build_request_from_selected_prompt, build_request_with_policy,
    effective_input_budget_tokens, observe_logical_request,
};
use crate::agent::runtime::Agent;
use crate::configuration::ApiProtocol;
use crate::projection::runtime_context::FrameVisibility;
use crate::projection::user_content::UserMessageContent;
use crate::tool::ToolSpec;
use anyhow::{Result, ensure};
use std::time::{Duration, SystemTime};

#[cfg_attr(test, derive(Default))]
pub(crate) struct AgentTurnContext {
    pub(super) prelude: Vec<PromptMessage>,
    pub(super) protected_start_index: usize,
    pub(super) active_epoch: Option<ActiveEpoch>,
    pub(super) persistent_window: Option<SystemTime>,
}

impl AgentTurnContext {
    pub(crate) fn begin(agent: &mut Agent, user_content: UserMessageContent) -> Result<Self> {
        let turn_prelude = agent.turn_prelude();
        let protected_start_index = agent.active_history_items().len();
        let previous_turn_start_index = agent.turn.current_turn_start_index;
        agent.turn.current_turn_start_index = Some(protected_start_index);
        if !user_content.has_no_parts()
            && let Err(error) =
                agent.append_prepared_history_item(HistoryItem::user_content(user_content))
        {
            agent.turn.current_turn_start_index = previous_turn_start_index;
            return Err(error);
        }
        Ok(Self {
            prelude: turn_prelude,
            protected_start_index,
            active_epoch: None,
            persistent_window: None,
        })
    }

    pub(super) fn update_persistent_window(&mut self, client_clock: bool, now: SystemTime) {
        const REFRESH: Duration = Duration::from_secs(12 * 3600);
        if let Some(start) = self.persistent_window {
            if client_clock && now.duration_since(start).unwrap_or_default() < REFRESH {
                return;
            }
            self.prelude.pop();
            self.persistent_window = None;
        } else if !client_clock {
            return;
        }
        if client_clock {
            self.prelude.push(super::prelude::persistent_message(now));
            self.persistent_window = Some(now);
        }
        self.active_epoch = None;
    }

    pub(super) fn preview(
        &self,
        agent: &Agent,
        protocol: ApiProtocol,
        tools: &[ToolSpec],
    ) -> Result<ActiveEpochPreview> {
        match agent.prepare_active_epoch(protocol, self, tools)? {
            ActiveEpochPreparation::Warm(preview) => Ok(preview),
            ActiveEpochPreparation::ColdRequired(_) => {
                agent.preview_active_epoch(protocol, &self.prelude, tools)
            }
        }
    }

    pub(super) fn commit_active_epoch(&mut self, preview: ActiveEpochPreview) {
        self.active_epoch = Some(preview.epoch);
    }

    pub(super) fn commit_resolved_active_epoch(
        &mut self,
        mut preview: ActiveEpochPreview,
        observation: LogicalRequestObservation,
    ) -> Result<()> {
        if matches!(preview.transition, ActiveEpochTransition::Append { .. })
            && let Some(previous) = self.active_epoch.as_ref()
        {
            ensure!(
                observation.units.len() >= previous.observation.units.len()
                    && observation.units[..previous.observation.units.len()]
                        == previous.observation.units[..],
                "active epoch committed resolved wire units are not an exact prefix"
            );
            ensure!(
                observation.cohort.request_shape_digest == previous.request_shape_digest,
                "active epoch resolved request shape changed while rebuilding"
            );
        }
        preview.epoch.request_shape_digest = observation.cohort.request_shape_digest.clone();
        preview.epoch.observation = observation;
        self.commit_active_epoch(preview);
        Ok(())
    }
}

/// Ephemeral authority for the active cache prefix. It deliberately stores
/// only process-local identities, never prompt bytes or transcript data.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct ActiveEpoch {
    turn_id: u64,
    request_shape_digest: String,
    pub(super) observation: crate::agent::request_builder::LogicalRequestObservation,
    pub(super) committed_plan: crate::agent::request_builder::prompt_plan::PromptPlan,
    tools: Vec<ToolSpec>,
    protocol_frontier_count: usize,
    protocol_frontier_token: u64,
    protocol_append_generation: u64,
    projection_generation: u64,
    budget: crate::agent::request_builder::BudgetReport,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ColdRequiredReason {
    NoActiveEpoch,
    TurnChanged,
    RequestProjectionChanged,
    ToolDefinitionsChanged,
    ProtocolFrontierChanged,
    TruncatedOrReselected,
    UnsupportedAppendShape,
    SuffixValidationFailed,
    BudgetRequiresColdPlan,
}

#[derive(Debug, Clone)]
#[cfg_attr(not(test), allow(dead_code))]
pub(super) enum ActiveEpochPreparation {
    Warm(ActiveEpochPreview),
    ColdRequired(ColdRequiredReason),
}

#[derive(Debug, Clone)]
pub(super) struct ActiveEpochPreview {
    pub(super) epoch: ActiveEpoch,
    pub(super) build: crate::agent::request_builder::BuildResult,
    pub(super) transition: ActiveEpochTransition,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ActiveEpochTransition {
    Cold,
    Append { added: usize },
}

impl Agent {
    fn appended_protocol_frames(
        &self,
        previous: &ActiveEpoch,
    ) -> Option<Vec<crate::projection::protocol_frames::ProtocolFrame>> {
        let appended_ids = self.protocol_append_state.appended_frame_ids(
            previous.protocol_frontier_token,
            previous.protocol_append_generation,
            previous.protocol_frontier_count,
        )?;
        if appended_ids.is_empty() {
            return Some(Vec::new());
        }
        let mut suffix = Vec::with_capacity(appended_ids.len());
        let mut next = 0usize;
        for runtime_frame in &self.runtime_snapshot.frames {
            if next == appended_ids.len() {
                break;
            }
            if runtime_frame.id != appended_ids[next] {
                continue;
            }
            if runtime_frame.visibility != FrameVisibility::Active {
                return None;
            }
            let item = runtime_frame.protocol.clone()?;
            suffix.push(crate::projection::protocol_frames::ProtocolFrame {
                runtime_frame_id: Some(runtime_frame.id),
                source_provenance: Some(runtime_frame.provenance.clone()),
                history_index: previous.protocol_frontier_count + next,
                item,
            });
            next += 1;
        }
        (next == appended_ids.len()).then_some(suffix)
    }

    /// Pure active-epoch preview. The returned token is committed only after the
    /// prepared telemetry callback succeeded and immediately before transport.
    pub(super) fn prepare_active_epoch(
        &self,
        protocol: ApiProtocol,
        turn: &AgentTurnContext,
        tools: &[ToolSpec],
    ) -> Result<ActiveEpochPreparation> {
        let Some(previous) = turn.active_epoch.as_ref() else {
            return Ok(ActiveEpochPreparation::ColdRequired(
                ColdRequiredReason::NoActiveEpoch,
            ));
        };
        if previous.turn_id != self.turn.turn_id {
            return Ok(ActiveEpochPreparation::ColdRequired(
                ColdRequiredReason::TurnChanged,
            ));
        }
        if previous.projection_generation != self.request_projection_generation {
            return Ok(ActiveEpochPreparation::ColdRequired(
                ColdRequiredReason::RequestProjectionChanged,
            ));
        }
        if previous.tools != tools {
            return Ok(ActiveEpochPreparation::ColdRequired(
                ColdRequiredReason::ToolDefinitionsChanged,
            ));
        }
        if previous.budget.truncated {
            return Ok(ActiveEpochPreparation::ColdRequired(
                ColdRequiredReason::TruncatedOrReselected,
            ));
        }
        let Some(mut suffix) = self.appended_protocol_frames(previous) else {
            return Ok(ActiveEpochPreparation::ColdRequired(
                ColdRequiredReason::ProtocolFrontierChanged,
            ));
        };
        if suffix.is_empty() {
            return Ok(ActiveEpochPreparation::ColdRequired(
                ColdRequiredReason::UnsupportedAppendShape,
            ));
        }
        crate::agent::request_builder::project_model_images(
            &mut suffix,
            &self.active_model_metadata(),
        );
        if crate::projection::protocol_frames::validate_history_items_complete(
            &crate::projection::protocol_frames::history_items_from_frames(&suffix),
            None,
        )
        .is_err()
        {
            return Ok(ActiveEpochPreparation::ColdRequired(
                ColdRequiredReason::SuffixValidationFailed,
            ));
        }
        let suffix_tokens = suffix
            .iter()
            .map(|frame| {
                crate::agent::request_builder::estimate_history_item_tokens(
                    &frame.to_history_item(),
                )
            })
            .sum::<u64>();
        if previous
            .budget
            .estimated_request_tokens
            .saturating_add(suffix_tokens)
            > previous
                .budget
                .input_budget_tokens
                .saturating_add(previous.budget.estimated_tools_tokens)
        {
            return Ok(ActiveEpochPreparation::ColdRequired(
                ColdRequiredReason::BudgetRequiresColdPlan,
            ));
        }
        match self.preview_warm_active_epoch(protocol, tools, previous, &suffix) {
            Ok(preview) => Ok(ActiveEpochPreparation::Warm(preview)),
            Err(_) => Ok(ActiveEpochPreparation::ColdRequired(
                ColdRequiredReason::UnsupportedAppendShape,
            )),
        }
    }

    pub(super) fn preview_active_epoch(
        &self,
        _protocol: ApiProtocol,
        turn_prelude: &[PromptMessage],
        tools: &[ToolSpec],
    ) -> Result<ActiveEpochPreview> {
        let model = self.active_model_metadata();
        let policy = ProtectedContextPolicy::from_configured_reserve(
            None,
            effective_input_budget_tokens(&model, tools),
        );
        let history = self.active_history_items();
        crate::projection::protocol_frames::validate_history_items_complete(&history, None)?;
        let snapshot = &self.runtime_snapshot;
        let planned = build_request_with_policy(
            RequestBuilderInput {
                model_id: self.model(),
                model,
                prelude: turn_prelude,
                history_prefix: self.history_prefix(),
                snapshot,
                tools,
            },
            Some(policy),
        )?;
        self.active_epoch_preview_from_build(planned, tools, ActiveEpochTransition::Cold)
    }

    fn preview_warm_active_epoch(
        &self,
        _protocol: ApiProtocol,
        tools: &[ToolSpec],
        previous: &ActiveEpoch,
        suffix: &[crate::projection::protocol_frames::ProtocolFrame],
    ) -> Result<ActiveEpochPreview> {
        let suffix_plan = crate::agent::request_builder::prompt_plan::build_prompt_plan_suffix(
            self.model(),
            &self.runtime_snapshot,
            suffix,
            previous.committed_plan.segments.len(),
        );
        let mut plan = previous.committed_plan.clone();
        for segment in &mut plan.segments {
            segment.stability =
                crate::agent::request_builder::prompt_plan::PromptSegmentStability::Stable;
        }
        for contributor in suffix_plan.contributors {
            if let Some(existing) = plan
                .contributors
                .iter_mut()
                .find(|existing| existing.id == contributor.id)
            {
                existing.segment_ids.extend(contributor.segment_ids);
            } else {
                plan.contributors.push(contributor);
            }
        }
        plan.segments.extend(suffix_plan.segments);
        for (order, contributor) in plan.contributors.iter_mut().enumerate() {
            contributor.order = order as u32;
        }
        plan.recompute_cache_metadata();

        let suffix_tokens = suffix
            .iter()
            .map(|frame| {
                crate::agent::request_builder::estimate_history_item_tokens(
                    &frame.to_history_item(),
                )
            })
            .sum::<u64>();
        let mut budget = previous.budget;
        budget.original_history_items = budget.original_history_items.saturating_add(suffix.len());
        budget.retained_history_items = budget.retained_history_items.saturating_add(suffix.len());
        budget.estimated_retained_history_tokens = budget
            .estimated_retained_history_tokens
            .saturating_add(suffix_tokens);
        budget.estimated_protected_tokens = budget
            .estimated_protected_tokens
            .saturating_add(suffix_tokens);
        budget.estimated_unaddressable_protected_tokens = budget
            .estimated_unaddressable_protected_tokens
            .saturating_add(suffix_tokens);
        budget.truncated = false;

        let rebuilt = build_request_from_selected_prompt(SelectedPromptRequestInput {
            prompt_plan: plan,
            budget,
        })?;
        let observation = observe_logical_request(&rebuilt);
        if self.resolved_model_route().is_none() {
            ensure!(
                observation.units.len() >= previous.observation.units.len()
                    && observation.units[..previous.observation.units.len()]
                        == previous.observation.units[..],
                "active epoch committed provider units are not an exact prefix"
            );
            ensure!(
                observation.cohort.request_shape_digest == previous.request_shape_digest,
                "active epoch request shape changed while rebuilding"
            );
        }
        self.active_epoch_preview_from_build(
            rebuilt,
            tools,
            ActiveEpochTransition::Append {
                added: suffix.len(),
            },
        )
    }

    fn active_epoch_preview_from_build(
        &self,
        build: crate::agent::request_builder::BuildResult,
        tools: &[ToolSpec],
        _transition: ActiveEpochTransition,
    ) -> Result<ActiveEpochPreview> {
        let observation = observe_logical_request(&build);
        let committed_plan = build.prompt_plan.clone();
        let budget = build.budget;
        Ok(ActiveEpochPreview {
            build,
            epoch: ActiveEpoch {
                turn_id: self.turn.turn_id,
                request_shape_digest: observation.cohort.request_shape_digest.clone(),
                committed_plan,
                tools: tools.to_vec(),
                protocol_frontier_count: self.protocol_append_state.frame_count(),
                protocol_frontier_token: self.protocol_append_state.frontier_token(),
                protocol_append_generation: self.protocol_append_state.generation(),
                observation,
                projection_generation: self.request_projection_generation,
                budget,
            },
            transition: _transition,
        })
    }
}
