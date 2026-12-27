use super::*;
use crate::projection::workflow_state::{TodoItem, TodoStatus};
use crate::session::{InteractionId, SessionManager, SessionScope, SessionStartup};

async fn question(events: &mut mpsc::UnboundedReceiver<SessionTransportEvent>) -> InteractionId {
    loop {
        match events.recv().await.unwrap() {
            SessionTransportEvent::QuestionRequested { id, .. } => return id,
            SessionTransportEvent::Error(error) => panic!("{}", error.message),
            SessionTransportEvent::TurnFinished { outcome } => panic!("unexpected {outcome:?}"),
            _ => {}
        }
    }
}

async fn completed(events: &mut mpsc::UnboundedReceiver<SessionTransportEvent>) {
    loop {
        match events.recv().await.unwrap() {
            SessionTransportEvent::TurnFinished { outcome } => {
                assert_eq!(outcome, TurnOutcome::Completed);
                return;
            }
            SessionTransportEvent::Error(error) => panic!("{}", error.message),
            _ => {}
        }
    }
}

fn fixture(
    root: &std::path::Path,
    address: std::net::SocketAddr,
) -> (SessionManager, SessionStartup) {
    let sessions = root.join("sessions");
    let path = root.join("letcode.toml");
    fs::write(
        &path,
        format!(
            r#"config_version = 1
active_provider = "test"
[global]
redact = false
sessions_dir = "{}"
[subagents]
mode = "swarm"
[providers.test]
protocol = "responses"
model = "default"
[providers.test.auth]
type = "bearer"
credential = "test-key"
[providers.test.endpoints]
base_url = "http://{address}"
[providers.test.models.default.capabilities]
tools = true
[providers.test.models.selected.capabilities]
tools = true
reasoning = true
[providers.test.models.selected.generation]
reasoning_efforts = ["low", "high"]
"#,
            toml_path(&sessions)
        ),
    )
    .unwrap();
    let config = AppConfig::load_from_path(&path).unwrap();
    let workspace = Arc::new(crate::workspace::Workspace::open(root).unwrap());
    let guidance =
        crate::guidance::Guidance::load(Arc::clone(&workspace), &config.config_dir, &config.memory)
            .unwrap();
    (
        SessionManager::new(workspace, sessions),
        SessionStartup {
            snapshot: watched(&config),
            guidance: Arc::new(guidance),
            installation_id: "test".into(),
            follow_selection: true,
        },
    )
}

async fn serve_side_requests(listener: tokio::net::TcpListener) -> Vec<serde_json::Value> {
    let args = serde_json::to_string(&expected_question_request()).unwrap();
    let question = stub_call_sse("question", &args);
    let answer = stub_text_sse().replace(STUB_ANSWER, "side-reply");
    let mut bodies = Vec::new();
    for body in [
        question.replace("call-1", "parent-call"),
        question.replace("call-1", "side-call"),
        answer.clone(),
        stub_text_sse().replace(STUB_ANSWER, "parent-later"),
        stub_call_sse(
            "agent__send",
            r#"{"session_id":"parent","message":"send-attempt"}"#,
        ),
        stub_call_sse("peer__discover", "{}").replace("call-1", "peer-call"),
        answer,
    ] {
        let (mut socket, _) = listener.accept().await.unwrap();
        bodies.push(read_question_stub_request(&mut socket).await);
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        socket.write_all(response.as_bytes()).await.unwrap();
    }
    bodies
}

#[tokio::test]
async fn side_opens_during_a_tool_and_keeps_its_snapshot_private() {
    tokio::time::timeout(Duration::from_secs(30), async {
        let root = tempfile::tempdir().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (manager, startup) = fixture(root.path(), listener.local_addr().unwrap());
        let stub = tokio::spawn(serve_side_requests(listener));
        let mut recorder = TranscriptRecorder::create(manager.sessions_dir()).unwrap();
        recorder.record_session_started("test/selected").unwrap();
        recorder.record_session_title("parent-title").unwrap();
        recorder
            .record_fast_mode_changed(
                "test/selected".into(),
                Some(crate::model::service_tier::FastModeTier::Fast),
            )
            .unwrap();
        recorder
            .record_subagents_policy(&startup.snapshot.config.subagents)
            .unwrap();
        recorder.record_user_message("parent-earlier").unwrap();
        recorder.record_assistant_message("parent-reply").unwrap();
        recorder
            .record_todo_snapshot(vec![TodoItem {
                id: "1".into(),
                content: "parent-plan".into(),
                status: TodoStatus::Pending,
            }])
            .unwrap();
        recorder
            .record_internal_continuation(
                "parent-continue",
                crate::event_store::InternalContinuationSource::AutoContinue,
            )
            .unwrap();
        let id = recorder.session_id().to_owned();
        drop(recorder);
        let mut main = manager.resume(startup, &id).unwrap().engine;
        let input = main.take_ingress();
        let mut events = main.take_event_egress().into_receiver();
        input
            .submit(SessionCommand::SetPermissionMode(
                crate::configuration::PermissionMode::Safe,
            ))
            .unwrap();
        input
            .submit(SessionCommand::SetReasoningEffort(
                ModelReasoningEffort::High,
            ))
            .unwrap();
        input
            .submit(SessionCommand::SubmitPrompt("parent-working".into()))
            .unwrap();
        let parent_id = question(&mut events).await;
        let parent = input.handle();
        assert!(parent.subscribe().unwrap().view.running);
        let (mut side, projection) = tokio::task::spawn_blocking(move || parent.open_side())
            .await
            .unwrap()
            .unwrap();
        assert_ne!(projection.session_id, id);
        assert_eq!(projection.model_id, "test/selected");
        assert_eq!(projection.permission_mode_label, "safe");
        assert_eq!(projection.session_title, None);
        assert_eq!(projection.fast_mode_tier, None);
        let right = side.take_ingress();
        let mut right_events = side.take_event_egress().into_receiver();
        let view = right.handle().subscribe().unwrap().view;
        assert!(view.todos.is_empty() && view.interactions.is_empty() && !view.running);
        assert_eq!(view.reasoning_effort, Some(ModelReasoningEffort::High));
        right
            .submit(SessionCommand::SubmitPrompt("side-first".into()))
            .unwrap();
        let side_id = question(&mut right_events).await;
        let response = |answer: &str| QuestionResponse {
            answers: vec![vec![answer.to_string()]],
        };
        assert!(
            manager
                .answer_question(side_id, response("Remote"))
                .is_err()
        );
        right
            .manager()
            .answer_question(side_id, response("Local"))
            .unwrap();
        completed(&mut right_events).await;
        assert!(
            input
                .handle()
                .subscribe()
                .unwrap()
                .view
                .interactions
                .contains_key(&parent_id)
        );
        assert!(manager.get(&projection.session_id).is_none());
        assert_eq!(manager.list(SessionScope::All).unwrap().len(), 1);
        assert!(right.manager().list(SessionScope::All).unwrap().is_empty());
        assert_eq!(fs::read_dir(root.path().join("peers")).unwrap().count(), 1);
        assert!(
            !right
                .manager()
                .sessions_dir()
                .join(format!("{}.jsonl", projection.session_id))
                .exists()
        );
        let local = right.manager().history(&projection.session_id).unwrap();
        let text = serde_json::to_string(&local).unwrap();
        assert!(text.contains("side-first"));
        assert!(!text.contains("parent-earlier"));
        manager
            .answer_question(parent_id, response("Remote"))
            .unwrap();
        completed(&mut events).await;
        right
            .submit(SessionCommand::SubmitPrompt("side-second".into()))
            .unwrap();
        completed(&mut right_events).await;
        let bodies = stub.await.unwrap();
        assert_eq!(bodies[0]["tools"], bodies[1]["tools"]);
        for index in [1, 2, 4] {
            let request = bodies[index].to_string();
            for included in [
                "parent-earlier",
                "parent-reply",
                "parent-working",
                "side-first",
                "/btw",
            ] {
                assert!(
                    request.contains(included),
                    "request {index} missing {included}"
                );
            }
            for excluded in [
                "parent-call",
                "parent-continue",
                "parent-plan",
                "parent-later",
            ] {
                assert!(
                    !request.contains(excluded),
                    "request {index} inherited {excluded}"
                );
            }
        }
        assert!(bodies[2].to_string().contains("side-call"));
        assert!(bodies[4].to_string().contains("side-reply"));
        assert!(
            bodies[5]
                .to_string()
                .contains("unavailable tool: agent__send")
        );
        assert!(bodies[6].to_string().contains("peer messaging unavailable"));
        assert!(!bodies[3].to_string().contains("side-first"));
        let scratch = right.manager().sessions_dir().to_owned();
        right.shutdown().unwrap();
        side.join().await.unwrap();
        assert!(!scratch.exists());
        assert!(input.handle().subscribe().is_ok());
        assert!(
            !serde_json::to_string(&manager.history(&id).unwrap())
                .unwrap()
                .contains("side-first")
        );
        input.shutdown().unwrap();
        main.join().await.unwrap();
        assert_eq!(manager.list(SessionScope::All).unwrap().len(), 1);
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn side_follows_the_selected_handle_after_new_and_resume() {
    tokio::time::timeout(Duration::from_secs(15), async {
        let root = tempfile::tempdir().unwrap();
        let (manager, startup) = fixture(root.path(), "127.0.0.1:1".parse().unwrap());
        let mut main = manager
            .create(
                startup,
                crate::session::settings::SessionInitialSettings {
                    model_id: Some("test/selected".into()),
                    ..Default::default()
                },
            )
            .unwrap()
            .engine;
        let input = main.take_ingress();
        let mut events = main.take_event_egress().into_receiver();
        let original = input.handle();
        original
            .0
            .transcript
            .upgrade()
            .unwrap()
            .lock()
            .unwrap()
            .record_user_message("kept")
            .unwrap();
        for command in [
            SessionCommand::NewSession,
            SessionCommand::ResumeSession(original.id().to_owned()),
        ] {
            let previous = input.handle();
            input.submit(command).unwrap();
            loop {
                match events.recv().await.unwrap() {
                    SessionTransportEvent::SessionStarted { .. }
                    | SessionTransportEvent::SessionResumed { .. } => break,
                    SessionTransportEvent::Error(error) => panic!("{}", error.message),
                    _ => {}
                }
            }
            assert!(previous.open_side().is_err());
            let selected = input.handle();
            let (mut side, projection) = selected.open_side().unwrap();
            assert_eq!(
                projection.model_id,
                selected.subscribe().unwrap().view.projection.model_id
            );
            side.take_ingress().shutdown().unwrap();
            side.join().await.unwrap();
        }
        assert_eq!(input.handle().id(), original.id());
        input.shutdown().unwrap();
        main.join().await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn side_uses_the_running_route_when_a_reload_removes_it() {
    tokio::time::timeout(Duration::from_secs(15), async {
        let root = tempfile::tempdir().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (manager, startup) = fixture(root.path(), listener.local_addr().unwrap());
        let mut main = manager.create(startup, crate::session::settings::SessionInitialSettings {
            model_id: Some("test/selected".into()), ..Default::default()
        }).unwrap().engine;
        let input = main.take_ingress();
        let mut events = main.take_event_egress().into_receiver();
        let path = root.path().join("letcode.toml");
        let config = fs::read_to_string(&path).unwrap();
        fs::write(&path, config.replace("models.selected", "models.replacement")).unwrap();
        loop {
            match events.recv().await.unwrap() {
                SessionTransportEvent::ModelCatalogUpdated(_) => break,
                SessionTransportEvent::Error(error) => panic!("{}", error.message),
                _ => {}
            }
        }
        let (mut side, projection) = input.handle().open_side().unwrap();
        assert_eq!(projection.model_id, "test/selected");
        let right = side.take_ingress();
        let mut replies = side.take_event_egress().into_receiver();
        right.submit(SessionCommand::SubmitPrompt("test retained route".into())).unwrap();
        let (mut socket, _) = listener.accept().await.unwrap();
        assert_eq!(read_question_stub_request(&mut socket).await["model"], "selected");
        let body = stub_text_sse();
        let response = format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        socket.write_all(response.as_bytes()).await.unwrap();
        completed(&mut replies).await;
        right.shutdown().unwrap();
        side.join().await.unwrap();
        input.shutdown().unwrap();
        main.join().await.unwrap();
    }).await.unwrap();
}
