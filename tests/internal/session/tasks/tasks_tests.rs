use super::*;
use crate::session::{SessionEngine, SessionEvent, ToolCancelledEvent, ToolOutcome, TurnOutcome};

fn start_agent() -> SessionTransportEvent {
    SessionTransportEvent::ToolStarted(ToolStartedEvent {
        call_id: "shared".into(),
        name: "agent__explore".into(),
        summary: "inspect".into(),
        arguments: Some(r#"{"title":"Files","task":"inspect project"}"#.into()),
    })
}

fn shell_started() -> SessionTransportEvent {
    SessionTransportEvent::BackgroundShellStarted {
        task_id: "shared".into(),
        session_id: Some("parent".into()),
        command: "sleep 1".into(),
        title: None,
    }
}

#[test]
fn cancel_targets_the_selected_instances_task_and_notifies_subscribers() {
    let (_engine, ingress, events) = SessionEngine::new_published("parent");
    let handle = ingress.handle();
    events.send(start_agent()).unwrap();
    events.send(shell_started()).unwrap();
    events
        .send(SessionTransportEvent::SubagentRunReady {
            parent_session_id: "parent".into(),
            call_id: "shared".into(),
            run_id: "shared".into(),
            child_session_id: "child".into(),
        })
        .unwrap();
    let mut before = handle.subscribe().unwrap();
    assert_eq!(before.view.tasks.items().len(), 2);
    assert_eq!(before.view.tasks.items()[0].title, "Files");
    assert_eq!(before.view.tasks.items()[0].detail, "inspect project");
    assert!(
        !handle
            .cancel_task(SessionTaskKind::Subagent, "unknown")
            .unwrap()
    );
    assert!(
        handle
            .cancel_task(SessionTaskKind::Subagent, "shared")
            .unwrap()
    );
    assert!(matches!(
        before.events.try_recv().unwrap(),
        SessionTransportEvent::TaskStopChanged {
            kind: SessionTaskKind::Subagent,
            outcome: SessionTaskStopOutcome::Finished,
            ..
        }
    ));
    let after = handle.subscribe().unwrap();
    let [shell] = after.view.tasks.items() else {
        panic!("only the shell should remain")
    };
    assert_eq!(shell.kind, SessionTaskKind::Shell);
    assert_eq!(shell.status, SessionTaskStatus::Running);
}

#[test]
fn stopping_survives_turn_end_and_unrelated_child_events_until_the_task_finishes() {
    let (_engine, ingress, events) = SessionEngine::new_published("parent");
    let handle = ingress.handle();
    events.send(start_agent()).unwrap();
    events.send(shell_started()).unwrap();
    let mut result =
        ToolFinishedEvent::new("shared", "agent__explore", "running", ToolOutcome::Success);
    result.output =
        Some(r#"{"data":{"active":true,"run_id":"run","child_session_id":"child"}}"#.into());
    events
        .send(SessionTransportEvent::ToolFinished(result))
        .unwrap();
    events
        .send(SessionTransportEvent::TaskStopChanged {
            session_id: "parent".into(),
            kind: SessionTaskKind::Subagent,
            id: "run".into(),
            outcome: SessionTaskStopOutcome::Requested,
        })
        .unwrap();
    events
        .send(SessionTransportEvent::TurnFinished {
            outcome: TurnOutcome::Completed,
        })
        .unwrap();
    events
        .send(SessionTransportEvent::BackgroundShellCompleted {
            task_id: "shared".into(),
            session_id: Some("other".into()),
        })
        .unwrap();
    events
        .send(SessionTransportEvent::ChildSessionEvent {
            child_session_id: "other".into(),
            agent_name: None,
            parent_tool_call_id: Some("shared".into()),
            event: SessionEvent::ToolCancelled(ToolCancelledEvent::new("shared", "agent__explore")),
        })
        .unwrap();
    let mut current = handle.subscribe().unwrap();
    let [agent, shell] = current.view.tasks.items() else {
        panic!("expected both tasks")
    };
    assert_eq!(agent.status, SessionTaskStatus::Stopping);
    assert_eq!(agent.child_session_id.as_deref(), Some("child"));
    assert_eq!(shell.kind, SessionTaskKind::Shell);
    assert!(
        handle
            .cancel_task(SessionTaskKind::Subagent, "run")
            .unwrap()
    );
    assert!(current.events.try_recv().is_err());
    let mut wait = ToolFinishedEvent::new("wait", TOOL_AGENT_WAIT, "done", ToolOutcome::Success);
    wait.output = Some(r#"{"data":{"active":false,"run_id":"run"}}"#.into());
    events
        .send(SessionTransportEvent::ToolFinished(wait))
        .unwrap();
    assert_eq!(
        handle.subscribe().unwrap().view.tasks.items(),
        std::slice::from_ref(shell)
    );
}
