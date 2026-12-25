use super::{
    ActiveEpoch, ActiveEpochPreparation, ActiveEpochPreview, ActiveEpochTransition, Agent,
    ApiProtocol, HistoryItem, PromptMessage, UserMessageContent,
};
use crate::agent::request_builder::{LogicalRequestObservation, ToolSpec};
use anyhow::{Result, ensure};

#[cfg_attr(test, derive(Default))]
pub(crate) struct AgentTurnContext {
    pub(super) prelude: Vec<PromptMessage>,
    pub(super) protected_start_index: usize,
    pub(super) active_epoch: Option<ActiveEpoch>,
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
        })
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
