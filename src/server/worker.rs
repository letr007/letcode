use std::future::IntoFuture;
use std::io::Write;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::watch;

use super::auth::AuthManager;
use super::bridge::ServerInitialState;
use super::manager::SessionManager;
use super::protocol::{ModelOptionView, SkillCardView};
use super::push::PushManager;
use super::routes::{AppState, AttachmentStore, build_worker_router};
use super::workspace::{WorkerBootstrap, WorkerReady};

use crate::request_builder::ModelReasoningEffort;
use crate::session::runner::ModelCatalogEntry;
use crate::session::{SessionEngineProjection, SessionLaunch};

impl From<ModelCatalogEntry> for ModelOptionView {
    fn from(entry: ModelCatalogEntry) -> Self {
        Self {
            id: entry.id,
            label: entry.label,
            context_window_tokens: entry.context_window_tokens,
            supports_input_images: entry.supports_input_images,
            supports_input_pdf: entry.supports_input_pdf,
            default_reasoning_effort: entry.reasoning.effort,
            reasoning_efforts: entry.reasoning.efforts,
        }
    }
}

impl ServerInitialState {
    pub(super) fn for_session(
        workspace_dir: PathBuf,
        skills: Vec<SkillCardView>,
        projection: SessionEngineProjection,
        models: Vec<ModelCatalogEntry>,
        reasoning_effort: Option<ModelReasoningEffort>,
    ) -> Self {
        Self {
            workspace_dir,
            session_id: projection.session_id,
            session_title: projection.session_title,
            model_id: projection.model_id,
            model_label: projection.model_label,
            reasoning_effort,
            permission_mode: projection.permission_mode_label,
            fast_mode_tier: projection.fast_mode_tier,
            fake_client: projection.fake_client,
            redact_enabled: projection.redact_enabled,
            skills,
            models: models.into_iter().map(ModelOptionView::from).collect(),
        }
    }
}

pub(crate) async fn run(fast_preferences: fn(&Path) -> (Option<String>, bool)) -> Result<()> {
    if std::env::args().len() != 2 {
        bail!("workspace worker accepts its bootstrap through stdin");
    }
    let mut input = BufReader::new(tokio::io::stdin());
    let mut line = String::new();
    (&mut input).take(64 * 1024).read_line(&mut line).await?;
    if !line.ends_with('\n') {
        bail!("incomplete workspace worker bootstrap");
    }
    let bootstrap: WorkerBootstrap = serde_json::from_str(&line)?;
    let config = crate::configuration::AppConfig::load_from_path(&bootstrap.config_path)?;
    let configuration = crate::configuration::Configuration::watch(config)?;
    let config = configuration.snapshot().config;
    let _tracing = crate::init_tracing(&config.global.log_file);
    let root = Arc::new(crate::workspace::Workspace::open(std::env::current_dir()?)?);
    let workspace = root.root().to_owned();
    crate::redact::install(&config.config_dir, &config.global.sessions_dir);
    crate::session::set_sessions_dir(config.global.sessions_dir.clone());
    let guidance = Arc::new(crate::guidance::Guidance::load(
        root,
        &config.config_dir,
        &config.memory,
    )?);
    let cards = guidance
        .skills
        .cards()
        .into_iter()
        .map(|card| SkillCardView {
            name: card.name,
            description: card.description,
            location: card.location,
        })
        .collect();
    let manager = crate::session::SessionManager::new(
        Arc::clone(&guidance.workspace),
        config.global.sessions_dir.clone(),
    );
    let factory = manager.factory(
        configuration,
        guidance,
        bootstrap.installation_id,
        fast_preferences,
        false,
    );
    let create = factory.clone();
    let spawned =
        tokio::task::spawn_blocking(move || create(SessionLaunch::Create(Default::default())))
            .await??;
    let auth = Arc::new(AuthManager::new(Some(bootstrap.token.clone()), Vec::new())?);
    let push = Arc::new(PushManager::relay(
        bootstrap.callback_url,
        bootstrap.token,
        bootstrap.workspace_id,
        config.server.push_idle_delay_secs,
    )?);
    let initial = ServerInitialState::for_session(
        workspace.clone(),
        cards,
        spawned.projection,
        spawned.models,
        spawned.reasoning_effort,
    );
    let sessions = SessionManager::new(spawned.engine, initial, push.clone(), Some(factory));
    let router = build_worker_router(AppState {
        auth,
        sessions: sessions.clone(),
        #[cfg(test)]
        push,
        attachments: Arc::new(AttachmentStore::default()),
        config_path: config.config_path.clone(),
        sessions_dir: config.global.sessions_dir.clone(),
        workspace_dir: workspace,
        #[cfg(test)]
        web_enabled: false,
    });
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let ready = WorkerReady {
        address: listener.local_addr()?,
    };
    {
        let mut stdout = std::io::stdout().lock();
        serde_json::to_writer(&mut stdout, &ready)?;
        writeln!(stdout)?;
        stdout.flush()?;
    }
    let (stop_tx, mut stop_rx) = watch::channel(false);
    let server = axum::serve(
        listener,
        router.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        let _ = stop_rx.changed().await;
    })
    .into_future();
    tokio::pin!(server);
    let mut byte = [0u8; 1];
    let result = tokio::select! {
        result = &mut server => result.context("worker HTTP server failed"),
        result = input.read(&mut byte) => result.map(|_| ()).context("worker control pipe failed"),
        _ = super::shutdown_signal() => Ok(()),
    };
    sessions.shutdown();
    let _ = stop_tx.send(true);
    tokio::time::timeout(Duration::from_secs(3), sessions.join())
        .await
        .context("workspace session shutdown timed out")?;
    result
}
