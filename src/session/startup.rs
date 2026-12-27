use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, anyhow};
use indexmap::IndexMap;

use crate::agent::request_builder::ModelReasoningEffort;
use crate::agent::{Agent, ConfiguredPrimaryRouteFactory, PrimaryRouteFactory as _};
use crate::configuration::supported_agent_names;
use crate::configuration::{self, AppConfig, ConfigSnapshot, Configuration};
use crate::event_store::{TranscriptRecord, workspace_root};
use crate::guidance::Guidance;
use crate::projection::{RuntimeRestoreSnapshot, restore_latest_fake_client};
use crate::session::fast_mode::FastMode;
use crate::session::subagent::ExpertRouteFactory;

use super::runner::ModelCatalogEntry;
use super::settings::{InvalidInitialSetting, SessionInitialSettings};
use super::{
    SessionEngine, SessionEngineConfig, SessionEngineProjection, SessionManager, TokenUsageEvent,
    TranscriptRecorder, prepare_resume_package, resolve_session_prefix, restore,
};

pub(crate) enum SessionLaunch {
    Create(SessionInitialSettings),
    Resume(String),
}

pub(crate) type SessionFactory = Arc<dyn Fn(SessionLaunch) -> Result<StartedSession> + Send + Sync>;

#[derive(Clone)]
pub(crate) struct SessionStartup {
    pub snapshot: ConfigSnapshot,
    pub guidance: Arc<Guidance>,
    pub installation_id: String,
    pub follow_selection: bool,
}

pub(super) struct SideStartup {
    current: SessionStartup,
    retained: Option<(String, Arc<AppConfig>)>,
}

impl SideStartup {
    pub(super) fn reload(&mut self, config: Arc<AppConfig>, active: &configuration::ModelRoute) {
        let previous = std::mem::replace(&mut self.current.snapshot.config, config);
        if self.current.snapshot.config.resolve_route(active).is_ok() {
            self.retained = None;
        } else if previous.resolve_route(active).is_ok() {
            self.retained = Some((active.display_name(), previous));
        }
    }

    fn for_model(&self, model_id: Option<&str>) -> SessionStartup {
        let mut startup = self.current.clone();
        if let Some((model, config)) = &self.retained
            && Some(model.as_str()) == model_id
        {
            startup.snapshot.config = Arc::clone(config);
        }
        startup
    }
}

pub(crate) struct StartedSession {
    pub engine: SessionEngine,
    pub projection: SessionEngineProjection,
    pub models: Vec<ModelCatalogEntry>,
    pub reasoning_effort: Option<ModelReasoningEffort>,
    pub restored: Option<RestoredSession>,
}

pub(crate) struct RestoredSession {
    pub context_branch: Option<String>,
    pub token_usage: Option<TokenUsageEvent>,
    pub records: Vec<TranscriptRecord>,
    pub protocol_frames: Vec<crate::projection::protocol_frames::ProtocolFrame>,
}

impl super::SessionHandle {
    pub(crate) fn open_side(&self) -> Result<(SessionEngine, SessionEngineProjection)> {
        let manager = &self.0.manager;
        let startup = manager
            .startup
            .as_ref()
            .context("session startup unavailable")?;
        let directory = tempfile::tempdir()?;
        let isolated = manager.temporary(directory.path());
        let (records, cursor, mut settings, redact, recorder) = {
            let transcript = self
                .0
                .transcript
                .upgrade()
                .ok_or(super::handle::SessionClosed)?;
            let parent = transcript
                .lock()
                .map_err(|_| anyhow!("transcript recorder poisoned"))?;
            if parent.session_id() != self.id() {
                return Err(super::handle::SessionClosed.into());
            }
            let (settings, redact) =
                manager.with_active(self, |endpoint| endpoint.publication.side_settings())?;
            let cursor = crate::projection::SessionContextCursor {
                branch_id: parent.current_context_branch_id().map(str::to_owned),
                leaf_sequence: None,
            };
            let recorder = TranscriptRecorder::in_memory(directory, &parent)?;
            (
                parent.records().to_vec(),
                cursor,
                settings,
                redact,
                recorder,
            )
        };
        let startup = startup
            .lock()
            .expect("session startup poisoned")
            .for_model(settings.model_id.as_deref());
        let history = crate::projection::project_side_history(&records, cursor)?;
        if settings.fast_mode.is_none()
            && let Some(model) = settings.model_id.as_deref()
        {
            // The view is authoritative; distinguish default from an explicit or restored off.
            settings.fast_mode =
                crate::projection::restore_latest_fast_mode(&records, model).map(|_| None);
        }
        let (mut agent, config) = startup.prepare(&isolated, settings.model_id.as_deref())?;
        let mut policy = crate::projection::restore_subagents_policy(&records)?;
        agent.install_side_context(history, policy.mode);
        // Reviewer and Historian run locally without a durable swarm root.
        policy.mode = crate::configuration::SubagentMode::Expert;
        agent.set_subagents_policy(policy);
        agent.set_redaction_enabled(redact);
        let session = startup.start_new(agent, config, settings, || Ok(recorder))?;
        Ok((session.engine, session.projection))
    }
}

impl SessionManager {
    pub(crate) fn tool_storage(&self) -> crate::tool::ToolSessionStorage {
        let manager = self.clone();
        crate::tool::ToolSessionStorage {
            sessions_dir: self.sessions_dir().into(),
            history: Arc::new(move |cursor| {
                let records = manager.history(&cursor.session_id)?;
                let mut entries =
                    crate::projection::context_history::selected_entries(&records, cursor)?;
                if let Some(values) = crate::session::redact::installed().and_then(|redactor| {
                    crate::session::redact::session_restore_map(&redactor, Some(&cursor.session_id))
                }) {
                    for entry in &mut entries {
                        entry.text = crate::session::redact::restore_text(&values, &entry.text);
                    }
                }
                Ok(entries)
            }),
        }
    }

    pub(crate) fn factory(
        &self,
        configuration: Configuration,
        guidance: Arc<Guidance>,
        installation_id: String,
        follow_selection: bool,
    ) -> SessionFactory {
        let manager = self.clone();
        Arc::new(move |launch| {
            let snapshot = configuration.snapshot();
            let startup = SessionStartup {
                snapshot,
                guidance: Arc::clone(&guidance),
                installation_id: installation_id.clone(),
                follow_selection,
            };
            match launch {
                SessionLaunch::Create(settings) => manager.create(startup, settings),
                SessionLaunch::Resume(id) => manager.resume(startup, &id),
            }
        })
    }

    pub(crate) fn create(
        &self,
        startup: SessionStartup,
        settings: SessionInitialSettings,
    ) -> Result<StartedSession> {
        let (agent, config) = startup.prepare(self, settings.model_id.as_deref())?;
        startup.start_new(agent, config, settings, || {
            TranscriptRecorder::create(self.sessions_dir())
        })
    }

    pub(crate) fn resume(&self, startup: SessionStartup, id: &str) -> Result<StartedSession> {
        let id = resolve_session_prefix(self.sessions_dir(), id)?;
        let (mut agent, mut config) = startup.prepare(self, None)?;
        let prepared = prepare_resume_package(self.sessions_dir(), id)?;
        let route = restore::prepare_restored_model_route(
            &agent,
            prepared.snapshot.latest_model.as_deref(),
            Some(&config.new_session_default_route),
        );
        restore::apply_prepared_restored_route(&mut agent, route);
        config.startup_notices.extend(restore::apply_route_settings(
            &mut agent,
            prepared.recorder.records(),
        ));
        agent.set_subagents_policy(prepared.subagents_policy);
        agent.set_fake_client(restore_latest_fake_client(&prepared.snapshot.records));
        startup.start(agent, config, prepared.recorder, Some(prepared.snapshot))
    }
}

impl SessionStartup {
    fn prepare(
        &self,
        manager: &SessionManager,
        model_id: Option<&str>,
    ) -> Result<(Agent, SessionEngineConfig)> {
        let config = &self.snapshot.config;
        let (memory, mut notices) = self.guidance.memory_snapshot();
        notices.extend(
            self.guidance
                .skills
                .errors()
                .iter()
                .map(|error| format!("{}: {}", error.path.display(), error.reason)),
        );
        let hints = config
            .providers
            .keys()
            .map(|name| (name.clone(), provider_api_key_hint(config, name)))
            .collect();
        let api_key_hint = format!(
            "Set [providers.<name>.auth].credential in {} or set <NAME>_API_KEY environment variable.",
            config.config_path.display(),
        );
        let engine_config = build_engine_config(
            config,
            manager.clone(),
            manager.sessions_dir().to_path_buf(),
            self.follow_selection,
            hints,
            api_key_hint,
            notices,
        );

        let route = match model_id {
            Some(id) => engine_config
                .model_routes
                .get(id)
                .cloned()
                .ok_or_else(|| anyhow!("unknown model: {id}"))
                .context(InvalidInitialSetting("model_id"))?,
            None => engine_config.new_session_default_route.clone(),
        };
        let mut agent = Agent::with_guidance(
            route.model.clone(),
            config.global.max_iterations,
            config.global.max_tool_calls,
            Arc::clone(&self.guidance),
        )?;
        agent.bind_session_storage(manager.tool_storage());
        agent.install_memory_snapshot(memory);
        agent.set_fast_mode(FastMode::new(None));
        agent.set_permission_mode(config.permissions.mode);
        agent.set_subagents_policy(config.subagents.clone());
        agent.set_compaction_config(config.global.compaction.clone());
        agent.set_tool_timeout_secs(config.global.tool_timeout_secs);
        agent.set_tool_parallelism(
            config
                .tools
                .parallelism
                .iter()
                .map(|(name, mode)| (name.clone(), *mode)),
        )?;
        agent.set_fake_config(config.fake.clone());
        agent.set_fake_installation_id(self.installation_id.clone());
        let factory = Arc::new(ConfiguredPrimaryRouteFactory::new_with_runtime_catalog(
            config.providers.clone(),
            config.global.retry.clone(),
            config.runtime_catalog.clone(),
        ));
        agent.apply_prepared_route(factory.prepare_route(route)?);
        agent.set_primary_route_factory(factory);
        install_expert_route_factory(&mut agent, config)?;
        Ok((agent, engine_config))
    }

    fn start_new(
        self,
        mut agent: Agent,
        config: SessionEngineConfig,
        settings: SessionInitialSettings,
        create: impl FnOnce() -> Result<TranscriptRecorder>,
    ) -> Result<StartedSession> {
        let initial_effort = settings.reasoning_effort.clone();
        let initial_fast_mode = settings.fast_mode;
        let default_mode = agent.permission_mode();
        settings.apply(&mut agent)?;

        let mut recorder = create()?;
        recorder.record_session_started(agent.route_display_name())?;
        recorder.record_subagents_policy(agent.subagents_policy())?;
        recorder.record_session_workspace(workspace_root(config.manager.workspace().root()))?;
        if agent.permission_mode() != default_mode {
            recorder.record_permission_mode_changed(
                default_mode.to_string(),
                agent.permission_mode().to_string(),
            )?;
        }
        if let Some(effort) = initial_effort {
            recorder.record_reasoning_effort_changed(agent.route_display_name(), effort)?;
        }
        if let Some(tier) = initial_fast_mode {
            recorder.record_fast_mode_changed(agent.route_display_name(), tier)?;
        }
        if let Some(client) = agent.fake_client() {
            recorder.record_fake_client_changed(None, Some(client))?;
        }
        self.start(agent, config, recorder, None)
    }

    fn start(
        self,
        mut agent: Agent,
        mut config: SessionEngineConfig,
        recorder: TranscriptRecorder,
        restored: Option<RuntimeRestoreSnapshot>,
    ) -> Result<StartedSession> {
        let recorder = Arc::new(Mutex::new(recorder));
        configure_agent_runtime_snapshot_provider(&mut agent, &recorder);
        let restored = if let Some(snapshot) = restored {
            let token_usage =
                restore::restored_session_token_usage(&agent, agent.model(), &snapshot.snapshot)
                    .ok();
            agent.restore_runtime_snapshot(snapshot.snapshot)?;
            agent.restore_turn_sequence(snapshot.max_turn_id);
            Some(RestoredSession {
                context_branch: (!snapshot.branch_id.trim().is_empty())
                    .then_some(snapshot.branch_id),
                token_usage,
                records: snapshot.records,
                protocol_frames: snapshot.protocol_frames,
            })
        } else {
            super::restore::rehydrate_agent_from_transcript(&mut agent, &recorder)?;
            None
        };
        let model_label = config.model_label(&agent);
        let usage = restored
            .as_ref()
            .and_then(|session| session.token_usage.clone());
        config.manager.startup = Some(Arc::new(Mutex::new(SideStartup {
            current: self.clone(),
            retained: None,
        })));
        let (engine, initial) = SessionEngine::start_prepared(
            agent,
            recorder,
            model_label,
            config,
            &self.snapshot,
            usage,
        )?;
        Ok(StartedSession {
            engine,
            projection: initial.projection,
            reasoning_effort: initial.reasoning_effort,
            models: initial.models,
            restored,
        })
    }
}

#[cfg(test)]
pub(crate) fn session_engine_config(
    config: &AppConfig,
    provider_api_key_hints: IndexMap<String, String>,
    api_key_hint: String,
    startup_notices: Vec<String>,
) -> SessionEngineConfig {
    build_engine_config(
        config,
        SessionManager::default(),
        config.global.sessions_dir.clone(),
        true,
        provider_api_key_hints,
        api_key_hint,
        startup_notices,
    )
}

fn build_engine_config(
    config: &AppConfig,
    manager: SessionManager,
    sessions_dir: PathBuf,
    follow_selection: bool,
    provider_api_key_hints: IndexMap<String, String>,
    api_key_hint: String,
    startup_notices: Vec<String>,
) -> SessionEngineConfig {
    SessionEngineConfig {
        manager,
        follow_selection,
        sessions_dir,
        startup_notices: startup_notices
            .into_iter()
            .map(|message| super::NoticeEvent::new(message, super::NoticeKind::RecoverableError))
            .collect(),
        submit_while_running: config.global.submit_while_running,
        model_routes: config
            .providers
            .iter()
            .flat_map(|(provider_name, provider)| {
                provider.models.keys().map(move |model| {
                    let route = configuration::ModelRoute::new(provider_name, model);
                    (route.display_name(), route)
                })
            })
            .collect(),
        route_api_key_configured: config
            .providers
            .iter()
            .flat_map(|(provider_name, provider)| {
                provider.models.keys().map(move |model| {
                    let route = configuration::ModelRoute::new(provider_name, model);
                    (route.display_name(), provider.has_credentials())
                })
            })
            .collect(),
        new_session_default_route: config.active_route(),
        new_session_permission_mode: config.permissions.mode,
        new_session_subagents_policy: config.subagents.clone(),
        expert_default_routes: supported_agent_names()
            .filter_map(|agent_name| {
                config
                    .expert_route_for(agent_name)
                    .map(|route| (agent_name.to_string(), route))
            })
            .collect(),
        expert_allowed_models: supported_agent_names()
            .map(|agent_name| {
                (
                    agent_name.to_string(),
                    config
                        .agents
                        .allowed_models_for(agent_name)
                        .unwrap_or_default()
                        .to_vec(),
                )
            })
            .collect(),
        expert_follow_main: config.agents.following_main(),
        expert_reasoning_efforts: config.expert_reasoning_efforts(),
        providers: config.providers.clone(),
        global_retry: config.global.retry.clone(),
        provider_api_key_hints,
        api_key_hint,
        mcp_config_path: config.config_path.clone(),
        mcp_config: config.mcp.clone(),
        runtime_catalog: config.runtime_catalog.clone(),
    }
}

pub(crate) fn install_expert_route_factory(agent: &mut Agent, config: &AppConfig) -> Result<()> {
    let policies = supported_agent_names().map(|agent_name| {
        (
            agent_name.to_string(),
            config.expert_route_for(agent_name),
            config
                .agents
                .allowed_models_for(agent_name)
                .unwrap_or_default()
                .to_vec(),
            config.agents.reasoning_effort_for(agent_name),
        )
    });
    let factory =
        ExpertRouteFactory::new_with_policies(policies, &config.providers, &config.global.retry)?
            .with_follow_main(&config.agents.following_main())
            .with_runtime_catalog(config.runtime_catalog.clone());
    agent.set_subagent_child_factory(Arc::new(factory));
    agent.historian_fallback_to_main = config.agents.historian.fallback_to_main;
    Ok(())
}

pub(crate) fn configure_agent_runtime_snapshot_provider(
    agent: &mut Agent,
    recorder: &Arc<Mutex<TranscriptRecorder>>,
) {
    let runtime_recorder = Arc::clone(recorder);
    agent.set_runtime_snapshot_provider(Arc::new(move || {
        let recorder = runtime_recorder
            .lock()
            .map_err(|_| anyhow!("transcript recorder poisoned"))?;
        let records = recorder.records().to_vec();
        Ok(crate::projection::project_runtime_restore_snapshot(
            recorder.session_id().to_string(),
            records,
            crate::projection::SessionContextCursor {
                branch_id: recorder.current_context_branch_id().map(str::to_string),
                leaf_sequence: None,
            },
            &[],
        )?
        .snapshot)
    }));
}

fn provider_api_key_hint(config: &AppConfig, provider_name: &str) -> String {
    format!(
        "Set [providers.{provider_name}.auth].credential in {} or set {} environment variable.",
        config.config_path.display(),
        configuration::provider_api_key_env_var(provider_name)
    )
}
