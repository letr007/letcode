//! Session engine configuration reload support.

use super::*;
use crate::agent::PrimaryRouteFactory;
use std::collections::HashMap;

pub(crate) fn reload_has_runtime_delta(
    runtime_fingerprint_unchanged: bool,
    maps_unchanged: bool,
    settings_unchanged: bool,
    current_route_runtime_unchanged: bool,
    catalog_unchanged: bool,
    new_session_default_unchanged: bool,
) -> bool {
    !(runtime_fingerprint_unchanged
        && maps_unchanged
        && settings_unchanged
        && current_route_runtime_unchanged
        && catalog_unchanged
        && new_session_default_unchanged)
}

pub(crate) fn model_catalog_updated_event(config: &AppConfig) -> ModelCatalogUpdatedEvent {
    ModelCatalogUpdatedEvent {
        models: config
            .providers
            .iter()
            .flat_map(|(provider_name, provider)| {
                provider.models.iter().map(move |(model_id, model)| {
                    let metadata = crate::agent::request_builder::ModelRequestMetadata::from(model);
                    ModelCatalogEntry {
                        id: ModelRoute::new(provider_name, model_id).display_name(),
                        label: provider.model_label(model_id),
                        provider: provider_name.clone(),
                        context_window_tokens: model.context_window,
                        supports_input_images: model.supports_input_images,
                        supports_input_pdf: model.supports_input_pdf,
                        reasoning: ModelCatalogReasoning {
                            effort: metadata
                                .reasoning_effort
                                .as_ref()
                                .map(|effort| effort.as_str().to_string()),
                            efforts: metadata
                                .selectable_reasoning_efforts()
                                .into_iter()
                                .map(|effort| effort.as_str().to_string())
                                .collect(),
                        },
                    }
                })
            })
            .collect(),
    }
}

pub(crate) fn apply_config_reload(
    agent: &mut Agent,
    engine_config: &mut SessionEngineConfig,
    config: &AppConfig,
    route_api_key_configured: &mut indexmap::IndexMap<String, bool>,
    provider_api_key_hints: &mut indexmap::IndexMap<String, String>,
    event_tx: &SessionTransportEventSender,
) -> Result<()> {
    apply_model_settings(
        agent,
        engine_config,
        config,
        route_api_key_configured,
        provider_api_key_hints,
        event_tx,
    )?;
    engine_config.new_session_permission_mode = config.permissions.mode;
    let enabled = config.global.redact;
    if agent.redaction_enabled() != enabled {
        agent.set_redaction_enabled(enabled);
        let _ = event_tx.send(SessionTransportEvent::RedactionChanged { enabled });
    }
    Ok(())
}

fn apply_model_settings(
    agent: &mut Agent,
    engine_config: &mut SessionEngineConfig,
    config: &AppConfig,
    route_api_key_configured: &mut indexmap::IndexMap<String, bool>,
    provider_api_key_hints: &mut indexmap::IndexMap<String, String>,
    event_tx: &SessionTransportEventSender,
) -> Result<()> {
    let catalog_event = model_catalog_updated_event(config);
    let next_runtime_catalog = config.runtime_catalog.clone();
    let next_runtime_fingerprint = next_runtime_catalog.fingerprint().clone();
    let previous_active_route = agent
        .primary_route()
        .cloned()
        .ok_or_else(|| anyhow!("active agent route is unavailable during configuration reload"))?;
    let next_new_session_default_route = config.active_route();
    config.resolve_route(&next_new_session_default_route)?;
    let current_route_available = config.resolve_route(&previous_active_route).is_ok();
    let next_model_routes = config
        .providers
        .iter()
        .flat_map(|(provider_name, provider)| {
            provider.models.keys().map(move |model| {
                let route = ModelRoute::new(provider_name, model);
                (route.display_name(), route)
            })
        })
        .collect::<indexmap::IndexMap<_, _>>();
    let mut next_route_api_key_configured = config
        .providers
        .iter()
        .flat_map(|(provider_name, provider)| {
            provider.models.keys().map(move |model| {
                let route = ModelRoute::new(provider_name, model);
                (route.display_name(), provider.has_credentials())
            })
        })
        .collect::<indexmap::IndexMap<_, _>>();
    if !current_route_available {
        let configured = engine_config
            .providers
            .get(&previous_active_route.provider)
            .is_some_and(|provider| provider.has_credentials());
        next_route_api_key_configured.insert(previous_active_route.display_name(), configured);
    }
    let next_expert_default_routes = crate::configuration::supported_agent_names()
        .filter_map(|name| {
            config
                .expert_route_for(name)
                .map(|route| (name.to_string(), route))
        })
        .collect::<indexmap::IndexMap<_, _>>();
    let next_expert_allowed_models = crate::configuration::supported_agent_names()
        .map(|name| {
            (
                name.to_string(),
                config
                    .agents
                    .allowed_models_for(name)
                    .unwrap_or_default()
                    .to_vec(),
            )
        })
        .collect::<indexmap::IndexMap<_, _>>();
    let next_expert_follow_main = config.agents.following_main();
    let next_expert_reasoning_efforts = config.expert_reasoning_efforts();
    let next_provider_api_key_hints = config
        .providers
        .keys()
        .map(|name| {
            (
                name.clone(),
                format!(
                    "Set [providers.{name}.auth].credential in {} or set {} environment variable.",
                    config.config_path.display(),
                    crate::configuration::provider_api_key_env_var(name)
                ),
            )
        })
        .collect::<indexmap::IndexMap<_, _>>();
    let mut session_providers = config.providers.clone();
    if !current_route_available {
        let provider = engine_config
            .providers
            .get(&previous_active_route.provider)
            .ok_or_else(|| {
                anyhow!(
                    "current route provider '{}' is unavailable during configuration reload",
                    previous_active_route.provider
                )
            })?;
        if !provider.has_model(&previous_active_route.model) {
            bail!(
                "current route '{}' is unavailable during configuration reload",
                previous_active_route.display_name()
            );
        }
        session_providers
            .entry(previous_active_route.provider.clone())
            .or_insert_with(|| provider.clone());
        if let Some(session_provider) = session_providers.get_mut(&previous_active_route.provider)
            && !session_provider.has_model(&previous_active_route.model)
        {
            let model = provider
                .models
                .get(&previous_active_route.model)
                .cloned()
                .ok_or_else(|| {
                    anyhow!(
                        "current route '{}' is unavailable during configuration reload",
                        previous_active_route.display_name()
                    )
                })?;
            session_provider
                .models
                .insert(previous_active_route.model.clone(), model);
        }
    }
    let primary_session_providers = session_providers.clone();
    let primary_factory = ConfiguredPrimaryRouteFactory::new_with_runtime_catalog(
        primary_session_providers,
        config.global.retry.clone(),
        config.runtime_catalog.clone(),
    );
    let prepared_current_route = if current_route_available {
        Some(primary_factory.prepare_route(previous_active_route.clone())?)
    } else {
        None
    };
    let expert_factory = crate::session::subagent::ExpertRouteFactory::new_with_policies(
        crate::configuration::supported_agent_names().map(|name| {
            (
                name.to_string(),
                next_expert_default_routes.get(name).cloned(),
                next_expert_allowed_models
                    .get(name)
                    .cloned()
                    .unwrap_or_default(),
                next_expert_reasoning_efforts.get(name).cloned(),
            )
        }),
        &config.providers,
        &config.global.retry,
    )?
    .with_follow_main(&next_expert_follow_main)
    .with_runtime_catalog(config.runtime_catalog.clone());
    let next_global_retry = config.global.retry.clone();
    let current_provider = current_route_available
        .then(|| config.providers.get(&previous_active_route.provider))
        .flatten();
    let next_agent_retry = if let Some(provider) = current_provider {
        provider
            .retry
            .clone()
            .unwrap_or_else(|| next_global_retry.clone())
    } else {
        agent.retry_config().clone()
    };
    let next_parallelism = config
        .tools
        .parallelism
        .iter()
        .map(|(name, mode)| (name.clone(), *mode))
        .collect::<std::collections::BTreeMap<_, _>>();

    let runtime_fingerprint_unchanged =
        engine_config.runtime_catalog.fingerprint() == &next_runtime_fingerprint;
    let maps_unchanged = engine_config.model_routes == next_model_routes
        && *route_api_key_configured == next_route_api_key_configured
        && engine_config.expert_default_routes == next_expert_default_routes
        && engine_config.expert_allowed_models == next_expert_allowed_models
        && engine_config.expert_follow_main == next_expert_follow_main
        && engine_config.expert_reasoning_efforts == next_expert_reasoning_efforts
        && *provider_api_key_hints == next_provider_api_key_hints
        && engine_config.global_retry == next_global_retry;
    let settings_unchanged = agent.compaction_config() == &config.global.compaction
        && agent.historian_fallback_to_main == config.agents.historian.fallback_to_main
        && agent.tool_timeout_secs() == config.global.tool_timeout_secs
        && agent.retry_config() == &next_agent_retry
        && agent.tool_parallelism_overrides() == &next_parallelism
        && agent.fake_config() == &config.fake;
    let current_route_runtime_unchanged = route_runtime_fingerprint_eq(
        engine_config.runtime_catalog.fingerprint(),
        &next_runtime_fingerprint,
        &previous_active_route,
    );
    let next_model_protocols = current_provider.map(|provider| {
        provider
            .models
            .iter()
            .map(|(id, model)| (id.clone(), model.protocol))
            .collect::<HashMap<_, _>>()
    });
    let next_model_catalog = current_provider.map(|provider| {
        provider
            .models
            .iter()
            .map(|(id, model)| {
                (
                    id.clone(),
                    crate::agent::request_builder::ModelRequestMetadata::from(model),
                )
            })
            .collect::<HashMap<_, _>>()
    });
    let catalog_unchanged = current_provider.is_none_or(|provider| {
        agent.default_protocol() == provider.protocol
            && next_model_protocols
                .as_ref()
                .is_some_and(|protocols| agent.model_protocols() == protocols)
            && next_model_catalog
                .as_ref()
                .is_some_and(|catalog| agent.model_catalog() == catalog)
    });

    // Global config writes for non-reloadable fields (for example MCP enabled state)
    // and duplicate watcher events land here with no runtime delta. Stay silent.
    let new_session_default_unchanged = engine_config.new_session_default_route
        == next_new_session_default_route
        && engine_config.new_session_subagents_policy == config.subagents
        && engine_config.submit_while_running == config.global.submit_while_running;
    if !reload_has_runtime_delta(
        runtime_fingerprint_unchanged,
        maps_unchanged,
        settings_unchanged,
        current_route_runtime_unchanged,
        catalog_unchanged,
        new_session_default_unchanged,
    ) {
        if agent.resolved_runtime_catalog().is_none() {
            agent.set_resolved_runtime_catalog(Some(engine_config.runtime_catalog.clone()));
        }
        return Ok(());
    }

    // Intentionally perform the only remaining fallible mutation first; all later
    // agent mutations are infallible for these already validated inputs.
    agent.set_tool_parallelism(next_parallelism)?;
    if agent.fake_config() != &config.fake {
        agent.set_fake_config(config.fake.clone());
    }
    agent.historian_fallback_to_main = config.agents.historian.fallback_to_main;
    if agent.compaction_config() != &config.global.compaction {
        agent.set_compaction_config(config.global.compaction.clone());
    }
    if agent.tool_timeout_secs() != config.global.tool_timeout_secs {
        agent.set_tool_timeout_secs(config.global.tool_timeout_secs);
    }
    if agent.retry_config() != &next_agent_retry {
        agent.set_retry_config(next_agent_retry);
    }
    agent.set_primary_route_factory(Arc::new(primary_factory));
    agent.set_subagent_child_factory(Arc::new(expert_factory));
    if current_route_available && (!current_route_runtime_unchanged || !catalog_unchanged) {
        if let Some(prepared) = prepared_current_route {
            prepared.into_install().apply(agent);
        }
    } else if !current_route_available {
        let _ = event_tx.send(SessionTransportEvent::Notice(
            NoticeEvent::info(format!(
                "Current model '{}' is no longer in the configured model catalog; this session will keep using its existing route until you switch models or start a new session",
                previous_active_route.display_name()
            ))
            .with_message_id(NoticeId::ModelMissingFromCatalog)
            .with_args([("model", previous_active_route.display_name())]),
        ));
    }

    engine_config.submit_while_running = config.global.submit_while_running;
    engine_config.model_routes = next_model_routes;
    *route_api_key_configured = next_route_api_key_configured;
    if !current_route_available {
        let retained_credential = engine_config
            .providers
            .get(&previous_active_route.provider)
            .is_some_and(|provider| provider.has_credentials());
        route_api_key_configured
            .entry(previous_active_route.display_name())
            .or_insert(retained_credential);
    }
    engine_config.expert_default_routes = next_expert_default_routes;
    let changed_expert_allowed_models = next_expert_allowed_models
        .iter()
        .filter(|(name, routes)| {
            engine_config
                .expert_allowed_models
                .get(*name)
                .map(Vec::as_slice)
                .unwrap_or_default()
                != routes.as_slice()
                || engine_config.expert_follow_main.contains(*name)
                    != next_expert_follow_main.contains(*name)
        })
        .map(|(name, routes)| {
            (
                name.clone(),
                routes
                    .iter()
                    .map(ModelRoute::display_name)
                    .collect::<Vec<_>>(),
            )
        })
        .collect::<Vec<_>>();
    engine_config.expert_allowed_models = next_expert_allowed_models;
    engine_config.expert_follow_main = next_expert_follow_main;
    engine_config.expert_reasoning_efforts = next_expert_reasoning_efforts;
    *provider_api_key_hints = next_provider_api_key_hints;
    engine_config.providers = session_providers;
    engine_config.global_retry = next_global_retry;
    engine_config.new_session_default_route = next_new_session_default_route;
    engine_config.new_session_subagents_policy = config.subagents.clone();
    agent.set_resolved_runtime_catalog(Some(next_runtime_catalog.clone()));
    engine_config.runtime_catalog = next_runtime_catalog;
    let _ = event_tx.send_with_view(
        SessionTransportEvent::ModelCatalogUpdated(catalog_event),
        |view| {
            view.projection.model_label = engine_config.model_label(agent);
            view.projection.api_key_configured =
                active_route_has_api_key(agent, route_api_key_configured);
            view.reasoning_effort = agent.reasoning_effort();
            view.expert_models = engine_config
                .expert_default_routes
                .iter()
                .map(|(name, route)| (name.clone(), route.display_name()))
                .collect();
        },
    );
    for (agent_name, model_ids) in changed_expert_allowed_models {
        let _ = event_tx.send(SessionTransportEvent::ExpertAllowedModelsChanged {
            follow_main: engine_config.expert_follow_main.contains(&agent_name),
            agent_name,
            model_ids,
        });
    }
    Ok(())
}

pub(crate) fn route_runtime_fingerprint_eq(
    left: &crate::model::RuntimeFingerprint,
    right: &crate::model::RuntimeFingerprint,
    route: &ModelRoute,
) -> bool {
    let left_provider = left.providers.get(&route.provider);
    let right_provider = right.providers.get(&route.provider);
    if left_provider.is_none() && right_provider.is_none() {
        return true;
    }
    let (Some(left_provider), Some(right_provider)) = (left_provider, right_provider) else {
        return false;
    };
    left_provider.auth_mode == right_provider.auth_mode
        && left_provider.auth_name == right_provider.auth_name
        && left_provider.credential_fingerprint == right_provider.credential_fingerprint
        && left_provider.retry == right_provider.retry
        && left_provider.endpoint == right_provider.endpoint
        && left_provider.headers == right_provider.headers
        && left_provider.query == right_provider.query
        && left_provider.connect_timeout_secs == right_provider.connect_timeout_secs
        && left_provider.no_proxy_loopback == right_provider.no_proxy_loopback
        && left_provider.models.get(&route.model) == right_provider.models.get(&route.model)
}

pub(crate) fn route_has_api_key(
    route_api_key_configured: &indexmap::IndexMap<String, bool>,
    route_display_name: &str,
) -> bool {
    route_api_key_configured
        .get(route_display_name)
        .copied()
        .unwrap_or(false)
}

pub(crate) fn route_api_key_hint(
    route_display_name: &str,
    provider_api_key_hints: &indexmap::IndexMap<String, String>,
    fallback_hint: &str,
) -> String {
    let provider = route_display_name
        .split_once('/')
        .map(|(provider, _)| provider)
        .unwrap_or("selected");
    provider_api_key_hints
        .get(provider)
        .cloned()
        .unwrap_or_else(|| fallback_hint.to_string())
}

pub(crate) fn active_route_has_api_key(
    agent: &Agent,
    route_api_key_configured: &indexmap::IndexMap<String, bool>,
) -> bool {
    route_api_key_configured
        .get(&agent.route_display_name())
        .copied()
        .unwrap_or(true)
}

pub(crate) fn reviewer_policy_changed(
    previous_expert_default_routes: &indexmap::IndexMap<String, ModelRoute>,
    current_expert_default_routes: &indexmap::IndexMap<String, ModelRoute>,
    previous_expert_allowed_models: &indexmap::IndexMap<String, Vec<ModelRoute>>,
    current_expert_allowed_models: &indexmap::IndexMap<String, Vec<ModelRoute>>,
) -> bool {
    previous_expert_default_routes.get("reviewer") != current_expert_default_routes.get("reviewer")
        || previous_expert_allowed_models.get("reviewer")
            != current_expert_allowed_models.get("reviewer")
}

#[cfg(test)]
#[path = "../../../tests/internal/session/engine/config_reload/expert_route_switch_tests.rs"]
mod expert_route_switch_tests;
