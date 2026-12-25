use super::*;
use std::time::Duration;

#[test]
fn completing_before_registration_rejects_the_start_notice() {
    let task_id = allocate_id();
    assert!(
        complete(
            &task_id,
            TaskState::Exited { code: Some(0) },
            5,
            0,
            None,
            String::new(),
            &AtomicBool::new(true),
        )
        .is_none()
    );

    let mut cancel = Some(oneshot::channel().0);
    let outcome = register(
        &task_id,
        Some("background-test"),
        "echo hi",
        None,
        OutputSink::new(task_id.clone()).state(),
        &mut cancel,
    );
    assert_eq!(outcome, RegisterOutcome::AlreadyCompleted);
}

fn running_task() -> (String, oneshot::Receiver<()>) {
    let id = allocate_id();
    let (tx, rx) = oneshot::channel();
    assert_eq!(
        register(
            &id,
            Some(&id),
            "command",
            None,
            OutputSink::new(id.clone()).state(),
            &mut Some(tx),
        ),
        RegisterOutcome::Registered,
    );
    (id, rx)
}

fn finish(id: &str) -> TaskOutcome {
    complete(
        id,
        TaskState::Exited { code: Some(0) },
        1,
        0,
        None,
        String::new(),
        &AtomicBool::new(false),
    )
    .unwrap()
}

#[tokio::test]
async fn session_cancellation_reaches_the_waiter_without_stopping_another_task() {
    let (id, mut cancelled) = running_task();
    let (other, mut untouched) = running_task();
    let mut wait = Box::pin(wait_for_output(&id, Duration::from_secs(1), 1024));
    assert!(futures_util::poll!(wait.as_mut()).is_pending());
    assert!(!cancel_for_session(&id, &other));
    assert!(futures_util::poll!(&mut cancelled).is_pending());
    assert!(cancel_for_session(&id, &id));
    cancelled.await.unwrap();
    assert!(cancel_for_session(&id, &id));
    assert!(futures_util::poll!(&mut untouched).is_pending());
    let state = TaskState::Killed {
        reason: "cancelled".into(),
    };
    let outcome = complete(
        &id,
        state.clone(),
        1,
        0,
        None,
        String::new(),
        &AtomicBool::new(false),
    )
    .unwrap();
    assert!(!should_deliver_completion(&outcome));
    assert_eq!(wait.await.unwrap().state, state);
    assert!(!cancel_for_session(&id, &id));
    end_session(&id);
    end_session(&other);
}

#[tokio::test]
async fn waiting_receives_completion_without_a_second_delivery() {
    for notification_first in [true, false] {
        let (id, _cancel) = running_task();
        let mut wait = Box::pin(wait_for_output(&id, Duration::from_secs(1), 1024));
        assert!(futures_util::poll!(wait.as_mut()).is_pending());
        let outcome = finish(&id);
        if notification_first {
            assert!(!should_deliver_completion(&outcome));
        }
        let output = wait.await.unwrap();
        assert_eq!(output.state, TaskState::Exited { code: Some(0) });
        assert!(!should_deliver_completion(&outcome));
        end_session(&id);
    }
}

#[tokio::test(start_paused = true)]
async fn waiting_timeout_keeps_the_task_and_completion_notification() {
    let (id, mut cancel) = running_task();
    let output = wait_for_output(&id, Duration::from_secs(120), 1024)
        .await
        .unwrap();
    assert_eq!(output.state, TaskState::Running);
    assert_eq!(cancel.try_recv(), Err(oneshot::error::TryRecvError::Empty));
    assert!(should_deliver_completion(&finish(&id)));
    end_session(&id);
}

#[tokio::test]
async fn stopping_a_wait_preserves_completion_delivery() {
    for completion_first in [true, false] {
        let (id, mut cancel) = running_task();
        let (tx, mut events) = tokio::sync::mpsc::unbounded_channel();
        set_notifier(
            Some(&id),
            Arc::new(move |event| {
                tx.send(event).unwrap();
            }),
        );
        let mut wait = Box::pin(wait_for_output(&id, Duration::from_secs(1), 1024));
        assert!(futures_util::poll!(wait.as_mut()).is_pending());
        if completion_first {
            finish(&id);
            let BackgroundEvent::Completed(outcome) = events.try_recv().unwrap() else {
                panic!("expected completion");
            };
            assert!(!should_deliver_completion(&outcome));
        }
        drop(wait);
        if !completion_first {
            assert_eq!(cancel.try_recv(), Err(oneshot::error::TryRecvError::Empty));
            finish(&id);
        }
        let BackgroundEvent::Completed(outcome) = events.try_recv().unwrap() else {
            panic!("expected completion");
        };
        assert!(should_deliver_completion(&outcome));
        assert!(events.try_recv().is_err());
        end_session(&id);
        assert!(events.recv().await.is_none());
    }
}

#[tokio::test(start_paused = true)]
async fn ending_a_session_releases_its_waiters() {
    let (id, mut cancel) = running_task();
    let mut wait = Box::pin(wait_for_output(&id, Duration::from_secs(120), 1024));
    assert!(futures_util::poll!(wait.as_mut()).is_pending());
    end_session(&id);
    let result = tokio::time::timeout(Duration::from_secs(1), wait)
        .await
        .expect("waiter wakes when its task is removed");
    assert!(
        result
            .err()
            .unwrap()
            .to_string()
            .contains("unknown background task")
    );
    assert_eq!(cancel.try_recv(), Ok(()));
}
