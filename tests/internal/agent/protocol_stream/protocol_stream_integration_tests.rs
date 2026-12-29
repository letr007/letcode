use super::*;
use crate::agent::turn_context::{ActiveEpochPreparation, ActiveEpochTransition};
use crate::configuration::ModelRoute;
use crate::model::{ContentPart, MessageRole, ModelRequestInput, ProtocolRegistry, RuntimeConfig};
use crate::session::permission::PermissionApproval;
use crate::session::permission::PermissionMode;
use serde_json::Value;
use std::collections::VecDeque;
use std::sync::Mutex;

fn recovery_route() -> std::sync::Arc<crate::model::ResolvedModelRoute> {
    let catalog = RuntimeConfig::from_toml(
        r#"active_provider = "test"
[providers.test]
protocol = "responses"
default_model = "model"
[providers.test.auth]
type = "none"
[providers.test.endpoints]
base_url = "https://test.example.invalid/v1"
[providers.test.models.model]
[providers.test.models.model.capabilities]
tools = true
parallel_tool_calls = true
"#,
    )
    .unwrap()
    .resolve(&ProtocolRegistry::builtins())
    .unwrap();
    std::sync::Arc::new(catalog.route("test", "model").unwrap().clone())
}

fn plain_tool_arguments() -> serde_json::Value {
    serde_json::json!({
        "items": [{"id": "one", "content": "one", "status": "completed"}]
    })
}

fn completed_tool(id: &str, name: &str, arguments: serde_json::Value) -> ModelToolCall {
    ModelToolCall {
        id: id.into(),
        name: name.into(),
        arguments: ModelToolArguments::Complete(arguments),
    }
}

fn resolved_driver<'a, F, E, A, Dfut, Efut, Afut>(
    agent: &'a mut Agent,
    route: std::sync::Arc<crate::model::ResolvedModelRoute>,
    on_delta: &'a mut F,
    on_event: &'a mut E,
    approve: &'a mut A,
) -> ResolvedTurnDriver<'a, F, E, A>
where
    F: FnMut(&str) -> Dfut,
    E: FnMut(AgentEvent) -> Efut,
    A: FnMut(PermissionRequest) -> Afut,
    Dfut: Future<Output = Result<()>>,
    Efut: Future<Output = Result<()>>,
    Afut: Future<Output = Result<PermissionApproval>>,
{
    ResolvedTurnDriver::new(agent, route, on_delta, on_event, approve).unwrap()
}

#[tokio::test(start_paused = true)]
async fn output_duration_measures_full_attempt_through_hidden_reasoning_and_short_tail() {
    use std::time::Duration;
    let route = recovery_route();
    let mut agent = Agent::new("model", 4, 4);
    agent.set_primary_route(crate::configuration::ModelRoute::new("test", "model"));
    agent.set_resolved_model_route(Some(route.clone()));
    agent.runtime_snapshot.current_turn_id = Some(1);
    agent.turn.turn_id = 1;
    agent
        .append_history_item(HistoryItem::user("hello"))
        .unwrap();
    let mut durations = Vec::new();
    let mut on_delta = |_text: &str| std::future::ready(Ok::<(), anyhow::Error>(()));
    let mut on_event = |event: AgentEvent| {
        if let AgentEvent::TokenUsageUpdated {
            output_duration_ms, ..
        } = event
        {
            durations.push(output_duration_ms);
        }
        std::future::ready(Ok::<(), anyhow::Error>(()))
    };
    let mut approve = |_request: PermissionRequest| {
        std::future::ready(Ok::<_, anyhow::Error>(PermissionApproval::AllowOnce))
    };
    let mut driver = resolved_driver(
        &mut agent,
        route.clone(),
        &mut on_delta,
        &mut on_event,
        &mut approve,
    );
    driver
        .prepare_iteration(
            &ModelTurnContext::new(&route, None, None),
            &mut AgentTurnContext::default(),
            0,
        )
        .await
        .unwrap();
    driver.attempt_started(0, 1).await.unwrap();

    tokio::time::advance(Duration::from_secs(8)).await;
    driver
        .observe_event(&ModelEvent::TextDelta {
            text: "answer".into(),
        })
        .await
        .unwrap();
    tokio::time::advance(Duration::from_millis(600)).await;
    driver
        .observe_event(&ModelEvent::Usage(crate::model::ModelTokenUsage {
            input_tokens: Some(100),
            output_tokens: Some(1_200),
            total_tokens: Some(1_300),
            reasoning_tokens: None,
            cached_input_tokens: None,
        }))
        .await
        .unwrap();
    driver
        .observe_event(&ModelEvent::Terminal {
            status: TerminalStatus::Completed,
        })
        .await
        .unwrap();

    driver
        .attempt_finished(
            0,
            1,
            &AttemptOutcome::Completed {
                terminal: TerminalStatus::Completed,
                side_effects: Default::default(),
            },
        )
        .await
        .unwrap();
    tokio::time::advance(Duration::from_secs(5)).await;
    driver
        .persist_assistant(&ModelMessage::text(MessageRole::Assistant, "answer"))
        .await
        .unwrap();
    drop(driver);

    assert_eq!(durations, vec![Some(8_600)]);
}

#[tokio::test(start_paused = true)]
async fn retry_attempt_measures_only_the_succeeding_attempt_duration() {
    use std::time::Duration;
    let route = recovery_route();
    let mut agent = Agent::new("model", 4, 4);
    agent.set_primary_route(crate::configuration::ModelRoute::new("test", "model"));
    agent.set_resolved_model_route(Some(route.clone()));
    agent.runtime_snapshot.current_turn_id = Some(1);
    agent.turn.turn_id = 1;
    agent
        .append_history_item(HistoryItem::user("hello"))
        .unwrap();
    let mut durations = Vec::new();
    let mut usage = Vec::new();
    let mut on_delta = |_text: &str| std::future::ready(Ok::<(), anyhow::Error>(()));
    let mut on_event = |event: AgentEvent| {
        if let AgentEvent::LlmRequestTelemetry(telemetry) = &event
            && let Some(tokens) = telemetry.usage
        {
            usage.push((
                telemetry.attempt,
                tokens.total_tokens,
                tokens.cached_input_tokens,
                telemetry.cache_write_tokens,
                telemetry.duration_ms,
            ));
        }
        if let AgentEvent::TokenUsageUpdated {
            output_duration_ms, ..
        } = event
        {
            durations.push(output_duration_ms);
        }
        std::future::ready(Ok::<(), anyhow::Error>(()))
    };
    let mut approve = |_request: PermissionRequest| {
        std::future::ready(Ok::<_, anyhow::Error>(PermissionApproval::AllowOnce))
    };
    let mut driver = resolved_driver(
        &mut agent,
        route.clone(),
        &mut on_delta,
        &mut on_event,
        &mut approve,
    );
    driver
        .prepare_iteration(
            &ModelTurnContext::new(&route, None, None),
            &mut AgentTurnContext::default(),
            0,
        )
        .await
        .unwrap();
    driver.attempt_started(0, 1).await.unwrap();
    tokio::time::advance(Duration::from_secs(30)).await;
    driver
        .observe_event(&ModelEvent::Usage(crate::model::ModelTokenUsage {
            input_tokens: Some(12),
            output_tokens: Some(2),
            total_tokens: Some(14),
            reasoning_tokens: None,
            cached_input_tokens: None,
        }))
        .await
        .unwrap();
    driver
        .observe_event(&ModelEvent::Cache {
            hit: false,
            read_tokens: 0,
            write_tokens: 5,
        })
        .await
        .unwrap();
    driver
        .attempt_finished(
            0,
            1,
            &AttemptOutcome::Failed {
                failure: ModelFailure::new(
                    crate::model::FailurePhase::Transport,
                    crate::model::FailureKind::Http,
                ),
                side_effects: Default::default(),
            },
        )
        .await
        .unwrap();

    driver.attempt_started(0, 2).await.unwrap();
    tokio::time::advance(Duration::from_secs(2)).await;
    driver
        .observe_event(&ModelEvent::TextDelta {
            text: "recovered".into(),
        })
        .await
        .unwrap();
    driver
        .observe_event(&ModelEvent::Usage(crate::model::ModelTokenUsage {
            input_tokens: Some(100),
            output_tokens: Some(200),
            total_tokens: Some(300),
            reasoning_tokens: None,
            cached_input_tokens: Some(0),
        }))
        .await
        .unwrap();
    driver
        .observe_event(&ModelEvent::Terminal {
            status: TerminalStatus::Completed,
        })
        .await
        .unwrap();

    driver
        .attempt_finished(
            0,
            2,
            &AttemptOutcome::Completed {
                terminal: TerminalStatus::Completed,
                side_effects: Default::default(),
            },
        )
        .await
        .unwrap();
    driver
        .persist_assistant(&ModelMessage::text(MessageRole::Assistant, "recovered"))
        .await
        .unwrap();
    drop(driver);

    assert_eq!(durations, vec![Some(2_000)]);
    assert_eq!(
        usage,
        [
            (1, Some(14), None, Some(5), Some(30_000)),
            (2, Some(300), Some(0), None, Some(2_000))
        ]
    );
}

#[tokio::test]
async fn anthropic_thinking_round_trips_through_history_and_projection() {
    use crate::agent::request_builder::{
        ModelRequestMetadata, TestRequestBuilderInput, build_test_request,
    };
    use serde_json::{Value, json};

    for mut blocks in [
        vec![json!({"type": "thinking", "thinking": "", "signature": "signed"})],
        vec![
            json!({"type": "thinking", "thinking": "plan", "signature": "signed"}),
            json!({"type": "redacted_thinking", "data": "encrypted"}),
        ],
    ] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let catalog = RuntimeConfig::from_toml(&format!(
            r#"active_provider = "test"
[providers.test]
protocol = "anthropic"
default_model = "model"
[providers.test.auth]
type = "none"
[providers.test.endpoints]
base_url = "http://{address}/v1"
[providers.test.models.model.capabilities]
tools = true
reasoning = true
[providers.test.models.model.protocol_settings]
anthropic_thinking = {{ mode = "adaptive" }}
"#,
        ))
        .unwrap()
        .resolve(&ProtocolRegistry::builtins())
        .unwrap();
        let route = std::sync::Arc::new(catalog.route("test", "model").unwrap().clone());
        blocks.push(json!({
            "type": "tool_use", "id": "call-1", "name": "fs__read", "input": {}
        }));
        let mut events = vec![json!({"type": "message_start", "message": {}})];
        for (index, block) in blocks.iter().enumerate() {
            events.push(json!({
                "type": "content_block_start", "index": index, "content_block": block
            }));
            events.push(json!({"type": "content_block_stop", "index": index}));
        }
        events.extend([
            json!({"type": "message_delta", "delta": {"stop_reason": "tool_use"}}),
            json!({"type": "message_stop"}),
        ]);
        let stream = events
            .iter()
            .map(|event| format!("data: {event}\n\n"))
            .collect::<String>();
        let server = tokio::spawn(async move {
            let app = axum::Router::new().route(
                "/v1/messages",
                axum::routing::post(move || {
                    let stream = stream.clone();
                    async move {
                        (
                            [(axum::http::header::CONTENT_TYPE, "text/event-stream")],
                            stream,
                        )
                    }
                }),
            );
            axum::serve(listener, app).await.unwrap();
        });
        let mut input = ModelRequestInput::new(
            "model",
            vec![ModelMessage::text(MessageRole::User, "hello")],
        );
        input.message_origins = vec!["user".into()];
        input.generation.max_output_tokens = Some(1024);
        let attempt = ModelRuntime::default()
            .execute_attempt(&route, &input)
            .await
            .unwrap();
        server.abort();
        let mut agent = Agent::new("model", 4, 4);
        agent.set_model_catalog(std::collections::HashMap::from([(
            "model".into(),
            crate::agent::request_builder::ModelRequestMetadata {
                max_output_tokens: Some(1024),
                supports_tools: true,
                ..Default::default()
            },
        )]));
        agent.runtime_snapshot.current_turn_id = Some(1);
        agent.turn.turn_id = 1;
        agent
            .append_history_item(HistoryItem::user("hello"))
            .unwrap();
        let mut on_delta = |_text: &str| async { Ok::<(), anyhow::Error>(()) };
        let mut on_event = |_event: AgentEvent| async { Ok::<(), anyhow::Error>(()) };
        let mut approve = |_request: PermissionRequest| async {
            Ok::<PermissionApproval, anyhow::Error>(PermissionApproval::AllowOnce)
        };
        let mut driver = resolved_driver(
            &mut agent,
            route.clone(),
            &mut on_delta,
            &mut on_event,
            &mut approve,
        );
        driver
            .record_assistant_turn(&attempt.snapshot.assistant, None)
            .await
            .unwrap();
        driver
            .agent
            .append_history_item(HistoryItem::ToolOutput {
                call_id: "call-1".into(),
                output_json: "ok".into(),
                attachments: Vec::new(),
            })
            .unwrap();
        let model = ModelRequestMetadata {
            supports_tools: true,
            supports_reasoning: true,
            max_output_tokens: Some(4096),
            ..Default::default()
        };
        let build = build_test_request(TestRequestBuilderInput {
            model_id: "model",
            model: model.clone(),
            prelude: &[],
            history: &driver.agent.history_for_test(),
            tools: &[],
            protected_start_index: 0,
        })
        .unwrap();
        let input =
            model_request_from_prompt_plan(&route, &model, &build.prompt_plan, &[]).unwrap();
        let request = route.binding.prepare_request(&input).unwrap();
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        assert_eq!(body["messages"][1]["content"], json!(blocks));
    }
}

async fn stream_read_with_failing_start_log(parallel_tool_calls: bool) -> Result<()> {
    let mut agent = Agent::new("model", 4, 4);
    agent.set_model_catalog(std::collections::HashMap::from([(
        "model".into(),
        ModelRequestMetadata {
            supports_tools: true,
            parallel_tool_calls,
            ..Default::default()
        },
    )]));
    let mut route = recovery_route();
    std::sync::Arc::make_mut(&mut route)
        .async_tools
        .insert("fs__read".into());
    let mut on_delta = |_text: &str| std::future::ready(Ok(()));
    let mut on_event = |event: AgentEvent| {
        std::future::ready(if matches!(event, AgentEvent::ToolCallStarted { .. }) {
            Err(anyhow::Error::new(std::io::Error::other(
                "journal write failed",
            )))
        } else {
            Ok(())
        })
    };
    let mut approve =
        |_request: PermissionRequest| std::future::ready(Ok(PermissionApproval::AllowOnce));
    let mut driver = resolved_driver(
        &mut agent,
        route,
        &mut on_delta,
        &mut on_event,
        &mut approve,
    );
    driver
        .observe_event(&ModelEvent::ToolStarted {
            id: "read".into(),
            name: "fs__read".into(),
        })
        .await
        .unwrap();
    driver
        .observe_event(&ModelEvent::ToolDone {
            id: "read".into(),
            name: "fs__read".into(),
            arguments: serde_json::json!({"path": "Cargo.toml", "offset": 1, "limit": 10}),
        })
        .await
}

#[tokio::test]
async fn a_serial_route_defers_the_read_until_the_response_ends() {
    stream_read_with_failing_start_log(false).await.unwrap();
}

#[tokio::test]
async fn early_tool_start_propagates_the_journal_error() {
    let error = stream_read_with_failing_start_log(true).await.unwrap_err();
    assert_eq!(
        error.downcast::<std::io::Error>().unwrap().to_string(),
        "journal write failed"
    );
}

fn response_call(id: &str, name: &str, args: Value) -> String {
    use serde_json::json;
    let item = format!("item-{id}");
    let args = args.to_string();
    [
        json!({"type":"response.output_item.added","item":{"type":"function_call","id":item,"call_id":id,"name":name}}),
        json!({"type":"response.function_call_arguments.done","item_id":item,"arguments":args}),
        json!({"type":"response.output_item.done","item":{"type":"function_call","id":item,"call_id":id,"name":name,"arguments":args}}),
    ]
    .iter()
    .map(|event| format!("data: {event}\n\n"))
    .collect()
}

async fn scripted_responses(
    workspace: &std::path::Path,
    responses: impl IntoIterator<Item = (axum::http::StatusCode, String)>,
) -> (Agent, tokio::task::JoinHandle<()>, Arc<Mutex<Vec<Value>>>) {
    use axum::http::header;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut route = (*recovery_route()).clone();
    route.endpoint = format!("http://{}/v1/responses", listener.local_addr().unwrap());
    route.async_tools.insert("fs__read".into());
    route.retry = Some(crate::model::RuntimeRetryConfig {
        max_attempts: 2,
        max_recovery_attempts: 1,
        ..Default::default()
    });
    route.binding = ProtocolRegistry::builtins()
        .lookup_str("responses")
        .unwrap()
        .bind(route.bind_input().unwrap())
        .unwrap();

    let responses = Arc::new(Mutex::new(responses.into_iter().collect::<VecDeque<_>>()));
    let requests = Arc::new(Mutex::new(Vec::new()));
    let received = Arc::clone(&requests);
    let app = axum::Router::new().route(
        "/v1/responses",
        axum::routing::post(move |axum::Json(body): axum::Json<Value>| {
            received.lock().unwrap().push(body);
            let (status, response) = responses.lock().unwrap().pop_front().unwrap();
            async move {
                (
                    status,
                    [
                        (header::CONTENT_TYPE, "text/event-stream"),
                        (header::RETRY_AFTER, "0"),
                    ],
                    response,
                )
            }
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let mut agent = Agent::for_workspace(
        "model",
        3,
        3,
        Arc::new(crate::workspace::Workspace::open(workspace).unwrap()),
    );
    agent.set_permission_mode(PermissionMode::Default);
    agent.set_model_route_authority(ModelRoute::new("test", "model"), Arc::new(route));
    (agent, server, requests)
}

#[tokio::test]
async fn output_limit_keeps_the_early_result_and_cancels_the_unstarted_call() {
    use serde_json::json;
    let workspace = tempfile::tempdir().unwrap();
    std::fs::write(workspace.path().join("input.txt"), "sample").unwrap();
    let read = response_call(
        "read",
        "fs__read",
        json!({"path":"input.txt","offset":1,"limit":1}),
    );
    let write = response_call(
        "write",
        "fs__write",
        json!({"path":"output.txt","content":"proposed"}),
    );
    let limit = json!({"type":"response.incomplete","response":{
        "status":"incomplete", "incomplete_details":{"reason":"max_output_tokens"}
    }});
    let body = format!(
        "data: {{\"type\":\"response.output_text.delta\",\"delta\":\"checking\"}}\n\n{read}{write}data: {limit}\n\n"
    );
    let (mut agent, server, _) =
        scripted_responses(workspace.path(), [(axum::http::StatusCode::OK, body)]).await;
    agent.begin_turn(|_| Ok(())).unwrap();
    let mut cancelled = Vec::new();
    let reply = crate::session::scheduler::run_turn(
        &mut agent,
        "read the file".into(),
        &Mutex::default(),
        None,
        |_| std::future::ready(Ok(())),
        |event| {
            if let AgentEvent::ToolCallCancelled { call_id, .. } = event {
                cancelled.push(call_id);
            }
            std::future::ready(Ok(()))
        },
        |_| async { panic!("unexpected approval request") },
        |_, _| Ok(()),
    )
    .await
    .unwrap();
    server.abort();
    assert_eq!(reply, "checking");
    assert_eq!(cancelled, ["write"]);
    assert!(matches!(agent.history_for_test().as_slice(), [
        HistoryItem::UserMessage { .. },
        HistoryItem::AssistantTurn { parts },
        HistoryItem::ToolOutput { call_id, .. },
    ] if call_id == "read" && crate::projection::protocol_frames::assistant_parts_calls(parts)
        .map(|call| call.call_id.as_str()).eq(["read"])));
}

#[tokio::test]
async fn each_iteration_records_its_early_read_once_when_the_call_id_is_reused() {
    use axum::http::StatusCode;
    use serde_json::json;

    let read = |offset| {
        response_call(
            "read",
            "fs__read",
            json!({"path": "input.txt", "offset": offset, "limit": 1}),
        )
    };
    let write = response_call(
        "write",
        "fs__write",
        json!({"path": "output.txt", "content": "proposed"}),
    );
    let completed =
        "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\"}}\n\n";
    let responses = [
        (StatusCode::SERVICE_UNAVAILABLE, String::new()),
        (StatusCode::OK, read(1) + &write + completed),
        (StatusCode::OK, read(2)),
        (
            StatusCode::OK,
            format!(
                "data: {{\"type\":\"response.output_text.delta\",\"delta\":\"done\"}}\n\n{completed}"
            ),
        ),
    ];
    let workspace = tempfile::tempdir().unwrap();
    std::fs::write(workspace.path().join("input.txt"), "first\nsecond\n").unwrap();
    let (mut agent, server, requests) = scripted_responses(workspace.path(), responses).await;
    agent.begin_turn(|_| Ok(())).unwrap();
    let mut offsets = Vec::new();
    let mut attempts = Vec::new();
    let mut batches = 0;
    let mut approvals = Vec::new();
    let updates = Mutex::default();
    let turn = crate::session::scheduler::run_turn(
        &mut agent,
        "read two lines".into(),
        &updates,
        None,
        |_| std::future::ready(Ok(())),
        |event| {
            match event {
                AgentEvent::LlmRequestTelemetry(event)
                    if event.phase == LlmRequestTelemetryPhase::Prepared =>
                {
                    attempts.push((event.iteration, event.attempt));
                }
                AgentEvent::AssistantToolCallBatch { .. } => batches += 1,
                AgentEvent::ToolCallStarted { call_id, args, .. } => {
                    assert_eq!(call_id, "read");
                    offsets.push((batches, args["offset"].as_u64().unwrap()));
                }
                _ => {}
            }
            std::future::ready(Ok(()))
        },
        |request| {
            approvals.push(request.tool);
            std::future::ready(Ok(PermissionApproval::Deny))
        },
        |_, _| Ok(()),
    );
    let reply = tokio::time::timeout(std::time::Duration::from_secs(10), turn).await;
    server.abort();

    assert_eq!(reply.unwrap().unwrap(), "done");
    assert_eq!(attempts, [(0, 1), (0, 2), (1, 1), (2, 1)]);
    assert_eq!(offsets, [(0, 1), (1, 2)]);
    assert_eq!(approvals, ["fs__write"]);
    assert!(!workspace.path().join("output.txt").exists());

    let requests = requests.lock().unwrap();
    assert_eq!(requests.len(), 4);
    assert_eq!(requests[0], requests[1]);
    let outputs = requests[2]["input"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["type"] == "function_call_output")
        .map(|item| {
            (
                item["call_id"].as_str().unwrap(),
                serde_json::from_str::<Value>(item["output"].as_str().unwrap()).unwrap(),
            )
        })
        .collect::<Vec<_>>();
    let [("read", read), ("write", write)] = outputs.as_slice() else {
        panic!("unexpected batch: {outputs:?}");
    };
    assert_eq!(read["data"]["content"], "first\n");
    assert_eq!(write["ok"], false);
    assert_eq!(write["error"]["message"], "user denied permission");
    assert!(matches!(agent.history_for_test().as_slice(), [
        HistoryItem::UserMessage { .. },
        HistoryItem::AssistantTurn { .. },
        HistoryItem::ToolOutput { call_id: first, .. },
        HistoryItem::ToolOutput { call_id: denied, .. },
        HistoryItem::AssistantTurn { .. },
        HistoryItem::ToolOutput { call_id: second, .. },
        HistoryItem::InternalContinuation { .. },
        HistoryItem::AssistantTurn { .. },
    ] if first == "read" && denied == "write" && second == "read"));
}

#[tokio::test]
async fn a_cancelled_delegate_preserves_finished_calls_and_cancels_only_remaining_work() {
    use crate::agent::{SubagentDelegate, SubagentInvocation};
    use crate::tool::ToolResult;
    use serde_json::json;

    struct CancelledDelegate;
    impl SubagentDelegate for CancelledDelegate {
        fn run_named(
            &self,
            _: &Agent,
            _: &str,
            _: SubagentInvocation,
        ) -> std::pin::Pin<Box<dyn Future<Output = Result<ToolResult>> + Send>> {
            Box::pin(async {
                Ok(ToolResult::err_with_data(
                    "agent__explore",
                    "explorer cancelled",
                    json!({"run_id":"run","child_session_id":"child","agent_name":"explorer","status":"cancelled","summary":"cancelled"}),
                ))
            })
        }
    }

    let workspace = tempfile::tempdir().unwrap();
    let list = |id| response_call(id, "fs__list", json!({"path":".","offset":0,"limit":1}));
    let delegate = response_call("delegate", "agent__explore", json!({"task":"inspect"}));
    let body = list("first")
        + &delegate
        + &list("last")
        + "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\"}}\n\n";
    let (mut agent, server, _) =
        scripted_responses(workspace.path(), [(axum::http::StatusCode::OK, body)]).await;
    agent.set_subagent_delegate(Arc::new(CancelledDelegate));
    agent.begin_turn(|_| Ok(())).unwrap();
    let mut results = Vec::new();
    let turn = crate::session::scheduler::run_turn(
        &mut agent,
        "inspect".into(),
        &Mutex::default(),
        None,
        |_| std::future::ready(Ok(())),
        |event| {
            match event {
                AgentEvent::ToolCallFinished { call_id, ok, .. } => {
                    results.push((call_id, Some(ok)))
                }
                AgentEvent::ToolCallCancelled { call_id, .. } => results.push((call_id, None)),
                _ => {}
            }
            std::future::ready(Ok(()))
        },
        |_| std::future::ready(Ok(PermissionApproval::AllowOnce)),
        |_, _| Ok(()),
    )
    .await;
    server.abort();
    assert!(turn.is_err());
    assert_eq!(
        results,
        [
            ("first".into(), Some(true)),
            ("delegate".into(), Some(false)),
            ("last".into(), None),
        ]
    );
}

#[tokio::test]
async fn parallel_tool_finish_durations_match_execution_summaries() {
    let mut agent = Agent::new("model", 4, 4);
    agent.set_model_route_authority(ModelRoute::new("test", "model"), recovery_route());
    agent.begin_turn(|_| Ok(())).unwrap();
    let calls = ["first", "second"].map(|id| HistoryToolCall {
        call_id: id.into(),
        name: "fs__list".into(),
        arguments_json: r#"{"path":".","offset":0,"limit":1}"#.into(),
    });
    agent.append_assistant_tool_calls("", &calls).unwrap();
    let mut finished = Vec::new();
    let mut summaries = Vec::new();
    agent
        .execute_tool_calls_and_record(
            &mut Vec::new(),
            None,
            &calls,
            &mut |event| {
                match event {
                    AgentEvent::ToolCallFinished {
                        call_id,
                        duration_ms,
                        ..
                    } => {
                        finished.push((call_id, duration_ms));
                    }
                    AgentEvent::ToolExecutionSummary(summary) => {
                        summaries.push((summary.call_id, summary.duration_ms));
                    }
                    _ => {}
                }
                std::future::ready(Ok(()))
            },
            &mut |_| std::future::ready(Ok(PermissionApproval::AllowOnce)),
        )
        .await
        .unwrap();
    assert!(matches!(finished.as_slice(), [(_, Some(_)), (_, Some(_))]));
    assert_eq!(finished, summaries);
}

#[tokio::test]
async fn interrupt_preserves_an_exclusive_tool_result_awaiting_commit() {
    let mut agent = Agent::new("model", 4, 4);
    let route = recovery_route();
    agent.set_model_route_authority(ModelRoute::new("test", "model"), route.clone());
    agent.begin_turn(|_| Ok(())).unwrap();
    let mut delta = |_: &str| std::future::ready(Ok(()));
    let mut approve = |_: PermissionRequest| std::future::ready(Ok(PermissionApproval::AllowOnce));
    let (ready, received) = tokio::sync::oneshot::channel();
    let mut ready = Some(ready);
    let events = Mutex::new(Vec::new());
    let mut report = |event: AgentEvent| {
        let barrier = matches!(event, AgentEvent::ToolCallFinished { .. })
            .then(|| ready.take())
            .flatten();
        let events = &events;
        async move {
            if let Some(barrier) = barrier {
                barrier.send(()).unwrap();
                tokio::task::yield_now().await;
            }
            events.lock().unwrap().push(event);
            Ok(())
        }
    };
    let mut driver = resolved_driver(&mut agent, route, &mut delta, &mut report, &mut approve);
    let partial = ModelAttemptSnapshot {
        assistant: ModelMessage {
            role: MessageRole::Assistant,
            content: vec![ContentPart::ToolCall {
                id: "todo".into(),
                name: "workflow__todos".into(),
                arguments: plain_tool_arguments(),
            }],
        },
        tools: vec![completed_tool(
            "todo",
            "workflow__todos",
            plain_tool_arguments(),
        )],
        ..ModelAttemptSnapshot::default()
    };
    driver.persist_assistant(&partial.assistant).await.unwrap();
    tokio::select! {
        biased;
        result = driver.execute_tools(&partial.tools) => panic!("unexpected batch end: {result:?}"),
        result = received => result.unwrap(),
    }
    driver.interrupt_iteration(&partial).await.unwrap();
    let events = events.lock().unwrap();
    let lifecycle = events
        .iter()
        .filter_map(|event| match event {
            AgentEvent::ToolCallStarted { .. } => Some("started"),
            AgentEvent::TodoSnapshotUpdated { .. } => Some("updated"),
            AgentEvent::ToolCallFinished {
                call_id, ok: true, ..
            } if call_id == "todo" => Some("finished"),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(lifecycle, ["started", "updated", "finished"]);
}

#[tokio::test]
async fn ordinary_recovery_completed_call_is_cancelled_before_continuation() {
    let mut agent = Agent::new("model", 4, 4);
    agent.runtime_snapshot.current_turn_id = Some(1);
    agent.turn.turn_id = 1;
    let route = recovery_route();
    agent.set_model_route_authority(
        crate::configuration::ModelRoute::new("test", "model"),
        route.clone(),
    );
    let mut turn = AgentTurnContext::begin(&mut agent, "start".into()).unwrap();
    let preview = turn.preview(&agent, ApiProtocol::Responses, &[]).unwrap();
    turn.commit_active_epoch(preview);
    let mut on_delta = |_text: &str| async { Ok::<(), anyhow::Error>(()) };
    let mut on_event = |_event: AgentEvent| async { Ok::<(), anyhow::Error>(()) };
    let mut approve = |_request: PermissionRequest| async {
        Ok::<PermissionApproval, anyhow::Error>(PermissionApproval::AllowOnce)
    };
    let mut driver = resolved_driver(
        &mut agent,
        route,
        &mut on_delta,
        &mut on_event,
        &mut approve,
    );
    let partial = ModelAttemptSnapshot {
        assistant: ModelMessage {
            role: MessageRole::Assistant,
            content: vec![
                ContentPart::Text("partial".into()),
                ContentPart::ToolCall {
                    id: "call-plain".into(),
                    name: "workflow__todos".into(),
                    arguments: plain_tool_arguments(),
                },
            ],
        },
        tools: vec![completed_tool(
            "call-plain",
            "workflow__todos",
            plain_tool_arguments(),
        )],
        ..ModelAttemptSnapshot::default()
    };
    let failure = ModelFailure::new(
        crate::model::FailurePhase::Transport,
        crate::model::FailureKind::Http,
    );
    let continuation = AgentIterationDriver::recover_iteration(&mut driver, &partial, &failure)
        .await
        .unwrap();
    assert!(matches!(
        driver.agent.history_for_test().last(),
        Some(HistoryItem::AssistantTurn { .. })
    ));
    driver.commit_recovery(continuation).await.unwrap();
    let history = driver.agent.history_for_test();
    assert!(matches!(
        history.as_slice(),
        [
            HistoryItem::UserMessage { .. },
            HistoryItem::AssistantTurn { parts, .. },
            HistoryItem::InternalContinuation { .. },
        ] if crate::projection::protocol_frames::assistant_parts_text(parts).as_deref() == Some("partial")
            && crate::projection::protocol_frames::assistant_parts_calls(parts).next().is_none()
    ));
    assert!(!history.iter().any(|item| matches!(
        item,
        HistoryItem::ToolOutput { call_id, .. } if call_id == "call-plain"
    )));
    assert!(matches!(
        driver.agent.prepare_active_epoch(ApiProtocol::Responses, &turn, &[]).unwrap(),
        ActiveEpochPreparation::Warm(preview)
            if matches!(preview.transition, ActiveEpochTransition::Append { added: 2 })
    ));
}

#[tokio::test]
async fn rejecting_an_incomplete_tool_batch_keeps_a_reasoning_only_turn_out_of_history() {
    let mut agent = Agent::new("model", 4, 4);
    agent.runtime_snapshot.current_turn_id = Some(1);
    agent.turn.turn_id = 1;
    let route = recovery_route();
    let mut on_delta = |_text: &str| async { Ok::<(), anyhow::Error>(()) };
    let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut on_event = {
        let events = std::sync::Arc::clone(&events);
        move |event: AgentEvent| {
            events.lock().expect("events lock").push(event);
            async { Ok::<(), anyhow::Error>(()) }
        }
    };
    let mut approve = |_request: PermissionRequest| async {
        Ok::<PermissionApproval, anyhow::Error>(PermissionApproval::AllowOnce)
    };
    let mut driver = resolved_driver(
        &mut agent,
        route,
        &mut on_delta,
        &mut on_event,
        &mut approve,
    );
    let partial = ModelAttemptSnapshot {
        assistant: ModelMessage {
            role: MessageRole::Assistant,
            content: vec![
                ContentPart::Reasoning {
                    item_id: "reasoning".into(),
                    text: "plan the exploration".into(),
                    replay: None,
                    progress_update: false,
                },
                ContentPart::ToolCall {
                    id: "call-explore".into(),
                    name: "workflow__todos".into(),
                    arguments: plain_tool_arguments(),
                },
            ],
        },
        tools: vec![
            ModelToolCall {
                id: "pending".into(),
                name: "fs__read".into(),
                arguments: ModelToolArguments::Pending("{".into()),
            },
            completed_tool("call-explore", "workflow__todos", plain_tool_arguments()),
        ],
        ..ModelAttemptSnapshot::default()
    };
    assert_eq!(driver.finish_partial_batch(&partial).await.unwrap(), 0);
    assert!(driver.agent.history_for_test().is_empty());
    let cancelled = events
        .lock()
        .expect("events lock")
        .iter()
        .filter_map(|event| match event {
            AgentEvent::ToolCallCancelled { call_id, .. } => Some(call_id.clone()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(cancelled, ["pending", "call-explore"]);
}

#[tokio::test]
async fn responses_message_phases_survive_history_replay() {
    use crate::agent::request_builder::{
        ModelRequestMetadata, TestRequestBuilderInput, build_test_request,
    };
    use serde_json::{Value, json};

    for streaming in [false, true] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let mut route = (*recovery_route()).clone();
        route.endpoint = format!("http://{address}/v1/responses");
        route.capabilities.reasoning = true;
        route.generation.reasoning = true;
        route.binding = ProtocolRegistry::builtins()
            .lookup_str("responses")
            .unwrap()
            .bind(route.bind_input().unwrap())
            .unwrap();
        let deadline = json!({"type":"reasoning_deadline","id":"rd_1","deadline":"2026-12-08T14:00:00Z","reason":"activated"});
        let clock = json!({"type":"current_time_reminder","id":"ct_1","current_time":"2026-12-07T14:20:00Z"});
        let first = json!({"type":"message","id":"m1","role":"assistant","phase":"commentary","content":[{"type":"output_text","text":"Working."}]});
        let second = json!({"type":"message","id":"m2","role":"assistant","phase":"final_answer","content":[{"type":"output_text","text":"Done."}]});
        let body =
            if streaming {
                [
                json!({"type":"response.output_item.done","item":deadline}),
                json!({"type":"response.output_item.added","item":{"type":"message","id":"m1"}}),
                json!({"type":"response.output_text.delta","item_id":"m1","delta":"Working."}),
                json!({"type":"response.output_item.done","item":first}),
                json!({"type":"response.output_item.done","item":clock}),
                json!({"type":"response.output_item.added","item":second}),
                json!({"type":"response.output_text.delta","item_id":"m2","delta":"Done."}),
                json!({"type":"response.output_item.done","item":second}),
                json!({"type":"response.completed","response":{"status":"completed"}}),
            ].iter().map(|event| format!("data: {event}\n\n")).collect::<String>()
            } else {
                json!({"id":"resp1","status":"completed","output":[deadline,first,clock,second]})
                    .to_string()
            };
        let server = tokio::spawn(async move {
            let app = axum::Router::new().route(
                "/v1/responses",
                axum::routing::post(move || {
                    let body = body.clone();
                    async move {
                        (
                            [(
                                axum::http::header::CONTENT_TYPE,
                                if streaming {
                                    "text/event-stream"
                                } else {
                                    "application/json"
                                },
                            )],
                            body,
                        )
                    }
                }),
            );
            axum::serve(listener, app).await.unwrap();
        });
        let mut input = ModelRequestInput::new(
            "model",
            vec![ModelMessage::text(MessageRole::User, "hello")],
        );
        input.message_origins = vec!["user".into()];
        input.control.stream = streaming;
        let result = ModelRuntime::default()
            .execute_attempt(&route, &input)
            .await;
        server.abort();
        let result = result.unwrap();
        let parts = assistant_history_parts(&result.snapshot.assistant);
        let item = HistoryItem::AssistantTurn { parts };
        let restored: HistoryItem =
            serde_json::from_slice(&serde_json::to_vec(&item).unwrap()).unwrap();
        assert_eq!(restored.assistant_parts().len(), 6);
        let history = vec![
            HistoryItem::user("hello"),
            restored,
            HistoryItem::user("next"),
        ];
        let metadata = ModelRequestMetadata {
            reasoning_effort: Some(crate::model::ModelReasoningEffort::Custom(
                "persistent".into(),
            )),
            ..Default::default()
        };
        let build = build_test_request(TestRequestBuilderInput {
            model_id: "model",
            model: metadata.clone(),
            prelude: &[],
            history: &history,
            tools: &[],
            protected_start_index: 0,
        })
        .unwrap();
        let request =
            model_request_from_prompt_plan(&route, &metadata, &build.prompt_plan, &[]).unwrap();
        let prepared = route.binding.prepare_request(&request).unwrap();
        let inspection = route
            .binding
            .inspect_prepared_request(&prepared, None)
            .unwrap();
        let body: Value = serde_json::from_slice(&prepared.body).unwrap();
        assert_eq!(
            inspection.prompt_units.len(),
            body["input"].as_array().unwrap().len()
                + usize::from(body.get("instructions").is_some())
        );
        assert_eq!(body["input"][1], deadline);
        assert_eq!(body["input"][3], clock);
        let messages: Vec<_> = body["input"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|item| item["role"] == "assistant")
            .collect();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0]["phase"], "commentary");
        assert_eq!(messages[0]["content"][0]["text"], "Working.");
        assert_eq!(messages[1]["phase"], "final_answer");
        assert_eq!(messages[1]["content"][0]["text"], "Done.");
        assert!(messages.iter().all(|message| message.get("id").is_none()));
    }
}
