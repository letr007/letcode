use super::*;

use crate::agent::request_builder::HistoryItem;
use crate::agent::{Agent, ConfiguredPrimaryRouteFactory, PrimaryRouteFactory};
use crate::configuration::{AppConfig, ModelRoute};
use crate::event_store::{TranscriptEvent, read_records};
use crate::projection::user_content::{UserMessageContent, UserMessageSubmission};
use crate::session::TranscriptRecorder;
use crate::session::engine::SessionEngineCommand;
use crate::session::{
    SessionCommand, SessionEngine, SessionEngineIngress, SessionTransportEvent, TurnOutcome,
};
use std::fs;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

struct StubHarness {
    _directory: tempfile::TempDir,
    stub: tokio::task::JoinHandle<()>,
    requests: Arc<StdMutex<Vec<serde_json::Value>>>,
    transcript: Arc<StdMutex<TranscriptRecorder>>,
    engine: SessionEngine,
    ingress: SessionEngineIngress,
    events: tokio::sync::mpsc::UnboundedReceiver<SessionTransportEvent>,
    workspace: PathBuf,
}

enum FirstResponse {
    Text,
    ToolCall,
    Parallel {
        streaming: bool,
        calls: [(&'static str, serde_json::Value); 2],
    },
    Held {
        body: Option<String>,
        arrived: Arc<tokio::sync::Notify>,
        release: Arc<tokio::sync::Notify>,
    },
}

async fn serve_recorded_responses(
    listener: tokio::net::TcpListener,
    requests: Arc<StdMutex<Vec<serde_json::Value>>>,
    first_response: FirstResponse,
) {
    let mut served = 0usize;
    let mut open_responses = Vec::new();
    while let Ok((mut stream, _)) = listener.accept().await {
        let mut request = Vec::new();
        let mut chunk = [0u8; 4096];
        let (header_end, content_length) = loop {
            let read = stream.read(&mut chunk).await.expect("stub request read");
            assert!(read > 0, "stub request closed before headers");
            request.extend_from_slice(&chunk[..read]);
            let Some(at) = request.windows(4).position(|part| part == b"\r\n\r\n") else {
                continue;
            };
            let header_end = at + 4;
            let headers = std::str::from_utf8(&request[..header_end]).unwrap();
            let content_length = headers
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().unwrap())
                })
                .expect("responses request has content length");
            break (header_end, content_length);
        };
        while request.len() < header_end + content_length {
            let read = stream.read(&mut chunk).await.expect("stub body read");
            assert!(read > 0, "stub request closed before body");
            request.extend_from_slice(&chunk[..read]);
        }
        requests.lock().expect("record requests").push(
            serde_json::from_slice(&request[header_end..header_end + content_length])
                .expect("request json"),
        );

        let body = if served == 0 {
            match &first_response {
                FirstResponse::Text => Some(stub_text_sse()),
                FirstResponse::ToolCall => Some(stub_tool_call_sse()),
                FirstResponse::Parallel { streaming, calls } => {
                    let mut events =
                        vec![json!({"type":"response.output_text.delta","delta":"checking"})];
                    for (id, (name, args)) in ["a", "b"].into_iter().zip(calls) {
                        let item = json!({
                            "type": "function_call", "id": format!("item-{id}"),
                            "call_id": id, "name": name,
                            "arguments": args.to_string()
                        });
                        events.push(json!({"type":"response.output_item.added","item":{"type":"function_call","id":item["id"],"call_id":id,"name":name}}));
                        events.push(json!({"type":"response.function_call_arguments.done","item_id":item["id"],"arguments":item["arguments"]}));
                        events.push(json!({"type":"response.output_item.done","item":item}));
                    }
                    if !*streaming {
                        events.push(
                            json!({"type":"response.completed","response":{"status":"completed"}}),
                        );
                    }
                    let body = events
                        .iter()
                        .map(|event| format!("data: {event}\n\n"))
                        .collect::<String>();
                    if *streaming {
                        let response = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{body}\r\n",
                            body.len()
                        );
                        stream.write_all(response.as_bytes()).await.unwrap();
                        open_responses.push(stream);
                        served += 1;
                        continue;
                    }
                    Some(body)
                }
                FirstResponse::Held {
                    body,
                    arrived,
                    release,
                } => {
                    arrived.notify_one();
                    release.notified().await;
                    body.clone()
                }
            }
        } else {
            Some(stub_text_sse())
        };
        served += 1;
        let response = match body {
            Some(body) => format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            ),
            None => {
                let body = r#"{"error":{"code":"server_error","message":"held request rejected"}}"#;
                format!(
                    "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
            }
        };
        stream
            .write_all(response.as_bytes())
            .await
            .expect("stub response write");
    }
}

async fn harness(
    first_response: FirstResponse,
    hold: Option<Arc<tokio::sync::Notify>>,
) -> StubHarness {
    configured_harness(first_response, hold, |_, _| {}).await
}

async fn configured_harness(
    first_response: FirstResponse,
    hold: Option<Arc<tokio::sync::Notify>>,
    configure: impl FnOnce(&mut SessionEngineConfig, &mut Agent),
) -> StubHarness {
    let directory = tempfile::tempdir().expect("temp directory");
    let workspace = directory.path().join("workspace");
    fs::create_dir_all(&workspace).expect("create workspace");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("stub listener");
    let address: SocketAddr = listener.local_addr().expect("stub address");
    let requests = Arc::new(StdMutex::new(Vec::new()));
    let parallel = matches!(first_response, FirstResponse::Parallel { .. });
    let async_tools = if matches!(
        first_response,
        FirstResponse::Parallel {
            streaming: true,
            ..
        }
    ) {
        r#"["test__parallel"]"#
    } else {
        "[]"
    };
    let stub = tokio::spawn(serve_recorded_responses(
        listener,
        Arc::clone(&requests),
        first_response,
    ));

    let sessions_dir = directory.path().join("sessions");
    fs::create_dir_all(&sessions_dir).expect("create sessions directory");
    let config_path = directory.path().join("letcode.toml");
    fs::write(
        &config_path,
        format!(
            r#"
config_version = 1
active_provider = "test"

[global]
redact = false
sessions_dir = "{}"

[providers.test]
protocol = "responses"
model = "model"
[providers.test.auth]
type = "bearer"
credential = "test-key"
[providers.test.endpoints]
base_url = "http://{address}"
[providers.test.models.model]
context_window = 128000
effective_input_limit_tokens = 64000
protocol_settings.responses.async_tools = {async_tools}
[providers.test.models.model.capabilities]
tools = true
parallel_tool_calls = {parallel}
[providers.test.models.model.generation]
parallel_tool_calls = {parallel}
max_output_tokens = 4096
"#,
            toml_path(&sessions_dir)
        ),
    )
    .expect("write config");
    let config = AppConfig::load_from_path(&config_path).expect("load config");

    let mut recorder = TranscriptRecorder::create(&sessions_dir).expect("create transcript");
    recorder
        .record_session_started("test/model")
        .expect("record session start");
    recorder
        .record_user_message("earlier prompt")
        .expect("record earlier prompt");
    recorder
        .record_assistant_message("earlier answer")
        .expect("record earlier answer");
    let transcript = Arc::new(StdMutex::new(recorder));

    let factory = Arc::new(ConfiguredPrimaryRouteFactory::new_with_runtime_catalog(
        config.providers.clone(),
        config.global.retry.clone(),
        config.runtime_catalog.clone(),
    ));
    let guidance = Arc::new(
        crate::guidance::Guidance::load(
            Arc::new(crate::workspace::Workspace::open(&workspace).unwrap()),
            &config.config_dir,
            &config.memory,
        )
        .unwrap(),
    );
    let mut agent = Agent::with_guidance("model", None, None, guidance).unwrap();
    agent.apply_prepared_route(
        factory
            .prepare_route(ModelRoute::new("test", "model"))
            .expect("prepare route"),
    );
    agent.set_primary_route_factory(factory);
    if let Some(release) = hold {
        agent
            .try_register_tool(HoldingTool {
                release: Some(release),
            })
            .expect("register holding tool");
    }
    crate::configure_agent_runtime_snapshot_provider(&mut agent, &transcript);

    let mut settings =
        crate::session_engine_config(&config, Default::default(), String::new(), Vec::new());
    configure(&mut settings, &mut agent);
    let (mut engine, _) = SessionEngine::start(
        agent,
        Arc::clone(&transcript),
        "model".into(),
        settings,
        &super::watched(&config),
    )
    .expect("start engine");
    let ingress = engine.take_ingress();
    let events = engine.take_event_egress().into_receiver();

    StubHarness {
        _directory: directory,
        stub,
        requests,
        transcript,
        engine,
        ingress,
        events,
        workspace,
    }
}

#[tokio::test]
async fn workflow_sleep_wakes_for_pending_work_but_interrupt_cancels_the_turn() {
    use SessionTransportEvent as Event;

    #[derive(Debug)]
    enum Signal {
        Insert,
        Shell,
        Child,
        Interrupt,
    }

    for signal in [
        Signal::Insert,
        Signal::Shell,
        Signal::Child,
        Signal::Interrupt,
    ] {
        tokio::time::timeout(Duration::from_secs(10), async {
            let arrived = Arc::new(tokio::sync::Notify::new());
            let release = Arc::new(tokio::sync::Notify::new());
            let mut h = harness(
                FirstResponse::Held {
                    body: Some(stub_call_sse(
                        "workflow__sleep",
                        r#"{"seconds":60,"reason":"waiting for work"}"#,
                    )),
                    arrived: arrived.clone(),
                    release: release.clone(),
                },
                None,
            )
            .await;
            h.ingress
                .submit(SessionCommand::SubmitPrompt("wait".into()))
                .unwrap();
            arrived.notified().await;
            if matches!(signal, Signal::Insert) {
                h.ingress
                    .submit(SessionCommand::SubmitPrompt("next".into()))
                    .unwrap();
            }
            release.notify_one();
            let outcome = loop {
                match h.events.recv().await.unwrap() {
                    Event::ToolStarted(tool) if tool.name == "workflow__sleep" => match signal {
                        Signal::Insert => {}
                        Signal::Shell => integration_tests::finish_background_shell(&h.ingress),
                        Signal::Child => {
                            let parent_session_id =
                                h.transcript.lock().unwrap().session_id().to_owned();
                            submit_background_completion(
                                &h.ingress,
                                SessionEngineCommand::BackgroundSubagentCompleted {
                                    generation: None,
                                    launch_revision: 0,
                                    parent_session_id,
                                    result: Ok(run_summary(
                                        "run",
                                        "child",
                                        "explorer",
                                        SubagentStatus::Completed,
                                    )),
                                },
                            );
                        }
                        Signal::Interrupt => h.ingress.request_interrupt().unwrap(),
                    },
                    Event::TurnFinished { outcome } => break outcome,
                    Event::Error(error) => panic!("{}", observed_error(&error)),
                    _ => {}
                }
            };
            h.ingress.shutdown().unwrap();
            h.engine.join().await.unwrap();
            h.stub.abort();
            let recorder = h.transcript.lock().unwrap();
            let mut events = recorder.records().iter().map(|record| &record.event);
            if matches!(signal, Signal::Interrupt) {
                assert_eq!(outcome, TurnOutcome::Interrupted);
                assert!(
                    events.any(|event| matches!(event, TranscriptEvent::ToolCallCancelled { .. }))
                );
            } else {
                assert_eq!(outcome, TurnOutcome::Completed);
                assert!(
                    events.any(|event| matches!(event,
                        TranscriptEvent::ToolCallFinished { ok: true, output, .. }
                            if output.data.as_ref().unwrap()["woken_early"] == true
                    )),
                    "{signal:?}"
                );
            }
        })
        .await
        .unwrap_or_else(|_| panic!("sleep did not respond to {signal:?}"));
    }
}

#[tokio::test]
async fn a_timed_out_tool_has_one_result_after_resume() {
    let mut h = configured_harness(
        FirstResponse::ToolCall,
        Some(Arc::new(tokio::sync::Notify::new())),
        |_, agent| agent.set_tool_timeout_secs(Some(1)),
    )
    .await;
    h.ingress
        .submit(SessionCommand::SubmitPrompt("hold".into()))
        .unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            match h.events.recv().await.unwrap() {
                SessionTransportEvent::TurnFinished { outcome } => {
                    assert_eq!(outcome, TurnOutcome::Completed);
                    break;
                }
                SessionTransportEvent::Error(error) => panic!("{}", observed_error(&error)),
                _ => {}
            }
        }
    })
    .await
    .unwrap();
    let (id, path) = {
        let recorder = h.transcript.lock().unwrap();
        (recorder.session_id().to_owned(), recorder.path().to_owned())
    };
    h.ingress.shutdown().unwrap();
    h.engine.join().await.unwrap();
    h.stub.abort();
    drop(h.transcript);

    let resumed = crate::session::prepare_resume_package(path.parent().unwrap(), id).unwrap();
    let history = resumed.snapshot.snapshot.active_history_items();
    let mut outputs = history.iter().filter_map(|item| match item {
        HistoryItem::ToolOutput {
            call_id,
            output_json,
            ..
        } if call_id == "call-1" => Some(output_json),
        _ => None,
    });
    let output: serde_json::Value = serde_json::from_str(outputs.next().unwrap()).unwrap();
    assert_eq!(output["data"]["status"], "timed_out");
    assert!(outputs.next().is_none());
}

struct ParallelRead {
    waiting: tokio::sync::mpsc::UnboundedSender<tokio::sync::oneshot::Sender<()>>,
    finished: Arc<tokio::sync::Notify>,
}

#[async_trait::async_trait]
impl ToolHandler for ParallelRead {
    fn name(&self) -> &str {
        "test__parallel"
    }

    fn description(&self) -> &str {
        "Read a value or hold the request open."
    }

    fn parameters(&self) -> serde_json::Value {
        json!({"type":"object","properties":{"hold":{"type":"boolean"}},"required":["hold"],"additionalProperties":false})
    }

    fn permission_class(&self) -> crate::tool::ToolPermissionClass {
        crate::tool::ToolPermissionClass::Read
    }

    fn parallelism(&self) -> crate::tool::ToolParallelism {
        crate::tool::ToolParallelism::Parallel
    }

    async fn execute(&self, args: serde_json::Value) -> Result<serde_json::Value> {
        if args["hold"] == true {
            let (release, wait) = tokio::sync::oneshot::channel();
            self.waiting.send(release).unwrap();
            wait.await?;
        }
        let value = json!({"value": "ready"});
        self.finished.notify_one();
        Ok(value)
    }
}

#[tokio::test(flavor = "current_thread")]
async fn interrupt_commits_completed_parallel_results_before_cancelling_pending_calls() {
    for streaming in [false, true] {
        tokio::time::timeout(Duration::from_secs(10), async {
            let (waiting, mut held) = tokio::sync::mpsc::unbounded_channel();
            let finished = Arc::new(tokio::sync::Notify::new());
            let calls = [
                ("test__parallel", json!({"hold": true})),
                ("test__parallel", json!({"hold": false})),
            ];
            let mut h = configured_harness(
                FirstResponse::Parallel { streaming, calls },
                None,
                |_, agent| {
                    agent.set_tool_timeout_secs(None);
                    agent
                        .try_register_tool(ParallelRead {
                            waiting,
                            finished: finished.clone(),
                        })
                        .unwrap();
                },
            )
            .await;
            let before = h.transcript.lock().unwrap().records().len();
            h.ingress
                .submit(SessionCommand::SubmitPrompt(UserMessageSubmission::from(
                    "read both",
                )))
                .unwrap();

            let mut pending = None;
            let mut ready = false;
            while pending.is_none() || !ready {
                tokio::select! {
                    started = held.recv(), if pending.is_none() => pending = Some(started.unwrap()),
                    () = finished.notified(), if !ready => ready = true,
                    event = h.events.recv() => match event.unwrap() {
                        SessionTransportEvent::Error(event) => panic!("{}", observed_error(&event)),
                        SessionTransportEvent::TurnFinished { outcome } => panic!("unexpected turn end: {outcome:?}"),
                        SessionTransportEvent::PermissionRequested{event,..}=>panic!("unexpected approval {event:?}"),
                        _ => {}
                    }
                }
            }
            let mut pending = pending.unwrap();
            assert!(!pending.is_closed());
            h.ingress.request_interrupt().unwrap();
            loop {
                match h.events.recv().await.unwrap() {
                    SessionTransportEvent::TurnFinished { outcome } => {
                        assert_eq!(outcome, TurnOutcome::Interrupted);
                        break;
                    }
                    SessionTransportEvent::Error(error) => panic!("{}", error.message),
                    _ => {}
                }
            }
            pending.closed().await;
            h.ingress.shutdown().unwrap();
            h.engine.join().await.unwrap();
            h.stub.abort();
            assert_eq!(h.requests.lock().unwrap().len(), 1);

            let path = h.transcript.lock().unwrap().path().to_owned();
            let records = read_records(&path).unwrap();
            let phases: Vec<_> = records[before..].iter().filter_map(|record| match &record.event {
                TranscriptEvent::LlmRequestTelemetry { phase, .. } => Some(phase.as_str()),
                _ => None,
            }).collect();
            assert_eq!(phases, ["prepared", if streaming { "interrupted" } else { "completed" }]);
            let events = records[before..]
                .iter()
                .map(|record| &record.event)
                .filter(|event| {
                    matches!(
                        event,
                        TranscriptEvent::AssistantTurn(_)
                            | TranscriptEvent::ToolCallFinished { .. }
                            | TranscriptEvent::ToolCallCancelled { .. }
                            | TranscriptEvent::TurnInterrupted { .. }
                            | TranscriptEvent::TurnFinalized(_)
                    )
                })
                .collect::<Vec<_>>();
            assert!(
                matches!(events.as_slice(), [
                TranscriptEvent::AssistantTurn(turn),
                TranscriptEvent::ToolCallFinished { call_id: done, ok: true, output, .. },
                TranscriptEvent::ToolCallCancelled { call_id: cancelled, .. },
                TranscriptEvent::TurnInterrupted { turn_id: Some(1), .. }
            ] if turn.text().as_deref() == Some("checking")
                && turn.calls().map(|call| call.call_id.as_str()).eq(["a", "b"])
                && done == "b" && output.data.as_ref() == Some(&json!({"value": "ready"}))
                && cancelled == "a"),
                "streaming={streaming}: {events:?}"
            );

            assert_interrupt_transaction(&path);
        })
        .await
        .unwrap_or_else(|_| panic!("interrupt timed out, streaming={streaming}"));
    }
}

#[tokio::test]
async fn interrupt_during_delegation_approval_keeps_the_previous_denial() {
    use crate::session::{PermissionResponse, SessionTransportEvent as Event};

    tokio::time::timeout(Duration::from_secs(10), async {
        let calls = [
            ("agent__explore", json!({"task": "inspect"})),
            ("agent__oracle", json!({"task": "review"})),
        ];
        let mut h = configured_harness(
            FirstResponse::Parallel {
                streaming: false,
                calls,
            },
            None,
            |_, agent| agent.set_permission_mode(crate::configuration::PermissionMode::Safe),
        )
        .await;
        h.ingress
            .submit(SessionCommand::SubmitPrompt(UserMessageSubmission::from(
                "delegate both",
            )))
            .unwrap();
        let mut approvals = Vec::new();
        loop {
            match h.events.recv().await.unwrap() {
                Event::PermissionRequested { id, event } => {
                    approvals.push(event.call_id);
                    match approvals.len() {
                        1 => h
                            .ingress
                            .manager()
                            .respond_permission(id, PermissionResponse::Deny)
                            .unwrap(),
                        2 => h.ingress.request_interrupt().unwrap(),
                        _ => panic!("unexpected approval: {approvals:?}"),
                    }
                }
                Event::TurnFinished { outcome } => {
                    assert_eq!(outcome, TurnOutcome::Interrupted);
                    break;
                }
                Event::Error(event) => panic!("{}", observed_error(&event)),
                _ => {}
            }
        }
        assert_eq!(approvals, ["a", "b"]);
        h.ingress.shutdown().unwrap();
        h.engine.join().await.unwrap();
        h.stub.abort();
        assert_eq!(h.requests.lock().unwrap().len(), 1);

        let path = h.transcript.lock().unwrap().path().to_owned();
        let records = read_records(&path).unwrap();
        let events = records
            .iter()
            .map(|record| &record.event)
            .filter(|event| {
                matches!(
                    event,
                    TranscriptEvent::PermissionDecision { .. }
                        | TranscriptEvent::ToolCallStarted { .. }
                        | TranscriptEvent::ToolCallFinished { .. }
                        | TranscriptEvent::ToolCallCancelled { .. }
                        | TranscriptEvent::SubagentStarted { .. }
                        | TranscriptEvent::TurnInterrupted { .. }
                        | TranscriptEvent::TurnFinalized(_)
                )
            })
            .collect::<Vec<_>>();
        let [
            TranscriptEvent::PermissionDecision {
                call_id: Some(denied),
                allowed: false,
                ..
            },
            TranscriptEvent::ToolCallFinished {
                call_id,
                ok: false,
                output,
                ..
            },
            TranscriptEvent::ToolCallCancelled {
                call_id: cancelled, ..
            },
            TranscriptEvent::TurnInterrupted {
                turn_id: Some(1), ..
            },
        ] = events.as_slice()
        else {
            panic!("unexpected delegation results: {events:?}");
        };
        assert_eq!(denied, "a");
        assert_eq!(call_id, "a");
        assert_eq!(cancelled, "b");
        assert_eq!(
            output.error.as_ref().unwrap().message,
            "user denied permission"
        );
        assert_interrupt_transaction(&path);
    })
    .await
    .expect("interrupt during delegation approval");
}

fn assert_interrupt_transaction(path: &std::path::Path) {
    let rows = fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|row| serde_json::from_str::<serde_json::Value>(row).unwrap())
        .collect::<Vec<_>>();
    let terminal = rows
        .windows(3)
        .find(|rows| rows[0]["kind"] == "tool_call_cancelled")
        .unwrap();
    assert_eq!(terminal[1]["kind"], "turn_interrupted");
    assert_eq!(terminal[2]["journal_entry"], "transaction_commit");
    assert_eq!(terminal[2]["transaction_count"], 2);
    assert_eq!(terminal[0]["transaction_id"], terminal[2]["transaction_id"]);
    assert_eq!(terminal[1]["transaction_id"], terminal[2]["transaction_id"]);
}

#[cfg(unix)]
#[tokio::test]
async fn enabling_a_slow_mcp_server_keeps_withdrawal_shell_and_close_available() {
    use crate::session::SessionTransportEvent as Event;
    tokio::time::timeout(Duration::from_secs(8), async {
        let mut h = configured_harness(FirstResponse::Text, None, |settings, _| {
            let path = &settings.mcp_config_path;
            let mut text = fs::read_to_string(path).unwrap();
            text.push_str(
                r#"
[mcp.waiting]
enabled = false
[mcp.waiting.local]
command = ["sh", "-c", "exec sleep 60"]
"#,
            );
            fs::write(path, text).unwrap();
            settings.mcp_config = AppConfig::load_from_path(path).unwrap().mcp;
        })
        .await;
        h.ingress
            .submit(SessionCommand::ToggleMcpServer("waiting".to_string()))
            .unwrap();
        loop {
            match h.events.recv().await.unwrap() {
                Event::McpServerUpdating { updating: true, .. } => break,
                Event::McpDiagnostic(notice) => panic!("{}", notice.message),
                _ => {}
            }
        }
        let handle = h.ingress.handle();
        assert!(
            handle
                .submit_prompt(UserMessageSubmission::new(
                    "pending",
                    UserMessageContent::from("queued")
                ))
                .unwrap()
        );
        handle
            .start_shell("live".into(), "pwd".into())
            .await
            .unwrap();
        handle.withdraw_prompt("pending".into()).await.unwrap();
        let view = handle.subscribe().unwrap().view;
        assert!(view.mcp_updating.contains("waiting"));
        assert!(!view.running);
        assert!(h.requests.lock().unwrap().is_empty());
        h.ingress.shutdown().unwrap();
        h.engine.join().await.unwrap();
        h.stub.abort();
    })
    .await
    .unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn mcp_progress_is_live_and_a_queued_turn_takes_the_new_catalog() {
    use crate::configuration::{McpLocalServerConfig, McpServerConfig, McpTransportConfig};
    use crate::session::SessionTransportEvent as Event;

    let server = r#"
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"fake","version":"1"}}}\n' "$id"
      ;;
    *'"method":"tools/list"'*)
      while [ ! -e "$1" ]; do sleep 0.02; done
      printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[{"name":"probe","inputSchema":{"type":"object"},"annotations":{"readOnlyHint":true}}]}}\n' "$id"
      ;;
  esac
done
"#;
    tokio::time::timeout(Duration::from_secs(15), async {
        let release = Arc::new(tokio::sync::Notify::new());
        let mut h = configured_harness(
            FirstResponse::ToolCall,
            Some(release.clone()),
            |settings, _| {
                settings.submit_while_running = SubmitWhileRunning::Queue;
                for name in ["slow", "fast"] {
                    settings.mcp_config.insert(
                        name.into(),
                        McpServerConfig {
                            enabled: true,
                            timeout_ms: 10_000,
                            transport: McpTransportConfig::Local(McpLocalServerConfig {
                                command: vec![
                                    "sh".into(),
                                    "-c".into(),
                                    server.into(),
                                    "fake".into(),
                                    name.into(),
                                ],
                                environment: Default::default(),
                            }),
                        },
                    );
                }
            },
        )
        .await;
        let prompt = |id: &str| {
            SessionCommand::SubmitPrompt(UserMessageSubmission::new(
                id,
                UserMessageContent::from(id),
            ))
        };
        h.ingress.submit(prompt("first")).unwrap();
        loop {
            match h.events.recv().await.unwrap() {
                Event::ToolStarted(tool) if tool.name == "test__hold" => break,
                Event::Error(event) => panic!("{}", event.message),
                _ => {}
            }
        }
        h.ingress.submit(prompt("second")).unwrap();
        for (name, expected) in [("fast", vec!["fast"]), ("slow", vec!["slow", "fast"])] {
            fs::write(h.workspace.join(name), "").unwrap();
            loop {
                match h.events.recv().await.unwrap() {
                    Event::McpToolsDiscovered(entries) => {
                        assert_eq!(
                            entries.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
                            expected
                        );
                        let snapshot = h.ingress.handle().subscribe().unwrap().view;
                        assert!(snapshot.running);
                        assert_eq!(
                            snapshot.mcp_servers[name].status.tools()[0].name,
                            format!("mcp__{name}__probe")
                        );
                        break;
                    }
                    Event::McpDiagnostic(notice) => panic!("{}", notice.message),
                    Event::TurnFinished { .. } => panic!("turn left the held tool"),
                    _ => {}
                }
            }
        }
        release.notify_one();
        let mut finished = 0;
        while finished < 2 {
            match h.events.recv().await.unwrap() {
                Event::TurnFinished { outcome } => {
                    assert_eq!(outcome, TurnOutcome::Completed);
                    finished += 1;
                }
                Event::Error(event) => panic!("{}", event.message),
                _ => {}
            }
        }
        h.ingress.shutdown().unwrap();
        h.engine.join().await.unwrap();
        h.stub.abort();
        let requests = h.requests.lock().unwrap();
        assert_eq!(requests.len(), 3);
        for name in ["mcp__fast__probe", "mcp__slow__probe"] {
            let present = |payload: &serde_json::Value| {
                payload["tools"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|tool| tool["name"] == name)
            };
            assert!(!present(&requests[0]) && !present(&requests[1]));
            assert!(present(&requests[2]));
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn shell_start_log_failure_closes_the_session_before_launch() {
    tokio::time::timeout(Duration::from_secs(15), async {
        let mut harness = harness(FirstResponse::Text, None).await;
        let handle = harness.ingress.handle();
        let manager = harness.ingress.manager().clone();
        let log = {
            let mut recorder = harness.transcript.lock().unwrap();
            recorder.replace_sink_for_test(crate::event_store::sync_failing_sink(Arc::default()));
            recorder.path().to_owned()
        };
        let error = handle
            .start_shell("write".into(), "echo launched > launched".into())
            .await
            .unwrap_err();
        assert!(error.to_string().contains("injected sync failure"));
        assert!(manager.get(handle.id()).is_none());
        assert!(handle.submit(SessionCommand::Interrupt).is_err());
        let mut failures = Vec::new();
        while let Some(event) = harness.events.recv().await {
            match event {
                SessionTransportEvent::Error(error) => failures.push(observed_error(&error)),
                SessionTransportEvent::UserShellStarted { .. } => {
                    panic!("shell started before commit")
                }
                _ => {}
            }
        }
        assert!(
            failures
                .iter()
                .any(|error| error.contains("injected sync failure"))
        );
        let error = harness.engine.join().await.unwrap_err();
        assert!(error.to_string().contains("injected sync failure"));
        assert!(!harness.workspace.join("launched").exists());
        let recovered =
            TranscriptRecorder::open_existing(log.parent().unwrap(), handle.id()).unwrap();
        assert!(
            recovered
                .records()
                .iter()
                .all(|record| !matches!(record.event, TranscriptEvent::UserShellStarted { .. }))
        );
        harness.stub.abort();
    })
    .await
    .expect("session shutdown timed out");
}

#[tokio::test]
async fn instruction_errors_preserve_input_and_each_turn_uses_one_snapshot() {
    tokio::time::timeout(Duration::from_secs(30), async {
        let release = Arc::new(tokio::sync::Notify::new());
        let mut harness = harness(FirstResponse::ToolCall, Some(Arc::clone(&release))).await;
        let path = harness.workspace.join("AGENTS.md");
        fs::write(&path, [0xff]).unwrap();
        let read_error = fs::read_to_string(&path).unwrap_err();
        let submit = |id: &str, text: &str| {
            harness
                .ingress
                .submit(SessionCommand::SubmitPrompt(UserMessageSubmission::new(
                    id,
                    UserMessageContent::from(text),
                )))
                .unwrap();
        };
        let original = "retain-input-729";
        submit("broken", original);
        let mut message_id = None;
        let mut error = None;
        loop {
            match harness.events.recv().await.unwrap() {
                SessionTransportEvent::UserMessage(message) if message.submission_id == "broken" => {
                    message_id = message.message_id;
                }
                SessionTransportEvent::Error(event) => error = Some(observed_error(&event)),
                SessionTransportEvent::TurnFinished { outcome } => {
                    assert_eq!(outcome, TurnOutcome::Failed);
                    break;
                }
                _ => {}
            }
        }
        let error = error.unwrap();
        assert!(error.contains(&path.canonicalize().unwrap().display().to_string()));
        assert!(error.contains(&read_error.to_string()));
        assert!(harness.requests.lock().unwrap().is_empty());
        {
            let recorder = harness.transcript.lock().unwrap();
            assert_initial_turn_transaction(&recorder, "user_message");
            let input = recorder.records().iter().find(|record| {
                matches!(&record.event, TranscriptEvent::UserMessage { content } if content.text == original)
            }).unwrap();
            assert_eq!(message_id.unwrap(), format!("seq-{}", input.sequence));
        }

        fs::write(&path, "instructions-before-tool-729").unwrap();
        for id in ["retry", "next"] {
            submit(id, id);
            loop {
                match harness.events.recv().await.unwrap() {
                    SessionTransportEvent::ToolStarted(tool) if tool.name == "test__hold" => {
                        fs::write(&path, "instructions-after-tool-729").unwrap();
                        release.notify_one();
                    }
                    SessionTransportEvent::Error(event) => panic!("{}", observed_error(&event)),
                    SessionTransportEvent::TurnFinished { outcome } => {
                        assert_eq!(outcome, TurnOutcome::Completed);
                        break;
                    }
                    _ => {}
                }
            }
        }

        assert!(harness.transcript.lock().unwrap().records().iter().any(|record| {
            matches!(record.event, TranscriptEvent::TurnInterrupted { turn_id: Some(1), .. })
        }));
        {
            let requests = harness.requests.lock().unwrap();
            assert_eq!(requests.len(), 3);
            assert!(requests[0]["input"].to_string().contains(original));
            for request in &requests[..2] {
                let instructions = request["instructions"].as_str().unwrap();
                assert!(instructions.contains("instructions-before-tool-729"));
                assert!(!instructions.contains("instructions-after-tool-729"));
            }
            let instructions = requests[2]["instructions"].as_str().unwrap();
            assert!(instructions.contains("instructions-after-tool-729"));
            assert!(!instructions.contains("instructions-before-tool-729"));
        }
        harness.ingress.shutdown().unwrap();
        harness.engine.join().await.unwrap();
        harness.stub.abort();
    })
    .await
    .expect("instruction reload timed out");
}

#[cfg(unix)]
#[tokio::test]
async fn closing_a_session_stops_its_background_shell_and_preserves_the_outcome() {
    use crate::event_store::BackgroundShellResult;
    tokio::time::timeout(Duration::from_secs(15), async {
        let harness = harness(FirstResponse::Text, None).await;
        let handle = harness.ingress.handle();
        let tasks = handle.shell_tasks();
        let registry = crate::tool::ToolRegistry::default_tools();
        let mut context = crate::tool::ToolExecutionContext::default();
        context.session_id = Some(handle.id().to_owned());
        context.shell_tasks = Some(Arc::new(tasks.clone()));
        let result = registry.call_with_context(
            "shell__exec",
            json!({"command": r#"sleep 60 & echo "$$ $!""#, "background": true}),
            context.clone(),
        ).await;
        let data = result.data.unwrap();
        let id = data["task_id"].as_str().unwrap();
        let log = PathBuf::from(data["output_path"].as_str().unwrap());
        let exited = |pid: i32| {
            (unsafe { libc::kill(pid, 0) != 0 })
                && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
        };
        let descendant = loop {
            let output = fs::read_to_string(&log).unwrap();
            if let Some((leader, child)) = output.trim().split_once(' ')
                && exited(leader.parse().unwrap())
            {
                break child.parse::<i32>().unwrap();
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        };
        assert!(!exited(descendant));
        harness.ingress.submit(SessionCommand::RunShell {
            id: "queued".into(), command: "echo launched > queued".into(),
        }).unwrap();
        harness.ingress.shutdown().unwrap();
        harness.engine.join().await.unwrap();
        assert!(!harness.workspace.join("queued").exists());
        assert!(!log.exists());
        while !exited(descendant) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let records = read_records(harness.transcript.lock().unwrap().path()).unwrap();
        let events = records.iter().filter_map(|record| match &record.event {
            event @ (TranscriptEvent::BackgroundShellStarted { task_id, .. }
                | TranscriptEvent::BackgroundShellFinished { task_id, .. }) if task_id == id => Some(event),
            _ => None,
        }).collect::<Vec<_>>();
        assert!(matches!(events.as_slice(), [
            TranscriptEvent::BackgroundShellStarted { .. },
            TranscriptEvent::BackgroundShellFinished { result: BackgroundShellResult::Killed {reason, ..}, .. }
        ] if reason == "cancelled"));
        assert!(harness.requests.lock().unwrap().is_empty());
        assert!(!registry.call_with_context("shell__output", json!({"task_id": id}), context).await.ok);
        harness.stub.abort();
    }).await.unwrap();
}

#[tokio::test]
async fn closing_an_idle_session_cancels_background_experts_and_releases_the_transcript() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let harness = harness(FirstResponse::Text, None).await;
        let pool = harness.ingress.handle().0.subagents.clone();
        let sessions = harness._directory.path().join("sessions");
        let id = harness.transcript.lock().unwrap().session_id().to_owned();
        let mut parent = Agent::for_workspace(
            "model",
            2,
            4,
            Arc::new(crate::workspace::Workspace::open(&harness.workspace).unwrap()),
        );
        parent.set_primary_route(ModelRoute::new("test", "model"));
        let input = crate::tool::normalize_subagent_input(
            "agent__explore",
            &serde_json::json!({"task": "inspect", "background": true}),
        )
        .unwrap();
        let started = pool
            .start_named_governed(
                &parent,
                "explorer",
                crate::agent::SubagentInvocation {
                    prompt: input.objective.clone(),
                    input,
                    model: None,
                    parent_tool_call_id: None,
                },
                &sessions,
                id.clone(),
                "turn-1".into(),
                Some(harness.transcript.clone()),
                None,
            )
            .unwrap();
        let run_id = started.run_id().to_owned();
        let (entered_tx, entered) = tokio::sync::oneshot::channel();
        let (terminal_tx, terminal) = tokio::sync::oneshot::channel();
        let (release, cleanup) = tokio::sync::oneshot::channel();
        let recorder = harness.transcript;
        let runtime = pool.clone();
        pool.spawn_background(async move {
            let result = runtime
                .complete_started_run_with_executor(started, move |_, _, _, _, _, _| {
                    Box::pin(async move {
                        entered_tx.send(()).unwrap();
                        std::future::pending().await
                    })
                })
                .await
                .unwrap();
            terminal_tx.send(result.status).unwrap();
            cleanup.await.unwrap();
            drop(recorder);
        });
        entered.await.unwrap();
        harness.ingress.request_interrupt().unwrap();
        let (tx, rx) = tokio::sync::oneshot::channel();
        harness
            .ingress
            .submit_transitional(SessionEngineCommand::InspectHistory(tx))
            .unwrap();
        rx.await.unwrap();
        assert!(pool.is_running());

        harness.ingress.shutdown().unwrap();
        assert_eq!(terminal.await.unwrap(), SubagentStatus::Cancelled);
        let joined = harness.engine.join();
        tokio::pin!(joined);
        assert!(futures_util::poll!(joined.as_mut()).is_pending());
        release.send(()).unwrap();
        joined.await.unwrap();
        let reopened = TranscriptRecorder::open_existing(&sessions, &id).unwrap();
        assert!(reopened.records().iter().any(|record| matches!(
            &record.event, TranscriptEvent::SubagentResult { run_id: run, status, .. }
                if run == &run_id && status == "cancelled"
        )));
        harness.stub.abort();
    })
    .await
    .expect("background expert shutdown did not finish");
}

#[cfg(unix)]
#[tokio::test]
async fn undo_and_redo_keep_earlier_background_results_available_without_waking_the_model() {
    check_earlier_background_results(false).await;
}

#[cfg(unix)]
#[tokio::test]
async fn interrupt_keeps_earlier_background_results_available_without_waking_the_model() {
    check_earlier_background_results(true).await;
}

#[cfg(unix)]
async fn check_earlier_background_results(interrupt: bool) {
    tokio::time::timeout(Duration::from_secs(15), async {
        let mut harness = if interrupt {
            let mut harness = harness(FirstResponse::ToolCall, Some(Arc::new(tokio::sync::Notify::new()))).await;
            harness.ingress.submit(SessionCommand::SubmitPrompt(UserMessageSubmission::from("wait"))).unwrap();
            loop {
                match harness.events.recv().await.unwrap() {
                    SessionTransportEvent::ToolStarted(_) => break,
                    SessionTransportEvent::Error(error) => panic!("{}", observed_error(&error)),
                    _ => {}
                }
            }
            harness
        } else {
            harness(FirstResponse::Text, None).await
        };
        let initial_requests = harness.requests.lock().unwrap().len();
        let (session_id, before) = {
            let recorder = harness.transcript.lock().unwrap();
            (recorder.session_id().to_owned(), recorder.sequence())
        };
        let tools = crate::tool::ToolRegistry::default_tools();
        let mut context = crate::tool::ToolExecutionContext::default();
        context.session_id = Some(session_id.clone());
        context.shell_tasks = Some(Arc::new(harness.ingress.handle().shell_tasks()));
        let gate = harness.workspace.join("finish");
        let command = format!(
            "n=0; while [ ! -f '{}' ]; do n=$((n+1)); [ $n -le 100 ] || exit 1; sleep 0.05; done; printf ready",
            gate.display()
        );
        let shell = tools
            .call_with_context(
                "shell__exec",
                json!({"command": command, "background": true, "timeout_secs": 10}),
                context.clone(),
            )
            .await;
        assert!(shell.ok, "{shell:?}");
        let task_id = shell.data.unwrap()["task_id"].as_str().unwrap().to_owned();
        let completion =
            |run: &str, launch_revision| SessionEngineCommand::BackgroundSubagentCompleted {
                generation: None,
                launch_revision,
                parent_session_id: session_id.clone(),
                result: Ok(run_summary(
                    run,
                    "child",
                    "explorer",
                    SubagentStatus::Completed,
                )),
            };

        if interrupt {
            harness.ingress.request_interrupt().unwrap();
        } else {
            harness.ingress.submit(SessionCommand::Undo).unwrap();
            harness.ingress.submit(SessionCommand::Redo).unwrap();
        }
        submit_background_completion(&harness.ingress, completion("earlier", before));
        let mut resumed = 0;
        let mut interrupted = false;
        let mut finished = false;
        while !finished || !(interrupted || resumed == 2) {
            match harness.events.recv().await.unwrap() {
                SessionTransportEvent::SessionResumed { .. } => resumed += 1,
                SessionTransportEvent::TurnFinished { outcome: TurnOutcome::Interrupted } => interrupted = true,
                SessionTransportEvent::BackgroundSubagentCompleted { result, .. }
                    if result.run_id == "earlier" =>
                {
                    finished = true;
                }
                SessionTransportEvent::Error(error) => panic!("{}", observed_error(&error)),
                _ => {}
            }
        }
        assert_eq!(interrupted, interrupt);
        assert_eq!(resumed, if interrupt { 0 } else { 2 });
        fs::write(gate, "").unwrap();
        loop {
            match harness.events.recv().await.unwrap() {
                SessionTransportEvent::BackgroundShellCompleted { task_id: id, .. }
                    if id == task_id =>
                {
                    break;
                }
                SessionTransportEvent::TurnStarted => panic!("old delegation started a turn"),
                SessionTransportEvent::Error(error) => panic!("{}", observed_error(&error)),
                _ => {}
            }
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        harness
            .ingress
            .submit_transitional(SessionEngineCommand::InspectHistory(tx))
            .unwrap();
        rx.await.unwrap();
        assert_eq!(harness.requests.lock().unwrap().len(), initial_requests);
        let output = tools
            .call_with_context(
                "shell__output",
                json!({"task_id": task_id, "offset": 0}),
                context,
            )
            .await;
        assert!(
            output.data.unwrap()["text"]
                .as_str()
                .unwrap()
                .contains("ready")
        );

        let after = harness.transcript.lock().unwrap().sequence();
        harness.ingress.request_interrupt().unwrap();
        harness
            .ingress
            .submit_transitional(completion("later", after))
            .unwrap();
        loop {
            match harness.events.recv().await.unwrap() {
                SessionTransportEvent::TurnFinished { outcome } => {
                    assert_eq!(outcome, TurnOutcome::Completed);
                    break;
                }
                SessionTransportEvent::Error(error) => panic!("{}", observed_error(&error)),
                _ => {}
            }
        }
        assert_eq!(harness.requests.lock().unwrap().len(), initial_requests + 1);
        harness.ingress.shutdown().unwrap();
        harness.engine.join().await.unwrap();
        harness.stub.abort();
    })
    .await
    .unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn idle_user_shell_runs_in_the_workspace_without_waking_the_model() {
    tokio::time::timeout(Duration::from_secs(30), async {
        let mut harness = harness(FirstResponse::Text, None).await;
        harness.ingress.submit(SessionCommand::Undo).unwrap();
        let marker = "user-shell-idle-evidence-7421";
        let command =
            format!("printf '{marker}\\n' > user_shell_cwd.txt; printf '{marker}\\n'; exit 7");
        harness
            .ingress
            .submit(SessionCommand::RunShell {
                id: "shell-idle".into(),
                command,
            })
            .expect("submit user shell");

        let result = loop {
            match harness.events.recv().await.expect("engine event stream") {
                SessionTransportEvent::UserShellFinished { id, result, .. }
                    if id == "shell-idle" =>
                {
                    break result;
                }
                SessionTransportEvent::TurnStarted => {
                    panic!("an idle user shell must not start a model turn")
                }
                SessionTransportEvent::Error(error) => panic!("{}", observed_error(&error)),
                _ => {}
            }
        };
        let shell = result.expect("the shell process reports a result");
        {
            let recorder = harness.transcript.lock().unwrap();
            let branch = recorder.current_context_branch_id().expect("shell branch");
            let records = recorder.records();
            let [created, checkout, started, finished] = &records[records.len() - 4..] else {
                unreachable!()
            };
            assert!(
                matches!(&created.event, TranscriptEvent::ContextBranchCreated {
                branch_id, base_sequence: 0, ..
            } if branch_id == branch)
            );
            assert!(
                matches!(&checkout.event, TranscriptEvent::ContextCheckout { branch_id, .. }
                if branch_id == branch)
            );
            assert!(matches!(
                started.event,
                TranscriptEvent::UserShellStarted { .. }
            ));
            assert!(matches!(
                finished.event,
                TranscriptEvent::UserShellFinished { .. }
            ));
            assert_eq!(started.context_branch_id.as_deref(), Some(branch));
            assert_eq!(finished.context_branch_id, started.context_branch_id);
        }
        assert_eq!(shell.exit_code, Some(7));
        assert!(!shell.cancelled);
        assert!(shell.stdout.text.contains(marker), "{shell:?}");
        assert_eq!(
            fs::read_to_string(harness.workspace.join("user_shell_cwd.txt"))
                .expect("the shell wrote in the workspace"),
            format!("{marker}\n")
        );

        let (reply, reply_rx) = tokio::sync::oneshot::channel();
        harness
            .ingress
            .submit_transitional(SessionEngineCommand::InspectHistory(reply))
            .expect("inspect history");
        let history = reply_rx.await.expect("engine answers history inspection");
        let recorded = history
            .iter()
            .find_map(|item| match item {
                HistoryItem::UserShell { text } => Some(text.clone()),
                _ => None,
            })
            .expect("the finished shell is history");
        assert!(recorded.contains(marker), "{recorded}");
        assert!(recorded.contains("exit code: 7"), "{recorded}");
        assert!(
            harness.requests.lock().expect("record requests").is_empty(),
            "an idle user shell must not call the model"
        );

        harness
            .ingress
            .submit(SessionCommand::SubmitPrompt(UserMessageSubmission::new(
                "prompt-after-shell",
                UserMessageContent::new("report the shell output", Vec::new()),
            )))
            .expect("submit prompt");
        let mut turn_starts = 0;
        loop {
            match harness.events.recv().await.expect("engine event stream") {
                SessionTransportEvent::TurnStarted => turn_starts += 1,
                SessionTransportEvent::TurnFinished { outcome } => {
                    assert_eq!(outcome, TurnOutcome::Completed);
                    break;
                }
                SessionTransportEvent::Error(error) => panic!("{}", observed_error(&error)),
                _ => {}
            }
        }
        assert_eq!(turn_starts, 1, "the prompt is the only turn");
        {
            let requests = harness.requests.lock().expect("record requests");
            assert_eq!(requests.len(), 1, "only the prompt calls the model");
            assert!(
                requests[0]["input"].to_string().contains(marker),
                "the shell output must reach the next model request"
            );
        }

        harness.ingress.shutdown().expect("shutdown engine");
        harness.engine.join().await.expect("join engine");
        harness.stub.abort();
    })
    .await
    .expect("idle user shell flow timed out");
}

#[cfg(unix)]
#[tokio::test]
async fn user_shell_during_a_held_turn_does_not_create_an_extra_request() {
    tokio::time::timeout(Duration::from_secs(45), async {
        let release = Arc::new(tokio::sync::Notify::new());
        let mut harness = harness(FirstResponse::ToolCall, Some(Arc::clone(&release))).await;
        harness
            .ingress
            .submit(SessionCommand::SubmitPrompt(UserMessageSubmission::new(
                "prompt-held",
                UserMessageContent::new("first prompt", Vec::new()),
            )))
            .expect("submit prompt");

        let barrier = Instant::now() + Duration::from_secs(10);
        while !open_tool_call_batch_recorded(&harness.transcript).expect("read transcript") {
            assert!(
                Instant::now() < barrier,
                "the held tool call never reached the transcript"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        while let Ok(event) = harness.events.try_recv() {
            match event {
                SessionTransportEvent::TurnStarted => {}
                SessionTransportEvent::Error(error) => panic!("{}", observed_error(&error)),
                _ => {}
            }
        }
        assert_eq!(
            harness.requests.lock().expect("record requests").len(),
            1,
            "the held turn made its first request"
        );

        let marker = "user-shell-active-evidence-8832";
        harness
            .ingress
            .submit(SessionCommand::RunShell {
                id: "shell-active".into(),
                command: format!("printf '{marker}\\n'"),
            })
            .expect("submit user shell");
        let result = loop {
            match harness.events.recv().await.expect("engine event stream") {
                SessionTransportEvent::UserShellFinished { id, result, .. }
                    if id == "shell-active" =>
                {
                    break result;
                }
                SessionTransportEvent::TurnStarted => {
                    panic!("a user shell must not start another turn")
                }
                SessionTransportEvent::Error(error) => panic!("{}", observed_error(&error)),
                _ => {}
            }
        };
        let shell = result.expect("the shell process reports a result");
        assert_eq!(shell.exit_code, Some(0));
        assert!(shell.stdout.text.contains(marker), "{shell:?}");

        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(
            harness.requests.lock().expect("record requests").len(),
            1,
            "shell completion must not wake the model while a turn is held"
        );

        release.notify_one();
        loop {
            match harness.events.recv().await.expect("engine event stream") {
                SessionTransportEvent::TurnFinished { outcome } => {
                    assert_eq!(outcome, TurnOutcome::Completed);
                    break;
                }
                SessionTransportEvent::TurnStarted => {
                    panic!("the user shell must not start another turn")
                }
                SessionTransportEvent::Error(error) => panic!("{}", observed_error(&error)),
                _ => {}
            }
        }

        {
            let requests = harness.requests.lock().expect("record requests");
            assert_eq!(
                requests.len(),
                2,
                "only the natural tool-result continuation calls the model"
            );
            assert!(!requests[0]["input"].to_string().contains(marker));
            assert!(
                requests[1]["input"].to_string().contains(marker),
                "the shell output must reach the continuation request"
            );
        }

        harness.ingress.shutdown().expect("shutdown engine");
        harness.engine.join().await.expect("join engine");
        harness.stub.abort();
    })
    .await
    .expect("held-turn user shell flow timed out");
}

#[cfg(unix)]
#[tokio::test]
async fn new_session_cancels_a_running_shell_and_records_it_in_the_old_session() {
    tokio::time::timeout(Duration::from_secs(25), async {
        let mut harness = harness(FirstResponse::Text, None).await;
        let old_session_id = harness
            .transcript
            .lock()
            .expect("transcript")
            .session_id()
            .to_string();
        let old_path = harness
            .transcript
            .lock()
            .expect("transcript")
            .path()
            .to_path_buf();

        harness
            .ingress
            .submit(SessionCommand::RunShell {
                id: "shell-long".into(),
                command: "printf ready; exec sleep 60".into(),
            })
            .expect("submit long shell");
        let mut output = String::new();
        loop {
            match harness.events.recv().await.expect("engine event stream") {
                SessionTransportEvent::UserShellStarted { id, session_id, .. }
                    if id == "shell-long" =>
                {
                    assert_eq!(session_id, old_session_id);
                }
                SessionTransportEvent::UserShellOutput { id, chunk, .. } if id == "shell-long" => {
                    output.push_str(&chunk);
                    if output == "ready" {
                        break;
                    }
                }
                SessionTransportEvent::Error(error) => panic!("{}", observed_error(&error)),
                _ => {}
            }
        }

        let mut attached = harness.ingress.handle().subscribe().unwrap();
        assert!(attached.view.user_shells.contains_key("shell-long"));
        assert_eq!(
            attached.view.output.shells["shell-long"]
                .chunks()
                .map(|(_, chunk)| chunk)
                .collect::<String>(),
            "ready"
        );
        harness
            .ingress
            .submit(SessionCommand::RunShell {
                id: "shell-long".into(),
                command: "echo duplicate".into(),
            })
            .expect("submit duplicate request");
        loop {
            match harness.events.recv().await.expect("engine event stream") {
                SessionTransportEvent::UserShellRejected {
                    id,
                    session_id,
                    error,
                } => {
                    assert_eq!(id, "shell-long");
                    assert_eq!(session_id, old_session_id);
                    assert!(error.contains("already exists"));
                    break;
                }
                SessionTransportEvent::UserShellStarted { .. }
                | SessionTransportEvent::UserShellFinished { .. } => {
                    panic!("rejection must not start or finish the running command")
                }
                SessionTransportEvent::Error(error) => panic!("{}", observed_error(&error)),
                _ => {}
            }
        }

        harness
            .ingress
            .submit(SessionCommand::NewSession)
            .expect("start new session");
        let new_session_id = loop {
            match harness.events.recv().await.expect("engine event stream") {
                SessionTransportEvent::UserShellFinished {
                    id,
                    session_id,
                    result,
                } if id == "shell-long" => {
                    assert_eq!(session_id, old_session_id);
                    let shell = result.expect("the cancelled shell reports a result");
                    assert!(
                        shell.cancelled,
                        "switching sessions must cancel the running shell: {shell:?}"
                    );
                }
                SessionTransportEvent::SessionStarted { session_id, .. } => break session_id,
                SessionTransportEvent::Error(error) => panic!("{}", observed_error(&error)),
                _ => {}
            }
        };
        let mut saw_completion = false;
        while let Some(event) = attached.events.recv().await {
            match event {
                SessionTransportEvent::UserShellFinished { id, .. } if id == "shell-long" => {
                    saw_completion = true;
                }
                SessionTransportEvent::UserShellOutput { .. }
                | SessionTransportEvent::SessionStarted { .. } => {
                    panic!("unexpected event on the old subscription: {event:?}")
                }
                _ => {}
            }
        }
        assert!(saw_completion);
        let next = harness.ingress.handle().subscribe().unwrap();
        assert!(next.view.user_shells.is_empty());
        assert!(next.view.output.shells.is_empty());
        assert_ne!(new_session_id, old_session_id);
        assert!(
            harness.requests.lock().expect("record requests").is_empty(),
            "session lifecycle must not call the model"
        );

        let old_records = read_records(&old_path).expect("read old transcript");
        let finished = old_records
            .iter()
            .find_map(|record| match &record.event {
                TranscriptEvent::UserShellFinished { id, result, .. } if id == "shell-long" => {
                    Some(result.clone())
                }
                _ => None,
            })
            .expect("the old session records the shell completion")
            .expect("the cancelled shell is recorded as a result");
        assert!(finished.cancelled);
        assert_eq!(finished.stdout.text, "ready");
        assert!(finished.stderr.text.is_empty());

        let new_path = harness
            .transcript
            .lock()
            .expect("transcript")
            .path()
            .to_path_buf();
        assert_ne!(new_path, old_path);
        let new_records = read_records(&new_path).expect("read new transcript");
        assert!(
            !new_records
                .iter()
                .any(|record| matches!(record.event, TranscriptEvent::UserShellFinished { .. })),
            "the cancelled shell must not leak into the new session"
        );

        harness.ingress.shutdown().expect("shutdown engine");
        harness.engine.join().await.expect("join engine");
        harness.stub.abort();
    })
    .await
    .expect("new-session shell cancellation timed out");
}

#[cfg(unix)]
#[tokio::test]
async fn failed_turn_keeps_user_shell_output_for_the_next_prompt() {
    check_user_shell_after_failure(None).await;
}

#[cfg(unix)]
#[tokio::test]
async fn stream_recovery_reads_shell_output_committed_during_the_request() {
    let partial = json!({"type":"response.output_text.delta","delta":"partial reply"});
    check_user_shell_after_failure(Some(format!("data: {partial}\n\n"))).await;
}

#[cfg(unix)]
async fn check_user_shell_after_failure(body: Option<String>) {
    tokio::time::timeout(Duration::from_secs(30), async {
        let arrived = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let recover = body.is_some();
        let mut harness = harness(
            FirstResponse::Held {
                body,
                arrived: Arc::clone(&arrived),
                release: Arc::clone(&release),
            },
            None,
        )
        .await;

        harness
            .ingress
            .submit(SessionCommand::SubmitPrompt(UserMessageSubmission::new(
                "failed-prompt",
                UserMessageContent::new("first prompt", Vec::new()),
            )))
            .expect("submit first prompt");
        arrived.notified().await;
        assert_eq!(
            harness.requests.lock().expect("record requests").len(),
            1,
            "the first prompt is in flight"
        );

        let mut turn_starts = 0;
        while let Ok(event) = harness.events.try_recv() {
            match event {
                SessionTransportEvent::TurnStarted => turn_starts += 1,
                SessionTransportEvent::Error(error) => {
                    panic!(
                        "unexpected error before releasing the request: {}",
                        observed_error(&error)
                    )
                }
                _ => {}
            }
        }
        assert_eq!(turn_starts, 1, "the first prompt starts one turn");

        let marker = "user-shell-after-failed-request-5517";
        harness
            .ingress
            .submit(SessionCommand::RunShell {
                id: "shell-during-held-request".into(),
                command: format!("printf '{marker}\\n'"),
            })
            .expect("submit user shell");
        loop {
            match harness.events.recv().await.expect("engine event stream") {
                SessionTransportEvent::UserShellFinished { id, result, .. }
                    if id == "shell-during-held-request" =>
                {
                    let shell = result.expect("the shell process reports a result");
                    assert_eq!(shell.exit_code, Some(0));
                    assert!(shell.stdout.text.contains(marker), "{shell:?}");
                    break;
                }
                SessionTransportEvent::TurnStarted => turn_starts += 1,
                SessionTransportEvent::Error(error) => panic!("{}", observed_error(&error)),
                _ => {}
            }
        }
        assert_eq!(turn_starts, 1, "the user shell must not start another turn");
        assert_eq!(
            harness.requests.lock().expect("record requests").len(),
            1,
            "the held request stays the only model call"
        );

        release.notify_one();
        if recover {
            loop {
                match harness.events.recv().await.unwrap() {
                    SessionTransportEvent::TurnFinished { outcome } => {
                        assert_eq!(outcome, TurnOutcome::Completed);
                        break;
                    }
                    SessionTransportEvent::TurnStarted => panic!("recovery started another turn"),
                    SessionTransportEvent::Error(error) => panic!("{}", observed_error(&error)),
                    _ => {}
                }
            }
            {
                let requests = harness.requests.lock().unwrap();
                assert_eq!(requests.len(), 2);
                let recovered = requests[1]["input"].to_string();
                assert!(recovered.contains(marker));
                assert!(recovered.contains("partial reply"));
            }
            harness.ingress.shutdown().unwrap();
            harness.engine.join().await.unwrap();
            harness.stub.abort();
            return;
        }
        let mut failure_reported = false;
        loop {
            match harness.events.recv().await.expect("engine event stream") {
                SessionTransportEvent::TurnFinished { outcome } => {
                    assert_eq!(outcome, TurnOutcome::Failed);
                    break;
                }
                SessionTransportEvent::TurnStarted => turn_starts += 1,
                SessionTransportEvent::Error(_) => failure_reported = true,
                _ => {}
            }
        }
        assert!(failure_reported, "the model failure is reported");
        assert_eq!(
            turn_starts, 1,
            "the failed turn must not restart automatically"
        );
        assert_eq!(
            harness.requests.lock().expect("record requests").len(),
            1,
            "a non-retryable 400 must not be retried"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(
            harness.requests.lock().expect("record requests").len(),
            1,
            "a failed turn must not trigger an automatic request"
        );

        harness
            .ingress
            .submit(SessionCommand::SubmitPrompt(UserMessageSubmission::new(
                "recovery-prompt",
                UserMessageContent::new("report the shell output", Vec::new()),
            )))
            .expect("submit recovery prompt");
        loop {
            match harness.events.recv().await.expect("engine event stream") {
                SessionTransportEvent::TurnFinished { outcome } => {
                    assert_eq!(outcome, TurnOutcome::Completed);
                    break;
                }
                SessionTransportEvent::TurnStarted => turn_starts += 1,
                SessionTransportEvent::Error(error) => panic!("{}", observed_error(&error)),
                _ => {}
            }
        }
        assert_eq!(turn_starts, 2, "the recovery prompt is the only new turn");
        {
            let requests = harness.requests.lock().expect("record requests");
            assert_eq!(
                requests.len(),
                2,
                "the recovery prompt makes the only new request"
            );
            assert!(!requests[0]["input"].to_string().contains(marker));
            assert!(
                requests[1]["input"].to_string().contains(marker),
                "the recovery request must include the shell output recorded during the failed turn"
            );
        }

        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(
            harness.requests.lock().expect("record requests").len(),
            2,
            "the completed recovery turn must not add a request"
        );

        harness.ingress.shutdown().expect("shutdown engine");
        harness.engine.join().await.expect("join engine");
        harness.stub.abort();
    })
    .await
    .expect("failed-turn shell recovery flow timed out");
}
