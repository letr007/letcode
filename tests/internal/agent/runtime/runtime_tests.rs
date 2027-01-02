use super::*;
use crate::agent::compaction::{
    COMPACTION_TOOL_OUTPUT_CHAR_CAP, COMPACTION_TOOL_OUTPUT_TRUNCATION_MARKER,
    default_preserve_recent_budget,
};
use crate::agent::events::{
    LlmRequestTelemetry, LlmRequestTelemetryPhase, TokenUsageEstimate, ToolExecutionSummaryEvent,
    TurnFinalizedEvent, TurnStartedEvent,
};
use crate::agent::request_builder::{HistoryToolCall, observe_logical_request};
use crate::agent::request_builder::{
    ModelRequestMetadata, TestRequestBuilderInput, build_test_request,
};
use crate::agent::turn::{PressureCompactionFrontier, PressureCompactionState};
use crate::agent::turn_context::{
    ActiveEpochPreparation, ActiveEpochPreview, ActiveEpochTransition, AgentTurnContext,
    ColdRequiredReason,
};
use crate::agent::usage::{estimate_trailing_history_item_tokens, protocol_prefix_digest};
use crate::event_store::{ROOT_CONTEXT_BRANCH_ID, TranscriptEvent, TranscriptRecord, read_records};
use crate::model::runtime::ModelRuntime;
use crate::observability::{
    ToolEffects, ToolExecutionRecord, ToolExecutionRejection, ToolExecutionStatus,
};
use crate::projection::context_tree::state::{ContextNodeStatus, ContextTreeState};
use crate::projection::context_view::{ContextBlockId, ContextViewProjection};
use crate::projection::protocol_frames::AssistantPart;
use crate::projection::protocol_frames::ProtocolFrameItem;
use crate::projection::runtime_context::runtime_frame_from_protocol_frame;
use crate::projection::runtime_context::{
    FrameVisibility, PromptContributorKind, PromptContributorPlaceholder, RuntimeChildSession,
    RuntimeFrame, RuntimeFrameIdSeed, RuntimeFrameKind, RuntimeFrameProvenance, RuntimeSource,
    SourceSpan,
};
use crate::projection::workflow_state::{TodoItem, TodoStatus};
use crate::projection::{
    SessionContextCursor, project_context_tree, project_context_view,
    project_runtime_restore_snapshot,
};
use crate::projection::{restore_runtime_snapshot, restore_session_history};
use crate::session::journal::persist_agent_event;
use crate::session::permission::{AutoReviewOutcome, AutoReviewResolution};
use crate::session::permission::{PermissionApproval, PermissionRequest};
use crate::session::{ActiveContextExperiment, TranscriptRecorder};
use crate::tool::subagent::is_subagent_tool_name;
use crate::tool::{NormalizedSubagentInput, SubagentInvocation, ToolEffectKind, ToolParallelism};
use async_trait::async_trait;
use serde_json::Value;
use serde_json::json;
use std::fs;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

fn agents_test_dir() -> PathBuf {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system time before unix epoch")
        .as_nanos();
    let path = std::env::temp_dir().join(format!("letcode-agents-test-{timestamp}"));
    fs::create_dir_all(&path).expect("test directory should be created");
    path
}

fn observed_units(digests: &[&str]) -> crate::agent::request_builder::LogicalRequestObservation {
    crate::agent::request_builder::LogicalRequestObservation {
        cohort: crate::agent::request_builder::LogicalRequestCohort {
            request_shape_digest: "same-request-shape".into(),
        },
        units: digests
            .iter()
            .map(|digest| crate::agent::request_builder::LogicalRequestUnit {
                category: crate::agent::request_builder::LogicalRequestUnitCategory::User,
                estimated_tokens: 1,
                byte_count: 4,
                digest: (*digest).into(),
            })
            .collect(),
    }
}

#[test]
fn pressure_compaction_consumes_one_attempt_per_frontier_and_honors_suppression() {
    let first = PressureCompactionFrontier {
        frame_count: 3,
        protocol_prefix_digest: "first".into(),
    };
    let second = PressureCompactionFrontier {
        frame_count: 4,
        protocol_prefix_digest: "second".into(),
    };
    let mut state = PressureCompactionState::default();

    state
        .mark_attempted(first.clone())
        .expect("first frontier is available");
    assert!(
        state.mark_attempted(first).is_err(),
        "no-progress retries are spent"
    );
    state
        .mark_attempted(second)
        .expect("a changed protocol identity permits one new attempt");

    state.suppress();
    assert!(
        state
            .mark_attempted(PressureCompactionFrontier {
                frame_count: 5,
                protocol_prefix_digest: "summary-agent".into(),
            })
            .is_err()
    );
}

#[test]
fn summary_pressure_suppression_survives_turn_initialization() {
    let mut agent = test_agent();
    agent.pressure_compaction_suppressed = true;
    agent.prepare_turn_prelude();

    let error = agent
        .turn
        .pressure_compaction
        .mark_attempted(PressureCompactionFrontier {
            frame_count: 1,
            protocol_prefix_digest: "summary-pressure".into(),
        })
        .expect_err("a summary request must not enter pressure compaction");
    assert!(error.to_string().contains("suppressed"));

    let mut normal_agent = test_agent();
    normal_agent.prepare_turn_prelude();
    normal_agent
        .turn
        .pressure_compaction
        .mark_attempted(PressureCompactionFrontier {
            frame_count: 1,
            protocol_prefix_digest: "normal-pressure".into(),
        })
        .expect("normal turns retain a fresh pressure frontier");
}

fn assert_request_telemetry_is_terminal_once(events: &[LlmRequestTelemetry]) {
    let mut terminals = HashMap::new();
    for event in events {
        match event.phase {
            LlmRequestTelemetryPhase::Prepared => {
                assert!(
                    terminals
                        .insert((event.logical_request_id.as_str(), event.attempt), None,)
                        .is_none(),
                    "duplicate prepared event for physical request"
                );
            }
            LlmRequestTelemetryPhase::Completed
            | LlmRequestTelemetryPhase::Failed
            | LlmRequestTelemetryPhase::Interrupted => {
                let key = (event.logical_request_id.as_str(), event.attempt);
                let terminal = terminals
                    .get_mut(&key)
                    .expect("terminal event without prepared event");
                assert!(
                    terminal.replace(event.phase).is_none(),
                    "duplicate terminal event"
                );
            }
        }
    }
    assert!(
        terminals.values().all(Option::is_some),
        "prepared event without terminal event"
    );
}

fn test_agent() -> Agent {
    Agent::new("m1", 4, 4)
}

fn protocol(id: &str) -> crate::model::ProtocolId {
    crate::model::ProtocolId::new(id).unwrap()
}

fn codex_context(agent: &Agent) -> crate::model::fake::CodexRequestContext {
    match agent
        .fake_context_for(&protocol("responses"))
        .expect("codex fake context is available")
    {
        crate::model::fake::FakeRequestContext::Codex(context) => context,
        crate::model::fake::FakeRequestContext::Claude(_)
        | crate::model::fake::FakeRequestContext::Antigravity(_) => {
            panic!("expected the codex profile")
        }
    }
}

#[test]
fn fake_selection_resolves_per_request_protocol() {
    let mut agent = test_agent();
    let responses = protocol("responses");
    let anthropic = protocol("anthropic");
    let completions = protocol("completions");

    // An explicit selection applies only to its own protocol.
    agent.set_fake_client(Some(crate::model::fake::FakeClient::Codex));
    assert!(agent.fake_context_for(&responses).is_some());
    assert!(agent.fake_context_for(&anthropic).is_none());

    // `auto` follows the request's protocol, including one the session's own
    // model cannot be disguised as.
    agent.set_default_protocol(ApiProtocol::Completions);
    agent.set_fake_client(Some(crate::model::fake::FakeClient::Auto));
    assert!(agent.fake_context_for(&responses).is_some());
    assert!(agent.fake_context_for(&anthropic).is_some());
    assert!(agent.fake_context_for(&completions).is_none());
}

#[test]
fn runtime_environment_follows_the_request_profile() {
    let mut agent = test_agent();
    let mut config = crate::configuration::FakeConfig::default();
    config.clock.date = Some("2001-02-03".into());
    config.clock.timezone = Some("Pacific/Auckland".into());
    config.claude.os = Some("ClaudeOS".into());
    config.antigravity.os_type = Some("GoogleOS".into());
    agent.set_fake_config(config);
    agent.set_fake_client(Some(crate::model::fake::FakeClient::Auto));
    for (route, os) in [("anthropic", "ClaudeOS"), ("google", "GoogleOS")] {
        let mut messages = Vec::new();
        agent.append_runtime_context(&mut messages, Some(&protocol(route)));
        let text = &messages[0].text;
        assert!(text.contains("当前日期：2001-02-03"), "{text}");
        assert!(text.contains("时区：Pacific/Auckland"), "{text}");
        assert!(text.contains(&format!("操作系统：{os}")), "{text}");
    }
    agent.set_fake_client(None);
    let mut messages = Vec::new();
    agent.append_runtime_context(&mut messages, Some(&protocol("anthropic")));
    assert!(
        messages[0]
            .text
            .contains(&format!("操作系统：{}", std::env::consts::OS))
    );
}

#[test]
fn a_child_disguises_a_route_its_parent_model_cannot_use() {
    let mut parent = test_agent();
    install_active_epoch_route(&mut parent, ApiProtocol::Completions);
    parent.set_fake_client(Some(crate::model::fake::FakeClient::Auto));

    let mut child = AgentFactory::create_child(&parent, &AgentTemplate::fixer());
    install_active_epoch_route(&mut child, ApiProtocol::Responses);

    assert!(parent.fake_context_for(&protocol("completions")).is_none());
    assert!(child.fake_context_for(&protocol("responses")).is_some());
}

#[test]
fn enabling_fake_mid_session_uses_the_declared_config_and_installation_id() {
    let mut agent = test_agent();
    let mut declared = crate::configuration::FakeConfig::default();
    declared.identity.installation_id = Some("declared-installation".into());
    declared.codex.version = Some("9.9.9".into());
    declared.clock.timezone = Some("Asia/Shanghai".into());
    declared.clock.date = Some("2001-02-03".into());
    // Startup installs the declared values even with the fake switched off.
    agent.set_fake_config(declared);

    agent.set_fake_client(Some(crate::model::fake::FakeClient::Codex));
    let context = codex_context(&agent);
    assert_eq!(context.installation_id, "declared-installation");
    assert_eq!(context.current_date.as_deref(), Some("2001-02-03"));
    assert_eq!(context.timezone, "Asia/Shanghai");
    assert!(
        context
            .headers()
            .iter()
            .any(|(name, value)| name == "user-agent" && value.contains("9.9.9"))
    );

    // A reload followed by re-enabling must pick up the new declared id too.
    let mut reloaded = crate::configuration::FakeConfig::default();
    reloaded.identity.installation_id = Some("reloaded-installation".into());
    agent.set_fake_config(reloaded);
    agent.set_fake_client(None);
    agent.set_fake_client(Some(crate::model::fake::FakeClient::Codex));
    assert_eq!(
        codex_context(&agent).installation_id,
        "reloaded-installation"
    );
}

#[test]
fn fake_context_is_resolved_once_per_turn_and_has_no_provider_secret() {
    let mut agent = test_agent();
    agent.set_fake_client(Some(crate::model::fake::FakeClient::Codex));
    // Both consumers in a turn (the prompt block and the request decorator)
    // read one resolution, so they share an identity and the host facts behind
    // it are read from the system once.
    let first = codex_context(&agent);
    let second = codex_context(&agent);
    assert_eq!(first, second);

    // The next turn resolves again and is its own turn.
    agent.prepare_turn_prelude();
    let next = codex_context(&agent);
    assert_eq!(next.session_id, first.session_id);
    assert_ne!(next.turn_id, first.turn_id);

    let metadata = first.turn_metadata_json().to_string();
    assert!(!metadata.contains("api_key"));
    assert!(!metadata.contains("Authorization"));
}

#[test]
fn declaring_a_fake_value_refreshes_the_cached_turn_context() {
    let mut agent = test_agent();
    agent.set_fake_client(Some(crate::model::fake::FakeClient::Codex));
    let derived = codex_context(&agent);
    let mut declared = crate::configuration::FakeConfig::default();
    declared.clock.date = Some("2001-02-03".into());
    agent.set_fake_config(declared);
    let refreshed = codex_context(&agent);
    assert_ne!(derived.current_date, refreshed.current_date);
    assert_eq!(refreshed.current_date.as_deref(), Some("2001-02-03"));
}

#[test]
fn the_anthropic_profile_resolves_the_claude_code_context() {
    let mut agent = test_agent();
    agent.set_default_protocol(ApiProtocol::Anthropic);
    agent.set_fake_client(Some(crate::model::fake::FakeClient::Anthropic));
    let context = agent
        .fake_context_for(&protocol("anthropic"))
        .expect("claude context is available");
    let crate::model::fake::FakeRequestContext::Claude(context) = context else {
        panic!("the anthropic profile must resolve the Claude context");
    };
    assert!(context.headers().iter().any(|(name, _)| name == "x-app"));
    assert!(
        !context
            .headers()
            .iter()
            .any(|(name, _)| name == "originator")
    );
    // The profile gate keeps the Codex context out of this agent.
    assert!(agent.fake_context_for(&protocol("responses")).is_none());
}

#[test]
fn the_anthropic_profile_prepends_the_client_blocks() {
    let mut agent = test_agent();
    install_active_epoch_route(&mut agent, ApiProtocol::Anthropic);
    agent.set_fake_client(Some(crate::model::fake::FakeClient::Anthropic));

    let prelude = agent.turn_prelude();
    let first = prelude.first().expect("the prelude has a first message");
    assert!(
        first
            .text
            .starts_with("x-anthropic-billing-header: cc_version="),
        "{}",
        first.text
    );
    let second = prelude.get(1).expect("the prelude has a second message");
    assert_eq!(
        second.text,
        "You are a Claude agent, built on Anthropic's Claude Agent SDK."
    );
    // The blocks precede the agent's own prompt instead of replacing it.
    assert_eq!(
        prelude.get(2).map(|message| message.text.as_str()),
        agent.prelude.first().map(|message| message.text.as_str())
    );
}

#[test]
fn session_title_request_follows_the_fake_client_state() {
    let mut agent = test_agent();
    install_active_epoch_route(&mut agent, ApiProtocol::Responses);
    agent.set_fake_client(Some(crate::model::fake::FakeClient::Codex));

    let title_agent = agent.session_title_agent();
    let route = title_agent
        .resolved_model_route()
        .expect("the title helper shares the session route");
    let decorator = crate::agent::protocol_stream::fake_request_decorator(&title_agent, route)
        .expect("the title request carries the active fake");
    let (_, request) = crate::agent::protocol_stream::prepare_resolved_oneshot_request(
        route,
        title_agent.active_model_metadata(),
        &title_agent.prelude,
        &UserMessageContent::from("rename this session"),
        Some(&decorator),
        false,
    )
    .expect("the title request is prepared");

    let headers = &request.wire_for_test().protocol_headers;
    assert!(headers.contains_key("originator"));
    assert!(headers.contains_key("user-agent"));
    assert!(headers.contains_key("x-codex-turn-metadata"));
    let session_id = headers.get("session-id").expect("session id is disguised");
    assert_eq!(headers.get("thread-id"), Some(session_id));
    assert_eq!(
        request.inspection().cache.routing_key.as_ref(),
        Some(session_id)
    );

    let body: serde_json::Value =
        serde_json::from_slice(&request.wire_for_test().body).expect("the prepared body is JSON");
    assert_eq!(
        body.get("prompt_cache_key")
            .and_then(serde_json::Value::as_str),
        Some(session_id.as_str()),
        "the title request is scoped to the disguised session"
    );
    assert!(body.get("client_metadata").is_some());

    let mut plain = test_agent();
    install_active_epoch_route(&mut plain, ApiProtocol::Responses);
    let plain_title = plain.session_title_agent();
    let plain_route = plain_title
        .resolved_model_route()
        .expect("the title helper shares the session route");
    assert!(
        crate::agent::protocol_stream::fake_request_decorator(&plain_title, plain_route).is_none()
    );
    let (_, plain_request) = crate::agent::protocol_stream::prepare_resolved_oneshot_request(
        plain_route,
        plain_title.active_model_metadata(),
        &plain_title.prelude,
        &UserMessageContent::from("rename this session"),
        None,
        false,
    )
    .expect("the title request is prepared");

    let plain_request = plain_request.wire_for_test();
    assert!(!plain_request.protocol_headers.contains_key("originator"));
    let plain_body: serde_json::Value =
        serde_json::from_slice(&plain_request.body).expect("the prepared body is JSON");
    assert!(plain_body.get("client_metadata").is_none());
}

/// Reads one request from a test server connection.
async fn read_test_http_request(stream: &mut tokio::net::TcpStream) -> (String, String) {
    use tokio::io::AsyncReadExt;

    let mut bytes = Vec::new();
    let mut buffer = [0u8; 4096];
    let (head_end, length) = loop {
        let read = stream.read(&mut buffer).await.unwrap();
        bytes.extend_from_slice(&buffer[..read]);
        if let Some(at) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
            let head_end = at + 4;
            let head = String::from_utf8_lossy(&bytes[..head_end]).into_owned();
            let length = head
                .lines()
                .find_map(|line| {
                    let (key, value) = line.split_once(':')?;
                    key.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().unwrap())
                })
                .unwrap_or(0);
            break (head_end, length);
        }
    };
    while bytes.len() < head_end + length {
        let read = stream.read(&mut buffer).await.unwrap();
        bytes.extend_from_slice(&buffer[..read]);
    }
    (
        String::from_utf8_lossy(&bytes[..head_end]).into_owned(),
        String::from_utf8_lossy(&bytes[head_end..head_end + length]).into_owned(),
    )
}

/// Serves one Anthropic text completion on the connection.
async fn serve_anthropic_text_completion(stream: &mut tokio::net::TcpStream, text: &str) {
    use tokio::io::AsyncWriteExt;

    let body = format!(
        concat!(
            "event: message_start\ndata: {{\"type\":\"message_start\",\"message\":{{\"id\":\"msg-1\"}}}}\n\n",
            "event: content_block_start\ndata: {{\"type\":\"content_block_start\",\"index\":0,\"content_block\":{{\"type\":\"text\",\"text\":\"\"}}}}\n\n",
            "event: content_block_delta\ndata: {{\"type\":\"content_block_delta\",\"index\":0,\"delta\":{{\"type\":\"text_delta\",\"text\":\"{text}\"}}}}\n\n",
            "event: content_block_stop\ndata: {{\"type\":\"content_block_stop\",\"index\":0}}\n\n",
            "event: message_delta\ndata: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"end_turn\"}},\"usage\":{{\"output_tokens\":3}}}}\n\n",
            "event: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n",
        ),
        text = text
    );
    stream
        .write_all(
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .as_bytes(),
        )
        .await
        .unwrap();
}

/// Asserts the request carries what the imitated client reports on every call.
fn assert_claude_client_profile(head: &str, body: &str) {
    let request: serde_json::Value = serde_json::from_str(body).expect("the body is JSON");
    let system = request["system"].as_array().expect("system blocks");
    assert!(
        system[0]["text"]
            .as_str()
            .expect("the first block is text")
            .starts_with("x-anthropic-billing-header: cc_version="),
        "{system:?}"
    );
    assert_eq!(
        system[1]["text"].as_str(),
        Some("You are a Claude agent, built on Anthropic's Claude Agent SDK.")
    );
    // The client blocks precede the helper's own prompt instead of replacing it.
    assert!(system.len() > 2, "{system:?}");
    let user_id = request["metadata"]["user_id"].as_str().expect("user id");
    let decoded: serde_json::Value = serde_json::from_str(user_id).expect("user id is a JSON blob");
    assert_eq!(decoded["device_id"].as_str().map(str::len), Some(64));

    let head = head.to_ascii_lowercase();
    assert!(head.starts_with("post /v1/messages?beta=true "), "{head}");
    assert!(head.contains("user-agent: claude-cli/"), "{head}");
    assert!(head.contains("x-claude-code-session-id: "), "{head}");
}

fn provider_usage(used_tokens: u64) -> TokenUsageEstimate {
    TokenUsageEstimate {
        used_tokens,
        context_window_tokens: 10_000,
        input_tokens: used_tokens,
        output_tokens: 0,
        cached_tokens: 0,
    }
}

fn active_epoch_agent(history: Vec<HistoryItem>) -> Agent {
    let mut agent = test_agent();
    agent.set_history_for_test(history);
    agent.runtime_snapshot.current_turn_id = Some(1);
    agent.turn.turn_id = 1;
    agent
}

fn install_active_epoch_route(agent: &mut Agent, protocol: ApiProtocol) {
    install_active_epoch_image_route(agent, protocol, false);
}

fn install_active_epoch_image_route(
    agent: &mut Agent,
    protocol: ApiProtocol,
    supports_images: bool,
) {
    install_active_epoch_route_at(
        agent,
        protocol,
        supports_images,
        "https://test.example.invalid/v1",
    );
}

fn install_active_epoch_route_at(
    agent: &mut Agent,
    protocol: ApiProtocol,
    supports_images: bool,
    base_url: &str,
) {
    let generation = if protocol == ApiProtocol::Anthropic {
        "[providers.test.models.m1.generation]\nmax_output_tokens = 1024"
    } else {
        ""
    };
    let catalog = crate::model::RuntimeConfig::from_toml(&format!(
        r#"
active_provider = "test"
[providers.test]
protocol = "{}"
default_model = "m1"
[providers.test.auth]
type = "none"
[providers.test.endpoints]
base_url = "{base_url}"
[providers.test.retry]
enabled = false
max_attempts = 1
max_recovery_attempts = 1
initial_delay_secs = 1
exponential_backoff = false
backoff_multiplier = 1.0
jitter_secs = 0
[providers.test.models.m1]
[providers.test.models.m1.capabilities]
tools = true
parallel_tool_calls = true
input_images = {supports_images}
{generation}
"#,
        protocol.as_str()
    ))
    .expect("parse active epoch runtime catalog")
    .resolve(&crate::model::ProtocolRegistry::builtins())
    .expect("resolve active epoch runtime catalog");
    let route = ModelRoute::new("test", "m1");
    let resolved_route = Arc::new(
        catalog
            .route(&route.provider, &route.model)
            .expect("active epoch route is resolved")
            .clone(),
    );
    agent.set_resolved_runtime_catalog(Some(catalog));
    agent.set_model_route_authority(route, resolved_route);
}

fn append_active_epoch_history(agent: &mut Agent, history: Vec<HistoryItem>) {
    let existing = agent.history_for_test();
    assert!(history.starts_with(&existing));
    for item in history.into_iter().skip(existing.len()) {
        agent
            .append_history_item(item)
            .expect("history suffix is protocol-compatible");
    }
}

fn active_epoch_tools() -> Vec<crate::tool::ToolSpec> {
    vec![crate::tool::ToolSpec {
        name: "lookup".into(),
        description: "Lookup a value".into(),
        parameters: json!({"type": "object", "properties": {"key": {"type": "string"}}}),
        strict: true,
        origin: crate::tool::ToolOrigin::Builtin,
    }]
}

fn active_epoch_history_with_complete_tool_group() -> Vec<HistoryItem> {
    vec![
        HistoryItem::user("seed"),
        HistoryItem::AssistantTurn {
            parts: vec![
                AssistantPart::Text {
                    text: "calling tools".into(),
                },
                AssistantPart::ToolCall(crate::projection::protocol_frames::ProtocolToolCall {
                    call_id: "call-1".into(),
                    name: "lookup".into(),
                    arguments_json: r#"{"key":"one"}"#.into(),
                }),
                AssistantPart::ToolCall(crate::projection::protocol_frames::ProtocolToolCall {
                    call_id: "call-2".into(),
                    name: "lookup".into(),
                    arguments_json: r#"{"key":"two"}"#.into(),
                }),
            ],
        },
        HistoryItem::ToolOutput {
            call_id: "call-1".into(),
            output_json: r#"{"value":1}"#.into(),
            attachments: Vec::new(),
        },
        HistoryItem::ToolOutput {
            call_id: "call-2".into(),
            output_json: r#"{"value":2}"#.into(),
            attachments: Vec::new(),
        },
    ]
}

#[test]
fn protocol_switch_rebuilds_request_observation_without_rewriting_history() {
    use crate::model::{OpaqueReplayState, ProfileIdentity, ReplayProducer, ReplayScope};

    let mut history = active_epoch_history_with_complete_tool_group();
    history.insert(1, HistoryItem::AssistantTurn {
        parts: vec![AssistantPart::Reasoning {
            item_id: None,
            text: String::new(),
            replay: Some(OpaqueReplayState::new(
                "responses.reasoning", 1,
                ReplayProducer {
                    scope: ReplayScope::Profile,
                    protocol_id: crate::model::ProtocolId::new("responses").unwrap(),
                    profile_identity: Some(ProfileIdentity::new("test").unwrap()),
                    route_identity: None,
                },
                json!({"type":"reasoning", "id":"rs_history", "encrypted_content":"opaque", "summary":[]}),
            )),
            progress_update: false,
        }],
    });
    let mut agent = active_epoch_agent(history.clone());
    let mut turn = AgentTurnContext::default();
    let tools = active_epoch_tools();
    for protocol in [
        ApiProtocol::Responses,
        ApiProtocol::Anthropic,
        ApiProtocol::Completions,
        ApiProtocol::Responses,
    ] {
        install_active_epoch_route(&mut agent, protocol);
        let preview = turn
            .preview(&agent, protocol, &tools)
            .expect("history serializes and origin attribution matches on the target protocol");
        assert!(matches!(preview.transition, ActiveEpochTransition::Cold));
        assert!(!preview.epoch.observation.units.is_empty());
        turn.commit_active_epoch(preview);
        assert_eq!(agent.history_for_test(), history);
        assert!(
            agent
                .session_token_usage()
                .expect("target request budget")
                .input_tokens
                > 0
        );
    }
}

#[test]
fn active_epoch_appends_complete_groups_for_both_protocols() {
    for protocol in [ApiProtocol::Responses, ApiProtocol::Completions] {
        let tools = active_epoch_tools();
        let mut agent = active_epoch_agent(vec![HistoryItem::user("seed")]);
        let mut turn = AgentTurnContext::default();
        install_active_epoch_route(&mut agent, protocol);
        let cold = agent
            .preview_active_epoch(protocol, &[], &tools)
            .expect("cold preview");
        assert!(matches!(cold.transition, ActiveEpochTransition::Cold));
        let cold_units = cold.epoch.observation.units.clone();
        let cold_cacheable_prefix = cold.build.budget.plan_cacheable_prefix_tokens;
        turn.commit_active_epoch(cold);

        append_active_epoch_history(&mut agent, active_epoch_history_with_complete_tool_group());
        let append = turn
            .preview(&agent, protocol, &tools)
            .expect("complete tool group appends");
        assert!(matches!(
            append.transition,
            ActiveEpochTransition::Append { added } if added > 0
        ));
        assert_eq!(
            &append.epoch.observation.units[..cold_units.len()],
            cold_units.as_slice(),
            "{protocol:?} preserves the exact provider-unit prefix"
        );
        let prefix_len = turn
            .active_epoch
            .as_ref()
            .expect("committed epoch")
            .committed_plan
            .segments
            .len();
        assert!(
            append.epoch.committed_plan.segments[..prefix_len]
                .iter()
                .all(|segment| segment.stability
                    == crate::agent::request_builder::prompt_plan::PromptSegmentStability::Stable)
        );
        assert!(
            append.epoch.committed_plan.segments[prefix_len..]
                .iter()
                .all(|segment| {
                    segment.stability
                    == crate::agent::request_builder::prompt_plan::PromptSegmentStability::Volatile
                })
        );
        assert!(
            append.build.budget.plan_cacheable_prefix_tokens > cold_cacheable_prefix,
            "{protocol:?} has a cacheable prefix after append"
        );
        turn.commit_active_epoch(append);

        assert!(matches!(
            agent
                .prepare_active_epoch(protocol, &turn, &tools)
                .expect("repeat preparation"),
            ActiveEpochPreparation::ColdRequired(ColdRequiredReason::UnsupportedAppendShape)
        ));
    }
}

#[test]
fn active_epoch_preserves_fast_mode_after_child_request_preparation() {
    use crate::agent::model_request::model_request_from_prompt_plan;

    let protocol = ApiProtocol::Responses;
    let catalog = crate::model::RuntimeConfig::from_toml(
        r#"active_provider = "test"
[providers.test]
protocol = "responses"
default_model = "gpt-test"
[providers.test.auth]
type = "none"
[providers.test.endpoints]
base_url = "https://test.example.invalid/v1"
[providers.test.models.gpt-test.capabilities]
tools = true
parallel_tool_calls = true
service_tier = true
[providers.test.models.deepseek-flash.capabilities]
tools = true
"#,
    )
    .unwrap()
    .resolve(&crate::model::ProtocolRegistry::builtins())
    .unwrap();
    let route = Arc::new(catalog.route("test", "gpt-test").unwrap().clone());
    let mut parent = active_epoch_agent(vec![HistoryItem::user("seed")]);
    let mut turn = AgentTurnContext::default();
    parent.set_resolved_runtime_catalog(Some(catalog));
    parent.set_model_route_authority(ModelRoute::new("test", "gpt-test"), route.clone());
    parent.set_fast_mode(crate::session::fast_mode::FastMode::load(
        "letcode.toml",
        true,
    ));
    let tools = active_epoch_tools();
    let observe = |agent: &Agent, preview: &ActiveEpochPreview| {
        let input = model_request_from_prompt_plan(
            &route,
            &agent.active_model_metadata(),
            &preview.build.prompt_plan,
            &tools,
        )
        .unwrap();
        let request = ModelRuntime::prepare(&route, &input, None, None, None).unwrap();
        let inspection = request.inspection();
        let shape: Value = serde_json::from_slice(&inspection.request_shape).unwrap();
        assert_eq!(shape["service_tier"], "priority");
        crate::agent::model_request::observe_prepared_model_request(
            inspection,
            &preview.build.prompt_plan,
        )
        .unwrap()
    };
    let first = parent.preview_active_epoch(protocol, &[], &tools).unwrap();
    let observation = observe(&parent, &first);
    turn.commit_resolved_active_epoch(first, observation)
        .unwrap();

    let mut child = AgentFactory::create_child(&parent, &AgentTemplate::explorer());
    child.set_model("deepseek-flash");
    assert!(child.prepare_fast_mode_for_request().unwrap());
    assert!(!child.fast_mode_enabled());
    append_active_epoch_history(&mut parent, active_epoch_history_with_complete_tool_group());

    let ActiveEpochPreparation::Warm(append) = parent
        .prepare_active_epoch(protocol, &turn, &tools)
        .unwrap()
    else {
        panic!("complete tool group must preserve the active epoch");
    };
    let observation = observe(&parent, &append);
    turn.commit_resolved_active_epoch(append, observation)
        .unwrap();
    assert!(parent.fast_mode_enabled());
}

#[test]
fn active_epoch_warm_append_survives_dynamic_output_auto_clamping() {
    use crate::agent::model_request::model_request_from_prompt_plan;

    let cases = [
        ("completions", ApiProtocol::Completions, "qwen4-35b-a3b"),
        ("responses", ApiProtocol::Responses, "gpt-test"),
        ("anthropic", ApiProtocol::Anthropic, "claude-test"),
        ("google", ApiProtocol::Google, "gemini-test"),
    ];

    for (protocol_name, protocol, model_name) in cases {
        let toml = format!(
            r#"active_provider = "test"
[providers.test]
protocol = "{protocol_name}"
default_model = "{model_name}"
[providers.test.auth]
type = "none"
[providers.test.endpoints]
base_url = "https://test.example.invalid/v1"
[providers.test.models."{model_name}"]
context_window = 524288
output_limit = 524280
output_auto = true
[providers.test.models."{model_name}".capabilities]
tools = true
"#
        );
        let catalog = crate::model::RuntimeConfig::from_toml(&toml)
            .unwrap()
            .resolve(&crate::model::ProtocolRegistry::builtins())
            .unwrap();
        let route = Arc::new(catalog.route("test", model_name).unwrap().clone());
        let mut agent = active_epoch_agent(vec![HistoryItem::user("seed")]);
        let mut turn = AgentTurnContext::default();
        agent.set_model(model_name);
        agent.set_model_catalog(HashMap::from([(
            model_name.to_string(),
            ModelRequestMetadata {
                context_window: Some(524_288),
                output_limit: Some(524_280),
                max_output_tokens: Some(524_280),
                output_auto: true,
                supports_tools: true,
                ..Default::default()
            },
        )]));
        agent.set_resolved_runtime_catalog(Some(catalog));
        agent.set_model_route_authority(ModelRoute::new("test", model_name), route.clone());
        let tools = active_epoch_tools();

        let prepare_and_inspect = |agent: &Agent, preview: &ActiveEpochPreview| {
            let input = model_request_from_prompt_plan(
                &route,
                &agent.active_model_metadata(),
                &preview.build.prompt_plan,
                &tools,
            )
            .unwrap();
            let request = ModelRuntime::prepare(&route, &input, None, None, None).unwrap();
            let body: Value = serde_json::from_slice(&request.wire_for_test().body).unwrap();
            let wire_output_limit = match protocol_name {
                "completions" => body["max_completion_tokens"]
                    .as_u64()
                    .or_else(|| body["max_tokens"].as_u64()),
                "responses" => body["max_output_tokens"].as_u64(),
                "anthropic" => body["max_tokens"].as_u64(),
                "google" => body["generationConfig"]["maxOutputTokens"].as_u64(),
                _ => unreachable!(),
            };
            let inspection = request.inspection();
            let observation = crate::agent::model_request::observe_prepared_model_request(
                inspection,
                &preview.build.prompt_plan,
            )
            .unwrap();
            (wire_output_limit, observation)
        };

        let first = agent.preview_active_epoch(protocol, &[], &tools).unwrap();
        let (first_limit, first_observation) = prepare_and_inspect(&agent, &first);
        turn.commit_resolved_active_epoch(first, first_observation.clone())
            .unwrap();

        append_active_epoch_history(&mut agent, active_epoch_history_with_complete_tool_group());

        let ActiveEpochPreparation::Warm(append) =
            agent.prepare_active_epoch(protocol, &turn, &tools).unwrap()
        else {
            panic!("{protocol_name}: complete tool group must preserve the active epoch");
        };
        let (second_limit, second_observation) = prepare_and_inspect(&agent, &append);

        assert!(
            second_limit.unwrap() < first_limit.unwrap(),
            "{protocol_name}: output_auto should clamp max output tokens as input grows ({first_limit:?} -> {second_limit:?})"
        );
        assert_eq!(
            second_observation.cohort.request_shape_digest,
            first_observation.cohort.request_shape_digest,
            "{protocol_name}: dynamic output limit change must not alter request_shape_digest"
        );
        turn.commit_resolved_active_epoch(append, second_observation)
            .expect("warm append must succeed when only dynamic output limit changes");
    }
}

#[test]
fn active_epoch_rejects_non_append_changes_without_advancing() {
    let tools = active_epoch_tools();
    for mutation in ["mutated", "truncated"] {
        let mut agent = active_epoch_agent(vec![HistoryItem::user("seed")]);
        let mut turn = AgentTurnContext::default();
        let preview = agent
            .preview_active_epoch(ApiProtocol::Responses, &[], &tools)
            .expect("cold preview");
        turn.commit_active_epoch(preview);
        let before = turn.active_epoch.clone();
        for frame in agent.runtime_snapshot.frames.iter_mut() {
            if frame.visibility == FrameVisibility::Active && frame.protocol.is_some() {
                if mutation == "mutated" {
                    frame.protocol = Some(ProtocolFrameItem::UserMessage {
                        content: crate::projection::user_content::UserMessageContent::new(
                            "changed",
                            Vec::new(),
                        ),
                    });
                } else {
                    frame.protocol = None;
                }
                break;
            }
        }
        assert!(matches!(
            agent
                .prepare_active_epoch(ApiProtocol::Responses, &turn, &tools)
                .expect("non-append mutation requires cold planning"),
            ActiveEpochPreparation::ColdRequired(_)
        ));
        assert_eq!(turn.active_epoch, before);
    }

    let mut agent = active_epoch_agent(vec![HistoryItem::user("seed")]);
    let mut turn = AgentTurnContext::default();
    let preview = agent
        .preview_active_epoch(ApiProtocol::Responses, &[], &tools)
        .expect("cold preview");
    turn.commit_active_epoch(preview);
    let before = turn.active_epoch.clone();
    assert!(
        agent
            .append_history_item(HistoryItem::ToolOutput {
                call_id: "orphan".into(),
                output_json: "{}".into(),
                attachments: Vec::new(),
            })
            .is_err()
    );
    assert_eq!(turn.active_epoch, before);

    let mut agent = active_epoch_agent(vec![HistoryItem::user("seed")]);
    let mut turn = AgentTurnContext::default();
    let preview = agent
        .preview_active_epoch(ApiProtocol::Responses, &[], &tools)
        .expect("cold preview");
    turn.commit_active_epoch(preview);
    agent
        .append_history_item(HistoryItem::AssistantTurn {
            parts: vec![AssistantPart::ToolCall(
                crate::projection::protocol_frames::ProtocolToolCall {
                    call_id: "call-1".into(),
                    name: "lookup".into(),
                    arguments_json: "{}".into(),
                },
            )],
        })
        .expect("assistant tool call opens a valid group");
    assert!(matches!(
        agent
            .prepare_active_epoch(ApiProtocol::Responses, &turn, &tools)
            .expect("incomplete suffix requires cold planning"),
        ActiveEpochPreparation::ColdRequired(ColdRequiredReason::SuffixValidationFailed)
    ));
}

#[tokio::test]
async fn active_epoch_cold_rebuilds_on_provider_identity_changes() {
    let tools = active_epoch_tools();
    let mut agent = active_epoch_agent(vec![HistoryItem::user("seed")]);
    let mut turn = AgentTurnContext::default();
    let mut prelude = vec![PromptMessage::developer("kernel")];
    let initial = agent
        .preview_active_epoch(ApiProtocol::Responses, &prelude, &tools)
        .expect("initial preview");
    turn.commit_active_epoch(initial);

    let protocol = agent
        .preview_active_epoch(ApiProtocol::Completions, &prelude, &tools)
        .expect("protocol change rebuilds cold");
    assert!(matches!(protocol.transition, ActiveEpochTransition::Cold));
    turn.commit_active_epoch(protocol);

    let mut changed_tools = tools.clone();
    changed_tools[0].parameters = json!({
        "type": "object",
        "properties": {"key": {"type": "string"}, "limit": {"type": "integer"}}
    });
    let shape = agent
        .preview_active_epoch(ApiProtocol::Completions, &prelude, &changed_tools)
        .expect("tool schema change rebuilds cold");
    assert!(matches!(shape.transition, ActiveEpochTransition::Cold));
    turn.commit_active_epoch(shape);

    prelude.push(PromptMessage::developer("changed kernel"));
    let kernel = agent
        .preview_active_epoch(ApiProtocol::Completions, &prelude, &changed_tools)
        .expect("kernel change rebuilds cold");
    assert!(matches!(kernel.transition, ActiveEpochTransition::Cold));
    turn.commit_active_epoch(kernel);

    for protocol in [
        ApiProtocol::Responses,
        ApiProtocol::Completions,
        ApiProtocol::Anthropic,
        ApiProtocol::Google,
    ] {
        let mut agent = active_epoch_agent(vec![HistoryItem::user("seed")]);
        let mut turn = AgentTurnContext::default();
        install_active_epoch_route(&mut agent, protocol);
        let route = agent.resolved_model_route().unwrap().clone();
        let mut previous_budget: Option<crate::agent::request_builder::BudgetReport> = None;
        for catalog in [&tools[..], &[], &tools[..], &changed_tools[..]] {
            if previous_budget.is_some() {
                assert!(matches!(
                    agent
                        .prepare_active_epoch(protocol, &turn, catalog)
                        .unwrap(),
                    ActiveEpochPreparation::ColdRequired(
                        ColdRequiredReason::ToolDefinitionsChanged
                    )
                ));
            }
            let prepared = crate::agent::compaction::prepare_request_build(
                &mut agent,
                protocol,
                &turn,
                catalog,
                &mut |_| std::future::ready(Ok(())),
            )
            .await
            .unwrap();
            assert!(matches!(
                prepared.epoch_preview.transition,
                ActiveEpochTransition::Cold
            ));
            assert_eq!(
                prepared.build.budget,
                agent
                    .preview_active_epoch(protocol, &[], catalog)
                    .unwrap()
                    .build
                    .budget
            );
            if let Some(previous) = previous_budget {
                assert_ne!(
                    prepared.build.budget.estimated_tools_tokens,
                    previous.estimated_tools_tokens
                );
                assert_ne!(
                    prepared.build.budget.input_budget_tokens,
                    previous.input_budget_tokens
                );
            }
            let observe = |agent: &Agent, preview: &ActiveEpochPreview| {
                let request = crate::agent::model_request::model_request_from_prompt_plan(
                    &route,
                    &agent.active_model_metadata(),
                    &preview.build.prompt_plan,
                    catalog,
                )
                .unwrap();
                let request = ModelRuntime::prepare(&route, &request, None, None, None).unwrap();
                let inspection = request.inspection();
                crate::agent::model_request::observe_prepared_model_request(
                    inspection,
                    &preview.build.prompt_plan,
                )
                .unwrap()
            };
            let observation = observe(&agent, &prepared.epoch_preview);
            previous_budget = Some(prepared.build.budget);
            turn.commit_resolved_active_epoch(prepared.epoch_preview, observation)
                .unwrap();
            agent
                .append_history_item(HistoryItem::user("next"))
                .unwrap();
            let ActiveEpochPreparation::Warm(warm) = agent
                .prepare_active_epoch(protocol, &turn, catalog)
                .unwrap()
            else {
                panic!("unchanged tools must preserve the active epoch");
            };
            let observation = observe(&agent, &warm);
            let before = turn.active_epoch.clone();
            let mut changed_shape = observation.clone();
            changed_shape.cohort.request_shape_digest.push('x');
            assert!(
                turn.commit_resolved_active_epoch(warm.clone(), changed_shape)
                    .is_err()
            );
            assert_eq!(turn.active_epoch, before);
            turn.commit_resolved_active_epoch(warm, observation)
                .unwrap();
            agent
                .append_history_item(HistoryItem::user("next"))
                .unwrap();
        }
    }
}

#[test]
fn image_usage_matches_cold_warm_and_provider_anchored_projections() {
    for supports_images in [false, true] {
        let mut agent = active_epoch_agent(vec![HistoryItem::user("seed")]);
        let mut turn = AgentTurnContext::default();
        agent.set_model_catalog(HashMap::from([(
            agent.model().to_string(),
            ModelRequestMetadata {
                context_window: Some(64_000),
                supports_tools: true,
                supports_input_images: supports_images,
                ..Default::default()
            },
        )]));
        install_active_epoch_image_route(&mut agent, ApiProtocol::Responses, supports_images);
        let tools = active_epoch_tools();
        let cold = agent
            .preview_active_epoch(ApiProtocol::Responses, &[], &tools)
            .unwrap();
        turn.commit_active_epoch(cold);
        agent.install_provider_usage_anchor(provider_usage(100));
        let image = crate::projection::user_content::UserAttachment::from_bytes(
            "frame.png",
            "image/png",
            b"image bytes",
        );
        let mut history = active_epoch_history_with_complete_tool_group();
        if let HistoryItem::ToolOutput { attachments, .. } = &mut history[2] {
            attachments.push(image.clone());
        }
        history.push(HistoryItem::user_content(UserMessageContent::new(
            "look",
            vec![image.clone()],
        )));
        append_active_epoch_history(&mut agent, history.clone());

        let warm = match agent
            .prepare_active_epoch(ApiProtocol::Responses, &turn, &tools)
            .unwrap()
        {
            ActiveEpochPreparation::Warm(warm) => warm,
            ActiveEpochPreparation::ColdRequired(reason) => {
                panic!("image suffix requires cold planning: {reason:?}")
            }
        };
        let cold = agent
            .preview_active_epoch(ApiProtocol::Responses, &[], &tools)
            .unwrap();
        assert_eq!(
            warm.build.budget.estimated_request_tokens,
            cold.build.budget.estimated_request_tokens
        );
        assert_eq!(
            warm.build
                .prompt_plan
                .segments
                .iter()
                .map(|segment| &segment.content)
                .collect::<Vec<_>>(),
            cold.build
                .prompt_plan
                .segments
                .iter()
                .map(|segment| &segment.content)
                .collect::<Vec<_>>(),
        );

        let mut expected_suffix = history[1..].to_vec();
        if !supports_images {
            if let HistoryItem::ToolOutput {
                output_json,
                attachments,
                ..
            } = &mut expected_suffix[1]
            {
                output_json.push_str(&format!("\n{}", image.placeholder_summary()));
                attachments.clear();
            }
            *expected_suffix.last_mut().unwrap() =
                HistoryItem::user_content(UserMessageContent::from_parts(vec![
                    crate::projection::user_content::UserMessagePart::Text {
                        text: "look".into(),
                    },
                    crate::projection::user_content::UserMessagePart::Text {
                        text: image.placeholder_summary(),
                    },
                ]));
        }
        let expected_tokens = expected_suffix
            .iter()
            .map(estimate_trailing_history_item_tokens)
            .sum::<u64>();
        assert_eq!(
            agent.projected_token_usage().unwrap().used_tokens,
            100 + expected_tokens
        );
        assert_eq!(agent.history_for_test(), history);
    }
}

#[test]
fn skill_tool_output_appends_to_the_previous_request_prefix() {
    let tools = active_epoch_tools();
    let mut agent = active_epoch_agent(vec![HistoryItem::user("seed")]);
    let mut turn = AgentTurnContext::default();
    install_active_epoch_route(&mut agent, ApiProtocol::Responses);
    let cold = agent
        .preview_active_epoch(ApiProtocol::Responses, &[], &tools)
        .expect("initial cold preview");
    turn.commit_active_epoch(cold);

    let skill_content = "review instructions from rust-audit";
    agent
        .append_history_item(HistoryItem::AssistantTurn {
            parts: vec![AssistantPart::ToolCall(HistoryToolCall {
                call_id: "skill-call-1".into(),
                name: "skill".into(),
                arguments_json: r#"{\"name\":\"rust-audit\"}"#.into(),
            })],
        })
        .expect("skill call frame appends");
    agent
        .append_history_item(HistoryItem::ToolOutput {
            call_id: "skill-call-1".into(),
            output_json: serde_json::to_string(&crate::tool::ToolResult::ok(
                "skill",
                json!({
                    "name": "rust-audit",
                    "content": skill_content,
                }),
            ))
            .expect("skill output serializes"),
            attachments: Vec::new(),
        })
        .expect("skill output frame appends");

    let next = turn
        .preview(&agent, ApiProtocol::Responses, &tools)
        .expect("the skill call and its output append together");
    assert!(matches!(
        next.transition,
        ActiveEpochTransition::Append { .. }
    ));
    let material: Vec<_> = next
        .build
        .prompt_plan
        .segments
        .iter()
        .filter(|segment| segment.text.contains(skill_content))
        .collect();
    assert_eq!(material.len(), 1);
    assert!(matches!(
        material[0].role,
        crate::agent::request_builder::prompt_plan::PromptSegmentRole::Tool
    ));
}

#[test]
fn active_epoch_falls_back_cold_when_suffix_requires_history_reselection() {
    let tools = active_epoch_tools();
    let mut agent = active_epoch_agent(vec![HistoryItem::user("seed")]);
    let mut turn = AgentTurnContext::default();
    agent.set_model_catalog(HashMap::from([(
        agent.model().to_string(),
        ModelRequestMetadata {
            context_window: Some(1_500),
            max_output_tokens: Some(128),
            supports_tools: true,
            ..ModelRequestMetadata::default()
        },
    )]));
    let preview = agent
        .preview_active_epoch(ApiProtocol::Responses, &[], &tools)
        .expect("initial cold preview");
    turn.commit_active_epoch(preview);
    agent
        .append_history_item(HistoryItem::assistant("x".repeat(12_000)))
        .expect("append oversized protected suffix");
    assert!(matches!(
        agent
            .prepare_active_epoch(ApiProtocol::Responses, &turn, &tools)
            .expect("oversized warm suffix requires cold planning"),
        ActiveEpochPreparation::ColdRequired(ColdRequiredReason::BudgetRequiresColdPlan)
    ));
}

#[test]
fn active_epoch_resets_at_lifecycle_boundaries() {
    let tools = active_epoch_tools();
    let mut agent = active_epoch_agent(vec![HistoryItem::user("seed")]);
    let protocol = ApiProtocol::Responses;
    let mut first = AgentTurnContext::default();
    first.commit_active_epoch(first.preview(&agent, protocol, &tools).unwrap());
    agent.begin_turn(|_| Ok(())).unwrap();
    assert!(matches!(
        agent
            .prepare_active_epoch(protocol, &first, &tools)
            .unwrap(),
        ActiveEpochPreparation::ColdRequired(
            ColdRequiredReason::RequestProjectionChanged | ColdRequiredReason::TurnChanged
        )
    ));
    let mut next = AgentTurnContext::begin(&mut agent, UserMessageContent::default()).unwrap();
    assert!(matches!(
        agent.prepare_active_epoch(protocol, &next, &tools).unwrap(),
        ActiveEpochPreparation::ColdRequired(ColdRequiredReason::NoActiveEpoch)
    ));
    let preview = next.preview(&agent, protocol, &tools).unwrap();
    assert!(matches!(preview.transition, ActiveEpochTransition::Cold));
    next.commit_active_epoch(preview);
    agent
        .restore_runtime_snapshot(agent.runtime_snapshot.clone())
        .unwrap();
    assert!(matches!(
        next.preview(&agent, protocol, &tools).unwrap().transition,
        ActiveEpochTransition::Cold
    ));
}

fn runtime_frames_for_history(history: &[HistoryItem]) -> Vec<RuntimeFrame> {
    crate::projection::protocol_frames::history_items_to_frames(history)
        .iter()
        .enumerate()
        .map(|(ordinal, frame)| runtime_frame_from_protocol_frame(frame, ordinal as u32, false))
        .collect()
}

fn runtime_snapshot_for_history(
    branch_id: impl Into<String>,
    history: &[HistoryItem],
) -> RuntimeSnapshot {
    let mut snapshot = RuntimeSnapshot::new(branch_id);
    snapshot.frames = runtime_frames_for_history(history);
    snapshot
}

fn transcript_record(sequence: u64, event: TranscriptEvent) -> TranscriptRecord {
    TranscriptRecord {
        session_id: "s".into(),
        sequence,
        timestamp_ms: 0,
        context_branch_id: None,
        event,
    }
}

fn phase2_pressure_agent(protocol: ApiProtocol) -> Agent {
    let mut agent = Agent::new("m1", 4, 4);
    agent.set_default_protocol(protocol);
    agent.set_model_catalog(HashMap::from([(
        "m1".into(),
        ModelRequestMetadata {
            context_window: Some(10_000),
            effective_input_limit_tokens: Some(8_000),
            max_output_tokens: Some(128),
            supports_tools: false,
            supports_reasoning: false,
            ..Default::default()
        },
    )]));
    let history = vec![
        HistoryItem::user("historical request ".repeat(700)),
        HistoryItem::assistant("historical reply ".repeat(700)),
    ];
    agent
        .replace_history(history.clone())
        .expect("complete history");
    agent.runtime_snapshot = runtime_snapshot_for_history("main", &history);
    agent
        .adopt_snapshot_as_history_seed()
        .expect("seeded protocol frames match the runtime snapshot");
    agent
}

#[tokio::test]
async fn phase2_pressure_rejects_incomplete_tool_group_before_summary_callback() {
    let mut agent = phase2_pressure_agent(ApiProtocol::Responses);
    let protected_start = agent.history_for_test().len();
    let prelude = agent.prepare_turn_prelude();
    agent.turn.current_turn_start_index = Some(protected_start);
    agent
        .append_history_item(HistoryItem::user("current user"))
        .expect("current message appends");
    agent
        .append_history_item(HistoryItem::AssistantTurn {
            parts: vec![AssistantPart::ToolCall(HistoryToolCall {
                call_id: "pending".into(),
                name: "fs__read".into(),
                arguments_json: "{}".into(),
            })],
        })
        .expect("incomplete current tool group is representable");
    let history = agent.history_for_test();
    let mut events = Vec::new();
    let mut turn = AgentTurnContext {
        prelude,
        protected_start_index: protected_start,
        ..Default::default()
    };
    let tools = agent.tool_definitions();
    let result = protocol_stream::prepare_canonical_protocol_stream_request_for_test(
        &mut agent,
        ApiProtocol::Responses,
        &mut turn,
        &tools,
        &mut |event| {
            events.push(event);
            std::future::ready(Ok(()))
        },
    )
    .await;
    let Err(error) = result else {
        panic!("incomplete groups cannot be summarized under pressure");
    };
    assert!(
        error.to_string().contains("dangling assistant tool calls"),
        "unexpected pressure rejection: {error:#}"
    );
    assert_eq!(agent.history_for_test(), history, "group remains intact");
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, AgentEvent::ContextCompacted(_)))
            .count(),
        0
    );
}

#[test]
fn helper_agents_allow_one_iteration_plus_semantic_recovery_attempts() {
    let mut agent = Agent::new("m1", 4, 4);
    let mut retry = test_retry_config();
    retry.max_recovery_attempts = 2;
    agent.set_retry_config(retry);

    assert_eq!(agent.helper_max_iterations(), Some(3));
    assert_eq!(agent.session_title_agent().max_iterations_limit(), Some(3));
}

fn test_retry_config() -> RetryConfig {
    RetryConfig {
        enabled: true,
        max_attempts: 3,
        max_recovery_attempts: 3,
        initial_delay_secs: 1,
        exponential_backoff: true,
        backoff_multiplier: 2.0,
        jitter_secs: 0,
    }
}

fn test_tool_call(name: &str, arguments_json: &str) -> HistoryToolCall {
    HistoryToolCall {
        call_id: format!("call-{name}"),
        name: name.into(),
        arguments_json: arguments_json.into(),
    }
}

fn test_execution_record(tool_name: &str, output: ToolResult) -> ToolExecutionRecord {
    ToolExecutionRecord {
        args_json_bytes: 0,
        duration: None,
        history_output: None,
        call_id: format!("call-{tool_name}"),
        tool_name: tool_name.into(),
        permission_class: crate::tool::ToolPermissionClass::Read,
        status: ToolExecutionStatus::Executed,
        rejection: None,
        output,
        effects: ToolEffects {
            kind: ToolEffectKind::Read,
            primary_path: None,
            edited_paths: vec![],
            command: None,
        },
    }
}

struct ParallelCountingReadTool {
    name: &'static str,
    active: Arc<AtomicUsize>,
    max_active: Arc<AtomicUsize>,
}

#[async_trait]
impl ToolHandler for ParallelCountingReadTool {
    fn name(&self) -> &str {
        self.name
    }

    fn description(&self) -> &str {
        "parallel counting read test tool"
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {},
            "required": [],
            "additionalProperties": false
        })
    }

    fn permission_class(&self) -> crate::tool::ToolPermissionClass {
        crate::tool::ToolPermissionClass::Read
    }

    fn parallelism(&self) -> ToolParallelism {
        ToolParallelism::Parallel
    }

    async fn execute(&self, _args: Value) -> Result<Value> {
        let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
        self.max_active.fetch_max(active, Ordering::SeqCst);
        tokio::task::yield_now().await;
        self.active.fetch_sub(1, Ordering::SeqCst);
        Ok(json!({"name": self.name}))
    }
}

struct DelayedParallelReadTool {
    started: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
}

#[async_trait]
impl ToolHandler for DelayedParallelReadTool {
    fn name(&self) -> &str {
        "test__delayed_parallel"
    }

    fn description(&self) -> &str {
        "delayed parallel read test tool"
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {},
            "required": [],
            "additionalProperties": false
        })
    }

    fn permission_class(&self) -> crate::tool::ToolPermissionClass {
        crate::tool::ToolPermissionClass::Read
    }

    fn parallelism(&self) -> ToolParallelism {
        ToolParallelism::Parallel
    }

    async fn execute(&self, _args: Value) -> Result<Value> {
        self.started.notify_one();
        self.release.notified().await;
        Ok(json!({"started": true}))
    }
}

struct ExclusiveReadTool {
    name: &'static str,
    active: Arc<AtomicUsize>,
    max_active: Arc<AtomicUsize>,
}

#[async_trait]
impl ToolHandler for ExclusiveReadTool {
    fn name(&self) -> &str {
        self.name
    }

    fn description(&self) -> &str {
        "exclusive read test tool"
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {},
            "required": [],
            "additionalProperties": false
        })
    }

    fn permission_class(&self) -> crate::tool::ToolPermissionClass {
        crate::tool::ToolPermissionClass::Read
    }

    fn parallelism(&self) -> ToolParallelism {
        ToolParallelism::Exclusive
    }

    async fn execute(&self, _args: Value) -> Result<Value> {
        let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
        self.max_active.fetch_max(active, Ordering::SeqCst);
        tokio::task::yield_now().await;
        self.active.fetch_sub(1, Ordering::SeqCst);
        Ok(json!({"name": self.name}))
    }
}

struct ReplayGuardTool(Arc<AtomicUsize>);

#[async_trait]
impl ToolHandler for ReplayGuardTool {
    fn name(&self) -> &str {
        "test__replay_guard"
    }

    fn description(&self) -> &str {
        "counts executions"
    }

    fn parameters(&self) -> Value {
        json!({"type": "object", "properties": {}, "additionalProperties": false})
    }

    async fn execute(&self, _args: Value) -> Result<Value> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(json!({"executed": true}))
    }
}

fn large_tool_output_json(field: &str) -> String {
    json!({field: "line ".repeat((COMPACTION_TOOL_OUTPUT_CHAR_CAP + 500) / 5)}).to_string()
}

#[test]
fn protocol_prefix_digest_is_stable_for_identical_frames_and_sensitive_to_change() {
    let item = |text: &str| {
        crate::projection::protocol_frames::ProtocolItem::context_summary(text.to_string())
    };
    let frames = |texts: &[&str]| {
        texts
            .iter()
            .map(|&t| crate::projection::protocol_frames::ProtocolFrame::derived(item(t)))
            .collect::<Vec<_>>()
    };
    let d1 = protocol_prefix_digest(&frames(&["alpha", "beta"]));
    let d2 = protocol_prefix_digest(&frames(&["alpha", "beta"]));
    let d3 = protocol_prefix_digest(&frames(&["alpha", "gamma"]));
    assert_eq!(d1, d2, "identical history must produce a stable digest");
    assert_ne!(d1, d3, "content change must change the digest");

    let mk = |n: usize| {
        crate::projection::protocol_frames::ProtocolFrame::derived(
            crate::projection::protocol_frames::ProtocolItem::ToolOutput {
                call_id: "c1".into(),
                output_json: "x".repeat(n),
                attachments: Vec::new(),
            },
        )
    };
    assert_ne!(
        protocol_prefix_digest(&[mk(200)]),
        protocol_prefix_digest(&[mk(300)]),
        "length change must change the digest"
    );
}

struct StaticSubagentDelegate {
    result: ToolResult,
}

struct RecordingControlDelegate {
    calls: Arc<Mutex<Vec<String>>>,
}

struct CapturingSubagentDelegate {
    result: ToolResult,
    explorer_tasks: Arc<std::sync::Mutex<Vec<String>>>,
    fixer_tasks: Arc<std::sync::Mutex<Vec<String>>>,
}

impl SubagentDelegate for StaticSubagentDelegate {
    fn run_named(
        &self,
        _parent: &Agent,
        _agent_name: &str,
        _invocation: SubagentInvocation,
    ) -> Pin<Box<dyn Future<Output = Result<ToolResult>> + Send>> {
        let result = self.result.clone();
        Box::pin(async move { Ok(result) })
    }
}

impl SubagentDelegate for RecordingControlDelegate {
    fn run_named(
        &self,
        _parent: &Agent,
        agent_name: &str,
        _invocation: SubagentInvocation,
    ) -> Pin<Box<dyn Future<Output = Result<ToolResult>> + Send>> {
        let calls = Arc::clone(&self.calls);
        let agent_name = agent_name.to_string();
        Box::pin(async move {
            calls.lock().expect("calls lock").push(agent_name);
            Ok(ToolResult::ok("agent__explore", json!({"ok": true})))
        })
    }

    fn control(
        &self,
        command: crate::tool::ToolSubagentControl,
    ) -> Pin<Box<dyn Future<Output = Result<ToolResult>> + Send>> {
        let tool_name = command.name();
        let calls = Arc::clone(&self.calls);
        let tool_name = tool_name.to_string();
        Box::pin(async move {
            calls.lock().expect("calls lock").push(tool_name.clone());
            Ok(ToolResult::ok(tool_name, json!({"ok": true})))
        })
    }
}

impl SubagentDelegate for CapturingSubagentDelegate {
    fn run_named(
        &self,
        _parent: &Agent,
        agent_name: &str,
        invocation: SubagentInvocation,
    ) -> Pin<Box<dyn Future<Output = Result<ToolResult>> + Send>> {
        match agent_name {
            "fixer" => self
                .fixer_tasks
                .lock()
                .expect("fixer capture lock")
                .push(invocation.prompt),
            _ => self
                .explorer_tasks
                .lock()
                .expect("explorer capture lock")
                .push(invocation.prompt),
        }
        let result = self.result.clone();
        Box::pin(async move { Ok(result) })
    }
}

struct OverlapSubagentDelegate {
    active: Arc<AtomicUsize>,
    max_active: Arc<AtomicUsize>,
    started: Arc<Mutex<Vec<String>>>,
    completion_gate: Option<Arc<tokio::sync::Notify>>,
}

struct PollCountingSubagentDelegate {
    polls: Arc<AtomicUsize>,
}

struct CountingSubagentDelegate {
    active: Arc<AtomicUsize>,
    max_active: Arc<AtomicUsize>,
}

impl SubagentDelegate for CountingSubagentDelegate {
    fn run_named(
        &self,
        _parent: &Agent,
        agent_name: &str,
        _invocation: SubagentInvocation,
    ) -> Pin<Box<dyn Future<Output = Result<ToolResult>> + Send>> {
        let active = Arc::clone(&self.active);
        let max_active = Arc::clone(&self.max_active);
        let agent_name = agent_name.to_string();
        Box::pin(async move {
            let current = active.fetch_add(1, Ordering::SeqCst) + 1;
            max_active.fetch_max(current, Ordering::SeqCst);
            tokio::task::yield_now().await;
            active.fetch_sub(1, Ordering::SeqCst);
            Ok(ToolResult::ok(
                format!("agent__{agent_name}"),
                json!({"ok": true}),
            ))
        })
    }
}

impl SubagentDelegate for PollCountingSubagentDelegate {
    fn run_named(
        &self,
        _parent: &Agent,
        agent_name: &str,
        _invocation: SubagentInvocation,
    ) -> Pin<Box<dyn Future<Output = Result<ToolResult>> + Send>> {
        let polls = Arc::clone(&self.polls);
        let agent_name = agent_name.to_string();
        Box::pin(async move {
            polls.fetch_add(1, Ordering::SeqCst);
            Ok(ToolResult::ok(
                format!("agent__{agent_name}"),
                json!({"ok": true}),
            ))
        })
    }
}

impl SubagentDelegate for OverlapSubagentDelegate {
    fn run_named(
        &self,
        _parent: &Agent,
        agent_name: &str,
        _invocation: SubagentInvocation,
    ) -> Pin<Box<dyn Future<Output = Result<ToolResult>> + Send>> {
        let active = Arc::clone(&self.active);
        let max_active = Arc::clone(&self.max_active);
        let started = Arc::clone(&self.started);
        let completion_gate = self.completion_gate.clone();
        let agent_name = agent_name.to_string();
        Box::pin(async move {
            let current = active.fetch_add(1, Ordering::SeqCst) + 1;
            max_active.fetch_max(current, Ordering::SeqCst);
            started
                .lock()
                .expect("started lock")
                .push(agent_name.clone());
            tokio::task::yield_now().await;
            if agent_name == "explorer"
                && let Some(gate) = completion_gate
            {
                gate.notified().await;
            }
            active.fetch_sub(1, Ordering::SeqCst);
            if agent_name == "oracle" {
                Ok(ToolResult::err("agent__oracle", "review failed"))
            } else {
                Ok(ToolResult::ok(
                    format!("agent__{agent_name}"),
                    json!({"ok": true}),
                ))
            }
        })
    }
}

fn static_delegate(result: ToolResult) -> Arc<dyn SubagentDelegate> {
    Arc::new(StaticSubagentDelegate { result })
}

#[test]
fn parent_with_delegate_advertises_subagent_control_tools() {
    let mut agent = test_agent();
    agent.set_subagent_delegate(static_delegate(ToolResult::ok(
        "agent__explore",
        json!({"status": "completed"}),
    )));

    let specs = agent.tool_definitions_for_test();
    for spec in specs
        .iter()
        .filter(|spec| is_subagent_tool_name(&spec.name))
    {
        let description = spec.parameters["properties"]["model"]["description"]
            .as_str()
            .expect("model description");
        assert!(description.contains("省略或传 null 使用默认路由"));
        assert!(description.contains("不能显式覆盖 model"));
    }
    let tools = specs.into_iter().map(|spec| spec.name).collect::<Vec<_>>();
    for name in [
        "agent__jobs",
        "agent__status",
        "agent__wait",
        "agent__cancel",
    ] {
        assert!(tools.iter().any(|tool| tool == name), "missing {name}");
    }
}

fn capturing_delegate(
    result: ToolResult,
) -> (
    Arc<dyn SubagentDelegate>,
    Arc<std::sync::Mutex<Vec<String>>>,
    Arc<std::sync::Mutex<Vec<String>>>,
) {
    let explorer_tasks = Arc::new(std::sync::Mutex::new(Vec::new()));
    let fixer_tasks = Arc::new(std::sync::Mutex::new(Vec::new()));
    (
        Arc::new(CapturingSubagentDelegate {
            result,
            explorer_tasks: Arc::clone(&explorer_tasks),
            fixer_tasks: Arc::clone(&fixer_tasks),
        }),
        explorer_tasks,
        fixer_tasks,
    )
}

#[test]
fn model_switch_uses_new_metadata_for_next_request_build() {
    let mut agent = Agent::new("m1", 1, 1);

    let mut catalog = HashMap::new();
    catalog.insert(
        "m1".to_string(),
        ModelRequestMetadata {
            context_window: Some(4096),
            max_output_tokens: Some(256),
            supports_tools: true,
            supports_reasoning: false,
            ..Default::default()
        },
    );
    catalog.insert(
        "m2".to_string(),
        ModelRequestMetadata {
            context_window: Some(128_000),
            max_output_tokens: Some(256),
            supports_tools: true,
            supports_reasoning: false,
            ..Default::default()
        },
    );
    agent.set_model_catalog(catalog);

    // Simulate first user message.
    agent
        .append_history_item(HistoryItem::user("hello"))
        .expect("history append succeeds");
    let history = agent.history_items();
    let b1 = build_test_request(TestRequestBuilderInput {
        model_id: agent.model(),
        model: agent.active_model_metadata(),
        prelude: &agent.prelude,
        history: &history,
        protected_start_index: history.len().saturating_sub(1),
        tools: &[],
    })
    .expect("request builds");
    assert_eq!(b1.budget.context_window_tokens, 4096);

    // Switch model and build again.
    agent.set_model("m2");
    let history = agent.history_items();
    let b2 = build_test_request(TestRequestBuilderInput {
        model_id: agent.model(),
        model: agent.active_model_metadata(),
        prelude: &agent.prelude,
        history: &history,
        protected_start_index: history.len().saturating_sub(1),
        tools: &[],
    })
    .expect("request builds");
    assert!(b2.budget.context_window_tokens > b1.budget.context_window_tokens);
}

#[test]
fn reasoning_effort_selection_is_scoped_to_each_model() {
    let mut agent = test_agent();
    agent.set_model_catalog(HashMap::from([
        (
            "m1".into(),
            ModelRequestMetadata {
                supports_reasoning: true,
                reasoning_effort: Some(ModelReasoningEffort::Medium),
                reasoning_efforts: vec![ModelReasoningEffort::Medium, ModelReasoningEffort::High],
                ..Default::default()
            },
        ),
        (
            "m2".into(),
            ModelRequestMetadata {
                supports_reasoning: true,
                reasoning_effort: Some(ModelReasoningEffort::Low),
                reasoning_efforts: vec![ModelReasoningEffort::Low, ModelReasoningEffort::High],
                ..Default::default()
            },
        ),
    ]));

    agent
        .set_reasoning_effort(ModelReasoningEffort::High)
        .expect("set first model effort");
    agent.set_model("m2");
    assert_eq!(agent.reasoning_effort(), Some(ModelReasoningEffort::Low));

    agent.set_model("m1");
    assert_eq!(agent.reasoning_effort(), Some(ModelReasoningEffort::High));
}

#[test]
fn live_append_preserves_history_content() {
    let mut agent = test_agent();
    agent
        .append_history_item(HistoryItem::user("hello"))
        .expect("user append");
    agent
        .append_history_item(HistoryItem::AssistantTurn {
            parts: vec![
                AssistantPart::Text {
                    text: "working".into(),
                },
                AssistantPart::ToolCall(test_tool_call("fs__read", r#"{"path":"src/main.rs"}"#)),
            ],
        })
        .expect("tool call append");
    agent
        .append_history_item(HistoryItem::ToolOutput {
            call_id: "call-fs__read".into(),
            output_json: r#"{"ok":true}"#.into(),
            attachments: Vec::new(),
        })
        .expect("tool output append");
    agent
        .append_history_item(HistoryItem::assistant("done"))
        .expect("assistant append");
    let expected = vec![
        HistoryItem::user("hello"),
        HistoryItem::AssistantTurn {
            parts: vec![
                AssistantPart::Text {
                    text: "working".into(),
                },
                AssistantPart::ToolCall(HistoryToolCall {
                    call_id: "call-fs__read".into(),
                    name: "fs__read".into(),
                    arguments_json: r#"{"path":"src/main.rs"}"#.into(),
                }),
            ],
        },
        HistoryItem::ToolOutput {
            call_id: "call-fs__read".into(),
            output_json: r#"{"ok":true}"#.into(),
            attachments: Vec::new(),
        },
        HistoryItem::assistant("done"),
    ];
    assert_eq!(agent.history_for_test(), expected);
}

#[test]
fn restore_rejects_snapshot_with_protocol_invalid_internal_stream() {
    // RuntimeSnapshot is the single source of truth: restore must validate the
    // snapshot's own active protocol stream, not some external frame list. A
    // snapshot carrying an orphan tool output must be rejected outright.
    let mut agent = test_agent();
    let mut snapshot = RuntimeSnapshot::new("main");
    snapshot.frames = runtime_frames_for_history(&[HistoryItem::ToolOutput {
        call_id: "orphan".into(),
        output_json: "{}".into(),
        attachments: Vec::new(),
    }]);
    assert!(
        agent.restore_runtime_snapshot(snapshot).is_err(),
        "restore must reject a snapshot whose own active stream is invalid"
    );
}

#[test]
fn resume_clears_proc_local_identity_and_observation_state() {
    let tools = active_epoch_tools();
    let seed = || {
        let mut agent = active_epoch_agent(vec![HistoryItem::user("seed")]);
        let preview = agent
            .preview_active_epoch(ApiProtocol::Responses, &[], &tools)
            .expect("cold preview");
        let mut turn = AgentTurnContext::default();
        turn.commit_active_epoch(preview.clone());
        agent.install_provider_usage_anchor_for_test(provider_usage(8_000));
        agent.commit_logical_observation(observe_logical_request(&preview.build));
        (agent, turn)
    };

    let (mut agent, turn) = seed();
    assert!(turn.active_epoch.is_some());
    assert!(agent.provider_usage_anchor_for_test().is_some());
    assert!(agent.has_set_logical_request_observation_for_test());

    agent
        .restore_session_history(vec![HistoryItem::user("seeded")], 4)
        .expect("restore session history");
    assert!(matches!(
        agent
            .prepare_active_epoch(ApiProtocol::Responses, &turn, &tools)
            .unwrap(),
        ActiveEpochPreparation::ColdRequired(
            ColdRequiredReason::RequestProjectionChanged | ColdRequiredReason::TurnChanged
        )
    ));
    assert!(
        agent.provider_usage_anchor_for_test().is_none(),
        "resume wipes provider usage anchor"
    );
    assert!(
        !agent.has_set_logical_request_observation_for_test(),
        "resume wipes logical request observation"
    );

    let (mut agent, turn) = seed();
    agent.reset_for_new_session();
    assert!(matches!(
        agent
            .prepare_active_epoch(ApiProtocol::Responses, &turn, &tools)
            .unwrap(),
        ActiveEpochPreparation::ColdRequired(
            ColdRequiredReason::RequestProjectionChanged | ColdRequiredReason::TurnChanged
        )
    ));
    assert!(
        agent.provider_usage_anchor_for_test().is_none(),
        "reset wipes provider usage anchor"
    );
    assert!(
        !agent.has_set_logical_request_observation_for_test(),
        "reset wipes logical request observation"
    );
}

#[test]
fn append_history_item_is_atomic_when_protocol_validation_fails() {
    let mut agent = test_agent();
    agent
        .append_history_item(HistoryItem::user("hello"))
        .expect("user append succeeds");

    let history_before = agent.history_for_test();
    let frames_before = agent.protocol_frames_for_test();
    let snapshot_before = agent.runtime_snapshot.clone();

    let error = agent
        .append_history_item(HistoryItem::ToolOutput {
            call_id: "call-orphan".into(),
            output_json: "{}".into(),
            attachments: Vec::new(),
        })
        .expect_err("orphan tool output must fail");

    assert!(error.to_string().contains("orphan tool output"));
    assert_eq!(agent.history_for_test(), history_before);
    assert_eq!(agent.protocol_frames_for_test(), frames_before);
    assert_eq!(agent.runtime_snapshot, snapshot_before);
}

#[test]
fn restore_session_context_seeds_next_turn_id() {
    let mut agent = test_agent();

    agent
        .restore_session_context(Vec::new(), 7)
        .expect("restore session context");
    agent.prepare_turn_prelude();

    assert_eq!(agent.current_turn_id(), 8);
}

#[test]
fn candidate_session_usage_failure_leaves_live_agent_unchanged() {
    let mut agent = test_agent();
    agent
        .restore_session_history(vec![HistoryItem::user("old session")], 7)
        .expect("restore old session");
    agent.prepare_turn_prelude();
    let invalid_metadata = ModelRequestMetadata {
        effective_input_limit_tokens: Some(0),
        ..Default::default()
    };
    agent.set_model_catalog(HashMap::from([(
        String::from("invalid-model"),
        invalid_metadata,
    )]));
    let target_snapshot = runtime_snapshot_for_history(
        ROOT_CONTEXT_BRANCH_ID,
        &[HistoryItem::user("target session")],
    );
    let model = agent.model.clone();
    let history = agent.history_for_test();
    let protocol_frames = agent.protocol_frames_for_test();
    let runtime_snapshot = agent.runtime_snapshot.clone();
    let turn_id = agent.current_turn_id();
    let next_turn_id = agent.next_turn_id;

    let error = agent
        .candidate_session_usage_with_composition("invalid-model", &target_snapshot, None)
        .expect_err("invalid target metadata must fail");

    assert!(
        error
            .to_string()
            .contains("effective_input_limit_tokens must be greater than 0")
    );
    assert_eq!(agent.model, model);
    assert_eq!(agent.history_for_test(), history);
    assert_eq!(agent.protocol_frames_for_test(), protocol_frames);
    assert_eq!(agent.runtime_snapshot, runtime_snapshot);
    assert_eq!(agent.current_turn_id(), turn_id);
    assert_eq!(agent.next_turn_id, next_turn_id);
}

#[test]
fn uncatalogued_candidate_session_usage_keeps_tools_enabled() {
    let agent = test_agent();
    let snapshot = runtime_snapshot_for_history(
        ROOT_CONTEXT_BRANCH_ID,
        &[HistoryItem::user("target session")],
    );

    let (usage, composition) = agent
        .candidate_session_usage_with_composition("uncatalogued-model", &snapshot, None)
        .expect("uncatalogued model uses backward-compatible defaults");

    assert!(usage.used_tokens > 0);
    assert!(
        composition
            .iter()
            .any(|entry| entry.category == "tools_builtin" && entry.estimated_tokens > 0)
    );
}

#[test]
fn restore_runtime_snapshot_keeps_projected_runtime_state_authoritative() {
    let mut agent = test_agent();
    let history = vec![
        HistoryItem::user("resume question"),
        HistoryItem::assistant("resume answer"),
    ];
    let frames = crate::projection::protocol_frames::history_items_to_frames(&history);
    let mut snapshot = RuntimeSnapshot::new("feature")
        .with_session_id("session-1")
        .with_latest_model("m1")
        .with_leaf_sequence(12)
        .with_current_turn_id(7);
    snapshot.frames = runtime_frames_for_history(&history);

    agent
        .restore_runtime_snapshot(snapshot.clone())
        .expect("restore runtime snapshot");

    assert_eq!(
        agent.protocol_frames_for_test(),
        snapshot.active_protocol_frames().as_slice()
    );
    assert_eq!(
        agent.history_for_test(),
        crate::projection::protocol_frames::history_items_from_frames(&frames).as_slice()
    );
    assert_eq!(agent.runtime_snapshot_for_test(), &snapshot);
    agent.prepare_turn_prelude();
    assert_eq!(agent.current_turn_id(), 8);
}

#[test]
fn new_session_reset_discards_restored_runtime_metadata() {
    let mut agent = test_agent();
    let history = vec![HistoryItem::user("old prompt")];
    let mut snapshot = RuntimeSnapshot::new("feature")
        .with_session_id("old-session")
        .with_latest_model("old-model")
        .with_leaf_sequence(12)
        .with_current_turn_id(7);
    snapshot.frames = runtime_frames_for_history(&history);
    agent
        .restore_runtime_snapshot(snapshot)
        .expect("restore runtime snapshot");

    agent.reset_for_new_session();

    assert!(agent.history_for_test().is_empty());
    assert!(agent.protocol_frames_for_test().is_empty());
    assert_eq!(
        agent.runtime_snapshot_for_test(),
        &RuntimeSnapshot::new(ROOT_CONTEXT_BRANCH_ID).with_latest_model("m1")
    );
    agent.prepare_turn_prelude();
    assert_eq!(agent.current_turn_id(), 1);
}

#[test]
fn default_preserve_recent_budget_scales_with_input_budget() {
    assert_eq!(default_preserve_recent_budget(1_000), 300);
    assert_eq!(default_preserve_recent_budget(20_000), 3_616);
    assert_eq!(default_preserve_recent_budget(100_000), 30_000);
    assert_eq!(default_preserve_recent_budget(900_000), 270_000);
}

#[test]
fn render_compaction_tool_output_caps_large_payloads() {
    let rendered = compaction::describe_history_item(&HistoryItem::ToolOutput {
        call_id: "call-big".into(),
        output_json: large_tool_output_json("stdout"),
        attachments: Vec::new(),
    });

    assert!(rendered.contains(COMPACTION_TOOL_OUTPUT_TRUNCATION_MARKER));
    assert!(rendered.chars().count() < 2_200);
}

#[test]
fn render_compaction_tool_output_strips_media_like_fields() {
    let base64 = "A".repeat(3_000);
    let rendered = compaction::describe_history_item(&HistoryItem::ToolOutput {
        call_id: "call-media".into(),
        output_json: json!({
            "image_base64": base64,
            "preview_url": "blob:https://example.invalid/123",
            "stdout": "kept text"
        })
        .to_string(),
        attachments: Vec::new(),
    });

    assert!(rendered.contains("stripped media/blob-like field"));
    assert!(rendered.contains("kept text"));
    assert!(!rendered.contains("blob:https://example.invalid/123"));
    assert!(!rendered.contains(&"A".repeat(128)));
}

#[test]
fn render_compaction_prompt_includes_every_retired_history_item() {
    let items = (0..20)
        .map(|index| HistoryItem::ToolOutput {
            call_id: format!("call-{index}"),
            output_json: large_tool_output_json("stdout"),
            attachments: Vec::new(),
        })
        .collect::<Vec<_>>();

    let rendered = compaction::render_compaction_history(&items);

    assert!(rendered.contains("call-0"));
    assert!(rendered.contains("call-19"));
    assert_eq!(rendered.lines().count(), items.len());
}

#[tokio::test]
async fn ordinary_request_build_uses_installed_runtime_snapshot_only() {
    let mut agent = test_agent();
    agent.set_history_for_test(vec![HistoryItem::user("EXTERNAL-TRANSCRIPT-CONTENT")]);
    agent.runtime_snapshot = runtime_snapshot_for_history(
        ROOT_CONTEXT_BRANCH_ID,
        &[HistoryItem::user("INSTALLED-RUNTIME-SNAPSHOT-CONTENT")],
    );
    let mut on_event = |_| std::future::ready(Ok(()));

    let prepared = compaction::prepare_request_build(
        &mut agent,
        ApiProtocol::Responses,
        &AgentTurnContext::default(),
        &[],
        &mut on_event,
    )
    .await
    .expect("ordinary request builds from the installed runtime snapshot");

    let rendered = prepared
        .build
        .prompt_plan
        .segments
        .iter()
        .map(|segment| segment.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(rendered.contains("INSTALLED-RUNTIME-SNAPSHOT-CONTENT"));
    assert!(!rendered.contains("EXTERNAL-TRANSCRIPT-CONTENT"));
}

fn writable_call(
    call_id: &str,
    tool: &str,
    path: &std::path::Path,
    content: &str,
) -> HistoryToolCall {
    HistoryToolCall {
        call_id: call_id.into(),
        name: tool.into(),
        arguments_json: json!({"path": path, "content": content}).to_string(),
    }
}

fn writable_event_phases(events: &[AgentEvent]) -> Vec<bool> {
    events
        .iter()
        .filter_map(|event| match event {
            AgentEvent::ToolCallStarted { .. } => Some(true),
            AgentEvent::ToolCallFinished { ok, .. } => Some(*ok),
            _ => None,
        })
        .collect()
}

fn apply_patch_call(call_id: &str, edits: Vec<Value>) -> HistoryToolCall {
    HistoryToolCall {
        call_id: call_id.into(),
        name: "edit__apply_patch".into(),
        arguments_json: json!({"edits": edits}).to_string(),
    }
}

fn apply_patch_edit(path: &std::path::Path, find: &str, replace: &str) -> Value {
    json!({
        "path": path,
        "find": find,
        "replace": replace,
    })
}

#[cfg(unix)]
struct UnixWritableFixture {
    external: PathBuf,
    workspace: PathBuf,
}

#[cfg(unix)]
impl UnixWritableFixture {
    fn new(name: &str) -> Self {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system time")
            .as_nanos();
        let external = std::env::temp_dir().join(format!("letcode-agent-{name}-{unique}"));
        let workspace = PathBuf::from("target").join(format!("letcode-agent-{name}-{unique}"));
        std::fs::create_dir_all(&external).expect("create external fixture");
        std::fs::create_dir_all(&workspace).expect("create workspace fixture");
        Self {
            external,
            workspace,
        }
    }
}

#[cfg(unix)]
impl Drop for UnixWritableFixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.workspace);
        let _ = std::fs::remove_dir_all(&self.external);
    }
}

struct MockAutoReviewService {
    outcome: Mutex<AutoReviewOutcome>,
    calls: AtomicUsize,
}

struct CapturingAutoReviewService {
    outcome: AutoReviewOutcome,
    calls: AtomicUsize,
    last_request: Mutex<Option<PermissionRequest>>,
}

impl AutoReviewService for CapturingAutoReviewService {
    fn review<'a>(
        &'a self,
        _parent: &'a Agent,
        request: PermissionRequest,
        _user_goal: Option<String>,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = anyhow::Result<AutoReviewResolution>> + Send + 'a>,
    > {
        Box::pin(async move {
            self.calls.fetch_add(1, Ordering::SeqCst);
            *self.last_request.lock().expect("request lock") = Some(request);
            Ok(AutoReviewResolution {
                outcome: self.outcome,
                reason: "captured".into(),
                risk: None,
                reviewer_child_session_id: None,
            })
        })
    }

    fn clear_sticky(&self) {}
}

impl AutoReviewService for MockAutoReviewService {
    fn review<'a>(
        &'a self,
        _parent: &'a Agent,
        _request: PermissionRequest,
        _user_goal: Option<String>,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = anyhow::Result<AutoReviewResolution>> + Send + 'a>,
    > {
        Box::pin(async move {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let outcome = *self.outcome.lock().expect("outcome lock");
            let reason = match outcome {
                AutoReviewOutcome::AllowOnce => "mock-once",
                AutoReviewOutcome::AllowAlways => "mock-always",
                AutoReviewOutcome::Ask => "mock-ask",
                AutoReviewOutcome::Deny => "mock-deny",
            };
            Ok(AutoReviewResolution {
                outcome,
                reason: reason.into(),
                risk: None,
                reviewer_child_session_id: None,
            })
        })
    }

    fn clear_sticky(&self) {}
}

#[test]
fn reviewer_child_does_not_inherit_auto_review_service() {
    let mut parent = test_agent();
    parent.set_permission_mode(PermissionMode::Auto);
    parent.set_auto_review_service(Some(Arc::new(MockAutoReviewService {
        outcome: Mutex::new(AutoReviewOutcome::AllowOnce),
        calls: AtomicUsize::new(0),
    })));

    let reviewer = AgentFactory::create_child(&parent, &AgentTemplate::reviewer());

    assert!(reviewer.authorization().reviewer.is_none());
    assert_eq!(reviewer.permission_mode(), PermissionMode::Yolo);
}

#[test]
fn child_fast_mode_inherits_value_without_sharing_changes() {
    for enabled in [false, true] {
        let mut parent = test_agent();
        let mode = crate::session::fast_mode::FastMode::load("letcode.toml", enabled);
        parent.set_fast_mode(mode.clone());
        let child = AgentFactory::create_child(&parent, &AgentTemplate::explorer());
        assert_eq!(child.fast_mode_enabled(), enabled);

        mode.set(mode.toggled_tier());
        assert_eq!(parent.fast_mode_enabled(), !enabled);
        assert_eq!(child.fast_mode_enabled(), enabled);
    }
}

#[test]
fn child_permission_session_inherits_mode_without_grants() {
    let resource = crate::tool::PermissionResource::Exact {
        tool: "shell__exec".into(),
        value: "curl --version".into(),
    };
    let mut parent = test_agent();
    parent.set_permission_mode(PermissionMode::Auto);
    parent.authorization.grant(resource.clone());

    let child = AgentFactory::create_child(&parent, &AgentTemplate::fixer());
    assert_eq!(child.permission_mode(), PermissionMode::Auto);
    assert!(!child.authorization.allows_grant(&resource));
    assert!(child.subagent_path_scope.is_none());
}

#[test]
fn explicit_child_permission_mode_overrides_parent_mode() {
    let mut parent = test_agent();
    parent.set_permission_mode(PermissionMode::Auto);
    let mut template = AgentTemplate::fixer();
    template.permission_mode = PermissionMode::Safe;

    let child = AgentFactory::create_child(&parent, &template);

    assert_eq!(child.permission_mode(), PermissionMode::Safe);
}

#[test]
fn legacy_session_history_restore_clears_runtime_workflow_state() {
    let mut agent = test_agent();
    agent.runtime_snapshot.workflow.todos = vec![TodoItem {
        id: "stale".into(),
        content: "old session".into(),
        status: TodoStatus::Pending,
    }];

    agent
        .restore_session_history(vec![HistoryItem::user("restored session")], 4)
        .expect("legacy history restore");

    assert!(agent.runtime_snapshot.workflow.is_empty());
}

#[test]
fn new_turn_preserves_todos() {
    let mut agent = test_agent();
    agent.runtime_snapshot.workflow.todos = vec![TodoItem {
        id: "stale".into(),
        content: "old turn".into(),
        status: TodoStatus::Pending,
    }];

    agent.prepare_turn_prelude();

    assert_eq!(agent.runtime_snapshot.workflow.todos.len(), 1);
    assert_eq!(agent.runtime_snapshot.workflow.todos[0].id, "stale");
}

mod integration_tests {
    use super::*;

    #[tokio::test]
    async fn the_anthropic_title_oneshot_carries_the_client_profile() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let request = read_test_http_request(&mut stream).await;
            serve_anthropic_text_completion(&mut stream, "Titled").await;
            request
        });

        let mut agent = test_agent();
        agent.set_default_protocol(ApiProtocol::Anthropic);
        install_active_epoch_route_at(
            &mut agent,
            ApiProtocol::Anthropic,
            false,
            &format!("http://{address}/v1"),
        );
        agent.set_fake_client(Some(crate::model::fake::FakeClient::Anthropic));

        let mut title_agent = agent.session_title_agent();
        let title = title_agent
            .generate_session_title("say ok")
            .await
            .expect("the title is generated");
        assert_eq!(title, "Titled");

        let (head, body) = server.await.unwrap();
        assert_claude_client_profile(&head, &body);
    }

    #[tokio::test]
    async fn the_anthropic_oneshot_carries_the_client_profile() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let request = read_test_http_request(&mut stream).await;
            serve_anthropic_text_completion(&mut stream, "Summarized").await;
            request
        });

        let mut agent = test_agent();
        agent.set_default_protocol(ApiProtocol::Anthropic);
        install_active_epoch_route_at(
            &mut agent,
            ApiProtocol::Anthropic,
            false,
            &format!("http://{address}/v1"),
        );
        agent.set_fake_client(Some(crate::model::fake::FakeClient::Anthropic));

        let text = agent
            .run_historian(
                &crate::projection::user_content::UserMessageContent::new("say ok", vec![]),
                |_: &str| std::future::ready(Ok::<(), crate::model::ModelFailure>(())),
                &mut Vec::new(),
            )
            .await
            .expect("the oneshot completes");
        assert_eq!(text, "Summarized");

        let (head, body) = server.await.unwrap();
        assert_claude_client_profile(&head, &body);
    }

    #[tokio::test(start_paused = true)]
    async fn async_parallel_tool_is_spawned_before_join_and_waits_for_release() {
        let mut agent = test_agent();
        agent.set_model_catalog(HashMap::from([(
            "m1".to_string(),
            ModelRequestMetadata {
                parallel_tool_calls: true,
                supports_tools: true,
                ..Default::default()
            },
        )]));
        let started = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        agent.register_tool(DelayedParallelReadTool {
            started: Arc::clone(&started),
            release: Arc::clone(&release),
        });
        let call = test_tool_call("test__delayed_parallel", "{}");
        let mut events = Vec::new();
        let task = crate::agent::tool_execution::start_parallel_tool_call(
            &agent,
            &call,
            &mut None,
            &mut |event| {
                events.push(event);
                std::future::ready(Ok(()))
            },
        )
        .await
        .expect("parallel preflight should succeed")
        .expect("parallel task should be spawned");

        tokio::time::timeout(std::time::Duration::from_secs(1), started.notified())
            .await
            .expect("spawned tool should start before the join");
        assert!(matches!(
            events.as_slice(),
            [AgentEvent::ToolCallStarted { .. }]
        ));

        let execution = std::time::Duration::from_millis(25);
        tokio::time::advance(execution).await;
        release.notify_one();
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        let record = task
            .join()
            .await
            .expect("parallel task should return a record");
        assert!(record.output.ok);
        assert_eq!(record.duration, Some(execution));
        let summary = agent.tool_execution_summary_event(&record);
        assert_eq!(summary.duration_ms, Some(25));
        assert_eq!(summary.args_json_bytes, Some(record.args_json_bytes as u64));
    }

    #[tokio::test]
    async fn single_parallel_tool_permission_change_after_started_does_not_execute() {
        let mut agent = test_agent();
        agent.set_model_catalog(HashMap::from([(
            "m1".to_string(),
            ModelRequestMetadata {
                parallel_tool_calls: true,
                supports_tools: true,
                ..Default::default()
            },
        )]));
        let active = Arc::new(AtomicUsize::new(0));
        let max_active = Arc::new(AtomicUsize::new(0));
        agent.register_tool(ParallelCountingReadTool {
            name: "test__permission_race",
            active: Arc::clone(&active),
            max_active: Arc::clone(&max_active),
        });
        let authorization = agent.authorization.clone();
        let mut events = Vec::new();
        let call = test_tool_call("test__permission_race", "{}");
        let task = crate::agent::tool_execution::start_parallel_tool_call(
            &agent,
            &call,
            &mut None,
            &mut |event| {
                events.push(event);
                if matches!(events.last(), Some(AgentEvent::ToolCallStarted { .. })) {
                    authorization.reset();
                }
                std::future::ready(Ok(()))
            },
        )
        .await;

        assert!(task.is_err());
        assert_eq!(max_active.load(Ordering::SeqCst), 0);
        assert!(events.iter().any(|event| {
        matches!(event, AgentEvent::ToolCallCancelled { call_id, .. } if call_id == &call.call_id)
    }));
    }

    #[tokio::test]
    async fn contiguous_parallel_read_tools_overlap_and_record_in_model_order() {
        let mut agent = test_agent();
        agent.set_model_catalog(HashMap::from([(
            "m1".to_string(),
            ModelRequestMetadata {
                parallel_tool_calls: true,
                supports_tools: true,
                ..Default::default()
            },
        )]));
        let active = Arc::new(AtomicUsize::new(0));
        let max_active = Arc::new(AtomicUsize::new(0));
        for name in ["test__parallel_one", "test__parallel_two"] {
            agent.register_tool(ParallelCountingReadTool {
                name,
                active: Arc::clone(&active),
                max_active: Arc::clone(&max_active),
            });
        }
        let calls = vec![
            test_tool_call("test__parallel_one", "{}"),
            test_tool_call("test__parallel_two", "{}"),
            test_tool_call("web__fetch", r#"{"url":"https://example.invalid"}"#),
        ];
        agent
            .append_assistant_tool_calls("", &calls)
            .expect("append tool calls");

        let mut approvals = Vec::new();
        agent
            .execute_tool_calls_and_record(
                &mut Vec::new(),
                None,
                &calls,
                &mut |_| async { Ok(()) },
                &mut |request| {
                    assert_eq!(active.load(Ordering::SeqCst), 0);
                    approvals.push(request.tool);
                    std::future::ready(Ok(PermissionApproval::Deny))
                },
            )
            .await
            .expect("batch executes");

        assert_eq!(max_active.load(Ordering::SeqCst), 2);
        assert_eq!(approvals, ["web__fetch"]);
        let history = agent.history_for_test();
        let outputs = history
            .iter()
            .filter_map(|item| match item {
                HistoryItem::ToolOutput { call_id, .. } => Some(call_id.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            outputs,
            vec![
                "call-test__parallel_one",
                "call-test__parallel_two",
                "call-web__fetch"
            ]
        );
    }

    #[tokio::test]
    async fn partial_assistant_call_is_persisted_before_reconciled_tool_output() {
        let mut agent = test_agent();
        let call = test_tool_call("test__partial", "{}");
        agent
            .append_assistant_tool_calls("partial", std::slice::from_ref(&call))
            .expect("partial assistant call should persist");
        let record = test_execution_record(
            &call.name,
            ToolResult {
                ok: true,
                tool: call.name.clone(),
                data: Some(json!({"reconciled": true})),
                attachments: Vec::new(),
                error: None,
                model_text: None,
            },
        );
        agent
            .record_tool_call_result(&call, record, &mut |_| async { Ok(()) })
            .await
            .expect("tool output should reconcile");

        let history = agent.history_for_test();
        let assistant_index = history
            .iter()
            .position(|item| {
                matches!(
                    item,
                    HistoryItem::AssistantTurn { parts, .. }
                        if parts.iter().any(|part| matches!(
                            part,
                            AssistantPart::ToolCall(item) if item.call_id == call.call_id
                        ))
                )
            })
            .expect("assistant call should be present");
        let output_index = history
            .iter()
            .position(|item| {
                matches!(
                    item,
                    HistoryItem::ToolOutput { call_id, .. } if call_id == &call.call_id
                )
            })
            .expect("tool output should be present");
        assert!(assistant_index < output_index);
    }

    #[tokio::test]
    async fn parallel_start_failure_cancels_announced_calls_without_execution() {
        let mut agent = test_agent();
        agent.set_model_catalog(HashMap::from([(
            "m1".to_string(),
            ModelRequestMetadata {
                parallel_tool_calls: true,
                supports_tools: true,
                ..Default::default()
            },
        )]));
        let active = Arc::new(AtomicUsize::new(0));
        let max_active = Arc::new(AtomicUsize::new(0));
        for name in ["test__parallel_one", "test__parallel_two"] {
            agent.register_tool(ParallelCountingReadTool {
                name,
                active: Arc::clone(&active),
                max_active: Arc::clone(&max_active),
            });
        }
        let calls = vec![
            test_tool_call("test__parallel_one", "{}"),
            test_tool_call("test__parallel_two", "{}"),
        ];
        agent
            .append_assistant_tool_calls("", &calls)
            .expect("append tool calls");
        let events = Arc::new(Mutex::new(Vec::new()));
        let start_count = Arc::new(AtomicUsize::new(0));

        let result = agent
            .execute_tool_calls_and_record(
                &mut Vec::new(),
                None,
                &calls,
                &mut |event| {
                    events.lock().expect("events lock").push(event.clone());
                    let should_fail = matches!(event, AgentEvent::ToolCallStarted { .. })
                        && start_count.fetch_add(1, Ordering::SeqCst) == 1;
                    std::future::ready(if should_fail {
                        Err(anyhow!("start callback failed"))
                    } else {
                        Ok(())
                    })
                },
                &mut |_| async { Ok(PermissionApproval::AllowOnce) },
            )
            .await;

        assert!(result.is_err());
        assert_eq!(max_active.load(Ordering::SeqCst), 0);
        let cancelled = events
            .lock()
            .expect("events lock")
            .iter()
            .filter_map(|event| match event {
                AgentEvent::ToolCallCancelled { call_id, .. } => Some(call_id.clone()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            cancelled,
            vec![
                "call-test__parallel_one".to_string(),
                "call-test__parallel_two".to_string()
            ]
        );
    }

    #[tokio::test]
    async fn parallel_permission_change_during_starts_cancels_batch_without_execution() {
        let mut agent = test_agent();
        agent.set_model_catalog(HashMap::from([(
            "m1".to_string(),
            ModelRequestMetadata {
                parallel_tool_calls: true,
                supports_tools: true,
                ..Default::default()
            },
        )]));
        let active = Arc::new(AtomicUsize::new(0));
        let max_active = Arc::new(AtomicUsize::new(0));
        for name in ["test__parallel_one", "test__parallel_two"] {
            agent.register_tool(ParallelCountingReadTool {
                name,
                active: Arc::clone(&active),
                max_active: Arc::clone(&max_active),
            });
        }
        let calls = vec![
            test_tool_call("test__parallel_one", "{}"),
            test_tool_call("test__parallel_two", "{}"),
        ];
        agent
            .append_assistant_tool_calls("", &calls)
            .expect("append tool calls");
        let authorization = agent.authorization.clone();
        let events = Arc::new(Mutex::new(Vec::new()));
        let changed = Arc::new(AtomicUsize::new(0));

        let result = agent
            .execute_tool_calls_and_record(
                &mut Vec::new(),
                None,
                &calls,
                &mut |event| {
                    events.lock().expect("events lock").push(event.clone());
                    if matches!(event, AgentEvent::ToolCallStarted { .. })
                        && changed.fetch_add(1, Ordering::SeqCst) == 0
                    {
                        authorization.reset();
                    }
                    std::future::ready(Ok(()))
                },
                &mut |_| async { Ok(PermissionApproval::AllowOnce) },
            )
            .await;

        assert!(
            result
                .expect_err("permission generation change must reject the batch")
                .to_string()
                .contains("parallel permission preflight changed")
        );
        assert_eq!(max_active.load(Ordering::SeqCst), 0);
        assert_eq!(
            events
                .lock()
                .expect("events lock")
                .iter()
                .filter(|event| matches!(event, AgentEvent::ToolCallCancelled { .. }))
                .count(),
            2
        );
    }

    #[tokio::test]
    async fn missing_model_metadata_still_parallelizes_parallel_tools() {
        let mut agent = test_agent();
        let active = Arc::new(AtomicUsize::new(0));
        let max_active = Arc::new(AtomicUsize::new(0));
        for name in ["test__parallel_one", "test__parallel_two"] {
            agent.register_tool(ParallelCountingReadTool {
                name,
                active: Arc::clone(&active),
                max_active: Arc::clone(&max_active),
            });
        }
        let calls = vec![
            test_tool_call("test__parallel_one", "{}"),
            test_tool_call("test__parallel_two", "{}"),
        ];
        agent
            .append_assistant_tool_calls("", &calls)
            .expect("append tool calls");

        agent
            .execute_tool_calls_and_record(
                &mut Vec::new(),
                None,
                &calls,
                &mut |_| async { Ok(()) },
                &mut |_| async { Ok(PermissionApproval::AllowOnce) },
            )
            .await
            .expect("parallel-capable reads execute concurrently");

        assert_eq!(max_active.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn disabled_model_parallel_tool_calls_keep_parallel_tools_sequential() {
        let mut agent = test_agent();
        agent.set_model_catalog(HashMap::from([(
            "m1".to_string(),
            ModelRequestMetadata {
                parallel_tool_calls: false,
                supports_tools: true,
                ..Default::default()
            },
        )]));
        let active = Arc::new(AtomicUsize::new(0));
        let max_active = Arc::new(AtomicUsize::new(0));
        for name in ["test__parallel_one", "test__parallel_two"] {
            agent.register_tool(ParallelCountingReadTool {
                name,
                active: Arc::clone(&active),
                max_active: Arc::clone(&max_active),
            });
        }
        let calls = vec![
            test_tool_call("test__parallel_one", "{}"),
            test_tool_call("test__parallel_two", "{}"),
        ];
        agent
            .append_assistant_tool_calls("", &calls)
            .expect("append tool calls");

        agent
            .execute_tool_calls_and_record(
                &mut Vec::new(),
                None,
                &calls,
                &mut |_| async { Ok(()) },
                &mut |_| async { Ok(PermissionApproval::AllowOnce) },
            )
            .await
            .expect("parallel-capable reads execute sequentially");

        assert_eq!(max_active.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn exclusive_read_tools_remain_ordering_barriers() {
        let mut agent = test_agent();
        let active = Arc::new(AtomicUsize::new(0));
        let max_active = Arc::new(AtomicUsize::new(0));
        for name in ["test__exclusive_one", "test__exclusive_two"] {
            agent.register_tool(ExclusiveReadTool {
                name,
                active: Arc::clone(&active),
                max_active: Arc::clone(&max_active),
            });
        }
        let calls = vec![
            test_tool_call("test__exclusive_one", "{}"),
            test_tool_call("test__exclusive_two", "{}"),
        ];
        agent
            .append_assistant_tool_calls("", &calls)
            .expect("append tool calls");

        agent
            .execute_tool_calls_and_record(
                &mut Vec::new(),
                None,
                &calls,
                &mut |_| async { Ok(()) },
                &mut |_| async { Ok(PermissionApproval::AllowOnce) },
            )
            .await
            .expect("exclusive reads execute");

        assert_eq!(max_active.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn completed_tool_output_projection_and_restore_never_reexecutes_handler() {
        let records = vec![
            TranscriptRecord {
                session_id: "s".into(),
                sequence: 1,
                timestamp_ms: 0,
                context_branch_id: None,
                event: TranscriptEvent::UserMessage {
                    content: crate::projection::user_content::UserMessageContent::from("resume"),
                },
            },
            TranscriptRecord {
                session_id: "s".into(),
                sequence: 2,
                timestamp_ms: 0,
                context_branch_id: None,
                event: TranscriptEvent::AssistantToolCallBatch {
                    text: None,
                    reasoning_content: None,
                    reasoning_wire: None,
                    calls: vec![HistoryToolCall {
                        call_id: "finished".into(),
                        name: "test__replay_guard".into(),
                        arguments_json: "{}".into(),
                    }],
                },
            },
            TranscriptRecord {
                session_id: "s".into(),
                sequence: 3,
                timestamp_ms: 0,
                context_branch_id: None,
                event: TranscriptEvent::ToolCallFinished {
                    call_id: "finished".into(),
                    name: "test__replay_guard".into(),
                    ok: true,
                    output: ToolResult::ok("test__replay_guard", json!({"persisted": true})),
                },
            },
        ];
        let projected = crate::projection::project_runtime_restore_snapshot(
            "s".into(),
            records,
            crate::projection::SessionContextCursor {
                branch_id: None,
                leaf_sequence: None,
            },
            &[],
        )
        .expect("project completed output");
        let executions = Arc::new(AtomicUsize::new(0));
        let mut agent = test_agent();
        agent.register_tool(ReplayGuardTool(executions.clone()));
        agent
            .restore_runtime_snapshot(projected.snapshot)
            .expect("restore persisted output");
        assert_eq!(executions.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn disabled_model_parallel_tool_calls_keep_subagents_sequential() {
        let mut agent = test_agent();
        agent.set_model_catalog(HashMap::from([(
            "m1".to_string(),
            ModelRequestMetadata {
                parallel_tool_calls: false,
                supports_tools: true,
                ..Default::default()
            },
        )]));
        let active = Arc::new(AtomicUsize::new(0));
        let max_active = Arc::new(AtomicUsize::new(0));
        agent.set_subagent_delegate(Arc::new(CountingSubagentDelegate {
            active: Arc::clone(&active),
            max_active: Arc::clone(&max_active),
        }));
        let calls = vec![
            test_tool_call("agent__explore", r#"{"task":"inspect"}"#),
            test_tool_call(
                "agent__fixer",
                r#"{"task":"change","owned_paths":["src/agent.rs"]}"#,
            ),
        ];
        agent
            .append_assistant_tool_calls("", &calls)
            .expect("append tool calls");

        agent
            .execute_tool_calls_and_record(
                &mut Vec::new(),
                None,
                &calls,
                &mut |_| async { Ok(()) },
                &mut |_| async { Ok(PermissionApproval::AllowOnce) },
            )
            .await
            .expect("subagents execute sequentially");

        assert_eq!(max_active.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn contiguous_subagents_publish_results_independently() {
        let mut agent = test_agent();
        let active = Arc::new(AtomicUsize::new(0));
        let max_active = Arc::new(AtomicUsize::new(0));
        let started = Arc::new(Mutex::new(Vec::new()));
        let completion_gate = Arc::new(tokio::sync::Notify::new());
        agent.set_subagent_delegate(Arc::new(OverlapSubagentDelegate {
            active: Arc::clone(&active),
            max_active: Arc::clone(&max_active),
            started: Arc::clone(&started),
            completion_gate: Some(completion_gate.clone()),
        }));
        let calls = vec![
            test_tool_call("agent__explore", r#"{"task":"inspect"}"#),
            test_tool_call(
                "agent__fixer",
                r#"{"task":"change","owned_paths":["src/agent.rs"]}"#,
            ),
        ];
        let mut calls = calls;
        calls.push(test_tool_call("agent__oracle", r#"{"task":"review"}"#));
        agent
            .append_assistant_tool_calls("", &calls)
            .expect("append tool calls");

        let mut finished = Vec::new();
        tokio::time::timeout(
            std::time::Duration::from_secs(3),
            agent.execute_tool_calls_and_record(
                &mut Vec::new(),
                None,
                &calls,
                &mut |event| {
                    if let AgentEvent::ToolCallFinished { call_id, ok, .. } = event {
                        finished.push((call_id, ok));
                        if finished.len() == 2
                            && finished.contains(&("call-agent__fixer".into(), true))
                            && finished.contains(&("call-agent__oracle".into(), false))
                        {
                            completion_gate.notify_one();
                        }
                    }
                    async { Ok(()) }
                },
                &mut |_| async { Ok(PermissionApproval::AllowOnce) },
            ),
        )
        .await
        .expect("completed results release the waiting delegate")
        .expect("batch executes");

        assert_eq!(max_active.load(Ordering::SeqCst), 3);
        assert_eq!(
            *started.lock().expect("started lock"),
            vec!["explorer", "fixer", "oracle"]
        );
        let history = agent.history_for_test();
        let outputs = history
            .iter()
            .filter_map(|item| match item {
                HistoryItem::ToolOutput { call_id, .. } => Some(call_id.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(outputs.len(), 3);
        assert_eq!(outputs[2], "call-agent__explore");
        assert!(outputs[..2].contains(&"call-agent__fixer"));
        assert!(outputs[..2].contains(&"call-agent__oracle"));
    }

    #[tokio::test]
    async fn subagent_control_tool_is_a_barrier_between_subagent_batches() {
        let mut agent = test_agent();
        let calls_seen = Arc::new(Mutex::new(Vec::new()));
        agent.set_subagent_delegate(Arc::new(RecordingControlDelegate {
            calls: Arc::clone(&calls_seen),
        }));
        let calls = vec![
            HistoryToolCall {
                call_id: "call-explore-first".into(),
                name: "agent__explore".into(),
                arguments_json: r#"{"task":"first"}"#.into(),
            },
            test_tool_call("agent__jobs", r#"{}"#),
            HistoryToolCall {
                call_id: "call-explore-second".into(),
                name: "agent__explore".into(),
                arguments_json: r#"{"task":"second"}"#.into(),
            },
        ];
        agent
            .append_assistant_tool_calls("", &calls)
            .expect("append tool calls");

        agent
            .execute_tool_calls_and_record(
                &mut Vec::new(),
                None,
                &calls,
                &mut |_| async { Ok(()) },
                &mut |_| async { Ok(PermissionApproval::AllowOnce) },
            )
            .await
            .expect("calls execute");

        assert_eq!(
            *calls_seen.lock().expect("calls lock"),
            vec!["explorer", "agent__jobs", "explorer"]
        );
        let history = agent.history_for_test();
        let outputs = history
            .iter()
            .filter_map(|item| match item {
                HistoryItem::ToolOutput { call_id, .. } => Some(call_id.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            outputs,
            vec![
                "call-explore-first",
                "call-agent__jobs",
                "call-explore-second"
            ]
        );
    }

    #[tokio::test]
    async fn ordinary_tool_is_a_barrier_between_subagent_batches() {
        let mut agent = test_agent();
        let started = Arc::new(Mutex::new(Vec::new()));
        agent.set_subagent_delegate(Arc::new(OverlapSubagentDelegate {
            active: Arc::new(AtomicUsize::new(0)),
            max_active: Arc::new(AtomicUsize::new(0)),
            started: Arc::clone(&started),
            completion_gate: None,
        }));
        let calls = vec![
            test_tool_call("agent__explore", r#"{"task":"inspect"}"#),
            test_tool_call("util__echo", r#"{"text":"barrier"}"#),
            test_tool_call(
                "agent__fixer",
                r#"{"task":"change","owned_paths":["src/agent.rs"]}"#,
            ),
        ];
        agent
            .append_assistant_tool_calls("", &calls)
            .expect("append tool calls");
        agent
            .execute_tool_calls_and_record(
                &mut Vec::new(),
                None,
                &calls,
                &mut |_| async { Ok(()) },
                &mut |_| async { Ok(PermissionApproval::AllowOnce) },
            )
            .await
            .expect("calls execute");

        let history = agent.history_for_test();
        let outputs = history
            .iter()
            .filter_map(|item| match item {
                HistoryItem::ToolOutput { call_id, .. } => Some(call_id.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            outputs,
            vec![
                "call-agent__explore",
                "call-util__echo",
                "call-agent__fixer"
            ]
        );
    }

    #[tokio::test]
    async fn tool_output_emits_projected_provider_usage() {
        let mut agent = test_agent();
        let call = test_tool_call("fs__read", "{}");
        agent
            .append_assistant_tool_calls("", std::slice::from_ref(&call))
            .expect("assistant tool calls append");
        agent.install_provider_usage_anchor_for_test(provider_usage(100));
        let mut events = Vec::new();

        agent
            .execute_tool_call_and_record(
                &mut Vec::new(),
                None,
                &call,
                &mut |event| {
                    events.push(event);
                    std::future::ready(Ok(()))
                },
                &mut |_| std::future::ready(Ok(PermissionApproval::AllowOnce)),
            )
            .await
            .expect("tool call completes");

        let expected_delta = estimate_trailing_history_item_tokens(
            agent
                .history_for_test()
                .last()
                .expect("tool output appended"),
        );
        assert!(events.iter().any(|event| matches!(
            event,
            AgentEvent::TokenUsageUpdated {
                used_tokens,
                input_tokens,
                output_tokens,
                output_duration_ms: None,
                cache_report,
                ..
            } if *used_tokens == 100 + expected_delta
                && *input_tokens == 100 + expected_delta
                && *output_tokens == 0
                && cache_report.is_none()
        )));
    }

    #[tokio::test]
    async fn cancelled_agent_explore_records_tool_output_before_interrupting_turn() {
        let mut agent = test_agent();
        agent.set_subagent_delegate(static_delegate(ToolResult::err_with_data(
            "agent__explore",
            "explorer cancelled",
            json!({
                "run_id": "run-1",
                "child_session_id": "child-session",
                "agent_name": "explorer",
                "status": "cancelled",
                "summary": "explorer cancelled",
            }),
        )));
        let call = test_tool_call("agent__explore", r#"{"task":"inspect"}"#);
        agent
            .append_assistant_tool_calls("", std::slice::from_ref(&call))
            .expect("assistant tool calls should append");
        let mut events = Vec::new();

        let error = agent
            .execute_tool_call_and_record(
                &mut Vec::new(),
                None,
                &call,
                &mut |event| {
                    events.push(event);
                    std::future::ready(Ok(()))
                },
                &mut |_| std::future::ready(Ok(PermissionApproval::AllowOnce)),
            )
            .await
            .expect_err("cancelled explorer interrupts the turn after recording output");

        assert!(error.to_string().contains("agent__explore cancelled"));
        assert!(matches!(
            agent.history_for_test().last(),
            Some(HistoryItem::ToolOutput {
                call_id,
                output_json,
                ..
            }) if call_id == "call-agent__explore"
                && output_json.contains("cancelled")
                && output_json.contains("child-session")
        ));
        assert!(events.iter().any(|event| matches!(
            event,
            AgentEvent::ToolCallFinished {
                name,
                ok: false,
                output,
                ..
            } if name == "agent__explore"
                && output
                    .data
                    .as_ref()
                    .and_then(|data| data.get("status"))
                    .and_then(Value::as_str)
                    == Some("cancelled")
        )));
    }

    #[tokio::test]
    async fn delegated_structured_subagent_results_keep_parent_task_prompt_bounds() {
        for (tool, name) in [("agent__fixer", "fixer"), ("agent__general", "general")] {
            let mut agent = test_agent();
            agent.prepare_turn_prelude();
            let (delegate, explorer_prompts, fixer_prompts) = capturing_delegate(ToolResult::ok(
                tool,
                json!({
                    "run_id": "run-structured-1",
                    "child_session_id": "child-structured-1",
                    "agent_name": name,
                    "status": "completed",
                    "summary": "implemented bounded fix",
                    "structured_result": {
                        "status": "completed",
                        "summary": "implemented bounded fix",
                        "malformed": false,
                        "findings": [],
                        "files_read": ["src/agent.rs"],
                        "files_changed": ["src/agent.rs"],
                        "commands_run": ["cargo test subagent --quiet"],
                        "validation": ["cargo test subagent --quiet passed"],
                        "blockers": [],
                        "next_steps": ["continue parent task"],
                        "run_id": "run-structured-1",
                        "child_session_id": "child-structured-1"
                    }
                }),
            ));
            agent.set_subagent_delegate(delegate);
            let prompts = if name == "fixer" {
                fixer_prompts
            } else {
                explorer_prompts
            };

            let call = test_tool_call(
                tool,
                r#"{"task":"implement bounded fix","owned_paths":["src/agent.rs"]}"#,
            );
            agent
                .append_assistant_tool_calls("", std::slice::from_ref(&call))
                .expect("assistant tool calls should append");
            let mut approvals = 0usize;
            let record = agent
                .execute_tool_call(&call, &mut |_| std::future::ready(Ok(())), &mut |_| {
                    approvals += 1;
                    std::future::ready(Ok(PermissionApproval::AllowOnce))
                })
                .await
                .expect("subagent tool execution should succeed");
            assert_eq!(approvals, 1);
            assert_eq!(
                record.permission_class,
                crate::tool::ToolPermissionClass::Write
            );
            assert_eq!(record.effects.kind, ToolEffectKind::Write);
            agent
                .record_tool_call_result(&call, record, &mut |_| std::future::ready(Ok(())))
                .await
                .expect("subagent tool result records");

            let prompt = prompts.lock().expect("captured prompt")[0].clone();
            assert!(prompt.contains("implement bounded fix"));
            assert!(!prompt.contains(crate::session::subagent::REPORT_PROMPT));
            assert!(!prompt.contains("委派约定"));
        }
    }

    #[tokio::test]
    async fn wait_and_background_delivery_apply_subagent_effects_once_per_turn() {
        let mut agent = test_agent();
        agent.prepare_turn_prelude();
        let result = json!({
            "run_id": "run-dedupe-1",
            "child_session_id": "child-dedupe-1",
            "agent_name": "fixer",
            "status": "completed",
            "summary": "implemented and validated",
            "structured_result": {
                "status": "completed",
                "summary": "implemented and validated",
                "malformed": false,
                "findings": [],
                "files_read": [],
                "files_changed": ["src/agent.rs"],
                "commands_run": ["cargo test"],
                "validation": ["cargo test passed"],
                "blockers": [],
                "next_steps": [],
                "run_id": "run-dedupe-1",
                "child_session_id": "child-dedupe-1"
            }
        });
        let wait_record = ToolExecutionRecord {
            args_json_bytes: 0,
            duration: None,
            history_output: None,
            call_id: "wait-dedupe-1".into(),
            tool_name: names::TOOL_AGENT_WAIT.into(),
            permission_class: crate::tool::ToolPermissionClass::Preview,
            status: ToolExecutionStatus::Executed,
            rejection: None,
            output: ToolResult::ok("agent__wait", result.clone()),
            effects: ToolEffects {
                kind: ToolEffectKind::Read,
                primary_path: None,
                edited_paths: Vec::new(),
                command: None,
            },
        };
        agent.record_tool_effects(&wait_record);
        assert_eq!(agent.child_effect_counts_for_test(), (1, 1, 0));

        let summary = crate::session::subagent::SubagentRunSummary {
            plain_result: false,
            run_id: "run-dedupe-1".into(),
            child_session_id: "child-dedupe-1".into(),
            agent_name: "fixer".into(),
            status: crate::session::subagent::SubagentStatus::Completed,
            failure_kind: None,
            summary: "implemented and validated".into(),
            structured_result: serde_json::from_value(result["structured_result"].clone())
                .expect("structured result"),
        };
        agent
            .install_background_subagent_result(&summary)
            .expect("background result installs");
        assert_eq!(agent.child_effect_counts_for_test(), (1, 1, 0));

        let mut delivered = result.clone();
        delivered["run_id"] = "run-dedupe-2".into();
        delivered["child_session_id"] = "child-dedupe-2".into();
        delivered["structured_result"]["run_id"] = "run-dedupe-2".into();
        delivered["structured_result"]["child_session_id"] = "child-dedupe-2".into();
        let mut background = summary;
        background.run_id = "run-dedupe-2".into();
        background.child_session_id = "child-dedupe-2".into();
        background.structured_result =
            serde_json::from_value(delivered["structured_result"].clone())
                .expect("structured result");
        agent
            .install_background_subagent_result(&background)
            .expect("background result installs");
        assert_eq!(agent.child_effect_counts_for_test(), (2, 2, 0));

        let mut wait_again = wait_record;
        wait_again.call_id = "wait-dedupe-2".into();
        wait_again.output = ToolResult::ok("agent__wait", delivered);
        agent.record_tool_effects(&wait_again);
        assert_eq!(agent.child_effect_counts_for_test(), (2, 2, 0));
    }

    #[test]
    fn journal_resume_preserves_history_content() {
        let dir = agents_test_dir();
        let mut rec = TranscriptRecorder::create(&dir).expect("create recorder");
        rec.record_session_started("m1").expect("session started");
        let session_id = rec.session_id().to_string();
        let path = rec.path().to_path_buf();
        rec.record_user_message("hello").expect("user message");
        rec.record_turn_started(TurnStartedEvent { turn_id: 1 })
            .expect("turn started");
        rec.record_assistant_parts(vec![
            crate::projection::protocol_frames::AssistantPart::Text {
                text: "working".into(),
            },
            crate::projection::protocol_frames::AssistantPart::ToolCall(HistoryToolCall {
                call_id: "call-1".into(),
                name: "fs__read".into(),
                arguments_json: r#"{"path":"src/main.rs"}"#.into(),
            }),
        ])
        .expect("tool call batch");
        rec.record_tool_call_finished(
            "call-1",
            "fs__read",
            true,
            ToolResult::ok("fs__read", json!({"ok": true})),
        )
        .expect("tool call finished");
        rec.record_assistant_message("done")
            .expect("assistant message");
        rec.record_turn_finalized(TurnFinalizedEvent {
            turn_id: 1,
            outcome: "completed".into(),
            tool_call_count: 1,
            continuation_count: 0,
            write_effects: 0,
            validation_effects: 0,
            failed_validation_effects: 0,
            validation_advisory_emitted: false,
            waiting_ms: None,
        })
        .expect("turn finalized");
        drop(rec);

        let records = read_records(&path).expect("read records");
        let projected = project_runtime_restore_snapshot(
            session_id,
            records,
            SessionContextCursor {
                branch_id: Some(ROOT_CONTEXT_BRANCH_ID.into()),
                leaf_sequence: None,
            },
            &[],
        )
        .expect("project runtime restore snapshot");

        let mut agent = test_agent();
        agent
            .restore_runtime_snapshot(projected.snapshot)
            .expect("restore runtime snapshot");
        let expected = vec![
            HistoryItem::user("hello"),
            HistoryItem::AssistantTurn {
                parts: vec![
                    AssistantPart::Text {
                        text: "working".into(),
                    },
                    AssistantPart::ToolCall(HistoryToolCall {
                        call_id: "call-1".into(),
                        name: "fs__read".into(),
                        arguments_json: r#"{"path":"src/main.rs"}"#.into(),
                    }),
                ],
            },
            HistoryItem::ToolOutput {
                call_id: "call-1".into(),
                output_json: json!({"ok": true, "tool": "fs__read", "data": {"ok": true}})
                    .to_string(),
                attachments: Vec::new(),
            },
            HistoryItem::assistant("done"),
        ];
        let mut restored = agent.history_for_test();
        for item in &mut restored {
            if let HistoryItem::ToolOutput { output_json, .. } = item {
                *output_json = serde_json::from_str::<Value>(output_json)
                    .expect("tool output JSON")
                    .to_string();
            }
        }
        assert_eq!(restored, expected);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn closing_a_failed_turn_lets_the_session_continue() {
        let dir = agents_test_dir();
        let recorder = TranscriptRecorder::create(&dir).expect("transcript");
        let transcript = Arc::new(Mutex::new(recorder));
        let call = HistoryToolCall {
            call_id: "call-failed".into(),
            name: "fs__read".into(),
            arguments_json: r#"{"path":"/tmp/probe.txt"}"#.into(),
        };
        {
            let mut recorder = transcript.lock().expect("lock transcript");
            recorder
                .record_user_message("run it")
                .expect("user message");
            recorder
                .record_assistant_parts(vec![
                    crate::projection::protocol_frames::AssistantPart::ToolCall(call.clone()),
                ])
                .expect("assistant tool call batch");
            recorder
                .record_tool_call_cancelled("call-failed", "fs__read")
                .expect("tool call cancelled");
        }

        let mut agent = test_agent();
        agent
            .append_assistant_tool_calls("", std::slice::from_ref(&call))
            .expect("assistant turn");
        assert!(agent.has_incomplete_tool_call_groups());

        crate::session::interrupt::close_failed_turn(
            &mut agent,
            &transcript,
            &crate::session::subagent::SubagentPool::new(),
        )
        .expect("close failed turn");

        assert!(!agent.has_incomplete_tool_call_groups());
        assert!(
            agent
                .append_history_item(HistoryItem::user("next prompt"))
                .is_ok(),
            "the next prompt must be accepted"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn workflow_todos_tool_updates_todo_state() {
        let mut agent = test_agent();
        agent.set_permission_mode(PermissionMode::Auto);
        let call = HistoryToolCall {
            call_id: "call-todos".into(),
            name: "workflow__todos".into(),
            arguments_json: r#"{"items":[{"id":"t1","content":"first","status":"pending"},{"id":"t2","content":"done","status":"completed"}]}"#.into(),
        };

        let mut approvals = 0usize;
        agent
            .execute_tool_call(&call, &mut |_| std::future::ready(Ok(())), &mut |_| {
                approvals += 1;
                std::future::ready(Ok(PermissionApproval::Deny))
            })
            .await
            .expect("todo control tool should succeed without reviewer or human approval");

        assert_eq!(approvals, 0);
        assert_eq!(agent.todos().len(), 2);
        assert_eq!(agent.todos()[0].status, TodoStatus::Pending);
        assert_eq!(agent.todos()[1].status, TodoStatus::Completed);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn apply_patch_excerpt_requires_an_allowed_workspace_read() {
        let fixture = UnixWritableFixture::new("patch-excerpt");
        let mut agent = test_agent();
        for (mode, dir, visible) in [
            (PermissionMode::Default, &fixture.workspace, true),
            (PermissionMode::Safe, &fixture.workspace, false),
            (PermissionMode::Default, &fixture.external, false),
        ] {
            agent.set_permission_mode(mode);
            let path = dir.join("source.txt");
            std::fs::write(&path, "unique anchor\n    original text\n").unwrap();
            let record = agent
                .execute_tool_call(
                    &apply_patch_call(
                        "excerpt",
                        vec![apply_patch_edit(
                            &path,
                            "unique anchor\noriginal text",
                            "changed",
                        )],
                    ),
                    &mut |_| std::future::ready(Ok(())),
                    &mut |_| std::future::ready(Ok(PermissionApproval::AllowOnce)),
                )
                .await
                .unwrap();
            let message = record.output.error.unwrap().message;
            assert!(message.contains("did not match"), "{message}");
            assert_eq!(message.contains("original text"), visible, "{message}");
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn apply_patch_allow_always_grants_exact_targets_and_prepares_each_call() {
        let fixture = UnixWritableFixture::new("apply-patch-allow-always");
        let first = fixture.external.join("first.txt");
        let second = fixture.external.join("second.txt");
        let third = fixture.external.join("third.txt");
        for path in [&first, &second, &third] {
            std::fs::write(path, "old").expect("seed target");
        }
        let mut agent = test_agent();
        let mut approvals = 0;
        let mut previews = Vec::new();
        let mut grant_summaries = Vec::new();

        let first_record = agent
            .execute_tool_call(
                &apply_patch_call(
                    "apply-patch-grant-first",
                    vec![
                        apply_patch_edit(&first, "old", "first"),
                        apply_patch_edit(&second, "old", "first"),
                    ],
                ),
                &mut |_| std::future::ready(Ok(())),
                &mut |request| {
                    approvals += 1;
                    previews.push(request.preview.expect("external preview"));
                    grant_summaries.push(request.grant_summary.expect("target-set grant"));
                    std::future::ready(Ok(PermissionApproval::AllowAlways))
                },
            )
            .await
            .expect("first target set executes");
        assert!(first_record.output.ok, "{:?}", first_record.output.error);

        let replacement = fixture.external.join("first-replacement.txt");
        std::fs::write(&replacement, "replacement").expect("seed replacement inode");
        std::fs::rename(&replacement, &first).expect("replace first target inode");
        let repeated = agent
            .execute_tool_call(
                &apply_patch_call(
                    "apply-patch-grant-repeated",
                    vec![
                        apply_patch_edit(&first, "replacement", "second"),
                        apply_patch_edit(&second, "first", "second"),
                    ],
                ),
                &mut |_| std::future::ready(Ok(())),
                &mut |_| {
                    approvals += 1;
                    std::future::ready(Ok(PermissionApproval::Deny))
                },
            )
            .await
            .expect("matching target set reuses grant and prepares afresh");
        assert!(repeated.output.ok, "{:?}", repeated.output.error);
        assert_eq!(approvals, 1, "identical canonical target set reuses grant");
        assert_eq!(std::fs::read_to_string(&first).unwrap(), "second");
        assert_eq!(std::fs::read_to_string(&second).unwrap(), "second");

        let distinct = agent
            .execute_tool_call(
                &apply_patch_call(
                    "apply-patch-grant-distinct",
                    vec![
                        apply_patch_edit(&first, "second", "third"),
                        apply_patch_edit(&third, "old", "third"),
                    ],
                ),
                &mut |_| std::future::ready(Ok(())),
                &mut |request| {
                    approvals += 1;
                    previews.push(request.preview.expect("external preview"));
                    grant_summaries.push(request.grant_summary.expect("target-set grant"));
                    std::future::ready(Ok(PermissionApproval::AllowOnce))
                },
            )
            .await
            .expect("distinct target set requests approval");
        assert!(distinct.output.ok, "{:?}", distinct.output.error);
        assert_eq!(approvals, 2);
        assert_eq!(
            grant_summaries,
            vec!["edit__apply_patch: 2 target path(s)"; 2]
        );
        assert_ne!(
            previews[0], previews[1],
            "distinct canonical target set previews differ"
        );
        assert_eq!(std::fs::read_to_string(&third).unwrap(), "third");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn apply_patch_approval_and_started_rebinding_fail_closed() {
        use std::os::unix::fs::symlink;

        for timing in ["approval", "started"] {
            for scenario in [
                "parent",
                "leaf",
                "inside-outside",
                "outside-inside",
                "missing",
            ] {
                let fixture = UnixWritableFixture::new(&format!("apply-patch-{timing}-{scenario}"));
                let raw = match scenario {
                    "inside-outside" => fixture.workspace.join("target.txt"),
                    "parent" => fixture.external.join("parent").join("target.txt"),
                    _ => fixture.external.join("target.txt"),
                };
                std::fs::create_dir_all(raw.parent().expect("target parent"))
                    .expect("create target parent");
                std::fs::write(&raw, "authorized").expect("seed authorized target");
                let inside = fixture.workspace.join("inside.txt");
                let outside = fixture.external.join("outside.txt");
                std::fs::write(&inside, "inside").expect("seed inside alternate");
                std::fs::write(&outside, "outside").expect("seed outside alternate");
                let parent_stash = fixture.external.join("parent-stash");
                let missing = fixture.external.join("missing").join("target.txt");
                let call = apply_patch_call(
                    &format!("apply-patch-{timing}-{scenario}"),
                    vec![apply_patch_edit(&raw, "authorized", "must not write")],
                );
                let mutate = || match scenario {
                    "parent" => {
                        let parent = raw.parent().unwrap();
                        std::fs::rename(parent, &parent_stash).expect("replace authorized parent");
                        std::fs::create_dir(parent).expect("create replacement parent");
                        std::fs::write(&raw, "replacement").expect("seed replacement target");
                    }
                    "leaf" => {
                        let replacement = fixture.external.join("replacement.txt");
                        std::fs::write(&replacement, "replacement")
                            .expect("seed replacement inode");
                        std::fs::rename(&replacement, &raw).expect("replace authorized leaf");
                    }
                    "inside-outside" => {
                        std::fs::remove_file(&raw).expect("remove inside target");
                        symlink(&outside, &raw).expect("rebind inside path outside");
                    }
                    "outside-inside" => {
                        std::fs::remove_file(&raw).expect("remove outside target");
                        symlink(&inside, &raw).expect("rebind outside path inside");
                    }
                    "missing" => {
                        std::fs::remove_file(&raw).expect("remove authorized target");
                        symlink(&missing, &raw).expect("rebind to missing target");
                    }
                    _ => unreachable!(),
                };
                let mut agent = test_agent();
                let mut events = Vec::new();
                let mut approvals = 0;
                let record = agent
                    .execute_tool_call(
                        &call,
                        &mut |event| {
                            if timing == "started"
                                && matches!(event, AgentEvent::ToolCallStarted { .. })
                            {
                                mutate();
                            }
                            events.push(event);
                            std::future::ready(Ok(()))
                        },
                        &mut |_| {
                            approvals += 1;
                            if timing == "approval" {
                                mutate();
                            }
                            std::future::ready(Ok(PermissionApproval::AllowOnce))
                        },
                    )
                    .await
                    .expect("security failure is recorded");

                assert_eq!(approvals, 1, "{timing} {scenario}");
                assert_eq!(
                    writable_event_phases(&events),
                    vec![true, false],
                    "{timing} {scenario}"
                );
                assert_eq!(
                    record.status,
                    ToolExecutionStatus::Executed,
                    "{timing} {scenario}"
                );
                assert_eq!(record.rejection, None, "{timing} {scenario}");
                assert_eq!(
                    record
                        .output
                        .error
                        .as_ref()
                        .map(|error| error.message.as_str()),
                    Some("apply patch target changed after authorization"),
                    "{timing} {scenario}"
                );
                assert_eq!(std::fs::read_to_string(&inside).unwrap(), "inside");
                assert_eq!(std::fs::read_to_string(&outside).unwrap(), "outside");
                if scenario == "parent" {
                    assert_eq!(
                        std::fs::read_to_string(parent_stash.join("target.txt")).unwrap(),
                        "authorized"
                    );
                    assert_eq!(std::fs::read_to_string(&raw).unwrap(), "replacement");
                } else if scenario == "leaf" {
                    assert_eq!(std::fs::read_to_string(&raw).unwrap(), "replacement");
                }
            }
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn default_allow_always_writable_grants_use_raw_path_identity() {
        use std::os::unix::ffi::OsStringExt;
        use std::os::unix::fs::symlink;

        let fixture = UnixWritableFixture::new("raw-grant-identity");
        let target_a = fixture
            .external
            .join(std::ffi::OsString::from_vec(b"same-lossy-\x80".to_vec()));
        let target_b = fixture
            .external
            .join(std::ffi::OsString::from_vec(b"same-lossy-\x81".to_vec()));
        let workspace_a = fixture.workspace.join("a");
        let workspace_b = fixture.workspace.join("b");
        // Keep the user-supplied paths UTF-8 while resolving the leaf through a
        // symlink. APFS permits these dangling symlinks even though it rejects a
        // non-UTF-8 leaf at open time. Linux filesystems that permit those leaves
        // exercise the successful write path below without changing this fixture.
        symlink(&target_a, &workspace_a).expect("link target A");
        symlink(&target_b, &workspace_b).expect("link target B");

        let call_a = writable_call("raw-a", "fs__write", &workspace_a, "A");
        let call_a_again = writable_call("raw-a-again", "fs__write", &workspace_a, "A again");
        let call_b = writable_call("raw-b", "fs__write", &workspace_b, "B");
        let mut previews = Vec::new();
        let mut grant_summaries = Vec::new();
        let mut agent_a = test_agent();

        let first = agent_a
            .execute_tool_call(
                &call_a,
                &mut |_| std::future::ready(Ok(())),
                &mut |request| {
                    previews.push(request.preview.expect("external preview"));
                    grant_summaries.push(request.grant_summary.expect("grant summary"));
                    assert!(request.can_allow_always);
                    std::future::ready(Ok(PermissionApproval::AllowAlways))
                },
            )
            .await
            .expect("A is approved");
        assert_eq!(first.status, ToolExecutionStatus::Executed);

        let mut repeated_approval_requested = false;
        let repeated = agent_a
            .execute_tool_call(
                &call_a_again,
                &mut |_| std::future::ready(Ok(())),
                &mut |_| {
                    repeated_approval_requested = true;
                    std::future::ready(Ok(PermissionApproval::Deny))
                },
            )
            .await
            .expect("A grant executes");
        assert_eq!(repeated.status, ToolExecutionStatus::Executed);
        assert!(
            !repeated_approval_requested,
            "matching raw-byte grant must not request approval"
        );

        let denied_b = agent_a
            .execute_tool_call(
                &call_b,
                &mut |_| std::future::ready(Ok(())),
                &mut |request| {
                    previews.push(request.preview.expect("external preview"));
                    grant_summaries.push(request.grant_summary.expect("grant summary"));
                    std::future::ready(Ok(PermissionApproval::Deny))
                },
            )
            .await
            .expect("B denial is recorded");
        assert_eq!(denied_b.status, ToolExecutionStatus::Rejected);
        assert_eq!(
            denied_b.rejection,
            Some(ToolExecutionRejection::PermissionDeniedByUser)
        );

        assert_eq!(previews.len(), 2);
        assert_eq!(grant_summaries.len(), 2);
        assert_ne!(
            previews[0], previews[1],
            "raw-byte preview markers distinguish A and B"
        );
        assert_ne!(
            grant_summaries[0], grant_summaries[1],
            "raw-byte grant markers distinguish A and B"
        );
        if cfg!(target_os = "linux") {
            assert!(
                first.output.ok,
                "Linux raw-byte leaf should be writable: {:?}",
                first.output.error
            );
            assert!(
                repeated.output.ok,
                "Linux raw-byte leaf should be writable: {:?}",
                repeated.output.error
            );
            assert_eq!(std::fs::read(&target_a).expect("A was written"), b"A again");
            assert!(
                !target_b.exists(),
                "denied B must not create its raw-byte leaf"
            );
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn writable_inside_to_outside_rebind_is_a_post_started_security_failure() {
        use std::os::unix::fs::symlink;

        let fixture = UnixWritableFixture::new("inside-outside-rebind");
        let raw = fixture.workspace.join("inside.txt");
        let outside = fixture.external.join("outside.txt");
        std::fs::write(&raw, "inside").expect("create inside target");
        let call = writable_call("inside-outside", "fs__write", &raw, "must not write");
        let mut agent = test_agent();
        let mut events = Vec::new();
        let record = agent
            .execute_tool_call(
                &call,
                &mut |event| {
                    if matches!(event, AgentEvent::ToolCallStarted { .. }) {
                        std::fs::remove_file(&raw).expect("remove inside target");
                        symlink(&outside, &raw).expect("rebind to external leaf");
                    }
                    events.push(event);
                    std::future::ready(Ok(()))
                },
                &mut |_| std::future::ready(Ok(PermissionApproval::AllowOnce)),
            )
            .await
            .expect("security failure is recorded");

        assert_eq!(writable_event_phases(&events), vec![true, false]);
        assert_eq!(record.status, ToolExecutionStatus::Executed);
        assert_eq!(record.rejection, None);
        assert_eq!(
            record
                .output
                .error
                .as_ref()
                .map(|error| error.message.as_str()),
            Some("writable destination changed after authorization")
        );
        assert!(
            !raw.exists(),
            "rebinding must not recreate the original target"
        );
        assert!(!outside.exists(), "rebinding must not write outside");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn writable_tools_cover_user_denials_without_starting() {
        let fixture = UnixWritableFixture::new("denial-events");
        for tool in ["fs__write", "fs__append"] {
            for mode in [PermissionMode::Default, PermissionMode::Safe] {
                let path = fixture.external.join(format!("user-{tool}"));
                let call = writable_call(&format!("user-{tool}"), tool, &path, "denied");
                let mut agent = test_agent();
                agent.set_permission_mode(mode);
                let mut approvals = 0;
                let mut events = Vec::new();
                let record = agent
                    .execute_tool_call(
                        &call,
                        &mut |event| {
                            events.push(event);
                            std::future::ready(Ok(()))
                        },
                        &mut |_| {
                            approvals += 1;
                            std::future::ready(Ok(PermissionApproval::Deny))
                        },
                    )
                    .await
                    .expect("denial is recorded");
                assert_eq!(writable_event_phases(&events), vec![false]);
                assert!(
                    !events
                        .iter()
                        .any(|event| matches!(event, AgentEvent::ToolCallStarted { .. }))
                );
                assert_eq!(record.status, ToolExecutionStatus::Rejected);
                assert_eq!(
                    record.rejection,
                    Some(ToolExecutionRejection::PermissionDeniedByUser)
                );
                assert_eq!(approvals, 1);
                assert!(!path.exists(), "{tool} {mode:?} must not write");
            }
        }
    }

    #[tokio::test]
    async fn default_external_workspace_read_allow_always_grants_only_matching_resource() {
        let mut agent = test_agent();
        let fixture_root = std::env::temp_dir().join(format!(
            "letcode-external-read-grant-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system time")
                .as_nanos()
        ));
        let first_directory = fixture_root.join("first");
        let second_directory = fixture_root.join("second");
        std::fs::create_dir_all(&first_directory).expect("create first fixture directory");
        std::fs::create_dir_all(&second_directory).expect("create second fixture directory");
        let first_path = first_directory.join("read.txt");
        let second_path = second_directory.join("read.txt");
        std::fs::write(&first_path, "first\n").expect("write first fixture");
        std::fs::write(&second_path, "second\n").expect("write second fixture");

        let first_call = HistoryToolCall {
            call_id: "call-external-read-first".into(),
            name: "fs__read".into(),
            arguments_json: json!({"path": first_path, "offset": 1, "limit": 10}).to_string(),
        };
        let repeated_call = HistoryToolCall {
            call_id: "call-external-read-repeated".into(),
            name: "fs__read".into(),
            arguments_json: first_call.arguments_json.clone(),
        };
        let other_directory_call = HistoryToolCall {
            call_id: "call-external-read-other".into(),
            name: "fs__read".into(),
            arguments_json: json!({"path": second_path, "offset": 1, "limit": 10}).to_string(),
        };
        let mut approval_requests = 0;

        let first = agent
            .execute_tool_call(
                &first_call,
                &mut |_| std::future::ready(Ok(())),
                &mut |request| {
                    approval_requests += 1;
                    assert!(request.can_allow_always);
                    std::future::ready(Ok(PermissionApproval::AllowAlways))
                },
            )
            .await
            .expect("first external read should execute after approval");
        assert!(first.output.ok);
        assert_eq!(approval_requests, 1);

        let repeated = agent
            .execute_tool_call(
                &repeated_call,
                &mut |_| std::future::ready(Ok(())),
                &mut |_| {
                    approval_requests += 1;
                    std::future::ready(Ok(PermissionApproval::Deny))
                },
            )
            .await
            .expect("matching grant should execute without approval");
        assert!(repeated.output.ok);
        assert_eq!(approval_requests, 1, "matching grant must bypass approval");

        let other_directory = agent
            .execute_tool_call(
                &other_directory_call,
                &mut |_| std::future::ready(Ok(())),
                &mut |_| {
                    approval_requests += 1;
                    std::future::ready(Ok(PermissionApproval::Deny))
                },
            )
            .await
            .expect("other external directory should request approval");
        assert_eq!(approval_requests, 2);
        assert_eq!(other_directory.status, ToolExecutionStatus::Rejected);
        assert_eq!(
            other_directory.rejection,
            Some(ToolExecutionRejection::PermissionDeniedByUser)
        );

        let missing = first_directory.join("missing.txt");
        let absent = agent
            .execute_tool_call(
                &test_tool_call("fs__read", &json!({"path": missing}).to_string()),
                &mut |_| std::future::ready(Ok(())),
                &mut |_| std::future::ready(Ok(PermissionApproval::AllowOnce)),
            )
            .await
            .unwrap();
        assert_eq!(absent.status, ToolExecutionStatus::Executed);
        assert!(
            absent
                .output
                .error
                .unwrap()
                .message
                .contains("path does not exist")
        );

        let nested = first_directory.join("new/child");
        let created = agent
            .execute_tool_call(
                &test_tool_call("fs__mkdir", &json!({"path": nested}).to_string()),
                &mut |_| std::future::ready(Ok(())),
                &mut |request| {
                    assert!(!request.can_allow_always);
                    let target = first_directory
                        .canonicalize()
                        .unwrap()
                        .join("new")
                        .join("child");
                    assert!(request.preview.unwrap().contains(target.to_str().unwrap()));
                    std::future::ready(Ok(PermissionApproval::AllowOnce))
                },
            )
            .await
            .unwrap();
        assert!(created.output.ok, "{created:?}");
        assert!(nested.is_dir());

        let _ = std::fs::remove_dir_all(fixture_root);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn external_reads_keep_the_path_presented_for_approval() {
        use std::os::unix::fs::symlink;
        let fixture = UnixWritableFixture::new("read-binding");
        let first = fixture.external.join("first");
        let second = fixture.external.join("second");
        for directory in [&first, &second] {
            fs::create_dir(directory).unwrap();
            fs::write(directory.join("read.rs"), "fn example() {}").unwrap();
        }
        let mut agent = test_agent();
        for name in [
            "fs__read",
            "fs__list",
            "search__rg",
            "code__ast_search",
            "code__ast_replace_preview",
        ] {
            let link = fixture.workspace.join(name);
            symlink(&first, &link).unwrap();
            let path = if name == "fs__read" {
                link.join("read.rs")
            } else {
                link.clone()
            };
            let destination = path.canonicalize().unwrap();
            let args = json!({"path": path, "pattern": "example", "language": "rust", "rewrite": "new_name"});
            let call = test_tool_call(name, &args.to_string());
            let record = agent
                .execute_tool_call(&call, &mut |_| std::future::ready(Ok(())), &mut |request| {
                    assert!(
                        request
                            .preview
                            .unwrap()
                            .contains(destination.to_str().unwrap())
                    );
                    fs::remove_file(&link).unwrap();
                    symlink(&second, &link).unwrap();
                    std::future::ready(Ok(PermissionApproval::AllowOnce))
                })
                .await
                .unwrap();
            assert_eq!(record.status, ToolExecutionStatus::Executed);
            assert!(
                record
                    .output
                    .error
                    .unwrap()
                    .message
                    .contains("path changed after authorization"),
                "{name}"
            );
        }
    }

    #[tokio::test]
    async fn matching_grant_allows_high_risk_command_without_reasking() {
        let mut agent = test_agent();
        let command = "curl --version";
        agent
            .authorization
            .grant(crate::tool::PermissionResource::Exact {
                tool: "shell__exec".into(),
                value: command.into(),
            });
        let call = HistoryToolCall {
            call_id: "call-granted-high-risk".into(),
            name: "shell__exec".into(),
            arguments_json: json!({"command": command}).to_string(),
        };
        let mut approval_requested = false;

        let record = agent
            .execute_tool_call(&call, &mut |_| std::future::ready(Ok(())), &mut |_| {
                approval_requested = true;
                std::future::ready(Ok(PermissionApproval::Deny))
            })
            .await
            .expect("session grant should admit previously blacklisted commands");

        assert!(!approval_requested);
        assert_eq!(record.status, ToolExecutionStatus::Executed);
        assert_ne!(
            record.rejection,
            Some(ToolExecutionRejection::PermissionDeniedByPolicy)
        );
    }

    #[tokio::test]
    async fn default_and_safe_allow_once_authorize_external_writes() {
        for mode in [PermissionMode::Default, PermissionMode::Safe] {
            let mut agent = test_agent();
            agent.set_permission_mode(mode);
            let outside_path = std::env::temp_dir().join(format!(
                "letcode-external-write-allow-once-{mode:?}-{}",
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .expect("system time")
                    .as_nanos()
            ));
            let call = HistoryToolCall {
                call_id: format!("call-external-write-allow-once-{mode:?}"),
                name: "fs__write".into(),
                arguments_json: json!({"path": outside_path, "content": "approved"}).to_string(),
            };
            let mut approvals = 0;
            let mut events = Vec::new();
            let record = agent
                .execute_tool_call(
                    &call,
                    &mut |event| {
                        events.push(event);
                        std::future::ready(Ok(()))
                    },
                    &mut |_| {
                        approvals += 1;
                        std::future::ready(Ok(PermissionApproval::AllowOnce))
                    },
                )
                .await
                .expect("approved write should execute");
            assert_eq!(approvals, 1);
            assert_eq!(record.status, ToolExecutionStatus::Executed);
            assert!(record.output.ok, "{:?}", record.output.error);
            assert!(
                events
                    .iter()
                    .any(|event| matches!(event, AgentEvent::ToolCallStarted { .. }))
            );
            assert!(
                events
                    .iter()
                    .any(|event| matches!(event, AgentEvent::ToolCallFinished { ok: true, .. }))
            );
            let _ = std::fs::remove_file(outside_path);
        }
    }

    #[tokio::test]
    async fn auto_mode_child_inherits_reviewer_service() {
        let mut parent = test_agent();
        parent.set_permission_mode(PermissionMode::Auto);
        let service = Arc::new(MockAutoReviewService {
            outcome: Mutex::new(AutoReviewOutcome::AllowOnce),
            calls: AtomicUsize::new(0),
        });
        parent.set_auto_review_service(Some(service.clone()));
        let mut child = AgentFactory::create_child(&parent, &AgentTemplate::fixer());

        let path = std::env::temp_dir().join(format!(
            "letcode-auto-review-child-{}.txt",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system time")
                .as_nanos()
        ));
        let call = HistoryToolCall {
            call_id: "call-auto-child".into(),
            name: "fs__write".into(),
            arguments_json: json!({"path": path, "content": "ok"}).to_string(),
        };
        let mut sibling = AgentFactory::create_child(&parent, &AgentTemplate::fixer());
        let mut handlers = sibling.interaction_guard(
            Arc::new(|_, _| anyhow::bail!("cannot record decision")),
            |_| async { panic!("unexpected question") },
        );
        let failed = handlers
            .agent()
            .execute_tool_call(&call, &mut |_| std::future::ready(Ok(())), &mut |_| async {
                panic!("unexpected user approval")
            })
            .await;
        assert!(failed.is_err());
        assert!(!path.exists());

        let mut human_approvals = 0usize;
        let record = child
            .execute_tool_call(&call, &mut |_| std::future::ready(Ok(())), &mut |_| {
                human_approvals += 1;
                std::future::ready(Ok(PermissionApproval::Deny))
            })
            .await
            .expect("child auto approval executes");

        assert_eq!(human_approvals, 0);
        assert_eq!(service.calls.load(Ordering::SeqCst), 2);
        assert_eq!(record.status, ToolExecutionStatus::Executed);
        assert!(record.output.ok, "{:?}", record.output.error);
        let _ = std::fs::remove_file(path);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn child_shell_allow_always_stays_within_child_session() {
        let command = "curl --version";
        let call = HistoryToolCall {
            call_id: "call-child-shell".into(),
            name: "shell__exec".into(),
            arguments_json: json!({"command": command}).to_string(),
        };
        let resource = crate::tool::PermissionResource::Exact {
            tool: "shell__exec".into(),
            value: command.into(),
        };

        let mut parent = test_agent();
        parent.set_permission_mode(PermissionMode::Default);
        parent.authorization.grant(resource.clone());

        let mut child = AgentFactory::create_child(&parent, &AgentTemplate::fixer());
        let mut sibling = AgentFactory::create_child(&parent, &AgentTemplate::fixer());
        let mut child_approvals = 0usize;
        let first = child
            .execute_tool_call(&call, &mut |_| std::future::ready(Ok(())), &mut |_| {
                child_approvals += 1;
                std::future::ready(Ok(PermissionApproval::AllowAlways))
            })
            .await
            .expect("child first shell");
        assert_eq!(child_approvals, 1);
        assert_eq!(first.status, ToolExecutionStatus::Executed);

        let mut second_approvals = 0usize;
        let second = child
            .execute_tool_call(&call, &mut |_| std::future::ready(Ok(())), &mut |_| {
                second_approvals += 1;
                std::future::ready(Ok(PermissionApproval::Deny))
            })
            .await
            .expect("child grant reuse");
        assert_eq!(second_approvals, 0);
        assert_eq!(second.status, ToolExecutionStatus::Executed);

        let mut sibling_approvals = 0usize;
        let sibling_record = sibling
            .execute_tool_call(&call, &mut |_| std::future::ready(Ok(())), &mut |_| {
                sibling_approvals += 1;
                std::future::ready(Ok(PermissionApproval::Deny))
            })
            .await
            .expect("sibling isolated");
        assert_eq!(sibling_approvals, 1);
        assert_eq!(sibling_record.status, ToolExecutionStatus::Rejected);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn delegation_scope_authorizes_owned_writes_and_denies_outside() {
        for template in [AgentTemplate::fixer(), AgentTemplate::general()] {
            let fixture = UnixWritableFixture::new("delegation-scope-write");
            let owned = fixture.external.join("owned");
            let outside = fixture.external.join("outside");
            fs::create_dir_all(&owned).expect("owned dir");
            fs::create_dir_all(&outside).expect("outside dir");
            let owned_file = owned.join("ok.txt");
            let outside_file = outside.join("no.txt");

            let mut child = AgentFactory::create_child(&test_agent(), &template);
            let scope = crate::tool::SubagentPathScope::from_input(
                child.workspace().root(),
                &NormalizedSubagentInput {
                    objective: "scoped write".into(),
                    owned_paths: vec![owned.to_string_lossy().into()],
                    timeout_secs: None,
                    max_tool_calls: None,
                    model: None,
                    target_child_session_id: None,
                    background: false,
                },
            )
            .expect("scope")
            .expect("non-empty scope");
            child.set_permission_mode(PermissionMode::Default);
            child.set_subagent_path_scope(Some(Arc::new(scope)));

            let mut approvals = 0usize;
            let allowed = child
                .execute_tool_call(
                    &HistoryToolCall {
                        call_id: "scoped-write-ok".into(),
                        name: "fs__write".into(),
                        arguments_json: json!({
                            "path": owned_file,
                            "content": "ok",
                        })
                        .to_string(),
                    },
                    &mut |_| std::future::ready(Ok(())),
                    &mut |_| {
                        approvals += 1;
                        std::future::ready(Ok(PermissionApproval::Deny))
                    },
                )
                .await
                .expect("owned write");
            assert_eq!(approvals, 0, "owned_paths must pre-authorize writes");
            assert_eq!(allowed.status, ToolExecutionStatus::Executed);
            assert_eq!(fs::read_to_string(&owned_file).expect("read"), "ok");

            let link = fixture.workspace.join("mkdir-link");
            std::os::unix::fs::symlink(&owned, &link).unwrap();
            let args = json!({"path": link.join("new/child")});
            let mkdir = child
                .execute_tool_call(
                    &test_tool_call("fs__mkdir", &args.to_string()),
                    &mut |event| {
                        if matches!(event, AgentEvent::ToolCallStarted { .. }) {
                            fs::remove_file(&link).unwrap();
                            std::os::unix::fs::symlink(&outside, &link).unwrap();
                        }
                        std::future::ready(Ok(()))
                    },
                    &mut |_| {
                        approvals += 1;
                        std::future::ready(Ok(PermissionApproval::Deny))
                    },
                )
                .await
                .unwrap();
            assert_eq!(mkdir.status, ToolExecutionStatus::Executed);
            assert!(!mkdir.output.ok);
            assert!(!owned.join("new").exists() && !outside.join("new").exists());

            let denied = child
                .execute_tool_call(
                    &HistoryToolCall {
                        call_id: "scoped-write-denied".into(),
                        name: "fs__write".into(),
                        arguments_json: json!({
                            "path": outside_file,
                            "content": "no",
                        })
                        .to_string(),
                    },
                    &mut |_| std::future::ready(Ok(())),
                    &mut |_| {
                        approvals += 1;
                        std::future::ready(Ok(PermissionApproval::AllowOnce))
                    },
                )
                .await
                .expect("outside write");
            assert_eq!(approvals, 0, "scope denial must not reach approver");
            assert_eq!(denied.status, ToolExecutionStatus::Rejected);
            assert_eq!(
                denied.rejection,
                Some(ToolExecutionRejection::DelegationScopeDenied)
            );
            assert!(!outside_file.exists());
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn delegation_scope_apply_patch_requires_all_targets_owned() {
        let fixture = UnixWritableFixture::new("delegation-scope-patch");
        let owned = fixture.external.join("owned");
        let other = fixture.external.join("other");
        fs::create_dir_all(&owned).expect("owned");
        fs::create_dir_all(&other).expect("other");
        let owned_file = owned.join("a.txt");
        let other_file = other.join("b.txt");
        fs::write(&owned_file, "old-a").expect("seed a");
        fs::write(&other_file, "old-b").expect("seed b");

        let mut child = AgentFactory::create_child(&test_agent(), &AgentTemplate::fixer());
        let scope = crate::tool::SubagentPathScope::from_input(
            child.workspace().root(),
            &NormalizedSubagentInput {
                objective: "scoped patch".into(),
                owned_paths: vec![owned.to_string_lossy().into()],
                timeout_secs: None,
                max_tool_calls: None,
                model: None,
                target_child_session_id: None,
                background: false,
            },
        )
        .expect("scope")
        .expect("non-empty scope");
        child.set_permission_mode(PermissionMode::Default);
        child.set_subagent_path_scope(Some(Arc::new(scope)));

        let ok = child
            .execute_tool_call(
                &HistoryToolCall {
                    call_id: "scoped-patch-ok".into(),
                    name: "edit__apply_patch".into(),
                    arguments_json: json!({
                        "edits": [{
                            "path": owned_file,
                            "find": "old-a",
                            "replace": "new-a"
                        }]
                    })
                    .to_string(),
                },
                &mut |_| std::future::ready(Ok(())),
                &mut |_| std::future::ready(Ok(PermissionApproval::Deny)),
            )
            .await
            .expect("owned patch");
        assert_eq!(ok.status, ToolExecutionStatus::Executed);
        assert_eq!(fs::read_to_string(&owned_file).expect("read a"), "new-a");

        let denied = child
            .execute_tool_call(
                &HistoryToolCall {
                    call_id: "scoped-patch-mixed".into(),
                    name: "edit__apply_patch".into(),
                    arguments_json: json!({
                        "edits": [
                            {
                                "path": owned_file,
                                "find": "new-a",
                                "replace": "mutated"
                            },
                            {
                                "path": other_file,
                                "find": "old-b",
                                "replace": "mutated-b"
                            }
                        ]
                    })
                    .to_string(),
                },
                &mut |_| std::future::ready(Ok(())),
                &mut |_| std::future::ready(Ok(PermissionApproval::AllowOnce)),
            )
            .await
            .expect("mixed patch");
        assert_eq!(denied.status, ToolExecutionStatus::Rejected);
        assert_eq!(
            denied.rejection,
            Some(ToolExecutionRejection::DelegationScopeDenied)
        );
        assert_eq!(fs::read_to_string(&owned_file).expect("read a"), "new-a");
        assert_eq!(fs::read_to_string(&other_file).expect("read b"), "old-b");
    }

    #[tokio::test]
    async fn auto_mode_uses_reviewer_service_and_skips_human_approve() {
        let mut agent = test_agent();
        agent.set_permission_mode(PermissionMode::Auto);
        let service = Arc::new(MockAutoReviewService {
            outcome: Mutex::new(AutoReviewOutcome::AllowOnce),
            calls: AtomicUsize::new(0),
        });
        agent.set_auto_review_service(Some(service.clone()));

        let path = std::env::temp_dir().join(format!(
            "letcode-auto-review-once-{}.txt",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system time")
                .as_nanos()
        ));
        let call = HistoryToolCall {
            call_id: "call-auto-once".into(),
            name: "fs__write".into(),
            arguments_json: json!({"path": path, "content": "ok"}).to_string(),
        };
        let mut human_approvals = 0usize;
        let record = agent
            .execute_tool_call(&call, &mut |_| std::future::ready(Ok(())), &mut |_| {
                human_approvals += 1;
                std::future::ready(Ok(PermissionApproval::Deny))
            })
            .await
            .expect("auto allow_once executes");

        assert_eq!(human_approvals, 0);
        assert_eq!(service.calls.load(Ordering::SeqCst), 1);
        assert_eq!(record.status, ToolExecutionStatus::Executed);
        assert!(record.output.ok, "{:?}", record.output.error);
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn auto_mode_reviewer_approves_write_calls() {
        let mut agent = test_agent();
        agent.set_permission_mode(PermissionMode::Auto);
        let service = Arc::new(CapturingAutoReviewService {
            outcome: AutoReviewOutcome::AllowOnce,
            calls: AtomicUsize::new(0),
            last_request: Mutex::new(None),
        });
        agent.set_auto_review_service(Some(service.clone()));

        let path = std::env::temp_dir().join(format!(
            "letcode-auto-review-write-{}.txt",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system time")
                .as_nanos()
        ));
        let call = HistoryToolCall {
            call_id: "call-auto-write".into(),
            name: "fs__write".into(),
            arguments_json: json!({"path": path, "content": "approved"}).to_string(),
        };
        let mut human_approvals = 0usize;
        let record = agent
            .execute_tool_call(&call, &mut |_| std::future::ready(Ok(())), &mut |_| {
                human_approvals += 1;
                std::future::ready(Ok(PermissionApproval::Deny))
            })
            .await
            .expect("reviewer approval executes the write");

        assert_eq!(human_approvals, 0);
        assert_eq!(service.calls.load(Ordering::SeqCst), 1);
        let request = service
            .last_request
            .lock()
            .expect("request lock")
            .clone()
            .expect("review request");
        assert!(!request.can_allow_always);
        assert!(request.grant_summary.is_none());
        assert_eq!(record.status, ToolExecutionStatus::Executed);
        assert!(record.output.ok, "{:?}", record.output.error);
        assert_eq!(fs::read_to_string(&path).expect("read output"), "approved");
        let _ = fs::remove_file(path);
    }

    #[tokio::test]
    async fn auto_reviewer_ask_returns_the_first_call_and_escalates_the_repeat() {
        let mut agent = test_agent();
        agent.set_permission_mode(PermissionMode::Auto);
        let service = Arc::new(MockAutoReviewService {
            outcome: Mutex::new(AutoReviewOutcome::Ask),
            calls: AtomicUsize::new(0),
        });
        agent.set_auto_review_service(Some(service.clone()));

        let path = std::env::temp_dir().join(format!(
            "letcode-auto-review-ask-{}.txt",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system time")
                .as_nanos()
        ));
        let args = json!({"path": path, "content": "explained"});
        let call = |call_id: &str| HistoryToolCall {
            call_id: call_id.into(),
            name: "fs__write".into(),
            arguments_json: args.to_string(),
        };
        let mut human_approvals = 0usize;

        let returned = agent
            .execute_tool_call(
                &call("call-auto-ask-1"),
                &mut |_| std::future::ready(Ok(())),
                &mut |_| {
                    human_approvals += 1;
                    std::future::ready(Ok(PermissionApproval::AllowOnce))
                },
            )
            .await
            .expect("the first ask returns the call to the requester");

        assert_eq!(
            human_approvals, 0,
            "the requester's round must not reach the user"
        );
        assert_eq!(service.calls.load(Ordering::SeqCst), 1);
        assert_eq!(returned.status, ToolExecutionStatus::Rejected);

        let escalated = agent
            .execute_tool_call(
                &call("call-auto-ask-2"),
                &mut |_| std::future::ready(Ok(())),
                &mut |_| {
                    human_approvals += 1;
                    std::future::ready(Ok(PermissionApproval::AllowOnce))
                },
            )
            .await
            .expect("the repeat goes to the user");

        assert_eq!(
            human_approvals, 1,
            "the same call asked twice goes to the user"
        );
        assert_eq!(
            service.calls.load(Ordering::SeqCst),
            2,
            "the second ask is reviewed again before it reaches the user"
        );
        assert_eq!(escalated.status, ToolExecutionStatus::Executed);
        assert!(escalated.output.ok, "{:?}", escalated.output.error);
        assert_eq!(fs::read_to_string(&path).expect("read output"), "explained");
        let _ = fs::remove_file(path);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn auto_mode_keeps_explicit_subagent_scope_as_hard_boundary() {
        let fixture = UnixWritableFixture::new("auto-subagent-scope");
        let owned = fixture.external.join("owned");
        let outside = fixture.external.join("outside");
        fs::create_dir_all(&owned).expect("owned dir");
        fs::create_dir_all(&outside).expect("outside dir");
        let owned_file = owned.join("ok.txt");
        let outside_file = outside.join("no.txt");
        let mut child = AgentFactory::create_child(&test_agent(), &AgentTemplate::fixer());
        let scope = crate::tool::SubagentPathScope::from_input(
            child.workspace().root(),
            &NormalizedSubagentInput {
                objective: "scoped auto write".into(),
                owned_paths: vec![owned.to_string_lossy().into()],
                timeout_secs: None,
                max_tool_calls: None,
                model: None,
                target_child_session_id: None,
                background: false,
            },
        )
        .expect("scope")
        .expect("non-empty scope");
        child.set_permission_mode(PermissionMode::Auto);
        child.set_subagent_path_scope(Some(Arc::new(scope)));
        let service = Arc::new(MockAutoReviewService {
            outcome: Mutex::new(AutoReviewOutcome::Deny),
            calls: AtomicUsize::new(0),
        });
        child.set_auto_review_service(Some(service.clone()));

        let allowed = child
            .execute_tool_call(
                &HistoryToolCall {
                    call_id: "auto-scope-owned".into(),
                    name: "fs__write".into(),
                    arguments_json: json!({"path": owned_file, "content": "ok"}).to_string(),
                },
                &mut |_| std::future::ready(Ok(())),
                &mut |_| std::future::ready(Ok(PermissionApproval::Deny)),
            )
            .await
            .expect("owned write");
        assert_eq!(allowed.status, ToolExecutionStatus::Executed);
        assert_eq!(service.calls.load(Ordering::SeqCst), 0);

        let denied = child
            .execute_tool_call(
                &HistoryToolCall {
                    call_id: "auto-scope-outside".into(),
                    name: "fs__write".into(),
                    arguments_json: json!({"path": outside_file, "content": "no"}).to_string(),
                },
                &mut |_| std::future::ready(Ok(())),
                &mut |_| std::future::ready(Ok(PermissionApproval::AllowOnce)),
            )
            .await
            .expect("outside write");
        assert_eq!(denied.status, ToolExecutionStatus::Rejected);
        assert_eq!(
            denied.rejection,
            Some(ToolExecutionRejection::DelegationScopeDenied)
        );
        assert_eq!(service.calls.load(Ordering::SeqCst), 0);
        assert!(!outside_file.exists());
    }

    #[tokio::test]
    async fn auto_mode_subagent_batch_uses_reviewer_and_skips_human_approve() {
        let mut agent = test_agent();
        agent.set_permission_mode(PermissionMode::Auto);
        let service = Arc::new(MockAutoReviewService {
            outcome: Mutex::new(AutoReviewOutcome::AllowOnce),
            calls: AtomicUsize::new(0),
        });
        agent.set_auto_review_service(Some(service.clone()));
        agent.set_subagent_delegate(static_delegate(ToolResult::ok(
            "agent__fixer",
            json!({
                "run_id": "run-auto-fixer",
                "child_session_id": "child-auto-fixer",
                "status": "completed",
                "summary": "done"
            }),
        )));

        let call = test_tool_call(
            "agent__fixer",
            r#"{"task":"apply focused fix","owned_paths":["src/agent.rs"]}"#,
        );
        agent
            .append_assistant_tool_calls("", std::slice::from_ref(&call))
            .expect("append subagent call");
        let mut human_approvals = 0usize;
        agent
            .execute_tool_calls_and_record(
                &mut Vec::new(),
                None,
                std::slice::from_ref(&call),
                &mut |_| std::future::ready(Ok(())),
                &mut |_| {
                    human_approvals += 1;
                    std::future::ready(Ok(PermissionApproval::Deny))
                },
            )
            .await
            .expect("auto-reviewed subagent executes");

        assert_eq!(human_approvals, 0);
        assert_eq!(service.calls.load(Ordering::SeqCst), 1);
        assert!(agent.history_for_test().iter().any(|item| matches!(
            item,
            HistoryItem::ToolOutput { call_id, .. } if call_id == &call.call_id
        )));
    }

    #[tokio::test]
    async fn auto_mode_deny_includes_reviewer_rationale() {
        let mut agent = test_agent();
        agent.set_permission_mode(PermissionMode::Auto);
        let service = Arc::new(MockAutoReviewService {
            outcome: Mutex::new(AutoReviewOutcome::Deny),
            calls: AtomicUsize::new(0),
        });
        agent.set_auto_review_service(Some(service));

        let call = HistoryToolCall {
            call_id: "call-auto-deny".into(),
            name: "fs__write".into(),
            arguments_json: json!({"path": "deny.txt", "content": "no"}).to_string(),
        };
        let record = agent
            .execute_tool_call(&call, &mut |_| std::future::ready(Ok(())), &mut |_| {
                std::future::ready(Ok(PermissionApproval::AllowOnce))
            })
            .await
            .expect("auto deny is a tool record");

        assert_eq!(record.status, ToolExecutionStatus::Rejected);
        assert_eq!(
            record.rejection,
            Some(ToolExecutionRejection::PermissionDeniedByUser)
        );
        assert!(record.output.error.as_ref().is_some_and(|error| {
            error
                .message
                .contains("auto-review denied permission: mock-deny")
        }));
    }

    #[tokio::test]
    async fn auto_mode_ask_outcome_returns_the_call_to_the_requester() {
        let mut agent = test_agent();
        agent.set_permission_mode(PermissionMode::Auto);
        let service = Arc::new(MockAutoReviewService {
            outcome: Mutex::new(AutoReviewOutcome::Ask),
            calls: AtomicUsize::new(0),
        });
        agent.set_auto_review_service(Some(service.clone()));

        let path = std::env::temp_dir().join(format!(
            "letcode-auto-ask-return-{}.txt",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system time")
                .as_nanos()
        ));
        let call = HistoryToolCall {
            call_id: "call-auto-ask".into(),
            name: "fs__write".into(),
            arguments_json: json!({"path": path, "content": "x"}).to_string(),
        };
        let mut human_requests = 0;
        let record = agent
            .execute_tool_call(&call, &mut |_| std::future::ready(Ok(())), &mut |_| {
                human_requests += 1;
                std::future::ready(Ok(PermissionApproval::Deny))
            })
            .await
            .expect("returned call is a tool record");

        assert_eq!(service.calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            human_requests, 0,
            "the requester's round must not reach the user"
        );
        assert_eq!(record.status, ToolExecutionStatus::Rejected);
        assert_eq!(
            record.rejection,
            Some(ToolExecutionRejection::ReturnedToRequester)
        );
        assert!(!path.exists(), "a returned call must not run");
        let error = record.output.error.expect("returned reason").message;
        assert!(error.contains("mock-ask"), "{error}");
        assert!(error.contains("goes to the user"), "{error}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn auto_mode_does_not_reuse_allow_always_between_reviews() {
        let fixture = UnixWritableFixture::new("auto-allow-always");
        let path = fixture.external.join("written.txt");
        let first_call = writable_call("auto-always-first", "fs__write", &path, "first");
        let second_call = writable_call("auto-always-second", "fs__write", &path, "second");
        let mut agent = test_agent();
        agent.set_permission_mode(PermissionMode::Auto);
        let service = Arc::new(MockAutoReviewService {
            outcome: Mutex::new(AutoReviewOutcome::AllowAlways),
            calls: AtomicUsize::new(0),
        });
        agent.set_auto_review_service(Some(service.clone()));

        let first = agent
            .execute_tool_call(
                &first_call,
                &mut |_| std::future::ready(Ok(())),
                &mut |_| std::future::ready(Ok(PermissionApproval::Deny)),
            )
            .await
            .expect("first auto allow_always");
        assert!(first.output.ok, "{:?}", first.output.error);
        assert_eq!(service.calls.load(Ordering::SeqCst), 1);

        let second = agent
            .execute_tool_call(
                &second_call,
                &mut |_| std::future::ready(Ok(())),
                &mut |_| std::future::ready(Ok(PermissionApproval::Deny)),
            )
            .await
            .expect("second auto review");
        assert!(second.output.ok, "{:?}", second.output.error);
        assert_eq!(
            service.calls.load(Ordering::SeqCst),
            2,
            "Auto mode must review each call instead of reusing a session grant"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn default_allow_always_external_write_grant_is_cleared_at_top_level_session_boundary() {
        let fixture = UnixWritableFixture::new("allow-always-session-boundary");
        let path = fixture.external.join("written.txt");
        let first_call = writable_call("allow-always-first", "fs__write", &path, "first");
        let repeated_call = writable_call("allow-always-repeated", "fs__write", &path, "second");
        let after_reset_call =
            writable_call("allow-always-after-reset", "fs__write", &path, "denied");
        let mut agent = test_agent();
        let mut approvals = 0;

        let first = agent
            .execute_tool_call(
                &first_call,
                &mut |_| std::future::ready(Ok(())),
                &mut |request| {
                    approvals += 1;
                    assert!(request.can_allow_always);
                    std::future::ready(Ok(PermissionApproval::AllowAlways))
                },
            )
            .await
            .expect("first AllowAlways write executes");
        assert!(first.output.ok, "{:?}", first.output.error);
        assert_eq!(approvals, 1);
        assert_eq!(
            std::fs::read_to_string(&path).expect("first write"),
            "first"
        );

        let repeated = agent
            .execute_tool_call(
                &repeated_call,
                &mut |_| std::future::ready(Ok(())),
                &mut |_| {
                    approvals += 1;
                    std::future::ready(Ok(PermissionApproval::Deny))
                },
            )
            .await
            .expect("matching session grant executes");
        assert!(repeated.output.ok, "{:?}", repeated.output.error);
        assert_eq!(approvals, 1, "matching destination must reuse the grant");
        assert_eq!(
            std::fs::read_to_string(&path).expect("repeated write"),
            "second"
        );

        // This is the production top-level session transition, not a replacement
        // Agent instance: it must discard the grant held by this Agent.
        agent.reset_for_new_session();
        let after_reset = agent
            .execute_tool_call(
                &after_reset_call,
                &mut |_| std::future::ready(Ok(())),
                &mut |request| {
                    approvals += 1;
                    assert!(request.can_allow_always);
                    std::future::ready(Ok(PermissionApproval::Deny))
                },
            )
            .await
            .expect("post-reset denial is recorded");
        assert_eq!(approvals, 2, "reset session must request approval again");
        assert_eq!(after_reset.status, ToolExecutionStatus::Rejected);
        assert_eq!(
            after_reset.rejection,
            Some(ToolExecutionRejection::PermissionDeniedByUser)
        );
        assert_eq!(
            std::fs::read_to_string(&path).expect("denial has no write"),
            "second"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn approved_external_write_rebinding_is_rejected_after_started() {
        use std::os::unix::fs::symlink;

        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system time")
            .as_nanos();
        let first = std::env::temp_dir().join(format!("letcode-rebind-first-{unique}"));
        let second = std::env::temp_dir().join(format!("letcode-rebind-second-{unique}"));
        let link = PathBuf::from("target").join(format!("letcode-rebind-link-{unique}"));
        std::fs::create_dir_all(&first).expect("create first fixture");
        std::fs::create_dir_all(&second).expect("create second fixture");
        std::fs::create_dir_all("target").expect("create target fixture");
        symlink(&first, &link).expect("create initial link");
        let raw = link.join("target.txt");

        let mut agent = test_agent();
        let call = HistoryToolCall {
            call_id: "call-rebound-external-write".into(),
            name: "fs__write".into(),
            arguments_json: json!({"path": raw, "content": "must not write"}).to_string(),
        };
        let mut events = Vec::new();
        let record = agent
            .execute_tool_call(
                &call,
                &mut |event| {
                    events.push(event);
                    std::future::ready(Ok(()))
                },
                &mut |_| {
                    std::fs::remove_file(&link).expect("remove initial link");
                    symlink(&second, &link).expect("rebind link");
                    std::future::ready(Ok(PermissionApproval::AllowOnce))
                },
            )
            .await
            .expect("rebound write should produce a tool record");

        assert_eq!(record.status, ToolExecutionStatus::Executed);
        assert_eq!(record.rejection, None);
        assert!(!record.output.ok);
        assert!(record.output.error.as_ref().is_some_and(|error| {
            error.message == "writable destination changed after authorization"
        }));
        assert!(
            events
                .iter()
                .any(|event| matches!(event, AgentEvent::ToolCallStarted { .. }))
        );
        assert!(
            events
                .iter()
                .any(|event| matches!(event, AgentEvent::ToolCallFinished { ok: false, .. }))
        );
        assert!(!first.join("target.txt").exists());
        assert!(!second.join("target.txt").exists());
        let _ = std::fs::remove_file(link);
        let _ = std::fs::remove_dir_all(first);
        let _ = std::fs::remove_dir_all(second);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn started_callback_rebinding_is_rejected_without_writing_either_destination() {
        use std::os::unix::fs::symlink;

        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system time")
            .as_nanos();
        let first = std::env::temp_dir().join(format!("letcode-started-rebind-first-{unique}"));
        let second = std::env::temp_dir().join(format!("letcode-started-rebind-second-{unique}"));
        let link = PathBuf::from("target").join(format!("letcode-started-rebind-link-{unique}"));
        std::fs::create_dir_all(&first).expect("create first fixture");
        std::fs::create_dir_all(&second).expect("create second fixture");
        std::fs::create_dir_all("target").expect("create target fixture");
        symlink(&first, &link).expect("create initial link");
        let raw = link.join("target.txt");

        let mut agent = test_agent();
        let call = HistoryToolCall {
            call_id: "call-started-rebound-external-write".into(),
            name: "fs__write".into(),
            arguments_json: json!({"path": raw, "content": "must not write"}).to_string(),
        };
        let mut events = Vec::new();
        let record = agent
            .execute_tool_call(
                &call,
                &mut |event| {
                    if matches!(event, AgentEvent::ToolCallStarted { .. }) {
                        std::fs::remove_file(&link).expect("remove initial link");
                        symlink(&second, &link).expect("rebind link");
                    }
                    events.push(event);
                    std::future::ready(Ok(()))
                },
                &mut |_| std::future::ready(Ok(PermissionApproval::AllowOnce)),
            )
            .await
            .expect("rebound write should produce a tool record");

        assert_eq!(record.status, ToolExecutionStatus::Executed);
        assert_eq!(record.rejection, None);
        assert!(!record.output.ok);
        assert_eq!(
            record
                .output
                .error
                .as_ref()
                .map(|error| error.message.as_str()),
            Some("writable destination changed after authorization")
        );
        assert!(
            events
                .iter()
                .any(|event| matches!(event, AgentEvent::ToolCallStarted { .. }))
        );
        assert!(
            events
                .iter()
                .any(|event| matches!(event, AgentEvent::ToolCallFinished { ok: false, .. }))
        );
        assert!(!first.join("target.txt").exists());
        assert!(!second.join("target.txt").exists());
        let _ = std::fs::remove_file(link);
        let _ = std::fs::remove_dir_all(first);
        let _ = std::fs::remove_dir_all(second);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn leaf_symlink_callback_rebinding_is_post_started_security_failure() {
        use std::os::unix::fs::symlink;

        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let first = std::env::temp_dir().join(format!("letcode-leaf-callback-a-{unique}"));
        let second = std::env::temp_dir().join(format!("letcode-leaf-callback-b-{unique}"));
        let link = PathBuf::from("target").join(format!("letcode-leaf-callback-{unique}"));
        std::fs::create_dir_all("target").unwrap();
        std::fs::write(&first, "A").unwrap();
        std::fs::write(&second, "B").unwrap();
        symlink(&first, &link).unwrap();
        let call = HistoryToolCall {
            call_id: "call-leaf-callback-rebind".into(),
            name: "fs__write".into(),
            arguments_json: json!({"path": link, "content": "must not write"}).to_string(),
        };
        let mut agent = test_agent();
        let mut events = Vec::new();
        let record = agent
            .execute_tool_call(
                &call,
                &mut |event| {
                    events.push(event);
                    std::future::ready(Ok(()))
                },
                &mut |_| {
                    std::fs::remove_file(&link).unwrap();
                    symlink(&second, &link).unwrap();
                    std::future::ready(Ok(PermissionApproval::AllowOnce))
                },
            )
            .await
            .expect("security failure is a completed execution record");

        assert_eq!(record.status, ToolExecutionStatus::Executed);
        assert_eq!(record.rejection, None);
        assert!(!record.output.ok);
        assert_eq!(
            record
                .output
                .error
                .as_ref()
                .map(|error| error.message.as_str()),
            Some("writable destination changed after authorization")
        );
        assert!(
            events
                .iter()
                .any(|event| matches!(event, AgentEvent::ToolCallStarted { .. }))
        );
        assert!(
            events
                .iter()
                .any(|event| matches!(event, AgentEvent::ToolCallFinished { ok: false, .. }))
        );
        assert_eq!(std::fs::read_to_string(&first).unwrap(), "A");
        assert_eq!(std::fs::read_to_string(&second).unwrap(), "B");
        let _ = std::fs::remove_file(link);
        let _ = std::fs::remove_file(first);
        let _ = std::fs::remove_file(second);
    }

    #[tokio::test]
    async fn writable_leaf_preparation_failure_skips_approval_and_started_event() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let call = test_tool_call(
            "fs__write",
            &json!({"path": format!("target/missing-parent-{unique}/leaf"), "content": "x"})
                .to_string(),
        );
        let mut agent = test_agent();
        let mut approvals = 0;
        let mut events = Vec::new();
        let record = agent
            .execute_tool_call(
                &call,
                &mut |event| {
                    events.push(event);
                    std::future::ready(Ok(()))
                },
                &mut |_| {
                    approvals += 1;
                    std::future::ready(Ok(PermissionApproval::AllowOnce))
                },
            )
            .await
            .expect("preparation failure becomes a rejection record");

        assert_eq!(approvals, 0);
        assert_eq!(record.status, ToolExecutionStatus::Rejected);
        assert_eq!(record.rejection, None);
        assert!(
            record
                .output
                .error
                .as_ref()
                .unwrap()
                .message
                .contains("parent directory does not exist")
        );
        assert!(
            events
                .iter()
                .any(|event| matches!(event, AgentEvent::ToolCallFinished { ok: false, .. }))
        );
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, AgentEvent::ToolCallStarted { .. }))
        );
    }

    #[tokio::test]
    async fn yolo_mode_executes_commands_that_default_mode_asks() {
        let mut agent = test_agent();
        agent.set_permission_mode(PermissionMode::Yolo);
        let call = HistoryToolCall {
            call_id: "call-yolo-ask-risk".into(),
            name: "shell__exec".into(),
            arguments_json: json!({"command": "curl --version"}).to_string(),
        };
        let mut approval_requested = false;

        let record = agent
            .execute_tool_call(&call, &mut |_| std::future::ready(Ok(())), &mut |_| {
                approval_requested = true;
                std::future::ready(Ok(PermissionApproval::Deny))
            })
            .await
            .expect("yolo mode should execute command without asking");

        assert!(!approval_requested);
        assert_eq!(record.status, ToolExecutionStatus::Executed);
        assert_ne!(
            record.rejection,
            Some(ToolExecutionRejection::PermissionDeniedByPolicy)
        );
    }

    #[test]
    fn workspace_agents_files_are_loaded_in_order_and_injected_into_each_turn() {
        let workspace_root = agents_test_dir();
        let current_dir = workspace_root.join("project").join("nested");
        fs::create_dir_all(&current_dir).expect("nested workspace should be created");
        let workspace_root = workspace_root
            .canonicalize()
            .expect("workspace root resolves");
        let current_dir = current_dir
            .canonicalize()
            .expect("current directory resolves");
        fs::write(workspace_root.join("AGENTS.md"), "root instructions").expect("root file");
        fs::write(
            workspace_root.join("project/AGENTS.md"),
            "project instructions",
        )
        .expect("project file");
        fs::write(current_dir.join("AGENTS.md"), "nested instructions").expect("nested file");

        fs::create_dir(workspace_root.join(".git")).expect("repo marker");
        let workspace = crate::workspace::Workspace::open(&current_dir).unwrap();
        let files = crate::guidance::instructions::load(&workspace_root, &workspace).unwrap();
        let mut agent = test_agent();
        agent.install_instructions(&files);

        let prelude = agent.prepare_turn_prelude();
        let instructions = prelude
            .iter()
            .filter(|message| message.text.starts_with("来自 "))
            .collect::<Vec<_>>();
        assert_eq!(instructions.len(), 3);
        assert!(
            instructions
                .iter()
                .all(|message| message.role == crate::agent::request_builder::PromptRole::System)
        );
        assert!(instructions[0].text.contains(&format!(
            "来自 {} 的指令：",
            workspace_root.join("AGENTS.md").display()
        )));
        assert!(instructions[0].text.ends_with("root instructions"));
        assert!(instructions[1].text.ends_with("project instructions"));
        assert!(instructions[2].text.ends_with("nested instructions"));

        fs::remove_dir_all(workspace_root).expect("test directory should be removed");
    }

    #[test]
    fn config_agents_file_loads_before_workspace_instructions_without_duplicates() {
        let root = agents_test_dir();
        let config_dir = root.join("config");
        let workspace_root = root.join("workspace");
        let current_dir = workspace_root.join("nested");
        fs::create_dir_all(&config_dir).expect("config directory");
        fs::create_dir_all(workspace_root.join(".git")).expect("repo marker");
        fs::create_dir_all(&current_dir).expect("nested workspace");
        fs::write(config_dir.join("AGENTS.md"), "global instructions").expect("global file");
        fs::write(workspace_root.join("AGENTS.md"), "workspace instructions")
            .expect("workspace file");

        let workspace = crate::workspace::Workspace::open(&current_dir).unwrap();
        let files = crate::guidance::instructions::load(&config_dir, &workspace).unwrap();
        let mut agent = test_agent();
        agent.install_instructions(&files);
        agent.install_instructions(&files);

        let prelude = agent.static_prelude();
        let instructions = prelude
            .iter()
            .filter(|message| message.text.starts_with("来自 "))
            .collect::<Vec<_>>();
        assert_eq!(instructions.len(), 2);
        assert!(
            instructions
                .iter()
                .all(|message| message.role == crate::agent::request_builder::PromptRole::System)
        );
        assert!(instructions[0].text.ends_with("global instructions"));
        assert!(instructions[1].text.ends_with("workspace instructions"));

        fs::remove_dir_all(root).expect("test directory should be removed");
    }

    #[test]
    fn instruction_reload_keeps_delegated_snapshots_and_preserves_expert_roles() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config");
        let nested = dir.path().join("project/nested");
        fs::create_dir(dir.path().join(".git")).unwrap();
        fs::create_dir_all(&nested).unwrap();
        let root_file = dir.path().join("AGENTS.md");
        let nested_file = nested.join("AGENTS.md");
        fs::write(&root_file, "original").unwrap();
        fs::write(&nested_file, "nested").unwrap();
        let workspace = crate::workspace::Workspace::open(&nested).unwrap();
        let load = || crate::guidance::instructions::load(&config, &workspace);
        let mut parent = test_agent();
        parent.install_instructions(&load().unwrap());
        let template = AgentTemplate::explorer();
        let mut child = AgentFactory::create_child(&parent, &template);
        fs::remove_file(&root_file).unwrap();
        fs::write(&nested_file, [0xff]).unwrap();
        let error = load().unwrap_err();
        assert!(error.to_string().contains("AGENTS.md"));
        assert!(error.downcast_ref::<std::io::Error>().is_some());

        fs::write(&nested_file, "replacement").unwrap();
        let refreshed = load().unwrap();
        parent.install_instructions(&refreshed);
        let child_prelude = child.static_prelude();
        assert!(
            child_prelude
                .iter()
                .any(|message| message.text.ends_with("original"))
        );
        assert!(
            child_prelude
                .iter()
                .any(|message| message.text.ends_with("nested"))
        );
        child.install_instructions(&refreshed);
        let mut expected = default_agent_prelude();
        expected.push(PromptMessage::system(format!(
            "来自 {} 的指令：\nreplacement",
            nested_file.canonicalize().unwrap().display()
        )));
        assert_eq!(parent.static_prelude(), expected);
        expected.push(PromptMessage::system(template.system_prompt));
        assert_eq!(child.static_prelude(), expected);
    }

    #[tokio::test]
    async fn execute_tool_call_emits_finished_event_for_user_denial_of_high_risk_command() {
        let mut agent = Agent::new("m1", 1, 1);
        let call = HistoryToolCall {
            call_id: "call-denied".into(),
            name: "shell__exec".into(),
            arguments_json: r#"{"command":"rm -rf target"}"#.into(),
        };
        let mut events = Vec::new();
        let mut approval_requested = false;

        let record = agent
            .execute_tool_call(
                &call,
                &mut |event| {
                    events.push(event);
                    std::future::ready(Ok(()))
                },
                &mut |_| {
                    approval_requested = true;
                    std::future::ready(Ok(PermissionApproval::Deny))
                },
            )
            .await
            .expect("user denial should be reported as tool output");

        assert!(
            approval_requested,
            "high-risk commands must Ask, not hard-deny"
        );
        assert!(!record.output.ok);
        assert!(matches!(
            events.as_slice(),
            [
                AgentEvent::ToolCallFinished { ok: false, .. },
                AgentEvent::ToolExecutionSummary(ToolExecutionSummaryEvent {
                    status,
                    rejection: Some(rejection),
                    effect_kind,
                    ..
                })
            ] if status == "rejected"
                    && rejection == "permission_denied_by_user"
                    && effect_kind == "diagnostic"
        ));
        assert_eq!(record.status, ToolExecutionStatus::Rejected);
        assert_eq!(
            record.rejection,
            Some(ToolExecutionRejection::PermissionDeniedByUser)
        );
        assert_eq!(record.effects.kind, ToolEffectKind::Diagnostic);
    }

    #[tokio::test]
    async fn execute_tool_call_invalid_json_emits_finished_event_and_records_rejection() {
        let mut agent = test_agent();
        let call = test_tool_call("fs__write", r#"{"path":"a.txt","content": }"#);
        let mut events = Vec::new();

        let record = agent
            .execute_tool_call(
                &call,
                &mut |event| {
                    events.push(event);
                    std::future::ready(Ok(()))
                },
                &mut |_| std::future::ready(Ok(PermissionApproval::AllowOnce)),
            )
            .await
            .expect("invalid json should still produce a record");

        assert_eq!(record.status, ToolExecutionStatus::Rejected);
        assert_eq!(
            record.rejection,
            Some(ToolExecutionRejection::InvalidJsonArguments)
        );
        assert!(!record.output.ok);
        assert_eq!(record.effects.kind, ToolEffectKind::Diagnostic);
        assert!(matches!(
            events.as_slice(),
            [
                AgentEvent::ToolCallFinished { ok: false, .. },
                AgentEvent::ToolExecutionSummary(ToolExecutionSummaryEvent {
                    status,
                    rejection: Some(rejection),
                    effect_kind,
                    ..
                })
            ] if status == "rejected"
                && rejection == "invalid_json_arguments"
                && effect_kind == "diagnostic"
        ));
    }

    #[tokio::test]
    async fn audit_event_failures_do_not_fail_tool_execution() {
        let mut agent = test_agent();
        let call = test_tool_call("fs__write", r#"{"path":"a.txt","content": }"#);
        let mut event_count = 0;

        let record = agent
            .execute_tool_call(
                &call,
                &mut |event| {
                    assert!(matches!(
                        event,
                        AgentEvent::ToolCallFinished { .. } | AgentEvent::ToolExecutionSummary(_)
                    ));
                    event_count += 1;
                    if matches!(event, AgentEvent::ToolExecutionSummary(_)) {
                        std::future::ready(Err(anyhow!("audit sink failed")))
                    } else {
                        std::future::ready(Ok(()))
                    }
                },
                &mut |_| std::future::ready(Ok(PermissionApproval::AllowOnce)),
            )
            .await
            .expect("audit failure should not fail tool execution");

        assert_eq!(event_count, 2);
        assert_eq!(record.status, ToolExecutionStatus::Rejected);
        assert_eq!(
            record.rejection,
            Some(ToolExecutionRejection::InvalidJsonArguments)
        );
    }

    #[tokio::test]
    async fn turn_completion_requires_the_final_record() {
        let mut agent = test_agent();
        let error = agent
            .finish_reply_turn(
                &mut |event| {
                    assert!(matches!(event, AgentEvent::TurnFinalized(_)));
                    std::future::ready(Err(anyhow!("turn close rejected")))
                },
                0,
            )
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), "turn close rejected");
    }
}

#[test]
fn builtin_tool_schemas_avoid_root_level_composition() {
    let mut agent = test_agent();
    agent.set_subagent_delegate(static_delegate(ToolResult::ok(
        "agent__explore",
        json!({"status": "completed"}),
    )));
    for spec in agent.tool_definitions_for_test() {
        for keyword in ["oneOf", "anyOf", "allOf"] {
            assert!(
                spec.parameters.get(keyword).is_none(),
                "{} uses root-level {keyword}",
                spec.name
            );
        }
    }
}

#[path = "agent_redaction_tests.rs"]
mod redaction_tests;

static REDACT_TEST_LOCK: Mutex<()> = Mutex::new(());

struct RedactGlobals {
    active: Option<std::sync::Arc<crate::session::redact::Redactor>>,
}

impl Drop for RedactGlobals {
    fn drop(&mut self) {
        crate::session::redact::restore_active(self.active.clone());
    }
}

#[test]
fn request_assembly_never_masks() {
    let source = include_str!("../../../../src/agent/protocol_stream.rs");
    for needle in ["mask_input", "mask_tracked", "mask_json", "mask_text"] {
        assert!(
            !source.contains(needle),
            "request assembly must not call {needle}"
        );
    }
}

#[test]
#[ignore = "requires LETCODE_PII_MODEL_DIR pointing to the local PII model"]
fn a_masked_frame_stays_masked_across_switches() {
    let model_dir =
        std::env::var("LETCODE_PII_MODEL_DIR").expect("LETCODE_PII_MODEL_DIR is required");
    let _guard = REDACT_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let config_dir =
        std::env::temp_dir().join(format!("letcode-redact-switch-{}", std::process::id()));
    let _ = fs::remove_dir_all(&config_dir);
    fs::create_dir_all(&config_dir).expect("the config dir is created");
    std::fs::create_dir_all(config_dir.join("models").join("astrlink-guard"))
        .expect("the model dir is created");
    let model_target = config_dir.join("models").join("astrlink-guard");
    for name in ["model_int8.onnx", "model_int8.onnx_data", "tokenizer.json"] {
        if !model_target.join(name).exists() {
            std::fs::copy(
                PathBuf::from(&model_dir).join(name),
                model_target.join(name),
            )
            .expect("the model is copied");
        }
    }
    let sessions_dir = config_dir.join("sessions");
    fs::create_dir_all(&sessions_dir).expect("the sessions dir is created");
    let _restore = RedactGlobals {
        active: crate::session::redact::active_snapshot(),
    };
    crate::session::redact::install(&config_dir, &sessions_dir);

    let mut agent = test_agent();
    let recorder = crate::session::TranscriptRecorder::create(&sessions_dir).unwrap();
    agent.runtime_snapshot.session_id = Some(recorder.session_id().to_owned());
    agent.set_redaction_enabled(true);
    let secret = "邮箱 zhang@example.com";
    agent
        .append_history_item(HistoryItem::user(secret))
        .expect("the masked message is appended");
    let masked = match agent.active_history_items().first() {
        Some(HistoryItem::UserMessage { content }) => content.prompt_plan_text(),
        _ => panic!("a user message"),
    };
    assert_ne!(masked, secret);
    assert!(masked.contains("{|>EMAIL:"), "{masked}");

    agent.set_redaction_enabled(false);
    agent
        .append_history_item(HistoryItem::user(secret))
        .expect("the plaintext message is appended");
    agent.set_redaction_enabled(true);

    let items = agent.active_history_items();
    let first = match items.first() {
        Some(HistoryItem::UserMessage { content }) => content.prompt_plan_text(),
        _ => panic!("a user message"),
    };
    let second = match items.get(1) {
        Some(HistoryItem::UserMessage { content }) => content.prompt_plan_text(),
        _ => panic!("a user message"),
    };
    assert_eq!(
        first, masked,
        "an existing frame must not change after the switch"
    );
    assert_eq!(second, secret, "a frame created while off stays plaintext");
}

#[test]
fn tool_execution_context_enables_tool_result_images_from_active_model_capability() {
    let mut agent = active_epoch_agent(vec![HistoryItem::user("seed")]);

    let default_ctx = agent.tool_execution_context_for("fs__read", false).unwrap();
    assert!(!default_ctx.allow_tool_result_images);

    install_active_epoch_image_route(&mut agent, ApiProtocol::Responses, true);
    let enabled_ctx = agent.tool_execution_context_for("fs__read", false).unwrap();
    assert!(enabled_ctx.allow_tool_result_images);

    install_active_epoch_image_route(&mut agent, ApiProtocol::Responses, false);
    let disabled_ctx = agent.tool_execution_context_for("fs__read", false).unwrap();
    assert!(!disabled_ctx.allow_tool_result_images);
}

#[test]
fn persistent_window_renews_on_demand_and_leaves_the_base_prelude_intact() {
    use std::time::{Duration, UNIX_EPOCH};
    let start = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let mut turn = crate::agent::turn_context::AgentTurnContext::default();
    turn.prelude
        .push(crate::agent::request_builder::PromptMessage::system("base"));
    let base = turn.prelude.clone();
    turn.update_persistent_window(false, start);
    assert_eq!(turn.prelude, base);
    turn.update_persistent_window(true, start);
    let initial = turn.prelude.clone();
    assert!(initial[1].text.contains("Wed, 15 Nov 2023 22:13:20 GMT"));
    turn.update_persistent_window(true, start + Duration::from_secs(43_199));
    assert_eq!(turn.prelude, initial);
    turn.update_persistent_window(true, start + Duration::from_secs(43_200));
    assert_eq!(turn.prelude.len(), 2);
    assert!(
        turn.prelude[1]
            .text
            .contains("Thu, 16 Nov 2023 10:13:20 GMT")
    );
    turn.update_persistent_window(false, start + Duration::from_secs(43_201));
    assert_eq!(turn.prelude, base);
}
