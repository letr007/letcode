use super::*;
use crate::model_runtime::runtime::TurnDriver;
use crate::model_runtime::{ContentPart, MessageRole, ProtocolRegistry, RuntimeConfig};
use crate::permission::PermissionApproval;

fn recovery_route() -> std::sync::Arc<crate::model_runtime::ResolvedModelRoute> {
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

fn completed_tool(id: &str, name: &str, arguments: serde_json::Value) -> CompletedToolCall {
    CompletedToolCall {
        id: id.into(),
        name: name.into(),
        arguments,
    }
}

fn responses_length_events(include_tool: bool) -> Vec<serde_json::Value> {
    use serde_json::json;

    let mut events = vec![json!({"type": "response.output_text.delta", "delta": "partial"})];
    if include_tool {
        events.extend([
            json!({"type": "response.output_item.added", "item": {"type": "function_call", "id": "item-1", "call_id": "call-1", "name": "fs__read"}}),
            json!({"type": "response.output_item.done", "item": {"type": "function_call", "id": "item-1", "call_id": "call-1", "name": "fs__read", "arguments": json!({"path": "Cargo.toml", "offset": 1, "limit": 3}).to_string()}}),
        ]);
    }
    events.push(json!({"type": "response.incomplete", "response": {"id": "resp-1", "status": "incomplete", "incomplete_details": {"reason": "max_output_tokens"}}}));
    events
}

fn local_responses_route(
    address: std::net::SocketAddr,
    websocket: bool,
    async_tools: &str,
) -> std::sync::Arc<crate::model_runtime::ResolvedModelRoute> {
    let catalog = RuntimeConfig::from_toml(&format!(
        r#"active_provider = "test"
[providers.test]
protocol = "responses"
default_model = "model"
[providers.test.auth]
type = "none"
[providers.test.endpoints]
base_url = "http://{address}"
[providers.test.retry]
enabled = false
max_attempts = 1
max_recovery_attempts = 1
initial_delay_secs = 1
exponential_backoff = false
backoff_multiplier = 1.0
jitter_secs = 0
[providers.test.models.model]
strategy = "astra"
transport.websocket = {websocket}
[providers.test.models.model.capabilities]
tools = true
parallel_tool_calls = true
[providers.test.models.model.generation]
async_tools = {async_tools}
"#,
    ))
    .unwrap()
    .resolve(&ProtocolRegistry::builtins())
    .unwrap();
    std::sync::Arc::new(catalog.route("test", "model").unwrap().clone())
}

fn resolved_driver<'a, F, E, A, Dfut, Efut, Afut>(
    agent: &'a mut Agent,
    route: std::sync::Arc<crate::model_runtime::ResolvedModelRoute>,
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
    ResolvedTurnDriver {
        agent,
        route,
        protocol: ApiProtocol::Responses,
        turn_prelude: &[],
        protected_start_index: 0,
        on_delta,
        on_event,
        approve,
        tool_call_count: 0,
        user_handoff: false,
        continuation_count: 0,
        final_text: String::new(),
        prepared: None,
        usage: None,
        response_id: None,
        cache_read_tokens: None,
        cache_write_tokens: None,
        cache_details_present: false,
        current_attempt: 1,
        scheduled_retry: None,
        reasoning_summary_items: BTreeSet::new(),
        reasoning_text: BTreeMap::new(),
        fake_decorator: None,
        ws_transport: None,
        ws_previous: None,
        pending_async_tools: Vec::new(),
        async_tool_gate_open: true,
        model_tool_order: Vec::new(),
        pending_tool_done: BTreeMap::new(),
        attempt_tool_ids: BTreeSet::new(),
        recovered_tool_calls: 0,
        count_recovered_tool_calls: false,
        reconciled_async_tool_ids: BTreeSet::new(),
        attempt_assistant_persisted: false,
        length_limited: false,
    }
}

#[tokio::test]
async fn anthropic_thinking_round_trips_through_history_and_projection() {
    use crate::request_builder::{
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
        let attempt = ModelRuntime::default()
            .execute_attempt(
                &route,
                &ModelRequestInput::new(
                    "model",
                    vec![ModelMessage::text(MessageRole::User, "hello")],
                ),
            )
            .await
            .unwrap();
        server.abort();
        let mut agent = Agent::new("model", 4, 4);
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
        driver.protocol = ApiProtocol::Anthropic;
        driver
            .record_assistant_turn(&attempt.snapshot.assistant, None)
            .await
            .unwrap();
        driver
            .agent
            .append_history_item(HistoryItem::ToolOutput {
                call_id: "call-1".into(),
                output_json: "ok".into(),
                images: Vec::new(),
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

#[tokio::test]
async fn anthropic_length_limit_cancels_unexecuted_tools_before_auto_continuation() {
    use serde_json::json;

    for partial_json in [plain_tool_arguments().to_string(), r#"{"items":["#.into()] {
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
"#,
        ))
        .unwrap()
        .resolve(&ProtocolRegistry::builtins())
        .unwrap();
        let route = std::sync::Arc::new(catalog.route("test", "model").unwrap().clone());
        let mut stream_events = vec![
            json!({"type": "message_start", "message": {}}),
            json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": "partial"}}),
            json!({"type": "content_block_stop", "index": 0}),
        ];
        for (index, arguments) in [plain_tool_arguments().to_string(), partial_json]
            .into_iter()
            .enumerate()
        {
            stream_events.extend([
                json!({"type": "content_block_start", "index": index + 1, "content_block": {"type": "tool_use", "id": format!("call-{index}"), "name": "workflow__todos", "input": {}}}),
                json!({"type": "content_block_delta", "index": index + 1, "delta": {"type": "input_json_delta", "partial_json": arguments}}),
                json!({"type": "content_block_stop", "index": index + 1}),
            ]);
        }
        stream_events.extend([
            json!({"type": "message_delta", "delta": {"stop_reason": "max_tokens"}}),
            json!({"type": "message_stop"}),
        ]);
        let stream = stream_events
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
        let attempt = ModelRuntime::default()
            .execute_attempt(
                &route,
                &ModelRequestInput::new(
                    "model",
                    vec![ModelMessage::text(MessageRole::User, "hello")],
                ),
            )
            .await
            .unwrap();
        server.abort();
        assert_eq!(attempt.terminal, TerminalStatus::Length);
        let mut agent = Agent::new("model", 4, 4);
        agent.runtime_snapshot.current_turn_id = Some(1);
        agent.turn.turn_id = 1;
        agent.runtime_snapshot.workflow.auto_continue.enabled = true;
        agent
            .append_history_item(HistoryItem::user("hello"))
            .unwrap();
        let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let captured = events.clone();
        let mut on_event = move |event: AgentEvent| {
            captured.lock().unwrap().push(event);
            std::future::ready(Ok(()))
        };
        let mut on_delta = |_text: &str| std::future::ready(Ok(()));
        let mut approve =
            |_request: PermissionRequest| std::future::ready(Ok(PermissionApproval::AllowOnce));
        let mut driver = resolved_driver(
            &mut agent,
            route,
            &mut on_delta,
            &mut on_event,
            &mut approve,
        );
        driver.protocol = ApiProtocol::Anthropic;
        for event in &attempt.snapshot.events {
            driver.observe_event(event).await.unwrap();
        }
        driver
            .persist_assistant(&attempt.snapshot.assistant)
            .await
            .unwrap();
        assert_eq!(
            driver.after_assistant_persisted(&attempt).await.unwrap(),
            TurnContinuationDecision::Continue
        );
        assert!(matches!(
            driver.agent.history_for_test().as_slice(),
            [
                HistoryItem::UserMessage { .. },
                HistoryItem::AssistantTurn { text: Some(text), calls, .. },
                HistoryItem::InternalContinuation { .. },
            ] if text == "partial" && calls.is_empty()
        ));
        assert!(driver.agent.runtime_snapshot.workflow.todos.is_empty());
        let events = events.lock().unwrap();
        let cancelled = events
            .iter()
            .filter_map(|event| match event {
                AgentEvent::ToolCallCancelled { call_id, .. } => Some(call_id.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(cancelled, ["call-0", "call-1"]);
    }
}

#[tokio::test]
async fn websocket_length_continuation_replays_history_when_tool_calls_are_filtered() {
    use crate::model_runtime::runtime::TurnLocalResponsesTransport;
    use futures_util::{SinkExt, StreamExt};
    use serde_json::{Value, json};
    use tokio_tungstenite::{accept_async, tungstenite::Message};

    let completed = responses_length_events(true);
    let mut started = completed.clone();
    started.retain(|event| event["type"] != "response.output_item.done");
    for (events, should_replay) in [
        (responses_length_events(false), false),
        (completed, true),
        (started, true),
    ] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let route = local_responses_route(listener.local_addr().unwrap(), true, "[]");
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = accept_async(stream).await.unwrap();
            socket.next().await.unwrap().unwrap();
            for event in events {
                socket
                    .send(Message::Text(event.to_string().into()))
                    .await
                    .unwrap();
            }
            let Message::Text(text) = socket.next().await.unwrap().unwrap() else {
                panic!("expected continuation request");
            };
            let request: Value = serde_json::from_str(&text).unwrap();
            socket.send(Message::Text(json!({"type": "response.completed", "response": {"id": "resp-2", "status": "completed"}}).to_string().into())).await.unwrap();
            request
        });
        let mut agent = Agent::new("model", 4, 4);
        agent.set_resolved_model_route(Some(route.clone()));
        agent.runtime_snapshot.current_turn_id = Some(1);
        agent.turn.turn_id = 1;
        agent.runtime_snapshot.workflow.auto_continue.enabled = true;
        agent
            .append_history_item(HistoryItem::user("hello"))
            .unwrap();
        let mut on_delta = |_text: &str| std::future::ready(Ok(()));
        let mut on_event = |_event: AgentEvent| std::future::ready(Ok(()));
        let mut approve =
            |_request: PermissionRequest| std::future::ready(Ok(PermissionApproval::AllowOnce));
        let transport = std::sync::Arc::new(TurnLocalResponsesTransport::new());
        let runtime = ModelRuntime::new_responses_websocket(transport.clone());
        let mut driver = resolved_driver(
            &mut agent,
            route.clone(),
            &mut on_delta,
            &mut on_event,
            &mut approve,
        );
        driver.ws_transport = Some(transport);
        let prepared = driver.prepare_iteration(0).await.unwrap();
        driver
            .decorate_request(route.binding.prepare_request(&prepared.input).unwrap())
            .await
            .unwrap();
        let attempt = runtime
            .execute_attempt(&route, &prepared.input)
            .await
            .unwrap();
        for event in &attempt.snapshot.events {
            driver.observe_event(event).await.unwrap();
        }
        driver
            .persist_assistant(&attempt.snapshot.assistant)
            .await
            .unwrap();
        assert_eq!(
            driver.after_assistant_persisted(&attempt).await.unwrap(),
            TurnContinuationDecision::Continue
        );
        let prepared = driver.prepare_iteration(1).await.unwrap();
        driver
            .decorate_request(route.binding.prepare_request(&prepared.input).unwrap())
            .await
            .unwrap();
        runtime
            .execute_attempt(&route, &prepared.input)
            .await
            .unwrap();
        let request = server.await.unwrap();
        if should_replay {
            assert!(request.get("previous_response_id").is_none());
            assert!(request["input"].to_string().contains("partial"));
            assert!(!request["input"].to_string().contains("function_call"));
        } else {
            assert_eq!(request["previous_response_id"], "resp-1");
            assert!(!request["input"].to_string().contains("partial"));
        }
    }
}

#[tokio::test]
async fn length_terminal_counts_async_tools_and_projects_their_output_usage() {
    use serde_json::json;

    const INPUT_TOKENS: u64 = 100;
    const OUTPUT_TOKENS: u64 = 20;

    for limit in [None, Some(1)] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let route = local_responses_route(listener.local_addr().unwrap(), false, r#"["fs__read"]"#);
        let requests = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let received = requests.clone();
        let server = tokio::spawn(async move {
            let app = axum::Router::new().route("/responses", axum::routing::post(move || {
                let round = received.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                async move {
                    let events = if round == 0 {
                        let mut events = responses_length_events(true);
                        events.last_mut().unwrap()["response"]["usage"] = json!({
                            "input_tokens": INPUT_TOKENS,
                            "output_tokens": OUTPUT_TOKENS,
                            "total_tokens": INPUT_TOKENS + OUTPUT_TOKENS,
                        });
                        events
                    } else {
                        vec![
                            json!({"type": "response.output_item.added", "item": {"type": "function_call", "id": "item-2", "call_id": "call-2", "name": "fs__read"}}),
                            json!({"type": "response.output_item.done", "item": {"type": "function_call", "id": "item-2", "call_id": "call-2", "name": "fs__read", "arguments": json!({"path": "Cargo.toml", "offset": 1, "limit": 3}).to_string()}}),
                            json!({"type": "response.completed", "response": {"id": "resp-2", "status": "completed"}}),
                        ]
                    };
                    ([(axum::http::header::CONTENT_TYPE, "text/event-stream")], events.iter().map(|event| format!("data: {event}\n\n")).collect::<String>())
                }
            }));
            axum::serve(listener, app).await.unwrap();
        });
        let mut agent = Agent::new("model", 2, limit);
        agent.set_resolved_model_route(Some(route.clone()));
        agent.set_permission_mode(crate::permission::PermissionMode::Auto);
        agent.runtime_snapshot.current_turn_id = Some(1);
        agent.turn.turn_id = 1;
        agent.runtime_snapshot.workflow.auto_continue.enabled = limit.is_some();
        agent
            .append_history_item(HistoryItem::user("hello"))
            .unwrap();
        let mut on_delta = |_text: &str| std::future::ready(Ok(()));
        let mut usage_updates = Vec::new();
        let mut on_event = |event: AgentEvent| {
            if let AgentEvent::TokenUsageUpdated {
                used_tokens,
                output_tokens,
                ..
            } = event
            {
                usage_updates.push((used_tokens, output_tokens));
            }
            std::future::ready(Ok(()))
        };
        let mut approve =
            |_request: PermissionRequest| std::future::ready(Ok(PermissionApproval::AllowOnce));
        let mut driver = resolved_driver(
            &mut agent,
            route.clone(),
            &mut on_delta,
            &mut on_event,
            &mut approve,
        );
        let result = TurnOrchestrator::new(
            ModelRuntime::default(),
            TurnLimits {
                max_iterations: 2,
                max_tool_calls: limit,
            },
        )
        .run(&route, &mut driver)
        .await;
        server.abort();
        if limit.is_some() {
            assert_eq!(result.unwrap_err().code.as_deref(), Some("max_tool_calls"));
        } else {
            assert_eq!(result.unwrap().tool_calls, 1);
        }
        assert_eq!(driver.tool_call_count, 1);
        let history = driver.agent.history_for_test();
        let outputs = history
            .iter()
            .filter_map(|item| match item {
                HistoryItem::ToolOutput {
                    call_id,
                    output_json,
                    ..
                } => Some((item, call_id.as_str(), output_json)),
                _ => None,
            })
            .collect::<Vec<_>>();
        let [(output, call_id, output_json)] = outputs.as_slice() else {
            panic!("expected one recorded tool output, got {outputs:?}");
        };
        assert_eq!(*call_id, "call-1");
        assert!(output_json.contains("[package]"));

        let provider_tokens = INPUT_TOKENS + OUTPUT_TOKENS;
        let projected_tokens = provider_tokens + estimate_trailing_history_item_tokens(output);
        if limit.is_none() {
            assert_eq!(
                driver.agent.projected_token_usage().unwrap().used_tokens,
                projected_tokens
            );
        }
        assert_eq!(
            usage_updates,
            [(provider_tokens, OUTPUT_TOKENS), (projected_tokens, 0)]
        );
    }
}

#[tokio::test]
async fn ordinary_recovery_completed_call_is_cancelled_before_continuation() {
    let mut agent = Agent::new("model", 4, 4);
    agent.runtime_snapshot.current_turn_id = Some(1);
    agent.turn.turn_id = 1;
    let route = recovery_route();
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
        completed_tools: vec![completed_tool(
            "call-plain",
            "workflow__todos",
            plain_tool_arguments(),
        )],
        events: vec![ModelEvent::ToolStarted {
            id: "call-plain".into(),
            name: "workflow__todos".into(),
        }],
        ..ModelAttemptSnapshot::default()
    };
    let failure = ModelFailure::new(
        crate::model_runtime::FailurePhase::Transport,
        crate::model_runtime::FailureKind::Http,
    );
    TurnDriver::recover_iteration(&mut driver, &partial, &failure)
        .await
        .unwrap();
    let history = driver.agent.history_for_test();
    assert!(matches!(
        history.as_slice(),
        [
            HistoryItem::AssistantTurn { text: Some(text), calls, .. },
            HistoryItem::InternalContinuation { .. },
        ] if text == "partial" && calls.is_empty()
    ));
    assert!(!history.iter().any(|item| matches!(
        item,
        HistoryItem::ToolOutput { call_id, .. } if call_id == "call-plain"
    )));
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
                },
                ContentPart::ToolCall {
                    id: "call-explore".into(),
                    name: "workflow__todos".into(),
                    arguments: plain_tool_arguments(),
                },
            ],
        },
        completed_tools: Vec::new(),
        events: vec![ModelEvent::ToolStarted {
            id: "call-explore".into(),
            name: "workflow__todos".into(),
        }],
        ..ModelAttemptSnapshot::default()
    };
    let failure = ModelFailure::new(
        crate::model_runtime::FailurePhase::Decode,
        crate::model_runtime::FailureKind::MalformedResponse,
    )
    .with_code("invalid_completions_event");
    TurnDriver::reject_tool_batch(&mut driver, &partial, &failure)
        .await
        .unwrap();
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
    assert_eq!(cancelled, vec!["call-explore".to_string()]);
}
