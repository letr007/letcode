mod assets;
mod auth;
mod bridge;
mod manager;
mod protocol;
mod push;
mod routes;
mod running_tasks;

use std::env;
use std::future::IntoFuture;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use tokio::net::TcpListener;
use tokio::sync::watch;

use crate::config::ServerConfig;
use crate::session::{SessionEngine, SessionEngineProjection};

pub(crate) use bridge::ServerInitialState;
pub use manager::{ServerSessionFactory, SpawnedServerSession};
pub(crate) use protocol::{
    ModelOptionView, PromptCompositionView, SkillCardView, TodoItemView, TokenUsageView,
};

use auth::{AuthManager, render_qr_terminal};
use manager::SessionManager;
use push::PushManager;
use routes::{AppState, AttachmentStore, build_router};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerCliOptions {
    pub bind: Option<String>,
    pub token: Option<String>,
    pub public_url: Option<String>,
    pub open_browser: bool,
    pub web_enabled: bool,
}

pub struct ServerLocations {
    pub config_dir: PathBuf,
    pub config_path: PathBuf,
    pub sessions_dir: PathBuf,
    pub workspace_dir: PathBuf,
}

pub struct ResolvedServerSettings {
    pub bind: SocketAddr,
    pub token: Option<String>,
    pub public_url: Option<String>,
    pub cors_origins: Vec<String>,
    pub push_enabled: bool,
    pub push_idle_delay_secs: u64,
    pub web_enabled: bool,
    pub open_browser: bool,
}

impl ResolvedServerSettings {
    pub fn resolve(cli: &ServerCliOptions, config: &ServerConfig) -> Result<Self> {
        let bind = if let Some(raw) = &cli.bind {
            raw.parse::<SocketAddr>()
                .with_context(|| format!("invalid --bind socket address '{raw}'"))?
        } else if let Ok(raw) = env::var("LETCODE_SERVER_BIND")
            && !raw.trim().is_empty()
        {
            raw.trim()
                .parse::<SocketAddr>()
                .with_context(|| format!("invalid LETCODE_SERVER_BIND '{raw}'"))?
        } else {
            config.bind
        };

        let token = if let Some(raw) = &cli.token {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                bail!("--token must not be empty");
            }
            Some(trimmed.to_string())
        } else if let Ok(raw) = env::var("LETCODE_SERVER_TOKEN")
            && !raw.trim().is_empty()
        {
            Some(raw.trim().to_string())
        } else {
            config.resolved_token()?
        };

        let public_url = if let Some(raw) = &cli.public_url {
            Some(normalize_public_url(raw, "--public-url")?)
        } else if let Ok(raw) = env::var("LETCODE_SERVER_PUBLIC_URL")
            && !raw.trim().is_empty()
        {
            Some(normalize_public_url(&raw, "LETCODE_SERVER_PUBLIC_URL")?)
        } else {
            config.public_url.clone()
        };

        Ok(Self {
            bind,
            token,
            public_url,
            cors_origins: config.cors_origins.clone(),
            push_enabled: config.push_enabled,
            push_idle_delay_secs: config.push_idle_delay_secs,
            web_enabled: cli.web_enabled,
            open_browser: cli.open_browser,
        })
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn run(
    engine: SessionEngine,
    projection: SessionEngineProjection,
    settings: ResolvedServerSettings,
    locations: ServerLocations,
    models: Vec<ModelOptionView>,
    skills: Vec<SkillCardView>,
    initial_reasoning: Option<crate::request_builder::ModelReasoningEffort>,
    session_factory: Option<ServerSessionFactory>,
) -> Result<()> {
    let auth = Arc::new(AuthManager::new(
        settings.token.clone(),
        settings.cors_origins.clone(),
    )?);
    let push = Arc::new(PushManager::load_or_create(
        &locations.config_dir,
        settings.push_enabled,
        settings.push_idle_delay_secs,
    )?);

    let initial = ServerInitialState {
        workspace_dir: locations.workspace_dir.clone(),
        session_id: projection.session_id,
        session_title: projection.session_title,
        model_id: projection.model_id,
        model_label: projection.model_label,
        reasoning_effort: initial_reasoning,
        permission_mode: projection.permission_mode_label,
        fast_mode_tier: projection.fast_mode_tier,
        fake_client: projection.fake_client,
        redact_enabled: crate::redact::active().is_some(),
        skills,
        models,
    };

    let sessions = SessionManager::new(engine, initial, push.clone(), session_factory);

    let app_state = AppState {
        auth: auth.clone(),
        sessions: sessions.clone(),
        push,
        attachments: Arc::new(AttachmentStore::default()),
        config_path: locations.config_path,
        sessions_dir: locations.sessions_dir,
        workspace_dir: locations.workspace_dir,
        web_enabled: settings.web_enabled,
    };

    let router = build_router(app_state);
    let listener = TcpListener::bind(settings.bind)
        .await
        .with_context(|| format!("failed to bind server on {}", settings.bind))?;
    let local_addr = listener.local_addr()?;

    print_startup_banner(
        local_addr,
        settings.public_url.as_deref(),
        &auth,
        settings.web_enabled,
    );

    if settings.web_enabled && settings.open_browser {
        let open_url = settings
            .public_url
            .clone()
            .unwrap_or_else(|| format!("http://{local_addr}"));
        open_in_browser(&open_url);
    }

    let (signal_tx, mut signal_rx) = watch::channel(false);
    let shutdown_sessions = sessions.clone();
    let server = axum::serve(
        listener,
        router.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        let _ = signal_rx.wait_for(|&stopped| stopped).await;
        shutdown_sessions.shutdown();
    })
    .into_future();
    tokio::pin!(server);

    let serve_result = tokio::select! {
        result = &mut server => result.context("HTTP server failed"),
        _ = shutdown_signal() => {
            let _ = signal_tx.send(true);
            sessions.shutdown();
            tokio::select! {
                result = &mut server => result.context("HTTP server failed"),
                _ = tokio::time::sleep(GRACEFUL_SHUTDOWN_TIMEOUT) => Ok(()),
                _ = shutdown_signal() => Ok(()),
            }
        }
    };

    sessions.shutdown();
    let teardown = async {
        sessions.join().await;
    };
    tokio::select! {
        _ = teardown => {}
        _ = tokio::time::sleep(GRACEFUL_SHUTDOWN_TIMEOUT) => {}
        _ = shutdown_signal() => {}
    }

    serve_result
}

const GRACEFUL_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(3);

fn print_startup_banner(
    local_addr: SocketAddr,
    public_url: Option<&str>,
    auth: &AuthManager,
    web_enabled: bool,
) {
    let base_url = public_url
        .map(str::to_string)
        .unwrap_or_else(|| format!("http://{local_addr}"));
    let mode = if web_enabled { "web" } else { "serve" };
    println!("letcode {mode} listening on http://{local_addr}");
    if public_url.is_some() {
        println!("public url: {base_url}");
    }
    if auth.is_generated() {
        println!("access token (ephemeral): {}", auth.master_token());
    } else {
        println!("access token: configured");
    }

    if web_enabled {
        if !assets::has_embedded_assets() {
            println!(
                "note: embedded web assets are not present; run `pnpm --dir web build` and rebuild."
            );
        }
        if let Ok(code) = auth.issue_pair_code() {
            let pair_url = format!("{base_url}/pair?code={code}");
            println!("\npairing link (valid 60s, single-use): {pair_url}");
            if let Ok(qr) = render_qr_terminal(&pair_url) {
                println!("\n{qr}");
            }
        }
    }
}

fn normalize_public_url(raw: &str, label: &str) -> Result<String> {
    let trimmed = raw.trim().trim_end_matches('/');
    let rest = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("https://"))
        .ok_or_else(|| anyhow::anyhow!("{label} must start with http:// or https://"))?;
    let host = rest.split('/').next().unwrap_or("");
    if host.is_empty() || host.chars().any(char::is_whitespace) {
        bail!("{label} must include a valid host");
    }
    Ok(trimmed.to_string())
}

fn open_in_browser(url: &str) {
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(url).spawn();
    #[cfg(target_os = "linux")]
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    #[cfg(target_os = "windows")]
    let _ = std::process::Command::new("cmd")
        .args(["/C", "start", "", url])
        .spawn();
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut signal) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            signal.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }
}

#[cfg(test)]
#[path = "../tests/internal/server/server_tests.rs"]
mod tests;
