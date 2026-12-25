use super::Runtime;
use crate::configuration::{ConfigUpdate, ModelRoute};
use crate::session::engine::{
    apply_config_reload, missing_api_key_error, reviewer_policy_changed, route_api_key_hint,
    route_has_api_key, send_setting_change_failed,
};
use crate::session::{
    ErrorEvent, NoticeEvent, NoticeId, SessionCommand, SessionTransportEvent, TokenUsageEvent,
};
use std::sync::Arc;

impl Runtime {
    pub(super) fn apply_config(&mut self, update: ConfigUpdate) {
        let snapshot = match update {
            ConfigUpdate::Snapshot(snapshot) => snapshot,
            ConfigUpdate::Failed(error) => {
                let _ = self
                    .events
                    .send(SessionTransportEvent::Error(ErrorEvent::new(format!(
                        "failed to reload configuration: {error}"
                    ))));
                return;
            }
        };
        if let Some(historian) = &self.agent.historian_runtime {
            historian.cancel();
        }
        self.config.mcp_config.clone_from(&snapshot.mcp);
        let previous_expert_default_routes = self.config.expert_default_routes.clone();
        let previous_expert_allowed_models = self.config.expert_allowed_models.clone();
        let result = {
            let mut route_keys = self
                .route_keys
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            let mut hints = self
                .key_hints
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            apply_config_reload(
                &mut self.agent,
                &mut self.config,
                &snapshot,
                &mut route_keys,
                &mut hints,
                &self.events,
            )
        };
        if let Err(error) = result {
            let _ = self
                .events
                .send(SessionTransportEvent::Error(ErrorEvent::new(format!(
                    "failed to reload configuration: {error}"
                ))));
        } else {
            self.mcp.reload_parallelism(&mut self.agent, &self.events);
            self.user_shells.set_redactor(self.agent.redactor());
            self.model_shells.set_redactor(self.agent.redactor());
            if reviewer_policy_changed(
                &previous_expert_default_routes,
                &self.config.expert_default_routes,
                &previous_expert_allowed_models,
                &self.config.expert_allowed_models,
            ) {
                self.reviewer.clear_sticky();
            }
        }
    }

    pub(super) fn set_expert_models(
        &mut self,
        agent_name: &str,
        model_ids: &[String],
        fallback_to_main: Option<bool>,
    ) {
        let attempted = || SessionCommand::SetExpertAllowedModels {
            agent_name: agent_name.to_owned(),
            model_ids: model_ids.to_vec(),
            fallback_to_main,
        };
        if !crate::agent::delegation::supported_agent_names().any(|name| name == agent_name) {
            send_setting_change_failed(
                &self.events,
                attempted(),
                format!("unknown expert: {agent_name}"),
            );
            return;
        }
        let mut routes = Vec::with_capacity(model_ids.len());
        let mut seen = std::collections::HashSet::new();
        let mut invalid = None;
        for model_id in model_ids {
            let Some(route) = self.config.model_routes.get(model_id).cloned() else {
                invalid = Some(format!("unknown model: {model_id}"));
                break;
            };
            if !seen.insert(route.display_name()) {
                invalid = Some(format!("duplicate model: {}", route.display_name()));
                break;
            }
            routes.push(route);
        }
        if let Some(error) = invalid {
            send_setting_change_failed(&self.events, attempted(), error);
            return;
        }
        let mut updated_allowed_models = self.config.expert_allowed_models.clone();
        updated_allowed_models.insert(agent_name.to_owned(), routes.clone());
        let expert_factory = match crate::session::subagent::ExpertRouteFactory::new_with_policies(
            crate::agent::delegation::supported_agent_names().map(|name| {
                (
                    name.to_string(),
                    self.config.expert_default_routes.get(name).cloned(),
                    updated_allowed_models
                        .get(name)
                        .cloned()
                        .unwrap_or_default(),
                    self.config.expert_reasoning_efforts.get(name).cloned(),
                )
            }),
            &self.config.providers,
            &self.config.global_retry,
        ) {
            Ok(factory) => factory.with_runtime_catalog(self.config.runtime_catalog.clone()),
            Err(error) => {
                send_setting_change_failed(
                    &self.events,
                    attempted(),
                    format!("failed to rebuild expert route factory: {error}"),
                );
                return;
            }
        };
        if let Err(error) = crate::configuration::persist_expert_settings(
            &self.config.mcp_config_path,
            agent_name,
            &routes,
            fallback_to_main,
        ) {
            send_setting_change_failed(
                &self.events,
                attempted(),
                format!("failed to persist expert allowed models: {error}"),
            );
            return;
        }
        self.agent
            .set_subagent_child_factory(Arc::new(expert_factory));
        self.config.expert_allowed_models = updated_allowed_models;
        if let Some(enabled) = fallback_to_main {
            self.agent.historian_fallback_to_main = enabled;
        }
        if agent_name == "historian"
            && let Some(historian) = &self.agent.historian_runtime
        {
            historian.cancel();
        }
        if agent_name == "reviewer" {
            self.reviewer.clear_sticky();
        }
        let _ = self
            .events
            .send(SessionTransportEvent::ExpertAllowedModelsChanged {
                agent_name: agent_name.to_owned(),
                model_ids: routes.iter().map(ModelRoute::display_name).collect(),
            });
    }

    pub(super) fn fast_mode_disabled(&self) {
        let _ = self
            .events
            .send(SessionTransportEvent::FastModeChanged { enabled: false });
        let _ = self.events.send(SessionTransportEvent::Notice(
            NoticeEvent::info("Fast mode auto-disabled: current model is unavailable")
                .with_message_id(NoticeId::FastModeAutoDisabled),
        ));
    }

    pub(super) fn set_model(&mut self, model: String) {
        let Some(route) = self.config.model_routes.get(&model).cloned() else {
            send_setting_change_failed(
                &self.events,
                SessionCommand::SetModel(model.clone()),
                format!("unknown model: {model}"),
            );
            return;
        };
        let model_id = route.display_name();
        let resolved_route = match self.agent.resolved_model_route_for(&route) {
            Some(resolved_route) => resolved_route,
            None => {
                send_setting_change_failed(
                    &self.events,
                    SessionCommand::SetModel(model.clone()),
                    format!(
                        "resolved runtime route is unavailable: {}",
                        route.display_name()
                    ),
                );
                return;
            }
        };
        let prepared_route = match self.agent.prepare_primary_route(route.clone()) {
            Ok(prepared_route) => prepared_route,
            Err(error) => {
                send_setting_change_failed(
                    &self.events,
                    SessionCommand::SetModel(model.clone()),
                    format!("failed to set model: {error}"),
                );
                return;
            }
        };
        match crate::session::settings::apply_model_route_with_authority(
            &mut self.agent,
            &self.transcript,
            route.clone(),
            resolved_route,
            prepared_route,
        ) {
            Ok(fast_mode_auto_disabled) => {
                if fast_mode_auto_disabled {
                    self.fast_mode_disabled();
                }
                let api_key_configured = self.has_credentials();
                let _ = self.events.send_with_view(
                    SessionTransportEvent::ModelChanged {
                        model_id: model_id.clone(),
                        reasoning_effort: self.agent.reasoning_effort(),
                    },
                    |view| {
                        view.projection.model_label = self.config.model_label(&self.agent);
                        view.projection.api_key_configured = api_key_configured;
                        view.projection.fast_mode_tier =
                            self.agent.fast_mode().and_then(|mode| mode.tier());
                    },
                );
                if let Some(effort) = self.agent.reasoning_effort() {
                    let _ = self
                        .events
                        .send(SessionTransportEvent::ReasoningEffortChanged { effort });
                }
                if let Ok(Some((usage, prompt_composition))) =
                    self.agent.active_session_token_usage_with_composition()
                {
                    let _ = self.events.send(SessionTransportEvent::SessionTokenUsage(
                        TokenUsageEvent::with_breakdown(
                            usage.used_tokens,
                            usage.context_window_tokens,
                            usage.input_tokens,
                            0,
                            0,
                        )
                        .with_prompt_composition(prompt_composition),
                    ));
                }
                let route_api_keys = self
                    .route_keys
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                if !route_has_api_key(&route_api_keys, &model_id) {
                    let provider_hints = self
                        .key_hints
                        .lock()
                        .unwrap_or_else(|error| error.into_inner());
                    let _ = self
                        .events
                        .send(SessionTransportEvent::Error(missing_api_key_error(
                            &route_api_key_hint(
                                &model_id,
                                &provider_hints,
                                &self.config.api_key_hint,
                            ),
                        )));
                }
            }
            Err(error) => {
                if error.fast_mode_auto_disabled() {
                    self.fast_mode_disabled();
                }
                send_setting_change_failed(
                    &self.events,
                    SessionCommand::SetModel(model.clone()),
                    format!("failed to set model: {error}"),
                );
            }
        }
    }
}
