#![cfg_attr(test, allow(unused))]
// These structural lints flag deliberate protocol/event shapes and coordinator
// APIs. Refactoring them solely for lint thresholds would add indirection across
// stable boundaries without improving correctness.
#![allow(
    clippy::enum_variant_names,
    clippy::large_enum_variant,
    clippy::module_inception,
    clippy::too_many_arguments,
    clippy::type_complexity
)]

mod acp;
mod agent;
mod cli;
mod command;
mod configuration;
mod context_history;
mod context_tree;
mod context_view;
mod delegation;
mod event_store;
mod fake;
mod fast_mode;
mod guidance;
mod historian;
mod langfuse_trace;
pub(crate) mod model;
mod peer;
mod permission;
mod projection;
mod protocol_frames;
mod redact;
mod request_builder;
mod runtime_context;
mod server;
mod session;
mod subagent;
mod tagged_text;
mod tool;
mod tool_format;
mod tool_names;
mod tui;
mod updater;
mod user_content;
mod workflow_state;
mod workspace;

use agent::{Agent, ConfiguredPrimaryRouteFactory, PrimaryRouteFactory as _};
use anyhow::{Context, Result, anyhow, bail};
use configuration::AppConfig;
use delegation::supported_agent_names;
use event_store::read_records;
use fast_mode::FastMode;
use guidance::Guidance;
use indexmap::IndexMap;
use opentelemetry::KeyValue;
use opentelemetry::trace::TracerProvider as _;
use opentelemetry_langfuse::ExporterBuilder;
use opentelemetry_sdk::Resource;
use opentelemetry_sdk::runtime::Tokio;
use opentelemetry_sdk::trace::{
    SdkTracerProvider, span_processor_with_async_runtime::BatchSpanProcessor,
};
use session::TranscriptRecorder;
use std::collections::HashMap;
use std::env;
use std::fs::{self, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use subagent::ExpertRouteFactory;
use tracing_subscriber::{
    EnvFilter, filter,
    layer::{Layer, SubscriberExt},
    util::SubscriberInitExt,
};
use tui::runtime::{AvailableExpert, AvailableModel};
use workspace::Workspace;

#[tokio::main]
async fn main() -> Result<()> {
    if env::args().nth(1).as_deref() == Some("__workspace-worker") {
        return server::run_worker().await;
    }
    let options = CliOptions::parse()?;
    dotenvy::dotenv().ok();
    match options.entry_mode {
        EntryMode::ValidateConfig { path } => return run_config_validate(path),
        EntryMode::GenerateSchema { check } => return run_generate_schema(check),
        EntryMode::UpdateModels => return run_update_models().await,
        EntryMode::Version => {
            println!("letcode {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        EntryMode::Help => {
            print!("{USAGE}");
            return Ok(());
        }
        EntryMode::Update { check_only } => {
            return tokio::task::spawn_blocking(move || updater::run(check_only))
                .await
                .context("updater task failed")?;
        }
        _ => {}
    }
    let config_path = configuration::default_config_path()?;
    if let EntryMode::Server(ref cli) = options.entry_mode {
        return run_server(cli, config_path).await;
    }
    if !config_path.exists() {
        match options.entry_mode {
            EntryMode::Tui | EntryMode::Resume { .. } if !tui::setup::run(&config_path)? => {
                return Ok(());
            }
            _ => {}
        }
    }
    let config = match AppConfig::load() {
        Ok(config) => config,
        Err(error)
            if matches!(
                options.entry_mode,
                EntryMode::Tui | EntryMode::Resume { .. }
            ) =>
        {
            tui::recover::run(&config_path, &error)?
        }
        Err(error) => return Err(error),
    };
    let snapshot = configuration::Configuration::watch(config)?.snapshot();
    let config = Arc::clone(&snapshot.config);
    let _tracing_guards = init_tracing(&config.global.log_file);
    redact::install(&config.config_dir, &config.global.sessions_dir);

    let (active_provider_name, active_provider) = config.active_provider();
    let active_route = config.active_route();
    let active_provider_label = active_provider_name.to_string();
    let api_key_hint = format!(
        "Set [providers.<name>.auth].credential in {} or set <NAME>_API_KEY environment variable.",
        config.config_path.display(),
    );
    let provider_api_key_hints = config
        .providers
        .keys()
        .map(|provider_name| {
            (
                provider_name.clone(),
                provider_api_key_hint(&config, provider_name),
            )
        })
        .collect::<IndexMap<_, _>>();

    let available_models = config
        .providers
        .iter()
        .flat_map(|(provider_name, provider)| {
            provider.models.iter().map(move |(model_id, model)| {
                let route = configuration::ModelRoute::new(provider_name, model_id);
                let metadata = crate::request_builder::ModelRequestMetadata::from(model);
                AvailableModel::with_context_window_and_reasoning(
                    route.display_name(),
                    provider.model_label(model_id),
                    model.context_window,
                    metadata.reasoning_effort.clone(),
                    metadata.selectable_reasoning_efforts(),
                )
            })
        })
        .collect::<Vec<_>>();
    session::set_sessions_dir(config.global.sessions_dir.clone());
    let workspace = Arc::new(Workspace::open(env::current_dir()?)?);
    let workspace_dir = workspace.root().to_owned();
    let guidance = Arc::new(Guidance::load(
        workspace,
        &config.config_dir,
        &config.memory,
    )?);
    let skill_registry = Arc::clone(&guidance.skills);
    let (mut agent, startup_notices) = primary_agent(&config, guidance)?;
    let mut startup_preferences =
        tui::preferences::TuiPreferences::load_from_dir(&config.config_dir);
    agent.set_fast_mode(FastMode::restore(
        startup_preferences.fast_mode_tier.as_deref(),
        startup_preferences.fast_mode,
        config
            .runtime_catalog
            .route(&active_route.provider, &active_route.model),
    ));
    agent.set_default_protocol(active_provider.protocol);
    let model_catalog = active_provider
        .models
        .iter()
        .map(|(model_id, model)| {
            (
                model_id.clone(),
                crate::request_builder::ModelRequestMetadata::from(model),
            )
        })
        .collect::<HashMap<_, _>>();
    agent.set_model_catalog(model_catalog);
    agent.set_primary_route(active_route.clone());
    let model_protocols = active_provider
        .models
        .iter()
        .map(|(model_id, model)| (model_id.clone(), model.protocol))
        .collect::<HashMap<_, _>>();
    agent.set_model_protocols(model_protocols);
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
    agent.set_retry_config(
        active_provider
            .retry
            .clone()
            .unwrap_or_else(|| config.global.retry.clone()),
    );
    agent.set_permission_mode(config.permissions.mode);
    // Declared `[fake]` values are installed whether or not the fake is enabled
    // at startup, so `/fake` uses them whenever it is switched on.
    agent.set_fake_config(config.fake.clone());
    agent.set_fake_client(options.fake_client);
    let primary_route_factory = Arc::new(ConfiguredPrimaryRouteFactory::new_with_runtime_catalog(
        config.providers.clone(),
        config.global.retry.clone(),
        config.runtime_catalog.clone(),
    ));
    let prepared_active_route = primary_route_factory.prepare_route(active_route.clone())?;
    agent.apply_prepared_route(prepared_active_route);
    // The installation id is global; the selected fake client is session-owned
    // and is restored from the active session transcript.
    let installation_id = match config.fake.identity.installation_id.clone() {
        Some(declared) => declared,
        None => {
            let generated = startup_preferences.ensure_fake_installation_id();
            tui::preferences::TuiPreferences::update_in_dir(&config.config_dir, |prefs| {
                prefs.fake_installation_id = Some(generated.clone());
            })
            .map_err(|error| anyhow!("failed to persist fake installation id: {error}"))?;
            generated
        }
    };
    agent.set_fake_installation_id(installation_id.clone());
    agent.set_primary_route_factory(primary_route_factory);
    install_expert_route_factory(&mut agent, &config)?;
    let recorder = Arc::new(Mutex::new(TranscriptRecorder::create(
        &config.global.sessions_dir,
    )?));
    configure_agent_runtime_snapshot_provider(&mut agent, &recorder);
    agent.set_context_scope_state(
        recorder
            .lock()
            .expect("transcript recorder poisoned")
            .context_scope_state(),
    );

    {
        let mut recorder = recorder.lock().expect("transcript recorder poisoned");
        recorder.record_session_started(active_route.display_name())?;
        recorder.record_subagents_policy(agent.subagents_policy())?;
        recorder.record_session_workspace(event_store::workspace_root(&workspace_dir))?;
        if let Some(fake_client) = options.fake_client {
            recorder.record_fake_client_changed(None, Some(fake_client))?;
        }
        sync_agent_context_scope_from_recorder(&mut agent, &recorder)?;
    }

    let model_label = active_provider.model_label(&active_route.model);
    let engine_config = session_engine_config(
        &config,
        provider_api_key_hints,
        api_key_hint,
        startup_notices,
    );
    let initial_reasoning = agent.reasoning_effort();
    let (engine, projection) =
        session::SessionEngine::start(agent, recorder, model_label, engine_config, &snapshot)?;

    match options.entry_mode {
        EntryMode::Cli { prompt, json } => match prompt {
            Some(prompt) => cli::run_one_shot(engine, projection, prompt, json).await?,
            None => {
                cli::run_repl(
                    engine,
                    projection,
                    &config,
                    config.global.sessions_dir.clone(),
                    initial_reasoning,
                    skill_registry.cards(),
                )
                .await?;
            }
        },
        EntryMode::Acp => {
            let settings = acp::SessionSettings::new(
                available_models
                    .iter()
                    .map(|model| {
                        acp::ModelSummary::new(
                            model.id.clone(),
                            model.label.clone(),
                            model.reasoning_efforts.clone(),
                        )
                    })
                    .collect(),
                initial_reasoning,
            );
            acp::run(
                engine,
                projection,
                settings,
                acp::SessionLocations {
                    sessions_dir: config.global.sessions_dir.clone(),
                    workspace_dir: workspace_dir.clone(),
                },
            )
            .await?
        }
        mode @ (EntryMode::Tui | EntryMode::Resume { .. }) => {
            let resume_session_id = match mode {
                EntryMode::Resume { session_id } => Some(session_id),
                _ => None,
            };
            tui::run_tui(
                engine,
                projection,
                config.global.sessions_dir.clone(),
                config.config_dir.clone(),
                config.config_path.clone(),
                workspace_dir,
                active_provider_label,
                available_models,
                supported_agent_names()
                    .map(|agent_name| AvailableExpert {
                        agent_name: agent_name.to_string(),
                        route_id: config
                            .expert_route_for(agent_name)
                            .expect("supported expert has a resolved route")
                            .display_name(),
                        allowed_models: config
                            .agents
                            .allowed_models_for(agent_name)
                            .unwrap_or_default()
                            .iter()
                            .map(configuration::ModelRoute::display_name)
                            .collect(),
                    })
                    .collect(),
                langfuse_startup_toast(&_tracing_guards.langfuse_status),
                skill_registry.cards(),
                resume_session_id,
            )
            .await?;
        }
        EntryMode::Server(_)
        | EntryMode::ValidateConfig { .. }
        | EntryMode::GenerateSchema { .. }
        | EntryMode::UpdateModels
        | EntryMode::Version
        | EntryMode::Help
        | EntryMode::Update { .. } => {
            unreachable!("early command exits before AppConfig::load")
        }
    }

    Ok(())
}

async fn run_server(cli: &server::ServerCliOptions, config_path: PathBuf) -> Result<()> {
    let config_dir = configuration::config_dir_of(&config_path);
    let (server_config, log_file, installation_id) = if config_path.exists() {
        let config = AppConfig::load_from_path(&config_path)?;
        (
            config.server,
            config.global.log_file,
            config.fake.identity.installation_id,
        )
    } else {
        (
            configuration::ServerConfig::default(),
            configuration::default_log_file(&config_dir),
            None,
        )
    };
    let _tracing_guards = init_tracing(&log_file);
    let settings = server::ResolvedServerSettings::resolve(cli, &server_config)?;
    let installation_id = match installation_id {
        Some(id) => id,
        None => server_installation_id(&config_dir)?,
    };
    server::run_supervisor(config_path, settings, installation_id).await
}

fn server_installation_id(config_dir: &Path) -> Result<String> {
    let mut preferences = tui::preferences::TuiPreferences::load_from_dir(config_dir);
    let id = preferences.ensure_fake_installation_id();
    tui::preferences::TuiPreferences::update_in_dir(config_dir, |prefs| {
        prefs.fake_installation_id = Some(id.clone());
    })?;
    Ok(id)
}

fn server_model_options(config: &AppConfig) -> Vec<server::ModelOptionView> {
    config
        .providers
        .iter()
        .flat_map(|(provider_name, provider)| {
            provider.models.iter().map(move |(model_id, model)| {
                let metadata = crate::request_builder::ModelRequestMetadata::from(model);
                server::ModelOptionView {
                    id: configuration::ModelRoute::new(provider_name, model_id).display_name(),
                    label: provider.model_label(model_id),
                    context_window_tokens: model.context_window,
                    supports_input_images: model.supports_input_images,
                    supports_input_pdf: model.supports_input_pdf,
                    default_reasoning_effort: metadata
                        .reasoning_effort
                        .as_ref()
                        .map(|effort| effort.as_str().to_string()),
                    reasoning_efforts: metadata
                        .selectable_reasoning_efforts()
                        .iter()
                        .map(|effort| effort.as_str().to_string())
                        .collect(),
                }
            })
        })
        .collect()
}

fn primary_agent(config: &AppConfig, guidance: Arc<Guidance>) -> Result<(Agent, Vec<String>)> {
    let (memory, mut notices) = guidance.memory_snapshot();
    notices.extend(
        guidance
            .skills
            .errors()
            .iter()
            .map(|error| format!("{}: {}", error.path.display(), error.reason)),
    );
    let mut agent = Agent::with_guidance(
        config.active_route().model,
        config.global.max_iterations,
        config.global.max_tool_calls,
        guidance,
    )?;
    agent.install_memory_snapshot(memory);
    Ok((agent, notices))
}

fn spawn_server_session(
    snapshot: configuration::ConfigSnapshot,
    sessions_dir: &std::path::Path,
    guidance: &Arc<Guidance>,
    manager: &session::SessionManager,
    installation_id: &str,
    launch: server::SessionLaunch,
) -> Result<server::SpawnedServerSession> {
    let config = Arc::clone(&snapshot.config);
    let api_key_hint = format!(
        "Set [providers.<name>.auth].credential in {} or set <NAME>_API_KEY environment variable.",
        config.config_path.display(),
    );
    let provider_api_key_hints = config
        .providers
        .keys()
        .map(|provider_name| {
            (
                provider_name.clone(),
                provider_api_key_hint(&config, provider_name),
            )
        })
        .collect::<IndexMap<_, _>>();

    let (mut agent, startup_notices) = primary_agent(&config, Arc::clone(guidance))?;
    let mut engine_config = session_engine_config(
        &config,
        provider_api_key_hints,
        api_key_hint,
        startup_notices,
    );

    engine_config.sessions_dir = sessions_dir.to_path_buf();
    engine_config.manager = manager.clone();
    engine_config.follow_selection = false;

    let active_route = match &launch {
        server::SessionLaunch::Create(settings) => match &settings.model_id {
            Some(id) => engine_config
                .model_routes
                .get(id)
                .cloned()
                .ok_or_else(|| anyhow!("unknown model: {id}"))
                .context(session::settings::InvalidInitialSetting("model_id"))?,
            None => config.active_route(),
        },
        server::SessionLaunch::Resume(_) => config.active_route(),
    };
    let active_provider = &config.providers[&active_route.provider];
    let startup_preferences = tui::preferences::TuiPreferences::load_from_dir(&config.config_dir);
    agent.set_fast_mode(FastMode::restore(
        startup_preferences.fast_mode_tier.as_deref(),
        startup_preferences.fast_mode,
        config
            .runtime_catalog
            .route(&active_route.provider, &active_route.model),
    ));
    agent.set_default_protocol(active_provider.protocol);
    let model_catalog = active_provider
        .models
        .iter()
        .map(|(model_id, model)| {
            (
                model_id.clone(),
                crate::request_builder::ModelRequestMetadata::from(model),
            )
        })
        .collect::<HashMap<_, _>>();
    agent.set_model_catalog(model_catalog);
    agent.set_primary_route(active_route.clone());
    let model_protocols = active_provider
        .models
        .iter()
        .map(|(model_id, model)| (model_id.clone(), model.protocol))
        .collect::<HashMap<_, _>>();
    agent.set_model_protocols(model_protocols);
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
    agent.set_retry_config(
        active_provider
            .retry
            .clone()
            .unwrap_or_else(|| config.global.retry.clone()),
    );
    agent.set_permission_mode(config.permissions.mode);
    agent.set_fake_config(config.fake.clone());
    let primary_route_factory = Arc::new(ConfiguredPrimaryRouteFactory::new_with_runtime_catalog(
        config.providers.clone(),
        config.global.retry.clone(),
        config.runtime_catalog.clone(),
    ));
    let prepared_active_route = primary_route_factory.prepare_route(active_route.clone())?;
    agent.apply_prepared_route(prepared_active_route);
    agent.set_fake_installation_id(installation_id.to_string());
    agent.set_primary_route_factory(primary_route_factory);
    install_expert_route_factory(&mut agent, &config)?;

    match launch {
        server::SessionLaunch::Create(settings) => {
            let default_effort = agent.reasoning_effort();
            settings.apply(&mut agent)?;
            let reasoning_effort = agent.reasoning_effort();
            let recorder = Arc::new(Mutex::new(TranscriptRecorder::create(sessions_dir)?));
            configure_agent_runtime_snapshot_provider(&mut agent, &recorder);
            agent.set_context_scope_state(
                recorder
                    .lock()
                    .expect("transcript recorder poisoned")
                    .context_scope_state(),
            );
            {
                let mut recorder = recorder.lock().expect("transcript recorder poisoned");
                recorder.record_session_started(active_route.display_name())?;
                recorder.record_subagents_policy(agent.subagents_policy())?;
                recorder.record_session_workspace(event_store::workspace_root(
                    guidance.workspace.root(),
                ))?;
                if agent.permission_mode() != config.permissions.mode {
                    recorder.record_permission_mode_changed(
                        config.permissions.mode.to_string(),
                        agent.permission_mode().to_string(),
                    )?;
                }
                if let Some(effort) = &reasoning_effort
                    && Some(effort) != default_effort.as_ref()
                {
                    recorder.record_reasoning_effort_changed(
                        active_route.display_name(),
                        effort.clone(),
                    )?;
                }
                if let Some(client) = agent.fake_client() {
                    recorder.record_fake_client_changed(None, Some(client))?;
                }
                sync_agent_context_scope_from_recorder(&mut agent, &recorder)?;
            }
            let model_label = active_provider.model_label(&active_route.model);
            let (engine, projection) = session::SessionEngine::start(
                agent,
                recorder,
                model_label,
                engine_config,
                &snapshot,
            )?;
            Ok(server::SpawnedServerSession {
                engine,
                projection,
                models: server_model_options(&config),
                reasoning_effort,
                context_branch: None,
                todos: Vec::new(),
                token_usage: None,
                records: Vec::new(),
            })
        }
        server::SessionLaunch::Resume(raw_session_id) => {
            let resolved_id = session::resolve_session_prefix(sessions_dir, &raw_session_id)?;
            let prepared = session::prepare_resume_package(sessions_dir, resolved_id)?;
            let route = session::restore::prepare_restored_model_route(
                &agent,
                prepared.snapshot.latest_model.as_deref(),
                Some(&active_route),
            );
            if let Some(disable) =
                session::restore::prepare_restored_fast_mode(&agent, route.as_ref())
            {
                disable.commit();
            }
            session::restore::apply_prepared_restored_route(&mut agent, route);
            agent.clear_session_reasoning_efforts();
            let _ = session::restore::apply_restored_reasoning_effort(
                &mut agent,
                &prepared.snapshot.records,
            );
            agent.set_subagents_policy(prepared.subagents_policy.clone());
            let restored_fake_client =
                projection::restore_latest_fake_client(&prepared.snapshot.records);
            agent.set_fake_client(restored_fake_client);

            let context_branch = (!prepared.snapshot.branch_id.trim().is_empty())
                .then_some(prepared.snapshot.branch_id.clone());
            let todos = projection::restore_latest_todo_snapshot(&prepared.snapshot.records)
                .unwrap_or_default()
                .into_iter()
                .map(|item| server::TodoItemView {
                    id: item.id,
                    content: redact::restore_session_text(&prepared.session_id, &item.content),
                    status: match item.status {
                        workflow_state::TodoStatus::Pending => "pending",
                        workflow_state::TodoStatus::InProgress => "in_progress",
                        workflow_state::TodoStatus::Completed => "completed",
                        workflow_state::TodoStatus::Blocked => "blocked",
                        workflow_state::TodoStatus::Cancelled => "cancelled",
                    }
                    .to_string(),
                })
                .collect();

            let model_label = agent
                .primary_route()
                .and_then(|r| {
                    config
                        .providers
                        .get(&r.provider)
                        .map(|provider| provider.model_label(&r.model))
                })
                .unwrap_or_else(|| agent.route_display_name());

            let recorder = Arc::new(Mutex::new(prepared.recorder));
            configure_agent_runtime_snapshot_provider(&mut agent, &recorder);
            agent.set_context_scope_state(
                recorder
                    .lock()
                    .expect("transcript recorder poisoned")
                    .context_scope_state(),
            );
            {
                let recorder = recorder.lock().expect("transcript recorder poisoned");
                sync_agent_context_scope_from_recorder(&mut agent, &recorder)?;
            }
            let restored_usage = session::restore::restored_session_token_usage(
                &agent,
                agent.model(),
                &prepared.snapshot.snapshot,
            );
            agent.restore_runtime_snapshot(prepared.snapshot.snapshot)?;
            let token_usage = restored_usage.ok().map(|usage| server::TokenUsageView {
                used_tokens: usage.used_tokens,
                context_window_tokens: usage.context_window_tokens,
                input_tokens: usage.input_tokens,
                output_tokens: 0,
                cached_tokens: 0,
                prompt_composition: usage
                    .prompt_composition
                    .into_iter()
                    .map(|entry| server::PromptCompositionView {
                        category: entry.category,
                        estimated_tokens: entry.estimated_tokens,
                        segments: entry.segments,
                    })
                    .collect(),
            });
            let reasoning_effort = agent.reasoning_effort();
            let (engine, projection) = session::SessionEngine::start(
                agent,
                recorder,
                model_label,
                engine_config,
                &snapshot,
            )?;
            Ok(server::SpawnedServerSession {
                engine,
                projection,
                models: server_model_options(&config),
                reasoning_effort,
                context_branch,
                todos,
                token_usage,
                records: prepared.snapshot.records,
            })
        }
    }
}

fn session_engine_config(
    config: &AppConfig,
    provider_api_key_hints: IndexMap<String, String>,
    api_key_hint: String,
    startup_notices: Vec<String>,
) -> session::SessionEngineConfig {
    session::SessionEngineConfig {
        manager: Default::default(),
        follow_selection: true,
        sessions_dir: config.global.sessions_dir.clone(),
        startup_notices,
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
                    (route.display_name(), !provider.api_key.trim().is_empty())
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

#[derive(Debug, Clone, PartialEq, Eq)]
enum EntryMode {
    Acp,
    Server(server::ServerCliOptions),
    Cli { prompt: Option<String>, json: bool },
    Tui,
    Resume { session_id: String },
    ValidateConfig { path: Option<String> },
    GenerateSchema { check: bool },
    UpdateModels,
    Version,
    Help,
    Update { check_only: bool },
}

impl EntryMode {
    fn supports_startup_fake(&self) -> bool {
        matches!(self, Self::Tui | Self::Cli { .. } | Self::Acp)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CliOptions {
    entry_mode: EntryMode,
    fake_client: Option<fake::FakeClient>,
}

fn parse_fake_flag_value<I, S>(args: &mut I) -> Result<Option<fake::FakeClient>>
where
    I: Iterator<Item = S>,
    S: AsRef<str>,
{
    let Some(value) = args.next() else {
        bail!("--fake requires a mode ({})", fake::FakeClient::MODE_VALUES);
    };
    let value = value.as_ref();
    if value.is_empty() || value.starts_with('-') {
        bail!("--fake requires a mode ({})", fake::FakeClient::MODE_VALUES);
    }
    fake::FakeClient::parse_setting(value).ok_or_else(|| {
        anyhow!(
            "unknown --fake mode: {value} (expected {})",
            fake::FakeClient::MODE_VALUES
        )
    })
}

impl CliOptions {
    fn parse() -> Result<Self> {
        Self::parse_from(env::args().skip(1))
    }

    fn parse_from<I, S>(args: I) -> Result<Self>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut entry_mode = EntryMode::Tui;
        let mut json = false;
        let mut prompt: Option<String> = None;
        let mut fake_client: Option<Option<fake::FakeClient>> = None;
        let mut args = args.into_iter();

        while let Some(arg) = args.next() {
            match arg.as_ref() {
                "--cli" | "cli" | "repl" => {
                    entry_mode = EntryMode::Cli { prompt: None, json };
                }
                "--tui" | "tui" => {
                    if prompt.is_none() {
                        entry_mode = EntryMode::Tui;
                    }
                }
                "resume" => {
                    let Some(session_id) = args.next() else {
                        bail!("resume requires a session id");
                    };
                    let session_id = session_id.as_ref().to_string();
                    if session_id.is_empty() || session_id.starts_with('-') {
                        bail!("resume requires a session id");
                    }
                    if args.next().is_some() {
                        bail!("resume accepts exactly one session id");
                    }
                    entry_mode = EntryMode::Resume { session_id };
                    break;
                }
                "config" => {
                    let Some(subcommand) = args.next() else {
                        bail!("config requires a subcommand (validate)");
                    };
                    entry_mode = match subcommand.as_ref() {
                        "validate" => {
                            let path = args.next().map(|value| value.as_ref().to_string());
                            if args.next().is_some() {
                                bail!("config validate accepts at most one path argument");
                            }
                            EntryMode::ValidateConfig { path }
                        }
                        "schema" => {
                            let check = match args.next() {
                                None => false,
                                Some(value) if value.as_ref() == "check" => true,
                                Some(value) => {
                                    bail!("unknown config schema argument: {}", value.as_ref())
                                }
                            };
                            if args.next().is_some() {
                                bail!("config schema accepts at most one argument (check)");
                            }
                            EntryMode::GenerateSchema { check }
                        }
                        "update-models" => {
                            if args.next().is_some() {
                                bail!("config update-models accepts no arguments");
                            }
                            EntryMode::UpdateModels
                        }
                        other => bail!("unknown config subcommand: {other}"),
                    };
                    break;
                }
                "acp" => {
                    while let Some(flag) = args.next() {
                        match flag.as_ref() {
                            "--fake" => {
                                fake_client = Some(parse_fake_flag_value(&mut args)?);
                            }
                            other => bail!("unknown acp argument: {other}"),
                        }
                    }
                    entry_mode = EntryMode::Acp;
                    break;
                }
                subcommand @ ("serve" | "web") => {
                    let web_enabled = subcommand == "web";
                    let mut bind = None;
                    let mut token = None;
                    let mut public_url = None;
                    let mut open_browser = false;
                    while let Some(flag) = args.next() {
                        match flag.as_ref() {
                            "--bind" => {
                                let Some(val) = args.next() else {
                                    bail!("--bind requires a host:port value");
                                };
                                bind = Some(val.as_ref().to_string());
                            }
                            "--token" => {
                                let Some(val) = args.next() else {
                                    bail!("--token requires a value");
                                };
                                token = Some(val.as_ref().to_string());
                            }
                            "--public-url" => {
                                let Some(val) = args.next() else {
                                    bail!("--public-url requires a URL value");
                                };
                                public_url = Some(val.as_ref().to_string());
                            }
                            "--open" if web_enabled => {
                                open_browser = true;
                            }
                            other => bail!("unknown {subcommand} argument: {other}"),
                        }
                    }
                    entry_mode = EntryMode::Server(server::ServerCliOptions {
                        bind,
                        token,
                        public_url,
                        open_browser,
                        web_enabled,
                    });
                    break;
                }
                "--version" | "-V" | "version" => {
                    if args.next().is_some() {
                        bail!("version accepts no arguments");
                    }
                    entry_mode = EntryMode::Version;
                    break;
                }
                "--help" | "-h" | "help" => {
                    if args.next().is_some() {
                        bail!("help accepts no arguments");
                    }
                    entry_mode = EntryMode::Help;
                    break;
                }
                "update" => {
                    let check_only = match args.next() {
                        None => false,
                        Some(value) if value.as_ref() == "check" => true,
                        Some(value) => bail!("unknown update subcommand: {}", value.as_ref()),
                    };
                    if args.next().is_some() {
                        bail!("update accepts at most one subcommand (check)");
                    }
                    entry_mode = EntryMode::Update { check_only };
                    break;
                }
                "--json" => {
                    json = true;
                }
                "--prompt" | "-p" => {
                    let Some(value) = args.next() else {
                        bail!("{} requires a prompt value", arg.as_ref());
                    };
                    let value = value.as_ref();
                    if value.is_empty() || value.starts_with('-') {
                        bail!("{} requires a prompt value", arg.as_ref());
                    }
                    prompt = Some(value.to_string());
                }
                "--fake" => {
                    fake_client = Some(parse_fake_flag_value(&mut args)?);
                }
                value if value.starts_with('-') => bail!("unknown flag: {value}"),
                value => bail!("unknown argument: {value}"),
            }
        }

        if prompt.is_some() {
            match entry_mode {
                EntryMode::Tui | EntryMode::Cli { .. } => {
                    entry_mode = EntryMode::Cli {
                        prompt: prompt.clone(),
                        json,
                    };
                }
                _ => bail!("--prompt/-p cannot be combined with this subcommand"),
            }
        } else if matches!(entry_mode, EntryMode::Cli { .. }) {
            entry_mode = EntryMode::Cli { prompt: None, json };
        }

        if json
            && !matches!(
                entry_mode,
                EntryMode::Cli {
                    prompt: Some(_),
                    ..
                }
            )
        {
            bail!("--json requires --prompt/-p in one-shot mode");
        }

        if fake_client.is_some() && !entry_mode.supports_startup_fake() {
            bail!("--fake is only supported for new TUI, CLI, prompt, and ACP sessions");
        }

        Ok(Self {
            entry_mode,
            fake_client: fake_client.flatten(),
        })
    }
}

fn run_generate_schema(check: bool) -> Result<()> {
    configuration::generate_schema(std::path::Path::new(configuration::SCHEMA_FILE), check)
}

async fn run_update_models() -> Result<()> {
    use std::io::{IsTerminal, Write};

    let config_path = configuration::default_config_path()?;
    let directory = config_path
        .parent()
        .context("config directory missing")?
        .to_owned();
    let is_tty = std::io::stderr().is_terminal();
    let result = model::catalog::Catalog::update(&directory, |progress| {
        if !is_tty {
            return;
        }
        const BAR_WIDTH: usize = 20;
        let filled = progress
            .completed
            .saturating_mul(BAR_WIDTH)
            .checked_div(progress.total)
            .unwrap_or(0)
            .min(BAR_WIDTH);
        let bar = format!("{}{}", "█".repeat(filled), "░".repeat(BAR_WIDTH - filled));
        let mut stderr = std::io::stderr().lock();
        let _ = write!(
            stderr,
            "\r\x1b[2KUpdating model metadata [{bar}] {}/{} {}",
            progress.completed, progress.total, progress.item
        );
        let _ = stderr.flush();
    })
    .await;
    if is_tty {
        let mut stderr = std::io::stderr().lock();
        let _ = write!(stderr, "\r\x1b[2K");
        let _ = stderr.flush();
    }
    let count = result?;
    println!("Official model metadata updated ({count} models). Reload configuration to apply.");
    Ok(())
}

fn run_config_validate(path: Option<String>) -> Result<()> {
    let path = match path {
        Some(path) => std::path::PathBuf::from(path),
        None => configuration::default_config_path()?,
    };
    let report = configuration::validate_config_file(&path);
    if report.valid {
        println!("valid: {}", report.path);
        if let Some(provider) = &report.active_provider {
            println!("active_provider: {provider}");
        }
        if let Some(route) = &report.active_route {
            println!("active_route: {route}");
        }
        if let Some(mode) = &report.permission_mode {
            println!("permission_mode: {mode}");
        }
        if !report.providers.is_empty() {
            println!("providers: {}", report.providers.join(", "));
        }
        if !report.mcp_servers.is_empty() {
            println!("mcp: {}", report.mcp_servers.join(", "));
        }
        Ok(())
    } else {
        eprintln!("invalid: {}", report.path);
        if let Some(error) = &report.error {
            eprintln!("{error}");
        }
        std::process::exit(1);
    }
}

fn install_expert_route_factory(agent: &mut Agent, config: &AppConfig) -> Result<()> {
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
            .with_runtime_catalog(config.runtime_catalog.clone());
    agent.set_subagent_child_factory(Arc::new(factory));
    agent.historian_fallback_to_main = config.agents.historian.fallback_to_main;
    Ok(())
}

fn sync_agent_context_scope_from_recorder(
    agent: &mut Agent,
    recorder: &TranscriptRecorder,
) -> Result<()> {
    session::sync_agent_context_scope_from_recorder(agent, recorder)
}

fn configure_agent_runtime_snapshot_provider(
    agent: &mut Agent,
    recorder: &Arc<Mutex<TranscriptRecorder>>,
) {
    let runtime_recorder = Arc::clone(recorder);
    agent.set_runtime_snapshot_provider(Arc::new(move || {
        let recorder = runtime_recorder
            .lock()
            .map_err(|_| anyhow!("transcript recorder poisoned"))?;
        let records = read_records(recorder.path())?;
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

fn provider_api_key_env_var(provider_name: &str) -> String {
    configuration::provider_api_key_env_var(provider_name)
}

fn provider_api_key_hint(config: &AppConfig, provider_name: &str) -> String {
    format!(
        "Set [providers.{provider_name}.auth].credential in {} or set {} environment variable.",
        config.config_path.display(),
        provider_api_key_env_var(provider_name)
    )
}

#[cfg(test)]
#[path = "../tests/internal/main/tests.rs"]
mod tests;

const USAGE: &str = "\
letcode - a terminal coding agent

Usage:
  letcode                              Start the interactive TUI (default)
  letcode --cli | repl                 Start the line-based REPL
  letcode -p <PROMPT> [--json]         Run one prompt and exit
  letcode resume <SESSION_ID>          Resume a session in the TUI
  letcode acp                          Start the ACP server on stdio
  letcode web [--open]                 Serve the embedded Web/PWA UI
  letcode serve                        Serve the HTTP/SSE API
  letcode config validate [PATH]       Validate the configuration file
  letcode config schema [check]        Emit or verify the JSON schema
  letcode config update-models         Update official model metadata
  letcode update [check]               Check for updates, or install one

Flags:
  -p, --prompt <PROMPT>   Prompt for one-shot mode
      --json              Print the JSON result object (requires -p)
      --fake <MODE>       Initial request disguise (auto|codex|anthropic|antigravity|off)
  -V, --version           Print the version
  -h, --help              Print this help
";

fn init_tracing(log_path: &Path) -> TracingGuards {
    let log_file = match open_log_file(log_path) {
        Ok(log_file) => log_file,
        Err(err) => {
            eprintln!(
                "warning: failed to open log file {}: {}; tracing output will not be persisted",
                log_path.display(),
                err
            );
            return TracingGuards::default();
        }
    };

    let env_filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("letcode=info"));
    let (langfuse_provider, langfuse_status) = init_langfuse_provider();
    let langfuse_layer = langfuse_provider.as_ref().map(|provider| {
        let tracer = provider.tracer("letcode-langfuse");
        tracing_opentelemetry::layer()
            .with_tracer(tracer)
            .with_filter(filter::filter_fn(|metadata| {
                metadata.target() == langfuse_trace::TARGET
            }))
    });

    let fmt_layer = tracing_subscriber::fmt::layer()
        .with_writer(Mutex::new(log_file))
        .with_target(false)
        .with_ansi(false)
        .compact()
        .with_filter(env_filter);

    tracing_subscriber::registry()
        .with(fmt_layer)
        .with(langfuse_layer)
        .init();

    TracingGuards {
        _langfuse: langfuse_provider.map(|provider| LangfuseTracingGuard { provider }),
        langfuse_status,
    }
}

fn init_langfuse_provider() -> (Option<SdkTracerProvider>, LangfuseTracingStatus) {
    match langfuse_env_status() {
        LangfuseEnvStatus::Disabled => return (None, LangfuseTracingStatus::Disabled),
        LangfuseEnvStatus::MissingConfig(missing) => {
            return (None, LangfuseTracingStatus::MissingConfig(missing));
        }
        LangfuseEnvStatus::Ready => {}
    }

    let exporter = match ExporterBuilder::from_env()
        .map(|builder| builder.with_timeout(Duration::from_secs(30)))
        .and_then(|builder| builder.build())
    {
        Ok(exporter) => exporter,
        Err(err) => {
            eprintln!("warning: Langfuse tracing is enabled but could not initialize: {err}");
            return (None, LangfuseTracingStatus::InitializationFailed);
        }
    };

    (
        Some(
            SdkTracerProvider::builder()
                .with_resource(
                    Resource::builder()
                        .with_attributes([
                            KeyValue::new("service.name", "letcode"),
                            KeyValue::new("service.version", env!("CARGO_PKG_VERSION")),
                        ])
                        .build(),
                )
                .with_span_processor(BatchSpanProcessor::builder(exporter, Tokio).build())
                .build(),
        ),
        LangfuseTracingStatus::Enabled,
    )
}

pub(crate) fn env_flag_enabled(name: &str) -> bool {
    env::var(name)
        .map(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
        .unwrap_or(false)
}

fn langfuse_env_enabled() -> bool {
    env_flag_enabled("LETCODE_LANGFUSE_ENABLED")
}

fn langfuse_env_status() -> LangfuseEnvStatus {
    if !langfuse_env_enabled() {
        return LangfuseEnvStatus::Disabled;
    }

    let missing = [
        "LANGFUSE_PUBLIC_KEY",
        "LANGFUSE_SECRET_KEY",
        "LANGFUSE_HOST",
    ]
    .into_iter()
    .filter(|name| env_var_missing(name))
    .collect::<Vec<_>>();

    if missing.is_empty() {
        LangfuseEnvStatus::Ready
    } else {
        LangfuseEnvStatus::MissingConfig(missing)
    }
}

fn env_var_missing(name: &str) -> bool {
    env::var(name)
        .map(|value| value.trim().is_empty())
        .unwrap_or(true)
}

fn inspect_langfuse_tracing_status() -> LangfuseTracingStatus {
    match langfuse_env_status() {
        LangfuseEnvStatus::Disabled => LangfuseTracingStatus::Disabled,
        LangfuseEnvStatus::MissingConfig(missing) => LangfuseTracingStatus::MissingConfig(missing),
        LangfuseEnvStatus::Ready => LangfuseTracingStatus::InitializationFailed,
    }
}

fn langfuse_startup_toast(status: &LangfuseTracingStatus) -> Option<tui::StartupToast> {
    match status {
        LangfuseTracingStatus::Disabled | LangfuseTracingStatus::Enabled => None,
        LangfuseTracingStatus::MissingConfig(missing) => Some(tui::StartupToast::error(format!(
            "Langfuse missing: {}",
            missing
                .iter()
                .map(|name| short_langfuse_env_label(name))
                .collect::<Vec<_>>()
                .join("/")
        ))),
        LangfuseTracingStatus::InitializationFailed => {
            Some(tui::StartupToast::error("Langfuse init failed; check logs"))
        }
    }
}

fn short_langfuse_env_label(name: &str) -> &'static str {
    match name {
        "LANGFUSE_PUBLIC_KEY" => "public",
        "LANGFUSE_SECRET_KEY" => "secret",
        "LANGFUSE_HOST" => "host",
        _ => "config",
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum LangfuseEnvStatus {
    Disabled,
    MissingConfig(Vec<&'static str>),
    Ready,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum LangfuseTracingStatus {
    Disabled,
    Enabled,
    MissingConfig(Vec<&'static str>),
    InitializationFailed,
}

struct TracingGuards {
    _langfuse: Option<LangfuseTracingGuard>,
    langfuse_status: LangfuseTracingStatus,
}

impl Default for TracingGuards {
    fn default() -> Self {
        Self {
            _langfuse: None,
            langfuse_status: inspect_langfuse_tracing_status(),
        }
    }
}

struct LangfuseTracingGuard {
    provider: SdkTracerProvider,
}

impl Drop for LangfuseTracingGuard {
    fn drop(&mut self) {
        if let Err(err) = self.provider.shutdown() {
            eprintln!("warning: failed to flush Langfuse traces: {err}");
        }
    }
}

fn open_log_file(log_path: &Path) -> io::Result<std::fs::File> {
    if let Some(parent) = log_path.parent() {
        fs::create_dir_all(parent)?;
    }
    OpenOptions::new().create(true).append(true).open(log_path)
}
