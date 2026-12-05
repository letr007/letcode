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
