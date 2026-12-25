use super::{
    AgentsConfig, FakeConfig, GlobalConfig, McpServerConfig, MemoryConfig, ModelRoute,
    PermissionsConfig, ProviderConfig, ServerConfig, SubagentsConfig, ToolsConfig, document,
    persistence,
};
use crate::model::ModelReasoningEffort;
use anyhow::{Result, anyhow, bail};
use indexmap::IndexMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct AppConfig {
    pub(super) revision: String,
    pub config_path: PathBuf,
    pub config_dir: PathBuf,
    pub active_provider: String,
    pub global: GlobalConfig,
    pub agents: AgentsConfig,
    pub subagents: SubagentsConfig,
    pub permissions: PermissionsConfig,
    pub tools: ToolsConfig,
    pub mcp: IndexMap<String, McpServerConfig>,
    pub providers: IndexMap<String, ProviderConfig>,
    pub runtime_catalog: crate::model::ResolvedRuntimeCatalog,
    pub fake: FakeConfig,
    pub server: ServerConfig,
    pub memory: MemoryConfig,
}

impl AppConfig {
    pub fn load() -> Result<Self> {
        Self::load_from_path(document::default_config_path()?)
    }

    pub fn load_from_path(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        Self::load_from_str_at_path(path, &persistence::read_config_text(path)?)
    }

    pub(crate) fn load_from_str_at_path(config_path: &Path, config_text: &str) -> Result<Self> {
        document::parse(config_path, config_text)
    }

    pub fn active_provider(&self) -> (&str, &ProviderConfig) {
        let provider = self
            .providers
            .get(&self.active_provider)
            .expect("active provider should be validated at load time");
        (&self.active_provider, provider)
    }

    pub fn active_route(&self) -> ModelRoute {
        let (_, provider) = self.active_provider();
        ModelRoute::new(self.active_provider.clone(), provider.default_model.clone())
    }

    pub fn provider_for_route(&self, route: &ModelRoute) -> Result<&ProviderConfig> {
        self.providers.get(&route.provider).ok_or_else(|| {
            anyhow!(
                "provider '{}' is not defined under [providers]",
                route.provider
            )
        })
    }

    pub fn resolve_route(&self, route: &ModelRoute) -> Result<&ProviderConfig> {
        let provider = self.provider_for_route(route)?;
        if !provider.has_model(&route.model) {
            bail!(
                "model '{}' is not defined under [providers.{}.models]",
                route.model,
                route.provider
            );
        }
        Ok(provider)
    }

    pub fn model_route_for(&self, agent_name: &str) -> Option<&ModelRoute> {
        self.agents.route_for(agent_name)
    }

    pub fn expert_route_for(&self, agent_name: &str) -> Option<ModelRoute> {
        if !crate::agent::delegation::supported_agent_names().any(|name| name == agent_name) {
            return None;
        }
        self.agents
            .allowed_models_for(agent_name)
            .and_then(|models| models.first().cloned())
            .or_else(|| self.model_route_for(agent_name).cloned())
            .or_else(|| Some(self.active_route()))
    }

    pub fn expert_reasoning_efforts(&self) -> IndexMap<String, ModelReasoningEffort> {
        crate::agent::delegation::supported_agent_names()
            .filter_map(|agent_name| {
                self.agents
                    .reasoning_effort_for(agent_name)
                    .map(|effort| (agent_name.to_string(), effort))
            })
            .collect()
    }
}
