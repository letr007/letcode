//! Line CLI / REPL frontend.
//!
//! Same boundary as TUI: submit [`SessionCommand`] through
//! [`SessionEngineIngress`], present [`SessionTransportEvent`] on stdout, and
//! submit permission and question responses by interaction id.

mod banner;
mod config;
mod options;
mod render;

pub(crate) use banner::print_server_banner;
pub(crate) use config::{run_config_validate, run_generate_schema, run_update_models};
pub(crate) use options::{CliOptions, EntryMode, USAGE};

use self::render::CliRenderer;
use crate::agent::request_builder::{ModelReasoningEffort, ModelRequestMetadata};
use crate::configuration::{AppConfig, ModelRoute};
use crate::frontend::command::{CommandIntent, ToolsDisplayMode, command_metadata, parse_command};
use crate::frontend::tui::i18n::{Language, Translator, system_language};
use crate::frontend::tui::preferences::TuiPreferences;
use crate::guidance::skills::SkillCard;
use crate::model::fake::FakeClient;
use crate::projection::user_content::{UserMessageContent, UserMessageSubmission};
use crate::session::permission::PermissionMode;
use crate::session::{ChildNavigation, SessionScope};
use crate::session::{
    InteractionId, PermissionRequestEvent, PermissionResponse, SessionCommand, SessionEngine,
    SessionEngineIngress, SessionEngineProjection, SessionManager, SessionTransportEvent,
};
use crate::tool::mcp::{McpServerCatalogEntry, McpServerStatus};
use crate::tool::{QuestionRequest, QuestionResponse};
use anyhow::{Result, anyhow, bail};
use indexmap::IndexMap;
use serde_json::json;
use std::io::{self, Write};
use std::path::Path;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use std::thread;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OutputMode {
    Streaming,
    FinalOnly,
}

#[derive(Debug, Clone)]
struct CliView {
    session_id: String,
    session_title: Option<String>,
    model_id: String,
    model_label: String,
    permission_mode_label: String,
    reasoning_effort: Option<ModelReasoningEffort>,
    redact_enabled: bool,
    fake_client: Option<FakeClient>,
    expert_allowed_models: IndexMap<String, Vec<String>>,
    expert_follow_main: std::collections::HashSet<String>,
    mcp_servers: IndexMap<String, McpServerCatalogEntry>,
}

impl CliView {
    fn from_projection(
        projection: SessionEngineProjection,
        reasoning_effort: Option<ModelReasoningEffort>,
    ) -> Self {
        Self {
            session_id: projection.session_id,
            session_title: projection.session_title,
            model_id: projection.model_id,
            model_label: projection.model_label,
            permission_mode_label: projection.permission_mode_label,
            reasoning_effort,
            redact_enabled: projection.redact_enabled,
            fake_client: projection.fake_client,
            expert_allowed_models: IndexMap::new(),
            expert_follow_main: Default::default(),
            mcp_servers: IndexMap::new(),
        }
    }

    fn load_settings(&mut self, config: &AppConfig) {
        self.expert_follow_main = config.agents.following_main();
        for agent_name in crate::configuration::supported_agent_names() {
            let allowed = config
                .agents
                .allowed_models_for(agent_name)
                .unwrap_or_default()
                .iter()
                .map(ModelRoute::display_name)
                .collect();
            self.expert_allowed_models
                .insert(agent_name.to_string(), allowed);
        }
        for (name, server) in &config.mcp {
            let status = if server.enabled {
                McpServerStatus::Offline {
                    message: "discovering".into(),
                }
            } else {
                McpServerStatus::Disabled
            };
            self.mcp_servers.insert(
                name.clone(),
                McpServerCatalogEntry {
                    name: name.clone(),
                    enabled: server.enabled,
                    status,
                },
            );
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CommandWait {
    UntilDone,
    UntilManualCompaction,
    UntilModelChanged,
    UntilFastMode,
    UntilHistoryLoaded,
    UntilSessionResumed,
    UntilSessionStarted,
    UntilSessionRenamed,
    UntilFakeClientChanged,
    UntilExpertModelsChanged,
    UntilMcpServerChanged,
    UntilHistoryMoved,
    UntilPermissionModeChanged,
    UntilReasoningEffortChanged,
}

struct TerminalInput {
    lines: std::sync::mpsc::Receiver<io::Result<String>>,
    ready: Arc<tokio::sync::Notify>,
}

impl TerminalInput {
    fn new() -> Self {
        let (sender, lines) = std::sync::mpsc::channel();
        let ready = Arc::new(tokio::sync::Notify::new());
        let notify = ready.clone();
        thread::spawn(move || {
            loop {
                let mut line = String::new();
                let result = match io::stdin().read_line(&mut line) {
                    Ok(_) => Ok(line),
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(error) => Err(error),
                };
                let finished = match &result {
                    Ok(line) => line.is_empty(),
                    Err(_) => true,
                };
                if sender.send(result).is_err() {
                    break;
                }
                notify.notify_one();
                if finished {
                    break;
                }
            }
        });
        Self { lines, ready }
    }

    async fn next_line(&self) -> Result<String> {
        loop {
            let ready = self.ready.notified();
            match self.lines.try_recv() {
                Ok(line) => return Ok(line?),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => return Ok(String::new()),
                Err(std::sync::mpsc::TryRecvError::Empty) => ready.await,
            }
        }
    }

    fn read_line(&self) -> Result<String> {
        Ok(self.lines.recv()??)
    }
}

pub async fn run_repl(
    mut engine: SessionEngine,
    projection: SessionEngineProjection,
    config: &AppConfig,
    initial_reasoning: Option<ModelReasoningEffort>,
    skill_cards: Vec<SkillCard>,
) -> Result<()> {
    let ingress = engine.take_ingress();
    let result = interactive_loop(
        &ingress,
        engine.take_event_egress().into_receiver(),
        projection,
        config,
        initial_reasoning,
        skill_cards,
    )
    .await;
    let _ = ingress.shutdown();
    result.and(engine.join().await)
}

async fn interactive_loop(
    ingress: &SessionEngineIngress,
    mut events: mpsc::UnboundedReceiver<SessionTransportEvent>,
    projection: SessionEngineProjection,
    config: &AppConfig,
    initial_reasoning: Option<ModelReasoningEffort>,
    skill_cards: Vec<SkillCard>,
) -> Result<()> {
    let mut view = CliView::from_projection(projection, initial_reasoning);
    view.load_settings(config);
    let input_reader = TerminalInput::new();
    let mut renderer = CliRenderer::new();
    let preferences = TuiPreferences::load_from_dir(&config.config_dir);
    renderer.set_language(
        preferences
            .explicit_language()
            .unwrap_or_else(system_language),
    );
    renderer.set_tools_display(preferences.tools_display);
    let mut compaction_pending = false;
    renderer.banner(&view.model_label, &view.session_id)?;

    loop {
        renderer.prompt()?;

        let input = loop {
            tokio::select! {
                line = input_reader.next_line() => break line?,
                event = events.recv() => {
                    let Some(event) = event else {
                        bail!("session engine event stream closed");
                    };
                    present_transport_event(
                        event, OutputMode::Streaming, ingress.manager(), &mut renderer,
                        &mut compaction_pending, &mut view, &mut String::new(),
                        &mut None, &mut Vec::new(), Some(&input_reader),
                    )?;
                }
                result = tokio::signal::ctrl_c() => {
                    result?;
                    renderer.clear_prompt_line()?;
                    renderer.prompt()?;
                }
            }
        };
        if input.is_empty() {
            break;
        }
        let input = input.trim();
        drain_ready_events(
            ingress.manager(),
            &mut events,
            &mut view,
            &mut renderer,
            &mut compaction_pending,
            &input_reader,
        )?;

        let t = renderer.translator();
        match parse_repl_command(input) {
            ReplCommand::Exit => break,
            ReplCommand::Empty => continue,
            ReplCommand::Help => print_repl_help(&t),
            ReplCommand::Language(value) => {
                let value = match value {
                    Some(value) => value,
                    None => {
                        println!(
                            "{}",
                            t.t_fmt(
                                "cli.language_current",
                                &[("language", renderer.language().id())]
                            )
                        );
                        println!("  1. English (en)\n  2. 简体中文 (zh-CN)");
                        print!("{}", t.t("cli.language_select"));
                        io::stdout().flush()?;
                        let value = input_reader.read_line()?;
                        if value.trim().is_empty() {
                            continue;
                        }
                        match value.trim() {
                            "1" => "en".to_string(),
                            "2" => "zh-CN".to_string(),
                            value => value.to_string(),
                        }
                    }
                };
                match change_cli_language(&mut renderer, &value, &config.config_dir) {
                    Ok(()) => println!(
                        "{}",
                        renderer.translator().t_fmt(
                            "cli.language_current",
                            &[("language", renderer.language().id())]
                        )
                    ),
                    Err(error) => println!("{error:#}"),
                }
            }
            ReplCommand::PermissionShow => {
                println!(
                    "{}",
                    t.t_fmt(
                        "cli.permission_show",
                        &[("mode", &view.permission_mode_label)]
                    )
                );
            }
            ReplCommand::PermissionSet(
                mode @ (PermissionMode::Safe | PermissionMode::Default | PermissionMode::Auto),
            ) => {
                let outcome = submit_and_wait(
                    ingress,
                    &mut events,
                    &mut view,
                    &mut renderer,
                    SessionCommand::SetPermissionMode(mode),
                    CommandWait::UntilPermissionModeChanged,
                    OutputMode::Streaming,
                    Some(&input_reader),
                )
                .await?;
                if outcome.error.is_none() {
                    println!(
                        "{}",
                        t.t_fmt("cli.permission_set", &[("mode", &mode.to_string())])
                    );
                }
            }
            ReplCommand::PermissionSet(PermissionMode::Yolo) => {
                print!("{}", t.t("cli.yolo_confirm"));
                io::stdout().flush()?;

                let confirm = input_reader.read_line()?;
                let confirm = confirm.trim().to_ascii_lowercase();

                if matches!(confirm.as_str(), "y" | "yes") {
                    let outcome = submit_and_wait(
                        ingress,
                        &mut events,
                        &mut view,
                        &mut renderer,
                        SessionCommand::SetPermissionMode(PermissionMode::Yolo),
                        CommandWait::UntilPermissionModeChanged,
                        OutputMode::Streaming,
                        Some(&input_reader),
                    )
                    .await?;
                    if outcome.error.is_none() {
                        println!("{}", t.t_fmt("cli.permission_set", &[("mode", "yolo")]));
                    }
                } else {
                    println!("{}", t.t("cli.yolo_cancelled"));
                }
            }
            ReplCommand::ModelShow => {
                println!(
                    "{}",
                    t.t_fmt(
                        "cli.model_current",
                        &[("label", &view.model_label), ("model", &view.model_id)]
                    )
                );
                println!("{}", t.t("cli.models_available"));
                for (provider_name, provider) in &config.providers {
                    for model_id in provider.models.keys() {
                        let route = crate::configuration::ModelRoute::new(provider_name, model_id);
                        println!(
                            "  {} ({})",
                            provider.model_label(model_id),
                            route.display_name()
                        );
                    }
                }
            }
            ReplCommand::SetFastMode(tier) => {
                submit_and_wait(
                    ingress,
                    &mut events,
                    &mut view,
                    &mut renderer,
                    SessionCommand::SetFastMode(tier),
                    CommandWait::UntilFastMode,
                    OutputMode::Streaming,
                    Some(&input_reader),
                )
                .await?;
            }
            ReplCommand::ToggleFastMode => {
                submit_and_wait(
                    ingress,
                    &mut events,
                    &mut view,
                    &mut renderer,
                    SessionCommand::ToggleFastMode,
                    CommandWait::UntilFastMode,
                    OutputMode::Streaming,
                    Some(&input_reader),
                )
                .await?;
            }
            ReplCommand::ModelSet(model_id) => {
                let route = parse_model_route(config, &model_id);
                let Ok(provider) = config.resolve_route(&route) else {
                    println!("{}", t.t_fmt("cli.model_unknown", &[("model", &model_id)]));
                    println!("{}", t.t("cli.models_available"));
                    for (provider_name, provider) in &config.providers {
                        for available_model_id in provider.models.keys() {
                            let available_route = crate::configuration::ModelRoute::new(
                                provider_name,
                                available_model_id,
                            );
                            println!(
                                "  {} ({})",
                                provider.model_label(available_model_id),
                                available_route.display_name()
                            );
                        }
                    }
                    continue;
                };
                let label = provider.model_label(&route.model);
                let route_display_name = route.display_name();
                submit_and_wait(
                    ingress,
                    &mut events,
                    &mut view,
                    &mut renderer,
                    SessionCommand::SetModel(route_display_name.clone()),
                    CommandWait::UntilModelChanged,
                    OutputMode::Streaming,
                    Some(&input_reader),
                )
                .await?;
                if view.model_id == route_display_name {
                    view.model_label = label.clone();
                    println!(
                        "{}",
                        t.t_fmt(
                            "cli.model_set",
                            &[("label", &label), ("model", &route_display_name)]
                        )
                    );
                }
            }
            ReplCommand::Sessions => print_sessions(ingress.manager(), &t)?,
            ReplCommand::ResumeShow => {
                print_sessions(ingress.manager(), &t)?;
                println!("{}", t.t("cli.resume_hint"));
            }
            ReplCommand::Resume(session_id) => {
                submit_and_wait(
                    ingress,
                    &mut events,
                    &mut view,
                    &mut renderer,
                    SessionCommand::ResumeSession(session_id),
                    CommandWait::UntilSessionResumed,
                    OutputMode::Streaming,
                    Some(&input_reader),
                )
                .await?;
            }
            ReplCommand::ReasoningShow => {
                let choices = model_metadata(config, &view.model_id)
                    .as_ref()
                    .map(reasoning_effort_choices)
                    .unwrap_or_else(|| "off".into());
                println!(
                    "{}",
                    t.t_fmt(
                        "cli.reasoning_show",
                        &[
                            (
                                "effort",
                                &reasoning_effort_status_label(view.reasoning_effort.clone())
                            ),
                            ("choices", &choices)
                        ]
                    )
                );
            }
            ReplCommand::ReasoningSet(effort) => {
                let outcome = submit_and_wait(
                    ingress,
                    &mut events,
                    &mut view,
                    &mut renderer,
                    SessionCommand::SetReasoningEffort(effort.clone()),
                    CommandWait::UntilReasoningEffortChanged,
                    OutputMode::Streaming,
                    Some(&input_reader),
                )
                .await?;
                if outcome.error.is_some() || !outcome.notices.is_empty() {
                    continue;
                }
                println!(
                    "{}",
                    t.t_fmt(
                        "cli.reasoning_set",
                        &[("effort", &reasoning_effort_status_label(Some(effort)))]
                    )
                );
            }
            ReplCommand::Compact => {
                submit_and_wait(
                    ingress,
                    &mut events,
                    &mut view,
                    &mut renderer,
                    SessionCommand::Compact,
                    CommandWait::UntilManualCompaction,
                    OutputMode::Streaming,
                    Some(&input_reader),
                )
                .await?;
            }
            ReplCommand::ShowHistoryTree => {
                submit_and_wait(
                    ingress,
                    &mut events,
                    &mut view,
                    &mut renderer,
                    SessionCommand::ShowHistoryTree,
                    CommandWait::UntilHistoryLoaded,
                    OutputMode::Streaming,
                    Some(&input_reader),
                )
                .await?;
            }
            ReplCommand::RenamePrompt => {
                print!("{}", t.t("cli.title_prompt"));
                io::stdout().flush()?;
                let title = input_reader.read_line()?;
                let title = title.trim();
                if title.is_empty() {
                    println!("{}", t.t("cli.rename_cancelled"));
                    continue;
                }
                submit_and_wait(
                    ingress,
                    &mut events,
                    &mut view,
                    &mut renderer,
                    SessionCommand::RenameSession(title.to_string()),
                    CommandWait::UntilSessionRenamed,
                    OutputMode::Streaming,
                    Some(&input_reader),
                )
                .await?;
                print_session_title(&view, &t);
            }
            ReplCommand::Rename(title) => {
                submit_and_wait(
                    ingress,
                    &mut events,
                    &mut view,
                    &mut renderer,
                    SessionCommand::RenameSession(title),
                    CommandWait::UntilSessionRenamed,
                    OutputMode::Streaming,
                    Some(&input_reader),
                )
                .await?;
                print_session_title(&view, &t);
            }
            ReplCommand::Undo => {
                submit_and_wait(
                    ingress,
                    &mut events,
                    &mut view,
                    &mut renderer,
                    SessionCommand::Undo,
                    CommandWait::UntilHistoryMoved,
                    OutputMode::Streaming,
                    Some(&input_reader),
                )
                .await?;
            }
            ReplCommand::Redo => {
                submit_and_wait(
                    ingress,
                    &mut events,
                    &mut view,
                    &mut renderer,
                    SessionCommand::Redo,
                    CommandWait::UntilHistoryMoved,
                    OutputMode::Streaming,
                    Some(&input_reader),
                )
                .await?;
            }
            ReplCommand::FakeShow => {
                println!(
                    "{}",
                    t.t_fmt(
                        "cli.fake_current",
                        &[("client", fake_client_label(view.fake_client))]
                    )
                );
                println!("{}", t.t("cli.fake_choices"));
            }
            ReplCommand::FakeSet(client) => {
                submit_and_wait(
                    ingress,
                    &mut events,
                    &mut view,
                    &mut renderer,
                    SessionCommand::SetFakeClient(client),
                    CommandWait::UntilFakeClientChanged,
                    OutputMode::Streaming,
                    Some(&input_reader),
                )
                .await?;
                println!(
                    "{}",
                    t.t_fmt(
                        "cli.fake_current",
                        &[("client", fake_client_label(view.fake_client))]
                    )
                );
            }
            ReplCommand::ToolsShow => {
                println!(
                    "{}",
                    t.t_fmt(
                        "cli.tools_current",
                        &[("mode", renderer.tools_display().as_str())]
                    )
                );
                println!("{}", t.t("cli.tools_choices"));
            }
            ReplCommand::ToolsSet(mode) => {
                renderer.set_tools_display(mode);
                if let Err(error) = TuiPreferences::update_in_dir(&config.config_dir, |prefs| {
                    prefs.tools_display = mode;
                }) {
                    println!(
                        "{}",
                        t.t_fmt(
                            "cli.preference_save_failed",
                            &[("error", &format!("{error:#}"))]
                        )
                    );
                }
                println!(
                    "{}",
                    t.t_fmt("cli.tools_current", &[("mode", mode.as_str())])
                );
            }
            ReplCommand::AgentsShow => {
                let experts = crate::configuration::supported_agent_names().collect::<Vec<_>>();
                if experts.is_empty() {
                    println!("{}", t.t("cli.no_experts"));
                    continue;
                }
                println!("{}", t.t("cli.expert_models"));
                for (index, name) in experts.iter().enumerate() {
                    let allowed = view
                        .expert_allowed_models
                        .get(*name)
                        .map(Vec::as_slice)
                        .unwrap_or(&[]);
                    println!(
                        "  {}. {name}  {}",
                        index + 1,
                        if view.expert_follow_main.contains(*name) {
                            t.t("ui.follow_main")
                        } else {
                            expert_summary(config, name, allowed, &t)
                        }
                    );
                }
                print!("{}", t.t("cli.expert_select"));
                io::stdout().flush()?;
                let selection = input_reader.read_line()?;
                let Some(index) = parse_index_selection(selection.trim(), experts.len()) else {
                    continue;
                };
                let agent_name = experts[index].to_string();
                let routes = model_routes(config);
                let allowed = view
                    .expert_allowed_models
                    .get(&agent_name)
                    .cloned()
                    .unwrap_or_default();
                println!("{}", t.t("cli.models_available"));
                let follows = view.expert_follow_main.contains(&agent_name);
                println!(
                    "  {} 0. {}",
                    if follows { "*" } else { " " },
                    t.t("ui.follow_main")
                );
                for (index, (route, label)) in routes.iter().enumerate() {
                    let marker = if !follows && allowed.iter().any(|allowed| allowed == route) {
                        "*"
                    } else {
                        " "
                    };
                    println!("  {marker} {}. {label}", index + 1);
                }
                print!(
                    "{}",
                    t.t_fmt("cli.expert_models_select", &[("agent", &agent_name)])
                );
                io::stdout().flush()?;
                let selection = input_reader.read_line()?;
                let (model_ids, follow_main) = if selection.trim() == "0" {
                    (allowed, Some(!follows))
                } else {
                    let Some(indices) = parse_index_list(selection.trim(), routes.len()) else {
                        println!("{}", t.t("cli.invalid_selection"));
                        continue;
                    };
                    (
                        indices
                            .into_iter()
                            .map(|index| routes[index].0.clone())
                            .collect(),
                        follows.then_some(false),
                    )
                };
                submit_and_wait(
                    ingress,
                    &mut events,
                    &mut view,
                    &mut renderer,
                    SessionCommand::SetExpertAllowedModels {
                        agent_name: agent_name.clone(),
                        model_ids,
                        fallback_to_main: None,
                        follow_main,
                    },
                    CommandWait::UntilExpertModelsChanged,
                    OutputMode::Streaming,
                    Some(&input_reader),
                )
                .await?;
                let allowed = view
                    .expert_allowed_models
                    .get(&agent_name)
                    .cloned()
                    .unwrap_or_default();
                println!(
                    "{}",
                    t.t_fmt(
                        "cli.expert_set",
                        &[
                            ("agent", &agent_name),
                            (
                                "models",
                                &if view.expert_follow_main.contains(&agent_name) {
                                    t.t("ui.follow_main")
                                } else if allowed.is_empty() {
                                    t.t("cli.default_route")
                                } else {
                                    allowed.join(", ")
                                }
                            )
                        ]
                    )
                );
            }
            ReplCommand::McpShow => {
                if view.mcp_servers.is_empty() {
                    println!("{}", t.t("cli.no_mcp"));
                    continue;
                }
                println!("{}", t.t("cli.mcp_servers"));
                for (index, (name, server)) in view.mcp_servers.iter().enumerate() {
                    println!("  {}. {}", index + 1, mcp_line(name, server, &t));
                }
                print!("{}", t.t("cli.mcp_select"));
                io::stdout().flush()?;
                let selection = input_reader.read_line()?;
                let Some(index) = parse_index_selection(selection.trim(), view.mcp_servers.len())
                else {
                    continue;
                };
                let Some((name, _)) = view.mcp_servers.get_index(index) else {
                    continue;
                };
                let name = name.clone();
                let was_enabled = view.mcp_servers.get(&name).map(|server| server.enabled);
                println!("{}", t.t_fmt("cli.mcp_updating", &[("name", &name)]));
                io::stdout().flush()?;
                submit_and_wait(
                    ingress,
                    &mut events,
                    &mut view,
                    &mut renderer,
                    SessionCommand::ToggleMcpServer(name.clone()),
                    CommandWait::UntilMcpServerChanged,
                    OutputMode::Streaming,
                    Some(&input_reader),
                )
                .await?;
                if let Some(server) = view.mcp_servers.get(&name)
                    && Some(server.enabled) != was_enabled
                {
                    println!("{}", mcp_line(&name, server, &t));
                }
            }
            ReplCommand::SkillsShow => {
                if skill_cards.is_empty() {
                    println!("{}", t.t("cli.no_skills"));
                } else {
                    println!("{}", t.t("cli.skills"));
                    for card in &skill_cards {
                        println!("  {}  {}", card.name, card.location);
                        if !card.description.is_empty() {
                            println!("    {}", card.description);
                        }
                    }
                }
            }
            ReplCommand::ToggleRedact => {
                match crate::configuration::toggle_redact_switch(&config.config_path) {
                    Ok(enabled) => {
                        println!(
                            "{}",
                            t.t(if enabled {
                                "runtime.redact_saved_on"
                            } else {
                                "runtime.redact_saved_off"
                            })
                        )
                    }
                    Err(error) => println!(
                        "{}",
                        t.t_fmt(
                            "runtime.redact_switch_failed",
                            &[("error", &format!("{error:#}"))]
                        )
                    ),
                }
            }
            ReplCommand::ConfigShow => {
                println!(
                    "{}",
                    t.t_fmt(
                        "cli.config_path",
                        &[("path", &config.config_path.display().to_string())]
                    )
                );
                println!(
                    "{}",
                    t.t_fmt(
                        "cli.config_provider",
                        &[("provider", &config.active_provider)]
                    )
                );
                println!(
                    "{}",
                    t.t_fmt(
                        "cli.model_current",
                        &[("label", &view.model_label), ("model", &view.model_id)]
                    )
                );
                println!(
                    "{}",
                    t.t_fmt(
                        "cli.config_permission",
                        &[("mode", &view.permission_mode_label)]
                    )
                );
                println!(
                    "{}",
                    t.t_fmt("cli.config_session", &[("session", &view.session_id)])
                );
                if let Some(title) = &view.session_title {
                    println!("{}", t.t_fmt("cli.session_title", &[("title", title)]));
                }
                println!(
                    "{}",
                    t.t_fmt(
                        "cli.config_sessions",
                        &[(
                            "path",
                            &ingress.manager().sessions_dir().display().to_string()
                        )]
                    )
                );
                println!(
                    "{}",
                    t.t_fmt(
                        "cli.config_mcp",
                        &[
                            ("count", &config.mcp.len().to_string()),
                            (
                                "enabled",
                                &config
                                    .mcp
                                    .values()
                                    .filter(|server| server.enabled)
                                    .count()
                                    .to_string()
                            )
                        ]
                    )
                );
                println!(
                    "{}",
                    t.t_fmt(
                        "cli.config_redact",
                        &[("state", if view.redact_enabled { "on" } else { "off" })]
                    )
                );
            }
            ReplCommand::ChildList => match ingress.manager().members(&view.session_id) {
                Ok(members) => {
                    println!(
                        "{}",
                        t.t_fmt("cli.root_session", &[("session", &view.session_id)])
                    );
                    if members.is_empty() {
                        println!("{}", t.t("cli.no_children"));
                    }
                    for member in members {
                        println!(
                            "#{} {} {} {}",
                            member.pool_ordinal,
                            member.agent_name,
                            member.status,
                            member.child_session_id
                        );
                    }
                }
                Err(error) => println!(
                    "{}",
                    t.t_fmt("cli.children_failed", &[("error", &format!("{error:#}"))])
                ),
            },
            ReplCommand::Invalid(error) => {
                println!("{}", error.render_with(|key, args| { t.t_fmt(key, args) }));
            }
            ReplCommand::NewSession => {
                submit_and_wait(
                    ingress,
                    &mut events,
                    &mut view,
                    &mut renderer,
                    SessionCommand::NewSession,
                    CommandWait::UntilSessionStarted,
                    OutputMode::Streaming,
                    Some(&input_reader),
                )
                .await?;
            }
            ReplCommand::Unsupported(message) => {
                println!("{}", t.t(&message));
            }
            ReplCommand::Shell(command) => {
                run_user_shell(
                    ingress,
                    &mut events,
                    &mut renderer,
                    &mut view,
                    &command,
                    &input_reader,
                )
                .await?;
            }
            ReplCommand::ShellPrompt => {
                run_shell_mode(
                    ingress,
                    &mut events,
                    &mut renderer,
                    &mut view,
                    &input_reader,
                )
                .await?;
            }
            ReplCommand::Prompt(input) => {
                let submission = UserMessageSubmission::new(
                    next_submission_id(),
                    UserMessageContent::new(input, Vec::new()),
                );
                let outcome = submit_and_wait(
                    ingress,
                    &mut events,
                    &mut view,
                    &mut renderer,
                    SessionCommand::SubmitPrompt(submission),
                    CommandWait::UntilDone,
                    OutputMode::Streaming,
                    Some(&input_reader),
                )
                .await?;
                if let Some(error) = outcome.error {
                    return Err(anyhow!(error));
                }
            }
        }
    }

    renderer.stop_activity()?;
    Ok(())
}

pub async fn run_one_shot(
    mut engine: SessionEngine,
    projection: SessionEngineProjection,
    prompt: String,
    json_output: bool,
) -> Result<()> {
    let ingress = engine.take_ingress();
    let mut events = engine.take_event_egress().into_receiver();
    let mut view = CliView::from_projection(projection, None);
    let mut renderer = CliRenderer::new();
    let started_at = Instant::now();

    let submission = UserMessageSubmission::new(
        next_submission_id(),
        UserMessageContent::new(prompt, Vec::new()),
    );
    let outcome = submit_and_wait(
        &ingress,
        &mut events,
        &mut view,
        &mut renderer,
        SessionCommand::SubmitPrompt(submission),
        CommandWait::UntilDone,
        OutputMode::FinalOnly,
        None,
    )
    .await;
    let duration_ms = started_at.elapsed().as_millis();

    let _ = ingress.shutdown();
    let join_result = engine.join().await;

    match outcome {
        Ok(result) => {
            if let Some(error) = result.error {
                print_one_shot_error(&view, json_output, duration_ms, &error)?;
                let _ = join_result;
                return Err(anyhow!(error));
            }
            if json_output {
                println!(
                    "{}",
                    json!({
                        "ok": true,
                        "model": view.model_id,
                        "session_id": view.session_id,
                        "response": result.assistant,
                        "duration_ms": duration_ms,
                    })
                );
            } else {
                print!("{}", result.assistant);
                io::stdout().flush()?;
            }
            join_result?;
            Ok(())
        }
        Err(err) => {
            print_one_shot_error(&view, json_output, duration_ms, &format!("{err:#}"))?;
            let _ = join_result;
            Err(err)
        }
    }
}

struct WaitOutcome {
    assistant: String,
    error: Option<String>,
    notices: Vec<String>,
}

async fn submit_and_wait(
    ingress: &SessionEngineIngress,
    events: &mut mpsc::UnboundedReceiver<SessionTransportEvent>,
    view: &mut CliView,
    renderer: &mut CliRenderer,
    command: SessionCommand,
    wait: CommandWait,
    output_mode: OutputMode,
    input: Option<&TerminalInput>,
) -> Result<WaitOutcome> {
    let submission_id = match &command {
        SessionCommand::SubmitPrompt(prompt) => Some(prompt.id.clone()),
        _ => None,
    };
    ingress
        .submit(command)
        .map_err(|_| anyhow!("session engine command ingress closed"))?;
    let interactive = matches!(output_mode, OutputMode::Streaming);
    let waiting = wait_for_command(
        ingress.manager(),
        events,
        view,
        renderer,
        wait,
        output_mode,
        submission_id.as_deref(),
        input,
    );
    tokio::pin!(waiting);
    let mut interrupt_sent = false;
    loop {
        tokio::select! {
            outcome = &mut waiting => return outcome,
            result = tokio::signal::ctrl_c(), if interactive && !interrupt_sent => {
                result?;
                ingress
                    .submit(SessionCommand::Interrupt)
                    .map_err(|_| anyhow!("session engine command ingress closed"))?;
                interrupt_sent = true;
            }
        }
    }
}

async fn wait_for_command(
    manager: &SessionManager,
    events: &mut mpsc::UnboundedReceiver<SessionTransportEvent>,
    view: &mut CliView,
    renderer: &mut CliRenderer,
    wait: CommandWait,
    output_mode: OutputMode,
    submission_id: Option<&str>,
    input: Option<&TerminalInput>,
) -> Result<WaitOutcome> {
    let mut accepted = submission_id.is_none() && wait != CommandWait::UntilManualCompaction;
    let mut compaction_pending = false;
    let mut assistant = String::new();
    let mut error = None;
    let mut notices = Vec::new();

    loop {
        let event = match events.recv().await {
            Some(event) => event,
            None => bail!("session engine event stream closed"),
        };

        match &event {
            SessionTransportEvent::QueuedPromptAccepted { prompt } if submission_id.is_some() => {
                accepted = submission_id == Some(prompt.id.as_str());
            }
            SessionTransportEvent::ManualCompactionStarted
                if wait == CommandWait::UntilManualCompaction =>
            {
                accepted = true;
            }
            _ => {}
        }
        let mut other_assistant = String::new();
        let mut other_error = None;
        let mut other_notices = Vec::new();
        let marker = present_transport_event(
            event,
            output_mode,
            manager,
            renderer,
            &mut compaction_pending,
            view,
            if accepted {
                &mut assistant
            } else {
                &mut other_assistant
            },
            if accepted {
                &mut error
            } else {
                &mut other_error
            },
            if accepted {
                &mut notices
            } else {
                &mut other_notices
            },
            input,
        )?;

        let done = match wait {
            CommandWait::UntilDone => accepted && marker.done,
            CommandWait::UntilManualCompaction => {
                accepted && (marker.done || marker.error || marker.notice)
            }
            CommandWait::UntilModelChanged => marker.model_changed || marker.error,
            CommandWait::UntilFastMode => marker.fast_mode || marker.notice || marker.error,
            CommandWait::UntilHistoryLoaded => marker.history_loaded || marker.error,
            CommandWait::UntilSessionResumed => {
                marker.session_resumed || marker.error || marker.notice
            }
            CommandWait::UntilSessionStarted => {
                marker.session_started || marker.error || marker.notice
            }
            CommandWait::UntilSessionRenamed => {
                marker.session_title_changed || marker.error || marker.notice
            }
            CommandWait::UntilFakeClientChanged => {
                marker.fake_client_changed || marker.error || marker.notice
            }
            CommandWait::UntilExpertModelsChanged => {
                marker.expert_models_changed || marker.error || marker.notice
            }
            CommandWait::UntilMcpServerChanged => {
                marker.mcp_server_changed || marker.error || marker.notice
            }
            CommandWait::UntilHistoryMoved => {
                marker.session_resumed || marker.error || marker.notice
            }
            CommandWait::UntilPermissionModeChanged => {
                marker.permission_mode_changed || marker.error
            }
            CommandWait::UntilReasoningEffortChanged => {
                marker.reasoning_effort_changed || marker.error || marker.notice
            }
        };
        if done {
            // Model switch may emit a follow-up missing-key Error after ModelChanged.
            if matches!(wait, CommandWait::UntilModelChanged) && marker.model_changed {
                drain_brief(
                    events,
                    output_mode,
                    manager,
                    view,
                    renderer,
                    &mut assistant,
                    &mut error,
                    &mut notices,
                    input,
                )
                .await?;
            }
            break;
        }
    }

    renderer.stop_activity()?;
    Ok(WaitOutcome {
        assistant,
        error,
        notices,
    })
}

async fn drain_brief(
    events: &mut mpsc::UnboundedReceiver<SessionTransportEvent>,
    output_mode: OutputMode,
    manager: &SessionManager,
    view: &mut CliView,
    renderer: &mut CliRenderer,
    assistant: &mut String,
    error: &mut Option<String>,
    notices: &mut Vec<String>,
    input: Option<&TerminalInput>,
) -> Result<()> {
    let mut compaction_pending = false;
    let deadline = Instant::now() + Duration::from_millis(80);
    while Instant::now() < deadline {
        match tokio::time::timeout(
            deadline.saturating_duration_since(Instant::now()),
            events.recv(),
        )
        .await
        {
            Ok(Some(event)) => {
                let _ = present_transport_event(
                    event,
                    output_mode,
                    manager,
                    renderer,
                    &mut compaction_pending,
                    view,
                    assistant,
                    error,
                    notices,
                    input,
                )?;
            }
            Ok(None) | Err(_) => break,
        }
    }
    renderer.stop_activity()?;
    Ok(())
}

#[derive(Default)]
struct EventMarker {
    done: bool,
    error: bool,
    notice: bool,
    model_changed: bool,
    fast_mode: bool,
    history_loaded: bool,
    session_resumed: bool,
    session_started: bool,
    session_title_changed: bool,
    fake_client_changed: bool,
    expert_models_changed: bool,
    mcp_server_changed: bool,
    permission_mode_changed: bool,
    reasoning_effort_changed: bool,
    shell_rejected: Option<String>,
    shell_finished: Option<String>,
}

fn present_transport_event(
    event: SessionTransportEvent,
    output_mode: OutputMode,
    manager: &SessionManager,
    renderer: &mut CliRenderer,
    compaction_pending: &mut bool,
    view: &mut CliView,
    assistant: &mut String,
    last_error: &mut Option<String>,
    notices: &mut Vec<String>,
    input: Option<&TerminalInput>,
) -> Result<EventMarker> {
    let mut marker = EventMarker::default();
    let streaming = matches!(output_mode, OutputMode::Streaming);
    let t = renderer.translator();
    match event {
        SessionTransportEvent::TurnStarted if streaming => {
            renderer.turn_started()?;
        }
        SessionTransportEvent::AssistantDelta(delta) => {
            assistant.push_str(&delta.delta);
            if streaming {
                renderer.begin_assistant()?;
                renderer.write_assistant(&delta.delta)?;
            }
        }
        SessionTransportEvent::AssistantDone { .. } if streaming => {
            renderer.finish_assistant()?;
        }
        SessionTransportEvent::ToolStarted(tool) if streaming => {
            renderer.tool_started(&tool.call_id, &tool.summary)?;
        }
        SessionTransportEvent::ToolOutputDelta(delta) if streaming => {
            renderer.tool_output(&delta.call_id, delta.stream, &delta.chunk)?;
        }
        SessionTransportEvent::ToolFinished(tool) if streaming => {
            renderer.tool_finished(&tool.call_id, &tool.summary, tool.outcome)?;
        }
        SessionTransportEvent::ToolCancelled(tool) if streaming => {
            renderer.tool_cancelled(&tool.call_id, &tool.name)?;
        }
        SessionTransportEvent::UserShellRejected { id, error, .. } => {
            marker.shell_rejected = Some(id);
            if streaming {
                renderer.error(&error)?;
            }
        }
        SessionTransportEvent::UserShellOutput { chunk, .. } if streaming => {
            renderer.write_assistant(&chunk)?;
        }
        SessionTransportEvent::UserShellFinished { id, result, .. } => {
            marker.shell_finished = Some(id);
            if streaming {
                renderer.finish_assistant()?;
                let t = renderer.translator();
                match result {
                    Ok(output) if output.cancelled => {
                        renderer.warning(&t.t("status.cancelled"))?;
                    }
                    Ok(output) => match output.exit_code {
                        Some(code) => renderer.line(&format!("exit {code}"))?,
                        None => renderer.warning("terminated by signal")?,
                    },
                    Err(error) => renderer.error(&error)?,
                }
            }
        }
        SessionTransportEvent::CompactionStarted if streaming => {
            renderer.mark_turn_active();
            if let Some(message) =
                cli_compaction_lifecycle_message(compaction_pending, CompactionSignal::Started, &t)
            {
                renderer.notice(&message)?;
            }
        }
        SessionTransportEvent::CompactionNoProgress { blockers } => {
            if streaming
                && let Some(message) = cli_compaction_lifecycle_message(
                    compaction_pending,
                    CompactionSignal::NoProgress { blockers },
                    &t,
                )
            {
                renderer.warning(&message)?;
            }
        }
        SessionTransportEvent::CompactionFailed => {
            let _ =
                cli_compaction_lifecycle_message(compaction_pending, CompactionSignal::Failed, &t);
        }
        SessionTransportEvent::CompactionCommitted { .. } => {
            if streaming
                && let Some(message) = cli_compaction_lifecycle_message(
                    compaction_pending,
                    CompactionSignal::Committed,
                    &t,
                )
            {
                renderer.notice(&message)?;
            }
        }
        SessionTransportEvent::Notice(notice) => {
            marker.notice = true;
            let message = if streaming {
                notice
                    .message_id
                    .and_then(|id| t.lookup_fmt(id.key(), &notice.args))
                    .unwrap_or(notice.message)
            } else {
                notice.message
            };
            notices.push(message.clone());
            if streaming {
                renderer.notice(&message)?;
            }
        }
        SessionTransportEvent::ProcessIssue(issue) if streaming => {
            let message = issue
                .message_id
                .and_then(|id| t.lookup(id.key()))
                .unwrap_or(issue.message);
            renderer.warning(&message)?;
        }
        SessionTransportEvent::Error(mut err) => {
            marker.error = true;
            if streaming {
                if let Some(failure) = err.model_failure {
                    let diagnostic = err.message;
                    err.message = t.model_failure_message(failure);
                    err.details = Some(match err.details {
                        Some(details) => format!("{diagnostic}\n{details}"),
                        None => diagnostic,
                    });
                } else if let Some(message) = err
                    .message_id
                    .and_then(|id| t.lookup_fmt(id.key(), &err.args))
                {
                    err.message = message;
                }
            }
            let rendered = match err.details.as_deref() {
                Some(details) if !details.is_empty() => {
                    if streaming {
                        t.t_fmt(
                            "cli.error_details",
                            &[("message", &err.message), ("details", details)],
                        )
                    } else {
                        format!("{}\n\nProvider response:\n{}", err.message, details)
                    }
                }
                _ => err.message.clone(),
            };
            *last_error = Some(rendered.clone());
            if streaming {
                renderer.error(&rendered)?;
            }
        }
        SessionTransportEvent::TokenUsage(usage) if streaming => {
            renderer.record_usage(
                usage.used_tokens,
                usage.context_window_tokens,
                usage.input_tokens,
                usage.output_tokens,
            );
        }
        SessionTransportEvent::RetryScheduled(retry) if streaming => {
            renderer.retry_scheduled(&retry)?;
        }
        SessionTransportEvent::RetryStarted(_) if streaming => {
            renderer.retry_started()?;
        }
        SessionTransportEvent::Done => {
            marker.done = true;
        }
        SessionTransportEvent::TurnFinished { outcome } => {
            if streaming {
                renderer.finish_turn(Some(outcome))?;
            }
            marker.done = true;
        }
        SessionTransportEvent::FastModeChanged { .. } => {
            marker.fast_mode = true;
        }
        SessionTransportEvent::ModelChanged {
            model_id,
            reasoning_effort,
            ..
        } => {
            marker.model_changed = true;
            view.model_id = model_id;
            view.reasoning_effort = reasoning_effort;
        }
        SessionTransportEvent::SettingChangeFailed { .. } => {}
        SessionTransportEvent::PermissionModeChanged { mode } => {
            marker.permission_mode_changed = true;
            view.permission_mode_label = mode.clone();
        }
        SessionTransportEvent::ReasoningEffortChanged { effort } => {
            marker.reasoning_effort_changed = true;
            view.reasoning_effort = Some(effort);
        }
        SessionTransportEvent::SessionHistoryLoaded { entries } => {
            marker.history_loaded = true;
            if streaming {
                for entry in entries {
                    renderer.line(&format!("{} {}", entry.id, entry.label))?;
                }
            }
        }
        SessionTransportEvent::SessionResumed {
            session_id,
            messages,
            model_id,
            ..
        } => {
            marker.session_resumed = true;
            if view.session_id != session_id {
                view.mcp_servers.clear();
            }
            view.session_id = session_id.clone();
            if let Some(model_id) = model_id {
                view.model_id = model_id.clone();
            }
            if streaming {
                let line = if view.model_id.is_empty() {
                    t.t_fmt(
                        "cli.session_resumed",
                        &[
                            ("session", &session_id),
                            ("count", &messages.len().to_string()),
                        ],
                    )
                } else {
                    t.t_fmt(
                        "cli.session_resumed_model",
                        &[
                            ("session", &session_id),
                            ("count", &messages.len().to_string()),
                            ("model", &view.model_id),
                        ],
                    )
                };
                renderer.line(&line)?;
            }
        }
        SessionTransportEvent::SessionStarted { session_id, .. } => {
            marker.session_started = true;
            view.mcp_servers.clear();
            view.session_id = session_id.clone();
            if streaming {
                renderer.line(&t.t_fmt("cli.session_started", &[("session", &session_id)]))?;
            }
        }
        SessionTransportEvent::SessionTitleUpdated { session_id, title }
            if session_id == view.session_id =>
        {
            view.session_title = Some(title);
            marker.session_title_changed = true;
        }
        SessionTransportEvent::FakeClientChanged { client } => {
            view.fake_client = client;
            marker.fake_client_changed = true;
        }
        SessionTransportEvent::RedactionChanged { enabled } => {
            view.redact_enabled = enabled;
            if streaming {
                renderer.line(&t.t(if enabled {
                    "runtime.redact_enabled"
                } else {
                    "runtime.redact_disabled"
                }))?;
            }
        }
        SessionTransportEvent::ExpertAllowedModelsChanged {
            agent_name,
            model_ids,
            follow_main,
        } => {
            if follow_main {
                view.expert_follow_main.insert(agent_name.clone());
            } else {
                view.expert_follow_main.remove(&agent_name);
            }
            view.expert_allowed_models.insert(agent_name, model_ids);
            marker.expert_models_changed = true;
        }
        SessionTransportEvent::McpToolsDiscovered(entries) => {
            view.mcp_servers = entries
                .into_iter()
                .map(|entry| (entry.name.clone(), entry))
                .collect();
        }
        SessionTransportEvent::McpServerUpdated(entry) => {
            view.mcp_servers.insert(entry.name.clone(), entry);
            marker.mcp_server_changed = true;
        }
        SessionTransportEvent::McpServerUpdating { name, updating } => {
            if updating {
                if let Some(server) = view.mcp_servers.get_mut(&name) {
                    server.status = McpServerStatus::Offline {
                        message: "updating".into(),
                    };
                }
            } else {
                marker.mcp_server_changed = true;
            }
        }
        SessionTransportEvent::McpDiagnostic(notice) => {
            marker.notice = true;
            let message = if streaming {
                notice
                    .message_id
                    .and_then(|id| t.lookup_fmt(id.key(), &notice.args))
                    .unwrap_or(notice.message)
            } else {
                notice.message
            };
            notices.push(message.clone());
            if streaming {
                renderer.warning(&message)?;
            }
        }
        SessionTransportEvent::PermissionRequested { event, id }
        | SessionTransportEvent::ChildPermissionRequested { event, id, .. } => {
            if let Some(decision) = terminal_response(manager, id, input, |input| {
                renderer.stop_activity()?;
                confirm_permission_event(&event, input, &t)
            })? {
                manager.respond_permission(id, decision)?;
            }
        }
        SessionTransportEvent::QuestionRequested { request, id }
        | SessionTransportEvent::ChildQuestionRequested { request, id, .. } => {
            if let Some(response) = terminal_response(manager, id, input, |input| {
                renderer.stop_activity()?;
                ask_questions_in_terminal(&request, input, &t)
            })? {
                manager.answer_question(id, response)?;
            }
        }
        _ => {}
    }
    Ok(marker)
}

fn terminal_response<T>(
    manager: &SessionManager,
    id: InteractionId,
    input: Option<&TerminalInput>,
    read: impl FnOnce(&TerminalInput) -> Result<T>,
) -> Result<Option<T>> {
    let Some(input) = input else {
        manager.cancel_interaction(id, "interactive input is unavailable in one-shot CLI mode")?;
        return Ok(None);
    };
    match read(input) {
        Ok(response) => Ok(Some(response)),
        Err(error) => {
            let _ = manager.cancel_interaction(id, format!("{error:#}"));
            Err(error)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum CompactionSignal {
    Started,
    NoProgress { blockers: Vec<String> },
    Failed,
    Committed,
}

fn cli_compaction_lifecycle_message(
    pending: &mut bool,
    signal: CompactionSignal,
    t: &Translator,
) -> Option<String> {
    match signal {
        CompactionSignal::Started => {
            *pending = true;
            Some(t.t("cli.compaction_started"))
        }
        CompactionSignal::NoProgress { blockers } => {
            *pending = false;
            Some(t.compaction_no_progress(&blockers))
        }
        CompactionSignal::Failed => {
            *pending = false;
            None
        }
        CompactionSignal::Committed => {
            let committed = *pending;
            *pending = false;
            committed.then(|| t.t("cli.compaction_committed"))
        }
    }
}

#[cfg(test)]
pub(crate) fn record_one_shot_error(
    recorder: &std::sync::Arc<std::sync::Mutex<crate::session::TranscriptRecorder>>,
    err: &anyhow::Error,
) -> Result<()> {
    recorder
        .lock()
        .expect("transcript recorder poisoned")
        .record_error(format!("{err:#}"))
}

fn print_one_shot_error(
    view: &CliView,
    json_output: bool,
    duration_ms: u128,
    err: &str,
) -> Result<()> {
    if json_output {
        println!(
            "{}",
            json!({
                "ok": false,
                "model": view.model_id,
                "session_id": view.session_id,
                "response": "",
                "duration_ms": duration_ms,
                "error": err,
            })
        );
    }
    Ok(())
}

fn next_submission_id() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    format!("cli-{}", NEXT.fetch_add(1, Ordering::Relaxed))
}

fn next_shell_id() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!(
        "cli-shell-{timestamp}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

async fn run_user_shell(
    ingress: &SessionEngineIngress,
    events: &mut mpsc::UnboundedReceiver<SessionTransportEvent>,
    renderer: &mut CliRenderer,
    view: &mut CliView,
    command: &str,
    input: &TerminalInput,
) -> Result<()> {
    let id = next_shell_id();
    ingress
        .submit(SessionCommand::RunShell {
            id: id.clone(),
            command: command.to_string(),
        })
        .map_err(|_| anyhow!("session engine command ingress closed"))?;
    let mut cancel_sent = false;
    let mut compaction_pending = false;
    loop {
        tokio::select! {
            event = events.recv() => {
                let Some(event) = event else {
                    bail!("session engine event stream closed");
                };
                let marker = present_transport_event(
                    event,
                    OutputMode::Streaming,
                    ingress.manager(),
                    renderer,
                    &mut compaction_pending,
                    view,
                    &mut String::new(),
                    &mut None,
                    &mut Vec::new(),
                    Some(input),
                )?;
                if marker.shell_rejected.as_deref() == Some(id.as_str()) {
                    return Ok(());
                }
                if marker.shell_finished.as_deref() == Some(id.as_str()) {
                    return Ok(());
                }
            }
            result = tokio::signal::ctrl_c(), if !cancel_sent => {
                result?;
                ingress
                    .submit(SessionCommand::CancelShell { id: id.clone() })
                    .map_err(|_| anyhow!("session engine command ingress closed"))?;
                cancel_sent = true;
            }
        }
    }
}

async fn run_shell_mode(
    ingress: &SessionEngineIngress,
    events: &mut mpsc::UnboundedReceiver<SessionTransportEvent>,
    renderer: &mut CliRenderer,
    view: &mut CliView,
    input: &TerminalInput,
) -> Result<()> {
    loop {
        print!("shell> ");
        io::stdout().flush()?;
        let line = input.read_line()?;
        let command = line.trim();
        if command.is_empty() {
            return Ok(());
        }
        run_user_shell(ingress, events, renderer, view, command, input).await?;
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ReplCommand {
    Empty,
    Exit,
    Help,
    Language(Option<String>),
    PermissionShow,
    PermissionSet(PermissionMode),
    ModelShow,
    ModelSet(String),
    ToggleFastMode,
    SetFastMode(Option<crate::model::service_tier::FastModeTier>),
    Sessions,
    ResumeShow,
    Resume(String),
    ReasoningShow,
    ReasoningSet(ModelReasoningEffort),
    Compact,
    ShowHistoryTree,
    Invalid(crate::frontend::command::CommandParseError),
    NewSession,
    RenamePrompt,
    Rename(String),
    Undo,
    Redo,
    FakeShow,
    FakeSet(Option<FakeClient>),
    ToolsShow,
    ToolsSet(ToolsDisplayMode),
    AgentsShow,
    McpShow,
    SkillsShow,
    ToggleRedact,
    ConfigShow,
    ChildList,
    Shell(String),
    ShellPrompt,
    Unsupported(String),
    Prompt(String),
}

fn parse_repl_command(input: &str) -> ReplCommand {
    let trimmed = input.trim();

    if trimmed.is_empty() {
        return ReplCommand::Empty;
    }

    if let Some(command) = trimmed.strip_prefix('!') {
        let command = command.trim();
        return if command.is_empty() {
            ReplCommand::ShellPrompt
        } else {
            ReplCommand::Shell(command.to_string())
        };
    }

    if trimmed == "/sessions" {
        return ReplCommand::Sessions;
    }

    let intent = match parse_command(trimmed) {
        Ok(intent) => intent,
        Err(error) => return ReplCommand::Invalid(error),
    };

    if matches!(&intent, CommandIntent::Child(ChildNavigation::List)) {
        return ReplCommand::ChildList;
    }

    if let Some(session_command) = intent.clone().into_session_command() {
        return repl_command_from_session_command(session_command);
    }

    match intent {
        CommandIntent::Help => ReplCommand::Help,
        CommandIntent::Exit => ReplCommand::Exit,
        CommandIntent::PermissionShow => ReplCommand::PermissionShow,
        CommandIntent::ModelShow => ReplCommand::ModelShow,
        CommandIntent::AgentsShow => ReplCommand::AgentsShow,
        CommandIntent::ReasoningShow => ReplCommand::ReasoningShow,
        CommandIntent::TogglePersistent => {
            ReplCommand::Unsupported("cli.unsupported_command".into())
        }
        CommandIntent::DisplayShow | CommandIntent::DisplaySet(_) => {
            ReplCommand::Unsupported("cli.unsupported_display".into())
        }
        CommandIntent::ResumeShow => ReplCommand::ResumeShow,
        CommandIntent::FastShow => ReplCommand::ToggleFastMode,
        CommandIntent::ToolsShow => ReplCommand::ToolsShow,
        CommandIntent::ToolsSet(mode) => ReplCommand::ToolsSet(mode),
        CommandIntent::TranscriptScrollbarSet(_) => {
            ReplCommand::Unsupported("cli.unsupported_scrollbar".into())
        }
        CommandIntent::PanelSet(_) => ReplCommand::Unsupported("cli.unsupported_panel".into()),
        CommandIntent::Theme(_) => ReplCommand::Unsupported("cli.unsupported_theme".into()),
        CommandIntent::Fake(_) => ReplCommand::FakeShow,
        CommandIntent::ToggleRedact => ReplCommand::ToggleRedact,
        CommandIntent::ContextBrowse => ReplCommand::Unsupported("cli.unsupported_context".into()),
        CommandIntent::McpBrowse => ReplCommand::McpShow,
        CommandIntent::SkillBrowse => ReplCommand::SkillsShow,
        CommandIntent::ConfigShow => ReplCommand::ConfigShow,
        CommandIntent::UsageStats => ReplCommand::Unsupported("cli.unsupported_status".into()),
        CommandIntent::Side(_) => ReplCommand::Unsupported("cli.unsupported_side".into()),
        CommandIntent::Rename(None) => ReplCommand::RenamePrompt,
        CommandIntent::Language(value) => ReplCommand::Language(value),
        CommandIntent::Prompt(_)
        | CommandIntent::PermissionSet(_)
        | CommandIntent::ModelSet(_)
        | CommandIntent::FastSet(_)
        | CommandIntent::ReasoningSet(_)
        | CommandIntent::Compact
        | CommandIntent::Tree
        | CommandIntent::Undo
        | CommandIntent::Redo
        | CommandIntent::Resume(_)
        | CommandIntent::Rename(Some(_))
        | CommandIntent::NewSession
        | CommandIntent::Child(_) => unreachable!("unmapped session command"),
    }
}

fn repl_command_from_session_command(command: SessionCommand) -> ReplCommand {
    match command {
        SessionCommand::SubmitPrompt(submission) => {
            let prompt = submission.text().to_string();
            if prompt.is_empty() {
                ReplCommand::Empty
            } else {
                ReplCommand::Prompt(prompt)
            }
        }
        SessionCommand::SetPermissionMode(mode) => ReplCommand::PermissionSet(mode),
        SessionCommand::SetModel(model_id) => ReplCommand::ModelSet(model_id),
        SessionCommand::SetExpertAllowedModels { .. } => {
            ReplCommand::Unsupported("cli.unsupported_expert".into())
        }
        SessionCommand::ToggleFastMode => ReplCommand::ToggleFastMode,
        SessionCommand::SetFastMode(tier) => ReplCommand::SetFastMode(tier),
        SessionCommand::SetReasoningEffort(effort) => ReplCommand::ReasoningSet(effort),
        SessionCommand::SetFakeClient(client) => ReplCommand::FakeSet(client),
        SessionCommand::Compact => ReplCommand::Compact,
        SessionCommand::ResumeSession(session_id) => ReplCommand::Resume(session_id),
        SessionCommand::RenameSession(title) => ReplCommand::Rename(title),
        SessionCommand::NewSession => ReplCommand::NewSession,
        SessionCommand::ShowHistoryTree => ReplCommand::ShowHistoryTree,
        SessionCommand::Undo => ReplCommand::Undo,
        SessionCommand::Redo => ReplCommand::Redo,
        SessionCommand::NavigateHistory { .. }
        | SessionCommand::SelectHistoryEntry { .. }
        | SessionCommand::SubmitPromptFromHistory { .. } => {
            ReplCommand::Unsupported("cli.unsupported_history".into())
        }
        SessionCommand::ViewChild { .. } | SessionCommand::ViewParent => {
            ReplCommand::Unsupported("cli.unsupported_child".into())
        }
        SessionCommand::ToggleMcpServer(_)
        | SessionCommand::RunShell { .. }
        | SessionCommand::CancelShell { .. }
        | SessionCommand::CancelQueuedPrompt(_)
        | SessionCommand::Interrupt => ReplCommand::Unsupported("cli.unsupported_command".into()),
    }
}

fn drain_ready_events(
    manager: &SessionManager,
    events: &mut mpsc::UnboundedReceiver<SessionTransportEvent>,
    view: &mut CliView,
    renderer: &mut CliRenderer,
    compaction_pending: &mut bool,
    input: &TerminalInput,
) -> Result<()> {
    while let Ok(event) = events.try_recv() {
        present_transport_event(
            event,
            OutputMode::Streaming,
            manager,
            renderer,
            compaction_pending,
            view,
            &mut String::new(),
            &mut None,
            &mut Vec::new(),
            Some(input),
        )?;
    }
    Ok(())
}

fn change_cli_language(renderer: &mut CliRenderer, value: &str, config_dir: &Path) -> Result<()> {
    let language = Language::parse(value)
        .ok_or_else(|| anyhow!(renderer.translator().t("parse.unsupported_language")))?;
    renderer.set_language(language);
    TuiPreferences::update_in_dir(config_dir, |preferences| {
        preferences.language = Some(language.id().to_string());
    })
    .map_err(|error| {
        anyhow!(renderer.translator().t_fmt(
            "cli.language_save_failed",
            &[("error", &format!("{error:#}"))],
        ))
    })
}

fn print_session_title(view: &CliView, t: &Translator) {
    match &view.session_title {
        Some(title) => println!("{}", t.t_fmt("cli.session_title", &[("title", title)])),
        None => println!("{}", t.t("cli.title_cleared")),
    }
}

fn fake_client_label(client: Option<FakeClient>) -> &'static str {
    client.map(FakeClient::as_str).unwrap_or("off")
}

fn expert_summary(config: &AppConfig, name: &str, allowed: &[String], t: &Translator) -> String {
    if !allowed.is_empty() {
        return t.t_fmt("cli.expert_allowed", &[("models", &allowed.join(" · "))]);
    }
    let route = config
        .expert_route_for(name)
        .map(|route| route.display_name())
        .unwrap_or_else(|| "-".into());
    t.t_fmt("cli.expert_default", &[("model", &route)])
}

fn model_routes(config: &AppConfig) -> Vec<(String, String)> {
    config
        .providers
        .iter()
        .flat_map(|(provider_name, provider)| {
            provider.models.keys().map(move |model_id| {
                let route = ModelRoute::new(provider_name, model_id);
                (
                    route.display_name(),
                    format!(
                        "{} ({})",
                        provider.model_label(model_id),
                        route.display_name()
                    ),
                )
            })
        })
        .collect()
}

fn mcp_line(name: &str, server: &McpServerCatalogEntry, t: &Translator) -> String {
    if server.enabled {
        t.t_fmt(
            "cli.mcp_enabled",
            &[("name", name), ("status", &mcp_status_label(server, t))],
        )
    } else {
        t.t_fmt("cli.mcp_disabled", &[("name", name)])
    }
}

fn mcp_status_label(server: &McpServerCatalogEntry, t: &Translator) -> String {
    match &server.status {
        McpServerStatus::Disabled => t.t("cli.disabled"),
        McpServerStatus::Online { tools } => {
            t.t_fmt("cli.mcp_online", &[("count", &tools.len().to_string())])
        }
        McpServerStatus::Offline { message } => t.t_fmt("cli.mcp_offline", &[("message", message)]),
    }
}

fn parse_index_selection(input: &str, len: usize) -> Option<usize> {
    let index = input.trim().parse::<usize>().ok()?;
    (index > 0 && index <= len).then_some(index - 1)
}

fn parse_index_list(input: &str, len: usize) -> Option<Vec<usize>> {
    if input.trim().is_empty() {
        return Some(Vec::new());
    }
    let mut indices = Vec::new();
    for part in input.split(',') {
        let index = part.trim().parse::<usize>().ok()?;
        if index == 0 || index > len {
            return None;
        }
        let index = index - 1;
        if !indices.contains(&index) {
            indices.push(index);
        }
    }
    Some(indices)
}

fn reasoning_effort_label(effort: &ModelReasoningEffort) -> &str {
    effort.as_str()
}

fn reasoning_effort_choices(metadata: &ModelRequestMetadata) -> String {
    let efforts = metadata.selectable_reasoning_efforts();
    if efforts.is_empty() {
        return "off".into();
    }

    std::iter::once("off".to_string())
        .chain(
            efforts
                .into_iter()
                .filter(|effort| *effort != ModelReasoningEffort::None)
                .map(|effort| reasoning_effort_label(&effort).to_string()),
        )
        .collect::<Vec<_>>()
        .join(", ")
}

fn model_metadata(config: &AppConfig, model_display_name: &str) -> Option<ModelRequestMetadata> {
    let (provider_name, model_id) = model_display_name.split_once('/')?;
    config
        .providers
        .get(provider_name)
        .and_then(|provider| provider.models.get(model_id))
        .map(crate::agent::request_builder::ModelRequestMetadata::from)
}

pub(crate) fn reasoning_effort_status_label(effort: Option<ModelReasoningEffort>) -> String {
    match effort {
        Some(ModelReasoningEffort::None) | None => "off".into(),
        Some(effort) => reasoning_effort_label(&effort).into(),
    }
}

pub(crate) fn parse_model_route(
    config: &AppConfig,
    input: &str,
) -> crate::configuration::ModelRoute {
    let active_route = config.active_route();
    if config.active_provider().1.has_model(input) {
        return crate::configuration::ModelRoute::new(active_route.provider, input);
    }
    match input.split_once('/') {
        Some((provider, model)) => crate::configuration::ModelRoute::new(provider, model),
        None => crate::configuration::ModelRoute::new(active_route.provider, input),
    }
}

fn print_repl_help(t: &Translator) {
    println!("{}", t.t("cli.commands"));
    for command in command_metadata()
        .iter()
        .filter(|command| command.visible_in_help && command.name != "/persistent")
    {
        println!("  {:<24} {}", command.usage, t.t(command.description_key));
    }
    println!("  /sessions                {}", t.t("cli.sessions_help"));
}

fn print_sessions(manager: &SessionManager, t: &Translator) -> Result<()> {
    let sessions = manager.list(SessionScope::All)?;

    if sessions.is_empty() {
        println!("{}", t.t("cli.no_sessions"));
        return Ok(());
    }

    for item in sessions {
        let session = item.summary;
        let model = session.model.unwrap_or_else(|| t.t("cli.unknown"));
        let first = session
            .first_timestamp_ms
            .map(|value| value.to_string())
            .unwrap_or_else(|| "-".to_string());
        let last = session
            .last_timestamp_ms
            .map(|value| value.to_string())
            .unwrap_or_else(|| "-".to_string());

        println!(
            "{}",
            t.t_fmt(
                "cli.session_row",
                &[
                    ("session", &session.session_id),
                    ("count", &session.record_count.to_string()),
                    ("first", &first),
                    ("last", &last),
                    ("model", &model)
                ]
            )
        );

        if let Some(title) = session.title {
            println!("  {}", t.t_fmt("cli.session_title", &[("title", &title)]));
        } else if let Some(summary) = session.last_user_summary {
            println!("  {}", t.t_fmt("cli.session_user", &[("text", &summary)]));
        } else if let Some(summary) = session.last_assistant_summary {
            println!(
                "  {}",
                t.t_fmt("cli.session_assistant", &[("text", &summary)])
            );
        }
    }

    Ok(())
}

fn confirm_permission_event(
    event: &PermissionRequestEvent,
    input: &TerminalInput,
    t: &Translator,
) -> Result<PermissionResponse> {
    println!();
    let class = event
        .rationale
        .as_deref()
        .and_then(|rationale| rationale.split_whitespace().next())
        .unwrap_or("tool");
    let detail = event.arguments.as_deref().unwrap_or(event.summary.as_str());
    println!(
        "{}",
        t.t_fmt(
            "cli.permission_required",
            &[
                ("class", class),
                ("tool", &event.tool_name),
                ("detail", detail)
            ]
        )
    );
    println!(
        "{}",
        t.t_fmt("cli.permission_summary", &[("summary", &event.summary)])
    );

    if event.can_allow_always {
        if let Some(summary) = &event.grant_summary {
            println!(
                "{}",
                t.t_fmt("cli.permission_scope", &[("summary", summary)])
            );
        }
        print!("{}", t.t("cli.permission_allow_always"));
    } else {
        print!("{}", t.t("cli.permission_allow_once"));
    }
    io::stdout().flush()?;

    let input = input.read_line()?;
    Ok(permission_approval_from_input(
        input.trim(),
        event.can_allow_always,
    ))
}

fn permission_approval_from_input(input: &str, can_allow_always: bool) -> PermissionResponse {
    match input.trim().to_ascii_lowercase().as_str() {
        "y" | "o" | "yes" | "once" => PermissionResponse::AllowOnce,
        "a" | "always" if can_allow_always => PermissionResponse::AllowAlways,
        _ => PermissionResponse::Deny,
    }
}

fn ask_questions_in_terminal(
    request: &QuestionRequest,
    input_reader: &TerminalInput,
    t: &Translator,
) -> Result<QuestionResponse> {
    println!();
    println!("{}", t.t("cli.question_required"));

    let mut answers = Vec::with_capacity(request.questions.len());
    for question in &request.questions {
        let selected = loop {
            println!();
            println!("{}", question.header);
            println!("{}", question.question);
            for (index, option) in question.options.iter().enumerate() {
                println!("  {}. {} — {}", index + 1, option.label, option.description);
            }
            println!("{}", t.t("cli.question_custom"));

            if question.multiple {
                print!("{}", t.t("cli.question_select_multiple"));
            } else {
                print!("{}", t.t("cli.question_select"));
            }
            io::stdout().flush()?;

            let input = input_reader.read_line()?;
            let input = input.trim();

            if input == "0" {
                print!("{}", t.t("cli.question_answer"));
                io::stdout().flush()?;
                let custom = input_reader.read_line()?;
                let custom = custom.trim();
                if custom.is_empty() {
                    println!("{}", t.t("cli.question_empty"));
                    continue;
                }
                break vec![custom.to_string()];
            }

            if input.is_empty() {
                println!("{}", t.t("cli.question_unanswered"));
                continue;
            }

            if question.multiple {
                let selected: Vec<String> = input
                    .split(',')
                    .map(str::trim)
                    .filter(|part| !part.is_empty())
                    .filter_map(|part| part.parse::<usize>().ok())
                    .filter_map(|index| question.options.get(index.saturating_sub(1)))
                    .map(|option| option.label.clone())
                    .collect();
                if selected.is_empty() {
                    println!("{}", t.t("cli.question_invalid_multiple"));
                    continue;
                }
                break selected;
            }

            let Some(option) = input
                .parse::<usize>()
                .ok()
                .and_then(|index| question.options.get(index.saturating_sub(1)))
            else {
                println!("{}", t.t("cli.question_invalid"));
                continue;
            };
            break vec![option.label.clone()];
        };

        answers.push(selected);
    }

    Ok(QuestionResponse { answers })
}

#[cfg(test)]
#[path = "../../tests/internal/frontend/cli/cli_tests.rs"]
mod tests;
