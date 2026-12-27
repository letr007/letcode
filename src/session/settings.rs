use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, anyhow};

use crate::agent::Agent;
use crate::agent::request_builder::ModelReasoningEffort;
#[cfg(test)]
use crate::configuration::ModelRoute;
use crate::session::permission::PermissionMode;
use crate::session::{NoticeEvent, TranscriptRecorder};

#[derive(Debug, Default)]
pub(crate) struct SessionInitialSettings {
    pub model_id: Option<String>,
    pub reasoning_effort: Option<ModelReasoningEffort>,
    pub permission_mode: Option<PermissionMode>,
    pub fast_mode: Option<Option<crate::model::service_tier::FastModeTier>>,
    pub fake_client: Option<Option<crate::model::fake::FakeClient>>,
}

#[derive(Debug)]
pub(crate) struct InvalidInitialSetting(pub &'static str);

impl std::fmt::Display for InvalidInitialSetting {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "invalid {}", self.0)
    }
}

impl SessionInitialSettings {
    pub(crate) fn apply(self, agent: &mut Agent) -> Result<()> {
        if let Some(effort) = self.reasoning_effort
            && agent.reasoning_effort().as_ref() != Some(&effort)
        {
            agent
                .set_reasoning_effort(effort)
                .context(InvalidInitialSetting("reasoning_effort"))?;
        }
        if let Some(mode) = self.permission_mode {
            agent.set_permission_mode(mode);
        }
        if let Some(tier) = self.fast_mode
            && !agent.set_fast_mode_tier(tier)
        {
            return Err(anyhow!(
                "unavailable for model '{}'",
                agent.route_display_name()
            ))
            .context(InvalidInitialSetting("fast_mode"));
        }
        if let Some(client) = self.fake_client {
            agent.set_fake_client(client);
        }
        Ok(())
    }
}

/// Apply a permission mode and record provenance when it changes.
pub fn apply_permission_mode(
    agent: &mut Agent,
    transcript: &Arc<Mutex<TranscriptRecorder>>,
    mode: PermissionMode,
) -> Result<()> {
    let previous = agent.permission_mode();
    if previous != mode {
        transcript
            .lock()
            .map_err(|_| anyhow!("transcript recorder poisoned"))?
            .record_permission_mode_changed(previous.to_string(), mode.to_string())?;
        agent.set_permission_mode(mode);
    }
    Ok(())
}

pub(crate) fn apply_model_route(
    agent: &mut Agent,
    transcript: &Arc<Mutex<TranscriptRecorder>>,
    prepared_route: crate::agent::PreparedPrimaryRoute,
) -> Result<Vec<NoticeEvent>> {
    let previous = agent.route_display_name();
    let next = prepared_route.route().display_name();
    let mut recorder = transcript
        .lock()
        .map_err(|_| anyhow!("transcript recorder poisoned"))?;
    if previous != next {
        recorder.record_model_changed(previous, next)?;
    }
    agent.apply_prepared_route(prepared_route);
    Ok(super::restore::apply_route_settings(
        agent,
        recorder.records(),
    ))
}

#[cfg(test)]
pub(crate) fn persist_and_apply_model_route_with(
    agent: &mut Agent,
    transcript: &Arc<Mutex<TranscriptRecorder>>,
    route: ModelRoute,
    prepared_route: crate::agent::PreparedPrimaryRoute,
    mut persist: impl FnMut(&ModelRoute) -> Result<()>,
) -> Result<Vec<NoticeEvent>> {
    let previous = agent
        .primary_route()
        .cloned()
        .ok_or_else(|| anyhow!("current primary route is unavailable"))?;
    persist(&route)?;
    let changed = previous != route;
    let applied = apply_model_route(agent, transcript, prepared_route);
    if changed && applied.is_err() {
        persist(&previous)?;
    }
    applied
}

/// Apply reasoning effort and record the session-local selection.
pub fn apply_reasoning_effort(
    agent: &mut Agent,
    transcript: &Arc<Mutex<TranscriptRecorder>>,
    effort: ModelReasoningEffort,
) -> Result<()> {
    agent.validate_reasoning_effort(&effort)?;
    let model_id = agent.route_display_name();
    let mut recorder = transcript
        .lock()
        .map_err(|_| anyhow!("transcript recorder poisoned"))?;
    if crate::projection::restore_latest_reasoning_effort(recorder.records(), &model_id).as_ref()
        != Some(&effort)
    {
        recorder.record_reasoning_effort_changed(model_id, effort.clone())?;
    }
    agent.install_reasoning_effort(effort);
    Ok(())
}

#[cfg(test)]
#[path = "../../tests/internal/session/settings/settings_integration_tests.rs"]
mod integration_tests;
