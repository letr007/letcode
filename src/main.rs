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

#[cfg(test)]
use agent::{Agent, ConfiguredPrimaryRouteFactory, PrimaryRouteFactory as _};
use anyhow::{Context, Result, anyhow, bail};
use configuration::AppConfig;
use delegation::supported_agent_names;
use guidance::Guidance;
#[cfg(test)]
use indexmap::IndexMap;
use opentelemetry::KeyValue;
use opentelemetry::trace::TracerProvider as _;
use opentelemetry_langfuse::ExporterBuilder;
use opentelemetry_sdk::Resource;
use opentelemetry_sdk::runtime::Tokio;
use opentelemetry_sdk::trace::{
    SdkTracerProvider, span_processor_with_async_runtime::BatchSpanProcessor,
};
#[cfg(test)]
use session::{
    TranscriptRecorder, configure_agent_runtime_snapshot_provider, install_expert_route_factory,
    session_engine_config,
};
use std::env;
use std::fs::{self, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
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
        return server::run_worker(|config_dir| {
            let preferences = tui::preferences::TuiPreferences::load_from_dir(config_dir);
            (preferences.fast_mode_tier, preferences.fast_mode)
        })
        .await;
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

    session::set_sessions_dir(config.global.sessions_dir.clone());
    let workspace = Arc::new(Workspace::open(env::current_dir()?)?);
    let workspace_dir = workspace.root().to_owned();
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
                    config.global.sessions_dir.clone(),
                    initial_reasoning,
                    skill_registry.cards(),
                )
                .await?;
            }
        },
        EntryMode::Acp => {
            let settings = acp::SessionSettings::new(
                models
                    .into_iter()
                    .map(|model| {
                        acp::ModelSummary::new(
                            model.id,
                            model.label,
                            model
                                .reasoning
                                .efforts
                                .into_iter()
                                .map(Into::into)
                                .collect(),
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
                config.active_provider.clone(),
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
        None => ensure_installation_id(
            &config_dir,
            &mut tui::preferences::TuiPreferences::load_from_dir(&config_dir),
        )?,
    };
    server::run_supervisor(config_path, settings, installation_id).await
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
