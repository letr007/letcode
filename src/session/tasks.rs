pub(crate) mod delivery;
mod model_shell;
mod user_shell;
mod view;

pub(crate) use model_shell::{SessionShellOutcome, SessionShellTasks};
pub(super) use user_shell::UserShells;
pub(crate) use view::{SessionTaskKind, SessionTaskStatus, SessionTaskStopOutcome, SessionTasks};

pub(super) async fn shutdown_shells(
    users: &mut UserShells,
    models: &SessionShellTasks,
) -> anyhow::Result<()> {
    let (result, ()) = tokio::join!(users.shutdown(), models.shutdown());
    result
}
