use std::future::IntoFuture;
use std::io::Write;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::watch;

use super::auth::AuthManager;
use super::bridge::ServerInitialState;
use super::manager::SessionManager;
use super::push::PushManager;
use super::routes::{AppState, AttachmentStore, build_worker_router};
use super::workspace::{WorkerBootstrap, WorkerReady};

pub(crate) async fn run() -> Result<()> {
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
        .map(|card| super::SkillCardView {
            name: card.name,
            description: card.description,
            location: card.location,
        })
        .collect();
    let sessions_dir = config.global.sessions_dir.clone();
    let installation_id = bootstrap.installation_id;
    let manager = crate::session::SessionManager::default();
    let factory: super::ServerSessionFactory = Arc::new(move |launch| {
        crate::spawn_server_session(
            configuration.snapshot(),
            &sessions_dir,
            &guidance,
            &manager,
            &installation_id,
            launch,
        )
    });
    let create = factory.clone();
    let spawned = tokio::task::spawn_blocking(move || {
        create(super::SessionLaunch::Create(Default::default()))
    })
    .await??;
    let auth = Arc::new(AuthManager::new(Some(bootstrap.token.clone()), Vec::new())?);
    let push = Arc::new(PushManager::relay(
        bootstrap.callback_url,
        bootstrap.token,
        bootstrap.workspace_id,
        config.server.push_idle_delay_secs,
    )?);
    let initial = ServerInitialState {
        workspace_dir: workspace.clone(),
        session_id: spawned.projection.session_id,
        session_title: spawned.projection.session_title,
        model_id: spawned.projection.model_id,
        model_label: spawned.projection.model_label,
        reasoning_effort: spawned.reasoning_effort,
        permission_mode: spawned.projection.permission_mode_label,
        fast_mode_tier: spawned.projection.fast_mode_tier,
        fake_client: spawned.projection.fake_client,
        redact_enabled: spawned.projection.redact_enabled,
        skills: cards,
        models: spawned.models,
    };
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
