use super::Runtime;
use crate::configuration::{ConfigUpdate, ModelRoute};
use crate::session::engine::{
    apply_config_reload, missing_api_key_error, reviewer_policy_changed, route_api_key_hint,
    route_has_api_key, send_setting_change_failed,
};
use crate::session::{ErrorEvent, ErrorId, SessionCommand, SessionTransportEvent, TokenUsageEvent};
use std::sync::Arc;

fn unknown_model(model: &str) -> ErrorEvent {
    ErrorEvent::new(format!("unknown model: {model}"))
        .with_message_id(ErrorId::UnknownModel)
        .with_args([("model", model)])
}

impl Runtime {
    pub(super) fn apply_config(&mut self, update: ConfigUpdate) {
        let snapshot = match update {
            ConfigUpdate::Snapshot(snapshot) => snapshot,
            ConfigUpdate::Failed(error) => {
                self.report_config_reload_failure(error);
                return;
            }
        };
        if let Some(historian) = &self.agent.historian_runtime {
            historian.cancel();
        }
        self.config.mcp_config.clone_from(&snapshot.mcp);
        let reviewer_followed_main = self.config.expert_follow_main.contains("reviewer");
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
            self.report_config_reload_failure(error.to_string());
        } else {
            if let Some(startup) = &self.config.manager.startup
                && let Some(active) = self.agent.primary_route()
            {
                startup
                    .lock()
                    .expect("session startup poisoned")
                    .reload(snapshot, active);
            }
            self.mcp.reload_parallelism(&mut self.agent, &self.events);
            self.user_shells.set_redactor(self.agent.redactor());
            self.model_shells.set_redactor(self.agent.redactor());
            if reviewer_policy_changed(
                &previous_expert_default_routes,
                &self.config.expert_default_routes,
                &previous_expert_allowed_models,
                &self.config.expert_allowed_models,
            ) || reviewer_followed_main != self.config.expert_follow_main.contains("reviewer")
            {
                self.reviewer.clear_sticky();
            }
        }
    }

    fn report_config_reload_failure(&self, error: String) {
        let event = ErrorEvent::new(format!("failed to reload configuration: {error}"))
            .with_message_id(ErrorId::ConfigReloadFailed)
            .with_args([("error", error)]);
        let _ = self.events.send(SessionTransportEvent::Error(event));
    }

    pub(super) fn set_expert_models(
        &mut self,
        agent_name: &str,
        model_ids: &[String],
        fallback_to_main: Option<bool>,
        follow_main: Option<bool>,
    ) {
        let attempted = || SessionCommand::SetExpertAllowedModels {
            agent_name: agent_name.to_owned(),
            model_ids: model_ids.to_vec(),
            fallback_to_main,
            follow_main,
        };
        if !crate::configuration::supported_agent_names().any(|name| name == agent_name) {
            send_setting_change_failed(
                &self.events,
                attempted(),
                ErrorEvent::new(format!("unknown expert: {agent_name}"))
                    .with_message_id(ErrorId::UnknownExpert)
                    .with_args([("agent", agent_name)]),
            );
            return;
        }
        let mut routes = Vec::with_capacity(model_ids.len());
        let mut seen = std::collections::HashSet::new();

        for model_id in model_ids {
            let Some(route) = self.config.model_routes.get(model_id).cloned() else {
                send_setting_change_failed(&self.events, attempted(), unknown_model(model_id));
                return;
            };
            if !seen.insert(route.display_name()) {
                let model = route.display_name();
                send_setting_change_failed(
                    &self.events,
                    attempted(),
                    ErrorEvent::new(format!("duplicate model: {model}"))
                        .with_message_id(ErrorId::DuplicateModel)
                        .with_args([("model", model)]),
                );
                return;
            }
            routes.push(route);
        }
        let mut following = self.config.expert_follow_main.clone();
        if let Some(enabled) = follow_main {
            if enabled {
                following.insert(agent_name.to_owned());
            } else {
                following.remove(agent_name);
            }
        }
        let mut updated_allowed_models = self.config.expert_allowed_models.clone();
        let previous = updated_allowed_models.insert(agent_name.to_owned(), routes.clone());
        let expert_factory = match crate::session::subagent::ExpertRouteFactory::new_with_policies(
            crate::configuration::supported_agent_names().map(|name| {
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
            Ok(factory) => factory
                .with_follow_main(&following)
                .with_runtime_catalog(self.config.runtime_catalog.clone()),
            Err(error) => {
                send_setting_change_failed(
                    &self.events,
                    attempted(),
                    ErrorEvent::new(format!("failed to rebuild expert route factory: {error}"))
                        .with_message_id(ErrorId::ExpertModelsInvalid)
                        .with_args([("agent", agent_name), ("error", &error.to_string())]),
                );
                return;
            }
        };
        if let Err(error) = crate::configuration::persist_expert_settings(
            &self.config.mcp_config_path,
            agent_name,
            (previous.as_deref().unwrap_or_default() != routes.as_slice())
                .then_some(routes.as_slice()),
            fallback_to_main,
            follow_main,
        ) {
            send_setting_change_failed(
                &self.events,
                attempted(),
                ErrorEvent::new(format!("failed to persist expert allowed models: {error}"))
                    .with_message_id(ErrorId::ExpertModelsSaveFailed)
                    .with_args([("agent", agent_name), ("error", &error.to_string())]),
            );
            return;
        }
        self.agent
            .set_subagent_child_factory(Arc::new(expert_factory));
        self.config.expert_allowed_models = updated_allowed_models;
        self.config.expert_follow_main = following;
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
                follow_main: self.config.expert_follow_main.contains(agent_name),
            });
    }

    pub(super) fn set_model(&mut self, model: String) {
        let Some(route) = self.config.model_routes.get(&model).cloned() else {
            send_setting_change_failed(
                &self.events,
                SessionCommand::SetModel(model.clone()),
                unknown_model(&model),
            );
            return;
        };
        let model_id = route.display_name();
        let report_failure = |error: anyhow::Error| {
            let event = ErrorEvent::new(format!("failed to set model: {error}"))
                .with_message_id(ErrorId::ModelSwitchFailed)
                .with_args([("model", model.clone()), ("error", error.to_string())]);
            send_setting_change_failed(
                &self.events,
                SessionCommand::SetModel(model.clone()),
                event,
            );
        };
        let prepared_route = match self.agent.prepare_primary_route(route) {
            Ok(prepared_route) => prepared_route,
            Err(error) => {
                report_failure(error);
                return;
            }
        };
        match crate::session::settings::apply_model_route(
            &mut self.agent,
            &self.transcript,
            prepared_route,
        ) {
            Ok(notices) => {
                if self.config.expert_follow_main.contains("reviewer") {
                    self.reviewer.clear_sticky();
                }
                crate::session::engine::report_notices(&self.events, notices);
                let api_key_configured = self.has_credentials();
                let _ = self.events.send_with_view(
                    SessionTransportEvent::ModelChanged {
                        fast_mode_tier: self.agent.fast_mode().and_then(|mode| mode.tier()),
                        model_id: model_id.clone(),
                        reasoning_effort: self.agent.reasoning_effort(),
                    },
                    |view| {
                        view.projection.model_label = self.config.model_label(&self.agent);
                        view.projection.api_key_configured = api_key_configured;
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
                report_failure(error);
            }
        }
    }
}
