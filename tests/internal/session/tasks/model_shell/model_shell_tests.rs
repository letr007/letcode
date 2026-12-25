use super::*;
use std::time::Duration;

fn running_task() -> (
    SessionShellTasks,
    ShellLaunch,
    mpsc::UnboundedReceiver<SessionEngineControl>,
) {
    let (controls, rx) = mpsc::unbounded_channel();
    let (events, _) = SessionTransportEventSender::channel();
    let tasks = SessionShellTasks::new("history".into(), Weak::new(), events, controls);
    let launch = tasks.reserve("command", None).unwrap();
    assert_eq!(
        tasks.promote(&launch.task_id).unwrap(),
        ShellPromotion::Registered
    );
    (tasks, launch, rx)
}

fn finish(
    tasks: &SessionShellTasks,
    id: &str,
    rx: &mut mpsc::UnboundedReceiver<SessionEngineControl>,
    cancelled: bool,
) -> SessionShellOutcome {
    tasks.finished(
        id,
        ShellTerminal {
            code: (!cancelled).then_some(0),
            killed: cancelled.then(|| "cancelled".to_string()),
            duration_ms: 1,
            output_bytes: 0,
            output_path: None,
            preview: String::new(),
        },
    );
    let SessionEngineControl::Command(SessionEngineCommand::BackgroundShellCompleted { outcome }) =
        rx.try_recv().unwrap()
    else {
        panic!("expected a shell completion")
    };
    outcome
}

#[tokio::test]
async fn commands_resolve_tasks_only_in_their_own_instance() {
    let (tasks, launch, mut rx) = running_task();
    let (other, _, _) = running_task();
    let id = &launch.task_id;
    assert!(other.output(id, 0, 1024).is_err());
    assert!(other.wait(id, Duration::from_secs(1), 1024).await.is_err());
    assert!(!other.cancel(id));
    assert!(!other.request_cancel(id));

    let mut wait = Box::pin(tasks.wait(id, Duration::from_secs(1), 1024));
    assert!(futures_util::poll!(wait.as_mut()).is_pending());
    assert!(tasks.request_cancel(id));
    assert!(tasks.request_cancel(id));
    let outcome = finish(&tasks, id, &mut rx, true);
    assert!(!tasks.should_deliver(&outcome));
    assert_eq!(
        wait.await.unwrap().state,
        ShellTaskState::Killed {
            reason: "cancelled".into()
        }
    );
    assert!(!tasks.request_cancel(id));
}

#[test]
fn a_normal_exit_after_a_cancellation_request_still_delivers_the_result() {
    let (tasks, launch, mut rx) = running_task();
    let id = &launch.task_id;
    assert!(tasks.request_cancel(id));
    let outcome = finish(&tasks, id, &mut rx, false);
    assert!(tasks.should_deliver(&outcome));
    assert!(!tasks.should_deliver(&outcome));
}

#[tokio::test]
async fn waiting_receives_completion_without_a_second_delivery() {
    for notification_first in [true, false] {
        let (tasks, launch, mut rx) = running_task();
        let id = &launch.task_id;
        let mut wait = Box::pin(tasks.wait(id, Duration::from_secs(1), 1024));
        assert!(futures_util::poll!(wait.as_mut()).is_pending());
        let outcome = finish(&tasks, id, &mut rx, false);
        if notification_first {
            assert!(!tasks.should_deliver(&outcome));
        }
        assert_eq!(
            wait.await.unwrap().state,
            ShellTaskState::Exited { code: Some(0) }
        );
        assert!(!tasks.should_deliver(&outcome));
        assert!(rx.try_recv().is_err());
    }
}

#[tokio::test(start_paused = true)]
async fn waiting_timeout_keeps_the_task_and_completion_notification() {
    let (tasks, launch, mut rx) = running_task();
    let id = &launch.task_id;
    let output = tasks
        .wait(id, Duration::from_secs(120), 1024)
        .await
        .unwrap();
    assert_eq!(output.state, ShellTaskState::Running);
    let outcome = finish(&tasks, id, &mut rx, false);
    assert!(tasks.should_deliver(&outcome));
    assert!(!tasks.should_deliver(&outcome));
}

#[tokio::test]
async fn stopping_a_wait_preserves_completion_delivery() {
    for completion_first in [true, false] {
        let (tasks, launch, mut rx) = running_task();
        let id = &launch.task_id;
        let mut wait = Box::pin(tasks.wait(id, Duration::from_secs(1), 1024));
        assert!(futures_util::poll!(wait.as_mut()).is_pending());
        if completion_first {
            let outcome = finish(&tasks, id, &mut rx, false);
            assert!(!tasks.should_deliver(&outcome));
        }
        drop(wait);
        let outcome = if !completion_first {
            finish(&tasks, id, &mut rx, false)
        } else {
            let SessionEngineControl::Command(SessionEngineCommand::BackgroundShellCompleted {
                outcome,
            }) = rx.try_recv().unwrap()
            else {
                panic!("expected a deferred completion")
            };
            outcome
        };
        assert!(tasks.should_deliver(&outcome));
        assert!(rx.try_recv().is_err());
    }
}

#[tokio::test]
async fn ending_a_session_waits_for_the_process_and_releases_its_waiters() {
    let (tasks, launch, _) = running_task();
    let id = launch.task_id.clone();
    let mut wait = Box::pin(tasks.wait(&id, Duration::from_secs(120), 1024));
    assert!(futures_util::poll!(wait.as_mut()).is_pending());
    let mut shutdown = Box::pin(tasks.shutdown());
    assert!(futures_util::poll!(shutdown.as_mut()).is_pending());
    drop(launch);
    shutdown.await;
    assert!(
        matches!(wait.await, Err(error) if error.to_string().contains("unknown background task"))
    );
}
