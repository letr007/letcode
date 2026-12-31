use super::*;
use std::collections::BTreeMap;
use std::time::Duration;

use agent_client_protocol::schema::v1::{
    AudioContent, ElicitationAcceptAction, ElicitationFormCapabilities, ElicitationMode,
    ElicitationScope, ElicitationUrlCapabilities, MultiSelectItems, OtherElicitationAction,
    PromptRequest, ResourceLink, TextContent,
};
use agent_client_protocol::{Agent, Channel, Client};
use tokio::sync::oneshot;

use crate::agent::request_builder::ModelReasoningEffort;
use crate::server::acp::session_state::SessionSettings;
use crate::session::{SessionEngine, TurnOutcome};
use crate::tool::QuestionOption;

/// `bGV0Y29kZQ==` is "letcode".
const IMAGE_DATA: &str = "bGV0Y29kZQ==";

fn text_block(text: &str) -> ContentBlock {
    ContentBlock::Text(TextContent::new(text))
}

fn image_block(mime_type: &str) -> ContentBlock {
    ContentBlock::Image(ImageContent::new(IMAGE_DATA, mime_type))
}

#[test]
fn prompt_content_joins_text_blocks() {
    let content =
        prompt_content(&[text_block("first"), text_block("second")]).expect("text prompt");
    assert_eq!(content.text, "first\nsecond");
    assert!(content.attachments.is_empty());
}

#[test]
fn prompt_content_converts_image_blocks_into_engine_attachments() {
    let content = prompt_content(&[text_block("look at this"), image_block("image/png")])
        .expect("image prompt");

    assert_eq!(content.text, "look at this");
    assert_eq!(content.attachments.len(), 1);
    assert_eq!(content.attachments[0].mime, "image/png");
    assert_eq!(
        content.attachments[0].data_url,
        "data:image/png;base64,bGV0Y29kZQ=="
    );
    assert_eq!(content.display_text(), "look at this\n[Image: image/png]");
}

#[test]
fn prompt_content_accepts_an_image_without_text() {
    let content = prompt_content(&[image_block("image/jpeg")]).expect("image-only prompt");
    assert!(!content.is_empty());
    assert_eq!(content.attachments.len(), 1);
}

#[test]
fn prompt_content_rejects_unsupported_or_empty_content() {
    for block in [
        ContentBlock::Audio(AudioContent::new(IMAGE_DATA, "audio/wav")),
        ContentBlock::ResourceLink(ResourceLink::new("file", "file:///tmp/file")),
        image_block("application/pdf"),
        ContentBlock::Image(ImageContent::new("%%%", "image/png")),
    ] {
        let error = prompt_content(&[block]).expect_err("unsupported content");
        assert_eq!(error.code, ErrorCode::InvalidParams);
    }

    assert!(prompt_content(&[text_block("   ")]).is_err());
    assert!(prompt_content(&[]).is_err());
}

#[test]
fn timestamps_format_as_iso8601_utc() {
    assert_eq!(iso8601_utc(0), "1970-01-01T00:00:00Z");
    assert_eq!(iso8601_utc(1_700_000_000_000), "2023-11-14T22:13:20Z");
    assert_eq!(
        iso8601_utc(1_709_164_800_123),
        "2024-02-29T00:00:00Z",
        "a leap day keeps its date"
    );
}

#[test]
fn commands_map_to_the_report_that_answers_them() {
    assert_eq!(
        command_outcome(&SessionCommand::SetPermissionMode(PermissionMode::Yolo)),
        Some(CommandOutcome::Mode)
    );
    assert_eq!(
        command_outcome(&SessionCommand::SetModel("test/model".into())),
        Some(CommandOutcome::Model)
    );
    assert_eq!(
        command_outcome(&SessionCommand::SetReasoningEffort(
            ModelReasoningEffort::High
        )),
        Some(CommandOutcome::ReasoningEffort)
    );
    for (command, outcome) in [
        (SessionCommand::ToggleFastMode, CommandOutcome::FastMode),
        (SessionCommand::Compact, CommandOutcome::Compaction),
        (SessionCommand::NewSession, CommandOutcome::Session),
        (
            SessionCommand::ResumeSession("session-1".into()),
            CommandOutcome::Session,
        ),
        (SessionCommand::Undo, CommandOutcome::History),
        (SessionCommand::Redo, CommandOutcome::History),
    ] {
        assert_eq!(command_outcome(&command), Some(outcome), "{command:?}");
    }
    assert_eq!(
        command_outcome(&SessionCommand::ShowHistoryTree),
        None,
        "a command no engine report answers is not dispatched"
    );
}

#[test]
fn a_compaction_that_commits_nothing_states_why() {
    assert_eq!(
        compaction_error(&[]).message,
        "letcode could not compact the session context"
    );
    assert_eq!(
        compaction_error(&["context is already within budget".to_string()]).message,
        "letcode could not compact the session context: context is already within budget"
    );
}

fn permission_request(can_allow_always: bool) -> PermissionRequestEvent {
    let mut event = PermissionRequestEvent::new("call-1", "shell__exec", "Run cargo test");
    event.can_allow_always = can_allow_always;
    event.grant_summary = can_allow_always.then(|| "Allow cargo test always".to_string());
    event
}

#[test]
fn permission_options_offer_repeat_grants_only_when_available() {
    let repeatable = permission_options(&permission_request(true));
    assert_eq!(
        repeatable
            .iter()
            .map(|option| (option.option_id.0.to_string(), option.kind))
            .collect::<Vec<_>>(),
        vec![
            (
                PERMISSION_ALLOW_ONCE.to_string(),
                PermissionOptionKind::AllowOnce
            ),
            (
                PERMISSION_ALLOW_ALWAYS.to_string(),
                PermissionOptionKind::AllowAlways
            ),
            (
                PERMISSION_REJECT.to_string(),
                PermissionOptionKind::RejectOnce
            ),
        ]
    );
    assert_eq!(
        repeatable[1].name, "Allow cargo test always",
        "the grant summary labels the repeat option"
    );

    let once = permission_options(&permission_request(false));
    assert_eq!(once.len(), 2);
    assert!(
        once.iter()
            .all(|option| option.option_id.0.as_ref() != PERMISSION_ALLOW_ALWAYS)
    );
}

#[test]
fn permission_decisions_map_returned_option_ids() {
    assert!(matches!(
        permission_decision(PERMISSION_ALLOW_ONCE, false),
        PermissionResponse::AllowOnce
    ));
    assert!(matches!(
        permission_decision(PERMISSION_ALLOW_ALWAYS, true),
        PermissionResponse::AllowAlways
    ));
    assert!(matches!(
        permission_decision(PERMISSION_REJECT, true),
        PermissionResponse::Deny
    ));
    assert!(matches!(
        permission_decision("future_option", true),
        PermissionResponse::Deny
    ));
    assert!(
        matches!(
            permission_decision(PERMISSION_ALLOW_ALWAYS, false),
            PermissionResponse::Deny
        ),
        "a repeat grant the engine did not offer is not granted"
    );
}

#[test]
fn permission_tool_call_labels_child_requests_with_their_origin() {
    let event = permission_request(true);
    let parent = permission_tool_call(&event, None);
    assert_eq!(parent.fields.title.as_deref(), Some("Run cargo test"));

    let child = permission_tool_call(&event, Some("fixer"));
    assert_eq!(child.fields.title.as_deref(), Some("fixer: Run cargo test"));
    assert_eq!(child.fields.kind, Some(ToolKind::Other));
}

/// A question request with one single-choice and one multiple-choice
/// question, which are the two shapes the question tool validates.
fn question_request() -> QuestionRequest {
    QuestionRequest {
        questions: vec![
            QuestionSpec {
                question: "Which parser path should run?".to_string(),
                header: "Path".to_string(),
                options: vec![
                    QuestionOption {
                        label: "Fast".to_string(),
                        description: "Skip validation".to_string(),
                    },
                    QuestionOption {
                        label: "Safe".to_string(),
                        description: "Validate everything".to_string(),
                    },
                ],
                multiple: false,
            },
            QuestionSpec {
                question: "Which checks should run?".to_string(),
                header: "Checks".to_string(),
                options: vec![
                    QuestionOption {
                        label: "clippy".to_string(),
                        description: "Lints".to_string(),
                    },
                    QuestionOption {
                        label: "test".to_string(),
                        description: "Tests".to_string(),
                    },
                ],
                multiple: true,
            },
        ],
    }
}

/// The response of a client that filled the form in.
fn accepted(content: Vec<(&str, ElicitationContentValue)>) -> CreateElicitationResponse {
    CreateElicitationResponse::new(ElicitationAction::Accept(
        ElicitationAcceptAction::new().content(
            content
                .into_iter()
                .map(|(name, value)| (name.to_string(), value))
                .collect::<BTreeMap<_, _>>(),
        ),
    ))
}

#[test]
fn question_forms_need_the_client_to_advertise_form_elicitation() {
    assert!(
        !elicitation_form_supported(&ClientCapabilities::new()),
        "a client that advertises nothing cannot render a form"
    );
    let url_only = ClientCapabilities::new()
        .elicitation(ElicitationCapabilities::new().url(ElicitationUrlCapabilities::new()));
    assert!(
        !elicitation_form_supported(&url_only),
        "a URL elicitation carries no answer to a question"
    );
    let forms = ClientCapabilities::new()
        .elicitation(ElicitationCapabilities::new().form(ElicitationFormCapabilities::new()));
    assert!(elicitation_form_supported(&forms));
}

#[test]
fn a_question_form_carries_a_required_field_per_question() {
    let request = question_elicitation("session-1", &question_request());

    assert_eq!(
        request.message,
        "Which parser path should run?\nWhich checks should run?"
    );
    let ElicitationMode::Form(form) = &request.mode else {
        panic!("expected a form elicitation");
    };
    assert_eq!(
        form.scope,
        ElicitationScope::Session(ElicitationSessionScope::new("session-1".to_string()))
    );

    let schema = &form.requested_schema;
    assert_eq!(schema.properties.len(), 2);
    assert_eq!(
        schema.required,
        Some(vec!["question_1".to_string(), "question_2".to_string()])
    );

    let Some(ElicitationPropertySchema::String(path)) = schema.properties.get("question_1") else {
        panic!("expected a single-choice field");
    };
    assert_eq!(path.title.as_deref(), Some("Path"));
    assert_eq!(
        path.description.as_deref(),
        Some("Which parser path should run?")
    );
    assert_eq!(
        path.one_of
            .as_ref()
            .expect("the field offers choices")
            .iter()
            .map(|option| (
                option.value.as_str(),
                option.title.as_str(),
                option.description.as_deref()
            ))
            .collect::<Vec<_>>(),
        vec![
            ("Fast", "Fast", Some("Skip validation")),
            ("Safe", "Safe", Some("Validate everything")),
        ]
    );

    let Some(ElicitationPropertySchema::Array(checks)) = schema.properties.get("question_2") else {
        panic!("expected a multiple-choice field");
    };
    assert_eq!(checks.title.as_deref(), Some("Checks"));
    assert_eq!(checks.min_items, Some(1), "a question needs an answer");
    let MultiSelectItems::Titled(items) = &checks.items else {
        panic!("expected titled choices");
    };
    assert_eq!(
        items
            .options
            .iter()
            .map(|option| (option.value.as_str(), option.description.as_deref()))
            .collect::<Vec<_>>(),
        vec![("clippy", Some("Lints")), ("test", Some("Tests"))]
    );
}

#[test]
fn an_accepted_form_returns_the_selected_labels() {
    let answers = question_answers(
        &question_request(),
        accepted(vec![
            (
                "question_1",
                ElicitationContentValue::String("Safe".to_string()),
            ),
            (
                "question_2",
                ElicitationContentValue::StringArray(vec![
                    "clippy".to_string(),
                    "test".to_string(),
                ]),
            ),
        ]),
    )
    .expect("the client filled the form in");
    assert_eq!(
        answers.answers,
        vec![
            vec!["Safe".to_string()],
            vec!["clippy".to_string(), "test".to_string()]
        ]
    );
}

#[test]
fn an_accepted_form_answers_only_with_labels_the_client_chose() {
    let answers = question_answers(
        &question_request(),
        accepted(vec![
            ("question_1", ElicitationContentValue::Boolean(true)),
            (
                "question_2",
                ElicitationContentValue::StringArray(vec!["  ".to_string()]),
            ),
            ("question_9", ElicitationContentValue::from("stray")),
        ]),
    )
    .expect("the client filled the form in");
    assert_eq!(answers.answers, vec![Vec::<String>::new(), Vec::new()]);
}

#[test]
fn a_declined_or_cancelled_form_leaves_the_questions_unanswered() {
    let request = question_request();
    for (action, reason) in [
        (
            ElicitationAction::Decline,
            "the user declined to answer the questions",
        ),
        (
            ElicitationAction::Cancel,
            "the client cancelled the questions",
        ),
    ] {
        let reported = question_answers(&request, CreateElicitationResponse::new(action))
            .expect_err("the client did not answer");
        assert_eq!(reported, reason);
    }

    let unknown =
        ElicitationAction::Other(OtherElicitationAction::new("teleport", BTreeMap::new()));
    let reported = question_answers(&request, CreateElicitationResponse::new(unknown))
        .expect_err("an unrecognized action answers nothing");
    assert!(reported.contains("teleport"), "{reported}");
}

/// A driver that owns a session and no engine, for the client round trips a
/// test exercises directly.
fn driver(elicitation_forms: bool) -> Driver {
    let settings = SessionSettings::new(Vec::new(), None);
    Driver::new(
        "session-1".to_string(),
        SessionState::new("auto", "test/model", &settings),
        elicitation_forms,
    )
}

async fn drive_events(
    driver: &mut Driver,
    connection: &ConnectionTo<Client>,
    ingress: &SessionEngineIngress,
    events: &mut mpsc::UnboundedReceiver<SessionTransportEvent>,
) -> Result<(), Error> {
    while let Some(event) = std::future::poll_fn(|cx| driver.poll_event(cx, events)).await {
        driver.handle_event(connection, ingress.manager(), event)?;
    }
    Ok(())
}

async fn ask_over_acp(
    elicitation_forms: bool,
    answer: CreateElicitationResponse,
) -> (
    Result<QuestionResponse, String>,
    Option<CreateElicitationRequest>,
) {
    let (agent_transport, client_transport) = Channel::duplex();
    let (answers_tx, answers_rx) = oneshot::channel();
    let (forms_tx, mut forms_rx) = mpsc::unbounded_channel();
    let agent = Agent
        .builder()
        .connect_with(agent_transport, async move |connection| {
            let (_engine, ingress, _egress) = SessionEngine::new();
            let mut driver = driver(elicitation_forms);
            let (events, mut event_rx) = mpsc::unbounded_channel();
            let request = question_request();
            let id = ingress.manager().test_question(answers_tx, &request);
            events
                .send(SessionTransportEvent::QuestionRequested { request, id })
                .unwrap();
            tokio::select! {
                result = drive_events(&mut driver, &connection, &ingress, &mut event_rx) => {
                    result?;
                    panic!("driver stopped before the question was answered");
                }
                answers = answers_rx => Ok(answers.expect("the question was answered")),
            }
        });
    let client = Client
        .builder()
        .on_receive_request(
            {
                let forms_tx = forms_tx.clone();
                async move |request: CreateElicitationRequest, responder, _connection| {
                    forms_tx
                        .send(request)
                        .map_err(agent_client_protocol::Error::into_internal_error)?;
                    responder.respond(answer.clone())?;
                    Ok(())
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .connect_with(client_transport, async move |connection| {
            // The client stays connected until the agent has the round trip
            // it asked for, rather than closing under it.
            connection.incoming_closed().await;
            Ok(())
        });
    let (agent_result, client_result) = tokio::join!(agent, client);
    let answers = agent_result.expect("ACP agent connection failed");
    client_result.expect("ACP client connection failed");
    (answers, forms_rx.try_recv().ok())
}

mod integration_tests {
    use super::*;

    #[tokio::test(flavor = "current_thread")]
    async fn slash_prompts_wait_for_their_own_command_result() {
        use crate::session::SessionTransportEvent as Event;
        use crate::session::engine::{SessionEngineCommand, SessionEngineControl};

        let notice = |id: NoticeId| {
            Event::Notice(crate::session::NoticeEvent::info(id.key()).with_message_id(id))
        };
        for (text, result, expected) in [
            (
                "/compact",
                Event::CompactionCancelled,
                Some(StopReason::Cancelled),
            ),
            (
                "/compact",
                Event::CompactionCommitted { summary: None },
                Some(StopReason::EndTurn),
            ),
            (
                "/compact",
                Event::Error(ErrorEvent::new("missing credentials")),
                None,
            ),
            ("/compact", notice(NoticeId::TurnRunning), None),
            (
                "/fast off",
                Event::FastModeChanged { enabled: false },
                Some(StopReason::EndTurn),
            ),
            (
                "/fast fast",
                notice(NoticeId::FastModeUnavailableForModel),
                None,
            ),
            ("/undo", notice(NoticeId::HistoryAtStart), None),
        ] {
            tokio::time::timeout(Duration::from_secs(30), async {
                let (agent_transport, client_transport) = Channel::duplex();
                let (requests_tx, mut requests_rx) = mpsc::unbounded_channel();
                let agent = Agent
                    .builder()
                    .on_receive_request(
                        async move |request: PromptRequest, responder, _connection| {
                            requests_tx
                                .send(SessionRequest::Prompt {
                                    prompt: request.prompt,
                                    responder,
                                })
                                .map_err(Error::into_internal_error)?;
                            Ok(())
                        },
                        agent_client_protocol::on_receive_request!(),
                    )
                    .connect_with(agent_transport, async move |connection| {
                        let (mut engine, ingress, _egress) = SessionEngine::new();
                        let mut driver = driver(false);
                        let request = requests_rx.recv().await.unwrap();
                        assert!(driver.handle_request(&ingress, request).is_none());
                        let SessionEngineControl::Command(SessionEngineCommand::Request(command)) =
                            engine.try_recv_control().unwrap()
                        else {
                            panic!("expected a session command");
                        };
                        for event in [
                            Event::CompactionCancelled,
                            Event::CompactionCommitted { summary: None },
                            Event::CompactionNoProgress {
                                blockers: vec!["automatic".into()],
                            },
                            Event::CompactionFailed,
                            notice(NoticeId::ChangeQueued),
                            notice(NoticeId::SavedFastModeUnavailable),
                            Event::Notice(crate::session::NoticeEvent::info("peer notice")),
                            Event::Error(ErrorEvent::new("peer error")),
                            Event::TurnFinished {
                                outcome: TurnOutcome::Completed,
                            },
                        ] {
                            driver.handle_event(&connection, ingress.manager(), event)?;
                            assert!(driver.pending_command.is_some(), "{text}");
                        }
                        if matches!(command, SessionCommand::Compact) {
                            driver.handle_event(
                                &connection,
                                ingress.manager(),
                                Event::ManualCompactionStarted,
                            )?;
                            driver.handle_event(
                                &connection,
                                ingress.manager(),
                                notice(NoticeId::HistoryNothingToRedo),
                            )?;
                            assert!(driver.pending_command.as_ref().unwrap().accepted);
                        }
                        if matches!(result, SessionTransportEvent::CompactionCancelled) {
                            driver.handle_request(&ingress, SessionRequest::Cancel);
                            assert!(matches!(
                                engine.try_recv_control(),
                                Ok(SessionEngineControl::Command(
                                    SessionEngineCommand::CancelManualCompaction
                                ))
                            ));
                            assert!(driver.pending_command.is_some());
                        }
                        driver.handle_event(&connection, ingress.manager(), result)?;
                        driver.handle_event(
                            &connection,
                            ingress.manager(),
                            SessionTransportEvent::TurnFinished {
                                outcome: TurnOutcome::Completed,
                            },
                        )?;
                        driver.handle_event(
                            &connection,
                            ingress.manager(),
                            SessionTransportEvent::Done,
                        )?;
                        assert!(driver.pending_command.is_none());
                        connection.incoming_closed().await;
                        Ok(())
                    });
                let client =
                    Client
                        .builder()
                        .connect_with(client_transport, async move |connection| {
                            let response = connection
                                .send_request(PromptRequest::new(
                                    SessionId::new("session-1"),
                                    vec![text_block(text)],
                                ))
                                .block_task()
                                .await;
                            assert_eq!(response.ok().map(|reply| reply.stop_reason), expected);
                            Ok(())
                        });
                let (agent_result, client_result) = tokio::join!(agent, client);
                agent_result.unwrap();
                client_result.unwrap();
            })
            .await
            .expect("ACP slash prompt timed out");
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_question_the_client_answers_is_asked_as_a_form() {
        tokio::time::timeout(Duration::from_secs(30), async {
            let (answered, form) = ask_over_acp(
                true,
                accepted(vec![
                    (
                        "question_1",
                        ElicitationContentValue::String("Safe".to_string()),
                    ),
                    (
                        "question_2",
                        ElicitationContentValue::StringArray(vec!["test".to_string()]),
                    ),
                ]),
            )
            .await;
            assert_eq!(
                answered.expect("the client answered the questions").answers,
                vec![vec!["Safe".to_string()], vec!["test".to_string()]]
            );
            let form = form.expect("the client received a form");
            assert_eq!(
                form.message,
                "Which parser path should run?\nWhich checks should run?"
            );
            let (invalid, _) = ask_over_acp(true, accepted(Vec::new())).await;
            assert!(invalid.unwrap_err().contains("unanswered"));
        })
        .await
        .expect("the question round trip timed out");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_client_without_form_elicitation_is_refused_explicitly() {
        tokio::time::timeout(Duration::from_secs(30), async {
            let (answered, form) = ask_over_acp(
                false,
                CreateElicitationResponse::new(ElicitationAction::Decline),
            )
            .await;
            assert_eq!(
                answered.expect_err("the questions were refused"),
                QUESTIONS_UNSUPPORTED
            );
            assert!(form.is_none(), "the client was asked nothing");
        })
        .await
        .expect("the question round trip timed out");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn ending_a_child_question_leaves_the_parent_form_answerable() {
        tokio::time::timeout(Duration::from_secs(10), async {
            let (agent_transport, client_transport) = Channel::duplex();
            let (forms, mut received) = mpsc::unbounded_channel::<Responder<CreateElicitationResponse>>();
            let agent = Agent.builder().connect_with(agent_transport, async move |connection| {
                let (_engine, ingress, _egress) = SessionEngine::new();
                let mut driver = driver(true);
                let (events, mut event_rx) = mpsc::unbounded_channel();
                let manager = ingress.manager();
                let request = question_request();
                let (child_tx, child_rx) = oneshot::channel();
                let child = manager.test_question(child_tx, &request);
                let (parent_tx, parent_rx) = oneshot::channel();
                let parent = manager.test_question(parent_tx, &request);
                let exercise = async {
                    events.send(SessionTransportEvent::ChildQuestionRequested {
                        child_session_id: "child-1".into(), request: request.clone(), id: child,
                    }).unwrap();
                    let _pending = received.recv().await.unwrap();
                    events.send(SessionTransportEvent::QuestionRequested { request, id: parent }).unwrap();
                    let form = received.recv().await.unwrap();
                    manager.cancel_interaction(child, "child stopped").unwrap();
                    events.send(SessionTransportEvent::InteractionEnded {
                        id: child, outcome: crate::session::InteractionOutcome::Cancelled,
                    }).unwrap();
                    form.respond(accepted(vec![
                        ("question_1", ElicitationContentValue::String("Safe".to_string())),
                        ("question_2", ElicitationContentValue::StringArray(vec!["test".to_string()])),
                    ]))?;
                    assert_eq!(child_rx.await.unwrap().unwrap_err(), "child stopped");
                    assert_eq!(parent_rx.await.unwrap().unwrap().answers[0], ["Safe"]);
                    Ok(())
                };
                tokio::select! {
                    result = drive_events(&mut driver, &connection, &ingress, &mut event_rx) => {
                        result?;
                        panic!("driver stopped before the parent form was answered");
                    }
                    result = exercise => result,
                }
            });
            let client = Client.builder().on_receive_request(
                async move |_: CreateElicitationRequest, responder, _connection| {
                    forms.send(responder).map_err(Error::into_internal_error)?;
                    Ok(())
                },
                agent_client_protocol::on_receive_request!(),
            ).connect_with(client_transport, async move |connection| {
                connection.incoming_closed().await;
                Ok(())
            });
            let (agent_result, client_result) = tokio::join!(agent, client);
            agent_result.unwrap();
            client_result.unwrap();
        }).await.expect("ACP blocked on the unanswered child form");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn an_interrupted_turn_is_answered_as_cancelled() {
        tokio::time::timeout(Duration::from_secs(30), async {
            let (agent_transport, client_transport) = Channel::duplex();
            let (requests_tx, mut requests_rx) = mpsc::unbounded_channel();

            let agent = Agent
                .builder()
                .on_receive_request(
                    {
                        let requests_tx = requests_tx.clone();
                        async move |request: PromptRequest, responder, _connection| {
                            requests_tx
                                .send(SessionRequest::Prompt {
                                    prompt: request.prompt,
                                    responder,
                                })
                                .map_err(Error::into_internal_error)?;
                            Ok(())
                        }
                    },
                    agent_client_protocol::on_receive_request!(),
                )
                .connect_with(agent_transport, async move |connection| {
                    let (mut engine, ingress, _egress) = SessionEngine::new();
                    let mut driver = driver(false);
                    let request = requests_rx.recv().await.expect("the client sent a prompt");
                    assert!(driver.handle_request(&ingress, request).is_none());
                    driver.handle_event(
                        &connection,
                        ingress.manager(),
                        SessionTransportEvent::Error(ErrorEvent::new("peer failed")),
                    )?;
                    driver.handle_event(
                        &connection,
                        ingress.manager(),
                        SessionTransportEvent::TurnFinished {
                            outcome: TurnOutcome::Failed,
                        },
                    )?;
                    assert!(
                        driver
                            .turn
                            .as_ref()
                            .is_some_and(|turn| !turn.accepted && turn.error.is_none())
                    );
                    let Some(crate::session::engine::SessionEngineControl::Command(
                        crate::session::engine::SessionEngineCommand::Request(
                            crate::session::SessionCommand::SubmitPrompt(prompt),
                        ),
                    )) = engine.recv_control().await
                    else {
                        panic!("expected prompt command");
                    };
                    assert_eq!(prompt.content, crate::agent::init_message());
                    driver.cancel(&ingress);
                    assert!(driver.turn.is_some());
                    assert!(matches!(
                        engine.recv_control().await,
                        Some(crate::session::engine::SessionEngineControl::Command(
                            crate::session::engine::SessionEngineCommand::CancelPrompt(id)
                        )) if id == prompt.id
                    ));
                    driver.handle_event(
                        &connection,
                        ingress.manager(),
                        SessionTransportEvent::QueuedPromptAccepted { prompt },
                    )?;
                    driver.handle_event(
                        &connection,
                        ingress.manager(),
                        SessionTransportEvent::TurnFinished {
                            outcome: TurnOutcome::Interrupted,
                        },
                    )?;
                    driver.cancel(&ingress);
                    assert!(matches!(
                        engine.try_recv_control(),
                        Err(mpsc::error::TryRecvError::Empty)
                    ));
                    connection.incoming_closed().await;
                    Ok(())
                });

            let client = Client
                .builder()
                .connect_with(client_transport, async move |connection| {
                    let response = connection
                        .send_request(PromptRequest::new(
                            SessionId::new("session-1"),
                            vec![text_block("/init")],
                        ))
                        .block_task()
                        .await
                        .expect("the interrupted turn was answered");
                    assert_eq!(response.stop_reason, StopReason::Cancelled);
                    Ok(())
                });

            let (agent_result, client_result) = tokio::join!(agent, client);
            agent_result.expect("ACP agent connection failed");
            client_result.expect("ACP client connection failed");
        })
        .await
        .expect("the interrupted turn timed out");
    }
}
