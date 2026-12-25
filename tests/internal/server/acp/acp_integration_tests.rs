use super::*;
use std::sync::Arc;
use std::time::Duration;

use agent_client_protocol::schema::v1::{
    AudioContent, ContentBlock, ContentChunk, InitializeRequest, NewSessionRequest, PromptRequest,
    PromptResponse, SessionConfigOption, SessionConfigOptionValue, SessionId, SessionModeId,
    SessionNotification, SessionUpdate, SetSessionConfigOptionRequest, SetSessionModeRequest,
    StopReason, TextContent,
};
use agent_client_protocol::{AcpAgent, AcpAgentConfig, Channel, Client, ConnectionTo};
use tokio::sync::mpsc;

use crate::agent::request_builder::ModelReasoningEffort;
use crate::configuration::{AppConfig, Configuration};
use crate::event_store::read_records;
use crate::session::TranscriptRecorder;

/// A provider that is never reached: the handshake only exercises session
/// setup and settings, which the engine resolves without a model request.
const TEST_CONFIG: &str = r#"
config_version = 1
active_provider = "test"

[permissions]
mode = "auto"

[providers.test]
protocol = "responses"
model = "model"

[providers.test.auth]
type = "bearer"
credential = "test-key"

[providers.test.endpoints]
base_url = "http://127.0.0.1:1"

[providers.test.models.model]

[providers.test.models.model.capabilities]
reasoning = true

[providers.test.models.model.generation]
reasoning_effort = "low"
reasoning_efforts = ["low", "high"]

[providers.test.models.other]
"#;

fn config_value(options: &[SessionConfigOption], id: &str) -> Option<String> {
    let option = options.iter().find(|option| option.id.0.as_ref() == id)?;
    let agent_client_protocol::schema::v1::SessionConfigKind::Select(select) = &option.kind else {
        panic!("expected a select option for {id}");
    };
    Some(select.current_value.0.to_string())
}

/// The text of a replayed message chunk.
fn chunk_text(chunk: &ContentChunk) -> String {
    match &chunk.content {
        ContentBlock::Text(text) => text.text.clone(),
        other => panic!("expected replayed text content, got {other:?}"),
    }
}

/// Sends prompt text as a prompt for `session_id`.
async fn send_prompt(
    connection: &ConnectionTo<agent_client_protocol::Agent>,
    session_id: &SessionId,
    text: &str,
) -> Result<PromptResponse, agent_client_protocol::Error> {
    connection
        .send_request(PromptRequest::new(
            session_id.clone(),
            vec![ContentBlock::Text(TextContent::new(text))],
        ))
        .block_task()
        .await
}

/// Waits for the notification a test asserts on, skipping the ones it does
/// not.
async fn await_notification(
    updates: &mut mpsc::UnboundedReceiver<SessionNotification>,
    matches: impl Fn(&SessionNotification) -> bool,
) -> SessionNotification {
    loop {
        let notification = tokio::time::timeout(Duration::from_secs(10), updates.recv())
            .await
            .expect("timed out waiting for a session update")
            .expect("session updates closed");
        if matches(&notification) {
            return notification;
        }
    }
}

/// Waits for the update a test asserts on, skipping the ones it does not.
async fn await_update(
    updates: &mut mpsc::UnboundedReceiver<SessionNotification>,
    matches: impl Fn(&SessionUpdate) -> bool,
) -> SessionUpdate {
    await_notification(updates, |notification| matches(&notification.update))
        .await
        .update
}

fn sessions(config: &AppConfig) -> (SessionManager, SessionFactory) {
    let root =
        Arc::new(crate::workspace::Workspace::open(std::env::current_dir().unwrap()).unwrap());
    let guidance = Arc::new(
        crate::guidance::Guidance::load(root.clone(), &config.config_dir, &config.memory).unwrap(),
    );
    let manager = SessionManager::new(root, config.global.sessions_dir.clone());
    let factory = manager.factory(
        Configuration::watch(config.clone()).unwrap(),
        guidance,
        "acp-test".into(),
        |_| (None, false),
        false,
    );
    (manager, factory)
}

/// Writes a session a client can load: a finished turn, a title, the route
/// it ran with, and the permission mode its transcript records.
fn write_resumable_session(
    sessions_dir: &std::path::Path,
    model: &str,
    mode: Option<&str>,
) -> String {
    let mut recorder = TranscriptRecorder::create(sessions_dir).expect("create fixture transcript");
    recorder
        .record_session_started(model)
        .expect("record fixture session start");
    recorder
        .record_session_workspace(crate::event_store::workspace_root(
            &std::env::current_dir().unwrap(),
        ))
        .unwrap();
    recorder
        .record_session_title("Fixture session")
        .expect("record fixture title");
    recorder
        .record_user_message("fixture question")
        .expect("record fixture prompt");
    recorder
        .record_assistant_message("fixture answer")
        .expect("record fixture reply");
    if let Some(mode) = mode {
        recorder
            .record_permission_mode_changed("default", mode)
            .expect("record fixture mode");
    }
    recorder.session_id().to_string()
}

#[tokio::test(flavor = "current_thread")]
async fn handshake_applies_session_mode_and_config_options() {
    tokio::time::timeout(Duration::from_secs(60), async {
        let directory = tempfile::tempdir().expect("temp dir");
        let config_path = directory.path().join("letcode.toml");
        std::fs::write(&config_path, TEST_CONFIG).expect("write config");
        let config = AppConfig::load_from_path(&config_path).expect("load config");
        let (manager, factory) = sessions(&config);

        let (agent_transport, client_transport) = Channel::duplex();
        let (updates_tx, mut updates) = mpsc::unbounded_channel();
        let sessions_dir = config.global.sessions_dir.clone();
        let agent = run_over(manager, factory, None, agent_transport);

        let client = Client
            .builder()
            .on_receive_notification(
                async move |notification: SessionNotification,
                            _connection: ConnectionTo<agent_client_protocol::Agent>| {
                    updates_tx
                        .send(notification)
                        .map_err(agent_client_protocol::Error::into_internal_error)
                },
                agent_client_protocol::on_receive_notification!(),
            )
            .connect_with(client_transport, async move |connection| {
                let initialized = connection
                    .send_request(InitializeRequest::new(ProtocolVersion::V1))
                    .block_task()
                    .await?;
                assert!(
                    initialized
                        .agent_capabilities
                        .prompt_capabilities
                        .image,
                    "the agent advertises image prompt content"
                );

                let session = connection
                    .send_request(NewSessionRequest::new(
                        std::env::current_dir().expect("current directory"),
                    ))
                    .block_task()
                    .await?;
                let session_id = session.session_id;
                let modes = session.modes.expect("session modes");
                assert_eq!(modes.current_mode_id.0.to_string(), "auto");
                assert_eq!(modes.available_modes.len(), 4);
                let options = session.config_options.expect("config options");
                assert_eq!(config_value(&options, "mode").as_deref(), Some("auto"));
                assert_eq!(
                    config_value(&options, "model").as_deref(),
                    Some("test/model")
                );
                assert_eq!(
                    config_value(&options, "reasoning_effort").as_deref(),
                    Some("low")
                );

                let error = connection
                    .send_request(PromptRequest::new(
                        session_id.clone(),
                        vec![ContentBlock::Audio(AudioContent::new("bGV0", "audio/wav"))],
                    ))
                    .block_task()
                    .await
                    .expect_err("audio prompt content is unsupported");
                assert_eq!(error.code, agent_client_protocol::ErrorCode::InvalidParams);

                let error = connection
                    .send_request(SetSessionModeRequest::new(
                        session_id.clone(),
                        SessionModeId::new("plan"),
                    ))
                    .block_task()
                    .await
                    .expect_err("an unknown mode is rejected");
                assert_eq!(error.code, agent_client_protocol::ErrorCode::InvalidParams);

                let error = connection
                    .send_request(SetSessionConfigOptionRequest::new(
                        session_id.clone(),
                        "nonsense",
                        SessionConfigOptionValue::value_id("value"),
                    ))
                    .block_task()
                    .await
                    .expect_err("an unknown config option is rejected");
                assert_eq!(error.code, agent_client_protocol::ErrorCode::InvalidParams);

                connection
                    .send_request(SetSessionModeRequest::new(
                        session_id.clone(),
                        SessionModeId::new("yolo"),
                    ))
                    .block_task()
                    .await?;
                let update = await_update(&mut updates, |update| {
                    matches!(update, SessionUpdate::CurrentModeUpdate(_))
                })
                .await;
                let SessionUpdate::CurrentModeUpdate(mode) = update else {
                    unreachable!("the update was filtered by kind")
                };
                assert_eq!(mode.current_mode_id.0.to_string(), "yolo");
                let update = await_update(&mut updates, |update| {
                    matches!(
                        update,
                        SessionUpdate::ConfigOptionUpdate(options)
                            if config_value(&options.config_options, "mode").as_deref()
                                == Some("yolo")
                    )
                })
                .await;
                let SessionUpdate::ConfigOptionUpdate(options) = update else {
                    unreachable!("the update was filtered by kind")
                };
                assert_eq!(
                    config_value(&options.config_options, "model").as_deref(),
                    Some("test/model"),
                    "a mode change reports the whole configuration state"
                );

                let response = connection
                    .send_request(SetSessionConfigOptionRequest::new(
                        session_id.clone(),
                        "reasoning_effort",
                        SessionConfigOptionValue::value_id("high"),
                    ))
                    .block_task()
                    .await?;
                assert_eq!(
                    config_value(&response.config_options, "reasoning_effort").as_deref(),
                    Some("high")
                );
                await_update(&mut updates, |update| {
                    matches!(
                        update,
                        SessionUpdate::ConfigOptionUpdate(options)
                            if config_value(&options.config_options, "reasoning_effort")
                                .as_deref()
                                == Some("high")
                    )
                })
                .await;

                let response = connection
                    .send_request(SetSessionConfigOptionRequest::new(
                        session_id.clone(),
                        "model",
                        SessionConfigOptionValue::value_id("test/other"),
                    ))
                    .block_task()
                    .await?;
                assert_eq!(
                    config_value(&response.config_options, "model").as_deref(),
                    Some("test/other")
                );
                assert_eq!(
                    config_value(&response.config_options, "mode").as_deref(),
                    Some("yolo"),
                    "the response reports the whole configuration state"
                );
                assert_eq!(
                    config_value(&response.config_options, "reasoning_effort"),
                    None,
                    "the new route selects no reasoning level"
                );
                await_update(&mut updates, |update| {
                    matches!(
                        update,
                        SessionUpdate::ConfigOptionUpdate(options)
                            if config_value(&options.config_options, "model").as_deref()
                                == Some("test/other")
                    )
                })
                .await;

                // The engine records what it applies, so the transcript
                // shows the settings reached the session itself.
                let records = read_records(
                    sessions_dir.join(format!("{}.jsonl", session_id.0)),
                )
                .expect("read transcript");
                assert_eq!(
                    crate::projection::restore_latest_permission_mode(&records).as_deref(),
                    Some("yolo")
                );
                assert_eq!(
                    crate::projection::restore_latest_model(&records).as_deref(),
                    Some("test/other")
                );
                assert_eq!(
                    crate::projection::restore_latest_reasoning_effort(&records, "test/model"),
                    Some(ModelReasoningEffort::High)
                );
                Ok(())
            });

        let (agent_result, client_result) = tokio::join!(agent, client);
        client_result.expect("ACP client handshake failed");
        agent_result.expect("ACP agent connection failed");
    })
    .await
    .expect("ACP handshake timed out");
}

#[tokio::test(flavor = "current_thread")]
async fn handshake_dispatches_the_slash_commands_it_advertises() {
    tokio::time::timeout(Duration::from_secs(60), async {
        let directory = tempfile::tempdir().expect("temp dir");
        let config_path = directory.path().join("letcode.toml");
        std::fs::write(&config_path, TEST_CONFIG).expect("write config");
        let config = AppConfig::load_from_path(&config_path).expect("load config");
        let (manager, factory) = sessions(&config);
        let fixture_session_id =
            write_resumable_session(&config.global.sessions_dir, "test/model", None);

        let (agent_transport, client_transport) = Channel::duplex();
        let (updates_tx, mut updates) = mpsc::unbounded_channel();
        let agent = run_over(manager, factory, None, agent_transport);

        let client = Client
            .builder()
            .on_receive_notification(
                async move |notification: SessionNotification,
                            _connection: ConnectionTo<agent_client_protocol::Agent>| {
                    updates_tx
                        .send(notification)
                        .map_err(agent_client_protocol::Error::into_internal_error)
                },
                agent_client_protocol::on_receive_notification!(),
            )
            .connect_with(client_transport, async move |connection| {
                connection
                    .send_request(InitializeRequest::new(ProtocolVersion::V1))
                    .block_task()
                    .await?;
                let session_id = connection
                    .send_request(NewSessionRequest::new(
                        std::env::current_dir().expect("current directory"),
                    ))
                    .block_task()
                    .await?.session_id;

                // The client learns which commands the session accepts before
                // it sends one.
                let update = await_update(&mut updates, |update| {
                    matches!(update, SessionUpdate::AvailableCommandsUpdate(_))
                })
                .await;
                let SessionUpdate::AvailableCommandsUpdate(commands) = update else {
                    unreachable!("the update was filtered by kind")
                };
                assert_eq!(
                    commands
                        .available_commands
                        .iter()
                        .map(|command| command.name.as_str())
                        .collect::<Vec<_>>(),
                    vec![
                        "permission", "model", "reasoning", "compact", "fast", "new",
                        "resume", "undo", "redo",
                    ]
                );
                assert!(
                    commands
                        .available_commands
                        .iter()
                        .all(|command| !command.description.is_empty()),
                    "an advertised command describes itself"
                );
                assert!(
                    commands
                        .available_commands
                        .iter()
                        .all(|command| command.input.is_some()
                            == matches!(
                                command.name.as_str(),
                                "permission" | "model" | "reasoning" | "fast" | "resume"
                            )),
                    "an advertised command names the value it takes, and only a command taking one does"
                );

                // A command is a prompt: it is answered once the engine reports
                // the value it applied.
                for (prompt, option, applied) in [
                    ("/permission yolo", "mode", "yolo"),
                    ("/reasoning high", "reasoning_effort", "high"),
                    ("/model test/other", "model", "test/other"),
                ] {
                    let response = connection
                        .send_request(PromptRequest::new(
                            session_id.clone(),
                            vec![ContentBlock::Text(TextContent::new(prompt))],
                        ))
                        .block_task()
                        .await?;
                    assert_eq!(
                        response.stop_reason,
                        StopReason::EndTurn,
                        "{prompt} answered with the engine's report"
                    );
                    await_update(&mut updates, |update| {
                        matches!(
                            update,
                            SessionUpdate::ConfigOptionUpdate(options)
                                if config_value(&options.config_options, option).as_deref()
                                    == Some(applied)
                        )
                    })
                    .await;
                }

                // A command the engine cannot be asked to apply is reported as
                // such instead of being answered as applied.
                let error = send_prompt(&connection, &session_id, "/permission plan")
                    .await
                    .expect_err("a command without a usable value is rejected");
                assert_eq!(error.code, agent_client_protocol::ErrorCode::InvalidParams);
                assert_eq!(error.message, "Usage: /permission <safe|default|auto|yolo>");

                // A compaction the engine commits nothing for reports why it
                // could not compact instead of starting a turn.
                let error = send_prompt(&connection, &session_id, "/compact")
                    .await
                    .expect_err("a session with nothing to compact reports why");
                assert_eq!(error.code, agent_client_protocol::ErrorCode::InternalError);
                assert!(
                    error
                        .message
                        .starts_with("letcode could not compact the session context"),
                    "{}",
                    error.message
                );

                // A command the engine refuses with a notice is answered with
                // that notice rather than waiting for a report that will not
                // arrive.
                let error = send_prompt(&connection, &session_id, "/fast")
                    .await
                    .expect_err("a service tier value is required");
                assert_eq!(error.message, "Usage: /fast [fast|ultrafast|off]");
                for (prompt, message) in [
                    ("/undo", "no session history entry to undo"),
                    ("/redo", "no history entry available to redo"),
                ] {
                    let error = send_prompt(&connection, &session_id, prompt)
                        .await
                        .expect_err("history navigation without history is refused");
                    assert_eq!(error.message, message, "{prompt}");
                }

                // A command this frontend does not dispatch is answered as
                // such instead of reaching the model as prompt content.
                let error = send_prompt(&connection, &session_id, "/theme dark")
                    .await
                    .expect_err("a command ACP does not dispatch is refused");
                assert_eq!(error.code, agent_client_protocol::ErrorCode::InvalidParams);
                assert_eq!(error.message, "/theme is not available over ACP");

                // `/resume` installs the session it names, and the client
                // addresses that session from then on.
                let response = send_prompt(
                    &connection,
                    &session_id,
                    &format!("/resume {fixture_session_id}"),
                )
                .await
                .expect("/resume answers from the session the engine installed");
                assert_eq!(response.stop_reason, StopReason::EndTurn);
                let resumed = SessionId::new(fixture_session_id);

                // `/undo` and `/redo` are answered by the same report, because
                // moving through history installs a session rather than
                // continuing the one it moved away from.
                for prompt in ["/undo", "/redo"] {
                    let response = send_prompt(&connection, &resumed, prompt)
                        .await
                        .unwrap_or_else(|error| panic!("{prompt} failed: {error:?}"));
                    assert_eq!(response.stop_reason, StopReason::EndTurn, "{prompt}");
                }

                // `/new` is answered by the session the engine starts.
                let response = send_prompt(&connection, &resumed, "/new")
                    .await
                    .expect("/new answers from the session the engine started");
                assert_eq!(response.stop_reason, StopReason::EndTurn);
                Ok(())
            });

        let (agent_result, client_result) = tokio::join!(agent, client);
        client_result.expect("ACP client slash command failed");
        agent_result.expect("ACP agent connection failed");
    })
    .await
    .expect("ACP slash command handshake timed out");
}

#[tokio::test(flavor = "current_thread")]
async fn handshake_loads_session_history_with_the_configured_mode() {
    tokio::time::timeout(Duration::from_secs(60), async {
        let directory = tempfile::tempdir().expect("temp dir");
        let config_path = directory.path().join("letcode.toml");
        std::fs::write(&config_path, TEST_CONFIG).expect("write config");
        let config = AppConfig::load_from_path(&config_path).expect("load config");
        let (manager, factory) = sessions(&config);
        let resumable =
            write_resumable_session(&config.global.sessions_dir, "test/model", Some("yolo"));
        {
            let mut recorder =
                TranscriptRecorder::open_existing(&config.global.sessions_dir, &resumable).unwrap();
            let base = recorder.sequence();
            recorder
                .record_context_branch_created("follow-up", "main", base, None)
                .unwrap();
            recorder.record_context_checkout("follow-up", base).unwrap();
            recorder.set_current_context_branch_id(Some("follow-up".into()));
            recorder.record_user_message("branch question").unwrap();
            recorder.record_assistant_message("branch answer").unwrap();
        }
        let unmodified = write_resumable_session(&config.global.sessions_dir, "test/model", None);

        let (agent_transport, client_transport) = Channel::duplex();
        let (updates_tx, mut updates) = mpsc::unbounded_channel();
        let agent = run_over(manager, factory, None, agent_transport);

        let client = Client
            .builder()
            .on_receive_notification(
                async move |notification: SessionNotification,
                            _connection: ConnectionTo<agent_client_protocol::Agent>| {
                    updates_tx
                        .send(notification)
                        .map_err(agent_client_protocol::Error::into_internal_error)
                },
                agent_client_protocol::on_receive_notification!(),
            )
            .connect_with(client_transport, async move |connection| {
                let initialized = connection
                    .send_request(InitializeRequest::new(ProtocolVersion::V1))
                    .block_task()
                    .await?;
                assert!(
                    initialized.agent_capabilities.load_session,
                    "the agent advertises session/load"
                );
                assert!(
                    initialized.agent_capabilities.session_capabilities.list.is_some(),
                    "the agent advertises session/list"
                );

                let loaded = connection
                    .send_request(LoadSessionRequest::new(
                        SessionId::new(resumable.clone()),
                        std::env::current_dir().expect("current directory"),
                    ))
                    .block_task()
                    .await?;
                let modes = loaded.modes.expect("the load reports the session modes");
                assert_eq!(modes.current_mode_id.0.to_string(), "auto");
                let options = loaded
                    .config_options
                    .expect("the load reports the configuration state");
                assert_eq!(config_value(&options, "mode").as_deref(), Some("auto"));

                let update = await_update(&mut updates, |update| {
                    matches!(update, SessionUpdate::CurrentModeUpdate(_))
                })
                .await;
                let SessionUpdate::CurrentModeUpdate(mode) = update else {
                    unreachable!("the update was filtered by kind")
                };
                assert_eq!(mode.current_mode_id.0.to_string(), "auto");

                // The client sees the conversation that happened before
                // the load.
                await_update(&mut updates, |update| {
                    matches!(
                        update,
                        SessionUpdate::UserMessageChunk(chunk)
                            if chunk_text(chunk) == "fixture question"
                    )
                })
                .await;
                await_update(&mut updates, |update| {
                    matches!(
                        update,
                        SessionUpdate::AgentMessageChunk(chunk)
                            if chunk_text(chunk) == "fixture answer"
                    )
                })
                .await;

                for again in [false, true] {
                    if again {
                        connection.send_request(LoadSessionRequest::new(
                            SessionId::new(resumable.clone()), std::env::current_dir().unwrap(),
                        )).block_task().await?;
                    }
                    let replayed = await_notification(&mut updates, |event| {
                        matches!(&event.update, SessionUpdate::AgentMessageChunk(chunk)
                            if chunk_text(chunk) == "branch answer")
                    }).await;
                    assert_eq!(replayed.session_id.0.as_ref(), resumable);
                }

                connection
                    .send_request(SetSessionModeRequest::new(
                        SessionId::new(resumable),
                        SessionModeId::new("safe"),
                    ))
                    .block_task()
                    .await?;
                let loaded = connection
                    .send_request(LoadSessionRequest::new(
                        SessionId::new(unmodified.clone()),
                        std::env::current_dir().expect("current directory"),
                    ))
                    .block_task()
                    .await?;
                let modes = loaded.modes.expect("the load reports the session modes");
                assert_eq!(modes.current_mode_id.0.to_string(), "auto");
                Ok(())
            });

        let (agent_result, client_result) = tokio::join!(agent, client);
        client_result.expect("ACP client load failed");
        agent_result.expect("ACP agent connection failed");
    })
    .await
    .expect("ACP load handshake timed out");
}

#[tokio::test(flavor = "current_thread")]
async fn handshake_lists_resumable_sessions() {
    tokio::time::timeout(Duration::from_secs(60), async {
        let directory = tempfile::tempdir().expect("temp dir");
        let config_path = directory.path().join("letcode.toml");
        std::fs::write(&config_path, TEST_CONFIG).expect("write config");
        let config = AppConfig::load_from_path(&config_path).expect("load config");
        let (manager, factory) = sessions(&config);
        let resumable =
            write_resumable_session(&config.global.sessions_dir, "test/model", Some("yolo"));
        let workspace = std::env::current_dir().expect("current directory");

        let (agent_transport, client_transport) = Channel::duplex();
        let agent = run_over(manager, factory, None, agent_transport);

        let client = Client
            .builder()
            .connect_with(client_transport, async move |connection| {
                connection
                    .send_request(InitializeRequest::new(ProtocolVersion::V1))
                    .block_task()
                    .await?;

                let listed = connection
                    .send_request(ListSessionsRequest::new())
                    .block_task()
                    .await?;
                let session = listed
                    .sessions
                    .iter()
                    .find(|session| session.session_id.0.as_ref() == resumable)
                    .expect("the resumable session is listed");
                assert_eq!(session.title.as_deref(), Some("Fixture session"));
                assert_eq!(session.cwd, workspace.canonicalize().unwrap());
                assert!(
                    session.updated_at.is_some(),
                    "a listed session reports when it was last active"
                );

                let unbound = SessionId::new(resumable.clone());
                connection.send_notification(CancelNotification::new(unbound.clone()))?;
                let missing = "unbound / exact ";
                let errors = [
                    send_prompt(&connection, &unbound, "/permission safe")
                        .await
                        .unwrap_err(),
                    connection
                        .send_request(SetSessionModeRequest::new(unbound.clone(), "safe"))
                        .block_task()
                        .await
                        .unwrap_err(),
                    connection
                        .send_request(SetSessionConfigOptionRequest::new(
                            unbound.clone(),
                            "mode",
                            SessionConfigOptionValue::value_id("safe"),
                        ))
                        .block_task()
                        .await
                        .unwrap_err(),
                ];
                for error in errors {
                    assert_eq!(
                        error.code,
                        agent_client_protocol::ErrorCode::ResourceNotFound
                    );
                    assert_eq!(
                        error.data,
                        Some(serde_json::json!({"sessionId": resumable}))
                    );
                }
                let unknown = connection
                    .send_request(LoadSessionRequest::new(
                        SessionId::new(missing),
                        workspace.clone(),
                    ))
                    .block_task()
                    .await
                    .unwrap_err();
                assert_eq!(
                    unknown.code,
                    agent_client_protocol::ErrorCode::ResourceNotFound
                );
                assert_eq!(
                    unknown.data,
                    Some(serde_json::json!({"sessionId": missing}))
                );
                connection
                    .send_request(LoadSessionRequest::new(unbound.clone(), workspace.clone()))
                    .block_task()
                    .await?;
                let accepted = send_prompt(&connection, &unbound, "/permission safe").await?;
                assert_eq!(accepted.stop_reason, StopReason::EndTurn);
                let loaded = connection
                    .send_request(LoadSessionRequest::new(unbound, workspace.clone()))
                    .block_task()
                    .await?;
                assert_eq!(loaded.modes.unwrap().current_mode_id.0.as_ref(), "safe");

                let alias = workspace.join("..").join(workspace.file_name().unwrap());
                let filtered = connection
                    .send_request(ListSessionsRequest::new().cwd(alias))
                    .block_task()
                    .await?;
                assert!(
                    filtered
                        .sessions
                        .iter()
                        .any(|session| session.session_id.0.as_ref() == resumable),
                    "the workspace filter keeps the sessions of this workspace"
                );

                let elsewhere = connection
                    .send_request(ListSessionsRequest::new().cwd(directory.path().to_path_buf()))
                    .block_task()
                    .await?;
                assert!(
                    elsewhere.sessions.is_empty(),
                    "sessions belong to the workspace the agent serves"
                );

                let error = connection
                    .send_request(ListSessionsRequest::new().cursor("page-2"))
                    .block_task()
                    .await
                    .expect_err("a cursor no listing issued is rejected");
                assert_eq!(error.code, agent_client_protocol::ErrorCode::InvalidParams);
                Ok(())
            });

        let (agent_result, client_result) = tokio::join!(agent, client);
        client_result.expect("ACP client listing failed");
        agent_result.expect("ACP agent connection failed");
    })
    .await
    .expect("ACP listing handshake timed out");
}

#[tokio::test(flavor = "current_thread")]
async fn handshake_reports_the_configured_mode_to_the_loaded_session() {
    tokio::time::timeout(Duration::from_secs(60), async {
        let directory = tempfile::tempdir().expect("temp dir");
        let config_path = directory.path().join("letcode.toml");
        std::fs::write(&config_path, TEST_CONFIG).expect("write config");
        let config = AppConfig::load_from_path(&config_path).expect("load config");
        let (manager, factory) = sessions(&config);
        let resumable =
            write_resumable_session(&config.global.sessions_dir, "test/model", Some("yolo"));

        let (agent_transport, client_transport) = Channel::duplex();
        let (updates_tx, mut updates) = mpsc::unbounded_channel();
        let agent = run_over(manager, factory, None, agent_transport);

        let client = Client
            .builder()
            .on_receive_notification(
                async move |notification: SessionNotification,
                            _connection: ConnectionTo<agent_client_protocol::Agent>| {
                    updates_tx
                        .send(notification)
                        .map_err(agent_client_protocol::Error::into_internal_error)
                },
                agent_client_protocol::on_receive_notification!(),
            )
            .connect_with(client_transport, async move |connection| {
                connection
                    .send_request(InitializeRequest::new(ProtocolVersion::V1))
                    .block_task()
                    .await?;
                connection
                    .send_request(LoadSessionRequest::new(
                        SessionId::new(resumable.clone()),
                        std::env::current_dir().expect("current directory"),
                    ))
                    .block_task()
                    .await?;

                let notification = await_notification(&mut updates, |notification| {
                    matches!(notification.update, SessionUpdate::CurrentModeUpdate(_))
                })
                .await;
                assert_eq!(notification.session_id.0.to_string(), resumable);
                let SessionUpdate::CurrentModeUpdate(mode) = notification.update else {
                    unreachable!("the notification was filtered by update kind")
                };
                assert_eq!(mode.current_mode_id.0.to_string(), "auto");
                Ok(())
            });

        let (agent_result, client_result) = tokio::join!(agent, client);
        client_result.expect("ACP client load failed");
        agent_result.expect("ACP agent connection failed");
    })
    .await
    .expect("ACP load mode handshake timed out");
}

#[tokio::test(flavor = "current_thread")]
async fn handshake_reports_a_resumed_mode_to_the_session_it_resumed() {
    tokio::time::timeout(Duration::from_secs(60), async {
        let directory = tempfile::tempdir().expect("temp dir");
        let config_path = directory.path().join("letcode.toml");
        std::fs::write(&config_path, TEST_CONFIG).expect("write config");
        let config = AppConfig::load_from_path(&config_path).expect("load config");
        let (manager, factory) = sessions(&config);
        let resumable =
            write_resumable_session(&config.global.sessions_dir, "test/model", Some("yolo"));

        let (agent_transport, client_transport) = Channel::duplex();
        let (updates_tx, mut updates) = mpsc::unbounded_channel();
        let agent = run_over(manager, factory, None, agent_transport);

        let client = Client
            .builder()
            .on_receive_notification(
                async move |notification: SessionNotification,
                            _connection: ConnectionTo<agent_client_protocol::Agent>| {
                    updates_tx
                        .send(notification)
                        .map_err(agent_client_protocol::Error::into_internal_error)
                },
                agent_client_protocol::on_receive_notification!(),
            )
            .connect_with(client_transport, async move |connection| {
                connection
                    .send_request(InitializeRequest::new(ProtocolVersion::V1))
                    .block_task()
                    .await?;
                let launched = connection
                    .send_request(NewSessionRequest::new(
                        std::env::current_dir().expect("current directory"),
                    ))
                    .block_task()
                    .await?.session_id;

                let response =
                    send_prompt(&connection, &launched, &format!("/resume {resumable}"))
                        .await?;
                assert_eq!(response.stop_reason, StopReason::EndTurn);

                let notification = await_notification(&mut updates, |notification| {
                    matches!(notification.update, SessionUpdate::CurrentModeUpdate(_))
                })
                .await;
                assert_eq!(notification.session_id.0.to_string(), resumable);
                assert_ne!(notification.session_id, launched);
                assert!(matches!(notification.update, SessionUpdate::CurrentModeUpdate(mode)
                    if mode.current_mode_id.0.as_ref() == "auto"));
                Ok(())
            });

        let (agent_result, client_result) = tokio::join!(agent, client);
        client_result.expect("ACP client resume failed");
        agent_result.expect("ACP agent connection failed");
    })
    .await
    .expect("ACP resumed mode handshake timed out");
}

#[tokio::test(flavor = "current_thread")]
async fn handshake_reports_the_route_a_resumed_session_runs_with() {
    tokio::time::timeout(Duration::from_secs(60), async {
        let directory = tempfile::tempdir().expect("temp dir");
        let config_path = directory.path().join("letcode.toml");
        std::fs::write(&config_path, TEST_CONFIG).expect("write config");
        let config = AppConfig::load_from_path(&config_path).expect("load config");
        let (manager, factory) = sessions(&config);
        let resumable = write_resumable_session(&config.global.sessions_dir, "test/other", None);

        let (agent_transport, client_transport) = Channel::duplex();
        let (updates_tx, mut updates) = mpsc::unbounded_channel();
        let agent = run_over(manager, factory, None, agent_transport);

        let client = Client
            .builder()
            .on_receive_notification(
                async move |notification: SessionNotification,
                            _connection: ConnectionTo<agent_client_protocol::Agent>| {
                    updates_tx
                        .send(notification)
                        .map_err(agent_client_protocol::Error::into_internal_error)
                },
                agent_client_protocol::on_receive_notification!(),
            )
            .connect_with(client_transport, async move |connection| {
                connection
                    .send_request(InitializeRequest::new(ProtocolVersion::V1))
                    .block_task()
                    .await?;
                let launched = connection
                    .send_request(NewSessionRequest::new(
                        std::env::current_dir().expect("current directory"),
                    ))
                    .block_task()
                    .await?.session_id;

                let response =
                    send_prompt(&connection, &launched, &format!("/resume {resumable}"))
                        .await?;
                assert_eq!(response.stop_reason, StopReason::EndTurn);

                // The route a session ran with is what a resume restores with
                // the transcript, so the client is told which one it runs with
                // and reads that route back from the session it addresses.
                let notification = await_notification(&mut updates, |notification| {
                    matches!(
                        &notification.update,
                        SessionUpdate::ConfigOptionUpdate(options)
                            if config_value(&options.config_options, "model").as_deref()
                                == Some("test/other")
                    )
                })
                .await;
                assert_eq!(notification.session_id.0.to_string(), resumable);

                let response = connection
                    .send_request(SetSessionConfigOptionRequest::new(
                        SessionId::new(resumable.clone()),
                        "mode",
                        SessionConfigOptionValue::value_id("safe"),
                    ))
                    .block_task()
                    .await?;
                assert_eq!(
                    config_value(&response.config_options, "model").as_deref(),
                    Some("test/other"),
                    "the resumed route is the one the session runs with"
                );
                Ok(())
            });

        let (agent_result, client_result) = tokio::join!(agent, client);
        client_result.expect("ACP client resume failed");
        agent_result.expect("ACP agent connection failed");
    })
    .await
    .expect("ACP resumed route handshake timed out");
}

#[tokio::test(flavor = "current_thread")]
async fn handshake_creates_a_session_after_a_load() {
    tokio::time::timeout(Duration::from_secs(60), async {
        let directory = tempfile::tempdir().expect("temp dir");
        let config_path = directory.path().join("letcode.toml");
        std::fs::write(&config_path, TEST_CONFIG).expect("write config");
        let config = AppConfig::load_from_path(&config_path).expect("load config");
        let (manager, factory) = sessions(&config);
        let resumable = write_resumable_session(&config.global.sessions_dir, "test/model", None);

        let (agent_transport, client_transport) = Channel::duplex();
        let (updates_tx, mut updates) = mpsc::unbounded_channel();
        let agent = run_over(manager, factory, None, agent_transport);

        let client = Client
            .builder()
            .on_receive_notification(
                async move |notification: SessionNotification,
                            _connection: ConnectionTo<agent_client_protocol::Agent>| {
                    updates_tx
                        .send(notification)
                        .map_err(agent_client_protocol::Error::into_internal_error)
                },
                agent_client_protocol::on_receive_notification!(),
            )
            .connect_with(client_transport, async move |connection| {
                connection
                    .send_request(InitializeRequest::new(ProtocolVersion::V1))
                    .block_task()
                    .await?;
                connection
                    .send_request(LoadSessionRequest::new(
                        SessionId::new(resumable.clone()),
                        std::env::current_dir().expect("current directory"),
                    ))
                    .block_task()
                    .await?;
                let replayed = await_notification(&mut updates, |notification| {
                    matches!(
                        &notification.update,
                        SessionUpdate::UserMessageChunk(chunk)
                            if chunk_text(chunk) == "fixture question"
                    )
                })
                .await;
                assert_eq!(
                    replayed.session_id.0.to_string(),
                    resumable,
                    "the load installs the session it replays"
                );

                let created = connection
                    .send_request(NewSessionRequest::new(
                        std::env::current_dir().expect("current directory"),
                    ))
                    .block_task()
                    .await?;
                assert_ne!(created.session_id.0.to_string(), resumable);
                let loaded = connection.send_request(SetSessionConfigOptionRequest::new(
                    SessionId::new(resumable), "mode", SessionConfigOptionValue::value_id("safe")
                )).block_task().await?;
                assert_eq!(config_value(&loaded.config_options, "mode").as_deref(), Some("safe"));
                let created = connection.send_request(SetSessionConfigOptionRequest::new(
                    created.session_id, "reasoning_effort", SessionConfigOptionValue::value_id("high")
                )).block_task().await?;
                assert_eq!(config_value(&created.config_options, "mode").as_deref(), Some("auto"));
                Ok(())
            });

        let (agent_result, client_result) = tokio::join!(agent, client);
        client_result.expect("ACP client load failed");
        agent_result.expect("ACP agent connection failed");
    })
    .await
    .expect("ACP new session after load handshake timed out");
}

#[tokio::test(flavor = "current_thread")]
async fn cancellation_and_approval_stay_with_their_own_sessions() {
    use crate::session::engine::{SessionEngineCommand, SessionEngineControl};
    use crate::session::{
        PermissionRequestEvent, PermissionResponse, SessionEngine, SessionEngineProjection,
        SessionTransportEvent, StartedSession, TurnOutcome,
    };
    use agent_client_protocol::schema::v1::{
        RequestPermissionOutcome, RequestPermissionRequest, RequestPermissionResponse,
        SelectedPermissionOutcome,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};

    tokio::time::timeout(Duration::from_secs(10), async {
        let manager = SessionManager::default();
        let (sessions_tx, mut sessions_rx) = mpsc::unbounded_channel();
        let next = AtomicUsize::new(1);
        let factory_manager = manager.clone();
        let factory: SessionFactory = Arc::new(move |_| {
            let projection = SessionEngineProjection {
                session_id: format!("test-{}", next.fetch_add(1, Ordering::Relaxed)),
                permission_mode_label: "default".into(),
                ..Default::default()
            };
            let (engine, controls, events) = SessionEngine::new_managed(factory_manager.clone(), projection.clone());
            sessions_tx.send((controls, events)).unwrap();
            Ok(StartedSession {
                engine,
                projection,
                models: Vec::new(),
                reasoning_effort: None,
                restored: None,
            })
        });
        let (agent_transport, client_transport) = Channel::duplex();
        let (permissions, mut received) = mpsc::unbounded_channel();
        let agent = run_over(manager.clone(), factory, None, agent_transport);
        let client = Client.builder().on_receive_request(
            async move |request: RequestPermissionRequest, responder, _connection| {
                permissions.send((request.session_id, responder))
                    .map_err(agent_client_protocol::Error::into_internal_error)?;
                Ok(())
            },
            agent_client_protocol::on_receive_request!(),
        ).connect_with(client_transport, async move |connection| {
            connection.send_request(InitializeRequest::new(ProtocolVersion::V1)).block_task().await?;
            let cwd = std::env::current_dir().unwrap();
            let a = connection.send_request(NewSessionRequest::new(cwd.clone())).block_task().await?.session_id;
            let (mut a_controls, a_events) = sessions_rx.recv().await.unwrap();
            let first = send_prompt(&connection, &a, "first");
            let exercise = async {
                let Some(SessionEngineControl::Command(SessionEngineCommand::Request(crate::session::SessionCommand::SubmitPrompt(prompt)))) = a_controls.recv().await else {
                    panic!("expected first prompt")
                };
                a_events.send(SessionTransportEvent::QueuedPromptAccepted { prompt }).unwrap();
                let (permission_tx, permission_rx) = tokio::sync::oneshot::channel();
                a_events.send(SessionTransportEvent::PermissionRequested {
                    id: manager.test_permission(permission_tx, false),
                    event: PermissionRequestEvent::new("call", "shell__exec", "check"),
                }).unwrap();
                let (owner, approval) = received.recv().await.unwrap();
                assert_eq!(owner, a);
                let b = connection.send_request(NewSessionRequest::new(cwd)).block_task().await?.session_id;
                assert_ne!(a, b);
                let (mut b_controls, b_events) = sessions_rx.recv().await.unwrap();
                let busy = send_prompt(&connection, &a, "still running").await.unwrap_err();
                assert_eq!(busy.code, agent_client_protocol::ErrorCode::InvalidRequest);
                let second = send_prompt(&connection, &b, "second");
                let cancel = async {
                    let Some(SessionEngineControl::Command(SessionEngineCommand::Request(crate::session::SessionCommand::SubmitPrompt(prompt)))) = b_controls.recv().await else {
                        panic!("expected second prompt")
                    };
                    let id = prompt.id.clone();
                    b_events.send(SessionTransportEvent::QueuedPromptAccepted { prompt }).unwrap();
                    connection.send_notification(CancelNotification::new(b.clone()))?;
                    assert!(matches!(
                        b_controls.recv().await,
                        Some(SessionEngineControl::Command(SessionEngineCommand::CancelPrompt(target))) if target == id
                    ));
                    let busy = send_prompt(&connection, &b, "cancelling").await.unwrap_err();
                    assert_eq!(busy.code, agent_client_protocol::ErrorCode::InvalidRequest);
                    b_events.send(SessionTransportEvent::TurnFinished { outcome: TurnOutcome::Interrupted }).unwrap();
                    Ok::<_, agent_client_protocol::Error>(())
                };
                let (second, cancel) = tokio::join!(second, cancel);
                cancel?;
                assert_eq!(second?.stop_reason, StopReason::Cancelled);
                assert!(a_controls.try_recv().is_err());
                approval.respond(RequestPermissionResponse::new(RequestPermissionOutcome::Selected(
                    SelectedPermissionOutcome::new("allow_once"),
                )))?;
                assert_eq!(permission_rx.await.unwrap(), PermissionResponse::AllowOnce);
                a_events.send(SessionTransportEvent::TurnFinished { outcome: TurnOutcome::Completed }).unwrap();
                Ok::<_, agent_client_protocol::Error>(b_controls)
            };
            let (first, other) = tokio::join!(first, exercise);
            assert_eq!(first?.stop_reason, StopReason::EndTurn);
            Ok((a_controls, other?))
        });
        let (agent, client) = tokio::join!(agent, client);
        agent.unwrap();
        let (mut a, mut b) = client.unwrap();
        assert!(matches!(a.recv().await, Some(SessionEngineControl::Shutdown)));
        assert!(matches!(b.recv().await, Some(SessionEngineControl::Shutdown)));
    }).await.expect("ACP sessions should progress independently");
}
