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
pub(crate) mod model;
mod observability;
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

#[cfg(test)]
use agent::{Agent, ConfiguredPrimaryRouteFactory, PrimaryRouteFactory as _};
use anyhow::{Context, Result, anyhow};
use cli::{CliOptions, EntryMode, USAGE};
use configuration::AppConfig;
use delegation::supported_agent_names;
use guidance::Guidance;
#[cfg(test)]
use indexmap::IndexMap;
#[cfg(test)]
use session::{
    TranscriptRecorder, configure_agent_runtime_snapshot_provider, install_expert_route_factory,
    session_engine_config,
};
use std::env;
use std::path::{Path, PathBuf};
use std::sync::Arc;
#[cfg(test)]
use std::sync::Mutex;
use tui::runtime::{AvailableExpert, AvailableModel};
use workspace::Workspace;

#[tokio::main]
async fn main() -> Result<()> {
    if env::args().nth(1).as_deref() == Some("__workspace-worker") {
        return server::run_worker(fast_preferences).await;
    }
    let options = CliOptions::parse()?;
    dotenvy::dotenv().ok();
    match options.entry_mode {
        EntryMode::ValidateConfig { path } => return cli::run_config_validate(path),
        EntryMode::GenerateSchema { check } => return cli::run_generate_schema(check),
        EntryMode::UpdateModels => return cli::run_update_models().await,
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
    let configuration = configuration::Configuration::watch(config)?;
    let snapshot = configuration.snapshot();
    let config = Arc::clone(&snapshot.config);
    observability::init_tracing(&config.global.log_file);
    redact::install(&config.config_dir, &config.global.sessions_dir);

    let workspace = Arc::new(Workspace::open(env::current_dir()?)?);
    let guidance = Arc::new(Guidance::load(
        workspace,
        &config.config_dir,
        &config.memory,
    )?);
    let skill_registry = Arc::clone(&guidance.skills);
    let manager = session::SessionManager::new(
        Arc::clone(&guidance.workspace),
        config.global.sessions_dir.clone(),
    );
    let mut preferences = tui::preferences::TuiPreferences::load_from_dir(&config.config_dir);
    let installation_id = match config.fake.identity.installation_id.clone() {
        Some(declared) => declared,
        None => ensure_installation_id(&config.config_dir, &mut preferences)
            .map_err(|error| anyhow!("failed to persist fake installation id: {error}"))?,
    };
    if matches!(options.entry_mode, EntryMode::Acp) {
        let factory = manager.factory(
            configuration,
            guidance,
            installation_id,
            fast_preferences,
            false,
        );
        return acp::run(manager, factory, options.fake_client).await;
    }
    let startup = session::SessionStartup {
        snapshot,
        guidance,
        installation_id,
        fast_mode_tier: preferences.fast_mode_tier,
        fast_mode: preferences.fast_mode,
        follow_selection: true,
    };
    let session::StartedSession {
        engine,
        projection,
        reasoning_effort: initial_reasoning,
        models,
        ..
    } = manager.create(
        startup,
        session::settings::SessionInitialSettings {
            fake_client: options.fake_client.map(Some),
            ..Default::default()
        },
    )?;
    match options.entry_mode {
        EntryMode::Cli { prompt, json } => match prompt {
            Some(prompt) => cli::run_one_shot(engine, projection, prompt, json).await?,
            None => {
                cli::run_repl(
                    engine,
                    projection,
                    &config,
                    initial_reasoning,
                    skill_registry.cards(),
                )
                .await?;
            }
        },
        mode @ (EntryMode::Tui | EntryMode::Resume { .. }) => {
            let resume_session_id = match mode {
                EntryMode::Resume { session_id } => Some(session_id),
                _ => None,
            };
            tui::run_tui(
                engine,
                projection,
                &config,
                models
                    .iter()
                    .map(AvailableModel::from_catalog_entry)
                    .collect(),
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
                skill_registry.cards(),
                resume_session_id,
            )
            .await?;
        }
        EntryMode::Acp
        | EntryMode::Server(_)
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
    observability::init_tracing(&log_file);
    let settings = server::ResolvedServerSettings::resolve(cli, &server_config)?;
    let mut preferences = tui::preferences::TuiPreferences::load_from_dir(&config_dir);
    let installation_id = match installation_id {
        Some(id) => id,
        None => ensure_installation_id(&config_dir, &mut preferences)?,
    };
    let language = preferences
        .explicit_language()
        .unwrap_or_else(tui::i18n::system_language);
    server::run_supervisor(config_path, settings, installation_id, |startup| {
        cli::print_server_banner(startup, language);
    })
    .await
}

fn fast_preferences(config_dir: &Path) -> (Option<String>, bool) {
    let preferences = tui::preferences::TuiPreferences::load_from_dir(config_dir);
    (preferences.fast_mode_tier, preferences.fast_mode)
}

fn ensure_installation_id(
    config_dir: &Path,
    preferences: &mut tui::preferences::TuiPreferences,
) -> Result<String> {
    let id = preferences.ensure_fake_installation_id();
    tui::preferences::TuiPreferences::update_in_dir(config_dir, |prefs| {
        prefs.fake_installation_id = Some(id.clone());
    })?;
    Ok(id)
}

#[cfg(test)]
#[path = "../tests/internal/main/tests.rs"]
mod tests;
