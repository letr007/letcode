use super::*;
use crate::session::{
    AssistantDeltaEvent, InteractionError, PermissionRequestEvent, PermissionResponse,
    SessionEngine, ToolStartedEvent,
};

#[tokio::test]
async fn child_subscriptions_and_pending_requests_belong_to_one_activation() {
    let (_engine, ingress, _) = SessionEngine::new_published("parent");
    let parent = ingress.handle();
    let mut events = parent.subscribe().unwrap().events;
    let first = register_test_child(&parent, "child", "run-1");
    let sender = first.events();
    assert!(matches!(
        events.try_recv(),
        Ok(SessionTransportEvent::ChildSessionEvent {
            event: SessionEvent::TurnStarted,
            ..
        })
    ));
    let delta = AssistantDeltaEvent::new("draft");
    sender
        .send(SessionTransportEvent::AssistantDelta(delta.clone()))
        .unwrap();
    let mut tool = ToolStartedEvent::new("call", "shell", "inspect");
    tool.arguments = Some("arguments".into());
    sender
        .send(SessionTransportEvent::ToolStarted(tool.clone()))
        .unwrap();
    assert!(matches!(
        events.try_recv(),
        Ok(SessionTransportEvent::ChildSessionEvent {
            event: SessionEvent::ToolStarted(ToolStartedEvent {
                arguments: None,
                ..
            }),
            ..
        })
    ));
    let mut child = parent.subscribe_child("child").unwrap();
    assert_eq!(
        child.live_events(),
        vec![
            SessionEvent::AssistantDelta(delta),
            SessionEvent::ToolStarted(tool)
        ]
    );
    let interactions = first.interactions();
    let answer = interactions.permission(
        None,
        PermissionRequestEvent::new("call", "shell", "inspect"),
        Some("child".into()),
        Some("explorer".into()),
        None,
    );
    tokio::pin!(answer);
    assert!(futures_util::poll!(&mut answer).is_pending());
    let SessionTransportEvent::ChildPermissionRequested { id, .. } = events.try_recv().unwrap()
    else {
        panic!()
    };
    assert!(
        matches!(child.events.try_recv(), Ok(SessionTransportEvent::PermissionRequested { id: child_id, .. }) if id == child_id)
    );
    drop(first);
    assert!(answer.await.is_err());
    assert_eq!(
        ingress
            .manager()
            .respond_permission(id, PermissionResponse::AllowOnce),
        Err(InteractionError::Closed)
    );
    assert!(parent.subscribe().unwrap().view.interactions.is_empty());
    assert!(matches!(
        child.events.try_recv(),
        Ok(SessionTransportEvent::InteractionEnded { .. })
    ));
    assert!(matches!(
        child.events.try_recv(),
        Ok(SessionTransportEvent::TurnFinished {
            outcome: TurnOutcome::Interrupted
        })
    ));
    assert!(child.events.recv().await.is_none());
    let _second = register_test_child(&parent, "child", "run-2");
    let next = parent.subscribe_child("child").unwrap();
    assert_ne!(next.instance_id, child.instance_id);
    assert!(sender.send(SessionTransportEvent::Done).is_err());
    ingress.shutdown().unwrap();
    assert!(parent.subscribe_child("child").is_none());
}

#[tokio::test]
async fn child_log_failure_stops_the_run_and_leaves_the_parent_available() {
    let directory = tempfile::tempdir().unwrap();
    let sessions = directory.path();
    let mut recorder = TranscriptRecorder::create(sessions).unwrap();
    recorder.record_session_started("test/model").unwrap();
    let id = recorder.session_id().to_owned();
    let (_engine, ingress, _) = SessionEngine::new_published(&id);
    let parent = ingress.handle();
    let pool = parent.0.subagents.clone();
    let mut agent = Agent::new("model", 2, 4);
    agent.set_primary_route(crate::configuration::ModelRoute::new("test", "model"));
    let input = crate::tool::normalize_subagent_input(
        "agent__explore",
        &serde_json::json!({"task":"inspect", "background":true}),
    )
    .unwrap();
    let started = pool
        .start_named_governed(
            &agent,
            "explorer",
            crate::agent::SubagentInvocation {
                prompt: input.objective.clone(),
                input,
                model: None,
                parent_tool_call_id: None,
            },
            sessions,
            id.clone(),
            "turn-1".into(),
            Some(Arc::new(Mutex::new(recorder))),
            None,
        )
        .unwrap();
    let child_id = started.receipt().child_session_id.clone();
    let mut child = parent.subscribe_child(&child_id).unwrap();
    assert!(child.records.iter().any(|record| matches!(&record.event,
        crate::event_store::TranscriptEvent::SubagentDelegation { run_id, .. } if run_id == started.run_id())));
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        pool.complete_started_run_with_executor(started, |_, _, child, _, _, _| {
            Box::pin(async move {
                {
                    let mut recorder = child.lock().unwrap();
                    recorder.replace_sink_for_test(crate::event_store::sync_failing_sink(
                        Arc::default(),
                    ));
                    recorder.record_assistant_message("reply").unwrap_err();
                }
                std::future::pending().await
            })
        }),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(result.status, SubagentStatus::Failed);
    assert!(matches!(
        child.events.try_recv(),
        Ok(SessionTransportEvent::Error(_))
    ));
    assert!(matches!(
        child.events.try_recv(),
        Ok(SessionTransportEvent::TurnFinished {
            outcome: TurnOutcome::Failed
        })
    ));
    assert!(child.events.recv().await.is_none());
    assert!(parent.subscribe_child(&child_id).is_none());
    assert!(ingress.manager().get(&id).unwrap().subscribe().is_ok());
}

#[tokio::test]
async fn nested_progress_and_questions_reach_the_direct_parent_and_root_once() {
    let (_engine, ingress, root_tx) = SessionEngine::new_published("root");
    let root = ingress.handle();
    let parent = register_test_child(&root, "member", "first");
    root_tx
        .send(SessionTransportEvent::ToolStarted(ToolStartedEvent::new(
            "call",
            "agent__explore",
            "root task",
        )))
        .unwrap();
    parent
        .events()
        .send(SessionTransportEvent::ToolStarted(ToolStartedEvent::new(
            "call",
            "agent__explore",
            "inspect",
        )))
        .unwrap();
    let mut parent_events = root.subscribe_child("member").unwrap().events;
    let mut root_events = root.subscribe().unwrap().events;
    let nested = ingress
        .manager()
        .register_child(
            &root,
            "second",
            "member",
            "explorer",
            Some("call".into()),
            SessionView::new(crate::session::SessionEngineProjection {
                session_id: "nested".into(),
                ..Default::default()
            }),
            None,
        )
        .unwrap();
    for (events, expected) in [(&mut parent_events, Some("call")), (&mut root_events, None)] {
        assert!(
            matches!(events.try_recv(), Ok(SessionTransportEvent::ChildSessionEvent {
            child_session_id, event: SessionEvent::TurnStarted, parent_tool_call_id, ..
        }) if child_session_id == "nested" && parent_tool_call_id.as_deref() == expected)
        );
    }
    let tasks = nested.parent_events().unwrap();
    tasks
        .send(SessionTransportEvent::SubagentRunReady {
            background: false,
            parent_session_id: "member".into(),
            call_id: "call".into(),
            run_id: "second".into(),
            child_session_id: "nested".into(),
        })
        .unwrap();
    assert!(matches!(
        parent_events.try_recv(),
        Ok(SessionTransportEvent::SubagentRunReady { .. })
    ));
    let view = root.subscribe_child("member").unwrap().view;
    let [task] = view.tasks.items() else { panic!() };
    assert_eq!(task.stop_id.as_deref(), Some("second"));
    assert_eq!(task.id, "second");
    let root_view = root.subscribe().unwrap().view;
    let [root_task] = root_view.tasks.items() else {
        panic!()
    };
    assert!(root_task.child_session_id.is_none() && root_task.stop_id.is_none());
    let request = crate::tool::QuestionRequest {
        questions: vec![crate::tool::QuestionSpec {
            question: "Directory?".into(),
            header: "Directory".into(),
            multiple: false,
            options: Vec::new(),
        }],
    };
    let scope = nested.interactions();
    let reply = scope.question(None, request, Some("nested".into()));
    tokio::pin!(reply);
    assert!(futures_util::poll!(&mut reply).is_pending());
    let SessionTransportEvent::ChildQuestionRequested { id, .. } =
        parent_events.try_recv().unwrap()
    else {
        panic!()
    };
    assert!(
        matches!(root_events.try_recv(), Ok(SessionTransportEvent::ChildQuestionRequested { id: root_id, .. }) if root_id == id)
    );
    assert!(
        root.subscribe_child("member")
            .unwrap()
            .view
            .interactions
            .contains_key(&id)
    );
    let answer = crate::tool::QuestionResponse {
        answers: vec![vec!["src".into()]],
    };
    ingress
        .manager()
        .answer_question(id, answer.clone())
        .unwrap();
    assert_eq!(reply.await.unwrap(), answer);
    for events in [&mut parent_events, &mut root_events] {
        assert!(
            matches!(events.try_recv(), Ok(SessionTransportEvent::InteractionEnded { id: ended, .. }) if ended == id)
        );
        assert!(events.is_empty());
    }

    nested.finish(SubagentStatus::Completed);
    tasks
        .send(SessionTransportEvent::BackgroundSubagentCompleted {
            parent_session_id: "member".into(),
            parent_tool_call_id: Some("call".into()),
            result: crate::session::subagent::SubagentRunSummary {
                run_id: "second".into(),
                child_session_id: "nested".into(),
                agent_name: "explorer".into(),
                status: SubagentStatus::Completed,
                summary: "done".into(),
                failure_kind: None,
                plain_result: true,
                structured_result:
                    crate::session::subagent::StructuredSubagentResult::from_runtime_status(
                        SubagentStatus::Completed,
                        "done".into(),
                        "second",
                        "nested",
                    ),
            },
        })
        .unwrap();
    for events in [&mut parent_events, &mut root_events] {
        assert!(matches!(
            events.try_recv(),
            Ok(SessionTransportEvent::ChildSessionEvent {
                event: SessionEvent::TurnFinished { .. },
                ..
            })
        ));
    }
    assert!(matches!(
        parent_events.try_recv(),
        Ok(SessionTransportEvent::BackgroundSubagentCompleted { .. })
    ));
    assert!(root_events.is_empty());
    assert!(
        root.subscribe_child("member")
            .unwrap()
            .view
            .tasks
            .items()
            .is_empty()
    );
}
