use anyhow::{Context, Result, anyhow, bail};
use std::collections::HashMap;

use crate::agent::{Agent, AgentFactory, AgentTemplate, PrimaryRouteFactory, SubagentChildFactory};
use crate::configuration::{ModelRoute, ProviderConfig, RetryConfig};
use crate::model::ResolvedRuntimeCatalog;

#[derive(Clone)]
pub struct ExpertRouteFactory {
    policies: HashMap<String, ExpertRoutePolicy>,
    providers: indexmap::IndexMap<String, ProviderConfig>,
    global_retry: RetryConfig,
    runtime_catalog: Option<ResolvedRuntimeCatalog>,
}

#[derive(Clone)]
struct ExpertRoutePolicy {
    follow_main: bool,
    default_route: Option<ModelRoute>,
    allowed_models: Vec<ModelRoute>,
    reasoning_effort: Option<crate::agent::request_builder::ModelReasoningEffort>,
}

impl ExpertRoutePolicy {
    fn effective_default_route(&self) -> Option<&ModelRoute> {
        self.allowed_models.first().or(self.default_route.as_ref())
    }
}

impl ExpertRouteFactory {
    fn prepare_route(&self, route: ModelRoute) -> Result<crate::agent::PreparedPrimaryRoute> {
        self.prepare_route_with_runtime_route(route, None)
    }

    fn prepare_route_with_runtime_route(
        &self,
        route: ModelRoute,
        inherited_runtime_route: Option<std::sync::Arc<crate::model::ResolvedModelRoute>>,
    ) -> Result<crate::agent::PreparedPrimaryRoute> {
        let provider = self.providers.get(&route.provider).ok_or_else(|| {
            anyhow!(
                "child route provider '{}' is not configured",
                route.provider
            )
        })?;
        if !provider.has_model(&route.model) {
            bail!(
                "child route provider '{}' model '{}' is not configured",
                route.provider,
                route.model
            );
        }
        let runtime_route = inherited_runtime_route.or_else(|| {
            self.runtime_catalog
                .as_ref()
                .and_then(|catalog| catalog.route(&route.provider, &route.model))
                .cloned()
                .map(std::sync::Arc::new)
        });
        let prepared = crate::agent::PreparedPrimaryRoute::new_with_runtime_route(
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

    #[cfg(test)]
    pub fn new(
        routes: impl IntoIterator<Item = (String, ModelRoute)>,
        providers: &indexmap::IndexMap<String, ProviderConfig>,
        global_retry: &RetryConfig,
    ) -> Result<Self> {
        Self::new_with_policies(
            routes
                .into_iter()
                .map(|(name, route)| (name, Some(route), Vec::new(), None)),
            providers,
            global_retry,
        )
    }

    /// `[agents.<expert>]` in full: the routes an expert may use and the
    /// settings that follow from the configuration.
    pub fn new_with_policies(
        policies: impl IntoIterator<
            Item = (
                String,
                Option<ModelRoute>,
                Vec<ModelRoute>,
                Option<crate::agent::request_builder::ModelReasoningEffort>,
            ),
        >,
        providers: &indexmap::IndexMap<String, ProviderConfig>,
        global_retry: &RetryConfig,
    ) -> Result<Self> {
        let mut prepared = HashMap::new();
        for (agent_name, default_route, allowed_models, reasoning_effort) in policies {
            if let Some(route) = &default_route {
                Self::validate_configured_route(providers, &agent_name, "default", route)?;
            }
            for route in &allowed_models {
                Self::validate_configured_route(providers, &agent_name, "allowed", route)?;
            }
            prepared.insert(
                agent_name,
                ExpertRoutePolicy {
                    follow_main: false,
                    default_route,
                    allowed_models,
                    reasoning_effort,
                },
            );
        }
        Ok(Self {
            policies: prepared,
            providers: providers.clone(),
            global_retry: global_retry.clone(),
            runtime_catalog: None,
        })
    }

    pub fn with_follow_main(mut self, names: &std::collections::HashSet<String>) -> Self {
        for name in names {
            if let Some(policy) = self.policies.get_mut(name) {
                policy.follow_main = true;
                policy.allowed_models.clear();
            }
        }
        self
    }

    pub fn with_runtime_catalog(mut self, runtime_catalog: ResolvedRuntimeCatalog) -> Self {
        self.runtime_catalog = Some(runtime_catalog);
        self
    }

    fn validate_configured_route(
        providers: &indexmap::IndexMap<String, ProviderConfig>,
        agent_name: &str,
        kind: &str,
        route: &ModelRoute,
    ) -> Result<()> {
        let provider = providers.get(&route.provider).ok_or_else(|| {
            anyhow!(
                "expert {kind} route for '{agent_name}' references unknown provider '{}'",
                route.provider
            )
        })?;
        if !provider.has_model(&route.model) {
            bail!(
                "expert {kind} route for '{agent_name}' references unknown model '{}' under provider '{}'",
                route.model,
                route.provider
            );
        }
        Ok(())
    }
}

impl PrimaryRouteFactory for ExpertRouteFactory {
    fn prepare_route(&self, route: ModelRoute) -> Result<crate::agent::PreparedPrimaryRoute> {
        self.prepare_route(route)
    }
}

impl SubagentChildFactory for ExpertRouteFactory {
    fn allowed_models(&self, agent_name: &str) -> &[ModelRoute] {
        self.policies
            .get(agent_name)
            .map(|policy| policy.allowed_models.as_slice())
            .unwrap_or_default()
    }

    fn resolve_route(
        &self,
        parent: &Agent,
        template: &AgentTemplate,
        requested_route: Option<&ModelRoute>,
        takeover: bool,
    ) -> Result<ModelRoute> {
        let policy = self
            .policies
            .get(&template.name)
            .ok_or_else(|| anyhow!("no route policy configured for expert '{}'", template.name))?;
        if let Some(route) = requested_route {
            if takeover {
                parent.prepare_primary_route(route.clone()).map_err(|error| {
                    anyhow!(
                        "expert '{}' cannot resume: recorded route '{}' is unavailable ({error}); start a new subagent session",
                        template.name,
                        route.display_name()
                    )
                })?;
                return Ok(route.clone());
            }
            let allowed = policy.allowed_models.iter().any(|allowed| allowed == route);
            if !allowed {
                bail!(
                    "requested model route '{}' is not allowed for expert '{}'",
                    route.display_name(),
                    template.name
                );
            }
            parent.prepare_primary_route(route.clone())?;
            return Ok(route.clone());
        }
        if takeover {
            bail!("takeover requires a recorded provider/model route");
        }
        if policy.follow_main {
            return parent.main_route().ok_or_else(|| {
                anyhow!(
                    "main model route is unavailable for expert '{}'",
                    template.name
                )
            });
        }
        policy
            .effective_default_route()
            .cloned()
            .or_else(|| parent.primary_route().cloned())
            .ok_or_else(|| {
                anyhow!(
                    "parent model route is unavailable for expert '{}'",
                    template.name
                )
            })
    }

    fn create_child(
        &self,
        parent: &Agent,
        template: &AgentTemplate,
        route: &ModelRoute,
        max_tool_calls_override: Option<usize>,
    ) -> Result<Agent> {
        let prepared = parent.prepare_primary_route(route.clone())?;
        let mut child = AgentFactory::create_prepared_routed_child_with_max_tool_calls(
            parent,
            template,
            prepared,
            max_tool_calls_override,
        );
        if let Some(effort) = self
            .policies
            .get(&template.name)
            .and_then(|policy| policy.reasoning_effort.clone())
        {
            child.set_reasoning_effort(effort).with_context(|| {
                format!(
                    "agents.{}.reasoning_effort cannot be applied",
                    template.name
                )
            })?;
        }
        Ok(child)
    }
}
