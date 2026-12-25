mod assets;
mod auth;
mod bridge;
mod directory;
mod manager;
mod protocol;
mod push;
mod routes;
mod running_tasks;
mod settings;
mod supervisor;
mod worker;
mod workspace;

pub(crate) use settings::{ResolvedServerSettings, ServerCliOptions};
pub(crate) use supervisor::{ServerStartup, run as run_supervisor};
pub(crate) use worker::run as run_worker;

#[cfg(test)]
use bridge::ServerInitialState;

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
#[path = "../../tests/internal/server/web/server_tests.rs"]
mod tests;
