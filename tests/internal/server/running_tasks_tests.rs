use crate::session::{SessionTransportEvent, ToolStartedEvent};

use super::*;

fn live_task() -> RunningTasks {
    let mut tasks = RunningTasks::default();
    tasks.apply(
        &SessionTransportEvent::ToolStarted(ToolStartedEvent {
            call_id: "call-1".into(),
            name: "agent__explore".into(),
            summary: "inspect".into(),
            arguments: Some(r#"{"objective":"inspect"}"#.into()),
        }),
        "session-1",
    );
    tasks.apply(
        &SessionTransportEvent::SubagentRunReady {
            parent_session_id: "session-1".into(),
            call_id: "call-1".into(),
            run_id: "run-1".into(),
            child_session_id: "child-1".into(),
        },
        "session-1",
    );
    tasks
}

#[test]
fn stop_removes_a_task_that_already_finished_in_the_runtime() {
    let mut tasks = live_task();

    assert_eq!(
        tasks
            .stop_target(RunningTaskKind::Subagent, "run-1")
            .unwrap()
            .as_deref(),
        Some("run-1")
    );
    assert!(tasks.apply_stop_outcome(RunningTaskKind::Subagent, "run-1", StopOutcome::Finished));
    assert!(tasks.snapshot().is_empty());
}

#[test]
fn stop_marks_a_live_task_as_stopping() {
    let mut tasks = live_task();

    assert!(tasks.apply_stop_outcome(RunningTaskKind::Subagent, "run-1", StopOutcome::Requested));
    assert_eq!(tasks.snapshot()[0].status, RunningTaskStatus::Stopping);
}
