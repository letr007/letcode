use super::value::{positive_u64, positive_usize, required_non_empty};
use super::{ModelRoute, ProviderConfig};
use crate::model::{ModelProviderSettings, ModelReasoningEffort, ProviderReviewerBackend};
use anyhow::{Context, Result, anyhow, bail};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReviewerBackend {
    #[default]
    Chat,
    Jev,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubagentMode {
    #[default]
    Expert,
    Swarm,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubagentsConfig {
    pub mode: SubagentMode,
    pub max_depth: usize,
    #[serde(alias = "max_descendants")]
    pub max_concurrent: usize,
    pub max_pending_messages: usize,
    pub max_message_bytes: usize,
    pub run_timeout_secs: Option<u64>,
}

impl SubagentsConfig {
    pub(crate) fn validate(&self) -> Result<()> {
        positive_usize("subagents.max_depth", self.max_depth)?;
        positive_usize("subagents.max_concurrent", self.max_concurrent)?;
        positive_usize("subagents.max_pending_messages", self.max_pending_messages)?;
        positive_usize("subagents.max_message_bytes", self.max_message_bytes)?;
        if let Some(timeout_secs) = self.run_timeout_secs {
            positive_u64("subagents.run_timeout_secs", timeout_secs)?;
            if std::time::Instant::now()
                .checked_add(std::time::Duration::from_secs(timeout_secs))
                .is_none()
            {
                bail!("subagents.run_timeout_secs exceeds the supported deadline range");
            }
        }
        Ok(())
    }
}

impl Default for SubagentsConfig {
    fn default() -> Self {
        Self {
            mode: SubagentMode::default(),
            max_depth: 3,
            max_concurrent: 16,
            max_pending_messages: 16,
            max_message_bytes: 16384,
            run_timeout_secs: None,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct AgentsConfig {
    pub explorer: AgentConfig,
    pub fixer: AgentConfig,
    pub oracle: AgentConfig,
    pub designer: AgentConfig,
    pub librarian: AgentConfig,
    pub general: AgentConfig,
    pub reviewer: AgentConfig,
    pub historian: AgentConfig,
}

pub(crate) fn supported_agent_names() -> impl Iterator<Item = &'static str> {
    [
        "explorer",
        "fixer",
        "oracle",
        "designer",
        "librarian",
        "general",
        "reviewer",
        "historian",
    ]
    .into_iter()
}

impl AgentsConfig {
    pub fn route_for(&self, agent_name: &str) -> Option<&ModelRoute> {
        self.config_for(agent_name)
            .and_then(|config| config.route.as_ref())
    }

    pub fn follow_main_for(&self, agent_name: &str) -> bool {
        self.config_for(agent_name)
            .is_some_and(|config| config.follow_main)
    }

    pub fn following_main(&self) -> std::collections::HashSet<String> {
        supported_agent_names()
            .filter(|name| self.follow_main_for(name))
            .map(str::to_owned)
            .collect()
    }

    pub fn allowed_models_for(&self, agent_name: &str) -> Option<&[ModelRoute]> {
        self.config_for(agent_name)
            .map(|config| config.allowed_models.as_slice())
    }

    pub fn reasoning_effort_for(&self, agent_name: &str) -> Option<ModelReasoningEffort> {
        self.config_for(agent_name)
            .and_then(|config| config.reasoning_effort.clone())
    }

    fn config_for(&self, agent_name: &str) -> Option<&AgentConfig> {
        match agent_name {
            "explorer" => Some(&self.explorer),
            "fixer" => Some(&self.fixer),
            "oracle" => Some(&self.oracle),
            "designer" => Some(&self.designer),
            "librarian" => Some(&self.librarian),
            "general" => Some(&self.general),
            "reviewer" => Some(&self.reviewer),
            "historian" => Some(&self.historian),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct AgentConfig {
    pub route: Option<ModelRoute>,
    pub allowed_models: Vec<ModelRoute>,
    pub reasoning_effort: Option<ModelReasoningEffort>,
    pub follow_main: bool,
    pub fallback_to_main: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawSubagentsConfig {
    mode: Option<SubagentMode>,
    max_depth: Option<usize>,
    #[serde(alias = "max_descendants")]
    max_concurrent: Option<usize>,
    max_pending_messages: Option<usize>,
    max_message_bytes: Option<usize>,
    run_timeout_secs: Option<u64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawAgentsConfig {
    explorer: Option<RawAgentConfig>,
    fixer: Option<RawAgentConfig>,
    oracle: Option<RawAgentConfig>,
    designer: Option<RawAgentConfig>,
    librarian: Option<RawAgentConfig>,
    general: Option<RawAgentConfig>,
    reviewer: Option<RawAgentConfig>,
    historian: Option<RawAgentConfig>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAgentConfig {
    provider: Option<String>,
    model: Option<String>,
    #[serde(default)]
    allowed_models: Vec<String>,
    reasoning_effort: Option<String>,
    backend: Option<ReviewerBackend>,
    #[serde(default)]
    follow_main: bool,
    fallback_to_main: Option<bool>,
}

pub(super) fn apply_reviewer_backend(
    agents: Option<&RawAgentsConfig>,
    providers: &mut IndexMap<String, ModelProviderSettings>,
) -> Result<()> {
    let Some(reviewer) = agents.and_then(|agents| agents.reviewer.as_ref()) else {
        return Ok(());
    };
    let Some(backend) = reviewer.backend else {
        return Ok(());
    };
    let provider = reviewer.provider.clone().or_else(|| {
        reviewer.allowed_models.first().and_then(|route| {
            route
                .split_once('/')
                .map(|(provider, _)| provider.to_string())
        })
    });
    let Some(provider) = provider else {
        if backend == ReviewerBackend::Jev {
            bail!(
                "agents.reviewer.backend = \"jev\" requires agents.reviewer.provider or allowed_models"
            );
        }
        return Ok(());
    };
    let provider = providers
        .get_mut(&provider)
        .ok_or_else(|| anyhow!("agents.reviewer references unknown provider '{provider}'"))?;
    provider.reviewer = (backend == ReviewerBackend::Jev).then_some(ProviderReviewerBackend::Jev);
    Ok(())
}

pub(super) fn build_subagents_config(raw: RawSubagentsConfig) -> Result<SubagentsConfig> {
    let defaults = SubagentsConfig::default();
    let config = SubagentsConfig {
        mode: raw.mode.unwrap_or(defaults.mode),
        max_depth: raw.max_depth.unwrap_or(defaults.max_depth),
        max_concurrent: raw.max_concurrent.unwrap_or(defaults.max_concurrent),
        max_pending_messages: raw
            .max_pending_messages
            .unwrap_or(defaults.max_pending_messages),
        max_message_bytes: raw.max_message_bytes.unwrap_or(defaults.max_message_bytes),
        run_timeout_secs: raw.run_timeout_secs,
    };
    config.validate()?;
    Ok(config)
}

pub(super) fn build_agents_config(
    raw: RawAgentsConfig,
    providers: &IndexMap<String, ProviderConfig>,
) -> Result<AgentsConfig> {
    Ok(AgentsConfig {
        explorer: build_agent_config(raw.explorer, "explorer", providers)?,
        fixer: build_agent_config(raw.fixer, "fixer", providers)?,
        oracle: build_agent_config(raw.oracle, "oracle", providers)?,
        designer: build_agent_config(raw.designer, "designer", providers)?,
        librarian: build_agent_config(raw.librarian, "librarian", providers)?,
        general: build_agent_config(raw.general, "general", providers)?,
        reviewer: build_agent_config(raw.reviewer, "reviewer", providers)?,
        historian: build_agent_config(raw.historian, "historian", providers)?,
    })
}

fn build_agent_config(
    raw: Option<RawAgentConfig>,
    agent_name: &str,
    providers: &IndexMap<String, ProviderConfig>,
) -> Result<AgentConfig> {
    let Some(raw) = raw else {
        return Ok(AgentConfig::default());
    };
    if agent_name != "historian" && raw.fallback_to_main.is_some() {
        bail!("agents.{agent_name}.fallback_to_main is only supported for agents.historian");
    }
    let backend = raw.backend;
    if agent_name != "reviewer" && backend.is_some() {
        bail!("agents.{agent_name}.backend is only supported for agents.reviewer");
    }

    let allowed_models = raw
        .allowed_models
        .into_iter()
        .enumerate()
        .map(|(index, value)| {
            ModelRoute::parse(&required_non_empty(
                &format!("agents.{agent_name}.allowed_models[{index}]"),
                value,
            )?)
            .with_context(|| {
                format!(
                    "agents.{agent_name}.allowed_models[{index}] must be a provider/model route"
                )
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let mut seen_allowed = std::collections::HashSet::new();
    for route in &allowed_models {
        let provider = providers.get(&route.provider).ok_or_else(|| {
            anyhow!(
                "agents.{agent_name}.allowed_models references unknown provider '{}'",
                route.provider
            )
        })?;
        if !provider.has_model(&route.model) {
            bail!(
                "agents.{agent_name}.allowed_models model '{}' is not defined under [providers.{}.models]",
                route.model,
                route.provider
            );
        }
        if !seen_allowed.insert(route.clone()) {
            bail!(
                "agents.{agent_name}.allowed_models contains duplicate route '{}'",
                route.display_name()
            );
        }
    }

    let provider_name = raw
        .provider
        .map(|value| required_non_empty(&format!("agents.{agent_name}.provider"), value))
        .transpose()?;
    let model = raw
        .model
        .map(|value| required_non_empty(&format!("agents.{agent_name}.model"), value))
        .transpose()?;

    let route = match (provider_name, model) {
        (None, None) => None,
        (Some(provider), Some(model)) => Some(ModelRoute::new(provider, model)),
        (None, Some(_)) => bail!("agents.{agent_name}.model requires agents.{agent_name}.provider"),
        (Some(_), None) => bail!("agents.{agent_name}.provider requires agents.{agent_name}.model"),
    };

    if let Some(route) = &route {
        let provider = providers.get(&route.provider).ok_or_else(|| {
            anyhow!(
                "agents.{agent_name}.provider '{}' is not defined under [providers]",
                route.provider
            )
        })?;
        if !provider.has_model(&route.model) {
            bail!(
                "agents.{agent_name}.model '{}' is not defined under [providers.{}.models]",
                route.model,
                route.provider
            );
        }
    }

    let reasoning_effort = raw
        .reasoning_effort
        .map(|value| {
            required_non_empty(&format!("agents.{agent_name}.reasoning_effort"), value)
                .map(ModelReasoningEffort::from)
        })
        .transpose()?;

    Ok(AgentConfig {
        route,
        allowed_models,
        reasoning_effort,
        follow_main: raw.follow_main,
        fallback_to_main: raw.fallback_to_main.unwrap_or_default(),
    })
}

#[cfg(test)]
#[path = "../../tests/internal/configuration/agents/agents_tests.rs"]
mod historian_config_tests;
