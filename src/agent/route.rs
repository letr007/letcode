use crate::agent::catalog::{AgentFactory, AgentTemplate};
use crate::agent::events::{PromptCompositionEntry, TokenUsageEstimate};
use crate::agent::request_builder::{ModelReasoningEffort, ModelRequestMetadata};
use crate::agent::runtime::Agent;
use crate::configuration::{ApiProtocol, ModelRoute, ProviderConfig, RetryConfig};
use crate::model::{ResolvedModelRoute, ResolvedRuntimeCatalog};
use crate::projection::runtime_context::RuntimeSnapshot;
use anyhow::{Result, anyhow, bail};
use indexmap::IndexMap;
use std::collections::HashMap;
use std::sync::Arc;

pub trait PrimaryRouteFactory: Send + Sync {
    fn prepare_route(&self, route: ModelRoute) -> Result<PreparedPrimaryRoute>;
}

/// Provider-catalog factory used at startup and after configuration reload.
///
/// Prepared routes expose the full provider model catalog so subsequent
/// in-session switches do not need a reload to learn sibling model metadata.
pub struct ConfiguredPrimaryRouteFactory {
    providers: IndexMap<String, ProviderConfig>,
    global_retry: RetryConfig,
    runtime_catalog: Option<ResolvedRuntimeCatalog>,
}

impl ConfiguredPrimaryRouteFactory {
    #[cfg(test)]
    pub fn new(providers: IndexMap<String, ProviderConfig>, global_retry: RetryConfig) -> Self {
        Self {
            providers,
            global_retry,
            runtime_catalog: None,
        }
    }

    pub fn new_with_runtime_catalog(
        providers: IndexMap<String, ProviderConfig>,
        global_retry: RetryConfig,
        runtime_catalog: ResolvedRuntimeCatalog,
    ) -> Self {
        Self {
            providers,
            global_retry,
            runtime_catalog: Some(runtime_catalog),
        }
    }
}

impl PrimaryRouteFactory for ConfiguredPrimaryRouteFactory {
    fn prepare_route(&self, route: ModelRoute) -> Result<PreparedPrimaryRoute> {
        let provider = self.providers.get(&route.provider).ok_or_else(|| {
            anyhow!(
                "provider '{}' is not defined under [providers]",
                route.provider
            )
        })?;
        if !provider.has_model(&route.model) {
            bail!(
                "model '{}' is not defined under [providers.{}.models]",
                route.model,
                route.provider
            );
        }
        let runtime_route = self
            .runtime_catalog
            .as_ref()
            .and_then(|catalog| catalog.route(&route.provider, &route.model))
            .cloned()
            .map(Arc::new);
        let prepared = PreparedPrimaryRoute::new_with_runtime_route(
            route.clone(),
            provider.protocol,
            provider
                .models
                .iter()
                .map(|(id, model)| (id.clone(), model.protocol))
                .collect(),
            provider
                .models
                .iter()
                .map(|(id, model)| {
                    (
                        id.clone(),
                        crate::agent::request_builder::ModelRequestMetadata::from(model),
                    )
                })
                .collect(),
            provider
                .retry
                .clone()
                .unwrap_or_else(|| self.global_retry.clone()),
            runtime_route,
        );
        Ok(match self.runtime_catalog.clone() {
            Some(catalog) => prepared.with_runtime_catalog(catalog),
            None => prepared,
        })
    }
}

pub struct PreparedPrimaryRoute {
    route: ModelRoute,
    default_protocol: ApiProtocol,
    model_protocols: HashMap<String, ApiProtocol>,
    model_catalog: HashMap<String, ModelRequestMetadata>,
    retry_config: RetryConfig,
    pub(super) runtime_route: Option<Arc<ResolvedModelRoute>>,
    pub(super) runtime_catalog: Option<ResolvedRuntimeCatalog>,
}

pub(crate) struct PreparedPrimaryRouteInstall {
    route: PreparedPrimaryRoute,
}

impl PreparedPrimaryRoute {
    pub(crate) fn reasoning_effort_for(&self, agent: &Agent) -> Option<ModelReasoningEffort> {
        agent
            .session_reasoning_efforts
            .get(&self.route.display_name())
            .cloned()
            .or_else(|| {
                self.model_catalog
                    .get(&self.route.model)?
                    .reasoning_effort
                    .clone()
            })
    }

    pub(crate) fn resolved_route(&self) -> Option<&ResolvedModelRoute> {
        self.runtime_route.as_deref()
    }

    #[cfg(test)]
    pub fn new(
        route: ModelRoute,
        default_protocol: ApiProtocol,
        model_protocols: HashMap<String, ApiProtocol>,
        model_catalog: HashMap<String, ModelRequestMetadata>,
        retry_config: RetryConfig,
    ) -> Self {
        Self {
            route,
            default_protocol,
            model_protocols,
            model_catalog,
            retry_config,
            runtime_route: None,
            runtime_catalog: None,
        }
    }

    pub fn new_with_runtime_route(
        route: ModelRoute,
        default_protocol: ApiProtocol,
        model_protocols: HashMap<String, ApiProtocol>,
        model_catalog: HashMap<String, ModelRequestMetadata>,
        retry_config: RetryConfig,
        runtime_route: Option<Arc<ResolvedModelRoute>>,
    ) -> Self {
        Self {
            route,
            default_protocol,
            model_protocols,
            model_catalog,
            retry_config,
            runtime_route,
            runtime_catalog: None,
        }
    }

    pub fn with_runtime_catalog(mut self, runtime_catalog: ResolvedRuntimeCatalog) -> Self {
        self.runtime_catalog = Some(runtime_catalog);
        self
    }

    pub(crate) fn with_resolved_authority_from(
        mut self,
        agent: &Agent,
        route: &ModelRoute,
    ) -> Result<Self> {
        let runtime_route = agent.resolved_model_route_for(route).ok_or_else(|| {
            anyhow!(
                "resolved runtime route is unavailable: {}",
                route.display_name()
            )
        })?;
        self.runtime_route = Some(runtime_route);
        self.runtime_catalog = agent.resolved_runtime_catalog().cloned();
        Ok(self)
    }

    pub(crate) fn candidate_session_usage_with_composition(
        &self,
        agent: &Agent,
        runtime_snapshot: &RuntimeSnapshot,
        memory_snapshot: Option<&crate::guidance::memory::MemorySnapshot>,
    ) -> Result<(TokenUsageEstimate, Vec<PromptCompositionEntry>)> {
        agent.candidate_session_usage_with_route(
            &self.route.model,
            &self.model_catalog,
            self.runtime_route.as_deref(),
            runtime_snapshot,
            memory_snapshot,
        )
    }

    pub(crate) fn into_install(self) -> PreparedPrimaryRouteInstall {
        PreparedPrimaryRouteInstall { route: self }
    }
}

impl PreparedPrimaryRouteInstall {
    pub(crate) fn apply(self, agent: &mut Agent) {
        let PreparedPrimaryRoute {
            route,
            default_protocol,
            model_protocols,
            model_catalog,
            retry_config,
            runtime_route,
            runtime_catalog,
        } = self.route;
        agent.apply_route_with_runtime_route(
            route,
            default_protocol,
            model_protocols,
            model_catalog,
            retry_config,
            runtime_route,
            runtime_catalog,
        );
    }
}

impl AgentFactory {
    pub fn create_prepared_routed_child_with_max_tool_calls(
        parent: &Agent,
        template: &AgentTemplate,
        prepared: PreparedPrimaryRoute,
        max_tool_calls_override: Option<usize>,
    ) -> Agent {
        let PreparedPrimaryRoute {
            route,
            default_protocol,
            model_protocols,
            model_catalog,
            retry_config,
            runtime_route,
            runtime_catalog,
        } = prepared;
        Self::create_routed_child_with_runtime_route(
            parent,
            template,
            route,
            default_protocol,
            model_protocols,
            model_catalog,
            retry_config,
            runtime_route,
            runtime_catalog,
            max_tool_calls_override,
        )
    }

    fn create_routed_child_with_runtime_route(
        parent: &Agent,
        template: &AgentTemplate,
        route: ModelRoute,
        default_protocol: ApiProtocol,
        model_protocols: HashMap<String, ApiProtocol>,
        model_catalog: HashMap<String, ModelRequestMetadata>,
        retry_config: RetryConfig,
        runtime_route: Option<Arc<ResolvedModelRoute>>,
        runtime_catalog: Option<ResolvedRuntimeCatalog>,
        max_tool_calls_override: Option<usize>,
    ) -> Agent {
        let mut child = Self::create_child_with_parts(
            parent,
            template,
            route.model.clone(),
            default_protocol,
            model_protocols,
            model_catalog,
            retry_config,
            runtime_route,
            runtime_catalog,
            max_tool_calls_override,
        );
        child.set_primary_route(route);
        child
    }
}
