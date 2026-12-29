use crate::session::tasks::{SessionTaskKind, SessionTaskStatus, SessionTasks};

use super::protocol::{RunningTaskKind, RunningTaskStatus, RunningTaskView};

pub(super) fn task_views(tasks: &SessionTasks) -> Vec<RunningTaskView> {
    tasks
        .items()
        .iter()
        .map(|task| RunningTaskView {
            id: task.id.clone(),
            started_at_ms: task.started_at_ms,
            kind: match task.kind {
                SessionTaskKind::Shell => RunningTaskKind::Shell,
                SessionTaskKind::Subagent => RunningTaskKind::Subagent,
            },
            status: match task.status {
                SessionTaskStatus::Running => RunningTaskStatus::Running,
                SessionTaskStatus::Stopping => RunningTaskStatus::Stopping,
            },
            stop_id: task.stop_id.clone(),
            name: task.name.clone(),
            title: task.title.clone(),
            detail: task.detail.clone(),
            child_session_id: task.child_session_id.clone(),
        })
        .collect()
}
